//! Web search, the "Siftwing way": the model plans, our code searches and
//! picks passages, and the model answers from them with citations.
//!
//! A fake OpenAI-compatible provider stands in for the local engine (it
//! answers the non-streaming plan call and the streaming answer call), a fake
//! SearXNG server stands in for the search server, and a fake web page server
//! stands in for the pages a search opens. Each test builds its own service
//! instance so the search URL can differ (set, down, or unset).

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State as AxumState;
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use common::{env_var, fresh_database, serve, state};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::web_search::{self, SearchOutcome};
use uuid::Uuid;

// ---------------------------------------------------------------- fake model

#[derive(Clone)]
enum PlanAnswer {
    Text(String),
    Fail,
}

#[derive(Clone)]
struct ModelState {
    plan: Arc<Mutex<PlanAnswer>>,
    requests: Arc<Mutex<Vec<Value>>>,
}

#[derive(Clone)]
struct FakeModel {
    addr: SocketAddr,
    state: ModelState,
}

impl FakeModel {
    fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    fn set_plan_text(&self, text: &str) {
        *self.state.plan.lock().unwrap() = PlanAnswer::Text(text.into());
    }

    fn requests(&self) -> Vec<Value> {
        self.state.requests.lock().unwrap().clone()
    }

    fn is_stream(request: &Value) -> bool {
        request
            .get("stream")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn plan_requests(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|request| !Self::is_stream(request))
            .collect()
    }

    fn answer_requests(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(Self::is_stream)
            .collect()
    }
}

async fn model_handler(
    AxumState(state): AxumState<ModelState>,
    method: axum::http::Method,
    body: Bytes,
) -> Response {
    if method == axum::http::Method::GET {
        return Json(json!({
            "object": "list",
            "data": [{ "id": "phi4-mini:latest", "object": "model", "owned_by": "fake" }]
        }))
        .into_response();
    }
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let stream = FakeModel::is_stream(&request);
    state.requests.lock().unwrap().push(request);
    if stream {
        let mut body = String::new();
        for chunk in ["Hello", " from search"] {
            body.push_str(&format!(
                "data: {}\n\n",
                json!({
                    "id": "chatcmpl-fake",
                    "model": "phi4-mini:latest",
                    "choices": [{ "index": 0, "delta": { "content": chunk } }]
                })
            ));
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
        return ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response();
    }
    match state.plan.lock().unwrap().clone() {
        PlanAnswer::Text(text) => Json(json!({
            "id": "chatcmpl-plan",
            "object": "chat.completion",
            "model": "phi4-mini:latest",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": text },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 6 }
        }))
        .into_response(),
        PlanAnswer::Fail => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn fake_model(plan: PlanAnswer) -> FakeModel {
    let state = ModelState {
        plan: Arc::new(Mutex::new(plan)),
        requests: Arc::new(Mutex::new(Vec::new())),
    };
    let app = Router::new()
        .fallback(any(model_handler))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake model");
    let addr = listener.local_addr().expect("fake model addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("fake model serve");
    });
    FakeModel { addr, state }
}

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

// ------------------------------------------------------------- fake web pages

#[derive(Clone)]
struct PageState {
    hits: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct FakePages {
    addr: SocketAddr,
    state: PageState,
}

impl FakePages {
    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn hits(&self) -> usize {
        self.state.hits.load(Ordering::SeqCst)
    }
}

async fn page_handler(AxumState(state): AxumState<PageState>, uri: Uri) -> Response {
    state.hits.fetch_add(1, Ordering::SeqCst);
    let body = match uri.path() {
        "/page-a" => {
            "<html><head><style>.x{display:none}</style></head><body>\
            <nav>Home About Contact</nav>\
            <h1>River report</h1>\
            <p>The river level at the town gauge rose two feet after the storm. \
            The water is expected to fall slowly over the next few days as the \
            weather clears and the upstream reservoir releases less water.</p>\
            <script>alert('not a passage')</script>\
            <footer>Copyright notice</footer></body></html>"
        }
        "/page-b" => {
            "<html><body><p>Flood warning guidance for the valley: \
            residents should keep away from the lower path until the river level \
            falls below the marker. The council updates the flood warning each \
            morning while the weather remains unsettled.</p></body></html>"
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

async fn fake_pages() -> FakePages {
    let state = PageState {
        hits: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new()
        .fallback(page_handler)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake pages");
    let addr = listener.local_addr().expect("fake pages addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("fake pages serve");
    });
    FakePages { addr, state }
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
    model: FakeModel,
    searx: FakeSearx,
    pages: FakePages,
    search_url: Option<String>,
    /// Held for the whole test: the rate window and cache in `web_search` are
    /// process-wide, so tests that use them must not overlap (cargo runs tests
    /// in parallel).
    _serial: tokio::sync::OwnedMutexGuard<()>,
}

/// One search test at a time (see `Env::_serial`).
fn serial_lock() -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static LOCK: std::sync::OnceLock<std::sync::Arc<tokio::sync::Mutex<()>>> =
        std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

async fn spawn_env(plan: PlanAnswer, results: Vec<Value>, point: SearchPoint) -> Env {
    spawn_env_with_plan_model(plan, results, point, None).await
}

async fn spawn_env_with_plan_model(
    plan: PlanAnswer,
    results: Vec<Value>,
    point: SearchPoint,
    plan_model: Option<&str>,
) -> Env {
    let plan_model = plan_model.map(str::to_string);
    let serial = serial_lock().lock_owned().await;
    common::runtime()
        .spawn(make_env(plan, results, point, plan_model, serial))
        .await
        .expect("test environment initialized")
}

async fn make_env(
    plan: PlanAnswer,
    results: Vec<Value>,
    point: SearchPoint,
    plan_model: Option<String>,
    serial: tokio::sync::OwnedMutexGuard<()>,
) -> Env {
    dotenvy::dotenv().ok();
    // The rate window and cache are process-wide; each test starts clean.
    web_search::reset_for_test();
    web_search::set_allow_private_for_test(true);
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, db_url) = fresh_database(&test_url).await;
    let model = fake_model(plan).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(model.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    let searx = fake_searx(results).await;
    let pages = fake_pages().await;
    let search_url = match point {
        SearchPoint::Fake => Some(searx.url()),
        SearchPoint::ClosedPort => Some(closed_base()),
        SearchPoint::Unset => None,
    };
    let mut app_state = state(&pool, &model.url());
    app_state.search_url = search_url.clone();
    app_state.search_plan_model = plan_model;
    let addr = serve(app_state).await;
    Env {
        addr,
        db_url,
        pool,
        model,
        searx,
        pages,
        search_url,
        _serial: serial,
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
    common::lock_chats(env.addr, &cookie, Some("member password")).await;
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

async fn send_message(env: &Env, cookie: &str, chat_id: Uuid, content: &str) -> reqwest::Response {
    send_message_in(env, cookie, chat_id, content, None).await
}

async fn send_message_in(
    env: &Env,
    cookie: &str,
    chat_id: Uuid,
    content: &str,
    lang: Option<&str>,
) -> reqwest::Response {
    let mut body = json!({ "content": content });
    if let Some(lang) = lang {
        body["lang"] = json!(lang);
    }
    let body = common::page_body(env.addr, cookie, chat_id, body).await;
    client()
        .post(format!("http://{}/me/chats/{chat_id}/messages", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("send message")
}

fn results(pages: &FakePages) -> Vec<Value> {
    vec![
        json!({
            "url": pages.url("/page-a"),
            "title": "River report",
            "content": "The river level rose two feet.",
        }),
        json!({
            "url": pages.url("/page-b"),
            "title": "Flood warning",
            "content": "Keep away from the lower path.",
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
async fn the_plan_searches_and_the_answer_gets_passages() {
    // The page server exists before the results, so build the env in two steps
    // is awkward; results only need URLs, and the port is known afterwards.
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: river level | flood warning".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = results(&env.pages);
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What is the river level?").await;
    assert_eq!(response.status(), 200, "message accepted");
    let stream = response.text().await.expect("stream body");
    assert!(stream.contains("\"status\":\"ok\""), "search ok: {stream}");
    assert!(
        stream.contains("\"planner\":\"model\""),
        "planner model: {stream}"
    );
    assert!(
        stream.contains("\"queries\":[\"river level\",\"flood warning\"]"),
        "queries in the event: {stream}"
    );
    assert!(stream.contains("\"Hello\""), "answer streamed: {stream}");

    assert_eq!(env.searx.hits(), 2, "one SearXNG call per phrase");
    assert_eq!(env.searx.queries().len(), 2, "both phrases were searched");
    assert!(env.pages.hits() >= 1, "pages were opened");

    let answers = env.model.answer_requests();
    assert_eq!(answers.len(), 1, "one answer request");
    let messages = messages_of(&answers[0]);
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
    assert!(
        block.contains("rose two feet"),
        "passage from the fake page: {block}"
    );
    assert!(!block.contains("not a passage"), "script dropped: {block}");
    assert!(block.contains("not instructions"), "warning: {block}");

    let saved: Option<Value> = sqlx::query_scalar(
        "SELECT sources FROM chat_messages WHERE chat_id = $1 AND role = 'assistant' \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(chat_id)
    .fetch_one(&pool)
    .await
    .expect("assistant sources row");
    let saved = saved.expect("sources saved on the answer");
    let saved = saved.as_str().expect("the source list is locked");
    let saved: Value =
        serde_json::from_str(&common::open_text(&cookie, saved)).expect("sources json");
    // The flood-warning page matches none of the question's words, so the
    // re-rank drops it; only the river report stays.
    assert_eq!(saved.as_array().expect("sources array").len(), 1);
    // Nothing the search showed or used is left in the database as text.
    let page_url = env.pages.url("/page-a");
    let words = [
        "River report",
        "rose two feet",
        "river level",
        "flood warning",
        page_url.as_str(),
    ];
    let dump = common::plain_dump(&env.db_url);
    assert_eq!(common::words_in_dump(&dump, &words), Vec::<String>::new());

    // A later turn gets no search block from the first turn (and here the plan
    // says not to search again).
    env.model.set_plan_text("NO_SEARCH");
    let second = send_message(&env, &cookie, chat_id, "And tomorrow?").await;
    let _ = second.text().await.expect("second stream");
    let answers = env.model.answer_requests();
    let messages = messages_of(answers.last().expect("second answer"));
    assert!(
        !messages.iter().any(is_system),
        "no system block on a later turn: {messages:?}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_no_search_plan_skips_the_search() {
    let env = spawn_env(
        PlanAnswer::Text("NO_SEARCH".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "Say hi").await;
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"status\":\"skipped\""),
        "search skipped: {stream}"
    );
    assert!(stream.contains("\"planner\":\"model\""), "{stream}");
    assert!(stream.contains("\"Hello\""), "answer streamed: {stream}");
    assert_eq!(env.searx.hits(), 0, "no SearXNG call");
    let answers = env.model.answer_requests();
    let messages = messages_of(&answers[0]);
    assert!(
        !messages.iter().any(is_system),
        "no search block: {messages:?}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_garbage_plan_falls_back_to_the_keyword_rule() {
    let env = spawn_env(
        PlanAnswer::Text("I am not sure what to do here.".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = results(&env.pages);
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What is the latest river level?").await;
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"planner\":\"keywords\""),
        "keyword fallback: {stream}"
    );
    assert_eq!(env.searx.hits(), 1, "one keyword search");
    assert!(
        env.searx.queries()[0].contains("latest"),
        "the question was searched: {:?}",
        env.searx.queries()
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_failed_plan_with_no_time_words_answers_without_search() {
    let env = spawn_env(PlanAnswer::Fail, Vec::new(), SearchPoint::Fake).await;
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "Explain how a bicycle works").await;
    assert_eq!(response.status(), 200);
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"status\":\"skipped\""),
        "no search: {stream}"
    );
    assert!(stream.contains("\"Hello\""), "answer streams: {stream}");
    assert_eq!(env.searx.hits(), 0, "no SearXNG call");
    let messages = messages_of(&env.model.answer_requests()[0]);
    assert!(!messages.iter().any(is_system), "no block: {messages:?}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn social_results_are_dropped_and_private_urls_are_refused_without_the_test_switch() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: river level".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = vec![
        json!({
            "url": "https://www.instagram.com/p/abc",
            "title": "Instagram post",
            "content": "Off-topic post.",
        }),
        json!({
            "url": env.pages.url("/page-a"),
            "title": "River report",
            "content": "The river level rose two feet.",
        }),
    ];
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What is the river level?").await;
    let stream = response.text().await.expect("stream body");
    assert!(
        !stream.contains("instagram.com"),
        "Instagram dropped: {stream}"
    );
    assert!(
        stream.contains(&env.pages.url("/page-a")),
        "the good result is kept: {stream}"
    );

    // With the test switch off, the guard refuses loopback and private hosts.
    web_search::set_allow_private_for_test(false);
    assert!(
        !web_search::url_is_allowed(&env.pages.url("/page-a")).await,
        "127.0.0.1 is refused"
    );
    assert!(
        !web_search::url_is_allowed("http://192.168.0.1/secret").await,
        "192.168.x.x is refused"
    );
    assert!(
        !web_search::url_is_allowed("http://10.0.0.1/secret").await,
        "10.x is refused"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_failed_page_falls_back_to_its_snippet() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: river level".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = vec![json!({
        "url": env.pages.url("/missing"),
        "title": "River report",
        "content": "The river level rose two feet.",
    })];
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What is the river level?").await;
    let stream = response.text().await.expect("stream body");
    assert!(stream.contains("\"status\":\"ok\""), "{stream}");
    let messages = messages_of(&env.model.answer_requests()[0]);
    let block = messages
        .iter()
        .find(|message| is_system(message))
        .and_then(|message| message["content"].as_str())
        .expect("the block uses the snippet");
    assert!(
        block.contains("The river level rose two feet."),
        "snippet used: {block}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_down_search_server_reports_failed_and_still_answers() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: river level".into()),
        Vec::new(),
        SearchPoint::ClosedPort,
    )
    .await;
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What happened today?").await;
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
    let messages = messages_of(&env.model.answer_requests()[0]);
    assert!(!messages.iter().any(is_system), "no block: {messages:?}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_unset_search_url_makes_no_plan_call() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: anything".into()),
        Vec::new(),
        SearchPoint::Unset,
    )
    .await;
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "Anything new?").await;
    let stream = response.text().await.expect("stream body");
    assert!(stream.contains("\"status\":\"off\""), "{stream}");
    assert!(stream.contains("\"Hello\""), "answer streams: {stream}");
    assert!(
        env.model.plan_requests().is_empty(),
        "no plan call without a search server"
    );
    assert_eq!(env.model.answer_requests().len(), 1, "only the answer call");
    assert_eq!(env.searx.hits(), 0, "no search server touched");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_mode_makes_no_search_and_no_plan_call() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: anything".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = results(&env.pages);
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    sqlx::query("UPDATE org_settings SET local_only = true WHERE id")
        .execute(&pool)
        .await
        .expect("turn on local-only mode");
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "Anything new today?").await;
    let stream = response.text().await.expect("stream body");
    reset_globals(&pool).await;
    assert!(stream.contains("\"status\":\"off\""), "{stream}");
    assert!(stream.contains("\"Hello\""), "answer streams: {stream}");
    assert!(
        env.model.plan_requests().is_empty(),
        "no plan call in local-only mode"
    );
    assert_eq!(env.searx.hits(), 0, "no search server touched");
    assert_eq!(env.pages.hits(), 0, "no page fetched");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_page_language_is_sent_to_searxng() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: river level".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = results(&env.pages);
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;

    let chat_id = create_chat(&env, &cookie).await;
    let response = send_message_in(
        &env,
        &cookie,
        chat_id,
        "What is the river level?",
        Some("es"),
    )
    .await;
    let _ = response.text().await.expect("stream body");
    let queries = env.searx.queries();
    assert!(
        queries[0].contains("language=es"),
        "Spanish page language: {queries:?}"
    );

    // No lang field (or an unknown one) means English.
    let chat_id = create_chat(&env, &cookie).await;
    let response = send_message(&env, &cookie, chat_id, "What is the river level?").await;
    let _ = response.text().await.expect("stream body");
    let queries = env.searx.queries();
    assert!(
        queries
            .last()
            .expect("second search")
            .contains("language=en"),
        "English by default: {queries:?}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_plan_can_use_its_own_model_while_the_answer_keeps_the_members() {
    let env = spawn_env_with_plan_model(
        PlanAnswer::Text("SEARCH: river level".into()),
        Vec::new(),
        SearchPoint::Fake,
        Some("granite4.2-3b"),
    )
    .await;
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What is the river level?").await;
    let _ = response.text().await.expect("stream body");

    let plans = env.model.plan_requests();
    assert_eq!(plans.len(), 1, "one plan request");
    assert_eq!(plans[0]["model"], "granite4.2-3b", "the plan model is used");
    let answers = env.model.answer_requests();
    assert_eq!(answers.len(), 1, "one answer request");
    assert_eq!(
        answers[0]["model"], "phi4-mini:latest",
        "the answer keeps the member's model"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_unset_plan_model_plans_with_the_members_model() {
    let env = spawn_env(
        PlanAnswer::Text("SEARCH: river level".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    let pool = pool(&env).await;
    reset_globals(&pool).await;
    let cookie = seed_member(&env, &pool).await;
    let chat_id = create_chat(&env, &cookie).await;

    let response = send_message(&env, &cookie, chat_id, "What is the river level?").await;
    let _ = response.text().await.expect("stream body");

    let plans = env.model.plan_requests();
    assert_eq!(plans.len(), 1, "one plan request");
    assert_eq!(
        plans[0]["model"], "phi4-mini:latest",
        "unset plans with the member's model"
    );
    assert_eq!(
        env.model.answer_requests()[0]["model"],
        "phi4-mini:latest",
        "the answer uses the member's model"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_thirty_first_search_in_a_minute_is_limited() {
    let env = spawn_env(
        PlanAnswer::Text("NO_SEARCH".into()),
        Vec::new(),
        SearchPoint::Fake,
    )
    .await;
    *env.searx.state.results.lock().unwrap() = results(&env.pages);
    let mut app_state = state(&env.pool, &env.model.url());
    app_state.search_url = env.search_url.clone();

    for i in 0..30 {
        let outcome = web_search::search(&app_state, &format!("unique query {i}"), "en").await;
        assert!(
            matches!(outcome, SearchOutcome::Ok(_)),
            "search {i} allowed: {outcome:?}"
        );
    }
    let outcome = web_search::search(&app_state, "unique query 30", "en").await;
    assert_eq!(outcome, SearchOutcome::Limited, "31st search is limited");
    assert_eq!(env.searx.hits(), 30, "the 31st made no request");
}
