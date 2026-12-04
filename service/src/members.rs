//! Member sign-in, one-time member invites and the `/me` routes (R1).
//!
//! Members sign in with an email and password (Argon2id, like staff). Staff
//! create a one-time invite link (7 days) where the member sets a password.
//! Guests redeem a guest invite and get a session directly.

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Datelike, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounts::{normalize_email, valid_email};
use crate::allowance::period_start_for;
use crate::auth::{self, Session, StaffSession};
use crate::{AppError, AppState};

const INVITE_TTL_DAYS: i64 = 7;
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
}

#[derive(Debug, Serialize)]
pub struct InviteResponse {
    /// The plaintext invite token: returned once and never stored.
    pub token: String,
    pub email: String,
    pub expires_at: DateTime<Utc>,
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
    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let (token, hash) = new_invite_token();
    let expires_at = Utc::now() + Duration::days(INVITE_TTL_DAYS);
    sqlx::query(
        "INSERT INTO member_invites (token_hash, email, display_name, created_by, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&hash)
    .bind(&email)
    .bind(&display_name)
    .bind(staff.id)
    .bind(expires_at)
    .execute(&state.pool)
    .await?;
    Ok((
        axum::http::StatusCode::CREATED,
        Json(InviteResponse {
            token,
            email,
            expires_at,
        }),
    ))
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
    let invite: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT id, email, display_name FROM member_invites \
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() \
         FOR UPDATE",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let (invite_id, email, invited_name) = invite
        .ok_or_else(|| AppError::BadRequest("this invite link is invalid or has expired".into()))?;
    sqlx::query("UPDATE member_invites SET used_at = now() WHERE id = $1")
        .bind(invite_id)
        .execute(&mut *tx)
        .await?;

    let display_name = invited_name.unwrap_or_else(|| name.to_string());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ($1, $2, 'member') \
         ON CONFLICT (email) DO UPDATE SET display_name = EXCLUDED.display_name, role = 'member' \
         RETURNING id",
    )
    .bind(&display_name)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;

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
    /// When false, the organization stores no chat history; the chat page
    /// keeps the conversation in the browser tab only.
    pub keep_chat_history: bool,
}

/// `GET /me` (any signed-in person): profile and this period's balance.
pub async fn me(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<MeSummary>, AppError> {
    let settings = crate::allowance::Settings::load(&state.pool).await?;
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
            keep_chat_history,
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
    let topup_cents: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(delta_cents), 0)::bigint FROM credit_ledger WHERE account_id = $1",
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
        balance_cents: allowance_cents + topup_cents - spend_cents.round() as i64,
        keep_chat_history,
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
