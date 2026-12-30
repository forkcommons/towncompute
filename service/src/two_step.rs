//! Staff two-step sign-in: authenticator setup, recovery codes and the second
//! sign-in step.
//!
//! The TOTP secret is sealed with the same AES-256-GCM cipher as provider
//! keys. Recovery codes and the short-lived sign-in challenge are stored as
//! SHA-256 hashes only. A session is created only after the second step.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::accounts::{self, require_admin, MeResponse};
use crate::audit;
use crate::auth::{self, Session, StaffSession};
use crate::lockout;
use crate::totp;
use crate::{error_response_code, AppError, AppState};

/// How long the password step's proof lasts before the person starts again.
const CHALLENGE_MINUTES: i64 = 5;

/// Wrong codes allowed on one challenge before it is spent (and the account
/// lockout is reached at the same count).
const CHALLENGE_ATTEMPT_LIMIT: i32 = 5;

/// `(confirmed_at, secret_ciphertext)` from `staff_two_step`.
type StatusRow = (Option<DateTime<Utc>>, Option<Vec<u8>>);
/// `(secret_ciphertext, secret_nonce, re_enroll)` from `staff_two_step`.
type SecretRow = (Option<Vec<u8>>, Option<Vec<u8>>, bool);
/// `(secret_ciphertext, secret_nonce, last_used_step)` from `staff_two_step`.
type SignInSecretRow = (Option<Vec<u8>>, Option<Vec<u8>>, Option<i64>);

#[derive(Debug, Serialize)]
pub struct TwoStepStatus {
    /// Two-step sign-in is turned on for this person.
    pub enabled: bool,
    /// An administrator requires it for every staff member.
    pub required: bool,
    /// Setup was started but the first code has not been checked yet.
    pub setup_pending: bool,
    /// Unused recovery codes left.
    pub recovery_codes_left: i64,
}

/// `GET /me/two-step` (staff session).
pub async fn status(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<TwoStepStatus>, AppError> {
    require_staff(&session)?;
    let (enabled, setup_pending, recovery_codes_left) =
        current_status(&state.pool, session.id).await?;
    let required = require_two_step(&state.pool).await?;
    Ok(Json(TwoStepStatus {
        enabled,
        required,
        setup_pending,
        recovery_codes_left,
    }))
}

fn require_staff(session: &Session) -> Result<(), AppError> {
    if session.role == "staff" {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

async fn require_two_step(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let required: Option<bool> =
        sqlx::query_scalar("SELECT require_two_step FROM org_settings WHERE id")
            .fetch_optional(pool)
            .await?;
    Ok(required.unwrap_or(false))
}

/// `(enabled, setup_pending, unused recovery codes)`.
async fn current_status(pool: &PgPool, person_id: Uuid) -> Result<(bool, bool, i64), sqlx::Error> {
    let row: Option<StatusRow> = sqlx::query_as(
        "SELECT confirmed_at, secret_ciphertext FROM staff_two_step WHERE person_id = $1",
    )
    .bind(person_id)
    .fetch_optional(pool)
    .await?;
    let (enabled, setup_pending) = match row {
        Some((Some(_), _)) => (true, false),
        Some((None, Some(_))) => (false, true),
        _ => (false, false),
    };
    let recovery_codes_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM staff_recovery_codes WHERE person_id = $1 AND used_at IS NULL",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await?;
    Ok((enabled, setup_pending, recovery_codes_left))
}

/// True when this person has two-step sign-in turned on.
pub async fn enabled(pool: &PgPool, person_id: Uuid) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM staff_two_step \
         WHERE person_id = $1 AND confirmed_at IS NOT NULL AND secret_ciphertext IS NOT NULL)",
    )
    .bind(person_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// True when an administrator requires two-step sign-in but this staff member
/// has not turned it on yet.
/// For display only; access is decided by [`setup_check`].
pub async fn setup_required(pool: &PgPool, person_id: Uuid) -> bool {
    setup_check(pool, person_id).await.unwrap_or(false)
}

/// The same question, keeping a failed query apart from "no" so that access
/// can be refused when the answer is not known.
pub async fn setup_check(pool: &PgPool, person_id: Uuid) -> Result<bool, sqlx::Error> {
    if !require_two_step(pool).await? {
        return Ok(false);
    }
    let (enabled, _, _) = current_status(pool, person_id).await?;
    Ok(!enabled)
}

#[derive(Debug, Serialize)]
pub struct StartResponse {
    /// The base32 key, for showing in groups of four.
    pub secret: String,
    pub secret_groups: String,
    /// The same key as a link an authenticator app can open.
    pub otpauth_uri: String,
    pub account: String,
    pub issuer: String,
    /// True when a QR image cannot be drawn; the page shows the key instead.
    pub qr_available: bool,
}

#[derive(Debug, Deserialize)]
pub struct StartRequest {
    /// Required when replacing an already-enabled second factor, so a borrowed
    /// session cannot re-enroll it to another authenticator.
    #[serde(default)]
    pub password: Option<String>,
}

/// Check the caller's current password. Used before replacing an enabled
/// second factor, mirroring `/disable`.
async fn verify_current_password(
    state: &AppState,
    person_id: Uuid,
    password: Option<&str>,
) -> Result<(), AppError> {
    let password = password.unwrap_or_default();
    if password.is_empty() {
        return Err(AppError::PlainBadRequest(
            "Enter your current password to change two-step sign-in.".into(),
        ));
    }
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM staff_credentials WHERE person_id = $1")
            .bind(person_id)
            .fetch_optional(&state.pool)
            .await?;
    let hash = hash.ok_or(AppError::Forbidden)?;
    if !auth::verify_password(&hash, password) {
        return Err(AppError::PlainBadRequest(
            "That password did not match.".into(),
        ));
    }
    Ok(())
}

/// `POST /me/two-step/start` (staff session): make a new secret and store it
/// as a pending setup. Turning on is only complete after `/confirm`.
pub async fn start(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<StartRequest>,
) -> Result<Json<StartResponse>, AppError> {
    require_staff(&session)?;
    // Replacing a confirmed second factor changes who can sign in later, so
    // it needs the current password. First-time setup has nothing to replace.
    let replacing = enabled(&state.pool, session.id).await;
    if replacing {
        verify_current_password(&state, session.id, body.password.as_deref()).await?;
    }
    let secret = totp::generate_secret();
    let (ciphertext, nonce) = state.crypto.encrypt(secret.as_bytes())?;
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO staff_two_step \
         (person_id, secret_ciphertext, secret_nonce, confirmed_at, last_used_step, \
          re_enroll, updated_at) \
         VALUES ($1, $2, $3, NULL, NULL, $4, now()) \
         ON CONFLICT (person_id) DO UPDATE SET \
             secret_ciphertext = EXCLUDED.secret_ciphertext, \
             secret_nonce = EXCLUDED.secret_nonce, confirmed_at = NULL, \
             last_used_step = NULL, re_enroll = EXCLUDED.re_enroll, updated_at = now()",
    )
    .bind(session.id)
    .bind(&ciphertext)
    .bind(&nonce)
    .bind(replacing)
    .execute(&mut *tx)
    .await?;
    // A fresh setup replaces any old recovery codes.
    sqlx::query("DELETE FROM staff_recovery_codes WHERE person_id = $1")
        .bind(session.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let issuer = organization_name(&state.pool).await?;
    let account = session
        .email
        .clone()
        .unwrap_or_else(|| session.display_name.clone());
    Ok(Json(StartResponse {
        secret_groups: totp::group_secret(&secret),
        otpauth_uri: totp::otpauth_uri(&secret, &account, &issuer),
        secret,
        account,
        issuer,
        qr_available: false,
    }))
}

async fn organization_name(pool: &PgPool) -> Result<String, sqlx::Error> {
    let name: Option<String> = sqlx::query_scalar("SELECT org_name FROM org_settings WHERE id")
        .fetch_optional(pool)
        .await?;
    Ok(name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("TownCompute")
        .to_string())
}

#[derive(Debug, Deserialize)]
pub struct ConfirmRequest {
    pub code: String,
    /// Required when this setup replaces an already-enabled second factor.
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ConfirmResponse {
    /// Shown once. Only hashes are stored.
    pub recovery_codes: Vec<String>,
}

/// `POST /me/two-step/confirm` (staff session): check one code and turn the
/// second step on. Returns the ten recovery codes once.
pub async fn confirm(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<ConfirmRequest>,
) -> Result<Json<ConfirmResponse>, AppError> {
    require_staff(&session)?;
    let row: Option<SecretRow> = sqlx::query_as(
        "SELECT secret_ciphertext, secret_nonce, re_enroll FROM staff_two_step \
         WHERE person_id = $1 AND confirmed_at IS NULL",
    )
    .bind(session.id)
    .fetch_optional(&state.pool)
    .await?;
    let (ciphertext, nonce, re_enroll) =
        row.ok_or_else(|| AppError::BadRequest("start setting up two-step sign-in first".into()))?;
    if re_enroll {
        verify_current_password(&state, session.id, body.password.as_deref()).await?;
    }
    let secret =
        decrypt_secret(&state, ciphertext.as_deref(), nonce.as_deref()).ok_or_else(|| {
            AppError::BadRequest("the two-step setup has expired; start again".into())
        })?;
    let now = Utc::now();
    let step = totp::verify(&secret, &body.code, now.timestamp()).ok_or_else(|| {
        AppError::PlainBadRequest(
            "That code did not match. Check the time on your phone and try again.".into(),
        )
    })?;

    let codes = totp::new_recovery_codes();
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE staff_two_step SET confirmed_at = $2, last_used_step = $3, \
             re_enroll = false, updated_at = now() WHERE person_id = $1",
    )
    .bind(session.id)
    .bind(now)
    .bind(step)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM staff_recovery_codes WHERE person_id = $1")
        .bind(session.id)
        .execute(&mut *tx)
        .await?;
    for code in &codes {
        sqlx::query("INSERT INTO staff_recovery_codes (person_id, code_hash) VALUES ($1, $2)")
            .bind(session.id)
            .bind(totp::hash_recovery_code(code))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    audit::record(
        &state.pool,
        Some(session.id),
        &session.display_name,
        audit::TWO_STEP_ENABLED,
        Some(session.id),
        Some(&session.display_name),
        serde_json::json!({ "recovery_codes": codes.len() }),
    )
    .await;
    Ok(Json(ConfirmResponse {
        recovery_codes: codes,
    }))
}

#[derive(Debug, Deserialize)]
pub struct DisableRequest {
    /// The current password, so a borrowed session cannot turn the second step
    /// off.
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct OkResponse {
    pub ok: bool,
}

/// `POST /me/two-step/disable` (staff session).
pub async fn disable(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<DisableRequest>,
) -> Result<Json<OkResponse>, AppError> {
    require_staff(&session)?;
    if require_two_step(&state.pool).await? {
        return Err(AppError::Conflict(
            "An administrator requires two-step sign-in for all staff, so it cannot be turned off."
                .into(),
        ));
    }
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM staff_credentials WHERE person_id = $1")
            .bind(session.id)
            .fetch_optional(&state.pool)
            .await?;
    let hash = hash.ok_or(AppError::Forbidden)?;
    if !auth::verify_password(&hash, &body.password) {
        return Err(AppError::PlainBadRequest(
            "That password did not match.".into(),
        ));
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM staff_two_step WHERE person_id = $1")
        .bind(session.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM staff_recovery_codes WHERE person_id = $1")
        .bind(session.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM login_challenges WHERE person_id = $1")
        .bind(session.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    audit::record(
        &state.pool,
        Some(session.id),
        &session.display_name,
        audit::TWO_STEP_DISABLED,
        Some(session.id),
        Some(&session.display_name),
        serde_json::json!({}),
    )
    .await;
    Ok(Json(OkResponse { ok: true }))
}

/// `POST /admin/staff/:id/two-step/reset` (admin session): turn the second
/// step off for another staff member so they can set it up again.
pub async fn admin_reset(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(person_id): Path<Uuid>,
) -> Result<Json<OkResponse>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let target: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT display_name, email FROM people WHERE id = $1 AND role = 'staff'")
            .bind(person_id)
            .fetch_optional(&state.pool)
            .await?;
    let (display_name, _email) = target.ok_or(AppError::PersonNotFound)?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM staff_two_step WHERE person_id = $1")
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM staff_recovery_codes WHERE person_id = $1")
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM login_challenges WHERE person_id = $1")
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    audit::record_staff(
        &state.pool,
        &staff,
        audit::TWO_STEP_RESET,
        Some(person_id),
        Some(&display_name),
        serde_json::json!({}),
    )
    .await;
    Ok(Json(OkResponse { ok: true }))
}

fn decrypt_secret(
    state: &AppState,
    ciphertext: Option<&[u8]>,
    nonce: Option<&[u8]>,
) -> Option<String> {
    let ciphertext = ciphertext?;
    let nonce = nonce?;
    let plain = state.crypto.decrypt(ciphertext, nonce).ok()?;
    String::from_utf8(plain).ok()
}

/// Store the password step's proof. Only the hash of the random token is kept.
pub async fn create_challenge(pool: &PgPool, person_id: Uuid) -> Result<String, sqlx::Error> {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let hash = Sha256::digest(token.as_bytes()).to_vec();
    let expires_at = Utc::now() + Duration::minutes(CHALLENGE_MINUTES);
    sqlx::query(
        "INSERT INTO login_challenges (person_id, token_hash, expires_at) VALUES ($1, $2, $3)",
    )
    .bind(person_id)
    .bind(&hash)
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(token)
}

#[derive(Debug, Deserialize)]
pub struct SecondStepRequest {
    pub challenge: String,
    /// Six digits from the app, or one recovery code.
    pub code: String,
}

/// `POST /auth/two-step`: finish a sign-in whose password step succeeded.
pub async fn sign_in(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SecondStepRequest>,
) -> Result<Response, AppError> {
    let token = body.challenge.trim();
    if token.is_empty() {
        return Err(AppError::PlainBadRequest("sign in again".into()));
    }
    let hash = Sha256::digest(token.as_bytes()).to_vec();
    let now = Utc::now();

    // Claim the challenge under a row lock: validation, the attempt counter and
    // the "used" mark happen in one transaction, so two concurrent submissions
    // of the same challenge cannot both create a session.
    let mut tx = state.pool.begin().await?;
    let challenge: Option<(Uuid, i32)> = sqlx::query_as(
        "SELECT person_id, attempts FROM login_challenges \
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > $2 FOR UPDATE",
    )
    .bind(&hash)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    let (person_id, attempts) = challenge.ok_or_else(|| {
        AppError::PlainBadRequest("That sign-in took too long. Start again.".into())
    })?;

    let (display_name, email, staff_role): (String, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT display_name, email, staff_role FROM people \
             WHERE id = $1 AND role = 'staff'",
        )
        .bind(person_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::Forbidden)?;

    // The password step no longer clears the account lock, so check it here
    // before any code is looked at.
    let account_key = email
        .as_deref()
        .map(lockout::account_key)
        .unwrap_or_default();
    let locked: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT until FROM login_lockouts \
         WHERE scope = 'account' AND key = $1 AND until > $2",
    )
    .bind(&account_key)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(until) = locked {
        return Ok(locked_response(lockout::Lock {
            until,
            minutes_left: lockout::minutes_left(until, now),
        }));
    }

    let row: Option<SignInSecretRow> = sqlx::query_as(
        "SELECT secret_ciphertext, secret_nonce, last_used_step FROM staff_two_step \
         WHERE person_id = $1 AND confirmed_at IS NOT NULL",
    )
    .bind(person_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (ciphertext, nonce, last_used_step) = row.ok_or_else(|| AppError::Forbidden)?;
    let secret = decrypt_secret(&state, ciphertext.as_deref(), nonce.as_deref())
        .ok_or_else(|| AppError::Forbidden)?;

    let code = totp::normalize_code(&body.code);
    let matched_step = totp::verify(&secret, &code, now.timestamp())
        .filter(|step| last_used_step.map(|last| *step > last).unwrap_or(true));
    // A recovery code is letters and digits, so it may contain no digits at
    // all. Try it whenever the TOTP check did not match.
    let used_recovery = if matched_step.is_none() {
        use_recovery_code(&mut tx, person_id, &body.code).await?
    } else {
        false
    };
    if matched_step.is_none() && !used_recovery {
        // Count the wrong code on this challenge and spend it at the limit,
        // then count it toward the account lock. Without this a stolen staff
        // password could guess codes forever on fresh challenges.
        sqlx::query(
            "UPDATE login_challenges SET attempts = attempts + 1, \
                 used_at = CASE WHEN attempts + 1 >= $2 THEN now() ELSE used_at END \
             WHERE token_hash = $1",
        )
        .bind(&hash)
        .bind(CHALLENGE_ATTEMPT_LIMIT)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        audit::record(
            &state.pool,
            Some(person_id),
            &display_name,
            audit::SIGN_IN_FAILURE,
            Some(person_id),
            Some(&display_name),
            serde_json::json!({ "step": "two_step", "attempt": attempts + 1 }),
        )
        .await;
        let (_, lock) = lockout::record_failure(
            &state.pool,
            "account",
            &account_key,
            lockout::ACCOUNT_LIMIT,
            now,
        )
        .await?;
        if let Some(until) = lock {
            return Ok(locked_response(lockout::Lock {
                until,
                minutes_left: lockout::minutes_left(until, now),
            }));
        }
        return Ok(error_response_code(
            StatusCode::FORBIDDEN,
            "That code did not match.",
            "two_step_bad_code",
        ));
    }

    // Spend the challenge and remember the accepted step so the same code
    // cannot be replayed inside its 30-second window.
    sqlx::query("UPDATE login_challenges SET used_at = now() WHERE token_hash = $1")
        .bind(&hash)
        .execute(&mut *tx)
        .await?;
    if let Some(step) = matched_step {
        sqlx::query("UPDATE staff_two_step SET last_used_step = $2, updated_at = now() WHERE person_id = $1")
            .bind(person_id)
            .bind(step)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    let key = email
        .as_deref()
        .map(lockout::account_key)
        .unwrap_or_default();
    if !key.is_empty() {
        let _ = lockout::clear(&state.pool, "account", &key).await;
    }

    let token = auth::create_session(&state.pool, person_id)
        .await
        .map_err(|_| AppError::Forbidden)?;
    // An admin signing in teaches the hub its own web address, so an upgraded
    // hub can send reset links without needing an invite first.
    if staff_role.as_deref() == Some("admin") {
        if let Some(origin) = headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
        {
            if let Err(error) = crate::email::remember_origin(&state.pool, origin).await {
                tracing::warn!(%error, "could not remember the dashboard origin");
            }
        }
    }
    audit::record(
        &state.pool,
        Some(person_id),
        &display_name,
        audit::SIGN_IN,
        Some(person_id),
        Some(&display_name),
        serde_json::json!({ "method": if used_recovery { "recovery_code" } else { "code" } }),
    )
    .await;
    let me = MeResponse::load(&state.pool, person_id).await?;
    Ok(accounts::with_session_cookie(
        me,
        &token,
        state.cookie_secure,
    ))
}

/// Mark one unused recovery code as spent, inside the caller's transaction.
/// True when one matched.
async fn use_recovery_code(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    person_id: Uuid,
    code: &str,
) -> Result<bool, AppError> {
    let normalized = totp::normalize_recovery_code(code);
    if normalized.len() != 12 {
        return Ok(false);
    }
    let hash = totp::hash_recovery_code(code);
    let affected = sqlx::query(
        "UPDATE staff_recovery_codes SET used_at = now() \
         WHERE person_id = $1 AND code_hash = $2 AND used_at IS NULL",
    )
    .bind(person_id)
    .bind(&hash)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(affected == 1)
}

/// True when this person has an unconfirmed setup row.
pub async fn pending(pool: &PgPool, person_id: Uuid) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM staff_two_step \
         WHERE person_id = $1 AND confirmed_at IS NULL AND secret_ciphertext IS NOT NULL)",
    )
    .bind(person_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

/// Response used by the login route when the second step is needed.
pub fn challenge_response(challenge: &str) -> Response {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "two_step_required": true,
            "challenge": challenge,
        })),
    )
        .into_response()
}

/// Response for a locked account or address. The same words are used whether
/// or not the email exists.
pub fn locked_response(lock: lockout::Lock) -> Response {
    let minutes = lock.minutes_left;
    let message = format!(
        "Too many wrong passwords. Please try again in {minutes} minute{}.",
        if minutes == 1 { "" } else { "s" }
    );
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(serde_json::json!({
            "error": message,
            "code": "locked",
            "minutes_left": minutes,
            "locked_until": lock.until,
        })),
    )
        .into_response();
    if let Ok(value) = axum::http::HeaderValue::from_str(&(minutes * 60).to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}
