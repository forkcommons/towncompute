//! Overflow provider list (plan step 8b).
//!
//! Staff keep an ordered list of providers the gateway may overflow to: the
//! Inference Co-op, a local or cloud Ollama, any OpenAI-compatible server, or
//! Azure OpenAI. Each enabled provider is registered in LiteLLM as a model
//! named `overflow-<id8>`; the key injector asks LiteLLM to fall back through
//! them in priority order. API keys are sealed with the same AES-256-GCM
//! cipher as person keys and are never returned by any route.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::StaffSession;
use crate::litellm::LitellmError;
use crate::{AppError, AppState};

/// The provider kinds the dashboard may create.
pub const KINDS: [&str; 4] = ["coop", "ollama", "openai_compatible", "azure_openai"];

/// The name the step 8 co-op deployment kept when its row was migrated.
pub const LEGACY_COOP_MODEL_NAME: &str = "coop-overflow";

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
    pub litellm_model_name: String,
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
    pub litellm_model_name: String,
    pub updated_at: Option<DateTime<Utc>>,
}

impl ProviderResponse {
    /// The response row, with the instance prefix applied to the LiteLLM name
    /// so the dashboard and tests see the name the gateway actually uses.
    pub fn from_row(state: &AppState, row: ProviderRow) -> Self {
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
            litellm_model_name: state.litellm_name(&row.litellm_model_name),
            updated_at: row.updated_at,
        }
    }
}

const SELECT_COLUMNS: &str = "id, kind, label, base_url, model, api_version, enabled, \
     priority, key_ciphertext, key_nonce, key_last4, litellm_model_name, updated_by, updated_at";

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

/// The LiteLLM model names an enabled fallback may use, with the instance
/// prefix applied.
pub async fn enabled_model_names(state: &AppState) -> Vec<String> {
    if crate::local_only::enabled(state).await {
        return Vec::new();
    }
    enabled_providers(&state.pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| state.litellm_name(&row.litellm_model_name))
                .collect()
        })
        .unwrap_or_default()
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
}

struct CleanInput {
    kind: String,
    label: String,
    base_url: String,
    model: String,
    api_version: Option<String>,
    enabled: bool,
}

fn validated_url(value: &str) -> Result<String, AppError> {
    let value = value.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(value)
        .map_err(|_| AppError::BadRequest("base_url must be a valid URL".into()))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::BadRequest(
            "base_url must start with http:// or https://".into(),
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

/// The `litellm_params` LiteLLM needs for one provider.
fn litellm_params(
    kind: &str,
    model: &str,
    base_url: &str,
    api_version: Option<&str>,
    key: Option<&str>,
) -> Value {
    let mut params = match kind {
        "ollama" => json!({
            "model": format!("ollama_chat/{model}"),
            "api_base": base_url,
        }),
        "azure_openai" => json!({
            "model": format!("azure/{model}"),
            "api_base": base_url,
            "api_version": api_version.unwrap_or_default(),
        }),
        _ => json!({
            "model": format!("openai/{model}"),
            "api_base": base_url,
        }),
    };
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        params["api_key"] = json!(key);
    }
    params
}

/// The LiteLLM deployment name for a row, with the instance prefix applied.
pub fn model_name(state: &AppState, row: &ProviderRow) -> String {
    state.litellm_name(&row.litellm_model_name)
}

/// Create or delete the provider's LiteLLM deployment to match the row.
pub async fn sync_row(state: &AppState, row: &ProviderRow) -> Result<(), LitellmError> {
    let name = model_name(state, row);
    if !row.enabled {
        return state.litellm.delete_model_by_name(&name).await;
    }
    let key = decrypt_key(state, row);
    state
        .litellm
        .replace_model(
            &name,
            litellm_params(
                &row.kind,
                &row.model,
                &row.base_url,
                row.api_version.as_deref(),
                key.as_deref(),
            ),
        )
        .await
}

/// Re-create any enabled provider's LiteLLM deployment that has gone missing.
///
/// Runs at startup and every five minutes. A re-created deployment is logged at
/// WARN because it means something outside the service removed it.
pub async fn ensure_models(state: &AppState) -> Result<(), LitellmError> {
    if crate::local_only::enabled(state).await {
        // Local-only mode keeps backup deployments removed.
        return Ok(());
    }
    let rows = enabled_providers(&state.pool).await.unwrap_or_default();
    if rows.is_empty() {
        return Ok(());
    }
    let existing: Vec<String> = state
        .litellm
        .list_models()
        .await?
        .into_iter()
        .map(|entry| entry.model_name)
        .collect();
    for row in rows {
        let name = model_name(state, &row);
        if existing.iter().any(|present| present == &name) {
            continue;
        }
        tracing::warn!(model = %name, "LiteLLM deployment missing; re-creating");
        let key = decrypt_key(state, &row);
        state
            .litellm
            .replace_model(
                &name,
                litellm_params(
                    &row.kind,
                    &row.model,
                    &row.base_url,
                    row.api_version.as_deref(),
                    key.as_deref(),
                ),
            )
            .await?;
    }
    Ok(())
}

/// Add enabled overflow names to every active person key and remove names that
/// are no longer enabled. Best effort: a failure is logged, never returned.
pub async fn sync_key_models(state: &AppState) {
    // Local-only mode leaves no backup models on any key.
    let enabled: Vec<String> = if crate::local_only::enabled(state).await {
        Vec::new()
    } else {
        enabled_model_names(state).await
    };
    type SealedKey = (Vec<u8>, Vec<u8>);
    let rows: Result<Vec<SealedKey>, sqlx::Error> =
        sqlx::query_as("SELECT ciphertext, nonce FROM encrypted_keys WHERE revoked_at IS NULL")
            .fetch_all(&state.pool)
            .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "overflow key sync: listing keys failed");
            return;
        }
    };
    for (ciphertext, nonce) in rows {
        let Ok(plaintext) = state.crypto.decrypt(&ciphertext, &nonce) else {
            continue;
        };
        let Ok(key) = String::from_utf8(plaintext) else {
            continue;
        };
        let Ok(info) = state.litellm.key_info(&key).await else {
            tracing::warn!("overflow key sync: key info failed");
            continue;
        };
        let mut models = info.models();
        let before = models.clone();
        models.retain(|model| {
            !is_overflow_model(state, model) || enabled.iter().any(|name| name == model)
        });
        for name in &enabled {
            if !models.iter().any(|model| model == name) {
                models.push(name.clone());
            }
        }
        if models == before {
            continue;
        }
        if let Err(error) = state.litellm.update_key_models(&key, &models).await {
            tracing::warn!(%error, "overflow key sync: key update failed");
        }
    }
}

fn is_overflow_model(state: &AppState, name: &str) -> bool {
    let base = name.strip_prefix(&state.litellm_prefix).unwrap_or(name);
    base.starts_with("overflow-") || base == LEGACY_COOP_MODEL_NAME
}

/// `GET /admin/overflow` (staff session). Never returns keys.
pub async fn list(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Vec<ProviderResponse>>, AppError> {
    let rows = load_all(&state.pool).await?;
    Ok(Json(
        rows.into_iter()
            .map(|row| ProviderResponse::from_row(&state, row))
            .collect(),
    ))
}

/// `POST /admin/overflow` (staff session).
pub async fn create(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<ProviderInput>,
) -> Result<(StatusCode, Json<ProviderResponse>), AppError> {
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

    let row = ProviderRow {
        id,
        kind: input.kind,
        label: input.label,
        base_url: input.base_url,
        model: input.model,
        api_version: input.api_version,
        enabled: input.enabled,
        priority,
        key_ciphertext: ciphertext,
        key_nonce: nonce,
        key_last4,
        litellm_model_name: model_name,
        updated_by: Some(staff.id),
        updated_at: None,
    };

    if row.enabled {
        sync_row(&state, &row).await?;
    }

    sqlx::query(
        "INSERT INTO overflow_providers \
         (id, kind, label, base_url, model, api_version, enabled, priority, \
          key_ciphertext, key_nonce, key_last4, litellm_model_name, updated_by, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, now())",
    )
    .bind(row.id)
    .bind(&row.kind)
    .bind(&row.label)
    .bind(&row.base_url)
    .bind(&row.model)
    .bind(&row.api_version)
    .bind(row.enabled)
    .bind(row.priority)
    .bind(&row.key_ciphertext)
    .bind(&row.key_nonce)
    .bind(&row.key_last4)
    .bind(&row.litellm_model_name)
    .bind(row.updated_by)
    .execute(&state.pool)
    .await?;

    sync_key_models(&state).await;

    let saved = load_one(&state.pool, row.id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    Ok((
        StatusCode::CREATED,
        Json(ProviderResponse::from_row(&state, saved)),
    ))
}

/// `PUT /admin/overflow/:id` (staff session). An empty `api_key` keeps the key.
pub async fn update(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(id): Path<Uuid>,
    Json(body): Json<ProviderInput>,
) -> Result<Json<ProviderResponse>, AppError> {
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

    let row = ProviderRow {
        id: current.id,
        kind: input.kind,
        label: input.label,
        base_url: input.base_url,
        model: input.model,
        api_version: input.api_version,
        enabled: input.enabled,
        priority: current.priority,
        key_ciphertext: ciphertext,
        key_nonce: nonce,
        key_last4,
        litellm_model_name: current.litellm_model_name,
        updated_by: Some(staff.id),
        updated_at: current.updated_at,
    };

    sync_row(&state, &row).await?;

    sqlx::query(
        "UPDATE overflow_providers SET kind = $2, label = $3, base_url = $4, model = $5, \
             api_version = $6, enabled = $7, key_ciphertext = $8, key_nonce = $9, \
             key_last4 = $10, updated_by = $11, updated_at = now() \
         WHERE id = $1",
    )
    .bind(row.id)
    .bind(&row.kind)
    .bind(&row.label)
    .bind(&row.base_url)
    .bind(&row.model)
    .bind(&row.api_version)
    .bind(row.enabled)
    .bind(&row.key_ciphertext)
    .bind(&row.key_nonce)
    .bind(&row.key_last4)
    .bind(row.updated_by)
    .execute(&state.pool)
    .await?;

    sync_key_models(&state).await;

    let saved = load_one(&state.pool, id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    Ok(Json(ProviderResponse::from_row(&state, saved)))
}

/// `DELETE /admin/overflow/:id` (staff session).
pub async fn delete(
    State(state): State<AppState>,
    _staff: StaffSession,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let row = load_one(&state.pool, id)
        .await?
        .ok_or(AppError::ProviderNotFound)?;
    sqlx::query("DELETE FROM overflow_providers WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;
    state
        .litellm
        .delete_model_by_name(&model_name(&state, &row))
        .await?;
    sync_key_models(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct OrderRequest {
    pub ids: Vec<Uuid>,
}

/// `PUT /admin/overflow/order` (staff session): ids in fallback order.
pub async fn order(
    State(state): State<AppState>,
    _staff: StaffSession,
    Json(body): Json<OrderRequest>,
) -> Result<Json<Vec<ProviderResponse>>, AppError> {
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
        rows.into_iter()
            .map(|row| ProviderResponse::from_row(&state, row))
            .collect(),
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

/// Response header lookup accepting the bare name or LiteLLM's
/// `llm_provider-` prefix.
fn response_header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .or_else(|| headers.get(format!("llm_provider-{name}")))
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn norm(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// Which provider answered: the label of the enabled provider whose base URL
/// LiteLLM reports it used, else `overflow` when a fallback was attempted but
/// could not be identified, else `lucid`.
pub fn served_by(headers: &HeaderMap, providers: &[ProviderRow]) -> String {
    let served_base = response_header(headers, "x-litellm-model-api-base");
    if let Some(base) = served_base {
        if let Some(provider) = providers
            .iter()
            .find(|provider| provider.enabled && norm(&provider.base_url) == norm(&base))
        {
            return provider.label.clone();
        }
    }
    let attempted = response_header(headers, "x-litellm-attempted-fallbacks")
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    if attempted > 0 {
        "overflow".to_string()
    } else {
        "lucid".to_string()
    }
}
