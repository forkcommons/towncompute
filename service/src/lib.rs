//! TownCompute service library: router, state, handlers, LiteLLM client, crypto.

pub mod accounts;
pub mod admin;
pub mod allowance;
pub mod auth;
pub mod crypto;
pub mod guests;
pub mod litellm;
pub mod local_only;
pub mod metrics;
pub mod overflow;
pub mod settings;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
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
    /// Namespace for every LiteLLM model name and key alias this instance
    /// creates (`TOWNCOMPUTE_LITELLM_PREFIX`, empty by default). Tests set a
    /// unique prefix so they can never touch a real model in a shared gateway.
    pub litellm_prefix: String,
    /// `TOWNCOMPUTE_LOCAL_ONLY=1`: force local-only mode on and make it
    /// read-only in the dashboard.
    pub local_only_forced: bool,
}

impl AppState {
    /// The LiteLLM name (model or key alias) for a base name, with this
    /// instance's prefix applied.
    pub fn litellm_name(&self, base: &str) -> String {
        litellm::with_prefix(&self.litellm_prefix, base)
    }
}

/// Build the HTTP router.
pub fn build_app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/setup/status", get(accounts::setup_status))
        .route("/setup", post(accounts::setup))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/accept-invite", post(accounts::accept_invite))
        .route("/admin/staff", get(accounts::list).post(accounts::invite))
        .route("/admin/staff/{id}", axum::routing::delete(accounts::remove))
        .route("/admin/staff/{id}/reset", post(accounts::reset))
        .route("/admin/accounts/{id}/key", post(create_account_key))
        .route("/admin/people/{id}/key", post(create_person_key))
        .route("/admin/people/{id}/tool-key", post(admin::create_tool_key))
        .route("/admin/accounts/{id}/topup", post(topup_account))
        .route("/admin/usage", get(admin_usage))
        .route(
            "/admin/people",
            get(admin::list_people).post(admin::create_person),
        )
        .route(
            "/admin/org-settings",
            get(admin::get_org_settings).put(admin::put_org_settings),
        )
        .route("/admin/allowance", get(admin::list_allowance))
        .route("/admin/guests", get(guests::list).post(guests::create))
        .route("/guest/redeem", post(guests::redeem))
        .route("/admin/metrics", get(list_metrics))
        .route("/admin/metrics/run", post(run_metrics))
        .route(
            "/admin/overflow",
            get(overflow::list).post(overflow::create),
        )
        .route(
            "/admin/overflow/{id}",
            axum::routing::put(overflow::update).delete(overflow::delete),
        )
        .route("/admin/overflow/{id}/test", post(overflow::test))
        .route("/admin/overflow/order", axum::routing::put(overflow::order))
        // Step 8 routes kept as a co-op-only adapter over the overflow list.
        .route(
            "/admin/settings/coop",
            get(settings::get_coop).put(settings::put_coop),
        )
        .route("/admin/settings/coop/test", post(settings::test_coop))
        .route("/v1/chat/completions", post(injector_chat))
        .route("/v1/models", get(injector_models))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// `(id, display_name, email, role, staff_role, password_hash)`.
type StaffLoginRow = (Uuid, String, Option<String>, String, Option<String>, String);

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Response, AuthError> {
    let row: Option<StaffLoginRow> = sqlx::query_as(
        "SELECT p.id, p.display_name, p.email, p.role, p.staff_role, c.password_hash \
             FROM people p JOIN staff_credentials c ON c.person_id = p.id \
             WHERE lower(p.email) = lower($1)",
    )
    .bind(body.email.trim())
    .fetch_optional(&state.pool)
    .await?;

    // Unknown email, wrong password and non-staff accounts all get the same 401.
    let Some((id, display_name, email, role, staff_role, password_hash)) = row else {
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
        "staff_role": staff_role,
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

async fn me(
    State(state): State<AppState>,
    session: StaffSession,
) -> Result<Json<accounts::MeResponse>, AppError> {
    Ok(Json(
        accounts::MeResponse::load(&state.pool, session.id).await?,
    ))
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("account not found")]
    AccountNotFound,
    #[error("person not found")]
    PersonNotFound,
    #[error("overflow provider not found")]
    ProviderNotFound,
    #[error("invalid request: {0}")]
    BadRequest(String),
    #[error("forbidden")]
    Forbidden,
    #[error("{0}")]
    Conflict(String),
    #[error("LiteLLM error: {0}")]
    Litellm(#[from] litellm::LitellmError),
    #[error("crypto error: {0}")]
    Crypto(#[from] crypto::CryptoError),
    #[error("allowance error: {0}")]
    Allowance(#[from] allowance::AllowanceError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// A short random id shown to the caller so a staff member can find the
/// matching server log line without the raw upstream text reaching the page.
fn reference_id() -> String {
    Uuid::new_v4().simple().to_string()[..8].to_string()
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // A LiteLLM failure must never show its raw text to a member, guest or
        // staff member: the detail goes to the log, the caller gets a friendly
        // message (and a reference id for anything but "not reachable").
        if let AppError::Litellm(error) = &self {
            if error.is_unreachable() {
                tracing::error!(%error, "LiteLLM gateway is not reachable");
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "The AI service is not reachable right now. Please try again in a few minutes.",
                )
                    .into_response();
            }
            let reference = reference_id();
            tracing::error!(%error, %reference, "LiteLLM request failed");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Something went wrong talking to the AI service. Reference {reference}."),
            )
                .into_response();
        }

        let status = match &self {
            AppError::AccountNotFound | AppError::PersonNotFound | AppError::ProviderNotFound => {
                StatusCode::NOT_FOUND
            }
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Forbidden => StatusCode::FORBIDDEN,
            AppError::Conflict(_) => StatusCode::CONFLICT,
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

    let mut models = body
        .models
        .unwrap_or_else(|| vec![state.default_model.clone()]);
    for name in overflow::enabled_model_names(&state).await {
        if !models.contains(&name) {
            models.push(name);
        }
    }
    let budget_duration = body.budget_duration.unwrap_or_else(|| "30d".into());
    let key_alias =
        state.litellm_name(&body.key_alias.unwrap_or_else(|| format!("tc-{account_id}")));
    let metadata = body.metadata.unwrap_or_else(|| json!({}));

    let request = GenerateKeyRequest {
        models: models.clone(),
        max_budget: body.max_budget,
        budget_duration: Some(budget_duration.clone()),
        duration: None,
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

    let mut models = vec![state.default_model.clone()];
    for name in overflow::enabled_model_names(&state).await {
        if !models.contains(&name) {
            models.push(name);
        }
    }
    let key_alias = state.litellm_name(
        &body
            .key_alias
            .unwrap_or_else(|| format!("tc-person-{person_id}")),
    );
    let request = GenerateKeyRequest {
        models: models.clone(),
        max_budget,
        budget_duration: Some("30d".into()),
        duration: None,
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

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

struct PersonKey {
    account_id: Uuid,
    key: String,
}

fn tool_key_hash(key: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Decrypt a person's active LiteLLM key.
async fn person_key_for(state: &AppState, person_id: Uuid) -> Result<PersonKey, Response> {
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

/// Resolve a tool API key (`tc_...`) to its person and that person's key.
async fn tool_key(state: &AppState, token: &str) -> Result<PersonKey, Response> {
    let person: Option<Uuid> = sqlx::query_scalar(
        "SELECT person_id FROM tool_api_keys WHERE key_hash = $1 AND revoked_at IS NULL",
    )
    .bind(tool_key_hash(token))
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let Some(person_id) = person else {
        return Err(error_response(StatusCode::UNAUTHORIZED, "bad API key"));
    };
    person_key_for(state, person_id).await
}

/// The two ways to authenticate the injector: the shared app token plus the
/// `X-TownCompute-User` header, or a per-person `tc_...` tool key.
async fn caller_key(state: &AppState, headers: &HeaderMap) -> Result<PersonKey, Response> {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return Err(error_response(StatusCode::UNAUTHORIZED, "bad app token"));
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return Err(error_response(StatusCode::UNAUTHORIZED, "bad app token"));
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(error_response(StatusCode::UNAUTHORIZED, "bad app token"));
    }
    if token == state.app_token {
        return person_key(state, headers).await;
    }
    if token.starts_with("tc_") {
        return tool_key(state, token).await;
    }
    Err(error_response(StatusCode::UNAUTHORIZED, "bad app token"))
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

/// Copy a buffered upstream response back, preserving the headers the injector
/// exposes to callers.
fn buffered_response(status: StatusCode, headers: &HeaderMap, body: Vec<u8>) -> Response {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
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
        .body(Body::from(body))
        .unwrap_or_else(|_| error_response(StatusCode::BAD_GATEWAY, "bad upstream response"))
}

/// Look a response header up, accepting the bare name or LiteLLM's
/// `llm_provider-` prefix. `HeaderMap::get` is already case-insensitive.
fn response_header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .or_else(|| headers.get(format!("llm_provider-{name}")))
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// The four LUCID receipt values plus the request facts saved with each row.
struct ReceiptValues {
    request_id: String,
    model: String,
    tokens_in: i64,
    tokens_out: i64,
    spend_cents: f64,
    routed_via: Option<String>,
    trust_label: Option<String>,
    receipt_verified: Option<String>,
    phase_receipt: Option<String>,
    served_by: Option<String>,
}

struct ResponseFacts {
    request_id: Option<String>,
    model: Option<String>,
    tokens_in: i64,
    tokens_out: i64,
}

/// Read the request id, model and token counts from a non-stream body.
fn facts_from_json(body: &[u8]) -> ResponseFacts {
    let mut facts = ResponseFacts {
        request_id: None,
        model: None,
        tokens_in: 0,
        tokens_out: 0,
    };
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return facts;
    };
    if let Some(id) = value.get("id").and_then(Value::as_str) {
        if !id.is_empty() {
            facts.request_id = Some(id.to_string());
        }
    }
    if let Some(model) = value.get("model").and_then(Value::as_str) {
        if !model.is_empty() {
            facts.model = Some(model.to_string());
        }
    }
    if let Some(usage) = value.get("usage") {
        facts.tokens_in = usage
            .get("prompt_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        facts.tokens_out = usage
            .get("completion_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0);
    }
    facts
}

/// Read the same facts from an SSE stream. When `drop_usage_chunk` is set, the
/// final usage-only chunk is removed from the returned body, so a caller that
/// did not ask for usage sees the stream it expected.
fn facts_from_stream(body: &[u8], drop_usage_chunk: bool) -> (Vec<u8>, ResponseFacts) {
    let text = String::from_utf8_lossy(body);
    let mut facts = ResponseFacts {
        request_id: None,
        model: None,
        tokens_in: 0,
        tokens_out: 0,
    };
    let mut out = String::new();
    for event in text.split("\n\n") {
        let mut drop_event = false;
        for line in event.lines() {
            let Some(rest) = line.strip_prefix("data:") else {
                continue;
            };
            let rest = rest.trim_start();
            if rest == "[DONE]" {
                continue;
            }
            let Ok(chunk) = serde_json::from_str::<Value>(rest) else {
                continue;
            };
            if let Some(id) = chunk.get("id").and_then(Value::as_str) {
                if !id.is_empty() {
                    facts.request_id = Some(id.to_string());
                }
            }
            if let Some(model) = chunk.get("model").and_then(Value::as_str) {
                if !model.is_empty() {
                    facts.model = Some(model.to_string());
                }
            }
            if let Some(usage) = chunk.get("usage").filter(|u| !u.is_null()) {
                facts.tokens_in = usage
                    .get("prompt_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(facts.tokens_in);
                facts.tokens_out = usage
                    .get("completion_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(facts.tokens_out);
                if drop_usage_chunk {
                    drop_event = true;
                }
            }
        }
        if drop_event {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(event);
    }
    (out.into_bytes(), facts)
}

fn build_receipt(
    headers: &HeaderMap,
    facts: ResponseFacts,
    request_model: Option<&str>,
    providers: &[overflow::ProviderRow],
    local_only: bool,
) -> ReceiptValues {
    let spend_cents = response_header(headers, "x-litellm-response-cost")
        .and_then(|value| value.trim_start_matches('$').parse::<f64>().ok())
        .map(|dollars| dollars * 100.0)
        .unwrap_or(0.0);
    let request_id = facts
        .request_id
        .or_else(|| response_header(headers, "x-litellm-call-id"))
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let model = facts
        .model
        .or_else(|| response_header(headers, "x-litellm-model-id"))
        .or_else(|| request_model.map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string());
    ReceiptValues {
        request_id,
        model,
        tokens_in: facts.tokens_in,
        tokens_out: facts.tokens_out,
        spend_cents,
        routed_via: if local_only {
            Some("local".to_string())
        } else {
            response_header(headers, "x-lucid-routed-via")
        },
        trust_label: response_header(headers, "x-lucid-trust-label"),
        receipt_verified: response_header(headers, "x-lucid-receipt-verified"),
        phase_receipt: response_header(headers, "x-phase-receipt"),
        served_by: Some(if local_only {
            "lucid".to_string()
        } else {
            overflow::served_by(headers, providers)
        }),
    }
}

/// Save one usage row. A failure here is logged and never fails the request.
async fn save_receipt(pool: &PgPool, account_id: Uuid, receipt: &ReceiptValues) {
    let result = sqlx::query(
        "INSERT INTO usage_receipts \
         (account_id, litellm_request_id, model, tokens_in, tokens_out, spend_cents, \
          x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt, \
          served_by) \
         VALUES ($1, $2, $3, $4::int, $5::int, $6::numeric, $7, $8, $9, $10, $11) \
         ON CONFLICT (litellm_request_id) DO NOTHING",
    )
    .bind(account_id)
    .bind(&receipt.request_id)
    .bind(&receipt.model)
    .bind(receipt.tokens_in)
    .bind(receipt.tokens_out)
    .bind(receipt.spend_cents)
    .bind(&receipt.routed_via)
    .bind(&receipt.trust_label)
    .bind(&receipt.receipt_verified)
    .bind(&receipt.phase_receipt)
    .bind(&receipt.served_by)
    .execute(pool)
    .await;
    if let Err(error) = result {
        tracing::error!(%error, "failed to save usage receipt");
    }
}

/// `POST /v1/chat/completions`: forward to LiteLLM with the person's own key
/// and save one `usage_receipts` row with the LUCID receipt values.
async fn injector_chat(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let person = match caller_key(&state, &headers).await {
        Ok(person) => person,
        Err(response) => return response,
    };

    // Local-only mode: refuse anything that is not a LUCID model before the
    // allowance check and before anything is forwarded.
    let local_only = local_only::enabled(&state).await;
    let mut request: Option<Value> = serde_json::from_slice(&body).ok();
    let mut request_model: Option<String> = request
        .as_ref()
        .and_then(|value| value.get("model"))
        .and_then(Value::as_str)
        .map(str::to_string);
    if local_only {
        let lucid = request_model
            .as_deref()
            .is_some_and(|model| local_only::is_lucid_model(&state, model));
        if !lucid {
            return error_response(
                StatusCode::FORBIDDEN,
                "This organization runs in local-only mode.",
            );
        }
    }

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

    // Overflow providers, in fallback order. Local-only mode never falls back.
    let providers = if local_only {
        Vec::new()
    } else {
        overflow::enabled_providers(&state.pool)
            .await
            .unwrap_or_default()
    };

    // Inspect the request: is it a stream, and did the caller ask for usage?
    let mut is_stream = false;
    let mut caller_asked_usage = false;
    let mut changed = false;
    if let Some(object) = request.as_mut().and_then(Value::as_object_mut) {
        is_stream = object
            .get("stream")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        request_model = object
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(request_model);
        caller_asked_usage = object
            .get("stream_options")
            .and_then(|options| options.get("include_usage"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_stream && !caller_asked_usage {
            object.insert("stream_options".into(), json!({ "include_usage": true }));
            changed = true;
        }
        if local_only {
            // LiteLLM forwards per-request `extra_headers` to the provider's
            // HTTP call (OpenAI provider: `headers.update(extra_headers)`), so
            // this reaches LUCID without changing any deployment.
            let mut extra = object
                .get("extra_headers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            extra.insert(local_only::HEADER.into(), json!("1"));
            object.insert("extra_headers".into(), Value::Object(extra));
            changed = true;
        }
        if !providers.is_empty() {
            // Request-level fallback through the enabled providers in order.
            let names: Vec<String> = providers
                .iter()
                .map(|provider| state.litellm_name(&provider.litellm_model_name))
                .collect();
            object.insert("fallbacks".into(), json!([{ "*": names }]));
            changed = true;
        }
    }
    let forwarded = if changed {
        request
            .as_ref()
            .and_then(|value| serde_json::to_vec(value).ok())
            .unwrap_or_else(|| body.to_vec())
    } else {
        body.to_vec()
    };

    let upstream = state
        .http
        .post(format!(
            "{}/v1/chat/completions",
            state.litellm_base_url.trim_end_matches('/')
        ))
        .bearer_auth(person.key)
        .header(header::CONTENT_TYPE, "application/json")
        .body(forwarded)
        .send()
        .await;
    let upstream = match upstream {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(%error, "LiteLLM request failed");
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "The AI service is not reachable right now. Please try again in a few minutes.",
            );
        }
    };
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let upstream_headers = upstream.headers().clone();
    let upstream_body = match upstream.bytes().await {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::error!(%error, "reading LiteLLM response failed");
            return error_response(
                StatusCode::BAD_GATEWAY,
                "The AI service returned an error. Please try again.",
            );
        }
    };

    // Never pass a raw upstream error body through to the chat page.
    if !status.is_success() {
        let reference = reference_id();
        tracing::error!(
            status = status.as_u16(),
            %reference,
            body = %String::from_utf8_lossy(&upstream_body),
            "upstream AI error"
        );
        return (
            StatusCode::BAD_GATEWAY,
            format!("The AI service returned an error. Reference {reference}."),
        )
            .into_response();
    }

    let (client_body, facts) = if is_stream {
        facts_from_stream(&upstream_body, !caller_asked_usage)
    } else {
        (upstream_body.to_vec(), facts_from_json(&upstream_body))
    };
    let receipt = build_receipt(
        &upstream_headers,
        facts,
        request_model.as_deref(),
        &providers,
        local_only,
    );
    save_receipt(&state.pool, person.account_id, &receipt).await;

    buffered_response(status, &upstream_headers, client_body)
}

#[derive(Debug, Deserialize)]
pub struct MetricsRunQuery {
    pub day: Option<chrono::NaiveDate>,
}

/// `POST /admin/metrics/run?day=YYYY-MM-DD` (staff session): rebuild one daily
/// row on demand, for tests and catch-up.
async fn run_metrics(
    State(state): State<AppState>,
    _staff: StaffSession,
    Query(query): Query<MetricsRunQuery>,
) -> Result<Json<metrics::DailyMetricRow>, AppError> {
    let day = query.day.unwrap_or_else(metrics::yesterday_local);
    Ok(Json(metrics::run_for_day(&state.pool, day).await?))
}

#[derive(Debug, Deserialize)]
pub struct MetricsListQuery {
    pub days: Option<i64>,
}

/// `GET /admin/metrics?days=14` (staff session): the most recent daily rows.
async fn list_metrics(
    State(state): State<AppState>,
    _staff: StaffSession,
    Query(query): Query<MetricsListQuery>,
) -> Result<Json<Vec<metrics::DailyMetricRow>>, AppError> {
    Ok(Json(
        metrics::list_daily(&state.pool, query.days.unwrap_or(14)).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct UsageQuery {
    pub account_id: Uuid,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub litellm_request_id: String,
    pub model: String,
    pub tokens_in: i32,
    pub tokens_out: i32,
    pub spend_cents: f64,
    pub x_lucid_routed_via: Option<String>,
    pub x_lucid_trust_label: Option<String>,
    pub x_lucid_receipt_verified: Option<String>,
    pub x_phase_receipt: Option<String>,
    pub served_by: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// `GET /admin/usage?account_id=...&limit=...` (staff session): recent rows.
async fn admin_usage(
    State(state): State<AppState>,
    _staff: StaffSession,
    Query(query): Query<UsageQuery>,
) -> Result<Json<Vec<UsageRow>>, AppError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    let rows = sqlx::query_as::<_, UsageRow>(
        "SELECT id, account_id, litellm_request_id, model, tokens_in, tokens_out, \
         spend_cents::float8 AS spend_cents, x_lucid_routed_via, x_lucid_trust_label, \
         x_lucid_receipt_verified, x_phase_receipt, served_by, created_at \
         FROM usage_receipts WHERE account_id = $1 \
         ORDER BY created_at DESC LIMIT $2",
    )
    .bind(query.account_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

/// `GET /v1/models`: list models with the person's own key.
async fn injector_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let person = match caller_key(&state, &headers).await {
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
        Ok(response) if response.status().is_success() => proxy_response(response),
        Ok(response) => {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            let reference = reference_id();
            tracing::error!(
                status = status.as_u16(),
                %reference,
                %body,
                "upstream AI models error"
            );
            (
                StatusCode::BAD_GATEWAY,
                format!("The AI service returned an error. Reference {reference}."),
            )
                .into_response()
        }
        Err(error) => {
            tracing::error!(%error, "LiteLLM models request failed");
            error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "The AI service is not reachable right now. Please try again in a few minutes.",
            )
        }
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
    /// `TOWNCOMPUTE_LITELLM_PREFIX`: namespace for LiteLLM names this instance
    /// creates. Empty by default; tests set a unique prefix.
    pub litellm_prefix: String,
    /// `TOWNCOMPUTE_LOCAL_ONLY=1`: force local-only mode on.
    pub local_only_forced: bool,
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
            litellm_prefix: std::env::var("TOWNCOMPUTE_LITELLM_PREFIX").unwrap_or_default(),
            local_only_forced: std::env::var("TOWNCOMPUTE_LOCAL_ONLY")
                .map(|value| value == "1")
                .unwrap_or(false),
        })
    }
}
