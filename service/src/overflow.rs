//! Backup provider list (plan step 8b, redesigned in R1).
//!
//! Staff keep an ordered list of providers the router may fall back to: the
//! Inference Co-op, a local or cloud Ollama, any OpenAI-compatible server, or
//! Azure OpenAI. The service's own router talks to them directly; API keys are
//! sealed with the same AES-256-GCM cipher as before and are never returned by
//! any route.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

/// The provider kinds the dashboard may create. `lucid` is always available as
/// the local provider and is not a row here.
pub const KINDS: [&str; 4] = ["coop", "ollama", "openai_compatible", "azure_openai"];

/// One row of `overflow_providers`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProviderRow {
    pub id: Uuid,
    pub kind: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub api_version: Option<String>,
    pub enabled: bool,
    pub priority: i32,
    pub key_ciphertext: Option<Vec<u8>>,
    pub key_nonce: Option<Vec<u8>>,
    pub key_last4: Option<String>,
    pub model_name: String,
    pub monthly_budget_cents: Option<i64>,
    pub updated_by: Option<Uuid>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl ProviderRow {
    pub fn has_key(&self) -> bool {
        self.key_ciphertext.is_some() && self.key_nonce.is_some()
    }
}

#[derive(Debug, Serialize)]
pub struct ProviderResponse {
    pub id: Uuid,
    pub kind: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub api_version: Option<String>,
    pub enabled: bool,
    pub priority: i32,
    pub key_set: bool,
    pub key_last4: Option<String>,
    pub model_name: String,
    pub monthly_budget_cents: Option<i64>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl ProviderResponse {
    pub fn from_row(row: ProviderRow) -> Self {
        let key_set = row.has_key();
        Self {
            id: row.id,
            kind: row.kind,
            label: row.label,
            base_url: row.base_url,
            model: row.model,
            api_version: row.api_version,
            enabled: row.enabled,
            priority: row.priority,
            key_set,
            key_last4: row.key_last4,
            model_name: row.model_name,
            monthly_budget_cents: row.monthly_budget_cents,
            updated_at: row.updated_at,
        }
    }
}

const SELECT_COLUMNS: &str = "id, kind, label, base_url, model, api_version, enabled, \
     priority, key_ciphertext, key_nonce, key_last4, model_name, monthly_budget_cents, \
     updated_by, updated_at";

/// Every provider, in fallback order.
pub async fn load_all(pool: &PgPool) -> Result<Vec<ProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SELECT_COLUMNS} FROM overflow_providers ORDER BY priority, updated_at"
    ))
    .fetch_all(pool)
    .await
}

/// Enabled providers, in fallback order.
pub async fn enabled_providers(pool: &PgPool) -> Result<Vec<ProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SELECT_COLUMNS} FROM overflow_providers \
         WHERE enabled ORDER BY priority, updated_at"
    ))
    .fetch_all(pool)
    .await
}

async fn load_one(pool: &PgPool, id: Uuid) -> Result<Option<ProviderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SELECT_COLUMNS} FROM overflow_providers WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Decrypt a provider key, if one is stored.
pub fn decrypt_key(state: &AppState, row: &ProviderRow) -> Option<String> {
    let ciphertext = row.key_ciphertext.as_deref()?;
    let nonce = row.key_nonce.as_deref()?;
    let plaintext = state.crypto.decrypt(ciphertext, nonce).ok()?;
    String::from_utf8(plaintext).ok()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProviderInput {
    pub kind: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_version: Option<String>,
    #[serde(default)]
    pub enabled: bool,
    /// A new key to store. Omitted or an empty string keeps the current key.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Optional monthly cap in credits. Null or omitted means no cap.
    #[serde(default)]
    pub monthly_budget_cents: Option<i64>,
}

struct CleanInput {
    kind: String,
    label: String,
    base_url: String,
    model: String,
    api_version: Option<String>,
    enabled: bool,
    monthly_budget_cents: Option<i64>,
}

pub(crate) fn validated_url(value: &str) -> Result<String, AppError> {
    let value = value.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(value)
        .map_err(|_| AppError::BadRequest("base_url must be a valid URL".into()))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::BadRequest(
            "base_url must start with http:// or https://".into(),
        ));
    }
    // The router sends residents' prompts (and the stored key) to this
    // address. Local Ollama and LAN servers are legitimate, but cloud
    // metadata services are never a model and only serve credential theft.
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let metadata = matches!(
        host.as_str(),
        "169.254.169.254"
            | "::ffff:169.254.169.254"
            | "metadata"
            | "metadata.google.internal"
            | "metadata.azure.com"
            | "100.100.100.200"
    );
    if metadata {
        return Err(AppError::BadRequest(
            "base_url must not point at a cloud metadata service".into(),
        ));
    }
    Ok(value.to_string())
}

fn clean(input: ProviderInput) -> Result<CleanInput, AppError> {
    let kind = input.kind.trim().to_string();
    if !KINDS.contains(&kind.as_str()) {
        return Err(AppError::BadRequest(format!(
            "kind must be one of {}",
            KINDS.join(", ")
        )));
    }
    let label = input.label.trim().to_string();
    if label.is_empty() {
        return Err(AppError::BadRequest("label must not be empty".into()));
    }
    let base_url = validated_url(&input.base_url)?;
    let model = input.model.trim().to_string();
    if model.is_empty() {
        return Err(AppError::BadRequest(if kind == "azure_openai" {
            "deployment must not be empty".into()
        } else {
            "model must not be empty".into()
        }));
    }
    if let Some(budget) = input.monthly_budget_cents {
        if budget < 0 {
            return Err(AppError::BadRequest(
                "monthly budget cannot be negative".into(),
            ));
        }
    }
    let api_version = input
        .api_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if kind == "azure_openai" && api_version.is_none() {
        return Err(AppError::BadRequest(
            "api_version is required for Azure OpenAI".into(),
        ));
    }
    Ok(CleanInput {
        api_version: if kind == "azure_openai" {
            api_version
        } else {
            None
        },
        enabled: input.enabled,
        monthly_budget_cents: input.monthly_budget_cents,
        kind,
        label,
        base_url,
        model,
    })
}

/// Co-op and Azure always need a key; Ollama Cloud needs one, local Ollama and
/// most OpenAI-compatible servers do not.
fn key_required(kind: &str) -> bool {
    kind == "coop" || kind == "azure_openai"
}

fn last4(key: &str) -> String {
    key.chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

fn sealed_key(state: &AppState, key: &str) -> Result<(Vec<u8>, Vec<u8>, String), AppError> {
    let (ciphertext, nonce) = state.crypto.encrypt(key.as_bytes())?;
    Ok((ciphertext, nonce, last4(key)))
}

/// `GET /admin/overflow` (staff session). Never returns keys.
pub async fn list(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<ProviderResponse>>, AppError> {
    let rows = load_all(&state.pool).await?;
    Ok(Json(
        rows.into_iter().map(ProviderResponse::from_row).collect(),
    ))
}

/// `POST /admin/overflow` (staff admin session).
pub async fn create(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<ProviderInput>,
) -> Result<(StatusCode, Json<ProviderResponse>), AppError> {
    require_admin(&state.pool, &staff).await?;
    if crate::local_only::enabled(&state).await {
        return Err(AppError::BadRequest(
            "Backup providers are off in local-only mode.".into(),
        ));
    }
    let input = clean(body.clone())?;
    let new_key = body
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());

    if input.enabled && key_required(&input.kind) && new_key.is_none() {
        return Err(AppError::BadRequest(format!(
            "set an API key before enabling this {} provider",
            input.label
        )));
    }

    let (ciphertext, nonce, key_last4) = match new_key {
        Some(key) => {
            let (ciphertext, nonce, last4) = sealed_key(&state, key)?;
            (Some(ciphertext), Some(nonce), Some(last4))
        }
        None => (None, None, None),
    };

    let id = Uuid::new_v4();
    let model_name = format!("overflow-{}", &id.simple().to_string()[..8]);
    let priority: i32 =
        sqlx::query_scalar("SELECT COALESCE(MAX(priority), 0) + 1 FROM overflow_providers")
            .fetch_one(&state.pool)
            .await?;

    sqlx::query(
        "INSERT INTO overflow_providers \
         (id, kind, label, base_url, model, api_version, enabled, priority, \
          key_ciphertext, key_nonce, key_last4, model_name, monthly_budget_cents, \
          updated_by, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, now())",
    )
    .bind(id)
    .bind(&input.kind)
    .bind(&input.label)
    .bind(&input.base_url)
    .bind(&input.model)
    .bind(&input.api_version)
    .bind(input.enabled)
    .bind(priority)
    .bind(&ciphertext)
    .bind(&nonce)
    .bind(&key_last4)
    .bind(&model_name)
    .bind(input.monthly_budget_cents)
    .bind(staff.id)
    .execute(&state.pool)
    .await?;

    let saved = load_one(&state.pool, id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::BACKUP_PROVIDER_ADDED,
        Some(id),
        Some(&saved.label),
        serde_json::json!({ "kind": saved.kind.clone(), "base_url": saved.base_url.clone() }),
    )
    .await;
    Ok((StatusCode::CREATED, Json(ProviderResponse::from_row(saved))))
}

/// `PUT /admin/overflow/:id` (staff admin session). An empty `api_key` keeps
/// the key.
pub async fn update(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(id): Path<Uuid>,
    Json(body): Json<ProviderInput>,
) -> Result<Json<ProviderResponse>, AppError> {
    require_admin(&state.pool, &staff).await?;
    if crate::local_only::enabled(&state).await {
        return Err(AppError::BadRequest(
            "Backup providers are off in local-only mode.".into(),
        ));
    }
    let current = load_one(&state.pool, id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    let input = clean(body.clone())?;
    let new_key = body
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());

    let (ciphertext, nonce, key_last4) = match new_key {
        Some(key) => {
            let (ciphertext, nonce, last4) = sealed_key(&state, key)?;
            (Some(ciphertext), Some(nonce), Some(last4))
        }
        None => (
            current.key_ciphertext.clone(),
            current.key_nonce.clone(),
            current.key_last4.clone(),
        ),
    };

    let has_key = ciphertext.is_some() && nonce.is_some();
    if input.enabled && key_required(&input.kind) && !has_key {
        return Err(AppError::BadRequest(format!(
            "set an API key before enabling this {} provider",
            input.label
        )));
    }

    sqlx::query(
        "UPDATE overflow_providers SET kind = $2, label = $3, base_url = $4, model = $5, \
             api_version = $6, enabled = $7, key_ciphertext = $8, key_nonce = $9, \
             key_last4 = $10, monthly_budget_cents = $11, updated_by = $12, updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&input.kind)
    .bind(&input.label)
    .bind(&input.base_url)
    .bind(&input.model)
    .bind(&input.api_version)
    .bind(input.enabled)
    .bind(&ciphertext)
    .bind(&nonce)
    .bind(&key_last4)
    .bind(input.monthly_budget_cents)
    .bind(staff.id)
    .execute(&state.pool)
    .await?;

    let saved = load_one(&state.pool, id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::BACKUP_PROVIDER_EDITED,
        Some(id),
        Some(&saved.label),
        serde_json::json!({ "kind": saved.kind.clone(), "base_url": saved.base_url.clone() }),
    )
    .await;
    Ok(Json(ProviderResponse::from_row(saved)))
}

/// `DELETE /admin/overflow/:id` (staff admin session).
pub async fn delete(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    require_admin(&state.pool, &staff).await?;
    let exists = load_one(&state.pool, id).await?;
    let Some(exists) = exists else {
        return Err(AppError::ProviderNotFound);
    };
    sqlx::query("DELETE FROM overflow_providers WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::BACKUP_PROVIDER_REMOVED,
        Some(id),
        Some(&exists.label),
        serde_json::json!({ "kind": exists.kind }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct OrderRequest {
    pub ids: Vec<Uuid>,
}

/// `PUT /admin/overflow/order` (staff admin session): ids in fallback order.
pub async fn order(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<OrderRequest>,
) -> Result<Json<Vec<ProviderResponse>>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let mut tx = state.pool.begin().await?;
    for (index, id) in body.ids.iter().enumerate() {
        sqlx::query(
            "UPDATE overflow_providers SET priority = $2, updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(index as i32 + 1)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let rows = load_all(&state.pool).await?;
    Ok(Json(
        rows.into_iter().map(ProviderResponse::from_row).collect(),
    ))
}

#[derive(Debug, Serialize)]
pub struct TestResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_count: Option<usize>,
    /// Model names from the test response, when the provider reports them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /admin/overflow/:id/test` (staff session): call the provider's own
/// models/tags/deployments endpoint with the stored key. Never returns the key.
pub async fn test(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(id): Path<Uuid>,
) -> Result<Json<TestResponse>, AppError> {
    let row = load_one(&state.pool, id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    Ok(Json(test_row(&state, &row).await?))
}

/// The kind-specific connection check shared with the legacy co-op route.
pub async fn test_row(state: &AppState, row: &ProviderRow) -> Result<TestResponse, AppError> {
    let key = decrypt_key(state, row);
    let base = row.base_url.trim_end_matches('/');
    let (url, api_key_header) = match row.kind.as_str() {
        "ollama" => (format!("{base}/api/tags"), false),
        "azure_openai" => (
            format!(
                "{base}/openai/deployments?api-version={}",
                row.api_version.as_deref().unwrap_or("")
            ),
            true,
        ),
        _ => (format!("{base}/models"), false),
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| AppError::BadRequest(format!("http client: {error}")))?;
    let mut request = client.get(&url);
    if let Some(key) = key.as_deref() {
        request = if api_key_header {
            request.header("api-key", key)
        } else {
            request.bearer_auth(key)
        };
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => return Ok(TestResponse::failure(None, &error.to_string())),
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Ok(TestResponse::failure(Some(status.as_u16()), &body));
    }
    let list = serde_json::from_str::<Value>(&body).ok().and_then(|value| {
        ["data", "models", "value"]
            .iter()
            .find_map(|field| value.get(*field).and_then(Value::as_array).cloned())
    });
    let count = list.as_ref().map(Vec::len).unwrap_or(0);
    let models = list.map(|items| {
        items
            .iter()
            .filter_map(|item| {
                ["id", "name", "model"]
                    .iter()
                    .find_map(|key| item.get(*key).and_then(Value::as_str))
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
    });
    Ok(TestResponse {
        ok: true,
        status: Some(status.as_u16()),
        model_count: Some(count),
        models: models.filter(|names| !names.is_empty()),
        error: None,
    })
}

impl TestResponse {
    fn failure(status: Option<u16>, error: &str) -> Self {
        Self {
            ok: false,
            status,
            model_count: None,
            models: None,
            error: Some(truncate(error, 200)),
        }
    }
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        value.to_string()
    } else {
        value.chars().take(limit).collect()
    }
}
