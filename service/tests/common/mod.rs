//! Shared test helpers: a clean Postgres database, a service instance and a
//! fake OpenAI-compatible provider used in place of a real gateway.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use towncompute_service::crypto::Crypto;
use towncompute_service::{build_app, AppState};

/// Long-lived runtime shared by all tests in one binary.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    })
}

pub fn env_var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing env var {name} (load .env first)"))
}

pub fn with_database(url: &str, database: &str) -> String {
    let base = url.rsplit_once('/').expect("URL has a /database").0;
    format!("{base}/{database}")
}

/// A test database to drop when the test process exits, with the admin URL and
/// pool needed to close its connections first.
struct TestDbRecord {
    admin_url: String,
    name: String,
    pool: PgPool,
}

/// Every database this process created. Test binaries share one `TestEnv`
/// behind a `OnceLock`, so there is no per-test owner left to drop a guard at
/// the end of a test; the process exit hook below does the cleanup instead.
static TEST_DBS: Mutex<Vec<TestDbRecord>> = Mutex::new(Vec::new());

extern "C" {
    fn atexit(callback: extern "C" fn()) -> std::os::raw::c_int;
}

/// Runs once when the test binary exits. Never panics across the C boundary and
/// never fails a test: cleanup errors are ignored.
extern "C" fn cleanup_test_databases() {
    // The main thread's local data may be gone by the time `atexit` runs (it
    // is on macOS), and a tokio runtime needs it. A new thread has its own.
    let _ = std::panic::catch_unwind(|| {
        if let Ok(worker) = std::thread::Builder::new().spawn(drop_test_databases) {
            let _ = worker.join();
        }
    });
}

fn drop_test_databases() {
    let records: Vec<TestDbRecord> = match TEST_DBS.lock() {
        Ok(mut dbs) => dbs.drain(..).collect(),
        Err(_) => return,
    };
    if records.is_empty() {
        return;
    }
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async {
        for record in records {
            // Closing the pool first lets FORCE terminate anything left;
            // cap the wait so a stuck request cannot hang the exit hook.
            let _ = tokio::time::timeout(Duration::from_secs(5), record.pool.close()).await;
            drop_database(&record.admin_url, &record.name).await;
        }
    });
}

fn register_cleanup() {
    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| {
        // SAFETY: `atexit` only stores the function pointer; the callback is
        // `extern "C"`, never unwinds, and only touches process-wide state.
        unsafe {
            atexit(cleanup_test_databases);
        }
    });
}

/// Drop one database: FORCE first, then a plain DROP retried for up to 10s in
/// case FORCE hits a backend we may not terminate (e.g. autovacuum). Gives up
/// silently.
async fn drop_database(admin_url: &str, name: &str) {
    let quoted = format!("\"{}\"", name.replace('"', "\"\""));
    let Ok(mut admin) = PgConnection::connect(admin_url).await else {
        return;
    };
    let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {quoted} WITH (FORCE)"))
        .execute(&mut admin)
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let exists = sqlx::query_scalar::<_, i32>("SELECT 1 FROM pg_database WHERE datname = $1")
            .bind(name)
            .fetch_optional(&mut admin)
            .await
            .unwrap_or(None)
            .is_some();
        if !exists || Instant::now() >= deadline {
            return;
        }
        let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {quoted}"))
            .execute(&mut admin)
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Create a fresh, uniquely named test database, run migrations, and return a
/// pool plus its URL. A unique name per call means test binaries and repeated
/// calls never race on a shared database. The database is dropped when the test
/// process exits, so a run leaves none of its own databases behind.
pub async fn fresh_database(test_url: &str) -> (PgPool, String) {
    // `TC_TEST_DB_PREFIX` lets one worker keep its throwaway databases apart
    // from another's (e.g. `towncompute_test_lucidint`).
    let prefix =
        std::env::var("TC_TEST_DB_PREFIX").unwrap_or_else(|_| "towncompute_test".to_string());
    fresh_database_with_prefix(test_url, &prefix).await
}

/// `fresh_database` with an explicit name prefix, so a test binary can keep its
/// own recognizable names (`towncompute_test_extras_<pid>_<n>`) and still get
/// the same exit-time cleanup.
pub async fn fresh_database_with_prefix(test_url: &str, prefix: &str) -> (PgPool, String) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!(
        "{}_{}_{}",
        prefix,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    );
    let admin_url = with_database(test_url, "postgres");
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .expect("connect to postgres database");
    sqlx::query(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .execute(&mut admin)
        .await
        .expect("drop test database");
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&mut admin)
        .await
        .expect("create test database");
    drop(admin);

    let url = with_database(test_url, &name);
    let pool = PgPoolOptions::new()
        // Keep the test suite's footprint small: this Postgres also serves
        // other services and has a low number of free connection slots. Tests
        // issue requests in sequence, so one connection is enough, and sqlx
        // queues inside a test rather than failing.
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect to test database");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations run");
    register_cleanup();
    if let Ok(mut dbs) = TEST_DBS.lock() {
        dbs.push(TestDbRecord {
            admin_url,
            name,
            pool: pool.clone(),
        });
    }
    (pool, url)
}

pub fn crypto() -> Crypto {
    Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key")
}

/// An `AppState` pointed at `lucid_url` for the local provider.
pub fn state(pool: &PgPool, lucid_url: &str) -> AppState {
    AppState {
        pool: pool.clone(),
        crypto: crypto(),
        default_model: "phi4-mini:latest".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        lucid_base_url: lucid_url.to_string(),
        search_url: None,
        search_plan_model: None,
        local_only_forced: false,
        dashboard_dir: None,
        lucid_admin: towncompute_service::lucid_admin::LucidAdmin::from_env(),
        database_url: None,
        data_dir: std::env::temp_dir(),
        // Tests act as a reverse proxy on loopback: they send
        // `X-Forwarded-For` to mean "this is the visitor's address".
        trusted_proxies: vec![std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)],
        tls: towncompute_service::TlsChoice::None,
        acme: towncompute_service::acme::AcmeSlot::new(None),
    }
}

/// The test service trusts loopback as a proxy, so a request has to say who the
/// visitor is. This says: somebody on this computer.
pub fn from_here(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request.header("x-forwarded-for", "127.0.0.1")
}

/// Stand in for the dashboard, which is a browser: a browser sends a
/// same-origin `Origin` on every state-changing request, so the test client
/// adds one from `Host` when the test did not set it. The CSRF guard then
/// sees the same request a real page sends. Tests that need the no-Origin
/// case build their own app instead of using `serve`.
async fn browser_origin(
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !request.headers().contains_key("origin") {
        if let Some(host) = request
            .headers()
            .get("host")
            .and_then(|value| value.to_str().ok())
        {
            if let Ok(origin) = format!("http://{host}").parse() {
                request.headers_mut().insert("origin", origin);
            }
        }
    }
    next.run(request).await
}

/// Serve the app on an ephemeral loopback port. Call from a long-lived runtime.
pub async fn serve(state: AppState) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let app = build_app(state).layer(axum::middleware::from_fn(browser_origin));
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    addr
}

#[derive(Clone)]
pub enum Reply {
    /// JSON body with optional extra response headers.
    Json {
        status: u16,
        body: Value,
        headers: Vec<(String, String)>,
    },
    /// Raw body (e.g. an SSE stream) with a content type.
    Raw {
        status: u16,
        content_type: String,
        body: String,
        headers: Vec<(String, String)>,
    },
    /// Only a status code.
    Status(u16),
}

impl Reply {
    pub fn chat_reply(text: &str) -> Self {
        Reply::Json {
            status: 200,
            body: json!({
                "id": "chatcmpl-fake",
                "object": "chat.completion",
                "model": "phi4-mini:latest",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": text },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
            }),
            headers: vec![
                ("x-lucid-routed-via".into(), "local".into()),
                ("x-lucid-trust-label".into(), "verified-local".into()),
                ("x-lucid-receipt-verified".into(), "true".into()),
                ("x-phase-receipt".into(), "receipt-abc".into()),
            ],
        }
    }

    pub fn chat_stream(chunks: &[&str]) -> Self {
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            body.push_str(
                &json!({
                    "id": "chatcmpl-fake",
                    "model": "phi4-mini:latest",
                    "choices": [{ "index": 0, "delta": { "content": chunk } }]
                })
                .to_string(),
            );
            body.push_str("\n\n");
        }
        body.push_str(&format!(
            "data: {}\n\n",
            json!({
                "id": "chatcmpl-fake",
                "model": "phi4-mini:latest",
                "choices": [],
                "usage": { "prompt_tokens": 7, "completion_tokens": 3 }
            })
        ));
        body.push_str("data: [DONE]\n\n");
        Reply::Raw {
            status: 200,
            content_type: "text/event-stream".into(),
            body,
            headers: vec![("x-lucid-routed-via".into(), "local".into())],
        }
    }
}

#[derive(Debug, Clone)]
pub struct Recorded {
    pub path: String,
    pub headers: HeaderMap,
    pub body: Value,
}

#[derive(Clone)]
struct FakeState {
    reply: Arc<Mutex<Reply>>,
    requests: Arc<Mutex<Vec<Recorded>>>,
    hits: Arc<AtomicUsize>,
}

/// A small OpenAI-compatible server. Every chat request is recorded; the reply
/// can be changed between requests with [`FakeProvider::set_reply`].
#[derive(Clone)]
pub struct FakeProvider {
    pub addr: SocketAddr,
    state: FakeState,
}

impl FakeProvider {
    pub fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn set_reply(&self, reply: Reply) {
        *self.state.reply.lock().unwrap() = reply;
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.state.requests.lock().unwrap().clone()
    }

    pub fn last(&self) -> Option<Recorded> {
        self.state.requests.lock().unwrap().last().cloned()
    }

    pub fn chat_count(&self) -> usize {
        self.state
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|record| record.path.ends_with("/chat/completions"))
            .count()
    }

    pub fn hit_count(&self) -> usize {
        self.state.hits.load(Ordering::SeqCst)
    }

    pub fn clear(&self) {
        self.state.requests.lock().unwrap().clear();
    }
}

async fn chat_handler(State(state): State<FakeState>, headers: HeaderMap, body: Bytes) -> Response {
    state.hits.fetch_add(1, Ordering::SeqCst);
    let path = "/chat/completions".to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state.requests.lock().unwrap().push(Recorded {
        path,
        headers,
        body,
    });
    let reply = state.reply.lock().unwrap().clone();
    match reply {
        Reply::Json {
            status,
            mut body,
            headers,
        } => {
            // A unique response id per request, so receipt rows never collide.
            if body.get("id").is_some() {
                body["id"] = Value::String(format!("chatcmpl-{}", uuid::Uuid::new_v4()));
            }
            let mut response = (
                StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
                Json(body),
            )
                .into_response();
            for (name, value) in headers {
                if let (Ok(name), Ok(value)) = (
                    name.parse::<axum::http::HeaderName>(),
                    value.parse::<axum::http::HeaderValue>(),
                ) {
                    response.headers_mut().insert(name, value);
                }
            }
            response
        }
        Reply::Raw {
            status,
            content_type,
            body,
            headers,
        } => {
            // A unique response id per request, like the JSON reply above, so
            // receipt rows never collide across streamed answers.
            let body = body.replace(
                "chatcmpl-fake",
                &format!("chatcmpl-{}", uuid::Uuid::new_v4()),
            );
            let mut response = Response::builder()
                .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
                .header(axum::http::header::CONTENT_TYPE, content_type)
                .body(axum::body::Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            for (name, value) in headers {
                if let (Ok(name), Ok(value)) = (
                    name.parse::<axum::http::HeaderName>(),
                    value.parse::<axum::http::HeaderValue>(),
                ) {
                    response.headers_mut().insert(name, value);
                }
            }
            response
        }
        Reply::Status(status) => StatusCode::from_u16(status)
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
            .into_response(),
    }
}

async fn models_handler() -> Json<Value> {
    Json(json!({
        "object": "list",
        "data": [{ "id": "phi4-mini:latest", "object": "model", "owned_by": "fake" }]
    }))
}

/// Any GET returns a model list; any other method is treated as a chat call.
async fn dispatch(
    State(state): State<FakeState>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if method == Method::GET {
        models_handler().await.into_response()
    } else {
        chat_handler(State(state), headers, body).await
    }
}

/// Start a fake provider on an ephemeral port. Call from a long-lived runtime.
pub async fn fake_provider(reply: Reply) -> FakeProvider {
    let state = FakeState {
        reply: Arc::new(Mutex::new(reply)),
        requests: Arc::new(Mutex::new(Vec::new())),
        hits: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new().fallback(dispatch).with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake provider");
    let addr = listener.local_addr().expect("fake addr");
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("fake provider serve");
    });
    FakeProvider { addr, state }
}

/// A base URL on a closed port, to force a connect error.
pub fn closed_provider_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind closed");
    let port = listener.local_addr().expect("closed addr").port();
    drop(listener);
    format!("http://127.0.0.1:{port}/v1")
}

// ---------------------------------------------------------------------------
// Locked chat history: what the chat page does in the browser.
// ---------------------------------------------------------------------------

/// The private key each test page holds, by session cookie.
static PAGE_KEYS: Mutex<Vec<(String, crypto_box::SecretKey)>> = Mutex::new(Vec::new());

fn page_key(cookie: &str) -> Option<crypto_box::SecretKey> {
    let keys = PAGE_KEYS.lock().unwrap();
    keys.iter()
        .rev()
        .find(|(held_by, _)| held_by == cookie)
        .map(|(_, key)| key.clone())
}

pub fn base64_of(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Give a second session of the same person the key, like unlocking with the
/// password on a second device.
pub fn copy_page_key(from: &str, to: &str) {
    let key = page_key(from).expect("a key to copy");
    PAGE_KEYS.lock().unwrap().push((to.to_string(), key));
}

/// A stand-in for a key copy locked with a password. The hub cannot open it, so
/// it only checks the shape.
pub fn password_copy() -> Value {
    json!({
        "alg": "argon2id13", "ops": 3, "mem": 67_108_864u64,
        "salt": base64_of(&[1; 16]), "nonce": base64_of(&[2; 24]), "data": base64_of(&[3; 48]),
    })
}

pub fn recovery_copy() -> Value {
    json!({ "alg": "blake2b", "nonce": base64_of(&[4; 24]), "data": base64_of(&[5; 48]) })
}

/// Make a chat key the way the page does and store its public half. `password`
/// is `None` for a guest.
pub async fn try_lock_chats(
    addr: SocketAddr,
    cookie: &str,
    password: Option<&str>,
) -> reqwest::Response {
    let secret = crypto_box::SecretKey::generate(&mut rand::rngs::OsRng);
    let mut body = json!({ "public_key": base64_of(secret.public_key().as_bytes()) });
    if let Some(password) = password {
        body["password"] = json!(password);
        body["password_locked"] = password_copy();
        body["recovery_locked"] = recovery_copy();
    }
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/me/chat-key"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("make chat key");
    if response.status() == 201 {
        PAGE_KEYS.lock().unwrap().push((cookie.to_string(), secret));
    }
    response
}

pub async fn lock_chats(addr: SocketAddr, cookie: &str, password: Option<&str>) {
    let response = try_lock_chats(addr, cookie, password).await;
    assert_eq!(response.status(), 201, "chat key stored");
}

/// Open one saved value with the page's private key. Panics when it is not a
/// sealed box for this person, so a plain value can never pass.
pub fn open_text(cookie: &str, sealed: &str) -> String {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(sealed)
        .unwrap_or_else(|_| panic!("saved text is not locked: {sealed}"));
    let opened = page_key(cookie)
        .expect("this page has a key")
        .unseal(&bytes)
        .unwrap_or_else(|_| panic!("saved text does not open with this key: {sealed}"));
    String::from_utf8(opened).expect("utf8 chat text")
}

/// `GET /me/chats/:id` with every locked title, message and source opened.
pub async fn read_chat(addr: SocketAddr, cookie: &str, chat_id: uuid::Uuid) -> Option<Value> {
    let response = reqwest::Client::new()
        .get(format!("http://{addr}/me/chats/{chat_id}"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("get chat");
    if response.status() != 200 {
        return None;
    }
    let mut chat: Value = response.json().await.expect("chat json");
    if chat["sealed"] == true {
        chat["title"] = json!(open_text(cookie, chat["title"].as_str().expect("title")));
    }
    for message in chat["messages"].as_array_mut().expect("messages") {
        if message["sealed"] != true {
            continue;
        }
        let content = open_text(cookie, message["content"].as_str().expect("content"));
        message["content"] = json!(content);
        if let Some(sources) = message["sources"].as_str() {
            message["sources"] =
                serde_json::from_str(&open_text(cookie, sources)).expect("sources json");
        }
    }
    Some(chat)
}

/// The message body the page sends: for a locked chat it adds the key it holds
/// and the earlier messages, which it opens first.
pub async fn page_body(
    addr: SocketAddr,
    cookie: &str,
    chat_id: uuid::Uuid,
    mut body: Value,
) -> Value {
    let Some(key) = page_key(cookie) else {
        return body;
    };
    let chat = read_chat(addr, cookie, chat_id).await.unwrap_or_default();
    let mut history: Vec<Value> = chat["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| json!({ "role": message["role"], "content": message["content"] }))
        .collect();
    if body["regenerate"] == true {
        if let Some(last) = history.iter().rposition(|m| m["role"] == "assistant") {
            history.remove(last);
        }
    }
    body["history"] = Value::Array(history);
    body["public_key"] = json!(base64_of(key.public_key().as_bytes()));
    body
}

/// A plain-text dump of the whole database. A compressed dump would hide the
/// very words these tests look for.
pub fn plain_dump(db_url: &str) -> String {
    let dir = env_var("TOWNCOMPUTE_PG_BIN_DIR");
    let output = std::process::Command::new(std::path::Path::new(&dir).join("pg_dump"))
        .args(["--format=plain", "--no-owner", db_url])
        .output()
        .expect("run pg_dump");
    assert!(
        output.status.success(),
        "pg_dump failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dump = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        dump.contains("chat_messages"),
        "the dump has the chat table"
    );
    dump
}

/// Where `words` appear in a dump, as they are or only base64-encoded.
pub fn words_in_dump(dump: &str, words: &[&str]) -> Vec<String> {
    use base64::Engine;
    let mut found = Vec::new();
    let lower = dump.to_lowercase();
    for word in words {
        if lower.contains(&word.to_lowercase()) {
            found.push(format!("plain: {word}"));
        }
    }
    let is_base64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    for token in dump.split(|c: char| !is_base64(c)) {
        if token.len() < 12 {
            continue;
        }
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(token) {
            let text = String::from_utf8_lossy(&bytes).to_lowercase();
            for word in words {
                if text.contains(&word.to_lowercase()) {
                    found.push(format!("base64: {word}"));
                }
            }
        }
    }
    found
}
