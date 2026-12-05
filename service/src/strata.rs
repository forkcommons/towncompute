//! Strata: a second engine for very large mixture-of-experts models.
//!
//! TownCompute attaches to a Strata server a staff member already started; it
//! never installs, downloads or starts one. Strata serves an OpenAI-compatible
//! API on loopback (or a private address on this LAN). Its big models THINK
//! first, so every request carries a thinking budget and enough room for the
//! visible answer, thinking text is removed before members see it, and a stall
//! (no new token for the stall timeout) falls back to the next route.
//!
//! Settings live in `org_settings` (`strata_*`); the optional key is sealed
//! with the same cipher as backup provider keys.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::auth::StaffSession;
use crate::{AppError, AppState};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:18191";
pub const DEFAULT_THINKING_BUDGET: i64 = 512;
pub const DEFAULT_STALL_SECONDS: i64 = 120;
pub const DEFAULT_QUEUE_LIMIT: i64 = 4;

/// Room for the visible answer after the thinking budget, when the caller did
/// not set `max_tokens` (or set too small a value).
const ANSWER_ROOM_TOKENS: i64 = 1024;

const OPEN_TAG: &str = "\u{3C}thinking\u{3E}";
const CLOSE_TAG: &str = "\u{3C}/thinking\u{3E}";

/// The fields Strata accepts. Anything else is stripped.
const FIELDS: &[&str] = &[
    "model",
    "messages",
    "stream",
    "stream_options",
    "max_tokens",
    "temperature",
    "top_p",
    "top_k",
    "min_p",
    "repeat_penalty",
    "seed",
    "presence_penalty",
    "frequency_penalty",
    "stop",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "n",
    "user",
];

/// The Strata settings, as stored in `org_settings`.
#[derive(Debug, Clone)]
pub struct Settings {
    pub enabled: bool,
    pub base_url: String,
    pub key_ciphertext: Option<Vec<u8>>,
    pub key_nonce: Option<Vec<u8>>,
    pub key_last4: Option<String>,
    pub thinking_budget: i64,
    pub stall_seconds: i64,
    pub queue_limit: i64,
    pub models: Vec<String>,
}

impl Settings {
    pub fn has_key(&self) -> bool {
        self.key_ciphertext.is_some() && self.key_nonce.is_some()
    }

    /// The key for requests, decrypted; `None` when no key is set.
    pub fn api_key(&self, state: &AppState) -> Option<String> {
        let ciphertext = self.key_ciphertext.as_ref()?;
        let nonce = self.key_nonce.as_ref()?;
        state
            .crypto
            .decrypt(ciphertext, nonce)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|key| !key.trim().is_empty())
    }

    pub fn is_loopback(&self) -> bool {
        is_loopback_url(&self.base_url)
    }

    fn stall(&self) -> Duration {
        Duration::from_secs(self.stall_seconds.max(1) as u64)
    }
}

#[derive(Debug, sqlx::FromRow)]
struct SettingsRow {
    enabled: bool,
    base_url: String,
    key_ciphertext: Option<Vec<u8>>,
    key_nonce: Option<Vec<u8>>,
    key_last4: Option<String>,
    thinking_budget: i32,
    stall_seconds: i32,
    queue_limit: i32,
    models: String,
}

/// Read the Strata settings, with the documented defaults when unset.
pub async fn load(pool: &PgPool) -> Settings {
    let row: Option<SettingsRow> = sqlx::query_as(
        "SELECT strata_enabled AS enabled, strata_base_url AS base_url, \
                strata_key_ciphertext AS key_ciphertext, strata_key_nonce AS key_nonce, \
                strata_key_last4 AS key_last4, \
                strata_reasoning_budget_tokens AS thinking_budget, \
                strata_stall_timeout_seconds AS stall_seconds, \
                strata_queue_limit AS queue_limit, strata_models AS models \
         FROM org_settings WHERE id",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some(row) = row else {
        return Settings {
            enabled: false,
            base_url: DEFAULT_BASE_URL.into(),
            key_ciphertext: None,
            key_nonce: None,
            key_last4: None,
            thinking_budget: DEFAULT_THINKING_BUDGET,
            stall_seconds: DEFAULT_STALL_SECONDS,
            queue_limit: DEFAULT_QUEUE_LIMIT,
            models: Vec::new(),
        };
    };
    Settings {
        enabled: row.enabled,
        base_url: normalize_base(&row.base_url),
        key_ciphertext: row.key_ciphertext,
        key_nonce: row.key_nonce,
        key_last4: row.key_last4,
        thinking_budget: i64::from(row.thinking_budget),
        stall_seconds: i64::from(row.stall_seconds),
        queue_limit: i64::from(row.queue_limit),
        models: parse_models(&row.models),
    }
}

fn parse_models(text: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(text).unwrap_or_default()
}

/// Save the model ids Strata reported, so known big models still route to
/// Strata while it is down.
pub async fn save_models(pool: &PgPool, models: &[String]) -> Result<(), sqlx::Error> {
    let text = serde_json::to_string(models).unwrap_or_else(|_| "[]".into());
    sqlx::query("UPDATE org_settings SET strata_models = $1 WHERE id")
        .bind(text)
        .execute(pool)
        .await?;
    Ok(())
}

/// The base URL without a trailing slash or an OpenAI `/v1` suffix.
pub fn normalize_base(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
    trimmed.trim_end_matches('/').to_string()
}

pub fn chat_url(base: &str) -> String {
    format!("{}/v1/chat/completions", normalize_base(base))
}

pub fn models_url(base: &str) -> String {
    format!("{}/v1/models", normalize_base(base))
}

pub fn health_url(base: &str) -> String {
    format!("{}/health", normalize_base(base))
}

/// The URL's host, with an IP address when the host is a literal.
fn host_parts(raw: &str) -> Option<(String, Option<IpAddr>)> {
    let parsed = reqwest::Url::parse(&normalize_base(raw)).ok()?;
    let host = parsed.host_str()?.to_string();
    let address = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .ok();
    Some((host, address))
}

/// True for loopback (127.0.0.1, ::1, localhost).
pub fn is_loopback_url(raw: &str) -> bool {
    match host_parts(raw) {
        Some((_, Some(address))) => address.is_loopback(),
        Some((host, None)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Loopback or a private address on this LAN. Public addresses are refused:
/// the engine is meant to sit beside the hub.
fn address_allowed(raw: &str) -> bool {
    match host_parts(raw) {
        Some((_, Some(IpAddr::V4(address)))) => {
            address.is_loopback() || address.is_private() || address.is_link_local()
        }
        Some((_, Some(IpAddr::V6(address)))) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
        Some((host, None)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Validate a staff-entered Strata address. Returns the normalized value.
pub fn validated_base_url(value: &str) -> Result<String, AppError> {
    let base = normalize_base(value);
    let parsed = reqwest::Url::parse(&base)
        .map_err(|_| AppError::BadRequest("The Strata address must be a valid URL.".into()))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::BadRequest(
            "The Strata address must start with http:// or https://.".into(),
        ));
    }
    if !address_allowed(&base) {
        return Err(AppError::BadRequest(
            "The Strata address must be this computer (127.0.0.1 or localhost) or a private \
             address on this local network."
                .into(),
        ));
    }
    Ok(base)
}

/// Strata's state, as the dashboard shows it.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    pub running: bool,
    /// The first model Strata reports, for a plain "Running (model)" line.
    pub model: Option<String>,
    pub models: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn keyed(
    state: &AppState,
    settings: &Settings,
    request: reqwest::RequestBuilder,
) -> reqwest::RequestBuilder {
    match settings.api_key(state) {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

fn model_names(value: &Value) -> Vec<String> {
    value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array))
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    row.get("id")
                        .and_then(Value::as_str)
                        .or_else(|| row.get("name").and_then(Value::as_str))
                        .map(str::to_string)
                })
                .filter(|name| !name.trim().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Probe `/health` and `/v1/models`. Never fails: a down engine is a status.
pub async fn probe(state: &AppState, settings: &Settings) -> Status {
    let client = &state.http;
    let health = tokio::time::timeout(
        Duration::from_secs(5),
        keyed(state, settings, client.get(health_url(&settings.base_url))).send(),
    )
    .await;
    match health {
        Ok(Ok(response)) if response.status().is_success() => {}
        Ok(Ok(response)) => {
            return Status {
                running: false,
                model: None,
                models: Vec::new(),
                error: Some(format!("Strata answered {}", response.status().as_u16())),
            };
        }
        Ok(Err(error)) => {
            return Status {
                running: false,
                model: None,
                models: Vec::new(),
                error: Some(format!("Strata is not reachable: {error}")),
            };
        }
        Err(_) => {
            return Status {
                running: false,
                model: None,
                models: Vec::new(),
                error: Some("Strata did not answer in time.".into()),
            };
        }
    }

    match tokio::time::timeout(
        Duration::from_secs(8),
        keyed(state, settings, client.get(models_url(&settings.base_url))).send(),
    )
    .await
    {
        Ok(Ok(response)) if response.status().is_success() => {
            let models = response
                .json::<Value>()
                .await
                .map(|value| model_names(&value))
                .unwrap_or_default();
            Status {
                running: true,
                model: models.first().cloned(),
                models,
                error: None,
            }
        }
        Ok(Ok(response)) => Status {
            running: false,
            model: None,
            models: Vec::new(),
            error: Some(format!(
                "Strata's model list answered {}",
                response.status().as_u16()
            )),
        },
        Ok(Err(error)) => Status {
            running: false,
            model: None,
            models: Vec::new(),
            error: Some(format!("Strata's model list is not reachable: {error}")),
        },
        Err(_) => Status {
            running: false,
            model: None,
            models: Vec::new(),
            error: Some("Strata's model list did not answer in time.".into()),
        },
    }
}

/// Ask Strata for its models and remember them for routing.
pub async fn refresh_models(state: &AppState, settings: &Settings) -> Status {
    let status = probe(state, settings).await;
    if status.running && !status.models.is_empty() {
        let _ = save_models(&state.pool, &status.models).await;
    }
    status
}

/// True when `model` is one Strata reported, so a chat for it belongs to Strata.
pub async fn is_strata_model(state: &AppState, model: &str) -> bool {
    if model.trim().is_empty() {
        return false;
    }
    let settings = load(&state.pool).await;
    settings.enabled && settings.models.iter().any(|known| known == model)
}

/// Build the request body Strata gets: its fields only, a thinking budget and
/// enough room for the visible answer.
pub fn request_body(request: &Value, model: Option<&str>, thinking_budget: i64) -> Value {
    let mut object = serde_json::Map::new();
    if let Some(source) = request.as_object() {
        for key in FIELDS {
            if let Some(value) = source.get(*key) {
                object.insert((*key).to_string(), value.clone());
            }
        }
    }
    if let Some(model) = model {
        object.insert("model".into(), Value::String(model.to_string()));
    }
    let budget = thinking_budget.max(0);
    object.insert("reasoning_budget_tokens".into(), json!(budget));
    let requested = object
        .get("max_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let needed = budget.saturating_add(ANSWER_ROOM_TOKENS);
    object.insert("max_tokens".into(), json!(requested.max(needed)));
    Value::Object(object)
}

/// What one complete (non-streaming) Strata answer produced.
pub struct Completed {
    pub body: Vec<u8>,
    pub model: Option<String>,
    pub request_id: Option<String>,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

/// Why Strata did not answer.
#[derive(Debug)]
pub enum EngineError {
    /// No new token for the stall timeout.
    Stalled(String),
    /// Connect error, 5xx, or a full queue.
    Down(String),
    /// A client error: the request itself was refused.
    Upstream(String),
}

impl EngineError {
    pub fn message(&self) -> &str {
        match self {
            EngineError::Stalled(message)
            | EngineError::Down(message)
            | EngineError::Upstream(message) => message,
        }
    }

    pub fn stalled(&self) -> bool {
        matches!(self, EngineError::Stalled(_))
    }
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.clamp(1, 30)))
        .unwrap_or(Duration::from_secs(2))
}

struct Opened {
    response: reqwest::Response,
    waited: bool,
}

/// Send one request, waiting out a full queue up to `queue_limit` times.
async fn open(state: &AppState, settings: &Settings, body: &Value) -> Result<Opened, EngineError> {
    let url = chat_url(&settings.base_url);
    let deadline = Instant::now() + settings.stall();
    let mut waited = false;
    let mut retries = 0i64;
    loop {
        let caller = keyed(
            state,
            settings,
            state
                .http
                .post(&url)
                .header(reqwest::header::CONTENT_TYPE, "application/json"),
        );
        let sent = tokio::time::timeout(settings.stall(), caller.json(body).send()).await;
        let response = match sent {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => {
                return Err(EngineError::Down(format!("Strata: {error}")));
            }
            Err(_) => {
                return Err(EngineError::Stalled(format!(
                    "Strata did not answer in {} seconds",
                    settings.stall_seconds
                )));
            }
        };
        if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            if retries >= settings.queue_limit.max(0) {
                return Err(EngineError::Down("Strata's queue is full".to_string()));
            }
            let wait = retry_after(response.headers());
            if Instant::now() + wait > deadline {
                return Err(EngineError::Down("Strata's queue is full".to_string()));
            }
            retries += 1;
            waited = true;
            drop(response);
            tokio::time::sleep(wait).await;
            continue;
        }
        return Ok(Opened { response, waited });
    }
}

pub struct Started {
    pub response: reqwest::Response,
    pub first_chunk: Option<Vec<u8>>,
    pub waited: bool,
}

/// Start a streaming answer. The first token must arrive within the stall
/// timeout, or the caller falls back to the next route.
pub async fn start_stream(
    state: &AppState,
    settings: &Settings,
    model: Option<&str>,
    request: &Value,
) -> Result<Started, EngineError> {
    let body = request_body(request, model, settings.thinking_budget);
    let Opened {
        mut response,
        waited,
    } = open(state, settings, &body).await?;
    let status = response.status();
    if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(EngineError::Down(format!(
            "Strata returned {}",
            status.as_u16()
        )));
    }
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(EngineError::Upstream(format!(
            "Strata returned {}: {text}",
            status.as_u16()
        )));
    }
    let first = tokio::time::timeout(settings.stall(), response.chunk()).await;
    match first {
        Ok(Ok(Some(chunk))) => Ok(Started {
            response,
            first_chunk: Some(chunk.to_vec()),
            waited,
        }),
        Ok(Ok(None)) => Ok(Started {
            response,
            first_chunk: None,
            waited,
        }),
        Ok(Err(error)) => Err(EngineError::Down(format!("Strata: {error}"))),
        Err(_) => Err(EngineError::Stalled(format!(
            "Strata sent no token for {} seconds",
            settings.stall_seconds
        ))),
    }
}

/// One complete answer, with thinking text removed.
pub async fn complete(
    state: &AppState,
    settings: &Settings,
    model: Option<&str>,
    request: &Value,
) -> Result<Completed, EngineError> {
    let body = request_body(request, model, settings.thinking_budget);
    let Opened { response, .. } = open(state, settings, &body).await?;
    let status = response.status();
    if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(EngineError::Down(format!(
            "Strata returned {}",
            status.as_u16()
        )));
    }
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(EngineError::Upstream(format!(
            "Strata returned {}: {text}",
            status.as_u16()
        )));
    }
    let bytes = match tokio::time::timeout(settings.stall(), response.bytes()).await {
        Ok(Ok(bytes)) => bytes.to_vec(),
        Ok(Err(error)) => return Err(EngineError::Down(format!("Strata: {error}"))),
        Err(_) => {
            return Err(EngineError::Stalled(format!(
                "Strata sent no complete answer for {} seconds",
                settings.stall_seconds
            )))
        }
    };
    let is_stream = request
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let body = if is_stream {
        filter_sse_body(&bytes)
    } else {
        clean_json_body(&bytes)
    };
    let (model, request_id, tokens_in, tokens_out) = facts(&body, is_stream);
    Ok(Completed {
        body,
        model,
        request_id,
        tokens_in,
        tokens_out,
    })
}

fn facts(body: &[u8], stream: bool) -> (Option<String>, Option<String>, i64, i64) {
    let mut model = None;
    let mut request_id = None;
    let mut tokens_in = 0;
    let mut tokens_out = 0;
    let mut take = |chunk: &Value| {
        if let Some(id) = chunk.get("id").and_then(Value::as_str) {
            if !id.is_empty() {
                request_id = Some(id.to_string());
            }
        }
        if let Some(name) = chunk.get("model").and_then(Value::as_str) {
            if !name.is_empty() {
                model = Some(name.to_string());
            }
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| !usage.is_null()) {
            tokens_in = usage
                .get("prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(tokens_in);
            tokens_out = usage
                .get("completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(tokens_out);
        }
    };
    if stream {
        for line in String::from_utf8_lossy(body).lines() {
            let Some(rest) = line.strip_prefix("data:") else {
                continue;
            };
            let rest = rest.trim_start();
            if rest.is_empty() || rest == "[DONE]" {
                continue;
            }
            if let Ok(chunk) = serde_json::from_str::<Value>(rest) {
                take(&chunk);
            }
        }
    } else if let Ok(value) = serde_json::from_slice::<Value>(body) {
        take(&value);
    }
    (model, request_id, tokens_in, tokens_out)
}

/// Removes ` thinking...</think>` text, even when the tags are split across
/// streamed chunks.
#[derive(Default)]
pub struct ThinkingFilter {
    in_think: bool,
    pending: String,
}

/// How many trailing bytes could be the start of `tag` and must be held back.
fn hold_back(pending: &str, tag: &str) -> usize {
    for (index, _) in pending.char_indices().rev() {
        let suffix = &pending[index..];
        if suffix.len() < tag.len() && tag.starts_with(suffix) {
            return pending.len() - index;
        }
    }
    0
}

impl ThinkingFilter {
    pub fn push(&mut self, piece: &str) -> String {
        self.pending.push_str(piece);
        let mut out = String::new();
        loop {
            if self.in_think {
                if let Some(at) = self.pending.find(CLOSE_TAG) {
                    self.pending.drain(..at + CLOSE_TAG.len());
                    self.in_think = false;
                    continue;
                }
                let hold = hold_back(&self.pending, CLOSE_TAG);
                let cut = self.pending.len() - hold;
                self.pending.drain(..cut);
                return out;
            }
            if let Some(at) = self.pending.find(OPEN_TAG) {
                out.push_str(&self.pending[..at]);
                self.pending.drain(..at + OPEN_TAG.len());
                self.in_think = true;
                continue;
            }
            let hold = hold_back(&self.pending, OPEN_TAG);
            let cut = self.pending.len() - hold;
            out.push_str(&self.pending[..cut]);
            self.pending.drain(..cut);
            return out;
        }
    }

    pub fn finish(&mut self) -> String {
        self.in_think = false;
        std::mem::take(&mut self.pending)
    }
}

fn clean_content(filter: &mut ThinkingFilter, value: &str) -> String {
    let mut cleaned = filter.push(value);
    cleaned.push_str(&filter.finish());
    cleaned
}

fn clean_json_body(body: &[u8]) -> Vec<u8> {
    let Ok(mut value) = serde_json::from_slice::<Value>(body) else {
        return body.to_vec();
    };
    if let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices {
            if let Some(message) = choice.get_mut("message").and_then(Value::as_object_mut) {
                message.remove("reasoning_content");
                message.remove("reasoning");
                if let Some(text) = message.get("content").and_then(Value::as_str) {
                    let mut filter = ThinkingFilter::default();
                    let cleaned = clean_content(&mut filter, text);
                    message.insert("content".into(), Value::String(cleaned));
                }
            }
        }
    }
    serde_json::to_vec(&value).unwrap_or_else(|_| body.to_vec())
}

/// Rewrite one SSE event, dropping reasoning fields and thinking text. Returns
/// an empty vector for an event that carried no `data:` line.
fn clean_event(event: &[u8], filter: &mut ThinkingFilter) -> Vec<u8> {
    let text = String::from_utf8_lossy(event);
    let mut out = String::new();
    let mut had_data = false;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        had_data = true;
        let rest = rest.trim_start();
        if rest == "[DONE]" {
            out.push_str("data: [DONE]\n");
            continue;
        }
        match serde_json::from_str::<Value>(rest) {
            Ok(mut chunk) => {
                if let Some(choices) = chunk.get_mut("choices").and_then(Value::as_array_mut) {
                    for choice in choices {
                        if let Some(delta) = choice.get_mut("delta").and_then(Value::as_object_mut)
                        {
                            delta.remove("reasoning_content");
                            delta.remove("reasoning");
                            if let Some(content) = delta.get("content").and_then(Value::as_str) {
                                let cleaned = filter.push(content);
                                if cleaned.is_empty() {
                                    delta.remove("content");
                                } else {
                                    delta.insert("content".into(), Value::String(cleaned));
                                }
                            }
                        }
                    }
                }
                out.push_str("data: ");
                out.push_str(&chunk.to_string());
                out.push('\n');
            }
            Err(_) => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    if !had_data {
        return Vec::new();
    }
    out.push('\n');
    out.into_bytes()
}

/// Filter a complete SSE body.
pub fn filter_sse_body(body: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(body);
    let mut filter = ThinkingFilter::default();
    let mut out = Vec::new();
    for event in text.split("\n\n") {
        if event.trim().is_empty() {
            continue;
        }
        out.extend(clean_event(event.as_bytes(), &mut filter));
    }
    let tail = filter.finish();
    if !tail.is_empty() {
        let chunk = json!({ "choices": [{ "index": 0, "delta": { "content": tail } }] });
        out.extend(format!("data: {chunk}\n\n").into_bytes());
    }
    out
}

/// Incremental SSE filter for the live chat page: feed raw bytes, get filtered
/// bytes ready to send to the member.
#[derive(Default)]
pub struct LiveFilter {
    buffer: Vec<u8>,
    filter: ThinkingFilter,
}

impl LiveFilter {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(offset) = find(&self.buffer[start..], b"\n\n") {
            let end = start + offset;
            out.extend(clean_event(&self.buffer[start..end], &mut self.filter));
            start = end + 2;
        }
        if start > 0 {
            self.buffer.drain(..start);
        }
        out
    }

    pub fn finish(&mut self) -> Vec<u8> {
        if self.buffer.is_empty() {
            return Vec::new();
        }
        let rest = std::mem::take(&mut self.buffer);
        clean_event(&rest, &mut self.filter)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The plain line a member sees when Strata stalls or is down.
pub const FALLBACK_NOTICE: &str = "That took too long; another computer is answering.";
/// The plain line a member sees while waiting for Strata's one free slot.
pub const WAITING_NOTICE: &str = "Waiting for a free AI slot...";

// ---------------------------------------------------------------------------
// Staff routes
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct SettingsResponse {
    pub enabled: bool,
    pub base_url: String,
    pub key_set: bool,
    pub key_last4: Option<String>,
    pub reasoning_budget_tokens: i64,
    pub stall_timeout_seconds: i64,
    pub queue_limit: i64,
    pub status: Status,
}

/// `GET /admin/settings/strata` (staff): the settings and the live state.
/// Never returns the key.
pub async fn get_settings(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<SettingsResponse>, AppError> {
    let settings = load(&state.pool).await;
    let status = if settings.enabled {
        probe(&state, &settings).await
    } else {
        Status::default()
    };
    Ok(Json(SettingsResponse {
        enabled: settings.enabled,
        base_url: settings.base_url.clone(),
        key_set: settings.has_key(),
        key_last4: settings.key_last4.clone(),
        reasoning_budget_tokens: settings.thinking_budget,
        stall_timeout_seconds: settings.stall_seconds,
        queue_limit: settings.queue_limit,
        status,
    }))
}

#[derive(Debug, Deserialize)]
pub struct SettingsUpdate {
    pub enabled: bool,
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_key: bool,
    pub reasoning_budget_tokens: i64,
    pub stall_timeout_seconds: i64,
    pub queue_limit: i64,
}

fn last4(value: &str) -> String {
    value
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

/// `PUT /admin/settings/strata` (admin).
pub async fn put_settings(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<SettingsUpdate>,
) -> Result<Json<SettingsResponse>, AppError> {
    crate::accounts::require_admin(&state.pool, &staff).await?;

    let base_url = validated_base_url(&body.base_url)?;
    if !(0..=16_384).contains(&body.reasoning_budget_tokens) {
        return Err(AppError::BadRequest(
            "The thinking budget must be between 0 and 16384 tokens.".into(),
        ));
    }
    if !(5..=900).contains(&body.stall_timeout_seconds) {
        return Err(AppError::BadRequest(
            "The stall timeout must be between 5 and 900 seconds.".into(),
        ));
    }
    if !(0..=32).contains(&body.queue_limit) {
        return Err(AppError::BadRequest(
            "The waiting-chat limit must be between 0 and 32.".into(),
        ));
    }

    let current = load(&state.pool).await;
    let (ciphertext, nonce, key_last4) = if body.clear_key {
        (None, None, None)
    } else {
        match body
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            Some(key) => {
                let (ciphertext, nonce) = state.crypto.encrypt(key.as_bytes())?;
                (Some(ciphertext), Some(nonce), Some(last4(key)))
            }
            None => (
                current.key_ciphertext.clone(),
                current.key_nonce.clone(),
                current.key_last4.clone(),
            ),
        }
    };

    sqlx::query(
        "UPDATE org_settings SET strata_enabled = $1, strata_base_url = $2, \
             strata_key_ciphertext = $3, strata_key_nonce = $4, strata_key_last4 = $5, \
             strata_reasoning_budget_tokens = $6, strata_stall_timeout_seconds = $7, \
             strata_queue_limit = $8, updated_at = now() WHERE id",
    )
    .bind(body.enabled)
    .bind(&base_url)
    .bind(&ciphertext)
    .bind(&nonce)
    .bind(&key_last4)
    .bind(body.reasoning_budget_tokens)
    .bind(body.stall_timeout_seconds)
    .bind(body.queue_limit)
    .execute(&state.pool)
    .await?;

    let mut settings = load(&state.pool).await;
    let status = if settings.enabled {
        let status = refresh_models(&state, &settings).await;
        if status.running && !status.models.is_empty() {
            settings.models = status.models.clone();
        }
        status
    } else {
        Status::default()
    };

    Ok(Json(SettingsResponse {
        enabled: settings.enabled,
        base_url: settings.base_url.clone(),
        key_set: settings.has_key(),
        key_last4: settings.key_last4.clone(),
        reasoning_budget_tokens: settings.thinking_budget,
        stall_timeout_seconds: settings.stall_seconds,
        queue_limit: settings.queue_limit,
        status,
    }))
}

/// `POST /admin/settings/strata/check` (staff): look again, right now.
pub async fn check(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Status>, AppError> {
    let settings = load(&state.pool).await;
    let status = refresh_models(&state, &settings).await;
    Ok(Json(status))
}
