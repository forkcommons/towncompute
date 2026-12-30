//! Join codes, the two-way enroll-back route, and waiting out a busy engine.

mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use common::{env_var, fresh_database, serve, state};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::join_code::{token_hash, JoinCode};
use towncompute_service::lucid_admin::LucidAdmin;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TOKEN: &str = "join-test-control-token";
const PEER_ID: &str = "12D3KooWJOINHUB";

#[derive(Clone, Default)]
struct StubState {
    enroll_bodies: Arc<Mutex<Vec<Value>>>,
    invitation: Arc<Mutex<Option<Value>>>,
}

async fn stub_handler(
    State(stub): State<StubState>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let authorized = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(|value| value == format!("Bearer {TOKEN}"))
        .unwrap_or(false);
    if !authorized {
        return (StatusCode::UNAUTHORIZED, "bad token").into_response();
    }
    let path = headers
        .get("x-test-path")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match (method, path.as_str()) {
        (Method::GET, "/cluster") => Json(json!({
            "cluster_enabled": true,
            "local_node": {"peer_id": PEER_ID, "device_name": "Hub"},
            "connected_peers": [],
            "enrolled_peers": [],
        }))
        .into_response(),
        (Method::POST, "/invitations") => {
            let value = stub.invitation.lock().unwrap().clone().unwrap_or_else(|| {
                json!({
                    "invitation": "lucid://join/hub-invite",
                    "expires_at": (chrono::Utc::now() + chrono::Duration::minutes(15)).to_rfc3339(),
                })
            });
            (StatusCode::CREATED, Json(value)).into_response()
        }
        (Method::POST, "/enroll") => {
            stub.enroll_bodies.lock().unwrap().push(parsed);
            (
                StatusCode::ACCEPTED,
                Json(json!({"state": "pending", "message": "Asked to join."})),
            )
                .into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    stub: StubState,
    stub_url: String,
    _token_dir: PathBuf,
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

    let stub = StubState::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let stub_addr = listener.local_addr().expect("stub addr");
    let app = Router::new()
        .route("/api/lucid/{*rest}", axum::routing::any(stub_with_path))
        .with_state(stub.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.expect("stub serve") });

    let token_dir = std::env::temp_dir().join(format!("tc-join-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&token_dir).expect("token dir");
    let token_file = token_dir.join("control-token");
    std::fs::write(&token_file, TOKEN).expect("write token");

    std::env::set_var("LUCIDD_P2P_PORT", "4002");
    std::env::set_var("BIND_ADDR", "0.0.0.0:8090");

    // The control routes prefer the saved staff setting over the state's
    // default. Point the shared database at this test's stub up front, so no
    // test depends on which test ran first (or on a later test restoring it).
    let stub_url = format!("http://{stub_addr}/v1");
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(&stub_url)
        .execute(&pool)
        .await
        .expect("point the saved engine URL at the stub");

    let mut app_state = state(&pool, &stub_url);
    app_state.lucid_admin = LucidAdmin::with_token_file(&token_file);
    let addr = serve(app_state).await;
    TestEnv {
        addr,
        db_url,
        stub,
        stub_url,
        _token_dir: token_dir,
    }
}

/// Keep the request path available to the shared stub handler.
async fn stub_with_path(
    State(stub): State<StubState>,
    method: Method,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    let mut headers = headers;
    if let Ok(value) = HeaderValue::from_str(uri.path().trim_start_matches("/api/lucid")) {
        headers.insert("x-test-path", value);
    }
    stub_handler(State(stub), method, headers, body).await
}

async fn pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&env.db_url)
        .await
        .expect("connect")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn staff_cookie(env: &TestEnv) -> String {
    let pool = pool(env).await;
    sqlx::query("DELETE FROM staff_credentials")
        .execute(&pool)
        .await
        .ok();
    let email = format!("join-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(&pool, &email, "Join Staff", password)
        .await
        .expect("create staff");
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "staff login");
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

async fn make_invitation(env: &TestEnv, cookie: &str) -> Value {
    let response = client()
        .post(format!("http://{}/admin/lucid/invitations", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "ttl_seconds": 900 }))
        .send()
        .await
        .expect("invitations");
    assert_eq!(response.status(), 200);
    response.json().await.expect("invitations json")
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn join_code_carries_everything_the_helper_needs() {
    common::runtime().block_on(async {
        let _guard = TEST_LOCK.lock().await;
        let env = test_env().await;
        let cookie = staff_cookie(env).await;
        let body = make_invitation(env, &cookie).await;

        let code = body["join_code"].as_str().expect("join_code string");
        let decoded = JoinCode::decode(code).expect("code decodes");
        assert_eq!(decoded.invitation, "lucid://join/hub-invite");
        assert_eq!(decoded.hub_url, decoded.hub_url.trim());
        assert!(decoded.hub_url.starts_with("http://"));
        assert!(decoded.hub_url.ends_with(":8090"));
        assert!(!decoded.bootstrap.is_empty(), "at least one LAN address");
        for address in &decoded.bootstrap {
            assert!(
                address.starts_with("/ip4/")
                    && address.contains("/tcp/4002/p2p/")
                    && address.ends_with(PEER_ID),
                "bootstrap address shape: {address}"
            );
        }
        assert!(!decoded.back_token.is_empty());

        // Only the hash is stored, with the invitation's expiry.
        let pool = pool(env).await;
        let stored: Option<(
            String,
            chrono::DateTime<chrono::Utc>,
            Option<chrono::DateTime<chrono::Utc>>,
        )> = sqlx::query_as(
            "SELECT token_hash, expires_at, used_at FROM helper_back_tokens WHERE token_hash = $1",
        )
        .bind(token_hash(&decoded.back_token))
        .fetch_optional(&pool)
        .await
        .expect("token row");
        let (hash, expires_at, used_at) = stored.expect("token stored");
        assert_eq!(hash, token_hash(&decoded.back_token));
        assert!(used_at.is_none());
        assert!(expires_at > chrono::Utc::now() + chrono::Duration::minutes(10));
        let plain = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM helper_back_tokens WHERE token_hash = $1",
        )
        .bind(&decoded.back_token)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(plain, 0, "the raw token is never stored");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn enroll_back_works_once_and_names_plain_errors() {
    common::runtime().block_on(async {
        let _guard = TEST_LOCK.lock().await;
        let env = test_env().await;
        env.stub.enroll_bodies.lock().unwrap().clear();

        // A valid, unexpired token.
        let token = "fresh-back-token";
        let pool = pool(env).await;
        sqlx::query("INSERT INTO helper_back_tokens (token_hash, expires_at) VALUES ($1, now() + interval '10 minutes')")
            .bind(token_hash(token))
            .execute(&pool)
            .await
            .expect("insert token");

        let response = client()
            .post(format!("http://{}/helper/enroll-back", env.addr))
            .json(&json!({ "back_token": token, "invitation": "lucid://join/helper-invite" }))
            .send()
            .await
            .expect("enroll back");
        assert_eq!(response.status(), 200);
        let calls = env.stub.enroll_bodies.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["invitation"], "lucid://join/helper-invite");

        // The same token again: refused, plain words.
        let again = client()
            .post(format!("http://{}/helper/enroll-back", env.addr))
            .json(&json!({ "back_token": token, "invitation": "lucid://join/helper-invite" }))
            .send()
            .await
            .expect("reused token");
        assert_eq!(again.status(), 400);
        let body: Value = again.json().await.expect("json");
        assert!(
            body["error"].as_str().unwrap_or_default().contains("already used"),
            "{body}"
        );

        // A token nobody issued.
        let wrong = client()
            .post(format!("http://{}/helper/enroll-back", env.addr))
            .json(&json!({ "back_token": "not-a-token", "invitation": "lucid://join/x" }))
            .send()
            .await
            .expect("wrong token");
        assert_eq!(wrong.status(), 400);

        // An expired token.
        let expired = "expired-back-token";
        sqlx::query("INSERT INTO helper_back_tokens (token_hash, expires_at) VALUES ($1, now() - interval '1 minute')")
            .bind(token_hash(expired))
            .execute(&pool)
            .await
            .expect("insert expired");
        let response = client()
            .post(format!("http://{}/helper/enroll-back", env.addr))
            .json(&json!({ "back_token": expired, "invitation": "lucid://join/x" }))
            .send()
            .await
            .expect("expired token");
        assert_eq!(response.status(), 400);
        assert_eq!(env.stub.enroll_bodies.lock().unwrap().len(), 1, "no extra enroll");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_join_in_both_directions_spends_its_code_and_is_recorded() {
    common::runtime().block_on(async {
        let _guard = TEST_LOCK.lock().await;
        let env = test_env().await;
        env.stub.enroll_bodies.lock().unwrap().clear();
        let token = "both-ways-token";
        let pool = pool(env).await;
        sqlx::query("INSERT INTO helper_back_tokens (token_hash, expires_at) VALUES ($1, now() + interval '10 minutes')")
            .bind(token_hash(token))
            .execute(&pool)
            .await
            .expect("insert token");
        let count = "SELECT count(*) FROM lucid_actions \
                     WHERE person_name = 'A joining computer' AND outcome = 'ok'";
        let before: i64 = sqlx::query_scalar(count).fetch_one(&pool).await.unwrap();
        let send = |body: Value| {
            client()
                .post(format!("http://{}/helper/enroll-back", env.addr))
                .json(&body)
                .send()
        };

        let wrong = send(json!({ "back_token": "not-a-token", "joined": true }));
        assert_eq!(wrong.await.expect("wrong token").status(), 400);
        let done = send(json!({ "back_token": token, "joined": true }));
        assert_eq!(done.await.expect("joined").status(), 200);
        let after: i64 = sqlx::query_scalar(count).fetch_one(&pool).await.unwrap();
        assert_eq!(after, before + 1);

        // Somebody else with a copy of the code cannot use it any more.
        let copy = send(json!({ "back_token": token, "invitation": "lucid://join/other" }));
        assert_eq!(copy.await.expect("copy").status(), 400);
        assert!(env.stub.enroll_bodies.lock().unwrap().is_empty());
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn restart_answers_plainly() {
    common::runtime().block_on(async {
        let _guard = TEST_LOCK.lock().await;
        let env = test_env().await;
        let cookie = staff_cookie(env).await;
        let response = client()
            .post(format!("http://{}/admin/lucid/restart", env.addr))
            .header(reqwest::header::COOKIE, &cookie)
            .json(&json!({}))
            .send()
            .await
            .expect("restart");
        assert_eq!(response.status(), 200);
        let body: Value = response.json().await.expect("json");
        assert!(body["restart_requested"].is_boolean());
        assert!(body["message"].as_str().unwrap_or_default().len() > 10);
    });
}

// --- F2: wait out a busy engine --------------------------------------------

#[derive(Clone, Default)]
struct BusyState {
    remaining_503: Arc<AtomicUsize>,
    hits: Arc<AtomicUsize>,
}

async fn busy_provider(State(busy): State<BusyState>) -> Response {
    busy.hits.fetch_add(1, Ordering::SeqCst);
    if busy.remaining_503.load(Ordering::SeqCst) > 0 {
        busy.remaining_503.fetch_sub(1, Ordering::SeqCst);
        let mut response = (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "queue full"})),
        )
            .into_response();
        response
            .headers_mut()
            .insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("1"));
        return response;
    }
    Json(json!({
        "id": "chatcmpl-busy",
        "object": "chat.completion",
        "model": "phi4-mini:latest",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "free at last"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 2, "completion_tokens": 3},
    }))
    .into_response()
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn chat_waits_through_503_then_answers() {
    common::runtime().block_on(async {
        let _guard = TEST_LOCK.lock().await;
        let env = test_env().await;
        let cookie = staff_cookie(env).await;

        let busy = BusyState::default();
        busy.remaining_503.store(2, Ordering::SeqCst);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind busy");
        let busy_addr = listener.local_addr().expect("busy addr");
        let app = Router::new()
            .fallback(busy_provider)
            .with_state(busy.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.expect("busy serve") });

        let pool = pool(env).await;
        sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
            .bind(format!("http://{busy_addr}/v1"))
            .execute(&pool)
            .await
            .expect("point at busy");
        sqlx::query("UPDATE org_settings SET local_only = false, monthly_allowance_cents = 100000, mode = 'enforce' WHERE id")
            .execute(&pool)
            .await
            .ok();

        let started = Instant::now();
        let response = client()
            .post(format!("http://{}/v1/chat/completions", env.addr))
            .header(reqwest::header::COOKIE, &cookie)
            .json(&json!({
                "model": "phi4-mini:latest",
                "messages": [{"role": "user", "content": "hello"}],
            }))
            .send()
            .await
            .expect("chat");
        assert_eq!(response.status(), 200, "answered after waiting");
        let body: Value = response.json().await.expect("json");
        assert_eq!(
            body["choices"][0]["message"]["content"], "free at last",
            "{body}"
        );
        assert_eq!(busy.hits.load(Ordering::SeqCst), 3, "two 503s then the answer");
        assert!(
            started.elapsed() >= Duration::from_secs(2),
            "honoured both Retry-After waits, took {:?}",
            started.elapsed()
        );

        // A burst of 24 member chats on an 8-slot model can keep one member
        // waiting about 80 s. Stay busy past the old 30-second cap: 32 more
        // 503s at Retry-After 1 is roughly 32 seconds, then the answer.
        let hits_before = busy.hits.load(Ordering::SeqCst);
        busy.remaining_503.store(32, Ordering::SeqCst);
        let started_long = Instant::now();
        let response = client()
            .post(format!("http://{}/v1/chat/completions", env.addr))
            .header(reqwest::header::COOKIE, &cookie)
            .json(&json!({
                "model": "phi4-mini:latest",
                "messages": [{"role": "user", "content": "hello again"}],
            }))
            .send()
            .await
            .expect("chat");
        assert_eq!(
            response.status(),
            200,
            "kept waiting past the old 30-second cap"
        );
        assert_eq!(
            busy.remaining_503.load(Ordering::SeqCst),
            0,
            "drained every 503"
        );
        assert!(
            started_long.elapsed() >= Duration::from_secs(31),
            "waited more than 30 seconds, took {:?}",
            started_long.elapsed()
        );
        assert_eq!(
            busy.hits.load(Ordering::SeqCst) - hits_before,
            33,
            "32 503s then the answer"
        );

        // Put the engine back for later tests in this file.
        sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
            .bind(&env.stub_url)
            .execute(&pool)
            .await
            .ok();
    });
}
