//! Step 8 co-op settings, kept as a co-op-only adapter over the step 8b
//! overflow provider list. The dashboard now edits `/admin/overflow`; these
//! routes still work for existing clients and map onto the `kind = 'coop'` row.

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::StaffSession;
use crate::overflow::{self, ProviderRow};
use crate::{AppError, AppState};

/// The LiteLLM deployment name the co-op row kept from step 8.
pub const COOP_MODEL_NAME: &str = overflow::LEGACY_COOP_MODEL_NAME;
/// The stable co-op aliases offered by the dashboard (free text is allowed too).
pub const COOP_MODELS: [&str; 4] = [
    "deepseek-flash-green",
    "glm-flash-green",
    "deepseek-flash-tee",
    "glm-tee",
];

/// The co-op row, as the step 8 routes understand it.
pub type CoopSettingsRow = ProviderRow;

/// Load the co-op provider row, if the migration created one.
pub async fn load(pool: &PgPool) -> Result<Option<CoopSettingsRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, kind, label, base_url, model, api_version, enabled, priority, \
                key_ciphertext, key_nonce, key_last4, litellm_model_name, updated_by, updated_at \
         FROM overflow_providers WHERE kind = 'coop' ORDER BY priority LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

/// True when overflow to the co-op is enabled.
pub async fn coop_enabled(pool: &PgPool) -> bool {
    load(pool)
        .await
        .ok()
        .flatten()
        .map(|row| row.enabled)
        .unwrap_or(false)
}

/// Decrypt the stored co-op key, if one is set.
pub fn decrypt_key(state: &AppState, row: &CoopSettingsRow) -> Option<String> {
    overflow::decrypt_key(state, row)
}

#[derive(Debug, Serialize)]
pub struct CoopSettingsResponse {
    pub base_url: String,
    pub model: String,
    pub enabled: bool,
    pub key_set: bool,
    pub key_last4: Option<String>,
    pub models: Vec<&'static str>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl CoopSettingsResponse {
    fn from_row(row: Option<CoopSettingsRow>) -> Self {
        let Some(row) = row else {
            return Self {
                base_url: "https://gateway.inference.coop/v1".into(),
                model: "deepseek-flash-green".into(),
                enabled: false,
                key_set: false,
                key_last4: None,
                models: COOP_MODELS.to_vec(),
                updated_at: None,
            };
        };
        let key_set = row.has_key();
        Self {
            base_url: row.base_url,
            model: row.model,
            enabled: row.enabled,
            key_set,
            key_last4: row.key_last4,
            models: COOP_MODELS.to_vec(),
            updated_at: row.updated_at,
        }
    }
}

/// `GET /admin/settings/coop` (staff session). Never returns the key.
pub async fn get_coop(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<CoopSettingsResponse>, AppError> {
    Ok(Json(CoopSettingsResponse::from_row(
        load(&state.pool).await?,
    )))
}

#[derive(Debug, Deserialize)]
pub struct CoopSettingsUpdate {
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub enabled: bool,
    /// A new key to store. Omitted or an empty string keeps the current key.
    #[serde(default)]
    pub api_key: Option<String>,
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

/// `PUT /admin/settings/coop` (staff session).
pub async fn put_coop(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<CoopSettingsUpdate>,
) -> Result<Json<CoopSettingsResponse>, AppError> {
    let base_url = validated_url(&body.base_url)?;
    let model = body.model.trim().to_string();
    if model.is_empty() {
        return Err(AppError::BadRequest("model must not be empty".into()));
    }

    let current = load(&state.pool).await?;
    let new_key = body
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());

    let (ciphertext, nonce, last4) = match new_key {
        Some(key) => {
            let (ciphertext, nonce) = state.crypto.encrypt(key.as_bytes())?;
            let last4 = key
                .chars()
                .rev()
                .take(4)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>();
            (Some(ciphertext), Some(nonce), Some(last4))
        }
        None => current
            .as_ref()
            .map(|row| {
                (
                    row.key_ciphertext.clone(),
                    row.key_nonce.clone(),
                    row.key_last4.clone(),
                )
            })
            .unwrap_or((None, None, None)),
    };

    if body.enabled && (ciphertext.is_none() || nonce.is_none()) {
        return Err(AppError::BadRequest(
            "set a co-op API key before enabling the overflow".into(),
        ));
    }

    let row = ProviderRow {
        id: current
            .as_ref()
            .map(|row| row.id)
            .unwrap_or_else(Uuid::new_v4),
        kind: "coop".into(),
        label: current
            .as_ref()
            .map(|row| row.label.clone())
            .unwrap_or_else(|| "Inference Co-op".into()),
        base_url,
        model,
        api_version: None,
        enabled: body.enabled,
        priority: current.as_ref().map(|row| row.priority).unwrap_or(1),
        key_ciphertext: ciphertext,
        key_nonce: nonce,
        key_last4: last4,
        litellm_model_name: current
            .as_ref()
            .map(|row| row.litellm_model_name.clone())
            .unwrap_or_else(|| COOP_MODEL_NAME.to_string()),
        updated_by: Some(staff.id),
        updated_at: current.and_then(|row| row.updated_at),
    };
    overflow::sync_row(&state, &row).await?;

    sqlx::query(
        "INSERT INTO overflow_providers \
         (id, kind, label, base_url, model, api_version, enabled, priority, \
          key_ciphertext, key_nonce, key_last4, litellm_model_name, updated_by, updated_at) \
         VALUES ($1, 'coop', $2, $3, $4, NULL, $5, $6, $7, $8, $9, $10, $11, now()) \
         ON CONFLICT (id) DO UPDATE SET \
             base_url = EXCLUDED.base_url, model = EXCLUDED.model, \
             enabled = EXCLUDED.enabled, key_ciphertext = EXCLUDED.key_ciphertext, \
             key_nonce = EXCLUDED.key_nonce, key_last4 = EXCLUDED.key_last4, \
             updated_by = EXCLUDED.updated_by, updated_at = now()",
    )
    .bind(row.id)
    .bind(&row.label)
    .bind(&row.base_url)
    .bind(&row.model)
    .bind(row.enabled)
    .bind(row.priority)
    .bind(&row.key_ciphertext)
    .bind(&row.key_nonce)
    .bind(&row.key_last4)
    .bind(&row.litellm_model_name)
    .bind(row.updated_by)
    .execute(&state.pool)
    .await?;

    overflow::sync_key_models(&state).await;

    Ok(Json(CoopSettingsResponse::from_row(
        load(&state.pool).await?,
    )))
}

#[derive(Debug, Serialize)]
pub struct CoopTestResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /admin/settings/coop/test` (staff session): call the co-op's
/// `/models` with the stored key and report whether it answered.
pub async fn test_coop(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<CoopTestResponse>, AppError> {
    let row = load(&state.pool)
        .await?
        .ok_or_else(|| AppError::BadRequest("no co-op provider is configured".into()))?;
    let result = overflow::test_row(&state, &row).await?;
    Ok(Json(CoopTestResponse {
        ok: result.ok,
        status: result.status,
        model_count: result.model_count,
        error: result.error,
    }))
}
