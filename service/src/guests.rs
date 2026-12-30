//! Guest invites (plan step 10, redesigned in R1).
//!
//! A staff member or member invites one guest per rolling 30 days. The invite
//! is a 32-byte random code; only its SHA-256 hash is stored. Redeeming it
//! creates a guest person, an account capped at 200 credits for a 60-day
//! window, and a signed-in session. Every step is written to `guest_ledger` for
//! abuse checks.

use axum::extract::{ConnectInfo, State};
use axum::http::header;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounts::{normalize_email, valid_email};
use crate::auth::{self, StaffSession};
use crate::{AppError, AppState};

/// Guest credit cap: 200 credits.
pub const GUEST_CAP_CENTS: i64 = 200;
/// How long a redeemed guest keeps access.
pub const GUEST_WINDOW_DAYS: i64 = 60;
/// How long an unredeemed invite stays valid, and the per-inviter rule window.
pub const INVITE_WINDOW_DAYS: i64 = 30;

/// A fresh random invite code (URL-safe, 32 bytes of entropy).
pub(crate) fn new_guest_code() -> String {
    use base64::Engine;
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn code_hash(code: &str) -> String {
    let digest = Sha256::digest(code.trim().as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

async fn write_ledger(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    guest_id: Option<Uuid>,
    event: &str,
    actor: Option<Uuid>,
    detail: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO guest_ledger (guest_id, event, actor, detail) VALUES ($1, $2, $3, $4)",
    )
    .bind(guest_id)
    .bind(event)
    .bind(actor)
    .bind(detail)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct GuestRow {
    pub id: Uuid,
    pub code_prefix: String,
    pub invited_by: Uuid,
    pub invited_by_name: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub redeemed_at: Option<DateTime<Utc>>,
    pub expired_at: Option<DateTime<Utc>>,
    pub guest_name: Option<String>,
    pub guest_email: Option<String>,
    pub spend_cents: f64,
    pub cap_cents: i64,
    /// `waiting`, `active` or `expired`.
    pub status: String,
}

#[derive(sqlx::FromRow)]
struct GuestRowRaw {
    id: Uuid,
    code_prefix: String,
    invited_by: Uuid,
    invited_by_name: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    redeemed_at: Option<DateTime<Utc>>,
    expired_at: Option<DateTime<Utc>>,
    guest_name: Option<String>,
    guest_email: Option<String>,
    spend_cents: i64,
}

/// `GET /admin/guests` (staff session): invites with a code hash prefix only.
pub async fn list(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<GuestRow>>, AppError> {
    let rows: Vec<GuestRowRaw> = sqlx::query_as(
        "SELECT g.id, left(g.code_hash, 12) AS code_prefix, g.invited_by, \
                p.display_name AS invited_by_name, g.created_at, g.expires_at, \
                g.redeemed_at, g.expired_at, gp.display_name AS guest_name, \
                gp.email AS guest_email, \
                COALESCE(ROUND((SELECT sum(u.spend_cents) FROM usage_receipts u \
                          WHERE u.account_id = g.account_id)), 0)::bigint AS spend_cents \
         FROM guests g \
         JOIN people p ON p.id = g.invited_by \
         LEFT JOIN people gp ON gp.id = g.guest_person_id \
         ORDER BY g.created_at DESC",
    )
    .fetch_all(&state.pool)
    .await?;

    let now = Utc::now();
    Ok(Json(
        rows.into_iter()
            .map(|row| {
                let status = if row.expired_at.is_some() || row.expires_at <= now {
                    "expired"
                } else if row.redeemed_at.is_some() {
                    "active"
                } else {
                    "waiting"
                };
                GuestRow {
                    id: row.id,
                    code_prefix: row.code_prefix,
                    invited_by: row.invited_by,
                    invited_by_name: row.invited_by_name,
                    created_at: row.created_at,
                    expires_at: row.expires_at,
                    redeemed_at: row.redeemed_at,
                    expired_at: row.expired_at,
                    guest_name: row.guest_name,
                    guest_email: row.guest_email,
                    spend_cents: row.spend_cents as f64,
                    cap_cents: GUEST_CAP_CENTS,
                    status: status.to_string(),
                }
            })
            .collect(),
    ))
}

#[derive(Debug, Deserialize, Default)]
pub struct CreateGuestRequest {}

#[derive(Debug, Serialize)]
pub struct CreateGuestResponse {
    pub id: Uuid,
    pub code: String,
    pub code_prefix: String,
    pub invited_by: Uuid,
    pub expires_at: DateTime<Utc>,
}

/// `POST /admin/guests` (staff session): create an invite.
///
/// One invite per inviter per rolling 30 days. The random code is returned once
/// and only its SHA-256 hash is stored.
pub async fn create(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(_body): Json<CreateGuestRequest>,
) -> Result<Json<CreateGuestResponse>, AppError> {
    let mut tx = state.pool.begin().await?;
    // Serialize invite creation for one inviter so two racing requests cannot
    // both pass the rule.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(staff.id.to_string())
        .execute(&mut *tx)
        .await?;
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM guests \
         WHERE invited_by = $1 AND created_at > now() - make_interval(days => $2)",
    )
    .bind(staff.id)
    .bind(INVITE_WINDOW_DAYS as i32)
    .fetch_one(&mut *tx)
    .await?;
    if recent > 0 {
        write_ledger(
            &mut tx,
            None,
            "blocked",
            Some(staff.id),
            "one invite per 30 days",
        )
        .await?;
        tx.commit().await?;
        return Err(AppError::Conflict(
            "You can invite one guest every 30 days.".into(),
        ));
    }

    let code = new_guest_code();
    let hash = code_hash(&code);
    let expires_at = Utc::now() + Duration::days(INVITE_WINDOW_DAYS);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO guests (invited_by, code_hash, expires_at) VALUES ($1, $2, $3) \
         RETURNING id",
    )
    .bind(staff.id)
    .bind(&hash)
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await?;
    write_ledger(
        &mut tx,
        Some(id),
        "invited",
        Some(staff.id),
        "invite created",
    )
    .await?;
    tx.commit().await?;

    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::GUEST_INVITE_CREATED,
        Some(id),
        None,
        serde_json::json!({ "code_prefix": hash[..12].to_string() }),
    )
    .await;

    Ok(Json(CreateGuestResponse {
        id,
        code,
        code_prefix: hash[..12].to_string(),
        invited_by: staff.id,
        expires_at,
    }))
}

#[derive(Debug, Deserialize)]
pub struct RedeemRequest {
    pub code: String,
    pub name: String,
    pub email: String,
}

#[derive(Debug, Serialize)]
pub struct RedeemResponse {
    pub ok: bool,
    pub message: String,
    pub guest_person_id: Uuid,
}

/// id, expires_at, redeemed_at, invited_by.
type GuestCode = (Uuid, DateTime<Utc>, Option<DateTime<Utc>>, Uuid);

/// `POST /guest/redeem` (public): turn an invite code into a capped guest and
/// sign them in.
pub async fn redeem(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RedeemRequest>,
) -> Result<Response, AppError> {
    // A public endpoint with 256-bit codes still deserves a modest per-address
    // limit, so code guessing and cheap database work are not free.
    let ip_key = crate::lockout::request_ip(&headers, Some(peer.ip()), &state.trusted_proxies);
    if !crate::lockout::allow(&state.pool, "guest_redeem_ip", &ip_key, 20, 15, Utc::now()).await? {
        return Err(AppError::Coded {
            status: axum::http::StatusCode::TOO_MANY_REQUESTS,
            code: "too_many_attempts",
            message: "Too many attempts. Wait a few minutes and try again.".into(),
        });
    }
    let code = body.code.trim();
    if code.is_empty() {
        return Err(AppError::BadRequest("invite code is missing".into()));
    }
    let name = body.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("your name is required".into()));
    }
    let email = normalize_email(&body.email);
    if !valid_email(&email) {
        return Err(AppError::BadRequest("enter a valid email address".into()));
    }

    let hash = code_hash(code);
    let now = Utc::now();
    let mut tx = state.pool.begin().await?;
    let guest: Option<GuestCode> = sqlx::query_as(
        "SELECT id, expires_at, redeemed_at, invited_by FROM guests \
         WHERE code_hash = $1 FOR UPDATE",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((guest_id, expires_at, redeemed_at, invited_by)) = guest else {
        return Err(AppError::BadRequest(
            "This invite link is not valid.".into(),
        ));
    };
    // One plain answer for used, expired and already-registered addresses, so
    // the endpoint cannot be used to ask whether an email has an account.
    let unusable = || AppError::BadRequest("This invite link is not valid.".into());
    if redeemed_at.is_some() {
        return Err(unusable());
    }
    if expires_at <= now {
        return Err(unusable());
    }
    // A code holds only while the person who made it is still staff.
    if !crate::accounts::maker_may(&mut *tx, Some(invited_by), false).await? {
        return Err(unusable());
    }

    let taken: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM people WHERE lower(email) = lower($1)")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
    if taken.is_some() {
        return Err(unusable());
    }

    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ($1, $2, 'guest') RETURNING id",
    )
    .bind(name)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'guest', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&mut *tx)
    .await?;

    let window_end = now + Duration::days(GUEST_WINDOW_DAYS);
    sqlx::query(
        "UPDATE guests SET redeemed_at = $2, expires_at = $3, guest_person_id = $4, \
             account_id = $5 WHERE id = $1",
    )
    .bind(guest_id)
    .bind(now)
    .bind(window_end)
    .bind(person_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?;
    write_ledger(
        &mut tx,
        Some(guest_id),
        "redeemed",
        Some(person_id),
        &format!("guest {email}"),
    )
    .await?;
    tx.commit().await?;

    let token = auth::create_session(&state.pool, person_id)
        .await
        .map_err(|_| AppError::Forbidden)?;
    let mut response = Json(RedeemResponse {
        ok: true,
        message: "You can now use the chat page.".into(),
        guest_person_id: person_id,
    })
    .into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        auth::session_cookie(&token, state.cookie_secure),
    );
    Ok(response)
}

/// Close every guest whose window (or unredeemed invite) has ended.
///
/// Revokes sessions and marks `expired_at`, and writes a ledger row.
pub async fn expire_due(state: &AppState, now: DateTime<Utc>) -> Result<usize, AppError> {
    let guests: Vec<(Uuid, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, guest_person_id, account_id FROM guests \
         WHERE expired_at IS NULL AND expires_at <= $1",
    )
    .bind(now)
    .fetch_all(&state.pool)
    .await?;

    let mut expired = 0usize;
    for (guest_id, person_id, _account_id) in guests {
        if let Some(person_id) = person_id {
            sqlx::query("DELETE FROM sessions WHERE person_id = $1")
                .bind(person_id)
                .execute(&state.pool)
                .await?;
            // A guest never has a password, but remove any credential a bug or
            // an old path may have made, so the window cannot be extended.
            sqlx::query("DELETE FROM member_credentials WHERE person_id = $1")
                .bind(person_id)
                .execute(&state.pool)
                .await?;
        }

        sqlx::query("UPDATE guests SET expired_at = $2 WHERE id = $1")
            .bind(guest_id)
            .bind(now)
            .execute(&state.pool)
            .await?;
        sqlx::query(
            "INSERT INTO guest_ledger (guest_id, event, detail) VALUES ($1, 'expired', $2)",
        )
        .bind(guest_id)
        .bind("guest window ended")
        .execute(&state.pool)
        .await?;
        expired += 1;
    }
    Ok(expired)
}
