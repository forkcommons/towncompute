//! Staff admin reads for the dashboard (plan step 9).
//!
//! Every handler requires a live staff session. These routes only read data
//! (plus guest invite creation); they never return key material.

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::allowance::period_start_for;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PersonRow {
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
    pub account_id: Option<Uuid>,
    pub has_active_key: bool,
    pub key_created_at: Option<DateTime<Utc>>,
}

/// `GET /admin/people` (staff session): people with account and key status.
/// The key itself is never selected.
pub async fn list_people(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<PersonRow>>, AppError> {
    let rows = sqlx::query_as::<_, PersonRow>(
        "SELECT p.id, p.display_name, p.email, p.role, a.id AS account_id, \
                (k.id IS NOT NULL) AS has_active_key, k.created_at AS key_created_at \
         FROM people p \
         LEFT JOIN LATERAL ( \
             SELECT id FROM accounts WHERE person_id = p.id ORDER BY created_at LIMIT 1 \
         ) a ON true \
         LEFT JOIN LATERAL ( \
             SELECT id, created_at FROM encrypted_keys \
             WHERE person_id = p.id AND revoked_at IS NULL \
             ORDER BY created_at DESC LIMIT 1 \
         ) k ON true \
         ORDER BY p.display_name, p.email",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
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

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct GuestRow {
    pub id: Uuid,
    pub code_prefix: String,
    pub invited_by: Uuid,
    pub invited_by_name: String,
    pub expires_at: DateTime<Utc>,
    pub redeemed_at: Option<DateTime<Utc>>,
}

/// `GET /admin/guests` (staff session): invites with a code hash prefix only.
pub async fn list_guests(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<GuestRow>>, AppError> {
    let rows = sqlx::query_as::<_, GuestRow>(
        "SELECT g.id, left(g.code_hash, 12) AS code_prefix, g.invited_by, \
                p.display_name AS invited_by_name, g.expires_at, g.redeemed_at \
         FROM guests g JOIN people p ON p.id = g.invited_by \
         ORDER BY g.expires_at DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct CreateGuestRequest {
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct CreateGuestResponse {
    pub id: Uuid,
    pub code: String,
    pub code_prefix: String,
    pub invited_by: Uuid,
    pub expires_at: DateTime<Utc>,
}

/// A fresh random invite code (URL-safe, 32 bytes of entropy).
fn new_guest_code() -> String {
    use base64::Engine;
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn code_hash(code: &str) -> String {
    let digest = Sha256::digest(code.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `POST /admin/guests` (staff session): create an invite.
///
/// The random code is returned once and only its SHA-256 hash is stored.
pub async fn create_guest(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<CreateGuestRequest>,
) -> Result<Json<CreateGuestResponse>, AppError> {
    let code = new_guest_code();
    let hash = code_hash(&code);
    let expires_at = body
        .expires_at
        .unwrap_or_else(|| Utc::now() + Duration::days(7));
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO guests (invited_by, code_hash, expires_at) VALUES ($1, $2, $3) \
         RETURNING id",
    )
    .bind(staff.id)
    .bind(&hash)
    .bind(expires_at)
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(CreateGuestResponse {
        id,
        code,
        code_prefix: hash[..12].to_string(),
        invited_by: staff.id,
        expires_at,
    }))
}
