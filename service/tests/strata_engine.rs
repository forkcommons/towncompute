//! Strata as TownCompute's second engine: attach, thinking budget, thinking
//! text removed, stall/down fallback, local-only rules and the sealed key.
//!
//! A fake Strata server stands in for the real engine: it reports its models,
//! answers with a thinking phase (reasoning fields and ` thinking` tags), can
//! stall, and can answer 503 once or always.

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{env_var, fake_provider, fresh_database, serve, state, FakeProvider, Reply};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BIG_MODEL: &str = "qwen3.8-flash-next-iq3_s";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    lucid: FakeProvider,
    strata: StrataStub,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();

async fn test_env() -> &'static TestEnv {
    ENV.get_or_init(|| async {
        common::runtime()
            .spawn(init())
            .await
            .expect("test environment initialized")
    })
    .await
}

async fn init() -> TestEnv {
    dotenvy::dotenv().ok();
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, db_url) = fresh_database(&test_url).await;
    let lucid = fake_provider(Reply::chat_reply("hello from lucid")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    let strata = strata_stub().await;
    let app_state = state(&pool, &lucid.url());
    let addr = serve(app_state).await;
    TestEnv {
        addr,
        db_url,
        lucid,
        strata,
    }
}

async fn pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to the test database")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn set_cookie(response: &reqwest::Response) -> String {
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("ASCII cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

/// Reset everything a test in this file changes.
async fn reset(pool: &PgPool) {
    sqlx::query("DELETE FROM overflow_providers")
        .execute(pool)
        .await
        .expect("clear providers");
    sqlx::query("DELETE FROM router_events")
        .execute(pool)
        .await
        .expect("clear router events");
    sqlx::query("DELETE FROM chat_messages")
        .execute(pool)
        .await
        .expect("clear messages");
    sqlx::query("DELETE FROM chats")
        .execute(pool)
        .await
        .expect("clear chats");
    sqlx::query("DELETE FROM usage_receipts")
        .execute(pool)
        .await
        .expect("clear receipts");
    sqlx::query(
        "UPDATE org_settings SET local_only = false, member_model = NULL, \
             strata_enabled = false, strata_base_url = 'http://127.0.0.1:18191', \
             strata_key_ciphertext = NULL, strata_key_nonce = NULL, strata_key_last4 = NULL, \
             strata_reasoning_budget_tokens = 512, strata_stall_timeout_seconds = 120, \
             strata_queue_limit = 4, strata_models = '[]' WHERE id",
    )
    .execute(pool)
    .await
    .expect("reset settings");
}

async fn enable_strata(pool: &PgPool, base_url: &str, models: &[&str]) {
    let models = serde_json::to_string(models).expect("models json");
    sqlx::query(
        "UPDATE org_settings SET strata_enabled = true, strata_base_url = $1, \
             strata_models = $2 WHERE id",
    )
    .bind(base_url)
    .bind(models)
    .execute(pool)
    .await
    .expect("enable strata");
}

async fn seed_admin(env: &TestEnv) -> String {
    let pool = pool(env).await;
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(&pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "staff login");
    let cookie = set_cookie(&response);
    accept_notice(env, &cookie).await;
    cookie
}

async fn accept_notice(env: &TestEnv, cookie: &str) {
    let view: Value = client()
        .get(format!("http://{}/me/notice", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("notice")
        .json()
        .await
        .expect("notice json");
    let version = view["version"].as_i64().expect("notice version");
    let response = client()
        .post(format!("http://{}/me/accept-notice", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "version": version }))
        .send()
        .await
        .expect("accept notice");
    assert_eq!(response.status(), 200, "accept notice");
}

async fn create_chat(env: &TestEnv, cookie: &str) -> Uuid {
    let response = client()
        .post(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("create chat");
    assert_eq!(response.status(), 201, "create chat");
    response.json::<Value>().await.expect("chat json")["id"]
        .as_str()
        .expect("chat id")
        .parse()
        .expect("uuid")
}

async fn post_message(env: &TestEnv, cookie: &str, chat: Uuid, model: &str) -> String {
    let response = client()
        .post(format!("http://{}/me/chats/{chat}/messages", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "content": "Hello", "model": model }))
        .send()
        .await
        .expect("post message");
    assert_eq!(response.status(), 200, "message stream");
    response.text().await.expect("stream body")
}

async fn injector(env: &TestEnv, cookie: &str, body: Value) -> reqwest::Response {
    client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("chat request")
}

// ---------------------------------------------------------------------------
// The fake Strata server
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Reasoning fields and ` thinking` tags, then the answer.
    Thinking,
    /// Nothing at all before the test's stall timeout.
    Stall,
    /// Always 503 with a short Retry-After.
    Busy,
    /// 503 on the first request, then a normal answer.
    BusyOnce,
    /// 500.
    Down,
}

struct StubState {
    mode: Mutex<Mode>,
    calls: AtomicUsize,
    requests: Mutex<Vec<Value>>,
}

#[derive(Clone)]
struct StrataStub {
    addr: SocketAddr,
    state: Arc<StubState>,
}

impl StrataStub {
    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn set_mode(&self, mode: Mode) {
        *self.state.mode.lock().unwrap() = mode;
        self.state.calls.store(0, Ordering::SeqCst);
    }

    fn requests(&self) -> Vec<Value> {
        self.state.requests.lock().unwrap().clone()
    }

    fn last_request(&self) -> Option<Value> {
        self.state.requests.lock().unwrap().last().cloned()
    }

    fn clear(&self) {
        self.state.requests.lock().unwrap().clear();
    }
}

async fn stub_health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn stub_models() -> Json<Value> {
    Json(json!({
        "object": "list",
        "data": [{ "id": BIG_MODEL, "object": "model", "owned_by": "strata" }]
    }))
}

fn thinking_stream() -> String {
    let chunks = [
        json!({
            "id": "strata-1",
            "object": "chat.completion.chunk",
            "model": BIG_MODEL,
            "choices": [{ "index": 0, "delta": { "reasoning_content": "hidden reasoning " } }]
        }),
        json!({
            "id": "strata-1",
            "object": "chat.completion.chunk",
            "model": BIG_MODEL,
            "choices": [{ "index": 0, "delta": { "content": "\u{3C}thinking\u{3E}hidden thought\u{3C}/thinking\u{3E}" } }]
        }),
        json!({
            "id": "strata-1",
            "object": "chat.completion.chunk",
            "model": BIG_MODEL,
            "choices": [{ "index": 0, "delta": { "content": "Hello from Strata." } }]
        }),
        json!({
            "id": "strata-1",
            "object": "chat.completion.chunk",
            "model": BIG_MODEL,
            "choices": [],
            "usage": { "prompt_tokens": 11, "completion_tokens": 7 }
        }),
    ];
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn thinking_json() -> Value {
    json!({
        "id": "strata-1",
        "object": "chat.completion",
        "model": BIG_MODEL,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "Hello from Strata.",
                "reasoning_content": "hidden reasoning"
            },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 11, "completion_tokens": 7 }
    })
}

async fn stub_chat(State(state): State<Arc<StubState>>, body: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state.requests.lock().unwrap().push(body.clone());
    let call = state.calls.fetch_add(1, Ordering::SeqCst);
    let mode = *state.mode.lock().unwrap();
    match mode {
        Mode::Down => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Mode::Busy => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(reqwest::header::RETRY_AFTER, "1")],
            "busy",
        )
            .into_response(),
        Mode::BusyOnce if call == 0 => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(reqwest::header::RETRY_AFTER, "1")],
            "busy",
        )
            .into_response(),
        Mode::Stall => {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Json(thinking_json()).into_response()
        }
        Mode::Thinking | Mode::BusyOnce => {
            let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
            if stream {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
                    .body(axum::body::Body::from(thinking_stream()))
                    .expect("stream response")
            } else {
                Json(thinking_json()).into_response()
            }
        }
    }
}

async fn strata_stub() -> StrataStub {
    let state = Arc::new(StubState {
        mode: Mutex::new(Mode::Thinking),
        calls: AtomicUsize::new(0),
        requests: Mutex::new(Vec::new()),
    });
    let app = Router::new()
        .route("/health", get(stub_health))
        .route("/v1/models", get(stub_models))
        .route("/v1/chat/completions", post(stub_chat))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub");
    let addr = listener.local_addr().expect("stub addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("stub serve");
    });
    StrataStub { addr, state }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_answers_with_budget_and_no_thinking() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    env.strata.set_mode(Mode::Thinking);
    env.strata.clear();
    env.lucid.clear();
    let cookie = seed_admin(env).await;

    let response = injector(
        env,
        &cookie,
        json!({
            "model": BIG_MODEL,
            "messages": [{ "role": "user", "content": "Hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get("x-towncompute-served-by")
            .and_then(|value| value.to_str().ok()),
        Some("strata")
    );
    let body: Value = response.json().await.expect("answer json");
    let content = body["choices"][0]["message"]["content"]
        .as_str()
        .expect("content");
    assert_eq!(content, "Hello from Strata.");
    assert!(!content.contains("thinking"));
    assert!(body["choices"][0]["message"]
        .get("reasoning_content")
        .is_none());

    // The thinking budget and room for the answer were sent to Strata.
    let sent = env.strata.last_request().expect("strata was called");
    assert_eq!(sent["reasoning_budget_tokens"], json!(512));
    assert!(
        sent["max_tokens"].as_i64().unwrap_or(0) >= 512 + 1024,
        "max_tokens leaves room for the answer: {sent}"
    );
    assert_eq!(sent["model"], json!(BIG_MODEL));
    assert_eq!(env.lucid.chat_count(), 0, "LUCID was not used");

    // Cost is 0 (local), the receipt says Strata answered, and the model list
    // offers it to members as a big model.
    let (served_by, spend): (String, f64) = sqlx::query_as(
        "SELECT served_by, spend_cents::float8 FROM usage_receipts ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("receipt");
    assert_eq!(served_by, "strata");
    assert_eq!(spend, 0.0);

    let response = client()
        .get(format!("http://{}/admin/models", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("models");
    let status = response.status();
    let text = response.text().await.expect("models text");
    assert!(status.is_success(), "models status {status}: {text}");
    let models: Value =
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("models json: {error}: {text}"));
    let row = models["models"]
        .as_array()
        .expect("models array")
        .iter()
        .find(|row| row["id"] == BIG_MODEL)
        .expect("big model listed");
    assert_eq!(row["engine"], "strata");
    assert_eq!(row["label"], "Big model (Strata)");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_stall_falls_back_and_is_logged() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    sqlx::query(
        "UPDATE org_settings SET strata_stall_timeout_seconds = 1, strata_queue_limit = 0 WHERE id",
    )
    .execute(&pool)
    .await
    .expect("short stall");
    env.strata.set_mode(Mode::Stall);
    env.lucid.clear();
    let cookie = seed_admin(env).await;

    let response = injector(
        env,
        &cookie,
        json!({
            "model": BIG_MODEL,
            "messages": [{ "role": "user", "content": "Hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("answer json");
    assert_eq!(
        body["choices"][0]["message"]["content"], "hello from lucid",
        "the fallback answered"
    );
    assert_eq!(env.lucid.chat_count(), 1, "LUCID answered");
    let kind: String =
        sqlx::query_scalar("SELECT kind FROM router_events ORDER BY at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("router event");
    assert_eq!(kind, "strata_stall");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_down_falls_back_and_is_logged() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    env.strata.set_mode(Mode::Down);
    env.lucid.clear();
    let cookie = seed_admin(env).await;

    let response = injector(
        env,
        &cookie,
        json!({
            "model": BIG_MODEL,
            "messages": [{ "role": "user", "content": "Hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("answer json");
    assert_eq!(body["choices"][0]["message"]["content"], "hello from lucid");
    let kind: String =
        sqlx::query_scalar("SELECT kind FROM router_events ORDER BY at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("router event");
    assert_eq!(kind, "strata_down");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_stream_hides_thinking_and_saves_only_the_answer() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    env.strata.set_mode(Mode::Thinking);
    env.strata.clear();
    let cookie = seed_admin(env).await;
    let chat = create_chat(env, &cookie).await;

    let stream = post_message(env, &cookie, chat, BIG_MODEL).await;
    assert!(
        stream.contains("Hello from Strata."),
        "answer streamed: {stream}"
    );
    assert!(
        !stream.contains("hidden reasoning"),
        "reasoning hidden: {stream}"
    );
    assert!(
        !stream.contains("hidden thought"),
        "thinking text hidden: {stream}"
    );
    assert!(
        stream.contains("\"provider_kind\":\"strata\""),
        "receipt names Strata: {stream}"
    );

    let saved: String = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE role = 'assistant' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("saved answer");
    assert_eq!(saved, "Hello from Strata.");
    let served_by: String =
        sqlx::query_scalar("SELECT served_by FROM usage_receipts ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("receipt");
    assert_eq!(served_by, "strata");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_stream_stall_falls_back_with_one_plain_line() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    sqlx::query(
        "UPDATE org_settings SET strata_stall_timeout_seconds = 1, strata_queue_limit = 0 WHERE id",
    )
    .execute(&pool)
    .await
    .expect("short stall");
    env.strata.set_mode(Mode::Stall);
    env.lucid
        .set_reply(Reply::chat_stream(&["hello ", "from lucid"]));
    env.lucid.clear();
    let cookie = seed_admin(env).await;
    let chat = create_chat(env, &cookie).await;

    let stream = post_message(env, &cookie, chat, BIG_MODEL).await;
    assert!(
        stream.contains("That took too long; another computer is answering."),
        "the member sees one plain line: {stream}"
    );
    assert!(
        stream.contains("hello ") && stream.contains("from lucid"),
        "the fallback answered: {stream}"
    );
    assert!(
        stream.contains("\"provider_kind\":\"lucid\""),
        "the receipt names the fallback: {stream}"
    );

    // Put the plain answer back: this fake is shared by the other tests in
    // this file, and a non-stream fallback cannot parse an SSE reply.
    env.lucid.set_reply(Reply::chat_reply("hello from lucid"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_stream_waits_for_a_free_slot() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    sqlx::query(
        "UPDATE org_settings SET strata_stall_timeout_seconds = 10, strata_queue_limit = 1 WHERE id",
    )
    .execute(&pool)
    .await
    .expect("queue setting");
    env.strata.set_mode(Mode::BusyOnce);
    let cookie = seed_admin(env).await;
    let chat = create_chat(env, &cookie).await;

    let stream = post_message(env, &cookie, chat, BIG_MODEL).await;
    assert!(
        stream.contains("Waiting for a free AI slot..."),
        "the member is told they are waiting: {stream}"
    );
    assert!(
        stream.contains("Hello from Strata."),
        "the wait was worth it: {stream}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_uses_strata_only_on_loopback() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    // A private LAN address is allowed by the setting but is not this computer.
    enable_strata(&pool, "http://10.255.255.1:18191", &[BIG_MODEL]).await;
    sqlx::query("UPDATE org_settings SET local_only = true WHERE id")
        .execute(&pool)
        .await
        .expect("local only");
    let cookie = seed_admin(env).await;

    let response = injector(
        env,
        &cookie,
        json!({
            "model": BIG_MODEL,
            "messages": [{ "role": "user", "content": "Hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 403, "not answered in local-only mode");
    let body: Value = response.json().await.expect("error json");
    assert_eq!(body["code"], "local_only");

    // On loopback, local-only mode uses it.
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    env.strata.set_mode(Mode::Thinking);
    let response = injector(
        env,
        &cookie,
        json!({
            "model": BIG_MODEL,
            "messages": [{ "role": "user", "content": "Hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 200, "loopback Strata is local");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn member_model_can_be_a_strata_model() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    env.strata.set_mode(Mode::Thinking);
    env.strata.clear();
    let cookie = seed_admin(env).await;

    let response = client()
        .put(format!("http://{}/admin/models/member-model", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "model": BIG_MODEL }))
        .send()
        .await
        .expect("choose model");
    assert_eq!(response.status(), 200, "a big model can be chosen");

    // A request without a model uses it and goes to Strata.
    let response = injector(
        env,
        &cookie,
        json!({ "messages": [{ "role": "user", "content": "Hello" }] }),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(env.strata.requests().len(), 1);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_settings_are_admin_only_and_the_key_is_sealed() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let cookie = seed_admin(env).await;

    let response = client()
        .get(format!("http://{}/admin/settings/strata", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("get settings");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("settings json");
    assert_eq!(body["reasoning_budget_tokens"], json!(512));
    assert_eq!(body["stall_timeout_seconds"], json!(120));
    assert_eq!(body["queue_limit"], json!(4));
    assert_eq!(body["enabled"], json!(false));

    let response = client()
        .put(format!("http://{}/admin/settings/strata", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "enabled": true,
            "base_url": env.strata.url(),
            "api_key": "strata-secret-key",
            "reasoning_budget_tokens": 256,
            "stall_timeout_seconds": 30,
            "queue_limit": 2
        }))
        .send()
        .await
        .expect("save settings");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("saved json");
    assert_eq!(body["key_set"], json!(true));
    assert_eq!(body["key_last4"], json!("-key"));
    assert!(!serde_json::to_string(&body)
        .unwrap()
        .contains("strata-secret-key"));

    let (ciphertext, nonce): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT strata_key_ciphertext, strata_key_nonce FROM org_settings WHERE id")
            .fetch_one(&pool)
            .await
            .expect("sealed key");
    assert_ne!(ciphertext, b"strata-secret-key");
    let plain = common::crypto()
        .decrypt(&ciphertext, &nonce)
        .expect("decrypt with the service key");
    assert_eq!(String::from_utf8(plain).unwrap(), "strata-secret-key");

    // A public address is refused.
    let response = client()
        .put(format!("http://{}/admin/settings/strata", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "enabled": true,
            "base_url": "http://8.8.8.8:18191",
            "reasoning_budget_tokens": 512,
            "stall_timeout_seconds": 120,
            "queue_limit": 4
        }))
        .send()
        .await
        .expect("bad address");
    assert_eq!(response.status(), 400, "public addresses are refused");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strata_full_queue_falls_back() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    enable_strata(&pool, &env.strata.url(), &[BIG_MODEL]).await;
    sqlx::query("UPDATE org_settings SET strata_queue_limit = 0 WHERE id")
        .execute(&pool)
        .await
        .expect("no waiting");
    env.strata.set_mode(Mode::Busy);
    env.lucid.clear();
    let cookie = seed_admin(env).await;

    let response = injector(
        env,
        &cookie,
        json!({
            "model": BIG_MODEL,
            "messages": [{ "role": "user", "content": "Hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("answer json");
    assert_eq!(body["choices"][0]["message"]["content"], "hello from lucid");
    let kind: String =
        sqlx::query_scalar("SELECT kind FROM router_events ORDER BY at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("router event");
    assert_eq!(kind, "strata_down");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn only_an_admin_can_change_strata_settings() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;

    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(&pool, &email, "Plain Staff", password)
        .await
        .expect("create staff");
    sqlx::query("UPDATE people SET staff_role = 'staff' WHERE email = $1")
        .bind(&email)
        .execute(&pool)
        .await
        .expect("demote to plain staff");
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "staff login");
    let cookie = set_cookie(&response);
    accept_notice(env, &cookie).await;

    let response = client()
        .put(format!("http://{}/admin/settings/strata", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "enabled": true,
            "base_url": env.strata.url(),
            "reasoning_budget_tokens": 512,
            "stall_timeout_seconds": 120,
            "queue_limit": 4
        }))
        .send()
        .await
        .expect("save settings");
    assert_eq!(
        response.status(),
        403,
        "only an admin may change the engine"
    );
}
