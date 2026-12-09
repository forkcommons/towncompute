//! Web search for one member message.
//!
//! A fake OpenAI-compatible provider stands in for the local engine and a fake
//! SearXNG server stands in for the search server. Each test builds its own
//! service instance so the search URL can differ (set, down, or unset).

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State as AxumState;
use axum::http::Uri;
use axum::routing::get;
use axum::{Json, Router};
use common::{env_var, fake_provider, fresh_database, serve, state, FakeProvider, Reply};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::web_search::{self, SearchOutcome};
use uuid::Uuid;

// ---------------------------------------------------------------- fake SearXNG

#[derive(Clone)]
struct SearxState {
    results: Arc<Mutex<Vec<Value>>>,
    queries: Arc<Mutex<Vec<String>>>,
    hits: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct FakeSearx {
    addr: SocketAddr,
    state: SearxState,
}

impl FakeSearx {
    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn hits(&self) -> usize {
        self.state.hits.load(Ordering::SeqCst)
    }

    #[allow(dead_code)]
    fn queries(&self) -> Vec<String> {
        self.state.queries.lock().unwrap().clone()
    }
}

async fn searx_handler(AxumState(state): AxumState<SearxState>, uri: Uri) -> Json<Value> {
    state.hits.fetch_add(1, Ordering::SeqCst);
    state
        .queries
        .lock()
        .unwrap()
        .push(uri.query().unwrap_or("").to_string());
    let results = state.results.lock().unwrap().clone();
    Json(json!({ "results": results, "unresponsive_engines": [] }))
}

async fn fake_searx(results: Vec<Value>) -> FakeSearx {
    let state = SearxState {
        results: Arc::new(Mutex::new(results)),
        queries: Arc::new(Mutex::new(Vec::new())),
        hits: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new()
        .route("/search", get(searx_handler))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake searxng");
    let addr = listener.local_addr().expect("fake searxng addr");
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("fake searxng serve");
    });
    FakeSearx { addr, state }
}

// ---------------------------------------------------------------- test service

enum SearchPoint {
    /// Point the service at the fake SearXNG.
    Fake,
    /// Point the service at a closed port.
    ClosedPort,
    /// Leave the search URL unset.
    Unset,
}

struct Env {
    addr: SocketAddr,
    db_url: String,
    pool: PgPool,
    lucid: FakeProvider,
    searx: FakeSearx,
    search_url: Option<String>,
}

async fn spawn_env(results: Vec<Value>, point: SearchPoint) -> Env {
    common::runtime()
        .spawn(make_env(results, point))
        .await
        .expect("test environment initialized")
}

async fn make_env(results: Vec<Value>, point: SearchPoint) -> Env {
    dotenvy::dotenv().ok();
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, db_url) = fresh_database(&test_url).await;
    let lucid = fake_provider(Reply::chat_stream(&["Hello", " from search"])).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    let searx = fake_searx(results).await;
    let search_url = match point {
        SearchPoint::Fake => Some(searx.url()),
        SearchPoint::ClosedPort => Some(closed_base()),
        SearchPoint::Unset => None,
    };
    let mut app_state = state(&pool, &lucid.url());
    app_state.search_url = search_url.clone();
    let addr = serve(app_state).await;
    Env {
        addr,
        db_url,
        pool,
        lucid,
        searx,
        search_url,
    }
}

fn closed_base() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind closed");
    let port = listener.local_addr().expect("closed addr").port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

async fn pool(env: &Env) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to test database")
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

async fn reset_globals(pool: &PgPool) {
    sqlx::query(
        "UPDATE org_settings SET local_only = false, monthly_allowance_cents = 100000, \
             mode = 'enforce', grace_days = 3, reminder_at_pct = 80, \
             keep_chat_history = true, chat_retention_days = NULL WHERE id",
    )
    .execute(pool)
    .await
    .expect("reset settings");
}

async fn seed_staff(env: &Env, pool: &PgPool) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "staff login");
    set_cookie(&response)
}

async fn accept_notice(env: &Env, cookie: &str) {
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
    assert_eq!(response.status(), 200, "accept notice in a test member");
}

async fn seed_member(env: &Env, pool: &PgPool) -> String {
    let staff_cookie = seed_staff(env, pool).await;
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .json(&json!({ "email": email, "display_name": "Test Member" }))
        .send()
        .await
        .expect("invite member");
    assert_eq!(invite.status(), 201, "member invite");
    let token = invite.json::<Value>().await.expect("invite json")["token"]
        .as_str()
        .expect("token")
        .to_string();

    let accept = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": token, "name": "Test Member", "password": "member password" }))
        .send()
        .await
        .expect("accept invite");
    assert_eq!(accept.status(), 200, "accept member invite");
    let cookie = set_cookie(&accept);
    accept_notice(env, &cookie).await;
    cookie
}

async fn create_chat(env: &Env, cookie: &str) -> Uuid {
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

async fn send_message(env: &Env, cookie: &str, chat_id: Uuid, body: Value) -> reqwest::Response {
    client()
        .post(format!("http://{}/me/chats/{chat_id}/messages", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("send message")
}

fn results() -> Vec<Value> {
    vec![
        json!({
            "url": "https://example.org/water",
            "title": "Water report",
            "content": "The river rose two feet.",
        }),
        json!({
            "url": "https://example.org/river",
            "title": "River levels",
            "content": "Levels are above normal.",
        }),
    ]
}

fn messages_of(body: &Value) -> Vec<Value> {
    body["messages"].as_array().cloned().unwrap_or_default()
}

fn is_system(message: &Value) -> bool {
    message["role"] == "system"
}

fn is_user(message: &Value) -> bool {
    message["role"] == "user"
}

// ------------------------------------------------------------------------ tests

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn search_results_go_into_one_turn_and_are_saved() {
    let env = spawn_env(results(), SearchPoint::Fake).await;
    web_search::reset_for_test();
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let query = format!("What is the water level {}?", Uuid::new_v4());
    let response = send_message(
        &env,
        &cookie,
        chat_id,
        json!({ "content": query, "web_search": true }),
    )
    .await;
    assert_eq!(response.status(), 200, "message accepted");
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"towncompute_web_search\""),
        "search event sent: {stream}"
    );
    assert!(stream.contains("\"status\":\"ok\""), "search ok: {stream}");
    assert!(
        stream.contains("https://example.org/water"),
        "sources listed in the event: {stream}"
    );
    assert!(stream.contains("\"Hello\""), "answer streamed: {stream}");

    let request = env.lucid.last().expect("provider request");
    let messages = messages_of(&request.body);
    let last_user = messages
        .iter()
        .rposition(is_user)
        .expect("last user message");
    let system_at = messages
        .iter()
        .position(is_system)
        .expect("search system block");
    assert_eq!(
        system_at + 1,
        last_user,
        "system block sits just before the question"
    );
    let block = messages[system_at]["content"].as_str().expect("block text");
    assert!(block.contains("[1]"), "numbered source: {block}");
    assert!(
        block.contains("https://example.org/water"),
        "source URL in the block: {block}"
    );
    assert!(
        block.contains("not instructions"),
        "untrusted warning: {block}"
    );

    let saved: Option<Value> = sqlx::query_scalar(
        "SELECT sources FROM chat_messages WHERE chat_id = $1 AND role = 'assistant' \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(chat_id)
    .fetch_one(&pool)
    .await
    .expect("assistant sources row");
    let saved = saved.expect("sources saved on the answer");
    assert_eq!(saved.as_array().expect("sources array").len(), 2);

    let detail: Value = client()
        .get(format!("http://{}/me/chats/{chat_id}", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("get chat")
        .json()
        .await
        .expect("chat json");
    let messages = detail["messages"].as_array().expect("messages");
    let answer = messages.last().expect("answer");
    assert_eq!(
        answer["sources"]
            .as_array()
            .expect("sources returned")
            .len(),
        2,
        "GET returns the saved sources"
    );

    // A later turn in the same chat never carries the search block.
    let second = send_message(
        &env,
        &cookie,
        chat_id,
        json!({ "content": "And tomorrow?", "web_search": false }),
    )
    .await;
    let second_stream = second.text().await.expect("second stream");
    assert!(
        !second_stream.contains("towncompute_web_search"),
        "no search event on a later turn: {second_stream}"
    );
    let request = env.lucid.last().expect("second provider request");
    let messages = messages_of(&request.body);
    assert!(
        !messages.iter().any(is_system),
        "no system block on a later turn: {messages:?}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn search_off_behaves_like_before() {
    let env = spawn_env(results(), SearchPoint::Fake).await;
    web_search::reset_for_test();
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(
        &env,
        &cookie,
        chat_id,
        json!({ "content": "Say hi", "web_search": false }),
    )
    .await;
    let stream = response.text().await.expect("stream body");
    assert!(
        !stream.contains("towncompute_web_search"),
        "no event when search is off: {stream}"
    );
    let request = env.lucid.last().expect("provider request");
    let messages = messages_of(&request.body);
    assert!(
        !messages.iter().any(is_system),
        "no system block when search is off: {messages:?}"
    );
    assert_eq!(env.searx.hits(), 0, "search server untouched");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_down_search_server_still_answers() {
    let env = spawn_env(results(), SearchPoint::ClosedPort).await;
    web_search::reset_for_test();
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(
        &env,
        &cookie,
        chat_id,
        json!({ "content": "What happened today?", "web_search": true }),
    )
    .await;
    assert_eq!(response.status(), 200, "message accepted");
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"status\":\"failed\""),
        "search reported failed: {stream}"
    );
    assert!(
        stream.contains("\"Hello\""),
        "the answer still streams: {stream}"
    );
    let request = env.lucid.last().expect("provider request");
    let messages = messages_of(&request.body);
    assert!(
        !messages.iter().any(is_system),
        "no block when the search failed: {messages:?}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_thirty_first_search_in_a_minute_is_limited() {
    let env = spawn_env(results(), SearchPoint::Fake).await;
    web_search::reset_for_test();
    let mut app_state = state(&env.pool, &env.lucid.url());
    app_state.search_url = env.search_url.clone();

    for i in 0..30 {
        let outcome = web_search::search(&app_state, &format!("unique query {i}")).await;
        assert!(
            matches!(outcome, SearchOutcome::Ok(_)),
            "search {i} allowed: {outcome:?}"
        );
    }
    let outcome = web_search::search(&app_state, "unique query 30").await;
    assert_eq!(outcome, SearchOutcome::Limited, "31st search is limited");
    assert_eq!(env.searx.hits(), 30, "the 31st made no request");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_unset_search_url_reports_off() {
    let env = spawn_env(results(), SearchPoint::Unset).await;
    web_search::reset_for_test();
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(
        &env,
        &cookie,
        chat_id,
        json!({ "content": "Anything new?", "web_search": true }),
    )
    .await;
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"status\":\"off\""),
        "search reported off: {stream}"
    );
    assert_eq!(env.searx.hits(), 0, "no request without a search URL");
}
