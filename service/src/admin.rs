//! Staff admin reads for the dashboard (plan step 9).
//!
//! Every handler requires a live staff session. These routes only read data
//! (plus guest invite creation); they never return key material.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounts::{normalize_email, require_admin, require_admin_person, valid_email};
use crate::allowance::period_start_for;
use crate::auth::{Session, StaffSession};

/// Pause, restore and remove are for staff; any other signed-in person gets a
/// plain 403 rather than a sign-in prompt.
fn require_staff(session: &Session) -> Result<(), AppError> {
    if session.role == "staff" {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}
use crate::{AppError, AppState};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PersonRow {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    /// The address a removed person had; null for everyone else, and for staff
    /// who are not administrators.
    pub former_email: Option<String>,
    pub role: String,
    pub staff_role: Option<String>,
    /// active | suspended | removed
    pub status: String,
    pub account_id: Option<Uuid>,
    pub has_active_key: bool,
    pub key_created_at: Option<DateTime<Utc>>,
    pub has_tool_key: bool,
    /// The latest sign-in or chat use, whichever is newer.
    pub last_used: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct PeopleQuery {
    /// Off by default: removed people only show under the staff filter.
    #[serde(default)]
    pub include_removed: bool,
}

/// `GET /admin/people` (staff session): people with account and key status.
/// The key itself is never selected. Removed people are hidden unless asked.
pub async fn list_people(
    State(state): State<AppState>,
    staff: StaffSession,
    axum::extract::Query(query): axum::extract::Query<PeopleQuery>,
) -> Result<Json<Vec<PersonRow>>, AppError> {
    let mut rows = sqlx::query_as::<_, PersonRow>(
        "SELECT p.id, p.display_name, p.email, p.former_email, p.role, p.staff_role, p.status, \
                a.id AS account_id, \
                (k.id IS NOT NULL) AS has_active_key, k.created_at AS key_created_at, \
                (tk.id IS NOT NULL) AS has_tool_key, \
                GREATEST( \
                    (SELECT max(s.created_at) FROM sessions s WHERE s.person_id = p.id), \
                    (SELECT max(u.created_at) FROM usage_receipts u \
                     JOIN accounts ua ON ua.id = u.account_id \
                     WHERE ua.person_id = p.id) \
                ) AS last_used \
         FROM people p \
         LEFT JOIN LATERAL ( \
             SELECT id FROM accounts WHERE person_id = p.id ORDER BY created_at LIMIT 1 \
         ) a ON true \
         LEFT JOIN LATERAL ( \
             SELECT id, created_at FROM tool_api_keys \
             WHERE person_id = p.id AND revoked_at IS NULL \
             ORDER BY created_at DESC LIMIT 1 \
         ) k ON true \
         LEFT JOIN LATERAL ( \
             SELECT id FROM tool_api_keys \
             WHERE person_id = p.id AND revoked_at IS NULL \
             ORDER BY created_at DESC LIMIT 1 \
         ) tk ON true \
         WHERE $1 OR p.status <> 'removed' \
         ORDER BY p.status = 'removed', p.display_name, p.email",
    )
    .bind(query.include_removed)
    .fetch_all(&state.pool)
    .await?;
    // Only administrators need to know who had which address.
    if !crate::accounts::is_admin(&state.pool, &staff).await? {
        rows.iter_mut().for_each(|row| row.former_email = None);
    }
    Ok(Json(rows))
}

#[derive(Debug, Serialize)]
pub struct MemberStatusResponse {
    pub id: Uuid,
    pub status: String,
}

/// Load a person that staff may pause or remove. Only members are targets:
/// staff remove themselves from the Staff page, and guests have their own
/// expiry rules.
async fn member_target(state: &AppState, person_id: Uuid) -> Result<String, AppError> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT role, status FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_optional(&state.pool)
            .await?;
    let (role, status) = row.ok_or(AppError::PersonNotFound)?;
    if role != "member" {
        return Err(AppError::BadRequest(
            "only members can be paused or removed here".into(),
        ));
    }
    Ok(status)
}

async fn set_member_status(
    state: &AppState,
    session: &Session,
    person_id: Uuid,
    status: &str,
) -> Result<Json<MemberStatusResponse>, AppError> {
    let display_name: Option<String> =
        sqlx::query_scalar("SELECT display_name FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_optional(&state.pool)
            .await?;
    let mut tx = state.pool.begin().await?;
    // The lock that staff removal and accepting an invite take.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('staff-removal')::bigint)")
        .execute(&mut *tx)
        .await?;
    // Looked at again under the lock: an accepted invite may have made this
    // member a staff member meanwhile.
    let (role, email): (String, Option<String>) =
        sqlx::query_as("SELECT role, email FROM people WHERE id = $1 FOR UPDATE")
            .bind(person_id)
            .fetch_one(&mut *tx)
            .await?;
    if role != "member" {
        return Err(AppError::BadRequest(
            "only members can be paused or removed here".into(),
        ));
    }
    let mut address = None;
    if status == "removed" {
        if !crate::accounts::shut_for_good(&mut tx, person_id, email.as_deref()).await? {
            // Removed already: nothing to change and nothing new to record.
            return Ok(Json(MemberStatusResponse {
                id: person_id,
                status: status.to_string(),
            }));
        }
        let reason = match email.as_deref() {
            Some(email) => format!("removed; address was {email}"),
            None => "removed".into(),
        };
        sqlx::query(
            "INSERT INTO records_log \
             (action, person_id, person_name, staff_id, staff_name, reason, chat_count) \
             VALUES ('member_removed', $1, $2, $3, $4, $5, \
                     (SELECT count(*) FROM chats WHERE person_id = $1))",
        )
        .bind(person_id)
        .bind(&display_name)
        .bind(session.id)
        .bind(&session.display_name)
        .bind(&reason)
        .execute(&mut *tx)
        .await?;
        address = email;
    } else {
        let changed =
            sqlx::query("UPDATE people SET status = $2 WHERE id = $1 AND status <> 'removed'")
                .bind(person_id)
                .bind(status)
                .execute(&mut *tx)
                .await?;
        if changed.rows_affected() == 0 {
            return Err(AppError::Conflict("this person was removed".into()));
        }
    }
    tx.commit().await?;
    let action = match status {
        "suspended" => crate::audit::MEMBER_PAUSED,
        "active" => crate::audit::MEMBER_RESTORED,
        _ => crate::audit::MEMBER_REMOVED,
    };
    crate::audit::record(
        &state.pool,
        Some(session.id),
        &session.display_name,
        action,
        Some(person_id),
        display_name.as_deref(),
        match address {
            Some(address) => serde_json::json!({ "status": status, "address": address }),
            None => serde_json::json!({ "status": status }),
        },
    )
    .await;
    Ok(Json(MemberStatusResponse {
        id: person_id,
        status: status.to_string(),
    }))
}

/// `POST /admin/people/:id/suspend` (staff admin session): pause a member.
pub async fn suspend(
    State(state): State<AppState>,
    session: Session,
    Path(person_id): Path<Uuid>,
) -> Result<Json<MemberStatusResponse>, AppError> {
    require_staff(&session)?;
    require_admin_person(&state.pool, session.id).await?;
    let status = member_target(&state, person_id).await?;
    if status == "removed" {
        return Err(AppError::Conflict(
            "this person was removed and cannot be paused".into(),
        ));
    }
    set_member_status(&state, &session, person_id, "suspended").await
}

/// `POST /admin/people/:id/restore` (staff admin session): let a paused
/// member in.
pub async fn restore(
    State(state): State<AppState>,
    session: Session,
    Path(person_id): Path<Uuid>,
) -> Result<Json<MemberStatusResponse>, AppError> {
    require_staff(&session)?;
    require_admin_person(&state.pool, session.id).await?;
    let status = member_target(&state, person_id).await?;
    if status == "removed" {
        return Err(AppError::Conflict(
            "this person was removed and cannot be restored".into(),
        ));
    }
    set_member_status(&state, &session, person_id, "active").await
}

/// `POST /admin/people/:id/remove` (staff admin session): soft delete a
/// member.
pub async fn remove(
    State(state): State<AppState>,
    session: Session,
    Path(person_id): Path<Uuid>,
) -> Result<Json<MemberStatusResponse>, AppError> {
    require_staff(&session)?;
    require_admin_person(&state.pool, session.id).await?;
    member_target(&state, person_id).await?;
    set_member_status(&state, &session, person_id, "removed").await
}

#[derive(Debug, Deserialize)]
pub struct CreatePersonRequest {
    pub display_name: String,
    pub email: String,
}

/// `POST /admin/people` (staff admin session): add a member and their account.
///
/// A member invited this way can later set a password through a member invite,
/// or use a tool key made from the People & keys page.
pub async fn create_person(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<CreatePersonRequest>,
) -> Result<(StatusCode, Json<PersonRow>), AppError> {
    require_admin(&state.pool, &staff).await?;
    let display_name = body.display_name.trim();
    if display_name.is_empty() {
        return Err(AppError::BadRequest("name is required".into()));
    }
    let email = normalize_email(&body.email);
    if !valid_email(&email) {
        return Err(AppError::BadRequest("enter a valid email address".into()));
    }

    let mut tx = state.pool.begin().await?;
    let taken: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM people WHERE lower(email) = lower($1)")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
    if taken.is_some() {
        return Err(AppError::Conflict(
            "a person with this email already exists".into(),
        ));
    }
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ($1, $2, 'member') \
         RETURNING id",
    )
    .bind(display_name)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(PersonRow {
            id: person_id,
            display_name: display_name.to_string(),
            email: Some(email),
            former_email: None,
            role: "member".into(),
            staff_role: None,
            status: "active".into(),
            account_id: Some(account_id),
            has_active_key: false,
            key_created_at: None,
            has_tool_key: false,
            last_used: None,
        }),
    ))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OrgSettingsRow {
    pub monthly_allowance_cents: i64,
    pub mode: String,
    pub reminder_at_pct: i32,
    pub grace_days: i32,
    pub local_only: bool,
    /// Every staff member must use two-step sign-in.
    pub require_two_step: bool,
    /// True when `TOWNCOMPUTE_LOCAL_ONLY=1` pins the setting on; the dashboard
    /// then shows it as read-only.
    #[sqlx(default)]
    pub local_only_forced: bool,
}

/// `GET /admin/org-settings` (staff session): the organization-wide allowance
/// rules. Every staff member can read them; only admins change them.
pub async fn get_org_settings(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<OrgSettingsRow>, AppError> {
    Ok(Json(load_org_settings(&state).await?))
}

async fn load_org_settings(state: &AppState) -> Result<OrgSettingsRow, AppError> {
    let mut row: OrgSettingsRow = sqlx::query_as(
        "SELECT monthly_allowance_cents, mode, reminder_at_pct, grace_days, local_only, \
                require_two_step \
         FROM org_settings WHERE id",
    )
    .fetch_one(&state.pool)
    .await?;
    row.local_only_forced = crate::local_only::forced(state);
    row.local_only = row.local_only || state.local_only_forced;
    Ok(row)
}

#[derive(Debug, Deserialize)]
pub struct OrgSettingsUpdate {
    pub monthly_allowance_cents: i64,
    pub mode: String,
    pub reminder_at_pct: i32,
    pub grace_days: i32,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub require_two_step: bool,
}

/// `PUT /admin/org-settings` (admin session).
pub async fn put_org_settings(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<OrgSettingsUpdate>,
) -> Result<Json<OrgSettingsRow>, AppError> {
    require_admin(&state.pool, &staff).await?;
    if body.monthly_allowance_cents < 0 {
        return Err(AppError::BadRequest(
            "monthly allowance cannot be negative".into(),
        ));
    }
    if body.mode != "report_only" && body.mode != "enforce" {
        return Err(AppError::BadRequest(
            "mode must be report_only or enforce".into(),
        ));
    }
    if !(1..=100).contains(&body.reminder_at_pct) {
        return Err(AppError::BadRequest(
            "remind at must be between 1 and 100 percent".into(),
        ));
    }
    if body.grace_days < 0 {
        return Err(AppError::BadRequest("grace days cannot be negative".into()));
    }
    if state.local_only_forced && !body.local_only {
        return Err(AppError::BadRequest(
            "local-only mode is fixed by the server configuration".into(),
        ));
    }
    let before: (i64, String, i32, i32, bool, bool) = sqlx::query_as(
        "SELECT monthly_allowance_cents, mode, reminder_at_pct, grace_days, local_only, \
                require_two_step \
         FROM org_settings WHERE id",
    )
    .fetch_one(&state.pool)
    .await?;

    let row: OrgSettingsRow = sqlx::query_as(
        "UPDATE org_settings SET monthly_allowance_cents = $1, mode = $2, \
             reminder_at_pct = $3, grace_days = $4, local_only = $5, \
             require_two_step = $6, updated_at = now() \
         WHERE id RETURNING monthly_allowance_cents, mode, reminder_at_pct, grace_days, \
             local_only, require_two_step",
    )
    .bind(body.monthly_allowance_cents)
    .bind(&body.mode)
    .bind(body.reminder_at_pct)
    .bind(body.grace_days)
    .bind(body.local_only)
    .bind(body.require_two_step)
    .fetch_one(&state.pool)
    .await?;

    // One activity row naming each setting that changed, old then new. No
    // secrets live in these settings.
    let mut changes = serde_json::Map::new();
    let mut note = |key: &str, old: serde_json::Value, new: serde_json::Value| {
        if old != new {
            changes.insert(
                key.to_string(),
                serde_json::json!({ "old": old, "new": new }),
            );
        }
    };
    note(
        "monthly_allowance_cents",
        before.0.into(),
        body.monthly_allowance_cents.into(),
    );
    note("mode", before.1.clone().into(), body.mode.clone().into());
    note(
        "reminder_at_pct",
        before.2.into(),
        body.reminder_at_pct.into(),
    );
    note("grace_days", before.3.into(), body.grace_days.into());
    note("local_only", before.4.into(), body.local_only.into());
    note(
        "require_two_step",
        before.5.into(),
        body.require_two_step.into(),
    );
    if !changes.is_empty() {
        crate::audit::record_staff(
            &state.pool,
            &staff,
            crate::audit::SETTINGS_CHANGED,
            None,
            None,
            serde_json::json!({ "changes": changes }),
        )
        .await;
    }

    // Local-only mode only changes routing: no gateway deployments exist to
    // add or remove.

    let mut row = row;
    row.local_only_forced = state.local_only_forced;
    row.local_only = row.local_only || state.local_only_forced;
    Ok(Json(row))
}

#[derive(Debug, Serialize)]
pub struct AllowanceRow {
    pub account_id: Uuid,
    pub person_id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub allowance_cents: i64,
    pub topup_cents: i64,
    pub spend_cents: f64,
    pub balance_cents: i64,
    /// One of `ok`, `reminded`, `grace`, `cutoff`. `mode` says whether a
    /// cutoff is enforced.
    pub state: String,
    pub mode: String,
}

type AccountRow = (
    Uuid,
    Uuid,
    String,
    Option<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<NaiveDate>,
);

/// `GET /admin/allowance` (staff session): one row per account.
///
/// Spend is the sum of `usage_receipts` in the account's current period. This
/// route is read-only: unlike an injector request it never renews or persists
/// an allowance decision.
pub async fn list_allowance(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<AllowanceRow>>, AppError> {
    let settings = crate::allowance::Settings::load(&state.pool).await?;
    let accounts: Vec<AccountRow> = sqlx::query_as(
        "SELECT a.id, a.person_id, p.display_name, p.email, a.created_at, \
                a.grace_started_at, a.reminder_sent_period \
         FROM accounts a JOIN people p ON p.id = a.person_id \
         ORDER BY p.display_name, p.email",
    )
    .fetch_all(&state.pool)
    .await?;

    let now = Utc::now();
    let mut rows = Vec::with_capacity(accounts.len());
    for (account_id, person_id, display_name, email, created_at, grace, reminded) in accounts {
        let join_day = created_at.date_naive().day();
        let period_start = period_start_for(join_day, now.fixed_offset());
        let next_start = period_start_for(join_day, (now + Duration::days(32)).fixed_offset());
        let period_end = next_start.pred_opt().unwrap_or(next_start);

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

        let balance_cents = allowance_cents + topup_cents - spend_cents_i64;
        let state_name = if crate::allowance::is_unlimited(allowance_cents, topup_cents) {
            "ok"
        } else if balance_cents > 0 {
            if reminded == Some(period_start) {
                "reminded"
            } else {
                "ok"
            }
        } else {
            match grace {
                Some(started)
                    if now >= started + Duration::days(i64::from(settings.grace_days)) =>
                {
                    "cutoff"
                }
                _ => "grace",
            }
        };

        rows.push(AllowanceRow {
            account_id,
            person_id,
            display_name,
            email,
            period_start,
            period_end,
            allowance_cents,
            topup_cents,
            spend_cents,
            balance_cents,
            state: state_name.to_string(),
            mode: settings.mode.clone(),
        });
    }
    Ok(Json(rows))
}

#[derive(Debug, Serialize)]
pub struct ToolKeyResponse {
    pub id: Uuid,
    pub person_id: Uuid,
    /// The plaintext `tc_...` key: returned once and never stored.
    pub key: String,
    pub last4: String,
}

/// `POST /admin/people/:id/tool-key` (staff session): make a `tc_...` API key
/// for tools such as the VS Code plugin. Only the hash is stored; the key is
/// shown once. Any previous active tool key for the person is revoked. This is
/// also the service's own per-person key for the chat path.
pub async fn create_tool_key(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(person_id): Path<Uuid>,
) -> Result<Json<ToolKeyResponse>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM people WHERE id = $1")
        .bind(person_id)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        return Err(AppError::PersonNotFound);
    }

    let (key, hash) = new_tool_key_pair();
    let last4: String = key
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE tool_api_keys SET revoked_at = now()          WHERE person_id = $1 AND revoked_at IS NULL",
    )
    .bind(person_id)
    .execute(&mut *tx)
    .await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO tool_api_keys (person_id, key_hash, last4) VALUES ($1, $2, $3)          RETURNING id",
    )
    .bind(person_id)
    .bind(&hash)
    .bind(&last4)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(ToolKeyResponse {
        id,
        person_id,
        key,
        last4,
    }))
}

#[derive(Debug, Serialize)]
pub struct EmailStatus {
    pub configured: bool,
}

/// `GET /admin/email-status` (staff session): may an invite be emailed?
pub async fn email_status(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<EmailStatus>, AppError> {
    Ok(Json(EmailStatus {
        configured: crate::email::configured(&state.pool).await?,
    }))
}

/// `GET /admin/email-settings` (admin session). Never returns the password.
pub async fn get_email_settings(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<crate::email::PublicSettings>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let settings = crate::email::Settings::load(&state.pool).await?;
    Ok(Json(settings.public_view()))
}

#[derive(Debug, Deserialize)]
pub struct EmailSettingsUpdate {
    pub server: String,
    pub port: i32,
    pub security: String,
    #[serde(default)]
    pub username: Option<String>,
    /// A new password. Omitted or empty keeps the stored one.
    #[serde(default)]
    pub password: Option<String>,
    pub from_address: String,
    #[serde(default)]
    pub from_name: Option<String>,
}

/// `PUT /admin/email-settings` (admin session): store SMTP settings.
pub async fn put_email_settings(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<EmailSettingsUpdate>,
) -> Result<Json<crate::email::PublicSettings>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let server = body.server.trim();
    if server.is_empty() {
        return Err(AppError::BadRequest("enter the mail server address".into()));
    }
    if !(1..=65535).contains(&body.port) {
        return Err(AppError::BadRequest(
            "port must be between 1 and 65535".into(),
        ));
    }
    if !matches!(body.security.as_str(), "starttls" | "tls" | "none") {
        return Err(AppError::BadRequest(
            "security must be starttls, tls or none".into(),
        ));
    }
    let from_address = normalize_email(&body.from_address);
    if !valid_email(&from_address) {
        return Err(AppError::BadRequest("enter a valid from address".into()));
    }
    let username = body
        .username
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let from_name = body
        .from_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    // Plain SMTP would put the username and password on the wire in clear
    // text. A relay that needs no login may still use `none`.
    if body.security == "none" && username.is_some() {
        return Err(AppError::BadRequest(
            "clear-text security cannot be used with a mail username and password".into(),
        ));
    }

    let current = crate::email::Settings::load(&state.pool).await?;
    let new_password = body.password.as_deref().filter(|value| !value.is_empty());
    let (ciphertext, nonce) = match new_password {
        Some(password) => {
            let (ciphertext, nonce) = state.crypto.encrypt(password.as_bytes())?;
            (Some(ciphertext), Some(nonce))
        }
        None => (
            current.smtp_password_ciphertext.clone(),
            current.smtp_password_nonce.clone(),
        ),
    };

    sqlx::query(
        "UPDATE org_settings SET smtp_host = $1, smtp_port = $2, smtp_security = $3, \
             smtp_username = $4, smtp_password_ciphertext = $5, smtp_password_nonce = $6, \
             smtp_from_address = $7, smtp_from_name = $8, updated_at = now() \
         WHERE id",
    )
    .bind(server)
    .bind(body.port)
    .bind(&body.security)
    .bind(&username)
    .bind(&ciphertext)
    .bind(&nonce)
    .bind(&from_address)
    .bind(&from_name)
    .execute(&state.pool)
    .await?;

    let settings = crate::email::Settings::load(&state.pool).await?;
    Ok(Json(settings.public_view()))
}

#[derive(Debug, Deserialize)]
pub struct EmailTestRequest {
    pub to: String,
}

#[derive(Debug, Serialize)]
pub struct EmailTestResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /admin/email-settings/test` (admin session): send one test email.
pub async fn test_email(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<EmailTestRequest>,
) -> Result<Json<EmailTestResponse>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let to = normalize_email(&body.to);
    if !valid_email(&to) {
        return Err(AppError::BadRequest("enter a valid email address".into()));
    }
    match crate::email::send(
        &state,
        &to,
        "Test email from your AI service",
        "This is a test email. If you can read it, email is set up.\n",
    )
    .await
    {
        Ok(()) => Ok(Json(EmailTestResponse {
            ok: true,
            error: None,
        })),
        Err(error) => Ok(Json(EmailTestResponse {
            ok: false,
            error: Some(error.to_string()),
        })),
    }
}

fn new_tool_key_pair() -> (String, String) {
    use base64::Engine;
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let key = format!(
        "tc_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    );
    let digest = Sha256::digest(key.as_bytes());
    let mut hash = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hash.push_str(&format!("{byte:02x}"));
    }
    (key, hash)
}
