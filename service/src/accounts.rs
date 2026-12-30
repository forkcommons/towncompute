//! Staff accounts: first-run setup, staff invites and roles.
//!
//! An organization with no staff at all exposes `/setup` so the first person can
//! create the admin account. After that every new staff member joins through a
//! one-time invite link; only its SHA-256 hash is stored.

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{self, StaffSession};
use crate::{AppError, AppState};

const INVITE_TTL_DAYS: i64 = 7;
const MIN_PASSWORD_LEN: usize = 8;

/// Signed-in staff member plus the role that decides which screens they see.
#[derive(Debug, Serialize)]
pub struct MeResponse {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
    pub staff_role: Option<String>,
    /// True for a member or guest who has not accepted the current notice yet.
    pub notice_required: bool,
    /// Two-step sign-in is turned on for this staff member.
    pub two_step_enabled: bool,
    /// An administrator requires two-step sign-in and it is not set up yet.
    pub two_step_required_setup: bool,
}

impl MeResponse {
    pub async fn load(pool: &PgPool, person_id: Uuid) -> Result<Self, AppError> {
        let row: Option<(String, Option<String>, String, Option<String>)> = sqlx::query_as(
            "SELECT display_name, email, role, staff_role FROM people WHERE id = $1",
        )
        .bind(person_id)
        .fetch_optional(pool)
        .await?;
        let (display_name, email, role, staff_role) = row.ok_or(AppError::PersonNotFound)?;
        let notice_required = crate::notice::required(pool, person_id, &role).await?;
        let (two_step_enabled, two_step_required_setup) = if role == "staff" {
            (
                crate::two_step::enabled(pool, person_id).await,
                crate::two_step::setup_required(pool, person_id).await,
            )
        } else {
            (false, false)
        };
        Ok(Self {
            id: person_id,
            display_name,
            email,
            role,
            staff_role,
            notice_required,
            two_step_enabled,
            two_step_required_setup,
        })
    }
}

/// Attach the session cookie to a JSON response body.
pub fn with_session_cookie(body: impl Serialize, token: &str, secure: bool) -> Response {
    let mut response = Json(body).into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, auth::session_cookie(token, secure));
    response
}

pub(crate) fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

pub(crate) fn valid_email(email: &str) -> bool {
    let (local, domain) = match email.split_once('@') {
        Some(parts) => parts,
        None => return false,
    };
    !local.is_empty() && domain.contains('.') && !domain.starts_with('.')
}

fn validate_password(password: &str) -> Result<(), AppError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(AppError::BadRequest(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

/// 32 random bytes encoded URL-safe; only the SHA-256 hash is stored.
fn new_invite_token() -> (String, Vec<u8>) {
    use base64::Engine;
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let hash = Sha256::digest(token.as_bytes()).to_vec();
    (token, hash)
}

async fn staff_count(pool: &PgPool) -> Result<i64, AppError> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
        .fetch_one(pool)
        .await?)
}

pub async fn require_admin(pool: &PgPool, staff: &StaffSession) -> Result<(), AppError> {
    require_admin_person(pool, staff.id).await
}

/// The same check for a handler that holds a plain `Session` (one that has
/// already established the caller is staff).
pub async fn require_admin_person(pool: &PgPool, person_id: Uuid) -> Result<(), AppError> {
    if is_admin_person(pool, person_id).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// True when this staff session belongs to an administrator. A handler that
/// only lets admins do something extra can ask this without refusing plain
/// staff.
pub async fn is_admin(pool: &PgPool, staff: &StaffSession) -> Result<bool, AppError> {
    is_admin_person(pool, staff.id).await
}

pub async fn is_admin_person(pool: &PgPool, person_id: Uuid) -> Result<bool, AppError> {
    // A person with no staff role (a member or guest) has a NULL here; keep the
    // inner Option so that row decodes instead of failing.
    let role: Option<Option<String>> =
        sqlx::query_scalar("SELECT staff_role FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_optional(pool)
            .await?;
    Ok(role.flatten().as_deref() == Some("admin"))
}

#[derive(Debug, Serialize)]
pub struct SetupStatus {
    pub needs_setup: bool,
    pub org_name: String,
}

/// `GET /setup/status`: is this a brand-new organization, and what is it called?
pub async fn setup_status(State(state): State<AppState>) -> Result<Json<SetupStatus>, AppError> {
    let org_name: String = sqlx::query_scalar("SELECT org_name FROM org_settings WHERE id = true")
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(SetupStatus {
        needs_setup: staff_count(&state.pool).await? == 0,
        org_name,
    }))
}

#[derive(Debug, Deserialize)]
pub struct SetupRequest {
    /// Renamed from the old `town_name` field when the product moved to
    /// organization wording. The old field name is still accepted for one
    /// release so existing clients keep working; remove the alias after that.
    #[serde(alias = "town_name")]
    pub org_name: String,
    pub name: String,
    pub email: String,
    pub password: String,
}

/// `POST /setup`: create the first admin, once, and sign them in. Like the
/// first-run role routes, only for this computer and the local network.
pub async fn setup(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<SetupRequest>,
) -> Result<Response, AppError> {
    let visitor = crate::lockout::request_ip(&headers, Some(peer.ip()), &state.trusted_proxies);
    if !visitor.parse().is_ok_and(crate::role::peer_allowed) {
        return Err(crate::lockout::local_refusal(&visitor));
    }
    let org_name = body.org_name.trim();
    let name = body.name.trim();
    let email = normalize_email(&body.email);
    if org_name.is_empty() {
        return Err(AppError::BadRequest("organization name is required".into()));
    }
    if name.is_empty() {
        return Err(AppError::BadRequest("your name is required".into()));
    }
    if !valid_email(&email) {
        return Err(AppError::BadRequest("enter a valid email address".into()));
    }
    validate_password(&body.password)?;
    let password_hash = auth::hash_password(&body.password).map_err(|_| AppError::Forbidden)?;

    let mut tx = state.pool.begin().await?;
    // Serialize concurrent first-run requests so only one can win.
    sqlx::query("SELECT pg_advisory_xact_lock(918273)")
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
        .fetch_one(&mut *tx)
        .await?;
    if count > 0 {
        return Err(AppError::Conflict("setup is already complete".into()));
    }

    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role, staff_role) \
         VALUES ($1, $2, 'staff', 'admin') RETURNING id",
    )
    .bind(name)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, $2)")
        .bind(person_id)
        .bind(&password_hash)
        .execute(&mut *tx)
        .await?;
    // Staff can chat too, so the first admin gets an account like everyone else.
    sqlx::query(
        "INSERT INTO accounts (person_id, kind, status) SELECT $1, 'staff', 'active' \
         WHERE NOT EXISTS (SELECT 1 FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .execute(&mut *tx)
    .await?;
    // The first admin continues with the remaining wizard steps (2 to 7).
    sqlx::query(
        "UPDATE org_settings SET org_name = $1, setup_step = 2, \
             setup_completed_at = NULL, updated_at = now() WHERE id = true",
    )
    .bind(org_name)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let token = auth::create_session(&state.pool, person_id)
        .await
        .map_err(|_| AppError::Forbidden)?;
    let me = MeResponse::load(&state.pool, person_id).await?;
    Ok(with_session_cookie(me, &token, state.cookie_secure))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct StaffRow {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub staff_role: Option<String>,
    pub last_sign_in: Option<DateTime<Utc>>,
    /// Two-step sign-in is turned on for this staff member.
    pub two_step_enabled: bool,
    /// The account is locked until this moment after repeated wrong passwords.
    pub locked_until: Option<DateTime<Utc>>,
}

/// `GET /admin/staff` (admin session): staff members and their last sign-in.
pub async fn list(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<Vec<StaffRow>>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let rows = sqlx::query_as::<_, StaffRow>(
        "SELECT p.id, p.display_name, p.email, p.staff_role, \
                (SELECT max(s.created_at) FROM sessions s WHERE s.person_id = p.id) \
                    AS last_sign_in, \
                EXISTS (SELECT 1 FROM staff_two_step t \
                        WHERE t.person_id = p.id AND t.confirmed_at IS NOT NULL) \
                    AS two_step_enabled, \
                (SELECT l.until FROM login_lockouts l \
                 WHERE l.scope = 'account' AND l.key = lower(p.email) AND l.until > now() \
                 LIMIT 1) AS locked_until \
         FROM people p JOIN staff_credentials c ON c.person_id = p.id \
         ORDER BY p.display_name, p.email",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct InviteRequest {
    pub email: String,
    #[serde(default)]
    pub role: Option<String>,
    /// Also email the link now (requires email to be set up).
    #[serde(default)]
    pub email_invite: bool,
    /// The dashboard's origin, used in the emailed link.
    #[serde(default)]
    pub invite_base: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InviteResponse {
    /// The plaintext invite token: returned once and never stored.
    pub token: String,
    pub email: String,
    pub role: String,
    pub expires_at: DateTime<Utc>,
    pub email_sent: bool,
    pub email_error: Option<String>,
}

fn clean_role(role: Option<String>) -> Result<String, AppError> {
    match role.as_deref().unwrap_or("staff") {
        "admin" => Ok("admin".into()),
        "staff" => Ok("staff".into()),
        other => Err(AppError::BadRequest(format!("unknown role {other}"))),
    }
}

async fn insert_invite(
    pool: &PgPool,
    email: &str,
    role: &str,
    created_by: Uuid,
) -> Result<InviteResponse, AppError> {
    let (token, hash) = new_invite_token();
    let expires_at = Utc::now() + Duration::days(INVITE_TTL_DAYS);
    sqlx::query(
        "INSERT INTO staff_invites (token_hash, email, role, created_by, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&hash)
    .bind(email)
    .bind(role)
    .bind(created_by)
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(InviteResponse {
        token,
        email: email.to_string(),
        role: role.to_string(),
        expires_at,
        email_sent: false,
        email_error: None,
    })
}

/// `POST /admin/staff` (admin session): make a one-time invite link.
pub async fn invite(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<InviteRequest>,
) -> Result<(axum::http::StatusCode, Json<InviteResponse>), AppError> {
    require_admin(&state.pool, &staff).await?;
    let email = normalize_email(&body.email);
    if !valid_email(&email) {
        return Err(AppError::BadRequest("enter a valid email address".into()));
    }
    let role = clean_role(body.role)?;
    refuse_shut_out(&state.pool, &email).await?;
    refuse_losing_only_admin(&mut *state.pool.acquire().await?, &email, &role).await?;
    let mut invite = insert_invite(&state.pool, &email, &role, staff.id).await?;
    if let Some(base) = body.invite_base.as_deref() {
        crate::email::remember_origin(&state.pool, base).await?;
    }
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::STAFF_INVITED,
        None,
        Some(&email),
        serde_json::json!({ "role": role }),
    )
    .await;
    if body.email_invite {
        let base = body
            .invite_base
            .as_deref()
            .and_then(crate::email::valid_base_url)
            .ok_or_else(|| AppError::BadRequest("invite_base must be a valid URL".into()))?;
        if !crate::email::configured(&state.pool).await? {
            return Err(AppError::BadRequest(
                "Email is not set up. Copy the link and send it yourself.".into(),
            ));
        }
        let text = format!(
            "You have been invited to join the staff of this organization's AI service.\n\n\
             Open this link to choose your name and a password:\n\
             {base}/accept-invite/{}\n\n\
             The link works once and lasts 7 days.\n",
            invite.token
        );
        match crate::email::send(&state, &email, "Your staff invitation", &text).await {
            Ok(()) => invite.email_sent = true,
            Err(error) => {
                tracing::warn!(%error, "staff invite email was not sent");
                invite.email_error = Some(error.to_string());
            }
        }
    }
    Ok((axum::http::StatusCode::CREATED, Json(invite)))
}

/// `POST /admin/staff/:id/reset` (admin session): a fresh password link.
pub async fn reset(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(id): Path<Uuid>,
) -> Result<(axum::http::StatusCode, Json<InviteResponse>), AppError> {
    require_admin(&state.pool, &staff).await?;
    let target: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT email, staff_role FROM people WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let (email, role) = target.ok_or(AppError::PersonNotFound)?;
    let email = email.ok_or_else(|| AppError::BadRequest("staff member has no email".into()))?;
    let role = role.unwrap_or_else(|| "staff".into());
    let invite = insert_invite(&state.pool, &email, &role, staff.id).await?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::STAFF_PASSWORD_RESET,
        Some(id),
        Some(&email),
        serde_json::json!({}),
    )
    .await;
    Ok((axum::http::StatusCode::CREATED, Json(invite)))
}

/// `POST /admin/staff/:id/unlock` (admin session): clear a password lockout.
pub async fn unlock(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, AppError> {
    require_admin(&state.pool, &staff).await?;
    let target: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT display_name, email FROM people WHERE id = $1 AND role = 'staff'")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let (display_name, email) = target.ok_or(AppError::PersonNotFound)?;
    let email = email.ok_or_else(|| AppError::BadRequest("staff member has no email".into()))?;
    crate::lockout::clear(&state.pool, "account", &crate::lockout::account_key(&email)).await?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::UNLOCKED,
        Some(id),
        Some(&display_name),
        serde_json::json!({}),
    )
    .await;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// Stop every other open invite for an address: its link no longer works.
/// `keep` is the invite being accepted. The expiry is set far in the past so
/// that an accept already running sees it as closed too.
pub(crate) async fn close_open_invites(
    tx: &mut sqlx::PgConnection,
    email: &str,
    keep: Uuid,
) -> Result<(), sqlx::Error> {
    for statement in [
        "UPDATE member_invites SET cancelled_at = now() \
         WHERE lower(email) = lower($1) AND id <> $2 AND used_at IS NULL \
           AND cancelled_at IS NULL",
        "UPDATE staff_invites SET expires_at = 'epoch' \
         WHERE lower(email) = lower($1) AND id <> $2 AND used_at IS NULL",
    ] {
        sqlx::query(statement)
            .bind(email)
            .bind(keep)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// A paused or removed person cannot be invited: the invite would delete their
/// unlocked chats and they still could not sign in.
pub(crate) async fn refuse_shut_out<'e>(
    db: impl sqlx::PgExecutor<'e>,
    email: &str,
) -> Result<(), AppError> {
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM people WHERE lower(email) = lower($1)")
            .bind(email)
            .fetch_optional(db)
            .await?;
    let why = match status.as_deref() {
        Some("suspended") => {
            "This person is paused. Restore them on the People screen first. Nothing was changed."
        }
        _ => return Ok(()),
    };
    Err(AppError::Conflict(why.into()))
}

/// The one rule for an invite link at accept time: its maker is still staff
/// here and may still make such a link. A link with no known maker is refused.
pub(crate) async fn maker_may<'e>(
    db: impl sqlx::PgExecutor<'e>,
    created_by: Option<Uuid>,
    admin_only: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM people p \
             JOIN staff_credentials c ON c.person_id = p.id \
             WHERE p.id = $1 AND p.role = 'staff' AND p.status = 'active' \
               AND (NOT $2 OR p.staff_role = 'admin'))",
    )
    .bind(created_by)
    .bind(admin_only)
    .fetch_one(db)
    .await
}

/// What removing a person does, staff and members alike: the address moves
/// aside, so that it can be used for a new, empty account; open links to it
/// close; and every way in ends. Chats and receipts stay with the removed
/// person. False when the person was removed already.
pub(crate) async fn shut_for_good(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    person_id: Uuid,
    email: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let changed = sqlx::query(
        "UPDATE people SET status = 'removed', former_email = email, email = NULL \
         WHERE id = $1 AND status <> 'removed'",
    )
    .bind(person_id)
    .execute(&mut **tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(false);
    }
    if let Some(email) = email {
        close_open_invites(tx, email, Uuid::nil()).await?;
    }
    for statement in [
        "DELETE FROM sessions WHERE person_id = $1",
        "DELETE FROM staff_credentials WHERE person_id = $1",
        "DELETE FROM member_credentials WHERE person_id = $1",
        "DELETE FROM staff_two_step WHERE person_id = $1",
        "DELETE FROM staff_recovery_codes WHERE person_id = $1",
        "DELETE FROM login_challenges WHERE person_id = $1",
        "DELETE FROM password_resets WHERE person_id = $1",
        "DELETE FROM tool_api_keys WHERE person_id = $1",
        "UPDATE encrypted_keys SET revoked_at = now() WHERE revoked_at IS NULL \
             AND account_id IN (SELECT id FROM accounts WHERE person_id = $1)",
    ] {
        sqlx::query(statement)
            .bind(person_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(true)
}

/// A guest who is given a member or staff account stops being a guest: the
/// account loses the guest kind, so the guest limit no longer applies, and the
/// guest window is closed, so its end does not touch them. Receipts stay.
pub(crate) async fn end_guest_stay(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    person_id: Uuid,
    role: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE accounts SET kind = $2 WHERE person_id = $1 AND kind = 'guest'")
        .bind(person_id)
        .bind(role)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE people SET role = $2 WHERE id = $1 AND role = 'guest'")
        .bind(person_id)
        .bind(role)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "WITH ended AS ( \
             UPDATE guests SET expired_at = now() \
             WHERE guest_person_id = $1 AND expired_at IS NULL RETURNING id) \
         INSERT INTO guest_ledger (guest_id, event, detail) \
         SELECT id, 'expired', 'given a ' || $2 || ' account' FROM ended",
    )
    .bind(person_id)
    .bind(role)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A staff invite sets the role of the address it names: it must not turn the
/// only admin into plain staff.
async fn refuse_losing_only_admin(
    db: &mut sqlx::PgConnection,
    email: &str,
    role: &str,
) -> Result<(), AppError> {
    if role == "admin" {
        return Ok(());
    }
    let only: Option<bool> = sqlx::query_scalar(
        "SELECT count(*) = 1 AND bool_or(lower(p.email) = lower($1)) \
         FROM people p JOIN staff_credentials c ON c.person_id = p.id \
         WHERE p.staff_role = 'admin' AND p.role = 'staff' AND p.status = 'active'",
    )
    .bind(email)
    .fetch_one(db)
    .await?;
    if only == Some(true) {
        return Err(AppError::Conflict(
            "This is the only admin. Make another admin first. Nothing was changed.".into(),
        ));
    }
    Ok(())
}

/// `DELETE /admin/staff/:id` (admin session). Refuses to remove you or the
/// last admin. The person is kept as removed, with their chats and receipts
/// (the retention rule still applies to the chats); every way in is deleted.
/// Their address is moved aside so it can be used for a new account.
pub async fn remove(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, AppError> {
    require_admin(&state.pool, &staff).await?;
    if id == staff.id {
        return Err(AppError::Conflict(
            "you cannot remove your own account".into(),
        ));
    }
    let mut tx = state.pool.begin().await?;
    // One removal at a time, so that the counts below stay true until commit.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('staff-removal')::bigint)")
        .execute(&mut *tx)
        .await?;
    // Again here: the caller may have been removed while waiting.
    if !maker_may(&mut *tx, Some(staff.id), true).await? {
        return Err(AppError::Forbidden);
    }
    let target: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT display_name, staff_role, email FROM people \
         WHERE id = $1 AND status <> 'removed'",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let (target_name, target_role, email) = target.ok_or(AppError::PersonNotFound)?;
    if target_role.as_deref() == Some("admin") {
        let admins: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM people p JOIN staff_credentials c ON c.person_id = p.id \
             WHERE p.staff_role = 'admin'",
        )
        .fetch_one(&mut *tx)
        .await?;
        if admins <= 1 {
            return Err(AppError::BadRequest(
                "you cannot remove the last admin".into(),
            ));
        }
    }
    if !shut_for_good(&mut tx, id, email.as_deref()).await? {
        return Err(AppError::PersonNotFound);
    }
    // What they made and nobody has used yet stops working with them. A guest
    // who already joined keeps their access.
    for statement in [
        "UPDATE staff_invites SET expires_at = 'epoch' \
         WHERE created_by = $1 AND used_at IS NULL",
        "UPDATE member_invites SET cancelled_at = now() \
         WHERE created_by = $1 AND used_at IS NULL AND cancelled_at IS NULL",
        "UPDATE guests SET expires_at = 'epoch' \
         WHERE invited_by = $1 AND redeemed_at IS NULL",
    ] {
        sqlx::query(statement).bind(id).execute(&mut *tx).await?;
    }
    let reason = match email.as_deref() {
        Some(email) => format!("removed from staff; address was {email}"),
        None => "removed from staff".into(),
    };
    sqlx::query(
        "INSERT INTO records_log \
         (action, person_id, person_name, staff_id, staff_name, reason, chat_count) \
         VALUES ('staff_removed', $1, $2, $3, $4, $5, \
                 (SELECT count(*) FROM chats WHERE person_id = $1))",
    )
    .bind(id)
    .bind(&target_name)
    .bind(staff.id)
    .bind(&staff.display_name)
    .bind(&reason)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::STAFF_REMOVED,
        Some(id),
        Some(&target_name),
        serde_json::json!({ "address": email }),
    )
    .await;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct AcceptInviteRequest {
    pub token: String,
    pub name: String,
    pub password: String,
}

/// `POST /auth/accept-invite`: set a name and password, then sign in. A person
/// with two-step sign-in on gets the second step instead of a session.
pub async fn accept_invite(
    State(state): State<AppState>,
    Json(body): Json<AcceptInviteRequest>,
) -> Result<Response, AppError> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("your name is required".into()));
    }
    validate_password(&body.password)?;
    if body.token.trim().is_empty() {
        return Err(AppError::BadRequest("invite link is missing".into()));
    }
    let hash = Sha256::digest(body.token.trim().as_bytes()).to_vec();
    let password_hash = auth::hash_password(&body.password).map_err(|_| AppError::Forbidden)?;

    let mut tx = state.pool.begin().await?;
    // The lock that removals take, first: a role can change here, and the
    // count of admins below must stay true until commit.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('staff-removal')::bigint)")
        .execute(&mut *tx)
        .await?;
    let invite: Option<(Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, email, role, created_by FROM staff_invites \
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() \
         FOR UPDATE",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let (invite_id, email, role, created_by) = invite
        .ok_or_else(|| AppError::BadRequest("this invite link is invalid or has expired".into()))?;
    if !maker_may(&mut *tx, created_by, true).await? {
        return Err(AppError::BadRequest(
            "this invite link is invalid or has expired".into(),
        ));
    }
    sqlx::query("UPDATE staff_invites SET used_at = now() WHERE id = $1")
        .bind(invite_id)
        .execute(&mut *tx)
        .await?;
    refuse_losing_only_admin(&mut tx, &email, &role).await?;
    close_open_invites(&mut tx, &email, invite_id).await?;

    // Find out whether this email already belongs to a person before the
    // upsert rewrites the row. Accepting a staff invite or staff reset for an
    // existing person resets their password, so their unlocked chats must go.
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM people WHERE lower(email) = lower($1) FOR UPDATE")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
    refuse_shut_out(&mut *tx, &email).await?;
    // Only a link made after this person existed may set their password.
    if let Some(person_id) = existing {
        let made_after: bool = sqlx::query_scalar(
            "SELECT i.created_at >= p.created_at FROM staff_invites i, people p \
             WHERE i.id = $1 AND p.id = $2",
        )
        .bind(invite_id)
        .bind(person_id)
        .fetch_one(&mut *tx)
        .await?;
        if !made_after {
            return Err(AppError::BadRequest(
                "this invite link is invalid or has expired".into(),
            ));
        }
    }
    crate::chat_lock::mark_before_staff(&mut tx, &email).await?;

    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role, staff_role) \
         VALUES ($1, $2, 'staff', $3) \
         ON CONFLICT (email) DO UPDATE \
         SET display_name = EXCLUDED.display_name, role = 'staff', \
             staff_role = EXCLUDED.staff_role \
         RETURNING id",
    )
    .bind(name)
    .bind(&email)
    .bind(&role)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, $2) \
         ON CONFLICT (person_id) DO UPDATE \
         SET password_hash = EXCLUDED.password_hash, updated_at = now()",
    )
    .bind(person_id)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;
    if existing.is_some() {
        crate::records::reset_person_chats_for_invite(&mut tx, person_id, name, created_by).await?;
        end_guest_stay(&mut tx, person_id, "staff").await?;
    }
    // Staff can chat too, so every staff member gets an account.
    sqlx::query(
        "INSERT INTO accounts (person_id, kind, status) SELECT $1, 'staff', 'active' \
         WHERE NOT EXISTS (SELECT 1 FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    if crate::two_step::enabled(&state.pool, person_id).await {
        let challenge = crate::two_step::create_challenge(&state.pool, person_id).await?;
        return Ok(crate::two_step::challenge_response(&challenge));
    }
    let token = auth::create_session(&state.pool, person_id)
        .await
        .map_err(|_| AppError::Forbidden)?;
    let me = MeResponse::load(&state.pool, person_id).await?;
    Ok(with_session_cookie(me, &token, state.cookie_secure))
}
