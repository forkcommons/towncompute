//! Staff admin access to LUCID's private control API (`/api/lucid/*`).
//!
//! The browser never sees LUCID's control token. The service reads it from the
//! file named by `TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE`, keeps it in memory,
//! and re-reads it once when LUCID answers 401. Every route here is for staff
//! admins only (members, guests and other staff get 403).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::sync::Mutex;

use crate::accounts::require_admin;
use crate::auth::{Session, StaffSession};
use crate::{AppError, AppState};

const CONTROL_UNAVAILABLE: &str = "The AI service on this computer is not answering.";
const CONTROL_NOT_SET_UP: &str =
    "Staff controls are not set up on this computer. Ask whoever installed TownCompute.";

/// Cached control token and the in-memory download state.
#[derive(Clone, Default)]
pub struct LucidAdmin {
    token_file: Option<PathBuf>,
    token: Arc<Mutex<Option<String>>>,
    download: Arc<Mutex<Download>>,
}

#[derive(Clone, Debug, Default)]
enum Download {
    #[default]
    Idle,
    Downloading(String),
    Done(String),
    Failed(String),
}

impl LucidAdmin {
    /// Read the token file path from the environment (never the token itself).
    pub fn from_env() -> Self {
        let token_file = std::env::var("TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self {
            token_file,
            token: Arc::new(Mutex::new(None)),
            download: Arc::new(Mutex::new(Download::Idle)),
        }
    }

    /// A client for tests: point it at a token file directly.
    pub fn with_token_file(token_file: impl Into<PathBuf>) -> Self {
        Self {
            token_file: Some(token_file.into()),
            ..Self::default()
        }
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

    /// Download a model. LUCID's pull call can take a long time, so it runs in
    /// the background with its own longer timeout.
    async fn pull(&self, state: &AppState, model: &str) -> Result<Value, String> {
        let url = format!("{}/pull", control_base(state).await);
        let token = self.cached_token().await.map_err(|error| error.message())?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3600))
            .build()
            .map_err(|_| CONTROL_UNAVAILABLE.to_string())?;
        let response = client
            .post(&url)
            .bearer_auth(token)
            .json(&json!({ "model": model }))
            .send()
            .await
            .map_err(|_| CONTROL_UNAVAILABLE.to_string())?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            let fresh = self.reread_token().await.map_err(|error| error.message())?;
            let retry = client
                .post(&url)
                .bearer_auth(fresh)
                .json(&json!({ "model": model }))
                .send()
                .await
                .map_err(|_| CONTROL_UNAVAILABLE.to_string())?;
            return finish_pull(retry).await;
        }
        finish_pull(response).await
    }
}

async fn finish_pull(response: reqwest::Response) -> Result<Value, String> {
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        Ok(body)
    } else {
        Err(CONTROL_UNAVAILABLE.to_string())
    }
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

    let this_machine = json!({
        "name": name,
        "os": os_name(&string_at(&hardware, &["os"]).unwrap_or_default()),
        "gpu_name": string_at(&hardware, &["gpu_name"]),
        "gpu_backend": string_at(&hardware, &["gpu_backend"]),
        "memory_total_bytes": number_at(&hardware, &["total_memory_bytes"]),
        "memory_free_bytes": number_at(&hardware, &["available_memory_bytes"]),
        "disk_free_bytes": number_at(&hardware, &["free_disk_bytes"]),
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

/// `GET /admin/models`: what is on this computer and which model members use.
pub async fn models(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;

    let member_model = member_model(&state.pool)
        .await
        .unwrap_or_else(|| state.default_model.clone());
    let list = match state.lucid_admin.get(&state, "/models").await {
        Ok(list) => list,
        Err(error) => {
            return Ok(Json(json!({
                "reachable": false,
                "message": error.message(),
                "member_model": member_model,
                "models": [],
            })));
        }
    };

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

    Ok(Json(json!({
        "reachable": true,
        "member_model": member_model,
        "models": rows,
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
    let list = state
        .lucid_admin
        .get(&state, "/models")
        .await
        .map_err(|error| AppError::BadRequest(error.message()))?;
    let wanted = strip_latest(model);
    let is_downloaded = list
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models.iter().any(|row| {
                downloaded(row)
                    && (string_at(row, &["id"]).is_some_and(|id| strip_latest(&id) == wanted)
                        || string_at(row, &["name"])
                            .is_some_and(|name| strip_latest(&name) == wanted))
            })
        })
        .unwrap_or(false);
    if !is_downloaded {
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
    *state.lucid_admin.download.lock().await = Download::Downloading(model.clone());

    let background = state.clone();
    let task_model = model.clone();
    tokio::spawn(async move {
        let admin = background.lucid_admin.clone();
        let outcome = admin.pull(&background, &task_model).await;
        let mut download = background.lucid_admin.download.lock().await;
        *download = match outcome {
            Ok(_) => Download::Done(task_model),
            Err(message) => Download::Failed(message),
        };
    });

    Ok(Json(json!({ "state": "downloading", "model": model })))
}

/// `GET /admin/models/download-progress`: plain download progress.
pub async fn download_progress(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let download = state.lucid_admin.download.lock().await.clone();
    Ok(Json(match download {
        Download::Idle => json!({ "state": "idle" }),
        Download::Downloading(model) => json!({ "state": "downloading", "model": model }),
        Download::Done(model) => json!({ "state": "done", "model": model }),
        Download::Failed(message) => json!({ "state": "failed", "message": message }),
    }))
}
