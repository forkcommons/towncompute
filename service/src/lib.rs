//! TownCompute service library: router, state, handlers, LiteLLM client, crypto.

pub mod allowance;
pub mod auth;
pub mod crypto;
pub mod litellm;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{AuthError, StaffSession};
use crate::crypto::Crypto;
use crate::litellm::{GenerateKeyRequest, LitellmClient};

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub litellm: LitellmClient,
    pub crypto: Crypto,
    pub default_model: String,
    /// Set `Secure` on session cookies (env `TOWNCOMPUTE_COOKIE_SECURE=1`).
    pub cookie_secure: bool,
    /// Shared client for the streaming key injector.
    pub http: reqwest::Client,
    /// LiteLLM base URL, used by the key injector to forward requests.
    pub litellm_base_url: String,
    /// App token that callers present to the key injector.
    pub app_token: String,
}

/// Build the HTTP router.
pub fn build_app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/admin/accounts/{id}/key", post(create_account_key))
        .route("/admin/people/{id}/key", post(create_person_key))
        .route("/admin/accounts/{id}/topup", post(topup_account))
        .route("/v1/chat/completions", post(injector_chat))
        .route("/v1/models", get(injector_models))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Response, AuthError> {
    let row: Option<(Uuid, String, Option<String>, String, String)> = sqlx::query_as(
        "SELECT p.id, p.display_name, p.email, p.role, c.password_hash \
         FROM people p JOIN staff_credentials c ON c.person_id = p.id \
         WHERE lower(p.email) = lower($1)",
    )
    .bind(body.email.trim())
    .fetch_optional(&state.pool)
    .await?;

    // Unknown email, wrong password and non-staff accounts all get the same 401.
    let Some((id, display_name, email, role, password_hash)) = row else {
        return Err(AuthError::Unauthorized);
    };
    if !auth::verify_password(&password_hash, &body.password) || role != "staff" {
        return Err(AuthError::Unauthorized);
    }

    let token = auth::create_session(&state.pool, id).await?;
    let mut response = Json(json!({
        "id": id,
        "display_name": display_name,
        "email": email,
        "role": role,
    }))
    .into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        auth::session_cookie(&token, state.cookie_secure),
    );
    Ok(response)
}

async fn logout(
    State(state): State<AppState>,
    session: StaffSession,
) -> Result<Response, AuthError> {
    auth::revoke_session(&state.pool, session.session_id).await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        auth::clear_session_cookie(state.cookie_secure),
    );
    Ok(response)
}

async fn me(session: StaffSession) -> Json<StaffSession> {
    Json(session)
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("account not found")]
    AccountNotFound,
    #[error("person not found")]
    PersonNotFound,
    #[error("invalid request: {0}")]
    BadRequest(String),
    #[error("LiteLLM error: {0}")]
    Litellm(#[from] litellm::LitellmError),
    #[error("crypto error: {0}")]
    Crypto(#[from] crypto::CryptoError),
    #[error("allowance error: {0}")]
    Allowance(#[from] allowance::AllowanceError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::AccountNotFound | AppError::PersonNotFound => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Allowance(allowance::AllowanceError::AccountNotFound) => {
                StatusCode::NOT_FOUND
            }
            AppError::Allowance(allowance::AllowanceError::BadTopup(_)) => StatusCode::BAD_REQUEST,
            AppError::Allowance(_)
            | AppError::Litellm(_)
            | AppError::Crypto(_)
            | AppError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({ "error": self.to_string() }))).into_response()
    }
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

#[derive(Debug, Deserialize)]
pub struct CreateKeyRequest {
    pub max_budget: f64,
    #[serde(default)]
    pub models: Option<Vec<String>>,
    #[serde(default)]
    pub budget_duration: Option<String>,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub key_alias: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CreateKeyResponse {
    pub id: Uuid,
    pub account_id: Uuid,
    pub litellm_key_alias: String,
    pub max_budget: f64,
    pub budget_duration: String,
    pub models: Vec<String>,
}

async fn create_account_key(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(account_id): Path<Uuid>,
    Json(body): Json<CreateKeyRequest>,
) -> Result<Json<CreateKeyResponse>, AppError> {
    if !(body.max_budget.is_finite() && body.max_budget > 0.0) {
        return Err(AppError::BadRequest(
            "max_budget must be a positive number".into(),
        ));
    }

    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        return Err(AppError::AccountNotFound);
    }

    let models = body
        .models
        .unwrap_or_else(|| vec![state.default_model.clone()]);
    let budget_duration = body.budget_duration.unwrap_or_else(|| "30d".into());
    let key_alias = body.key_alias.unwrap_or_else(|| format!("tc-{account_id}"));
    let metadata = body.metadata.unwrap_or_else(|| json!({}));

    let request = GenerateKeyRequest {
        models: models.clone(),
        max_budget: body.max_budget,
        budget_duration: budget_duration.clone(),
        metadata: Some(metadata),
        key_alias: Some(key_alias.clone()),
    };

    let info = state.litellm.generate_key(&request).await?;
    let plaintext = info
        .plaintext_key()
        .ok_or(litellm::LitellmError::MissingKey)?;
    let (ciphertext, nonce) = state.crypto.encrypt(plaintext.as_bytes())?;

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO encrypted_keys (account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(account_id)
    .bind(&key_alias)
    .bind(&ciphertext)
    .bind(&nonce)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(CreateKeyResponse {
        id,
        account_id,
        litellm_key_alias: key_alias,
        max_budget: info.max_budget().unwrap_or(body.max_budget),
        budget_duration,
        models,
    }))
}

#[derive(Debug, Deserialize)]
pub struct CreatePersonKeyRequest {
    #[serde(default)]
    pub max_budget: Option<f64>,
    #[serde(default)]
    pub key_alias: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CreatePersonKeyResponse {
    pub id: Uuid,
    pub person_id: Uuid,
    pub litellm_key_alias: String,
    pub max_budget: f64,
    pub models: Vec<String>,
}

/// `POST /admin/people/:id/key` (staff session): create the person's LiteLLM
/// key, encrypted at rest, revoking any previous key.
async fn create_person_key(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(person_id): Path<Uuid>,
    Json(body): Json<CreatePersonKeyRequest>,
) -> Result<Json<CreatePersonKeyResponse>, AppError> {
    let max_budget = body.max_budget.unwrap_or(5.0);
    if !(max_budget.is_finite() && max_budget > 0.0) {
        return Err(AppError::BadRequest(
            "max_budget must be a positive number".into(),
        ));
    }

    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM people WHERE id = $1")
        .bind(person_id)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        return Err(AppError::PersonNotFound);
    }

    let account_id: Uuid =
        match sqlx::query_scalar(
            "SELECT id FROM accounts WHERE person_id = $1 ORDER BY created_at LIMIT 1",
        )
        .bind(person_id)
        .fetch_optional(&state.pool)
        .await?
        {
            Some(id) => id,
            None => sqlx::query_scalar(
                "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'patron', 'active') \
             RETURNING id",
            )
            .bind(person_id)
            .fetch_one(&state.pool)
            .await?,
        };

    let models = vec![state.default_model.clone()];
    let key_alias = body
        .key_alias
        .unwrap_or_else(|| format!("tc-person-{person_id}"));
    let request = GenerateKeyRequest {
        models: models.clone(),
        max_budget,
        budget_duration: "30d".into(),
        metadata: Some(json!({ "person_id": person_id })),
        key_alias: Some(key_alias.clone()),
    };

    let info = state.litellm.generate_key(&request).await?;
    let plaintext = info
        .plaintext_key()
        .ok_or(litellm::LitellmError::MissingKey)?;
    let (ciphertext, nonce) = state.crypto.encrypt(plaintext.as_bytes())?;

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE encrypted_keys SET revoked_at = now() \
         WHERE person_id = $1 AND revoked_at IS NULL",
    )
    .bind(person_id)
    .execute(&mut *tx)
    .await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(&key_alias)
    .bind(&ciphertext)
    .bind(&nonce)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(CreatePersonKeyResponse {
        id,
        person_id,
        litellm_key_alias: key_alias,
        max_budget: info.max_budget().unwrap_or(max_budget),
        models,
    }))
}

/// Decrypt the active LiteLLM key issued for an account, if there is one.
async fn account_key(state: &AppState, account_id: Uuid) -> Option<String> {
    let row: Option<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT ciphertext, nonce FROM encrypted_keys \
         WHERE account_id = $1 AND revoked_at IS NULL \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(&state.pool)
    .await
    .ok()?;
    let (ciphertext, nonce) = row?;
    let plaintext = state.crypto.decrypt(&ciphertext, &nonce).ok()?;
    String::from_utf8(plaintext).ok()
}

#[derive(Debug, Deserialize)]
pub struct TopupRequest {
    pub amount_cents: i64,
}

#[derive(Debug, Serialize)]
pub struct TopupResponse {
    pub account_id: Uuid,
    pub balance_cents: i64,
    pub grace_cleared: bool,
    pub allowed: bool,
}

/// `POST /admin/accounts/:id/topup` (staff session): add credit to an account.
async fn topup_account(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(account_id): Path<Uuid>,
    Json(body): Json<TopupRequest>,
) -> Result<Json<TopupResponse>, AppError> {
    let key = account_key(&state, account_id).await;
    let source = allowance::LitellmSpendSource::new(state.litellm.clone());
    let decision = allowance::record_topup(
        &state.pool,
        &source,
        account_id,
        body.amount_cents,
        key.as_deref(),
        chrono::Utc::now().fixed_offset(),
    )
    .await?;
    Ok(Json(TopupResponse {
        account_id,
        balance_cents: decision.balance_cents,
        grace_cleared: decision.grace_cleared,
        allowed: decision.allowed,
    }))
}

const USER_HEADER: &str = "x-towncompute-user";

fn app_token_ok(headers: &HeaderMap, expected: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer") && token == expected
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

struct PersonKey {
    account_id: Uuid,
    key: String,
}

/// Decrypt the caller's active LiteLLM key, or produce the refusal response.
async fn person_key(state: &AppState, headers: &HeaderMap) -> Result<PersonKey, Response> {
    let Some(email) = headers
        .get(USER_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|email| !email.is_empty())
    else {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "missing X-TownCompute-User header",
        ));
    };

    let person: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM people WHERE lower(email) = lower($1)")
            .bind(email)
            .fetch_optional(&state.pool)
            .await
            .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let Some(person_id) = person else {
        return Err(error_response(StatusCode::FORBIDDEN, "unknown user"));
    };

    let row: Option<(Uuid, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT account_id, ciphertext, nonce FROM encrypted_keys \
         WHERE person_id = $1 AND revoked_at IS NULL \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(person_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let Some((account_id, ciphertext, nonce)) = row else {
        return Err(error_response(StatusCode::FORBIDDEN, "user has no key"));
    };

    let plaintext = state
        .crypto
        .decrypt(&ciphertext, &nonce)
        .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "key decrypt failed"))?;
    let key = String::from_utf8(plaintext)
        .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "key is not text"))?;
    Ok(PersonKey { account_id, key })
}

/// Copy the upstream response back, streaming its body unchanged.
fn proxy_response(upstream: reqwest::Response) -> Response {
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder().status(status);
    for (name, value) in upstream.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        let pass = lower == "content-type"
            || lower.starts_with("llm_provider-x-lucid")
            || lower.starts_with("llm_provider-x-phase")
            || lower.starts_with("x-litellm");
        if pass {
            if let Ok(value) = HeaderValue::from_bytes(value.as_bytes()) {
                builder = builder.header(name.as_str(), value);
            }
        }
    }
    builder
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|_| error_response(StatusCode::BAD_GATEWAY, "bad upstream response"))
}

/// `POST /v1/chat/completions`: forward to LiteLLM with the person's own key.
async fn injector_chat(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !app_token_ok(&headers, &state.app_token) {
        return error_response(StatusCode::UNAUTHORIZED, "bad app token");
    }
    let person = match person_key(&state, &headers).await {
        Ok(person) => person,
        Err(response) => return response,
    };

    // Allowance check before anything is forwarded.
    let source = allowance::LitellmSpendSource::new(state.litellm.clone());
    let decision = match allowance::evaluate_account(
        &state.pool,
        &source,
        person.account_id,
        Some(&person.key),
        chrono::Utc::now().fixed_offset(),
    )
    .await
    {
        Ok(decision) => decision,
        Err(error) => {
            tracing::error!(%error, "allowance check failed");
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, "allowance check failed");
        }
    };
    if !decision.allowed {
        return error_response(StatusCode::PAYMENT_REQUIRED, &decision.reason);
    }

    let upstream = state
        .http
        .post(format!(
            "{}/v1/chat/completions",
            state.litellm_base_url.trim_end_matches('/')
        ))
        .bearer_auth(person.key)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await;
    match upstream {
        Ok(response) => proxy_response(response),
        Err(_) => error_response(StatusCode::BAD_GATEWAY, "LiteLLM request failed"),
    }
}

/// `GET /v1/models`: list models with the person's own key.
async fn injector_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !app_token_ok(&headers, &state.app_token) {
        return error_response(StatusCode::UNAUTHORIZED, "bad app token");
    }
    let person = match person_key(&state, &headers).await {
        Ok(person) => person,
        Err(response) => return response,
    };

    let upstream = state
        .http
        .get(format!(
            "{}/v1/models",
            state.litellm_base_url.trim_end_matches('/')
        ))
        .bearer_auth(person.key)
        .send()
        .await;
    match upstream {
        Ok(response) => proxy_response(response),
        Err(_) => error_response(StatusCode::BAD_GATEWAY, "LiteLLM request failed"),
    }
}

/// Load service configuration from the environment.
pub struct Config {
    pub database_url: String,
    pub litellm_base_url: String,
    pub litellm_master_key: String,
    pub key_enc_key: String,
    pub bind_addr: String,
    pub default_model: String,
    pub cookie_secure: bool,
    pub app_token: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let get = |name: &str| {
            std::env::var(name).map_err(|_| format!("missing required env var {name}"))
        };
        Ok(Self {
            database_url: get("DATABASE_URL")?,
            litellm_base_url: std::env::var("LITELLM_BASE_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:4100".into()),
            litellm_master_key: get("LITELLM_MASTER_KEY")?,
            key_enc_key: get("TOWNCOMPUTE_KEY_ENC_KEY")?,
            bind_addr: std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into()),
            default_model: std::env::var("LITELLM_DEFAULT_MODEL")
                .unwrap_or_else(|_| "lucid-phi4-mini".into()),
            cookie_secure: std::env::var("TOWNCOMPUTE_COOKIE_SECURE")
                .map(|v| v == "1")
                .unwrap_or(false),
            app_token: get("TOWNCOMPUTE_APP_TOKEN")?,
        })
    }
}
