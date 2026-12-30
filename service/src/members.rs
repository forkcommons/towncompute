//! Member sign-in, one-time member invites and the `/me` routes (R1).
//!
//! Members sign in with an email and password (Argon2id, like staff). Staff
//! create a one-time invite link (7 days) where the member sets a password.
//! Guests redeem a guest invite and get a session directly.

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Datelike, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounts::{normalize_email, require_admin, valid_email};
use crate::allowance::period_start_for;
use crate::auth::{self, Session, StaffSession};
use crate::email;
use crate::{AppError, AppState};

const INVITE_TTL_DAYS: i64 = 7;
const RESET_TTL_HOURS: i64 = 1;
const MIN_PASSWORD_LEN: usize = 8;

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

#[derive(Debug, Deserialize)]
pub struct InviteRequest {
    pub email: String,
    #[serde(default)]
    pub display_name: Option<String>,
    /// Also email the link now (requires email to be set up).
    #[serde(default)]
    pub email_invite: bool,
    /// The dashboard's origin, e.g. `https://chat.example.org`, used in the link.
    #[serde(default)]
    pub invite_base: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InviteResponse {
    pub id: Uuid,
    /// The plaintext invite token: returned once and never stored.
    pub token: String,
    pub email: String,
    pub expires_at: DateTime<Utc>,
    /// True when the invite was emailed as well as returned.
    pub email_sent: bool,
    /// Why the email did not go out, when it was asked for and failed.
    pub email_error: Option<String>,
}

fn invite_link(base: &str, token: &str) -> String {
    format!("{base}/accept-member-invite/{token}")
}

fn invite_email_text(base: &str, token: &str) -> String {
    format!(
        "You have been invited to chat with this organization's AI.\n\n\
         Open this link to choose your name and a password:\n{}\n\n\
         The link works once and lasts 7 days.\n",
        invite_link(base, token)
    )
}

/// `POST /admin/members/invite` (staff session): make a one-time member invite.
pub async fn invite(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<InviteRequest>,
) -> Result<(axum::http::StatusCode, Json<InviteResponse>), AppError> {
    let email = normalize_email(&body.email);
    if !valid_email(&email) {
        return Err(AppError::BadRequest("enter a valid email address".into()));
    }
    // A member invite must never be a way to reach an existing person: a
    // plain staff account could otherwise mint an invite for an admin's
    // address and rewrite that person when it is accepted. Only an admin may
    // invite an address that already belongs to someone.
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM people WHERE lower(email) = lower($1)")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await?;
    if existing.is_some() {
        require_admin(&state.pool, &staff).await?;
        crate::accounts::refuse_shut_out(&state.pool, &email).await?;
    }
    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let base = match body.invite_base.as_deref() {
        Some(value) => Some(
            email::valid_base_url(value)
                .ok_or_else(|| AppError::BadRequest("invite_base must be a valid URL".into()))?,
        ),
        None => None,
    };
    if body.email_invite {
        if base.is_none() {
            return Err(AppError::BadRequest(
                "invite_base is required to email the invite".into(),
            ));
        }
        if !email::configured(&state.pool).await? {
            return Err(AppError::BadRequest(
                "Email is not set up. Copy the link and send it yourself.".into(),
            ));
        }
    }
    let (token, hash) = new_invite_token();
    let expires_at = Utc::now() + Duration::days(INVITE_TTL_DAYS);
    let invite_id: Uuid = sqlx::query_scalar(
        "INSERT INTO member_invites (token_hash, email, display_name, created_by, expires_at) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(&hash)
    .bind(&email)
    .bind(&display_name)
    .bind(staff.id)
    .bind(expires_at)
    .fetch_one(&state.pool)
    .await?;
    // Only an admin may teach the hub its web address. A plain staff invite
    // still works, but does not remember the origin.
    if let Some(base) = base.as_deref() {
        if crate::accounts::is_admin(&state.pool, &staff).await? {
            email::remember_origin(&state.pool, base).await?;
        }
    }

    let mut email_sent = false;
    let mut email_error = None;
    if body.email_invite {
        if let Some(base) = base.as_deref() {
            match email::send(
                &state,
                &email,
                "Your invitation to chat",
                &invite_email_text(base, &token),
            )
            .await
            {
                Ok(()) => {
                    email_sent = true;
                    let _ =
                        sqlx::query("UPDATE member_invites SET emailed_at = now() WHERE id = $1")
                            .bind(invite_id)
                            .execute(&state.pool)
                            .await;
                }
                Err(error) => {
                    // The invite exists and the link is still returned; staff
                    // copy it themselves when the email could not go out.
                    tracing::warn!(%error, "invite email was not sent");
                    email_error = Some(error.to_string());
                }
            }
        }
    }

    Ok((
        axum::http::StatusCode::CREATED,
        Json(InviteResponse {
            id: invite_id,
            token,
            email,
            expires_at,
            email_sent,
            email_error,
        }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct EmailInviteRequest {
    pub token: String,
    #[serde(default)]
    pub invite_base: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct OkResponse {
    pub ok: bool,
}

/// `POST /admin/members/invite/email` (staff session): email an invite that was
/// just made. The dashboard still holds the plaintext token.
pub async fn email_invite(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<EmailInviteRequest>,
) -> Result<Json<OkResponse>, AppError> {
    let base = body
        .invite_base
        .as_deref()
        .and_then(email::valid_base_url)
        .ok_or_else(|| AppError::BadRequest("invite_base must be a valid URL".into()))?;
    let hash = Sha256::digest(body.token.trim().as_bytes()).to_vec();
    let found: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, email FROM member_invites \
         WHERE token_hash = $1 AND used_at IS NULL AND cancelled_at IS NULL \
           AND expires_at > now()",
    )
    .bind(&hash)
    .fetch_optional(&state.pool)
    .await?;
    let (invite_id, email_address) =
        found.ok_or_else(|| AppError::BadRequest("this invite has expired".into()))?;
    if crate::accounts::is_admin(&state.pool, &staff).await? {
        email::remember_origin(&state.pool, &base).await?;
    }
    email::send(
        &state,
        &email_address,
        "Your invitation to chat",
        &invite_email_text(&base, body.token.trim()),
    )
    .await?;
    sqlx::query("UPDATE member_invites SET emailed_at = now() WHERE id = $1")
        .bind(invite_id)
        .execute(&state.pool)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PendingInviteRow {
    pub id: Uuid,
    pub email: String,
    pub display_name: Option<String>,
    pub sent_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// True when the invite was sent by email at least once.
    pub emailed: bool,
}

/// `GET /admin/members/invites` (staff session): invites that were sent but not
/// accepted, cancelled or expired. Someone who already has a person row is
/// never listed: that invite was accepted (or the person was added another way).
pub async fn list_invites(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<PendingInviteRow>>, AppError> {
    let rows = sqlx::query_as::<_, PendingInviteRow>(
        "SELECT i.id, i.email, i.display_name, i.created_at AS sent_at, i.expires_at, \
                (i.emailed_at IS NOT NULL) AS emailed \
         FROM member_invites i \
         WHERE i.used_at IS NULL AND i.cancelled_at IS NULL AND i.expires_at > now() \
           AND NOT EXISTS ( \
               SELECT 1 FROM people p WHERE lower(p.email) = lower(i.email) \
           ) \
         ORDER BY i.created_at DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize, Default)]
pub struct ResendInviteRequest {
    #[serde(default)]
    pub invite_base: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ResendInviteResponse {
    pub id: Uuid,
    /// The new plaintext token: returned once and never stored.
    pub token: String,
    pub email: String,
    pub expires_at: DateTime<Utc>,
    pub email_sent: bool,
    pub email_error: Option<String>,
}

/// `POST /admin/members/invites/:id/resend` (staff session): a new token for the
/// same invite. The old link stops working at once. Emails the new link when
/// email is set up; otherwise the caller copies the returned link.
pub async fn resend_invite(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(invite_id): Path<Uuid>,
    Json(body): Json<ResendInviteRequest>,
) -> Result<Json<ResendInviteResponse>, AppError> {
    let base = match body.invite_base.as_deref() {
        Some(value) => Some(
            email::valid_base_url(value)
                .ok_or_else(|| AppError::BadRequest("invite_base must be a valid URL".into()))?,
        ),
        None => None,
    };
    // The new token is returned to the caller, so the rule of `invite` holds
    // here too: an address that belongs to a person needs an admin.
    let person_email: Option<String> = sqlx::query_scalar(
        "SELECT i.email FROM member_invites i \
         JOIN people p ON lower(p.email) = lower(i.email) WHERE i.id = $1",
    )
    .bind(invite_id)
    .fetch_optional(&state.pool)
    .await?;
    if let Some(address) = person_email {
        require_admin(&state.pool, &staff).await?;
        crate::accounts::refuse_shut_out(&state.pool, &address).await?;
    }
    let (token, hash) = new_invite_token();
    let expires_at = Utc::now() + Duration::days(INVITE_TTL_DAYS);
    // `created_by` and `created_at` say who made the current link, and when.
    let row: Option<(String,)> = sqlx::query_as(
        "UPDATE member_invites SET token_hash = $2, created_at = now(), \
             expires_at = $3, emailed_at = NULL, created_by = $4 \
         WHERE id = $1 AND used_at IS NULL AND cancelled_at IS NULL \
           AND expires_at > now() \
         RETURNING email",
    )
    .bind(invite_id)
    .bind(&hash)
    .bind(expires_at)
    .bind(staff.id)
    .fetch_optional(&state.pool)
    .await?;
    let (email_address,) = row.ok_or_else(|| {
        AppError::NotFound("this invite is no longer waiting to be accepted".into())
    })?;
    if let Some(base) = base.as_deref() {
        if crate::accounts::is_admin(&state.pool, &staff).await? {
            email::remember_origin(&state.pool, base).await?;
        }
    }

    let mut email_sent = false;
    let mut email_error = None;
    if let Some(base) = base.as_deref() {
        if email::configured(&state.pool).await? {
            match email::send(
                &state,
                &email_address,
                "Your invitation to chat",
                &invite_email_text(base, &token),
            )
            .await
            {
                Ok(()) => {
                    email_sent = true;
                    let _ =
                        sqlx::query("UPDATE member_invites SET emailed_at = now() WHERE id = $1")
                            .bind(invite_id)
                            .execute(&state.pool)
                            .await;
                }
                Err(error) => {
                    tracing::warn!(%error, "resent invite email was not sent");
                    email_error = Some(error.to_string());
                }
            }
        }
    }

    Ok(Json(ResendInviteResponse {
        id: invite_id,
        token,
        email: email_address,
        expires_at,
        email_sent,
        email_error,
    }))
}

/// `POST /admin/members/invites/:id/cancel` (staff session): the link stops
/// working; nothing is deleted.
pub async fn cancel_invite(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(invite_id): Path<Uuid>,
) -> Result<Json<OkResponse>, AppError> {
    let result = sqlx::query(
        "UPDATE member_invites SET cancelled_at = now() \
         WHERE id = $1 AND used_at IS NULL AND cancelled_at IS NULL AND expires_at > now()",
    )
    .bind(invite_id)
    .execute(&state.pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "this invite is no longer waiting to be accepted".into(),
        ));
    }
    Ok(Json(OkResponse { ok: true }))
}

#[derive(Debug, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
    #[serde(default)]
    pub invite_base: Option<String>,
}

const BACKUP_CODE_WARNING: &str = "\
    WARNING: You will need your backup code to open your old chats. \
    Without it they are gone forever.\n\
    ADVERTENCIA: Necesitarás tu código de respaldo para abrir tus chats anteriores. \
    Sin él se pierden para siempre.\n\n";

/// `POST /auth/forgot-password`: email a one-time reset link. The answer is the
/// same whether or not the email belongs to anyone.
pub async fn forgot_password(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<ForgotPasswordRequest>,
) -> Result<Json<OkResponse>, AppError> {
    let ok = Json(OkResponse { ok: true });
    let email_address = normalize_email(&body.email);
    if !valid_email(&email_address) {
        return Ok(ok);
    }
    // A public, unauthenticated endpoint that sends mail. Limit per address
    // and per email so one caller cannot flood a mailbox or build unlimited
    // reset rows. Over the limit the answer is the same quiet `ok`.
    let now = Utc::now();
    let ip_key = crate::lockout::request_ip(&headers, Some(peer.ip()), &state.trusted_proxies);
    let ip_ok = crate::lockout::allow(&state.pool, "forgot_ip", &ip_key, 10, 15, now).await?;
    let email_ok =
        crate::lockout::allow(&state.pool, "forgot_email", &email_address, 3, 15, now).await?;
    if !ip_ok || !email_ok {
        return Ok(ok);
    }
    // Without email set up there is nothing to send; staff can still reset a
    // member from the dashboard.
    if !email::configured(&state.pool).await? {
        return Ok(ok);
    }
    let Some(base) = email::trusted_origin(&state.pool, body.invite_base.as_deref()).await? else {
        return Ok(ok);
    };
    // Only staff and members have passwords. A guest must not be able to
    // reset a password and turn a 60-day guest window into a permanent
    // account.
    let person: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, status FROM people \
         WHERE lower(email) = lower($1) AND role IN ('staff', 'member') LIMIT 1",
    )
    .bind(&email_address)
    .fetch_optional(&state.pool)
    .await?;
    let Some((person_id, status)) = person else {
        return Ok(ok);
    };
    if status != "active" {
        return Ok(ok);
    }
    let (token, hash) = new_invite_token();
    let expires_at = Utc::now() + Duration::hours(RESET_TTL_HOURS);
    sqlx::query(
        "INSERT INTO password_resets (person_id, token_hash, expires_at) VALUES ($1, $2, $3)",
    )
    .bind(person_id)
    .bind(&hash)
    .bind(expires_at)
    .execute(&state.pool)
    .await?;
    // Someone whose saved chats are locked needs the code after the reset.
    let has_lock: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM chat_keys WHERE person_id = $1)")
            .bind(person_id)
            .fetch_one(&state.pool)
            .await?;
    let warning = if has_lock { BACKUP_CODE_WARNING } else { "" };
    let text = format!(
        "Someone asked to reset your password for this organization's AI chat.\n\n\
         {warning}\
         Open this link to choose a new password:\n{base}/reset-password/{token}\n\n\
         The link works once and lasts 1 hour. If you did not ask, ignore this email.\n"
    );
    if let Err(error) = email::send(&state, &email_address, "Reset your password", &text).await {
        tracing::warn!(%error, "password reset email was not sent");
    }
    Ok(ok)
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
}

/// `POST /auth/reset-password`: set a new password from a one-time link and
/// sign every old session out.
pub async fn reset_password(
    State(state): State<AppState>,
    Json(body): Json<ResetPasswordRequest>,
) -> Result<Json<OkResponse>, AppError> {
    validate_password(&body.password)?;
    if body.token.trim().is_empty() {
        return Err(AppError::BadRequest("reset link is missing".into()));
    }
    let hash = Sha256::digest(body.token.trim().as_bytes()).to_vec();
    let password_hash = auth::hash_password(&body.password).map_err(|_| AppError::Forbidden)?;

    let mut tx = state.pool.begin().await?;
    let person: Option<Uuid> = sqlx::query_scalar(
        "SELECT person_id FROM password_resets \
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() FOR UPDATE",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let person_id = person
        .ok_or_else(|| AppError::BadRequest("this reset link is invalid or has expired".into()))?;
    // Belt and braces for a link that somehow exists for a guest: a guest
    // never gets a password credential.
    let role: Option<String> = sqlx::query_scalar("SELECT role FROM people WHERE id = $1")
        .bind(person_id)
        .fetch_optional(&mut *tx)
        .await?;
    if !matches!(role.as_deref(), Some("staff") | Some("member")) {
        return Err(AppError::BadRequest(
            "this reset link is invalid or has expired".into(),
        ));
    }
    sqlx::query("UPDATE password_resets SET used_at = now() WHERE token_hash = $1")
        .bind(&hash)
        .execute(&mut *tx)
        .await?;
    let is_staff: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM staff_credentials WHERE person_id = $1)")
            .bind(person_id)
            .fetch_one(&mut *tx)
            .await?;
    if is_staff {
        sqlx::query(
            "UPDATE staff_credentials SET password_hash = $2, updated_at = now() \
             WHERE person_id = $1",
        )
        .bind(person_id)
        .bind(&password_hash)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO member_credentials (person_id, password_hash) VALUES ($1, $2) \
             ON CONFLICT (person_id) DO UPDATE \
             SET password_hash = EXCLUDED.password_hash, updated_at = now()",
        )
        .bind(person_id)
        .bind(&password_hash)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("DELETE FROM sessions WHERE person_id = $1")
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    // A right reset link proves control of the mailbox, so it also lifts a
    // wrong-password lock. The link itself works during a lock.
    let email: Option<String> = sqlx::query_scalar("SELECT email FROM people WHERE id = $1")
        .bind(person_id)
        .fetch_optional(&state.pool)
        .await?
        .flatten();
    if let Some(email) = email {
        let _ = crate::lockout::clear(&state.pool, "account", &crate::lockout::account_key(&email))
            .await;
    }
    Ok(Json(OkResponse { ok: true }))
}

/// `POST /auth/check-token`: is this one-time link still usable? The invite
/// pages ask before showing a form, so an expired link is one plain sentence.
///
/// The body is parsed by hand rather than with `Json<T>`: axum's rejection
/// echoes the serde error, including field names. A malformed body gets one
/// plain 400 instead.
pub async fn check_token(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, Response> {
    let bad_request = || crate::error_response(axum::http::StatusCode::BAD_REQUEST, "bad request");
    let body: serde_json::Value = serde_json::from_slice(&body).map_err(|_| bad_request())?;
    let token = body
        .get("token")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(bad_request)?
        .trim();
    let kind = body
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(bad_request)?;
    if token.is_empty() {
        return Ok(Json(serde_json::json!({ "valid": false })));
    }
    let hash = Sha256::digest(token.as_bytes()).to_vec();
    let query = match kind {
        "staff" => {
            "SELECT EXISTS (SELECT 1 FROM staff_invites \
             WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now())"
        }
        "reset" => {
            "SELECT EXISTS (SELECT 1 FROM password_resets \
             WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now())"
        }
        "member" => {
            "SELECT EXISTS (SELECT 1 FROM member_invites \
             WHERE token_hash = $1 AND used_at IS NULL AND cancelled_at IS NULL \
               AND expires_at > now())"
        }
        _ => return Err(bad_request()),
    };
    let valid: bool = sqlx::query_scalar(query)
        .bind(&hash)
        .fetch_one(&state.pool)
        .await
        .unwrap_or(false);
    if !valid || kind == "reset" {
        return Ok(Json(serde_json::json!({ "valid": valid })));
    }
    // Whoever holds an invite link can use it, so the page may know whose it is
    // and whether that person's old chats will need a backup code.
    let table = if kind == "staff" {
        "staff_invites"
    } else {
        "member_invites"
    };
    let invited: Option<(String, bool)> = sqlx::query_as(&format!(
        "SELECT i.email, EXISTS (SELECT 1 FROM chat_keys k JOIN people p ON p.id = k.person_id \
                                 WHERE lower(p.email) = lower(i.email) \
                                   AND k.recovery_locked IS NOT NULL) \
         FROM {table} i WHERE i.token_hash = $1"
    ))
    .bind(&hash)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);
    Ok(Json(match invited {
        Some((email, has_lock)) => {
            serde_json::json!({ "valid": true, "email": email, "has_lock": has_lock })
        }
        None => serde_json::json!({ "valid": true }),
    }))
}

#[derive(Debug, Deserialize)]
pub struct AcceptInviteRequest {
    pub token: String,
    pub name: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct AcceptedMember {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
}

/// `POST /auth/accept-member-invite`: set a name and password, then sign in.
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
    // Accepting closes the other open links of the address: one at a time, or
    // two of them wait for each other.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('staff-removal')::bigint)")
        .execute(&mut *tx)
        .await?;
    let invite: Option<(Uuid, String, Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, email, display_name, created_by FROM member_invites \
         WHERE token_hash = $1 AND used_at IS NULL AND cancelled_at IS NULL \
           AND expires_at > now() \
         FOR UPDATE",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let (invite_id, email, invited_name, created_by) = invite
        .ok_or_else(|| AppError::BadRequest("this invite link is invalid or has expired".into()))?;
    if !crate::accounts::maker_may(&mut *tx, created_by, false).await? {
        return Err(AppError::BadRequest(
            "this invite link is invalid or has expired".into(),
        ));
    }
    sqlx::query("UPDATE member_invites SET used_at = now() WHERE id = $1")
        .bind(invite_id)
        .execute(&mut *tx)
        .await?;

    let display_name = invited_name.unwrap_or_else(|| name.to_string());
    // Never rewrite an existing staff account through a member invite. A
    // plain staff person must not be able to demote an administrator by
    // inviting their address and accepting it.
    let existing: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, role FROM people WHERE lower(email) = lower($1) FOR UPDATE")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
    let person_id: Uuid = match existing {
        Some((_, role)) if role == "staff" => {
            return Err(AppError::BadRequest(
                "this email belongs to a staff account and cannot be used for a member invite"
                    .into(),
            ));
        }
        Some((person_id, _)) => {
            crate::accounts::refuse_shut_out(&mut *tx, &email).await?;
            // Only a link an admin made, or made again, after this person
            // existed may set their password.
            let made_after: bool = sqlx::query_scalar(
                "SELECT i.created_at >= p.created_at FROM member_invites i, people p \
                 WHERE i.id = $1 AND p.id = $2",
            )
            .bind(invite_id)
            .bind(person_id)
            .fetch_one(&mut *tx)
            .await?;
            if !made_after || !crate::accounts::maker_may(&mut *tx, created_by, true).await? {
                return Err(AppError::BadRequest(
                    "this invite link is invalid or has expired".into(),
                ));
            }
            // Keep the role and staff role exactly as they were.
            sqlx::query("UPDATE people SET display_name = $2 WHERE id = $1")
                .bind(person_id)
                .bind(&display_name)
                .execute(&mut *tx)
                .await?;
            // Accepting an invite for an existing person resets their
            // password. Delete their unlocked chats and end their old
            // sessions, so whoever made the invite cannot read them. Locked
            // chats stay: only the person's backup code opens them now.
            crate::records::reset_person_chats_for_invite(
                &mut tx,
                person_id,
                &display_name,
                created_by,
            )
            .await?;
            crate::accounts::end_guest_stay(&mut tx, person_id, "member").await?;
            person_id
        }
        None => {
            sqlx::query_scalar(
                "INSERT INTO people (display_name, email, role) VALUES ($1, $2, 'member') \
                 RETURNING id",
            )
            .bind(&display_name)
            .bind(&email)
            .fetch_one(&mut *tx)
            .await?
        }
    };

    crate::accounts::close_open_invites(&mut tx, &email, invite_id).await?;

    let has_account: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM accounts WHERE person_id = $1 LIMIT 1")
            .bind(person_id)
            .fetch_optional(&mut *tx)
            .await?;
    if has_account.is_none() {
        sqlx::query(
            "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active')",
        )
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        "INSERT INTO member_credentials (person_id, password_hash) VALUES ($1, $2) \
         ON CONFLICT (person_id) DO UPDATE \
         SET password_hash = EXCLUDED.password_hash, updated_at = now()",
    )
    .bind(person_id)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let token = auth::create_session(&state.pool, person_id)
        .await
        .map_err(|_| AppError::Forbidden)?;
    let mut response = Json(AcceptedMember {
        id: person_id,
        display_name,
        email: Some(email),
        role: "member".into(),
    })
    .into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        auth::session_cookie(&token, state.cookie_secure),
    );
    Ok(response)
}

#[derive(Debug, Serialize)]
pub struct MeSummary {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
    pub account_id: Option<Uuid>,
    pub account_kind: Option<String>,
    pub period_start: chrono::NaiveDate,
    pub allowance_cents: i64,
    pub topup_cents: i64,
    pub spend_cents: f64,
    pub balance_cents: i64,
    /// True when the organization enforces a cutoff at zero balance.
    pub allowance_enforced: bool,
    /// True when a monthly allowance or a top-up exists, so a balance means
    /// something. A new organization reports both false and shows no balance.
    pub allowance_set: bool,
    /// When false, the organization stores no chat history; the chat page
    /// keeps the conversation in the browser tab only.
    pub keep_chat_history: bool,
    /// True when a web search server is configured, so the chat page can show
    /// the "Search the web" toggle.
    pub web_search_available: bool,
}

/// `GET /me` (any signed-in person): profile and this period's balance.
pub async fn me(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<MeSummary>, AppError> {
    let settings = crate::allowance::Settings::load(&state.pool).await?;
    let allowance_enforced = settings.mode == "enforce";
    let keep_chat_history: bool =
        sqlx::query_scalar("SELECT keep_chat_history FROM org_settings WHERE id")
            .fetch_one(&state.pool)
            .await?;
    let account: Option<(Uuid, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, kind, created_at FROM accounts WHERE person_id = $1 \
         ORDER BY created_at LIMIT 1",
    )
    .bind(session.id)
    .fetch_optional(&state.pool)
    .await?;

    let Some((account_id, account_kind, created_at)) = account else {
        let period_start = period_start_for(1, Utc::now().fixed_offset());
        return Ok(Json(MeSummary {
            id: session.id,
            display_name: session.display_name,
            email: session.email,
            role: session.role,
            account_id: None,
            account_kind: None,
            period_start,
            allowance_cents: 0,
            topup_cents: 0,
            spend_cents: 0.0,
            balance_cents: 0,
            allowance_enforced,
            allowance_set: false,
            keep_chat_history,
            web_search_available: state.search_url.is_some(),
        }));
    };

    let join_day = created_at.date_naive().day();
    let period_start = period_start_for(join_day, Utc::now().fixed_offset());
    let next_start = period_start_for(join_day, (Utc::now() + Duration::days(32)).fixed_offset());
    let recorded: Option<i64> = sqlx::query_scalar(
        "SELECT amount_cents FROM allowance_log WHERE account_id = $1 AND period_start = $2",
    )
    .bind(account_id)
    .bind(period_start)
    .fetch_optional(&state.pool)
    .await?;
    let allowance_cents = recorded.unwrap_or(settings.monthly_allowance_cents);
    let topup_cents = crate::allowance::topup_credit(
        &state.pool,
        account_id,
        join_day,
        period_start,
        settings.monthly_allowance_cents,
    )
    .await?;
    let spend_cents_i64: i64 = sqlx::query_scalar(
        "SELECT COALESCE(ROUND(SUM(spend_cents)), 0)::bigint FROM usage_receipts \
         WHERE account_id = $1 AND created_at >= $2 AND created_at < $3",
    )
    .bind(account_id)
    .bind(
        period_start
            .and_hms_opt(0, 0, 0)
            .expect("midnight")
            .and_utc(),
    )
    .bind(next_start.and_hms_opt(0, 0, 0).expect("midnight").and_utc())
    .fetch_one(&state.pool)
    .await?;
    let spend_cents = spend_cents_i64 as f64;

    Ok(Json(MeSummary {
        id: session.id,
        display_name: session.display_name,
        email: session.email,
        role: session.role,
        account_id: Some(account_id),
        account_kind: Some(account_kind),
        period_start,
        allowance_cents,
        topup_cents,
        spend_cents,
        balance_cents: allowance_cents + topup_cents - spend_cents_i64,
        allowance_enforced,
        allowance_set: allowance_cents > 0 || topup_cents > 0,
        keep_chat_history,
        web_search_available: state.search_url.is_some(),
    }))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageEntry {
    pub request_id: String,
    pub model: String,
    pub tokens_in: i32,
    pub tokens_out: i32,
    pub spend_cents: f64,
    pub served_by: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// `GET /me/usage` (any signed-in person): this person's recent usage.
pub async fn usage(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<UsageEntry>>, AppError> {
    let rows = sqlx::query_as::<_, UsageEntry>(
        "SELECT u.request_id, u.model, u.tokens_in, u.tokens_out, \
                u.spend_cents::float8 AS spend_cents, u.served_by, u.created_at \
         FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
         WHERE a.person_id = $1 ORDER BY u.created_at DESC LIMIT 50",
    )
    .bind(session.id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[cfg(test)]
mod check_token_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::post;
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    /// A lazy pool: every request in these tests is refused before any query
    /// runs, so nothing ever connects.
    fn app() -> axum::Router {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .expect("lazy pool");
        let state = AppState {
            pool,
            crypto: crate::crypto::Crypto::from_base64(
                "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
            )
            .expect("crypto"),
            default_model: "test".into(),
            cookie_secure: false,
            http: reqwest::Client::new(),
            lucid_base_url: "http://127.0.0.1:1/v1".into(),
            search_url: None,
            search_plan_model: None,
            local_only_forced: false,
            dashboard_dir: None,
            lucid_admin: crate::lucid_admin::LucidAdmin::from_env(),
            database_url: None,
            data_dir: std::env::temp_dir(),
            trusted_proxies: Vec::new(),
            tls: crate::TlsChoice::None,
            acme: crate::acme::AcmeSlot::new(None),
        };
        axum::Router::new()
            .route("/auth/check-token", post(check_token))
            .with_state(state)
    }

    async fn post_body(body: &str) -> (StatusCode, serde_json::Value) {
        let response = app()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/auth/check-token")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn a_missing_field_is_a_plain_400_without_field_names() {
        let (status, body) = post_body(r#"{"token":"abc"}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, serde_json::json!({ "error": "bad request" }));
        let text = body.to_string();
        assert!(!text.contains("kind"), "no field names: {text}");
    }

    #[tokio::test]
    async fn malformed_json_and_wrong_types_are_plain_400s() {
        for body in ["not json", r#"{"token":7,"kind":"member"}"#, "{}"] {
            let (status, body) = post_body(body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                body,
                serde_json::json!({ "error": "bad request" }),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn an_unknown_kind_is_a_plain_400() {
        let (status, body) = post_body(r#"{"token":"abc","kind":"other"}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, serde_json::json!({ "error": "bad request" }));
    }
}
