//! Password credentials and session cookies for staff, members and guests.

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::AppState;

/// Session lifetime: 8 hours.
pub const SESSION_TTL_HOURS: i64 = 8;
pub const SESSION_TTL_SECS: i64 = SESSION_TTL_HOURS * 3600;
pub const SESSION_COOKIE: &str = "tc_session";

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("unauthorized")]
    Unauthorized,
    /// The person is paused. The text is shown to them as-is.
    #[error("{0}")]
    Paused(String),
    /// An administrator requires two-step sign-in and this staff member has
    /// not turned it on yet. Everything except the setup screen is refused.
    #[error("two-step sign-in must be set up first")]
    TwoStepSetupRequired,
    /// Whether that rule applies could not be read, so the request is refused.
    #[error("could not check two-step sign-in: {0}")]
    TwoStepUnknown(sqlx::Error),
    #[error("password hashing failed")]
    Hash,
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        match self {
            AuthError::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({ "error": "unauthorized" })),
            )
                .into_response(),
            AuthError::Paused(message) => (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": message, "code": "account_paused" })),
            )
                .into_response(),
            AuthError::TwoStepSetupRequired => (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "error": "Set up two-step sign-in before using the dashboard.",
                    "code": "two_step_setup_required",
                })),
            )
                .into_response(),
            AuthError::TwoStepUnknown(error) => {
                tracing::error!(%error, "two-step rule check failed");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(serde_json::json!({
                        "error": "We could not check two-step sign-in just now. Please try again in a minute.",
                        "code": "two_step_check_failed",
                    })),
                )
                    .into_response()
            }
            AuthError::Hash => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "internal error" })),
            )
                .into_response(),
            AuthError::Database(error) => {
                // The page says only "internal error"; the real reason goes to
                // the log so a staff member can find it.
                tracing::error!(%error, "auth database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": "internal error" })),
                )
                    .into_response()
            }
        }
    }
}

/// Hash a password with Argon2id (default params) and return a PHC string.
pub fn hash_password(password: &str) -> Result<String, AuthError> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| AuthError::Hash)?;
    Ok(hash.to_string())
}

/// Verify a password against a stored PHC string.
pub fn verify_password(hash: &str, password: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// A fresh opaque session token and the SHA-256 hash to store.
pub struct NewSessionToken {
    pub token: String,
    pub hash: Vec<u8>,
}

pub fn new_session_token() -> NewSessionToken {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let hash = hash_token(&token);
    NewSessionToken { token, hash }
}

pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Build the `Set-Cookie` header value for a session token.
pub fn session_cookie(token: &str, secure: bool) -> HeaderValue {
    let mut value = format!(
        "{SESSION_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_TTL_SECS}"
    );
    if secure {
        value.push_str("; Secure");
    }
    HeaderValue::from_str(&value).expect("cookie value is valid header text")
}

/// Build the `Set-Cookie` header value that clears the session cookie.
pub fn clear_session_cookie(secure: bool) -> HeaderValue {
    let mut value = format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    if secure {
        value.push_str("; Secure");
    }
    HeaderValue::from_str(&value).expect("cookie value is valid header text")
}

/// Extract the session token from request cookies.
pub fn cookie_token(parts: &Parts) -> Option<String> {
    let cookies = parts.headers.get(header::COOKIE)?.to_str().ok()?;
    cookies.split(';').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name.trim() == SESSION_COOKIE).then(|| value.trim().to_string())
    })
}

/// Any signed-in person (staff, member or guest) with a live session.
#[derive(Debug, Clone, Serialize)]
pub struct Session {
    #[serde(skip)]
    pub session_id: Uuid,
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
    pub staff_role: Option<String>,
}

/// `(session id, person id, display name, email, role, staff role, status)`.
type SessionRow = (
    Uuid,
    Uuid,
    String,
    Option<String>,
    String,
    Option<String>,
    String,
);

const SESSION_QUERY: &str =
    "SELECT s.id, p.id, p.display_name, p.email, p.role, p.staff_role, p.status \
         FROM sessions s JOIN people p ON p.id = s.person_id \
         WHERE s.token_hash = $1 AND s.revoked_at IS NULL \
           AND s.expires_at > now()";

async fn session_row(pool: &PgPool, hash: &[u8]) -> Result<Option<SessionRow>, sqlx::Error> {
    sqlx::query_as(SESSION_QUERY)
        .bind(hash)
        .fetch_optional(pool)
        .await
}

/// True when the error means the connection went away (a database restart, a
/// dropped network link, the server closing the connection), not that the
/// query itself is wrong.
fn connection_lost(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Io(_) | sqlx::Error::Protocol(_) | sqlx::Error::PoolClosed => true,
        sqlx::Error::Database(database) => match database.code() {
            Some(code) => {
                // 08xxx: connection exception. 57P01-03: the server is shutting
                // down, crashing or cannot accept connections. 53300: too many
                // connections.
                code.starts_with("08")
                    || matches!(code.as_ref(), "57P01" | "57P02" | "57P03" | "53300")
            }
            None => false,
        },
        _ => false,
    }
}

/// Read the session row for a token hash.
///
/// A pooled connection can be lost between checkout and the query, for example
/// when the database restarts. This is a read, so trying once more on a fresh
/// connection is safe; without it a signed-in person's page turns into a 500.
async fn fetch_session(pool: &PgPool, hash: &[u8]) -> Result<Option<SessionRow>, sqlx::Error> {
    match session_row(pool, hash).await {
        Err(error) if connection_lost(&error) => {
            tracing::warn!(%error, "session lookup lost its database connection; trying once more");
            session_row(pool, hash).await
        }
        result => result,
    }
}

impl FromRequestParts<AppState> for Session {
    type Rejection = AuthError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = cookie_token(parts).ok_or(AuthError::Unauthorized)?;
        let hash = hash_token(&token);
        let row = fetch_session(&state.pool, &hash).await?;

        let (session_id, id, display_name, email, role, staff_role, status) =
            row.ok_or(AuthError::Unauthorized)?;
        // A removed person signs in like an unknown one; their sessions are
        // deleted when they are removed, so this is the belt to that braces.
        if status == "removed" {
            return Err(AuthError::Unauthorized);
        }
        if status == "suspended" {
            return Err(AuthError::Paused(paused_message(&state.pool).await?));
        }
        Ok(Session {
            session_id,
            id,
            display_name,
            email,
            role,
            staff_role,
        })
    }
}

/// A signed-in staff member with a live session. `/admin/*` routes require it.
#[derive(Debug, Clone, Serialize)]
pub struct StaffSession {
    #[serde(skip)]
    pub session_id: Uuid,
    pub id: Uuid,
    pub display_name: String,
    pub email: Option<String>,
    pub role: String,
}

impl FromRequestParts<AppState> for StaffSession {
    type Rejection = AuthError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, state).await?;
        if session.role != "staff" {
            return Err(AuthError::Unauthorized);
        }
        // When an administrator requires two-step sign-in, a staff member who
        // has not turned it on yet reaches nothing but the setup screen.
        if crate::two_step::setup_check(&state.pool, session.id)
            .await
            .map_err(AuthError::TwoStepUnknown)?
        {
            return Err(AuthError::TwoStepSetupRequired);
        }
        Ok(StaffSession {
            session_id: session.session_id,
            id: session.id,
            display_name: session.display_name,
            email: session.email,
            role: session.role,
        })
    }
}

/// Create (or update) a staff person and their password credential.
pub async fn create_staff(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    password: &str,
) -> Result<Uuid, AuthError> {
    let password_hash = hash_password(password)?;
    let mut tx = pool.begin().await?;
    // The person's own earlier chats must not turn into staff records.
    crate::chat_lock::mark_before_staff(&mut tx, email).await?;
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role, staff_role) \
         VALUES ($1, $2, 'staff', 'admin') \
         ON CONFLICT (email) DO UPDATE \
         SET display_name = EXCLUDED.display_name, role = 'staff', staff_role = 'admin' \
         RETURNING id",
    )
    .bind(display_name)
    .bind(email)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, $2) \
         ON CONFLICT (person_id) DO UPDATE \
         SET password_hash = EXCLUDED.password_hash, updated_at = now()",
    )
    .bind(person_id)
    .bind(password_hash)
    .execute(&mut *tx)
    .await?;

    // Staff can chat too, so they get an account like members do.
    sqlx::query(
        "INSERT INTO accounts (person_id, kind, status) SELECT $1, 'staff', 'active' \
         WHERE NOT EXISTS (SELECT 1 FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(person_id)
}

/// Insert a session row, returning the plaintext token for the cookie.
pub async fn create_session(pool: &PgPool, person_id: Uuid) -> Result<String, AuthError> {
    let NewSessionToken { token, hash } = new_session_token();
    let expires_at: DateTime<Utc> = Utc::now() + Duration::hours(SESSION_TTL_HOURS);
    sqlx::query("INSERT INTO sessions (person_id, token_hash, expires_at) VALUES ($1, $2, $3)")
        .bind(person_id)
        .bind(&hash)
        .bind(expires_at)
        .execute(pool)
        .await?;
    Ok(token)
}

/// The plain message a paused person sees, naming their organization.
pub async fn paused_message(pool: &PgPool) -> Result<String, AuthError> {
    let org: Option<String> = sqlx::query_scalar("SELECT org_name FROM org_settings WHERE id")
        .fetch_optional(pool)
        .await?;
    let org = org
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("your organization");
    Ok(format!("Your account is paused. Please contact {org}."))
}

pub async fn revoke_session(pool: &PgPool, session_id: Uuid) -> Result<(), AuthError> {
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use sqlx::postgres::PgPoolOptions;
    use sqlx::{Connection, PgConnection};

    fn with_database(url: &str, database: &str) -> String {
        let base = url.rsplit_once('/').expect("URL has a /database").0;
        format!("{base}/{database}")
    }

    /// A pooled connection can be lost between checkout and the query: a
    /// database restart or a dropped network link does the same thing in the
    /// field. The lookup is a read that is safe to repeat, so a lost
    /// connection must not turn a signed-in person's page into a 500.
    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn a_lost_connection_is_retried_once() {
        dotenvy::dotenv().ok();
        let test_url = std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL is set");
        let admin_url = with_database(&test_url, "postgres");
        let name = format!("towncompute_authtest_{}", std::process::id());

        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("admin connect");
        sqlx::query(&format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
            .execute(&mut admin)
            .await
            .expect("drop old test database");
        sqlx::query(&format!("CREATE DATABASE \"{name}\""))
            .execute(&mut admin)
            .await
            .expect("create test database");
        drop(admin);

        let database_url = with_database(&test_url, &name);
        let setup = PgPoolOptions::new()
            .max_connections(2)
            .connect(&database_url)
            .await
            .expect("connect to test database");
        sqlx::migrate!("./migrations")
            .run(&setup)
            .await
            .expect("migrations run");
        let person = create_staff(&setup, "admin@example.test", "Test Admin", "password")
            .await
            .expect("create admin");
        let token = create_session(&setup, person)
            .await
            .expect("create session");
        let hash = hash_token(&token);
        setup.close().await;

        // Once armed, the first time this pool hands out an idle connection,
        // that connection's backend is terminated just after the pool's own
        // liveness check and before the query runs.
        let armed = Arc::new(AtomicBool::new(false));
        let killed = Arc::new(AtomicBool::new(false));
        let hook_armed = armed.clone();
        let hook_killed = killed.clone();
        let hook_admin_url = admin_url.clone();
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .before_acquire(move |conn: &mut PgConnection, _meta| {
                let admin_url = hook_admin_url.clone();
                let armed = hook_armed.clone();
                let killed = hook_killed.clone();
                Box::pin(async move {
                    if armed.load(Ordering::SeqCst) && !killed.swap(true, Ordering::SeqCst) {
                        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                            .fetch_one(&mut *conn)
                            .await?;
                        let mut admin = PgConnection::connect(&admin_url).await?;
                        sqlx::query("SELECT pg_terminate_backend($1)")
                            .bind(pid)
                            .execute(&mut admin)
                            .await?;
                        // Wait until the backend is really gone, so the query
                        // cannot slip in before the connection dies.
                        for _ in 0..100 {
                            let alive: Option<i32> =
                                sqlx::query_scalar("SELECT 1 FROM pg_stat_activity WHERE pid = $1")
                                    .bind(pid)
                                    .fetch_optional(&mut admin)
                                    .await?;
                            if alive.is_none() {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        }
                        admin.close().await?;
                    }
                    Ok(true)
                })
            })
            .connect(&database_url)
            .await
            .expect("connect the pool");
        // Warm one connection so the lookup reuses it instead of opening one.
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&pool)
            .await
            .expect("warm the pool");
        // The connection goes back to the idle queue on a background task.
        for _ in 0..200 {
            if pool.num_idle() > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(pool.num_idle() > 0, "the warm connection is idle");
        armed.store(true, Ordering::SeqCst);

        let row = fetch_session(&pool, &hash)
            .await
            .expect("a lost connection is retried, not returned as an error");
        assert!(row.is_some(), "the session was found after the retry");
        assert!(killed.load(Ordering::SeqCst), "the connection was killed");

        pool.close().await;
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("admin connect");
        let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
            .execute(&mut admin)
            .await;
    }
}
