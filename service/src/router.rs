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

use crate::{overflow, strata, AppState};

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
    /// The Strata settings, when this provider is Strata.
    pub strata: Option<strata::Settings>,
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
    pub lucid_route: Option<String>,
    pub lucid_verification: Option<String>,
    pub lucid_route_explanation: Option<String>,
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

/// True when the LUCID provider may be used. Outside local-only mode any
/// configured address is fine; in local-only mode only a loopback address is.
pub(crate) fn lucid_allowed(local_only: bool, base_url: &str) -> bool {
    !local_only || strata::is_loopback_url(base_url)
}

/// How a Strata answer travelled: an address that is not loopback is another
/// computer.
fn strata_route(settings: &strata::Settings) -> String {
    let route = if settings.is_loopback() {
        "local"
    } else {
        "peer"
    };
    route.into()
}

/// Build the provider list in fallback order.
///
/// A chat for a model Strata reported goes to Strata first, then to the
/// organization's LUCID model. Local-only mode keeps Strata only when its
/// address is loopback.
pub async fn build_providers(
    state: &AppState,
    local_only: bool,
    request_model: Option<&str>,
) -> Vec<Provider> {
    let strata_settings = strata::load(&state.pool).await;
    let use_strata = request_model
        .map(|model| {
            strata_settings.enabled
                && strata_settings.models.iter().any(|known| known == model)
                && (!local_only || strata_settings.is_loopback())
        })
        .unwrap_or(false);

    let mut providers = Vec::new();
    if use_strata {
        providers.push(Provider {
            kind: "strata".into(),
            label: "Strata".into(),
            base_url: strata_settings.base_url.clone(),
            model: request_model.map(str::to_string),
            api_version: None,
            api_key: strata_settings.api_key(state),
            provider_id: None,
            monthly_budget_cents: None,
            strata: Some(strata_settings.clone()),
        });
    }

    let lucid_base =
        sqlx::query_scalar::<_, String>("SELECT lucid_base_url FROM org_settings WHERE id")
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(|| state.lucid_base_url.clone());

    // When the request was for a big Strata model, LUCID answers with the
    // organization's own model instead.
    let lucid_model = if use_strata {
        let member = crate::lucid_admin::member_model(&state.pool).await;
        let member =
            member.filter(|model| !strata_settings.models.iter().any(|known| known == model));
        Some(member.unwrap_or_else(|| state.default_model.clone()))
    } else {
        None
    };

    // Local-only mode may only reach a LUCID that runs on this computer. A
    // remote address is not used at all, so the request falls through to the
    // existing "no provider" answer instead of leaving the machine.
    if lucid_allowed(local_only, &lucid_base) {
        providers.push(Provider {
            kind: "lucid".into(),
            label: "Local engine".into(),
            base_url: lucid_base,
            model: lucid_model,
            api_version: None,
            api_key: None,
            provider_id: None,
            monthly_budget_cents: None,
            strata: None,
        });
    } else {
        tracing::warn!(
            url = %lucid_base,
            "local-only mode: the LUCID address is not loopback; not using it"
        );
    }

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
            strata: None,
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

/// Ollama clients ask for no reasoning text with `think: false` (or its older
/// string form `"false"`). `think: true` and anything else keep reasoning.
fn caller_wants_no_thinking(request: &Value) -> bool {
    match request.get("think") {
        Some(Value::Bool(think)) => !*think,
        Some(Value::String(think)) => think.eq_ignore_ascii_case("false"),
        _ => false,
    }
}

/// Remove reasoning fields and ` thinking...</think>` text from a complete
/// (non-streamed) answer. Same rules as the Strata filter.
fn strip_reasoning_json(body: &[u8]) -> Vec<u8> {
    let Ok(mut value) = serde_json::from_slice::<Value>(body) else {
        return body.to_vec();
    };
    if let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices {
            if let Some(message) = choice.get_mut("message").and_then(Value::as_object_mut) {
                message.remove("reasoning_content");
                message.remove("reasoning");
                if let Some(text) = message.get("content").and_then(Value::as_str) {
                    let mut filter = strata::ThinkingFilter::default();
                    let mut cleaned = filter.push(text);
                    cleaned.push_str(&filter.finish());
                    message.insert("content".into(), Value::String(cleaned));
                }
            }
        }
    }
    serde_json::to_vec(&value).unwrap_or_else(|_| body.to_vec())
}

/// Strip fields the target does not accept and set the provider's model.
///
/// Ollama-only fields (`think`, `keep_alive`, `options.num_ctx`) never reach a
/// provider: `think` is handled by [`caller_wants_no_thinking`], and LUCID
/// manages model loading and context size itself, so the other two are accepted
/// and dropped rather than rejected.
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
/// "the AI is busy". 90 seconds covers a burst of 24 member chats on a model
/// with 8 slots: three rounds, and a cold model takes about 40 s per round, so
/// the last group waits roughly 80 s before its own answer starts.
const BUSY_WAIT_TOTAL: Duration = Duration::from_secs(90);

/// How long a provider may send no bytes before the request fails. It counts
/// idle time only, so an answer that keeps streaming is never cut no matter
/// how long it takes; only a stalled one is.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Hard ceiling for one provider request, so a runaway answer still ends.
const REQUEST_CEILING: Duration = Duration::from_secs(15 * 60);

/// Time allowed to open the connection to a provider.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The client used to forward chat requests. A dedicated client rather than
/// `state.http` because these limits belong to the chat path: 10 s to connect,
/// and (for a complete answer) 120 s without a byte. The streaming client has
/// no read timeout: the stream's own stall setting is its idle limit, and the
/// per-request [`REQUEST_CEILING`] ends a runaway answer.
fn chat_client(streaming: bool) -> reqwest::Client {
    use std::sync::OnceLock;
    static COMPLETE: OnceLock<reqwest::Client> = OnceLock::new();
    static STREAM: OnceLock<reqwest::Client> = OnceLock::new();
    if streaming {
        STREAM
            .get_or_init(|| {
                reqwest::Client::builder()
                    .connect_timeout(CONNECT_TIMEOUT)
                    .build()
                    .expect("build streaming chat client")
            })
            .clone()
    } else {
        COMPLETE
            .get_or_init(|| {
                reqwest::Client::builder()
                    .connect_timeout(CONNECT_TIMEOUT)
                    .read_timeout(IDLE_TIMEOUT)
                    .build()
                    .expect("build chat client")
            })
            .clone()
    }
}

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

/// The route explanation LUCID sends with an answer, capped before it is
/// stored so one oversized header cannot fill a receipt row.
fn route_explanation(headers: &HeaderMap) -> Option<String> {
    header_value(headers, "x-lucid-route-explanation")
        .map(|value| value.chars().take(500).collect())
}

/// A value LUCID reports at the end of the answer wins over the value it
/// reported in the stream's start headers; the header is the fallback.
pub(crate) fn final_or_header(
    final_value: Option<String>,
    header: Option<String>,
) -> Option<String> {
    final_value.or(header)
}

/// True when a verification error frame fails the answer. Only LUCID sets the
/// rule; a backup provider's `error` chunk keeps today's behavior.
pub(crate) fn answer_failed_by_lucid(is_lucid: bool, lucid_error: bool) -> bool {
    is_lucid && lucid_error
}

/// A JSON value that may be a string or a boolean, as text.
fn json_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Facts read from one SSE chunk, shared by both parsers.
#[derive(Default)]
struct ChunkFields {
    request_id: Option<String>,
    model: Option<String>,
    tokens_in: i64,
    tokens_out: i64,
    text: String,
    receipt_verified: Option<String>,
    trust_label: Option<String>,
    verification: Option<String>,
    lucid_error: bool,
}

impl ChunkFields {
    fn read(&mut self, chunk: &Value) {
        if let Some(id) = chunk.get("id").and_then(Value::as_str) {
            if !id.is_empty() {
                self.request_id = Some(id.to_string());
            }
        }
        if let Some(model) = chunk.get("model").and_then(Value::as_str) {
            if !model.is_empty() {
                self.model = Some(model.to_string());
            }
        }
        if let Some(piece) = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("delta"))
            .and_then(|delta| delta.get("content"))
            .and_then(Value::as_str)
        {
            self.text.push_str(piece);
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| !usage.is_null()) {
            self.tokens_in = usage
                .get("prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(self.tokens_in);
            self.tokens_out = usage
                .get("completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(self.tokens_out);
        }
        // The final chunk carries the receipt facts; the last value wins.
        if let Some(value) = chunk.get("x_lucid_receipt_verified").and_then(json_text) {
            self.receipt_verified = Some(value);
        }
        if let Some(value) = chunk.get("x_lucid_trust_label").and_then(json_text) {
            self.trust_label = Some(value);
        }
        if let Some(value) = chunk.get("x_lucid_verification").and_then(json_text) {
            self.verification = Some(value);
        }
        if chunk.get("error").is_some_and(Value::is_object) {
            self.lucid_error = true;
        }
    }
}

struct ResponseFacts {
    request_id: Option<String>,
    model: Option<String>,
    tokens_in: i64,
    tokens_out: i64,
    receipt_verified: Option<String>,
    trust_label: Option<String>,
    verification: Option<String>,
    lucid_error: bool,
}

fn facts_from_json(body: &[u8]) -> ResponseFacts {
    let mut facts = ResponseFacts {
        request_id: None,
        model: None,
        tokens_in: 0,
        tokens_out: 0,
        receipt_verified: None,
        trust_label: None,
        verification: None,
        lucid_error: false,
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
    let mut fields = ChunkFields::default();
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
            fields.read(&chunk);
            if drop_usage_chunk && chunk.get("usage").is_some_and(|usage| !usage.is_null()) {
                drop_event = true;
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
    let facts = ResponseFacts {
        request_id: fields.request_id,
        model: fields.model,
        tokens_in: fields.tokens_in,
        tokens_out: fields.tokens_out,
        receipt_verified: fields.receipt_verified,
        trust_label: fields.trust_label,
        verification: fields.verification,
        lucid_error: fields.lucid_error,
    };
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

/// This calendar month's spend on one provider, in credits. `None` when the
/// spend could not be read (database busy, timed out or down).
async fn provider_month_spend(pool: &PgPool, provider_id: Uuid) -> Option<i64> {
    match sqlx::query_scalar(
        "SELECT COALESCE(ROUND(SUM(spend_cents)), 0)::bigint FROM usage_receipts \
         WHERE provider_id = $1 AND created_at >= date_trunc('month', now())",
    )
    .bind(provider_id)
    .fetch_one(pool)
    .await
    {
        Ok(spent) => Some(spent),
        Err(err) => {
            tracing::warn!(%provider_id, error = %err, "could not read provider spend");
            None
        }
    }
}

/// What the monthly budget check says about one paid provider.
#[derive(Debug, PartialEq, Eq)]
enum BudgetCheck {
    Allowed,
    /// The provider reached its monthly budget.
    Reached,
    /// The spend could not be read. Paid providers are skipped (fail closed);
    /// local AI and providers with no budget still answer.
    Unknown,
}

fn budget_check(spent: Option<i64>, cap: i64) -> BudgetCheck {
    match spent {
        Some(spent) if spent < cap => BudgetCheck::Allowed,
        Some(_) => BudgetCheck::Reached,
        None => BudgetCheck::Unknown,
    }
}

/// Runs the budget check for one provider, logs a refusal for staff and
/// returns the member-facing reason when the provider must be skipped.
async fn budget_refusal(state: &AppState, provider: &Provider) -> Option<String> {
    let (Some(cap), Some(id)) = (provider.monthly_budget_cents, provider.provider_id) else {
        return None;
    };
    match budget_check(provider_month_spend(&state.pool, id).await, cap) {
        BudgetCheck::Allowed => None,
        BudgetCheck::Reached => {
            log_event(
                &state.pool,
                Some(id),
                "budget_refused",
                &format!("{} reached its monthly budget", provider.label),
            )
            .await;
            Some(format!("{} reached its budget", provider.label))
        }
        BudgetCheck::Unknown => {
            log_event(
                &state.pool,
                Some(id),
                "budget_unknown",
                &format!(
                    "{} skipped: this month's spend could not be checked",
                    provider.label
                ),
            )
            .await;
            Some(format!(
                "{} skipped: spend could not be checked",
                provider.label
            ))
        }
    }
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
    chat_with(state, request, local_only, false).await
}

/// Like [`chat`], but only the organization's own engines: never a backup
/// service. For work behind the answer, which no receipt or answer line names.
pub async fn chat_own(
    state: &AppState,
    request: Value,
    local_only: bool,
) -> Result<Routed, RouteFailure> {
    chat_with(state, request, local_only, true).await
}

async fn chat_with(
    state: &AppState,
    request: Value,
    local_only: bool,
    own_only: bool,
) -> Result<Routed, RouteFailure> {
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
    let mut providers = build_providers(state, local_only, request_model.as_deref()).await;
    if own_only {
        // A backup service is the only kind with a provider row.
        providers.retain(|provider| provider.provider_id.is_none());
    }
    if providers.is_empty() {
        return Err(RouteFailure::NoProvider);
    }
    let is_stream = request
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let caller_asked_usage = request
        .get("stream_options")
        .and_then(|options| options.get("include_usage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let strip_thinking = caller_wants_no_thinking(&request);
    if let Some(object) = request.as_object_mut() {
        if is_stream && !caller_asked_usage {
            object.insert("stream_options".into(), json!({ "include_usage": true }));
        }
    }

    let client = chat_client(false);
    let mut last_error: Option<String> = None;

    for provider in providers {
        if let Some(reason) = budget_refusal(state, &provider).await {
            last_error = Some(reason);
            continue;
        }

        if provider.kind == "strata" {
            let Some(settings) = provider.strata.as_ref() else {
                continue;
            };
            match strata::complete(state, settings, provider.model.as_deref(), &request).await {
                Ok(completed) => {
                    let model = completed
                        .model
                        .clone()
                        .or(provider.model.clone())
                        .or(request_model.clone())
                        .unwrap_or_else(|| "unknown".into());
                    return Ok(Routed {
                        status: StatusCode::OK,
                        content_type: Some(if is_stream {
                            "text/event-stream; charset=utf-8".into()
                        } else {
                            "application/json".into()
                        }),
                        body: completed.body,
                        served_by: "strata".into(),
                        provider_id: None,
                        provider_kind: "strata".into(),
                        model,
                        tokens_in: completed.tokens_in,
                        tokens_out: completed.tokens_out,
                        cost_cents: 0.0,
                        routed_via: Some(strata_route(settings)),
                        trust_label: None,
                        receipt_verified: None,
                        phase_receipt: None,
                        lucid_route: None,
                        lucid_verification: None,
                        lucid_route_explanation: None,
                        request_id: completed
                            .request_id
                            .unwrap_or_else(|| Uuid::new_v4().to_string()),
                    });
                }
                Err(strata::EngineError::Upstream(message)) => {
                    return Err(RouteFailure::UpstreamError {
                        status: 502,
                        body: message,
                    });
                }
                Err(error) => {
                    let detail = error.message().to_string();
                    tracing::warn!(%detail, "Strata failed; trying next");
                    let kind = if error.stalled() {
                        "strata_stall"
                    } else {
                        "strata_down"
                    };
                    log_event(&state.pool, None, kind, &detail).await;
                    last_error = Some(detail);
                    continue;
                }
            }
        }

        let body = prepare_body(&request, &provider);
        let deadline = Instant::now() + BUSY_WAIT_TOTAL;
        let response = loop {
            let mut caller = client
                .post(chat_url(&provider))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .timeout(REQUEST_CEILING);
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
            if provider.is_lucid() {
                caller = caller.header(crate::local_only::NO_PUBLIC_FALLBACK_HEADER, "1");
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
            let (body, facts) = facts_from_stream(&raw, !caller_asked_usage);
            let body = if strip_thinking {
                strata::filter_sse_body(&body)
            } else {
                body
            };
            (body, facts)
        } else {
            let facts = facts_from_json(&raw);
            let body = if strip_thinking {
                strip_reasoning_json(&raw)
            } else {
                raw
            };
            (body, facts)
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

        // A LUCID answer whose final frame reports a verification error is a
        // failed answer: do not bill it and do not return it. Backup providers
        // keep their old behavior (their `error` chunk does not matter).
        if answer_failed_by_lucid(provider.is_lucid(), facts.lucid_error) {
            log_event(
                &state.pool,
                provider.provider_id,
                "lucid_verification_error",
                "the final frame reported a verification error",
            )
            .await;
            return Err(RouteFailure::UpstreamError {
                status: 502,
                body: "the local engine could not verify the answer".into(),
            });
        }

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
            trust_label: final_or_header(
                facts.trust_label.clone(),
                header_value(&upstream_headers, "x-lucid-trust-label"),
            ),
            receipt_verified: final_or_header(
                facts.receipt_verified.clone(),
                header_value(&upstream_headers, "x-lucid-receipt-verified"),
            ),
            phase_receipt: header_value(&upstream_headers, "x-phase-receipt"),
            lucid_route: header_value(&upstream_headers, "x-lucid-route"),
            lucid_verification: final_or_header(
                facts.verification.clone(),
                header_value(&upstream_headers, "x-lucid-verification"),
            ),
            lucid_route_explanation: route_explanation(&upstream_headers),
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
    pub lucid_route: Option<String>,
    pub lucid_verification: Option<String>,
    pub lucid_route_explanation: Option<String>,
    /// The first chunk already read while checking that Strata answered.
    pub first_chunk: Option<Vec<u8>>,
    /// Remove thinking text and reasoning fields from this stream (Strata).
    pub strip_thinking: bool,
    /// No new token for this long means the stream stalled (Strata).
    pub stall: Option<Duration>,
    /// A plain line to show the member before the answer (waiting, fallback).
    pub notice: Option<String>,
}

/// Start one streaming chat request through the provider chain. Used by the
/// chat page so the member sees tokens as they arrive. Receipt fields and
/// token counts are read by the caller from the accumulated stream.
pub async fn chat_stream(
    state: &AppState,
    request: Value,
    local_only: bool,
) -> Result<StreamStart, RouteFailure> {
    let request_model = request
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let providers = build_providers(state, local_only, request_model.as_deref()).await;
    if providers.is_empty() {
        return Err(RouteFailure::NoProvider);
    }
    // A plain line the member sees when Strata stalled or was down.
    let mut strata_notice: Option<String> = None;

    for provider in providers {
        if budget_refusal(state, &provider).await.is_some() {
            continue;
        }

        if provider.kind == "strata" {
            let Some(settings) = provider.strata.as_ref() else {
                continue;
            };
            match strata::start_stream(state, settings, provider.model.as_deref(), &request).await {
                Ok(started) => {
                    return Ok(StreamStart {
                        response: started.response,
                        served_by: "strata".into(),
                        provider_kind: "strata".into(),
                        provider_id: None,
                        model: provider
                            .model
                            .clone()
                            .or(request_model.clone())
                            .unwrap_or_else(|| "unknown".into()),
                        routed_via: Some(strata_route(settings)),
                        trust_label: None,
                        receipt_verified: None,
                        phase_receipt: None,
                        lucid_route: None,
                        lucid_verification: None,
                        lucid_route_explanation: None,
                        first_chunk: started.first_chunk,
                        strip_thinking: true,
                        stall: Some(Duration::from_secs(settings.stall_seconds.max(1) as u64)),
                        notice: started.waited.then(|| strata::WAITING_NOTICE.to_string()),
                    });
                }
                Err(strata::EngineError::Upstream(message)) => {
                    return Err(RouteFailure::UpstreamError {
                        status: 502,
                        body: message,
                    });
                }
                Err(error) => {
                    let detail = error.message().to_string();
                    tracing::warn!(%detail, "Strata failed; trying next");
                    let kind = if error.stalled() {
                        "strata_stall"
                    } else {
                        "strata_down"
                    };
                    log_event(&state.pool, None, kind, &detail).await;
                    strata_notice = Some(strata::FALLBACK_NOTICE.to_string());
                    continue;
                }
            }
        }

        let body = prepare_body(&request, &provider);
        let deadline = Instant::now() + BUSY_WAIT_TOTAL;
        let response = loop {
            let mut caller = chat_client(true)
                .post(chat_url(&provider))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .timeout(REQUEST_CEILING);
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
            if provider.is_lucid() {
                caller = caller.header(crate::local_only::NO_PUBLIC_FALLBACK_HEADER, "1");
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
            lucid_route: header_value(&headers, "x-lucid-route"),
            lucid_verification: header_value(&headers, "x-lucid-verification"),
            lucid_route_explanation: route_explanation(&headers),
            first_chunk: None,
            strip_thinking: caller_wants_no_thinking(&request),
            // No new chunk for the idle limit means the engine stalled.
            stall: Some(IDLE_TIMEOUT),
            notice: strata_notice.take(),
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
    /// `true`/`false`/`unverifiable`, from the answer's final chunk.
    pub receipt_verified: Option<String>,
    /// For example `remote-receipt-verified`, `local` or
    /// `trusted-circle-sharded`, from the answer's final chunk.
    pub trust_label: Option<String>,
    /// The final verification value, from the answer's final chunk.
    pub verification: Option<String>,
    /// A `{"error":...}` frame; for LUCID this fails the answer.
    pub lucid_error: bool,
}

/// Parse a complete OpenAI SSE body (all `data:` events joined).
pub fn read_stream_facts(body: &[u8]) -> StreamFacts {
    let text_all = String::from_utf8_lossy(body);
    let mut fields = ChunkFields::default();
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
        fields.read(&chunk);
    }
    StreamFacts {
        text: fields.text,
        request_id: fields.request_id,
        model: fields.model,
        tokens_in: fields.tokens_in,
        tokens_out: fields.tokens_out,
        receipt_verified: fields.receipt_verified,
        trust_label: fields.trust_label,
        verification: fields.verification,
        lucid_error: fields.lucid_error,
    }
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
        strata: None,
    };
    let mut value = match state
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
    };
    // Big models Strata reported, so a member's client can ask for one.
    let settings = strata::load(&state.pool).await;
    if settings.enabled && !settings.models.is_empty() {
        if let Some(data) = value.get_mut("data").and_then(Value::as_array_mut) {
            for model in &settings.models {
                data.push(json!({
                    "id": model,
                    "object": "model",
                    "owned_by": "strata",
                }));
            }
        }
    }
    value
}

fn default_models(state: &AppState) -> Value {
    json!({
        "object": "list",
        "data": [{ "id": state.default_model, "object": "model", "owned_by": "lucid" }]
    })
}

#[cfg(test)]
mod budget_tests {
    use super::{budget_check, BudgetCheck};

    #[test]
    fn under_the_cap_is_allowed() {
        assert_eq!(budget_check(Some(499), 500), BudgetCheck::Allowed);
        assert_eq!(budget_check(Some(0), 500), BudgetCheck::Allowed);
    }

    #[test]
    fn at_or_over_the_cap_is_refused() {
        assert_eq!(budget_check(Some(500), 500), BudgetCheck::Reached);
        assert_eq!(budget_check(Some(900), 500), BudgetCheck::Reached);
    }

    #[test]
    fn unknown_spend_skips_the_paid_provider() {
        assert_eq!(budget_check(None, 500), BudgetCheck::Unknown);
        assert_eq!(budget_check(None, 0), BudgetCheck::Unknown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(chunks: &[&str]) -> Vec<u8> {
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            body.push_str(chunk);
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        body.into_bytes()
    }

    #[test]
    fn final_chunk_fields_are_parsed() {
        let body = sse(&[
            r#"{"id":"req-1","model":"m","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"id":"req-1","model":"m","choices":[{"delta":{},"finish_reason":"stop"}],"x_lucid_receipt_verified":true,"x_lucid_trust_label":"local","x_lucid_verification":"ok"}"#,
        ]);
        let facts = read_stream_facts(&body);
        assert_eq!(facts.text, "hi");
        assert_eq!(facts.receipt_verified.as_deref(), Some("true"));
        assert_eq!(facts.trust_label.as_deref(), Some("local"));
        assert_eq!(facts.verification.as_deref(), Some("ok"));
        assert!(!facts.lucid_error);
    }

    #[test]
    fn final_value_wins_over_header() {
        // The header said the answer was pending; the final chunk says it was
        // verified. The merged value is the final one.
        let body = sse(&[
            r#"{"id":"req-1","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"id":"req-1","choices":[{"delta":{},"finish_reason":"stop"}],"x_lucid_receipt_verified":true,"x_lucid_trust_label":"remote-receipt-verified"}"#,
        ]);
        let facts = read_stream_facts(&body);
        let header_verified = Some("remote-pending".to_string());
        let header_trust = Some("remote-pending".to_string());
        let verified = final_or_header(facts.receipt_verified.clone(), header_verified);
        let trust = final_or_header(facts.trust_label.clone(), header_trust);
        assert_eq!(verified.as_deref(), Some("true"));
        assert_eq!(trust.as_deref(), Some("remote-receipt-verified"));
    }

    #[test]
    fn error_frame_marks_lucid_error() {
        let body = sse(&[
            r#"{"error":{"message":"verification failed","type":"server_error"},"x_lucid_receipt_verified":"false"}"#,
        ]);
        let facts = read_stream_facts(&body);
        assert!(facts.lucid_error);
        assert_eq!(facts.receipt_verified.as_deref(), Some("false"));
    }

    #[test]
    fn usage_still_parsed() {
        let body = sse(&[
            r#"{"id":"req-1","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"id":"req-1","choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2},"x_lucid_verification":"ok"}"#,
        ]);
        let facts = read_stream_facts(&body);
        assert_eq!(facts.tokens_in, 3);
        assert_eq!(facts.tokens_out, 2);
        assert_eq!(facts.verification.as_deref(), Some("ok"));
    }

    #[test]
    fn no_lucid_fields_keeps_header_values() {
        let body = sse(&[r#"{"id":"req-1","choices":[{"delta":{"content":"hi"}}]}"#]);
        let facts = read_stream_facts(&body);
        assert!(facts.receipt_verified.is_none());
        assert!(facts.trust_label.is_none());
        assert!(facts.verification.is_none());
        assert!(!facts.lucid_error);
        let header = Some("remote-pending".to_string());
        assert_eq!(
            final_or_header(facts.receipt_verified, header).as_deref(),
            Some("remote-pending")
        );
    }

    #[test]
    fn non_loopback_lucid_url_refused_in_local_only() {
        assert!(!lucid_allowed(true, "https://lucid.example.com/v1"));
        assert!(lucid_allowed(false, "https://lucid.example.com/v1"));
        assert!(lucid_allowed(true, "http://127.0.0.1:11435/v1"));
        assert!(lucid_allowed(true, "http://localhost:11435/v1"));
        assert!(lucid_allowed(true, "http://[::1]:11435/v1"));
    }

    #[test]
    fn no_public_fallback_header_name() {
        assert_eq!(
            crate::local_only::NO_PUBLIC_FALLBACK_HEADER,
            "x-lucid-no-public-fallback"
        );
    }

    #[test]
    fn backup_provider_error_frame_does_not_fail_the_answer() {
        assert!(answer_failed_by_lucid(true, true));
        assert!(!answer_failed_by_lucid(false, true));
        assert!(!answer_failed_by_lucid(true, false));
    }
}
