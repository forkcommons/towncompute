//! The service's own chat router (redesign step R1).
//!
//! Providers: the bundled local engine (kind `lucid`) first, then the enabled
//! backup providers in priority order. For each request the router strips
//! fields the target does not accept, forwards it, and on a connect error, a
//! timeout or a 5xx tries the next provider. Local-only mode never falls back.
//! The router records which provider served, the four receipt headers, the
//! token counts and a priced cost.

use std::time::{Duration, Instant};

use axum::http::{HeaderMap, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{overflow, AppState};

/// Fields each provider kind accepts. Anything else is stripped before the
/// request is forwarded.
const LUCID_FIELDS: &[&str] = &[
    "model",
    "messages",
    "stream",
    "stream_options",
    "store",
    "max_tokens",
    "max_completion_tokens",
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

const OLLAMA_FIELDS: &[&str] = &[
    "model",
    "messages",
    "stream",
    "stream_options",
    "max_tokens",
    "temperature",
    "top_p",
    "seed",
    "stop",
    "tools",
    "tool_choice",
    "presence_penalty",
    "frequency_penalty",
    "n",
    "user",
];

const OPENAI_FIELDS: &[&str] = &[
    "model",
    "messages",
    "stream",
    "stream_options",
    "max_tokens",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "stop",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "seed",
    "presence_penalty",
    "frequency_penalty",
    "n",
    "user",
];

/// One provider the router may use for a request.
#[derive(Clone)]
pub struct Provider {
    /// `lucid` for the local engine, else the overflow row's kind.
    pub kind: String,
    pub label: String,
    pub base_url: String,
    /// The model to send. `None` keeps the request's own model (LUCID).
    pub model: Option<String>,
    pub api_version: Option<String>,
    pub api_key: Option<String>,
    pub provider_id: Option<Uuid>,
    pub monthly_budget_cents: Option<i64>,
}

impl Provider {
    fn is_lucid(&self) -> bool {
        self.kind == "lucid"
    }
}

/// What the router produced for one successful request.
#[derive(Debug)]
pub struct Routed {
    pub status: StatusCode,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    pub served_by: String,
    pub provider_id: Option<Uuid>,
    pub provider_kind: String,
    pub model: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost_cents: f64,
    pub routed_via: Option<String>,
    pub trust_label: Option<String>,
    pub receipt_verified: Option<String>,
    pub phase_receipt: Option<String>,
    pub request_id: String,
}

#[derive(Debug)]
pub enum RouteFailure {
    /// No provider answered (connect error, timeout or 5xx everywhere).
    Unreachable,
    /// A provider answered with a client error. The text is for the log only.
    UpstreamError { status: u16, body: String },
    /// No provider is configured at all.
    NoProvider,
}

/// Build the provider list in fallback order.
pub async fn build_providers(state: &AppState, local_only: bool) -> Vec<Provider> {
    let lucid_base =
        sqlx::query_scalar::<_, String>("SELECT lucid_base_url FROM org_settings WHERE id")
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(|| state.lucid_base_url.clone());

    let mut providers = vec![Provider {
        kind: "lucid".into(),
        label: "Local engine".into(),
        base_url: lucid_base,
        model: None,
        api_version: None,
        api_key: None,
        provider_id: None,
        monthly_budget_cents: None,
    }];

    if local_only {
        return providers;
    }

    for row in overflow::enabled_providers(&state.pool)
        .await
        .unwrap_or_default()
    {
        providers.push(Provider {
            kind: row.kind.clone(),
            label: row.label.clone(),
            base_url: row.base_url.clone(),
            model: Some(row.model.clone()),
            api_version: row.api_version.clone(),
            api_key: overflow::decrypt_key(state, &row),
            provider_id: Some(row.id),
            monthly_budget_cents: row.monthly_budget_cents,
        });
    }
    providers
}

fn allowed_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "lucid" => LUCID_FIELDS,
        "ollama" => OLLAMA_FIELDS,
        _ => OPENAI_FIELDS,
    }
}

/// Strip fields the target does not accept and set the provider's model.
fn prepare_body(request: &Value, provider: &Provider) -> Value {
    let allowed = allowed_fields(&provider.kind);
    let mut object = serde_json::Map::new();
    if let Some(source) = request.as_object() {
        for key in allowed {
            if let Some(value) = source.get(*key) {
                object.insert((*key).to_string(), value.clone());
            }
        }
    }
    let model = provider.model.clone().or_else(|| {
        request
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    if let Some(model) = model {
        object.insert("model".into(), Value::String(model));
    }
    Value::Object(object)
}

fn chat_url(provider: &Provider) -> String {
    let base = provider.base_url.trim_end_matches('/');
    if provider.kind == "azure_openai" {
        let model = provider.model.as_deref().unwrap_or_default();
        let version = provider.api_version.as_deref().unwrap_or_default();
        format!("{base}/openai/deployments/{model}/chat/completions?api-version={version}")
    } else {
        format!("{base}/chat/completions")
    }
}

fn models_url(provider: &Provider) -> String {
    let base = provider.base_url.trim_end_matches('/');
    format!("{base}/models")
}

/// How long a request may wait for a busy local engine before the member sees
/// "the AI is busy".
const BUSY_WAIT_TOTAL: Duration = Duration::from_secs(30);

/// LUCID answers 503 with `Retry-After` when its queue is full. Read the wait
/// in seconds; anything missing or odd means the documented 5 seconds.
fn retry_after(headers: &HeaderMap) -> Duration {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|seconds| Duration::from_secs(seconds.clamp(1, 30)))
        .unwrap_or(Duration::from_secs(5))
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

struct ResponseFacts {
    request_id: Option<String>,
    model: Option<String>,
    tokens_in: i64,
    tokens_out: i64,
}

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

/// Read facts from an SSE stream. When `drop_usage_chunk` is set, the final
/// usage-only chunk is removed from the returned body.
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

/// The price for one provider kind and model, falling back to the kind's `*`
/// row and then the global `*` row. Values are credits per 1,000 tokens.
async fn price(pool: &PgPool, kind: &str, model: &str) -> (f64, f64) {
    for (k, m) in [(kind, model), (kind, "*"), ("*", "*")] {
        let row: Option<(f64, f64)> = sqlx::query_as(
            "SELECT input_per_1k::float8, output_per_1k::float8 FROM prices \
             WHERE provider_kind = $1 AND model = $2",
        )
        .bind(k)
        .bind(m)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
        if let Some(row) = row {
            return row;
        }
    }
    (0.0, 0.0)
}

/// This calendar month's spend on one provider, in credits.
async fn provider_month_spend(pool: &PgPool, provider_id: Uuid) -> f64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(spend_cents), 0)::float8 FROM usage_receipts \
         WHERE provider_id = $1 AND created_at >= date_trunc('month', now())",
    )
    .bind(provider_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0.0)
}

/// Record a routing event for staff. A failure here is logged, never fatal.
async fn log_event(pool: &PgPool, provider_id: Option<Uuid>, kind: &str, detail: &str) {
    if let Err(error) =
        sqlx::query("INSERT INTO router_events (provider_id, kind, detail) VALUES ($1, $2, $3)")
            .bind(provider_id)
            .bind(kind)
            .bind(detail)
            .execute(pool)
            .await
    {
        tracing::warn!(%error, "failed to write router event");
    }
}

/// Forward one chat request through the provider chain.
pub async fn chat(
    state: &AppState,
    request: Value,
    local_only: bool,
) -> Result<Routed, RouteFailure> {
    let providers = build_providers(state, local_only).await;
    if providers.is_empty() {
        return Err(RouteFailure::NoProvider);
    }

    let mut request = request;
    // A request without a model uses the organization's member model, then the
    // environment default.
    let missing_model = request
        .get("model")
        .and_then(Value::as_str)
        .map(|model| model.trim().is_empty())
        .unwrap_or(true);
    if missing_model {
        if let Some(model) = crate::lucid_admin::member_model(&state.pool).await {
            if let Some(object) = request.as_object_mut() {
                object.insert("model".into(), json!(model));
            }
        }
    }
    let request_model = request
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let is_stream = request
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let caller_asked_usage = request
        .get("stream_options")
        .and_then(|options| options.get("include_usage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(object) = request.as_object_mut() {
        if is_stream && !caller_asked_usage {
            object.insert("stream_options".into(), json!({ "include_usage": true }));
        }
    }

    let client = state.http.clone();
    let mut last_error: Option<String> = None;

    for provider in providers {
        if let (Some(cap), Some(id)) = (provider.monthly_budget_cents, provider.provider_id) {
            let spent = provider_month_spend(&state.pool, id).await;
            if spent >= cap as f64 {
                log_event(
                    &state.pool,
                    Some(id),
                    "budget_refused",
                    &format!("{} reached its monthly budget", provider.label),
                )
                .await;
                last_error = Some(format!("{} reached its budget", provider.label));
                continue;
            }
        }

        let body = prepare_body(&request, &provider);
        let deadline = Instant::now() + BUSY_WAIT_TOTAL;
        let response = loop {
            let mut caller = client
                .post(chat_url(&provider))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .timeout(Duration::from_secs(120));
            if let Some(key) = provider.api_key.as_deref() {
                caller = if provider.kind == "azure_openai" {
                    caller.header("api-key", key)
                } else {
                    caller.bearer_auth(key)
                };
            }
            if local_only {
                caller = caller.header(crate::local_only::HEADER, "1");
            }
            match caller.json(&body).send().await {
                Ok(response) if response.status() == StatusCode::SERVICE_UNAVAILABLE => {
                    let wait = retry_after(response.headers());
                    if Instant::now() + wait <= deadline {
                        tracing::info!(
                            provider = %provider.label,
                            wait_secs = wait.as_secs(),
                            "provider is busy; waiting for a free slot"
                        );
                        drop(response);
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    break Ok(response);
                }
                other => break other,
            }
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                let detail = format!("{}: {error}", provider.label);
                tracing::warn!(%detail, "provider request failed; trying next");
                log_event(&state.pool, provider.provider_id, "provider_error", &detail).await;
                last_error = Some(detail);
                continue;
            }
        };

        let status = response.status();
        if status.is_server_error() {
            let detail = format!("{} returned {}", provider.label, status.as_u16());
            tracing::warn!(%detail, "provider 5xx; trying next");
            log_event(&state.pool, provider.provider_id, "provider_error", &detail).await;
            last_error = Some(detail);
            continue;
        }
        if !status.is_success() && status != StatusCode::TOO_MANY_REQUESTS {
            let text = response.text().await.unwrap_or_default();
            return Err(RouteFailure::UpstreamError {
                status: status.as_u16(),
                body: text,
            });
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            let detail = format!("{} is rate limited", provider.label);
            log_event(&state.pool, provider.provider_id, "provider_error", &detail).await;
            last_error = Some(detail);
            continue;
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let upstream_headers = response.headers().clone();
        let raw = match response.bytes().await {
            Ok(bytes) => bytes.to_vec(),
            Err(error) => {
                let detail = format!("{}: reading body failed: {error}", provider.label);
                tracing::warn!(%detail, "provider body read failed; trying next");
                log_event(&state.pool, provider.provider_id, "provider_error", &detail).await;
                last_error = Some(detail);
                continue;
            }
        };

        let (client_body, facts) = if is_stream {
            facts_from_stream(&raw, !caller_asked_usage)
        } else {
            let facts = facts_from_json(&raw);
            (raw, facts)
        };

        let model = facts
            .model
            .clone()
            .or(provider.model.clone())
            .or(request_model.clone())
            .unwrap_or_else(|| "unknown".into());
        let (in_price, out_price) = price(&state.pool, &provider.kind, &model).await;
        let cost_cents = (facts.tokens_in as f64 / 1000.0) * in_price
            + (facts.tokens_out as f64 / 1000.0) * out_price;

        let routed_via = header_value(&upstream_headers, "x-lucid-routed-via")
            .or_else(|| local_only.then(|| "local".to_string()));
        let served_by = if provider.is_lucid() {
            "lucid".to_string()
        } else {
            provider.label.clone()
        };

        return Ok(Routed {
            status,
            content_type,
            body: client_body,
            served_by,
            provider_id: provider.provider_id,
            provider_kind: provider.kind.clone(),
            model,
            tokens_in: facts.tokens_in,
            tokens_out: facts.tokens_out,
            cost_cents,
            routed_via,
            trust_label: header_value(&upstream_headers, "x-lucid-trust-label"),
            receipt_verified: header_value(&upstream_headers, "x-lucid-receipt-verified"),
            phase_receipt: header_value(&upstream_headers, "x-phase-receipt"),
            request_id: facts
                .request_id
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
        });
    }

    let _ = last_error;
    Err(RouteFailure::Unreachable)
}

/// A started streaming answer: the upstream response and the provider facts
/// known before the first byte. The fallback rule still applies until the
/// upstream answers; after that the stream is passed through.
pub struct StreamStart {
    pub response: reqwest::Response,
    pub served_by: String,
    pub provider_kind: String,
    pub provider_id: Option<Uuid>,
    pub model: String,
    pub routed_via: Option<String>,
    pub trust_label: Option<String>,
    pub receipt_verified: Option<String>,
    pub phase_receipt: Option<String>,
}

/// Start one streaming chat request through the provider chain. Used by the
/// chat page so the member sees tokens as they arrive. Receipt fields and
/// token counts are read by the caller from the accumulated stream.
pub async fn chat_stream(
    state: &AppState,
    request: Value,
    local_only: bool,
) -> Result<StreamStart, RouteFailure> {
    let providers = build_providers(state, local_only).await;
    if providers.is_empty() {
        return Err(RouteFailure::NoProvider);
    }
    let request_model = request
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);

    for provider in providers {
        if let (Some(cap), Some(id)) = (provider.monthly_budget_cents, provider.provider_id) {
            if provider_month_spend(&state.pool, id).await >= cap as f64 {
                log_event(
                    &state.pool,
                    Some(id),
                    "budget_refused",
                    &format!("{} reached its monthly budget", provider.label),
                )
                .await;
                continue;
            }
        }

        let body = prepare_body(&request, &provider);
        let deadline = Instant::now() + BUSY_WAIT_TOTAL;
        let response = loop {
            let mut caller = state
                .http
                .post(chat_url(&provider))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .timeout(Duration::from_secs(120));
            if let Some(key) = provider.api_key.as_deref() {
                caller = if provider.kind == "azure_openai" {
                    caller.header("api-key", key)
                } else {
                    caller.bearer_auth(key)
                };
            }
            if local_only {
                caller = caller.header(crate::local_only::HEADER, "1");
            }
            match caller.json(&body).send().await {
                Ok(response) if response.status() == StatusCode::SERVICE_UNAVAILABLE => {
                    let wait = retry_after(response.headers());
                    if Instant::now() + wait <= deadline {
                        tracing::info!(
                            provider = %provider.label,
                            wait_secs = wait.as_secs(),
                            "provider is busy; waiting for a free slot"
                        );
                        drop(response);
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    break Ok(response);
                }
                other => break other,
            }
        };
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                let detail = format!("{}: {error}", provider.label);
                tracing::warn!(%detail, "provider request failed; trying next");
                log_event(&state.pool, provider.provider_id, "provider_error", &detail).await;
                continue;
            }
        };

        let status = response.status();
        if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
            let detail = format!("{} returned {}", provider.label, status.as_u16());
            tracing::warn!(%detail, "provider failed; trying next");
            log_event(&state.pool, provider.provider_id, "provider_error", &detail).await;
            continue;
        }
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(RouteFailure::UpstreamError {
                status: status.as_u16(),
                body: text,
            });
        }

        let headers = response.headers().clone();
        return Ok(StreamStart {
            served_by: if provider.is_lucid() {
                "lucid".to_string()
            } else {
                provider.label.clone()
            },
            provider_kind: provider.kind.clone(),
            provider_id: provider.provider_id,
            model: provider
                .model
                .clone()
                .or(request_model.clone())
                .unwrap_or_else(|| "unknown".into()),
            routed_via: header_value(&headers, "x-lucid-routed-via")
                .or_else(|| local_only.then(|| "local".to_string())),
            trust_label: header_value(&headers, "x-lucid-trust-label"),
            receipt_verified: header_value(&headers, "x-lucid-receipt-verified"),
            phase_receipt: header_value(&headers, "x-phase-receipt"),
            response,
        });
    }

    Err(RouteFailure::Unreachable)
}

/// The price for one provider kind and model, in credits per 1,000 tokens.
pub(crate) async fn price_for(pool: &PgPool, kind: &str, model: &str) -> (f64, f64) {
    price(pool, kind, model).await
}

/// Facts read from a complete OpenAI SSE body: the joined assistant text, the
/// request id, the model and token counts.
pub struct StreamFacts {
    pub text: String,
    pub request_id: Option<String>,
    pub model: Option<String>,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

/// Parse a complete OpenAI SSE body (all `data:` events joined).
pub fn read_stream_facts(body: &[u8]) -> StreamFacts {
    let text_all = String::from_utf8_lossy(body);
    let mut text = String::new();
    let mut facts = StreamFacts {
        text: String::new(),
        request_id: None,
        model: None,
        tokens_in: 0,
        tokens_out: 0,
    };
    for line in text_all.lines() {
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
        if let Some(choice) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
        {
            if let Some(piece) = choice
                .get("delta")
                .and_then(|delta| delta.get("content"))
                .and_then(Value::as_str)
            {
                text.push_str(piece);
            }
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| !usage.is_null()) {
            facts.tokens_in = usage
                .get("prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(facts.tokens_in);
            facts.tokens_out = usage
                .get("completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(facts.tokens_out);
        }
    }
    facts.text = text;
    facts
}

/// Fetch the local engine's model list (for `GET /v1/models`). Falls back to
/// the configured default model when the engine cannot be reached.
pub async fn models(state: &AppState) -> Value {
    let lucid = Provider {
        kind: "lucid".into(),
        label: "Local engine".into(),
        base_url: state.lucid_base_url.clone(),
        model: None,
        api_version: None,
        api_key: None,
        provider_id: None,
        monthly_budget_cents: None,
    };
    match state
        .http
        .get(models_url(&lucid))
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response
            .json::<Value>()
            .await
            .unwrap_or_else(|_| default_models(state)),
        _ => default_models(state),
    }
}

fn default_models(state: &AppState) -> Value {
    json!({
        "object": "list",
        "data": [{ "id": state.default_model, "object": "model", "owned_by": "lucid" }]
    })
}
