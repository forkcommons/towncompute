//! Locked chat history.
//!
//! Each member and guest has an X25519 key pair made in their browser. The hub
//! keeps the public key and seals every saved title, message and source list to
//! it (libsodium's sealed box). Only the private key opens them, and the hub
//! never has it: it stores two copies of it that are already locked, one with
//! the person's password and one with their backup code. A guest has no
//! password, so a guest's private key stays in the guest's browser.
//!
//! The hub can therefore save an answer after the page is closed, but it cannot
//! read a saved chat back. Staff chats are not locked.

use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use crypto_box::PublicKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{self, AuthError, Session};
use crate::{lockout, two_step, AppError, AppState};

/// The title of a chat that has no question yet. It holds no chat text.
pub const UNTITLED: &str = "New chat";

/// Rows sealed per statement when old plain chats are converted.
const CONVERT_BATCH: i64 = 200;

/// The weakest password settings the hub accepts for a stored key copy:
/// Argon2id with 64 MiB and 3 passes.
const KDF_MIN_MEM: u64 = 64 * 1024 * 1024;
const KDF_MAX_MEM: u64 = 1024 * 1024 * 1024;
const KDF_MIN_OPS: u32 = 3;
const KDF_MAX_OPS: u32 = 20;

/// True when this person's chats are saved locked. Staff chats are not.
pub fn applies_to(role: &str) -> bool {
    role != "staff"
}

/// Seals text to one person's public key.
#[derive(Clone)]
pub struct Sealer(PublicKey);

impl Sealer {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        PublicKey::from_slice(bytes).ok().map(Self)
    }

    /// Base64 of a sealed box holding `text`.
    pub fn seal(&self, text: &str) -> Result<String, AppError> {
        self.0
            .seal(&mut rand::rngs::OsRng, text.as_bytes())
            .map(|sealed| BASE64.encode(sealed))
            .map_err(|_| {
                tracing::error!("could not lock chat text");
                AppError::Coded {
                    status: StatusCode::INTERNAL_SERVER_ERROR,
                    code: "chat_lock_failed",
                    message: "The chat could not be locked, so it was not saved.".into(),
                }
            })
    }

    /// A sealed source list, kept in the jsonb column as one JSON string.
    pub fn seal_json(&self, value: &Value) -> Result<Value, AppError> {
        self.seal(&value.to_string()).map(Value::String)
    }

    pub fn public_key_bytes(&self) -> Vec<u8> {
        self.0.as_bytes().to_vec()
    }

    pub fn public_key_base64(&self) -> String {
        BASE64.encode(self.0.as_bytes())
    }
}

/// The page must make a key before anything is saved.
fn key_required() -> AppError {
    AppError::Coded {
        status: StatusCode::CONFLICT,
        code: "chat_key_required",
        message: "Your chats need a lock before they can be saved. Reload this page.".into(),
    }
}

/// The person's sealer, or 409 `chat_key_required`.
pub async fn sealer_for(pool: &PgPool, person_id: Uuid) -> Result<Sealer, AppError> {
    let key: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT public_key FROM chat_keys WHERE person_id = $1")
            .bind(person_id)
            .fetch_optional(pool)
            .await?;
    key.as_deref()
        .and_then(Sealer::from_bytes)
        .ok_or_else(key_required)
}

/// The private key locked with a key made from the password. The settings are
/// stored with it so a later version can raise them.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordLocked {
    pub alg: String,
    pub ops: u32,
    pub mem: u64,
    pub salt: String,
    pub nonce: String,
    pub data: String,
}

/// The private key locked with the backup code.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLocked {
    pub alg: String,
    pub nonce: String,
    pub data: String,
}

fn has_len(value: &str, len: usize) -> bool {
    BASE64.decode(value).is_ok_and(|bytes| bytes.len() == len)
}

fn bad_key() -> AppError {
    AppError::BadRequest("the chat key is not valid".into())
}

/// A locked private key: 32 bytes plus the 16-byte tag.
const LOCKED_KEY_LEN: usize = 48;

impl PasswordLocked {
    fn to_checked_json(&self) -> Result<Value, AppError> {
        let ok = self.alg == "argon2id13"
            && (KDF_MIN_OPS..=KDF_MAX_OPS).contains(&self.ops)
            && (KDF_MIN_MEM..=KDF_MAX_MEM).contains(&self.mem)
            && has_len(&self.salt, 16)
            && has_len(&self.nonce, 24)
            && has_len(&self.data, LOCKED_KEY_LEN);
        if ok {
            Ok(json!(self))
        } else {
            Err(bad_key())
        }
    }
}

impl RecoveryLocked {
    fn to_checked_json(&self) -> Result<Value, AppError> {
        let ok = self.alg == "blake2b"
            && has_len(&self.nonce, 24)
            && has_len(&self.data, LOCKED_KEY_LEN);
        if ok {
            Ok(json!(self))
        } else {
            Err(bad_key())
        }
    }
}

#[derive(Debug, Serialize)]
pub struct KeyView {
    /// True when this person has, or will have, chats that must be locked.
    pub needed: bool,
    /// False for a guest who never set a password: no locked copies are kept.
    pub has_password: bool,
    pub public_key: Option<String>,
    pub password_locked: Option<Value>,
    pub recovery_locked: Option<Value>,
    /// Saved chats only this person's key opens.
    pub locked_chats: i64,
}

type KeyRow = (Vec<u8>, Option<Value>, Option<Value>);

/// `GET /me/chat-key`: this person's public key and locked copies.
pub async fn get(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<KeyView>, AppError> {
    let keep: bool = sqlx::query_scalar("SELECT keep_chat_history FROM org_settings WHERE id")
        .fetch_one(&state.pool)
        .await?;
    let row: Option<KeyRow> = sqlx::query_as(
        "SELECT public_key, password_locked, recovery_locked FROM chat_keys WHERE person_id = $1",
    )
    .bind(session.id)
    .fetch_optional(&state.pool)
    .await?;
    let locked_chats: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chats WHERE person_id = $1 AND sealed AND deleted_at IS NULL",
    )
    .bind(session.id)
    .fetch_one(&state.pool)
    .await?;
    let (public_key, password_locked, recovery_locked) = match row {
        Some((key, password, recovery)) => (Some(BASE64.encode(key)), password, recovery),
        None => (None, None, None),
    };
    Ok(Json(KeyView {
        needed: keep
            && (applies_to(&session.role) || has_private_plain(&state.pool, session.id).await?),
        has_password: has_password(&state.pool, &session).await?,
        public_key,
        password_locked,
        recovery_locked,
        locked_chats,
    }))
}

/// True when this person signs in with a password. A guest does not, unless the
/// guest accepted a member invite.
async fn has_password(pool: &PgPool, session: &Session) -> Result<bool, sqlx::Error> {
    if session.role != "guest" {
        return Ok(true);
    }
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM member_credentials WHERE person_id = $1)")
        .bind(session.id)
        .fetch_one(pool)
        .await
}

/// Mark the chats a person wrote before joining the staff. They stay private:
/// never exported as staff chats and never continued. Call it before the role
/// changes; it does nothing for a person who is staff already.
pub async fn mark_before_staff(
    tx: &mut sqlx::PgConnection,
    email: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE chats c SET before_staff = true FROM people p \
         WHERE p.id = c.person_id AND lower(p.email) = lower($1) AND p.role <> 'staff' \
           AND (c.sealed OR c.title <> $2 \
                OR EXISTS (SELECT 1 FROM chat_messages m WHERE m.chat_id = c.id))",
    )
    .bind(email)
    .bind(UNTITLED)
    .execute(tx)
    .await?;
    Ok(())
}

/// True when a staff person still has private chats without a lock.
async fn has_private_plain(pool: &PgPool, person_id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 FROM chats c \
         WHERE c.person_id = $1 AND c.before_staff AND {HOLDS_PLAIN_TEXT})"
    ))
    .bind(person_id)
    .fetch_one(pool)
    .await
}

/// SQL: chat `c` still holds text without a lock.
const HOLDS_PLAIN_TEXT: &str = "((NOT c.sealed AND c.title <> 'New chat') OR EXISTS ( \
     SELECT 1 FROM chat_messages m WHERE m.chat_id = c.id AND NOT m.sealed))";

/// SQL: chat `c` of person `p` should be locked but is not.
const NOT_LOCKED: &str = "(p.role <> 'staff' OR c.before_staff)";

/// SQL: person `p` can sign in now or after a pause ends. A removed person
/// cannot, and neither can a guest without a password whose session is over.
const CAN_SIGN_IN: &str = "(p.status <> 'removed' AND ( \
     EXISTS (SELECT 1 FROM staff_credentials k WHERE k.person_id = p.id) \
     OR EXISTS (SELECT 1 FROM member_credentials k WHERE k.person_id = p.id) \
     OR EXISTS (SELECT 1 FROM sessions s WHERE s.person_id = p.id \
                AND s.revoked_at IS NULL AND s.expires_at > now())))";

/// Check this person's own password. `Ok(Some(response))` is a refusal to send
/// back. Wrong tries count toward the same lock as wrong tries at sign-in.
async fn check_password(
    state: &AppState,
    session: &Session,
    headers: &HeaderMap,
    peer: std::net::SocketAddr,
    password: &str,
) -> Result<Option<Response>, AppError> {
    let email = session.email.as_deref().unwrap_or("");
    let account_key = lockout::account_key(email);
    let ip_key = lockout::request_ip(headers, Some(peer.ip()), &state.trusted_proxies);
    let now = chrono::Utc::now();
    if let Some(lock) = lockout::check(&state.pool, &account_key, &ip_key, now).await? {
        return Ok(Some(two_step::locked_response(lock)));
    }
    let query = if session.role == "staff" {
        "SELECT password_hash FROM staff_credentials WHERE person_id = $1"
    } else {
        "SELECT password_hash FROM member_credentials WHERE person_id = $1"
    };
    let hash: Option<String> = sqlx::query_scalar(query)
        .bind(session.id)
        .fetch_optional(&state.pool)
        .await?;
    let hash = hash.ok_or(AppError::Forbidden)?;
    if !auth::verify_password(&hash, password) {
        crate::record_login_failure(state, &account_key, &ip_key, email, now)
            .await
            .map_err(|error| match error {
                AuthError::Database(error) => AppError::Database(error),
                _ => AppError::Forbidden,
            })?;
        return Ok(Some(crate::error_response_code(
            StatusCode::FORBIDDEN,
            "That password is not right.",
            "wrong_password",
        )));
    }
    Ok(None)
}

#[derive(Debug, Deserialize)]
pub struct CreateKeyRequest {
    pub public_key: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub password_locked: Option<PasswordLocked>,
    #[serde(default)]
    pub recovery_locked: Option<RecoveryLocked>,
}

/// `POST /me/chat-key`: store a new key and lock every old plain chat, in one
/// transaction. An existing key is never replaced here.
pub async fn create(
    State(state): State<AppState>,
    session: Session,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CreateKeyRequest>,
) -> Result<Response, AppError> {
    // Staff chats are the organization's records and are never locked. Only the
    // private chats from before the person joined the staff are.
    let is_staff = !applies_to(&session.role);
    if is_staff && !has_private_plain(&state.pool, session.id).await? {
        return Err(AppError::Forbidden);
    }
    let public_key = BASE64.decode(&body.public_key).map_err(|_| bad_key())?;
    let sealer = Sealer::from_bytes(&public_key).ok_or_else(bad_key)?;
    let (password_locked, recovery_locked) = if !has_password(&state.pool, &session).await? {
        if body.password_locked.is_some() || body.recovery_locked.is_some() {
            return Err(bad_key());
        }
        (None, None)
    } else {
        let (Some(by_password), Some(by_code)) = (&body.password_locked, &body.recovery_locked)
        else {
            return Err(bad_key());
        };
        let copies = (by_password.to_checked_json()?, by_code.to_checked_json()?);
        let password = body.password.as_deref().unwrap_or("");
        if let Some(refusal) = check_password(&state, &session, &headers, peer, password).await? {
            return Ok(refusal);
        }
        (Some(copies.0), Some(copies.1))
    };

    let mut tx = state.pool.begin().await?;
    let stored = sqlx::query(
        "INSERT INTO chat_keys (person_id, public_key, password_locked, recovery_locked) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (person_id) DO NOTHING",
    )
    .bind(session.id)
    .bind(&public_key)
    .bind(&password_locked)
    .bind(&recovery_locked)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if stored == 0 {
        return Err(AppError::Coded {
            status: StatusCode::CONFLICT,
            code: "chat_key_exists",
            message: "Your chats already have a lock. Reload this page.".into(),
        });
    }
    let converted = seal_old_chats(&mut tx, session.id, &sealer, is_staff).await?;
    tx.commit().await?;
    if converted > 0 {
        vacuum_later(state.pool.clone());
    }
    Ok((StatusCode::CREATED, Json(json!({ "ok": true }))).into_response())
}

/// Seal every plain title and message of one person, or for staff only those
/// from before they joined the staff. Returns the row count.
async fn seal_old_chats(
    tx: &mut sqlx::PgConnection,
    person_id: Uuid,
    sealer: &Sealer,
    before_staff_only: bool,
) -> Result<u64, AppError> {
    let mut converted = 0;
    loop {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, title FROM chats \
             WHERE person_id = $1 AND NOT sealed AND title <> $2 \
               AND (before_staff OR NOT $4) LIMIT $3",
        )
        .bind(person_id)
        .bind(UNTITLED)
        .bind(CONVERT_BATCH)
        .bind(before_staff_only)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (id, title) in &rows {
            converted += sqlx::query("UPDATE chats SET title = $2, sealed = true WHERE id = $1")
                .bind(id)
                .bind(sealer.seal(title)?)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        }
    }
    loop {
        let rows: Vec<(Uuid, String, Option<Value>)> = sqlx::query_as(
            "SELECT m.id, m.content, m.sources FROM chat_messages m \
             JOIN chats c ON c.id = m.chat_id \
             WHERE c.person_id = $1 AND NOT m.sealed \
               AND (c.before_staff OR NOT $3) LIMIT $2",
        )
        .bind(person_id)
        .bind(CONVERT_BATCH)
        .bind(before_staff_only)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (id, content, sources) in &rows {
            let sources = sources
                .as_ref()
                .map(|value| sealer.seal_json(value))
                .transpose()?;
            converted += sqlx::query(
                "UPDATE chat_messages SET content = $2, sources = $3, sealed = true WHERE id = $1",
            )
            .bind(id)
            .bind(sealer.seal(content)?)
            .bind(sources)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
    }
    Ok(converted)
}

/// Runs one job at a time. A call while a job runs waits for one more run; more
/// calls join that one, because it starts after all of them.
struct OneAtATime {
    waiting: AtomicBool,
    running: tokio::sync::Mutex<()>,
}

impl OneAtATime {
    const fn new() -> Self {
        Self {
            waiting: AtomicBool::new(false),
            running: tokio::sync::Mutex::const_new(()),
        }
    }

    async fn run(&self, job: impl std::future::Future<Output = ()>) {
        if self.waiting.swap(true, Ordering::SeqCst) {
            return;
        }
        let _running = self.running.lock().await;
        self.waiting.store(false, Ordering::SeqCst);
        job.await;
    }
}

static CLEANUP: OneAtATime = OneAtATime::new();

/// Let PostgreSQL clear out the old plain rows a conversion or a delete leaves
/// behind. VACUUM cannot run inside a transaction, so it runs after the commit.
/// After an update many people lock their chats at once, so only one runs.
pub fn vacuum_later(pool: PgPool) {
    tokio::spawn(CLEANUP.run(async move {
        for statement in ["VACUUM chats", "VACUUM chat_messages"] {
            if let Err(error) = sqlx::query(statement).execute(&pool).await {
                tracing::warn!(%error, "could not clean up old unlocked chat rows");
            }
        }
    }));
}

#[derive(Debug, Deserialize)]
pub struct CheckPasswordRequest {
    pub password: String,
}

/// `POST /me/chat-key/password`: is this the person's password? The page asks
/// before it shows a backup code, so nobody writes down a code that is never
/// used because of a typing mistake.
pub async fn verify(
    State(state): State<AppState>,
    session: Session,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CheckPasswordRequest>,
) -> Result<Response, AppError> {
    let refusal = check_password(&state, &session, &headers, peer, &body.password).await?;
    Ok(refusal.unwrap_or_else(|| Json(json!({ "ok": true })).into_response()))
}

#[derive(Debug, Deserialize)]
pub struct RelockRequest {
    pub password: String,
    pub public_key: String,
    pub password_locked: PasswordLocked,
    /// Only for a guest who now has a password and whose key has no copies yet.
    #[serde(default)]
    pub recovery_locked: Option<RecoveryLocked>,
}

/// `PUT /me/chat-key/password`: after a password reset, replace the copy that
/// the old password locked. The key itself does not change. A guest who set a
/// password stores the first backup code copy here too; a stored code copy is
/// never replaced, because the person wrote that code down.
pub async fn relock(
    State(state): State<AppState>,
    session: Session,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RelockRequest>,
) -> Result<Response, AppError> {
    let locked = body.password_locked.to_checked_json()?;
    let recovery = body
        .recovery_locked
        .as_ref()
        .map(RecoveryLocked::to_checked_json)
        .transpose()?;
    let public_key = BASE64.decode(&body.public_key).map_err(|_| bad_key())?;
    if let Some(refusal) = check_password(&state, &session, &headers, peer, &body.password).await? {
        return Ok(refusal);
    }
    let updated = sqlx::query(
        "UPDATE chat_keys SET password_locked = $3, \
                recovery_locked = COALESCE(recovery_locked, $4), updated_at = now() \
         WHERE person_id = $1 AND public_key = $2 \
           AND COALESCE(recovery_locked, $4) = COALESCE($4, recovery_locked)",
    )
    .bind(session.id)
    .bind(&public_key)
    .bind(&locked)
    .bind(&recovery)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if updated == 0 {
        return Err(key_changed());
    }
    Ok(Json(json!({ "ok": true })).into_response())
}

/// The page holds a different key from the one stored here.
pub fn key_changed() -> AppError {
    AppError::Coded {
        status: StatusCode::CONFLICT,
        code: "chat_key_changed",
        message: "The lock on your chats does not match this page. Reload the page.".into(),
    }
}

#[derive(Debug, Deserialize)]
pub struct StartOverRequest {
    #[serde(default)]
    pub confirm: bool,
    /// The key the page showed. A newer key is never deleted by an old page.
    #[serde(default)]
    pub public_key: String,
    #[serde(default)]
    pub password: Option<String>,
}

/// `POST /me/chat-key/start-over`: the person lost their password copy and
/// their backup code. Delete the locked chats and the key for good, in one
/// transaction, so a new key can be made. Chats without a lock are never
/// touched. Everyone with a password must give it.
pub async fn start_over(
    State(state): State<AppState>,
    session: Session,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<StartOverRequest>,
) -> Result<Response, AppError> {
    if !body.confirm {
        return Err(AppError::Coded {
            status: StatusCode::CONFLICT,
            code: "confirm_required",
            message: "This deletes your locked chats. Confirm first.".into(),
        });
    }
    let shown = BASE64.decode(&body.public_key).unwrap_or_default();
    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT public_key FROM chat_keys WHERE person_id = $1")
            .bind(session.id)
            .fetch_optional(&state.pool)
            .await?;
    if stored.as_ref() != Some(&shown) {
        return Err(key_changed());
    }
    if has_password(&state.pool, &session).await? {
        let password = body.password.as_deref().unwrap_or("");
        if let Some(refusal) = check_password(&state, &session, &headers, peer, password).await? {
            return Ok(refusal);
        }
    }
    let mut tx = state.pool.begin().await?;
    // The key goes first: if another tab changed it meanwhile, nothing is lost.
    let removed = sqlx::query("DELETE FROM chat_keys WHERE person_id = $1 AND public_key = $2")
        .bind(session.id)
        .bind(&shown)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed == 0 {
        return Err(key_changed());
    }
    let chats = delete_locked_chats(&mut tx, session.id).await?;
    sqlx::query(
        "INSERT INTO records_log (action, person_id, person_name, reason, chat_count) \
         VALUES ('start_over', $1, $2, 'the person deleted their own locked chats', $3)",
    )
    .bind(session.id)
    .bind(&session.display_name)
    .bind(chats as i32)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn delete_locked_chats(
    tx: &mut sqlx::PgConnection,
    person_id: Uuid,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query(
        "DELETE FROM chats c WHERE c.person_id = $1 AND (c.sealed OR EXISTS ( \
             SELECT 1 FROM chat_messages m WHERE m.chat_id = c.id AND m.sealed))",
    )
    .bind(person_id)
    .execute(tx)
    .await?
    .rows_affected())
}

/// Chat text that is still saved without a lock.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct NotLockedCounts {
    /// People whose chats are locked the next time they sign in.
    pub people_not_locked: i64,
    /// People who can no longer sign in, so nothing will lock their chats.
    pub people_gone_not_locked: i64,
    /// How many chats those people have.
    pub chats_gone_not_locked: i64,
}

pub async fn not_locked_counts(pool: &PgPool) -> Result<NotLockedCounts, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT count(DISTINCT id) FILTER (WHERE can) AS people_not_locked, \
                count(DISTINCT id) FILTER (WHERE NOT can) AS people_gone_not_locked, \
                count(*) FILTER (WHERE NOT can) AS chats_gone_not_locked \
         FROM (SELECT p.id, {CAN_SIGN_IN} AS can FROM people p \
               JOIN chats c ON c.person_id = p.id \
               WHERE {NOT_LOCKED} AND {HOLDS_PLAIN_TEXT}) t"
    ))
    .fetch_one(pool)
    .await
}

/// Delete the unlocked chats of people who can no longer sign in. Returns the
/// person of each deleted chat.
pub async fn delete_gone_unlocked(tx: &mut sqlx::PgConnection) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "DELETE FROM chats c USING people p \
         WHERE p.id = c.person_id AND {NOT_LOCKED} AND NOT {CAN_SIGN_IN} AND {HOLDS_PLAIN_TEXT} \
         RETURNING p.id"
    ))
    .fetch_all(tx)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto_box::SecretKey;

    // Made with libsodium-wrappers-sumo 0.9.0 from the seed [7; 32]. The
    // dashboard's `chatLock.test.ts` opens a box made here with the same key.
    const SECRET: &str = "L605/v1/o+IAqcYm7vWZ5hotBVxIqCiKTn5MS8o5KPg=";
    const PUBLIC: &str = "dh2I7IMEE5Gd/p1NHVbxfmU8jJlAgt9bE3uQoK5u33Q=";
    const FROM_BROWSER: &str = "TgTyI/xVP8ZFYKI1dyQTenFsJx7kGSYE7Nq5yz2Bymo0fMx4lueUzrk3AlbhsYROA6TJMl9Wa+v4odB7QzNYkNnXfrU9+/Ke8hcIetH9";

    fn secret() -> SecretKey {
        SecretKey::from_slice(&BASE64.decode(SECRET).unwrap()).unwrap()
    }

    #[test]
    fn a_box_sealed_by_libsodium_opens_here() {
        let opened = secret()
            .unseal(&BASE64.decode(FROM_BROWSER).unwrap())
            .unwrap();
        assert_eq!(opened, "Sealed in the browser: ¿agua?".as_bytes());
    }

    #[test]
    fn sealed_text_opens_only_with_the_private_key() {
        let sealer = Sealer::from_bytes(&BASE64.decode(PUBLIC).unwrap()).unwrap();
        assert_eq!(sealer.public_key_base64(), PUBLIC);
        let sealed = sealer.seal("a private question").unwrap();
        assert_ne!(sealed, sealer.seal("a private question").unwrap());
        let bytes = BASE64.decode(&sealed).unwrap();
        assert_eq!(secret().unseal(&bytes).unwrap(), b"a private question");
        let other = SecretKey::generate(&mut rand::rngs::OsRng);
        assert!(other.unseal(&bytes).is_err());
    }

    #[test]
    fn weak_or_malformed_key_copies_are_refused() {
        let good = || PasswordLocked {
            alg: "argon2id13".into(),
            ops: 3,
            mem: KDF_MIN_MEM,
            salt: BASE64.encode([1u8; 16]),
            nonce: BASE64.encode([1u8; 24]),
            data: BASE64.encode([1u8; 48]),
        };
        assert!(good().to_checked_json().is_ok());
        assert!(PasswordLocked { ops: 2, ..good() }
            .to_checked_json()
            .is_err());
        assert!(PasswordLocked {
            mem: KDF_MIN_MEM - 1,
            ..good()
        }
        .to_checked_json()
        .is_err());
        // A private key sent without a lock is 32 bytes, not 48.
        assert!(PasswordLocked {
            data: BASE64.encode([1u8; 32]),
            ..good()
        }
        .to_checked_json()
        .is_err());
    }

    #[tokio::test]
    async fn many_cleanups_at_once_run_one_at_a_time_and_join() {
        use std::sync::atomic::AtomicUsize;
        static GATE: OneAtATime = OneAtATime::new();
        static NOW: AtomicUsize = AtomicUsize::new(0);
        static RUNS: AtomicUsize = AtomicUsize::new(0);
        let calls: Vec<_> = (0..20)
            .map(|_| {
                tokio::spawn(GATE.run(async {
                    assert_eq!(NOW.fetch_add(1, Ordering::SeqCst), 0, "one at a time");
                    RUNS.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    NOW.fetch_sub(1, Ordering::SeqCst);
                }))
            })
            .collect();
        for call in calls {
            call.await.unwrap();
        }
        let runs = RUNS.load(Ordering::SeqCst);
        assert!((1..=2).contains(&runs), "{runs} runs");
    }
}
