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

use crate::accounts::{normalize_email, require_admin, valid_email};
use crate::allowance::period_start_for;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PersonRow {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
    pub staff_role: Option<String>,
    pub account_id: Option<Uuid>,
    pub has_active_key: bool,
    pub key_created_at: Option<DateTime<Utc>>,
    pub has_tool_key: bool,
}

/// `GET /admin/people` (staff session): people with account and key status.
/// The key itself is never selected.
pub async fn list_people(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<PersonRow>>, AppError> {
    let rows = sqlx::query_as::<_, PersonRow>(
        "SELECT p.id, p.display_name, p.email, p.role, p.staff_role, a.id AS account_id, \
                (k.id IS NOT NULL) AS has_active_key, k.created_at AS key_created_at, \
                (tk.id IS NOT NULL) AS has_tool_key \
         FROM people p \
         LEFT JOIN LATERAL ( \
             SELECT id FROM accounts WHERE person_id = p.id ORDER BY created_at LIMIT 1 \
         ) a ON true \
         LEFT JOIN LATERAL ( \
             SELECT id, created_at FROM encrypted_keys \
             WHERE person_id = p.id AND revoked_at IS NULL \
             ORDER BY created_at DESC LIMIT 1 \
         ) k ON true \
         LEFT JOIN LATERAL ( \
             SELECT id FROM tool_api_keys \
             WHERE person_id = p.id AND revoked_at IS NULL \
             ORDER BY created_at DESC LIMIT 1 \
         ) tk ON true \
         ORDER BY p.display_name, p.email",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct CreatePersonRequest {
    pub display_name: String,
    pub email: String,
}

/// `POST /admin/people` (staff session): add a resident and their account.
///
/// Residents have no dashboard sign-in; the account exists so a chat key can
/// be made for them from the People & keys page.
pub async fn create_person(
    State(state): State<AppState>,
    _staff: StaffSession,
    Json(body): Json<CreatePersonRequest>,
) -> Result<(StatusCode, Json<PersonRow>), AppError> {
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
        "INSERT INTO people (display_name, email, role) VALUES ($1, $2, 'patron') \
         RETURNING id",
    )
    .bind(display_name)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'patron', 'active') \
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
            role: "patron".into(),
            staff_role: None,
            account_id: Some(account_id),
            has_active_key: false,
            key_created_at: None,
            has_tool_key: false,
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
        "SELECT monthly_allowance_cents, mode, reminder_at_pct, grace_days, local_only \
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
    let was_local_only = crate::local_only::enabled(&state).await;
    let row: OrgSettingsRow = sqlx::query_as(
        "UPDATE org_settings SET monthly_allowance_cents = $1, mode = $2, \
             reminder_at_pct = $3, grace_days = $4, local_only = $5, updated_at = now() \
         WHERE id RETURNING monthly_allowance_cents, mode, reminder_at_pct, grace_days, local_only",
    )
    .bind(body.monthly_allowance_cents)
    .bind(&body.mode)
    .bind(body.reminder_at_pct)
    .bind(body.grace_days)
    .bind(body.local_only)
    .fetch_one(&state.pool)
    .await?;

    if body.local_only && !was_local_only {
        // Turning local-only on turns every backup provider off: remove the
        // deployments this instance owns and drop them from person keys.
        crate::local_only::enforce(&state).await?;
    } else if was_local_only && !body.local_only {
        // Back to normal: recreate enabled provider deployments the sync
        // removed. Best effort; the five-minute self-check retries.
        if let Err(error) = crate::overflow::ensure_models(&state).await {
            tracing::warn!(%error, "re-enabling backup providers failed");
        }
        crate::overflow::sync_key_models(&state).await;
    }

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

        let topup_cents: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(delta_cents), 0)::bigint FROM credit_ledger \
             WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&state.pool)
        .await?;

        let spend_cents: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(spend_cents), 0)::float8 FROM usage_receipts \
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

        let balance_cents = allowance_cents + topup_cents - spend_cents.round() as i64;
        let state_name = if balance_cents > 0 {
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
/// shown once. Any previous active tool key for the person is revoked.
pub async fn create_tool_key(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(person_id): Path<Uuid>,
) -> Result<Json<ToolKeyResponse>, AppError> {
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
