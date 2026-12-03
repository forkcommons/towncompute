//! Co-op overflow provider settings (plan step 8).
//!
//! Staff set the Inference Co-op base URL, model and member key here. The key
//! is sealed with the same AES-256-GCM cipher as person keys and is never
//! returned by any route; the dashboard only sees `key_set` and `key_last4`.
//!
//! When the setting is enabled the service registers a LiteLLM deployment
//! named `coop-overflow` and the key injector adds a request-level fallback to
//! it, so requests reach the co-op only when LUCID cannot answer.

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::StaffSession;
use crate::{AppError, AppState};

/// The LiteLLM model group used for the co-op fallback.
pub const COOP_MODEL_NAME: &str = "coop-overflow";
/// The stable co-op aliases offered by the dashboard (free text is allowed too).
pub const COOP_MODELS: [&str; 4] = [
    "deepseek-flash-green",
    "glm-flash-green",
    "deepseek-flash-tee",
    "glm-tee",
];

#[derive(Debug, Clone)]
pub struct CoopSettingsRow {
    pub base_url: String,
    pub model: String,
    pub enabled: bool,
    pub key_ciphertext: Option<Vec<u8>>,
    pub key_nonce: Option<Vec<u8>>,
    pub key_last4: Option<String>,
    pub updated_by: Option<Uuid>,
    pub updated_at: Option<DateTime<Utc>>,
}

impl CoopSettingsRow {
    fn has_key(&self) -> bool {
        self.key_ciphertext.is_some() && self.key_nonce.is_some()
    }
}

type CoopRow = (
    String,
    String,
    bool,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<String>,
    Option<Uuid>,
    Option<DateTime<Utc>>,
);

/// Load the co-op row, falling back to defaults if the seed row is missing.
pub async fn load(pool: &PgPool) -> Result<CoopSettingsRow, sqlx::Error> {
    let row: Option<CoopRow> = sqlx::query_as(
        "SELECT base_url, model, enabled, key_ciphertext, key_nonce, key_last4, \
                updated_by, updated_at \
         FROM provider_settings WHERE name = 'coop'",
    )
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((base_url, model, enabled, ciphertext, nonce, last4, by, at)) => CoopSettingsRow {
            base_url,
            model,
            enabled,
            key_ciphertext: ciphertext,
            key_nonce: nonce,
            key_last4: last4,
            updated_by: by,
            updated_at: at,
        },
        None => CoopSettingsRow {
            base_url: "https://gateway.inference.coop/v1".into(),
            model: "deepseek-flash-green".into(),
            enabled: false,
            key_ciphertext: None,
            key_nonce: None,
            key_last4: None,
            updated_by: None,
            updated_at: None,
        },
    })
}

/// True when overflow to the co-op is enabled.
pub async fn coop_enabled(pool: &PgPool) -> bool {
    load(pool).await.map(|row| row.enabled).unwrap_or(false)
}

/// Decrypt the stored co-op key, if one is set.
pub fn decrypt_key(state: &AppState, row: &CoopSettingsRow) -> Option<String> {
    let ciphertext = row.key_ciphertext.as_deref()?;
    let nonce = row.key_nonce.as_deref()?;
    let plaintext = state.crypto.decrypt(ciphertext, nonce).ok()?;
    String::from_utf8(plaintext).ok()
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
    fn from_row(row: CoopSettingsRow) -> Self {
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

    // Effective key material after this save.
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
        None => (
            current.key_ciphertext.clone(),
            current.key_nonce.clone(),
            current.key_last4.clone(),
        ),
    };

    if body.enabled && (ciphertext.is_none() || nonce.is_none()) {
        return Err(AppError::BadRequest(
            "set a co-op API key before enabling the overflow".into(),
        ));
    }

    if body.enabled {
        let key = new_key.map(str::to_string).or_else(|| {
            decrypt_key(
                &state,
                &CoopSettingsRow {
                    key_ciphertext: ciphertext.clone(),
                    key_nonce: nonce.clone(),
                    ..current.clone()
                },
            )
        });
        let key = key.ok_or_else(|| {
            AppError::BadRequest("stored co-op key could not be decrypted".into())
        })?;
        state
            .litellm
            .replace_model(
                COOP_MODEL_NAME,
                serde_json::json!({
                    "model": format!("openai/{model}"),
                    "api_base": base_url,
                    "api_key": key,
                }),
            )
            .await?;
    }

    sqlx::query(
        "INSERT INTO provider_settings \
         (name, base_url, model, enabled, key_ciphertext, key_nonce, key_last4, updated_by, updated_at) \
         VALUES ('coop', $1, $2, $3, $4, $5, $6, $7, now()) \
         ON CONFLICT (name) DO UPDATE SET \
             base_url = EXCLUDED.base_url, model = EXCLUDED.model, \
             enabled = EXCLUDED.enabled, key_ciphertext = EXCLUDED.key_ciphertext, \
             key_nonce = EXCLUDED.key_nonce, key_last4 = EXCLUDED.key_last4, \
             updated_by = EXCLUDED.updated_by, updated_at = now()",
    )
    .bind(&base_url)
    .bind(&model)
    .bind(body.enabled)
    .bind(&ciphertext)
    .bind(&nonce)
    .bind(&last4)
    .bind(staff.id)
    .execute(&state.pool)
    .await?;

    if !body.enabled {
        state.litellm.delete_model_by_name(COOP_MODEL_NAME).await?;
    }

    // Keep existing person keys able to use (or no longer use) the fallback.
    sync_key_models(&state, body.enabled).await;

    Ok(Json(CoopSettingsResponse::from_row(
        load(&state.pool).await?,
    )))
}

/// Add or remove `coop-overflow` from every active person key's allowed list.
/// Best effort: a failure here is logged and never fails the save.
async fn sync_key_models(state: &AppState, enabled: bool) {
    type SealedKey = (Vec<u8>, Vec<u8>);
    let rows: Result<Vec<SealedKey>, sqlx::Error> =
        sqlx::query_as("SELECT ciphertext, nonce FROM encrypted_keys WHERE revoked_at IS NULL")
            .fetch_all(&state.pool)
            .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "co-op key sync: listing keys failed");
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
            tracing::warn!("co-op key sync: key info failed");
            continue;
        };
        let mut models = info.models();
        let has = models.iter().any(|model| model == COOP_MODEL_NAME);
        if enabled && !has {
            models.push(COOP_MODEL_NAME.to_string());
        } else if !enabled && has {
            models.retain(|model| model != COOP_MODEL_NAME);
        } else {
            continue;
        }
        if let Err(error) = state.litellm.update_key_models(&key, &models).await {
            tracing::warn!(%error, "co-op key sync: key update failed");
        }
    }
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
    let row = load(&state.pool).await?;
    let key = decrypt_key(&state, &row)
        .ok_or_else(|| AppError::BadRequest("no co-op API key is set".into()))?;
    let url = format!("{}/models", row.base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|error| AppError::BadRequest(format!("http client: {error}")))?;

    let response = match client.get(&url).bearer_auth(&key).send().await {
        Ok(response) => response,
        Err(error) => {
            return Ok(Json(CoopTestResponse {
                ok: false,
                status: None,
                model_count: None,
                error: Some(truncate(&error.to_string(), 200)),
            }))
        }
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Ok(Json(CoopTestResponse {
            ok: false,
            status: Some(status.as_u16()),
            model_count: None,
            error: Some(truncate(&body, 200)),
        }));
    }
    let count = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("data")
                .and_then(|data| data.as_array())
                .map(Vec::len)
        })
        .unwrap_or(0);
    Ok(Json(CoopTestResponse {
        ok: true,
        status: Some(status.as_u16()),
        model_count: Some(count),
        error: None,
    }))
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        value.to_string()
    } else {
        value.chars().take(limit).collect()
    }
}
