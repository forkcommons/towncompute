//! Staff admin access to LUCID's private control API (`/api/lucid/*`).
//!
//! The browser never sees LUCID's control token. The service reads it from the
//! file named by `TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE`, keeps it in memory,
//! and re-reads it once when LUCID answers 401. Every route here is for staff
//! admins only (members, guests and other staff get 403).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::accounts::require_admin;
use crate::auth::{Session, StaffSession};
use crate::{AppError, AppState};

const CONTROL_UNAVAILABLE: &str = "The AI service on this computer is not answering.";
const CONTROL_NOT_SET_UP: &str =
    "Staff controls are not set up on this computer. Ask whoever installed TownCompute.";

/// The starter-model list shipped in `deploy/models.lock`. Embedded so a hub
/// always has it, whatever folder the service runs from.
const STARTER_MODELS_LOCK: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../deploy/models.lock"
));

/// One starter model from `models.lock`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StarterModel {
    pub name: String,
    pub label: String,
    pub speed_quality: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub url: String,
    pub license: String,
}

#[derive(Clone, Debug, Default)]
pub struct StarterCatalog {
    pub default: Option<String>,
    pub models: Vec<StarterModel>,
}

impl StarterCatalog {
    pub fn get(&self, name: &str) -> Option<&StarterModel> {
        let wanted = strip_latest(name);
        self.models
            .iter()
            .find(|model| strip_latest(&model.name) == wanted)
    }

    /// Each lock entry as a plain row for the dashboard.
    pub fn rows(&self, downloaded_names: &[String]) -> Vec<Value> {
        self.models
            .iter()
            .map(|model| {
                let downloaded = downloaded_names
                    .iter()
                    .any(|name| strip_latest(name) == strip_latest(&model.name));
                json!({
                    "name": model.name,
                    "label": model.label,
                    "speed_quality": model.speed_quality,
                    "size_bytes": model.size_bytes,
                    "sha256": model.sha256,
                    "url": model.url,
                    "license": model.license,
                    "recommended": self.default.as_deref() == Some(model.name.as_str()),
                    "downloaded": downloaded,
                })
            })
            .collect()
    }
}

/// Cached control token, the starter-model list, and the in-memory download
/// state.
#[derive(Clone, Default)]
pub struct LucidAdmin {
    token_file: Option<PathBuf>,
    model_dir: Option<PathBuf>,
    catalog: Arc<StarterCatalog>,
    token: Arc<Mutex<Option<String>>>,
    download: Arc<Mutex<DownloadStatus>>,
}

/// What `GET /admin/models/download-progress` answers.
#[derive(Clone, Debug, Serialize)]
pub struct DownloadStatus {
    pub state: String,
    pub model: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub message: Option<String>,
}

impl Default for DownloadStatus {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            model: None,
            bytes_done: 0,
            bytes_total: None,
            message: None,
        }
    }
}

impl DownloadStatus {
    fn downloading(model: &str, bytes_total: Option<u64>) -> Self {
        Self {
            state: "downloading".into(),
            model: Some(model.to_string()),
            bytes_done: 0,
            bytes_total,
            message: None,
        }
    }
}

impl LucidAdmin {
    /// Read the token file path and model folder from the environment (never
    /// the token itself), and load the starter model list.
    pub fn from_env() -> Self {
        let token_file = std::env::var("TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let model_dir = std::env::var("TOWNCOMPUTE_MODEL_DIR")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let catalog = match std::env::var("TOWNCOMPUTE_MODELS_LOCK") {
            Ok(path) if !path.trim().is_empty() => match std::fs::read_to_string(&path) {
                Ok(text) => parse_models_lock(&text).unwrap_or_else(|error| {
                    tracing::warn!(%error, %path, "could not read the starter model list");
                    StarterCatalog::default()
                }),
                Err(error) => {
                    tracing::warn!(%error, %path, "could not read the starter model list");
                    StarterCatalog::default()
                }
            },
            _ => parse_models_lock(STARTER_MODELS_LOCK).unwrap_or_else(|error| {
                tracing::warn!(%error, "could not read the built-in starter model list");
                StarterCatalog::default()
            }),
        };
        Self {
            token_file,
            model_dir,
            catalog: Arc::new(catalog),
            token: Arc::new(Mutex::new(None)),
            download: Arc::new(Mutex::new(DownloadStatus::default())),
        }
    }

    /// A client for tests: point it at a token file directly.
    pub fn with_token_file(token_file: impl Into<PathBuf>) -> Self {
        Self {
            token_file: Some(token_file.into()),
            ..Self::default()
        }
    }

    /// Tests: use this folder for downloaded model files.
    pub fn with_model_dir(mut self, model_dir: impl Into<PathBuf>) -> Self {
        self.model_dir = Some(model_dir.into());
        self
    }

    /// Tests: read the starter list from this file.
    pub fn with_lock_file(mut self, path: impl AsRef<Path>) -> Self {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(catalog) = parse_models_lock(&text) {
                self.catalog = Arc::new(catalog);
            }
        }
        self
    }

    pub fn catalog(&self) -> &StarterCatalog {
        &self.catalog
    }

    /// The model folder this service was told to use (`TOWNCOMPUTE_MODEL_DIR`),
    /// if any. The free-disk number LUCID reports is for the disk this folder
    /// lives on.
    pub fn configured_model_dir(&self) -> Option<PathBuf> {
        self.model_dir.clone()
    }

    /// Forget the cached token (tests and a fresh start).
    pub async fn forget_token(&self) {
        *self.token.lock().await = None;
    }

    async fn cached_token(&self) -> Result<String, ControlError> {
        let mut guard = self.token.lock().await;
        if let Some(token) = guard.as_ref() {
            return Ok(token.clone());
        }
        let token = self.read_token_file().await?;
        *guard = Some(token.clone());
        Ok(token)
    }

    async fn reread_token(&self) -> Result<String, ControlError> {
        let token = self.read_token_file().await?;
        *self.token.lock().await = Some(token.clone());
        Ok(token)
    }

    async fn read_token_file(&self) -> Result<String, ControlError> {
        let path = self.token_file.as_ref().ok_or(ControlError::NotSetUp)?;
        let raw = tokio::fs::read_to_string(path)
            .await
            .map_err(|_| ControlError::NotSetUp)?;
        let token = raw.trim().to_string();
        if token.is_empty() {
            return Err(ControlError::NotSetUp);
        }
        Ok(token)
    }

    /// `GET` a control endpoint, retrying once with a re-read token on 401.
    pub(crate) async fn get(&self, state: &AppState, path: &str) -> Result<Value, ControlError> {
        let url = format!("{}{path}", control_base(state).await);
        let mut token = self.cached_token().await?;
        for attempt in 0..2 {
            let response = state
                .http
                .get(&url)
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|_| ControlError::Unreachable)?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                token = self.reread_token().await?;
                continue;
            }
            return decode(response).await;
        }
        Err(ControlError::Unreachable)
    }

    /// `POST` a control endpoint with only the documented fields, retrying
    /// once with a re-read token on 401. Non-2xx answers become typed errors so
    /// each handler can show a plain sentence.
    pub(crate) async fn post(
        &self,
        state: &AppState,
        path: &str,
        body: &Value,
    ) -> Result<Value, ControlError> {
        let url = format!("{}{path}", control_base(state).await);
        let mut token = self.cached_token().await?;
        for attempt in 0..2 {
            let response = state
                .http
                .post(&url)
                .bearer_auth(&token)
                .json(body)
                .send()
                .await
                .map_err(|_| ControlError::Unreachable)?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                token = self.reread_token().await?;
                continue;
            }
            return decode_post(response).await;
        }
        Err(ControlError::Unreachable)
    }

    /// Pull a model offered by group peers, through LUCID's control API.
    /// LUCID's pull call can take a long time, so it runs in the background
    /// with its own longer timeout.
    async fn pull_peer(&self, state: &AppState, model: &str) -> Result<Value, String> {
        let url = format!("{}/pull", control_base(state).await);
        let client = self.client("pull").await?;
        let mut token = self.cached_token().await.map_err(|error| error.message())?;
        for attempt in 0..2 {
            let response = client
                .post(&url)
                .bearer_auth(&token)
                .json(&json!({ "model": model }))
                .send()
                .await
                .map_err(|_| CONTROL_UNAVAILABLE.to_string())?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                token = self.reread_token().await.map_err(|error| error.message())?;
                continue;
            }
            return decode_post(response).await.map_err(|error| error.message());
        }
        Err(CONTROL_UNAVAILABLE.to_string())
    }

    /// Ask LUCID to import the file we just saved into its model folder.
    /// This is LUCID's Ollama-compatible endpoint, not the control API.
    async fn import_local(&self, state: &AppState, model: &str) -> Result<Value, String> {
        let url = format!("{}/api/pull", lucid_root(state).await);
        let client = self.client("import").await?;
        let mut token = self.cached_token().await.map_err(|error| error.message())?;
        for attempt in 0..2 {
            let response = client
                .post(&url)
                .bearer_auth(&token)
                .json(&json!({ "name": model, "stream": false }))
                .send()
                .await
                .map_err(|_| CONTROL_UNAVAILABLE.to_string())?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                token = self.reread_token().await.map_err(|error| error.message())?;
                continue;
            }
            return decode_post(response).await.map_err(|error| error.message());
        }
        Err(CONTROL_UNAVAILABLE.to_string())
    }

    async fn client(&self, purpose: &str) -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(3600))
            .build()
            .map_err(|error| {
                tracing::warn!(%purpose, %error, "could not build the download client");
                CONTROL_UNAVAILABLE.to_string()
            })
    }
}

/// The LUCID base without the control suffix (`/api/lucid`), for the
/// Ollama-compatible `/api/pull`.
async fn lucid_root(state: &AppState) -> String {
    let control = control_base(state).await;
    control
        .strip_suffix("/api/lucid")
        .unwrap_or(&control)
        .trim_end_matches('/')
        .to_string()
}

async fn decode(response: reqwest::Response) -> Result<Value, ControlError> {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(ControlError::Unauthorized);
    }
    if !status.is_success() {
        return Err(ControlError::Status);
    }
    response
        .json::<Value>()
        .await
        .map_err(|_| ControlError::BadBody)
}

/// Decode a POST answer, keeping LUCID's own message when it sends one.
async fn decode_post(response: reqwest::Response) -> Result<Value, ControlError> {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let parsed: Option<Value> = serde_json::from_str(&text).ok();
    if status.is_success() {
        return parsed.ok_or(ControlError::BadBody);
    }
    let message = upstream_message(parsed.as_ref(), &text);
    match status.as_u16() {
        401 => Err(ControlError::Unauthorized),
        428 => Err(ControlError::PermissionRequired),
        409 => Err(ControlError::Conflict(message)),
        400 | 422 => Err(ControlError::Refused(message)),
        403 => Err(ControlError::Forbidden),
        _ => Err(ControlError::Upstream(message)),
    }
}

/// LUCID writes `{error: "..."}` or `{message: "..."}`; some routes answer
/// with plain text. Keep it short and never echo a whole page.
fn upstream_message(body: Option<&Value>, raw: &str) -> String {
    let from_json = body.and_then(|body| {
        body.get("error")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
    });
    let message = from_json.unwrap_or(raw).trim();
    if message.is_empty() {
        String::new()
    } else {
        message.chars().take(300).collect()
    }
}

#[derive(Debug)]
pub(crate) enum ControlError {
    NotSetUp,
    Unreachable,
    Unauthorized,
    Status,
    BadBody,
    /// LUCID wants the change confirmed (`428 Precondition Required`).
    PermissionRequired,
    /// LUCID refused because the change does not fit what it is doing now.
    Conflict(String),
    /// LUCID rejected the request; its message is safe to show.
    Refused(String),
    Forbidden,
    /// Any other answer; `message` is a short plain sentence.
    Upstream(String),
}

impl ControlError {
    pub(crate) fn message(&self) -> String {
        match self {
            ControlError::NotSetUp => CONTROL_NOT_SET_UP.to_string(),
            ControlError::Unauthorized => {
                "The AI service did not accept this computer's staff key.".to_string()
            }
            ControlError::Unreachable | ControlError::Status | ControlError::BadBody => {
                CONTROL_UNAVAILABLE.to_string()
            }
            ControlError::PermissionRequired => {
                "The AI service needs you to confirm this change. Confirm it and try again."
                    .to_string()
            }
            ControlError::Conflict(message) => {
                if message.trim().is_empty() {
                    "That change cannot be made right now.".to_string()
                } else {
                    message.clone()
                }
            }
            ControlError::Refused(message) => {
                if message.trim().is_empty() {
                    "The AI service did not accept that change.".to_string()
                } else {
                    message.clone()
                }
            }
            ControlError::Forbidden => {
                "This computer is not allowed to make that change.".to_string()
            }
            ControlError::Upstream(message) => {
                if message.trim().is_empty() {
                    CONTROL_UNAVAILABLE.to_string()
                } else {
                    message.clone()
                }
            }
        }
    }

    /// `refused` for a decision LUCID made; `failed` for a broken connection.
    pub(crate) fn outcome(&self) -> &'static str {
        match self {
            ControlError::PermissionRequired
            | ControlError::Conflict(_)
            | ControlError::Refused(_)
            | ControlError::Forbidden => "refused",
            _ => "failed",
        }
    }
}

impl From<ControlError> for AppError {
    fn from(error: ControlError) -> Self {
        let (status, code) = match &error {
            ControlError::PermissionRequired => {
                (StatusCode::PRECONDITION_REQUIRED, "confirm_required")
            }
            ControlError::Conflict(_) => (StatusCode::CONFLICT, "conflict"),
            ControlError::Refused(_) => (StatusCode::BAD_REQUEST, "lucid_refused"),
            ControlError::Forbidden => (StatusCode::FORBIDDEN, "lucid_forbidden"),
            ControlError::Unauthorized | ControlError::NotSetUp => {
                (StatusCode::BAD_GATEWAY, "lucid_control")
            }
            _ => (StatusCode::BAD_GATEWAY, "lucid_unavailable"),
        };
        AppError::Coded {
            status,
            code,
            message: error.message(),
        }
    }
}

/// The control API base, derived from the same LUCID URL the router uses.
async fn control_base(state: &AppState) -> String {
    let base = sqlx::query_scalar::<_, String>("SELECT lucid_base_url FROM org_settings WHERE id")
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| state.lucid_base_url.clone());
    let mut base = base.trim().trim_end_matches('/').to_string();
    if let Some(stripped) = base.strip_suffix("/v1") {
        base = stripped.trim_end_matches('/').to_string();
    }
    format!("{base}/api/lucid")
}

/// The AI model members use: the organization setting, else the env default.
pub async fn member_model(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar::<_, Option<String>>("SELECT member_model FROM org_settings WHERE id")
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten()
        .map(|model| model.trim().to_string())
        .filter(|model| !model.is_empty())
}

/// Staff admin only: members, guests and other staff get 403.
pub(crate) async fn require_staff_admin(
    state: &AppState,
    session: &Session,
) -> Result<(), AppError> {
    if session.role != "staff" {
        return Err(AppError::Forbidden);
    }
    let staff = StaffSession {
        session_id: session.session_id,
        id: session.id,
        display_name: session.display_name.clone(),
        email: session.email.clone(),
        role: session.role.clone(),
    };
    require_admin(&state.pool, &staff).await
}

pub(crate) fn os_name(os: &str) -> String {
    match os {
        "windows" => "Windows".into(),
        "macos" | "darwin" => "macOS".into(),
        "linux" => "Linux".into(),
        "" => "This computer".into(),
        other => other.into(),
    }
}

pub(crate) fn string_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut current = value;
    for key in path {
        current = current.get(key)?;
    }
    current.as_str().map(str::to_string)
}

pub(crate) fn number_at(value: &Value, path: &[&str]) -> Option<i64> {
    let mut current = value;
    for key in path {
        current = current.get(key)?;
    }
    current.as_i64()
}

pub(crate) fn bool_at(value: &Value, path: &[&str]) -> bool {
    let mut current = value;
    for key in path {
        current = match current.get(key) {
            Some(value) => value,
            None => return false,
        };
    }
    current.as_bool().unwrap_or(false)
}

/// LUCID's `on_device` is true for every model it knows about; only
/// `available_locally` means the files are really on this computer.
pub(crate) fn downloaded(row: &Value) -> bool {
    bool_at(row, &["available_locally"])
}

/// A model LUCID found in an Ollama or LM Studio folder (or a folder someone
/// added) has its files on this computer even though LUCID has not imported
/// it yet. `source` says where it was found and `local_path` is the file.
pub(crate) fn on_this_computer(row: &Value) -> bool {
    if downloaded(row) {
        return true;
    }
    let source = string_at(row, &["source"]).unwrap_or_default();
    matches!(source.as_str(), "ollama" | "lmstudio" | "local")
        && string_at(row, &["local_path"]).is_some()
}

/// Same model with or without a `:latest` suffix.
pub(crate) fn strip_latest(model: &str) -> &str {
    model.strip_suffix(":latest").unwrap_or(model)
}

pub(crate) fn models_on_device(models: &Value) -> Vec<String> {
    let Some(rows) = models.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = Vec::new();
    let mut names = Vec::new();
    for row in rows.iter().filter(|row| downloaded(row)) {
        let Some(name) = string_at(row, &["name"]).or_else(|| string_at(row, &["id"])) else {
            continue;
        };
        let key = strip_latest(&name).to_string();
        if !seen.contains(&key) {
            seen.push(key);
            names.push(name);
        }
    }
    names
}

/// Free space to show on "Your machines": the service's own live measure when
/// LUCID's folder exists on this computer, else LUCID's cached number from its
/// hardware report.
fn disk_free_for_path(
    disk_free_path: Option<&str>,
    lucid_free: Option<i64>,
    live_measure: impl FnOnce(&Path) -> Option<(u64, u64)>,
) -> Option<i64> {
    let Some(path) = disk_free_path.map(str::trim).filter(|dir| !dir.is_empty()) else {
        return lucid_free;
    };
    let path = Path::new(path);
    if !path.is_dir() {
        return lucid_free;
    }
    live_measure(path)
        .map(|(free, _)| i64::try_from(free).unwrap_or(i64::MAX))
        .or(lucid_free)
}

/// `GET /admin/machines`: one plain object for the "Your machines" page.
pub async fn machines(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;

    let status = state.lucid_admin.get(&state, "/status").await;
    let Ok(status) = status else {
        return Ok(Json(json!({
            "reachable": false,
            "message": CONTROL_UNAVAILABLE,
        })));
    };
    let runtime = state.lucid_admin.get(&state, "/runtime").await.ok();
    let telemetry = state.lucid_admin.get(&state, "/telemetry").await.ok();
    let peers = state.lucid_admin.get(&state, "/peers").await.ok();
    let models = state.lucid_admin.get(&state, "/models").await.ok();

    let hardware = runtime
        .as_ref()
        .and_then(|value| value.get("hardware"))
        .cloned()
        .unwrap_or(Value::Null);
    let queue = telemetry
        .as_ref()
        .and_then(|value| value.get("queue"))
        .cloned()
        .unwrap_or(Value::Null);

    let name = string_at(&hardware, &["device_name"])
        .filter(|name| !name.trim().is_empty())
        .or_else(|| string_at(&status, &["device_name"]))
        .unwrap_or_else(|| "This computer".to_string());

    // LUCID's free-disk number is for the disk that holds its model folder.
    // Name that folder so the page can say which disk the number measures.
    let disk_free_path = models
        .as_ref()
        .and_then(|value| value.get("model_dirs"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|dir| !dir.is_empty())
        .map(str::to_string)
        .or_else(|| {
            state
                .lucid_admin
                .configured_model_dir()
                .map(|dir| dir.display().to_string())
        });

    let this_machine = json!({
        "name": name,
        "os": os_name(&string_at(&hardware, &["os"]).unwrap_or_default()),
        "gpu_name": string_at(&hardware, &["gpu_name"]),
        "gpu_backend": string_at(&hardware, &["gpu_backend"]),
        "memory_total_bytes": number_at(&hardware, &["total_memory_bytes"]),
        "memory_free_bytes": number_at(&hardware, &["available_memory_bytes"]),
        "disk_free_bytes": disk_free_for_path(
            disk_free_path.as_deref(),
            number_at(&hardware, &["free_disk_bytes"]),
            crate::health::disk_space,
        ),
        "disk_free_path": disk_free_path,
        "busy": number_at(&queue, &["active_slots"]).unwrap_or(0) > 0,
        "queued": number_at(&queue, &["queued"]).unwrap_or(0),
        "max_slots": number_at(&queue, &["max_slots"]).unwrap_or(0),
        "paused_reason": status.get("paused_reason").cloned().unwrap_or(Value::Null),
    });

    let peer_count = number_at(&status, &["peer_count"])
        .or_else(|| number_at(&peers.clone().unwrap_or(Value::Null), &["peer_count"]))
        .unwrap_or(0);
    let authorized = number_at(&status, &["authorized_peer_count"]).unwrap_or(0);

    Ok(Json(json!({
        "reachable": true,
        "this_machine": this_machine,
        "models_on_this_machine": models_on_device(&models.unwrap_or(Value::Null)),
        "peers": { "count": peer_count, "authorized_count": authorized },
    })))
}

/// The rows Strata contributes to the model chooser, labelled as big models.
async fn strata_model_rows(state: &AppState, member_model: &str) -> Vec<Value> {
    let strata = crate::strata::load(&state.pool).await;
    if !strata.enabled {
        return Vec::new();
    }
    strata
        .models
        .iter()
        .map(|name| {
            json!({
                "id": name,
                "name": name,
                "size_bytes": Value::Null,
                "downloaded": true,
                "on_device": false,
                "fits_hardware": true,
                "in_use_for_members": name == member_model,
                "engine": "strata",
                "label": "Big model (Strata)",
            })
        })
        .collect()
}

/// `GET /admin/models`: what is on this computer and which model members use.
pub async fn models(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;

    let member_model = member_model(&state.pool)
        .await
        .unwrap_or_else(|| state.default_model.clone());
    let catalog = state.lucid_admin.catalog();
    let list = match state.lucid_admin.get(&state, "/models").await {
        Ok(list) => list,
        Err(error) => {
            return Ok(Json(json!({
                "reachable": false,
                "message": error.message(),
                "member_model": member_model,
                "models": strata_model_rows(&state, &member_model).await,
                "starter_models": catalog.rows(&[]),
            })));
        }
    };

    let downloaded_names = models_on_device(&list);
    let starter_models = catalog.rows(&downloaded_names);

    // One entry per model: `phi4-mini` and `phi4-mini:latest` are the same
    // model, and the downloaded row is the one worth showing.
    let mut rows: Vec<Value> = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    if let Some(models) = list.get("models").and_then(Value::as_array) {
        for row in models {
            let id = string_at(row, &["id"]).unwrap_or_default();
            let name = string_at(row, &["name"]).unwrap_or_else(|| id.clone());
            let entry = json!({
                "id": id,
                "name": name,
                "size_bytes": number_at(row, &["size_bytes"]),
                "downloaded": downloaded(row),
                "on_this_computer": on_this_computer(row),
                "on_device": bool_at(row, &["on_device"]),
                "fits_hardware": bool_at(row, &["fits_hardware"]),
                "in_use_for_members": false,
            });
            let key = strip_latest(&name).to_string();
            match shown.iter().position(|seen| seen == &key) {
                Some(at) if downloaded(row) && !bool_at(&rows[at], &["downloaded"]) => {
                    rows[at] = entry;
                }
                Some(_) => {}
                None => {
                    shown.push(key);
                    rows.push(entry);
                }
            }
        }
    }
    let member_key = strip_latest(&member_model);
    for row in &mut rows {
        let name = row["name"].as_str().unwrap_or_default();
        let id = row["id"].as_str().unwrap_or_default();
        if strip_latest(name) == member_key || strip_latest(id) == member_key {
            row["in_use_for_members"] = json!(true);
        }
    }
    // Big models come from Strata, not from LUCID's model list.
    for row in strata_model_rows(&state, &member_model).await {
        let name = row["name"].as_str().unwrap_or_default();
        if rows
            .iter()
            .any(|seen| seen["id"] == name || seen["name"] == name)
        {
            continue;
        }
        rows.push(row);
    }

    Ok(Json(json!({
        "reachable": true,
        "member_model": member_model,
        "models": rows,
        "starter_models": starter_models,
    })))
}

#[derive(Debug, Deserialize)]
pub struct MemberModelRequest {
    pub model: String,
}

/// `PUT /admin/models/member-model`: choose the model members use.
pub async fn put_member_model(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<MemberModelRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;

    let model = body.model.trim();
    if model.is_empty() {
        return Err(AppError::BadRequest("choose an AI model first".into()));
    }
    let list = state.lucid_admin.get(&state, "/models").await;
    let wanted = strip_latest(model);
    let is_downloaded = list
        .ok()
        .and_then(|list| {
            list.get("models").and_then(Value::as_array).map(|models| {
                models.iter().any(|row| {
                    downloaded(row)
                        && (string_at(row, &["id"]).is_some_and(|id| strip_latest(&id) == wanted)
                            || string_at(row, &["name"])
                                .is_some_and(|name| strip_latest(&name) == wanted))
                })
            })
        })
        .unwrap_or(false);
    // A big model served by Strata is chosen the same way.
    let strata = crate::strata::load(&state.pool).await;
    let is_strata = strata.enabled && strata.models.iter().any(|known| known == model);
    if !is_downloaded && !is_strata {
        return Err(AppError::BadRequest(
            "That AI model is not on this computer yet.".into(),
        ));
    }

    sqlx::query("UPDATE org_settings SET member_model = $1, updated_at = now() WHERE id")
        .bind(model)
        .execute(&state.pool)
        .await?;
    Ok(Json(json!({ "member_model": model })))
}

#[derive(Debug, Deserialize)]
pub struct DownloadRequest {
    pub model: String,
}

/// `POST /admin/models/download`: start a download in the background.
///
/// A starter model from `models.lock` is downloaded from its locked URL,
/// checked against its size and SHA-256, saved into the LUCID model folder,
/// and then imported with LUCID's `/api/pull`. Any other model keeps the peer
/// pull through the control API.
pub async fn download(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<DownloadRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;

    let model = body.model.trim().to_string();
    if model.is_empty() {
        return Err(AppError::BadRequest("choose an AI model first".into()));
    }
    let starter = state.lucid_admin.catalog().get(&model).cloned();
    {
        let mut progress = state.lucid_admin.download.lock().await;
        if progress.state == "downloading" {
            return Err(AppError::Coded {
                status: StatusCode::CONFLICT,
                code: "download_busy",
                message: "A model download is already running. Wait for it to finish.".to_string(),
            });
        }
        *progress =
            DownloadStatus::downloading(&model, starter.as_ref().map(|starter| starter.size_bytes));
    }

    let background = state.clone();
    let task_model = model.clone();
    tokio::spawn(async move {
        let admin = background.lucid_admin.clone();
        let outcome = match starter {
            Some(starter) => admin.download_starter(&background, &starter).await,
            None => admin.pull_peer(&background, &task_model).await.map(|_| ()),
        };
        let mut progress = background.lucid_admin.download.lock().await;
        let bytes_done = progress.bytes_done;
        let bytes_total = progress.bytes_total;
        *progress = match outcome {
            Ok(()) => DownloadStatus {
                state: "done".into(),
                model: Some(task_model),
                bytes_done,
                bytes_total,
                message: None,
            },
            Err(message) => DownloadStatus {
                state: "failed".into(),
                model: Some(task_model),
                bytes_done,
                bytes_total,
                message: Some(message),
            },
        };
    });

    Ok(Json(json!({ "state": "downloading", "model": model })))
}

impl LucidAdmin {
    /// Download one locked starter model, verify it, save it and import it.
    async fn download_starter(
        &self,
        state: &AppState,
        starter: &StarterModel,
    ) -> Result<(), String> {
        // LUCID already has its own copy, so there is nothing to download and
        // no source file to keep.
        if self.model_listed_locally(state, &starter.name).await {
            self.set_progress(|progress| progress.bytes_done = starter.size_bytes);
            return Ok(());
        }

        let our_folder = self.model_dir.is_some();
        let dir = self.model_dir(state).await.ok_or_else(|| {
            "I could not find the folder where this computer keeps AI models. \
                 Add a model folder in Your computers and try again."
                .to_string()
        })?;
        let name = safe_model_file_name(&starter.name)?;
        let target = dir.join(format!("{name}.gguf"));

        let already_there = match tokio::fs::metadata(&target).await {
            Ok(metadata) if metadata.len() == starter.size_bytes => file_sha256(&target)
                .await
                .map(|digest| digest == starter.sha256)
                .unwrap_or(false),
            Ok(_) => false,
            Err(_) => false,
        };
        let mut we_wrote_it = false;
        if !already_there {
            self.download_file(state, starter, &target).await?;
            we_wrote_it = true;
        }
        self.set_progress(|progress| progress.bytes_done = starter.size_bytes);
        self.import_local(state, &starter.name).await?;
        // LUCID has made its own copy, so our downloaded GGUF would only be a
        // second copy of the same model. Remove it only after LUCID lists the
        // model as available locally, and only when it is a file we wrote into
        // our own download folder (never one in an Ollama/LM Studio folder or
        // a folder the admin chose).
        if we_wrote_it && our_folder && self.model_listed_locally(state, &starter.name).await {
            if let Err(error) = tokio::fs::remove_file(&target).await {
                tracing::warn!(%error, path = %target.display(), "could not remove the downloaded model copy");
            }
        }
        Ok(())
    }

    /// Whether LUCID lists this model with its files on this computer
    /// (`available_locally`), not merely known or found in another folder.
    async fn model_listed_locally(&self, state: &AppState, model: &str) -> bool {
        let Ok(list) = self.get(state, "/models").await else {
            return false;
        };
        list.get("models")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter().any(|row| {
                    downloaded(row)
                        && string_at(row, &["name"])
                            .or_else(|| string_at(row, &["id"]))
                            .map(|name| strip_latest(&name) == strip_latest(model))
                            .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    }

    async fn download_file(
        &self,
        state: &AppState,
        starter: &StarterModel,
        target: &Path,
    ) -> Result<(), String> {
        let part = target.with_extension("gguf.part");
        let response = state.http.get(&starter.url).send().await.map_err(|_| {
            "The model could not be downloaded. Check this computer's internet \
                 connection and try again."
                .to_string()
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "The model download failed: the server answered {}.",
                status.as_u16()
            ));
        }
        if let Some(length) = response.content_length() {
            if length != starter.size_bytes {
                return Err(format!(
                    "The model file on the server is {length} bytes, but the list says \
                     {} bytes. Check the download list.",
                    starter.size_bytes
                ));
            }
        }

        let mut file = tokio::fs::File::create(&part).await.map_err(save_error)?;
        let mut hasher = Sha256::new();
        let mut done: u64 = 0;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| {
                "The model download stopped before it finished. Check this computer's \
                 internet connection and try again."
                    .to_string()
            })?;
            file.write_all(&chunk).await.map_err(save_error)?;
            hasher.update(&chunk);
            done += chunk.len() as u64;
            self.set_progress(|progress| progress.bytes_done = done);
        }
        file.flush().await.map_err(save_error)?;
        drop(file);

        if done != starter.size_bytes {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!(
                "The downloaded model is {done} bytes, but the list says {} bytes. \
                 It was discarded; try the download again.",
                starter.size_bytes
            ));
        }
        let digest = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if digest != starter.sha256 {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(
                "The downloaded model did not match its checksum (sha256), so it was \
                 discarded. Try the download again."
                    .to_string(),
            );
        }

        // Windows will not rename over an existing file.
        if tokio::fs::metadata(target).await.is_ok() {
            tokio::fs::remove_file(target).await.map_err(save_error)?;
        }
        tokio::fs::rename(&part, target).await.map_err(save_error)?;
        Ok(())
    }

    /// The folder LUCID keeps models in: `TOWNCOMPUTE_MODEL_DIR`, else the
    /// first folder LUCID reports.
    async fn model_dir(&self, state: &AppState) -> Option<PathBuf> {
        if let Some(dir) = &self.model_dir {
            return Some(dir.clone());
        }
        let models = self.get(state, "/models").await.ok()?;
        models
            .get("model_dirs")
            .and_then(Value::as_array)
            .and_then(|dirs| dirs.first())
            .and_then(Value::as_str)
            .filter(|dir| !dir.trim().is_empty())
            .map(PathBuf::from)
    }

    fn set_progress(&self, update: impl FnOnce(&mut DownloadStatus)) {
        if let Ok(mut progress) = self.download.try_lock() {
            update(&mut progress);
        }
    }
}

/// Read a whole file and return its SHA-256 as lowercase hex.
async fn file_sha256(path: &Path) -> std::io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// A model name is used as a file name, so it must not escape the folder.
fn safe_model_file_name(name: &str) -> Result<String, String> {
    let valid = !name.is_empty()
        && name.len() <= 120
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
    if valid && !name.starts_with('.') {
        Ok(name.replace(':', "-"))
    } else {
        Err("That model name cannot be used as a file name.".to_string())
    }
}

/// A save failure that names the actual problem.
fn save_error(error: std::io::Error) -> String {
    let disk_full = matches!(error.kind(), std::io::ErrorKind::StorageFull)
        || matches!(error.raw_os_error(), Some(28) | Some(112));
    if disk_full {
        "There is not enough free disk space to save the AI model. Free some space \
         and try again."
            .to_string()
    } else {
        format!("The AI model file could not be saved: {error}.")
    }
}

/// Parse the small TOML subset used by `deploy/models.lock`: a top-level
/// `default = "..."`, then `[[models]]` tables of strings and integers.
pub fn parse_models_lock(text: &str) -> Result<StarterCatalog, String> {
    let mut catalog = StarterCatalog::default();
    let mut current: Option<StarterModel> = None;
    for (number, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[models]]" {
            if let Some(model) = current.take() {
                catalog.models.push(validate_model(model, number)?);
            }
            current = Some(StarterModel::default());
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {}: expected `key = value`", number + 1));
        };
        let key = key.trim();
        let value = value.trim();
        match &mut current {
            None => {
                if key == "default" {
                    catalog.default = Some(unquote(value)?);
                }
            }
            Some(model) => match key {
                "name" => model.name = unquote(value)?,
                "label" => model.label = unquote(value)?,
                "speed_quality" => model.speed_quality = unquote(value)?,
                "size_bytes" => {
                    model.size_bytes = value
                        .parse()
                        .map_err(|_| format!("line {}: size_bytes is not a number", number + 1))?
                }
                "sha256" => model.sha256 = unquote(value)?.to_lowercase(),
                "url" => model.url = unquote(value)?,
                "license" => model.license = unquote(value)?,
                _ => {}
            },
        }
    }
    if let Some(model) = current.take() {
        catalog
            .models
            .push(validate_model(model, text.lines().count())?);
    }
    Ok(catalog)
}

fn validate_model(model: StarterModel, line: usize) -> Result<StarterModel, String> {
    if model.name.trim().is_empty() {
        return Err(format!("model ending near line {line} has no name"));
    }
    if !valid_model_url(&model.url) {
        return Err(format!("{} needs an https download address", model.name));
    }
    if model.size_bytes == 0 {
        return Err(format!("{} needs a size", model.name));
    }
    if model.sha256.len() != 64 || !model.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{} needs a 64-character sha256", model.name));
    }
    Ok(model)
}

/// Starter files come from the internet, so only HTTPS is allowed. Plain HTTP
/// stays for a loopback test server.
fn valid_model_url(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (index, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..index],
            _ => {}
        }
    }
    line
}

fn unquote(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        Ok(value[1..value.len() - 1].to_string())
    } else {
        Err(format!("expected a quoted string, found {value}"))
    }
}

/// `GET /admin/models/download-progress`: plain download progress.
pub async fn download_progress(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let progress = state.lucid_admin.download.lock().await.clone();
    Ok(Json(json!(progress)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_free_uses_live_number_for_an_existing_folder() {
        let folder = std::env::temp_dir();
        let chosen = disk_free_for_path(Some(&folder.to_string_lossy()), Some(1_000), live);
        assert_eq!(chosen, Some(5_000));
    }

    #[test]
    fn disk_free_keeps_lucid_number_for_missing_folder_or_no_path() {
        let missing = std::env::temp_dir().join(format!("tc-no-such-dir-{}", uuid::Uuid::new_v4()));
        let chosen = disk_free_for_path(Some(&missing.to_string_lossy()), Some(1_000), live);
        assert_eq!(chosen, Some(1_000));
        assert_eq!(disk_free_for_path(None, Some(1_000), live), Some(1_000));
    }

    fn live(_path: &Path) -> Option<(u64, u64)> {
        Some((5_000, 10_000))
    }
}
