//! TownCompute service library: router, state, handlers, LiteLLM client, crypto.

pub mod crypto;
pub mod litellm;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::crypto::Crypto;
use crate::litellm::{GenerateKeyRequest, LitellmClient};

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub litellm: LitellmClient,
    pub crypto: Crypto,
    pub default_model: String,
}

/// Build the HTTP router.
pub fn build_app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/admin/accounts/{id}/key", post(create_account_key))
        .with_state(state)
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("account not found")]
    AccountNotFound,
    #[error("invalid request: {0}")]
    BadRequest(String),
    #[error("LiteLLM error: {0}")]
    Litellm(#[from] litellm::LitellmError),
    #[error("crypto error: {0}")]
    Crypto(#[from] crypto::CryptoError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::AccountNotFound => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Litellm(_) | AppError::Crypto(_) | AppError::Database(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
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

/// Load service configuration from the environment.
pub struct Config {
    pub database_url: String,
    pub litellm_base_url: String,
    pub litellm_master_key: String,
    pub key_enc_key: String,
    pub bind_addr: String,
    pub default_model: String,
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
        })
    }
}
