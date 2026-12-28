//! Redesign step R3a: "Your machines" through LUCID's private control API.
//!
//! A stub LUCID server stands in for the real engine. It checks the Bearer
//! token and the loopback Host header, serves the recorded sample shapes, and
//! records every POST so the tests can assert exactly what the service sent.

mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use common::{closed_provider_url, env_var, fresh_database, serve, state};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::lucid_admin::LucidAdmin;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const STATUS_JSON: &str = include_str!("fixtures/lucid/status.json");
const PEERS_JSON: &str = include_str!("fixtures/lucid/peers.json");
const MODELS_JSON: &str = include_str!("fixtures/lucid/models.json");
const RUNTIME_JSON: &str = include_str!("fixtures/lucid/runtime.json");
const TELEMETRY_JSON: &str = include_str!("fixtures/lucid/telemetry.json");

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    authorization: Option<String>,
    host: Option<String>,
    body: Value,
}

struct StubState {
    expected_token: Arc<Mutex<String>>,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

#[derive(Clone)]
struct Stub {
    addr: SocketAddr,
    state: Arc<StubState>,
}

impl Stub {
    fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    fn requests(&self) -> Vec<Recorded> {
        self.state.requests.lock().unwrap().clone()
    }

    fn set_token(&self, token: &str) {
        *self.state.expected_token.lock().unwrap() = token.to_string();
    }

    fn clear(&self) {
        self.state.requests.lock().unwrap().clear();
    }

    fn posts_to(&self, path: &str) -> Vec<Recorded> {
        self.requests()
            .into_iter()
            .filter(|record| record.method == "POST" && record.path == path)
            .collect()
    }
}

async fn stub_dispatch(
    State(stub): State<Arc<StubState>>,
    method: Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);

    // Strict loopback Host, like the real control API.
    if !host
        .as_deref()
        .map(|host| host.starts_with("127.0.0.1") || host.starts_with("localhost"))
        .unwrap_or(false)
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    // The control API needs the Bearer token; the OpenAI surface does not.
    if path.starts_with("/api/lucid/") {
        let expected = stub.expected_token.lock().unwrap().clone();
        let authorized = authorization.as_deref() == Some(format!("Bearer {expected}").as_str());
        if !authorized {
            stub.requests.lock().unwrap().push(Recorded {
                method: method.to_string(),
                path,
                authorization,
                host,
                body,
            });
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }

    let recorded_path = path.clone();
    stub.requests.lock().unwrap().push(Recorded {
        method: method.to_string(),
        path: recorded_path,
        authorization,
        host,
        body,
    });

    if method == Method::POST && path == "/api/lucid/pull" {
        return axum::Json(json!({
            "status": "installed",
            "model_id": "gemma4:12b",
            "cid": "0000000000000000000000000000000000000000000000000000000000000000",
            "size_bytes": 7381383680_u64
        }))
        .into_response();
    }
    if method == Method::POST && path == "/v1/chat/completions" {
        let body = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n\
                    data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n\
                    data: [DONE]\n\n";
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(axum::body::Body::from(body))
            .unwrap();
    }

    let fixture = match path.as_str() {
        "/api/lucid/status" => STATUS_JSON,
        "/api/lucid/peers" => PEERS_JSON,
        "/api/lucid/models" => MODELS_JSON,
        "/api/lucid/runtime" => RUNTIME_JSON,
        "/api/lucid/telemetry" => TELEMETRY_JSON,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let value: Value = serde_json::from_str(fixture).expect("fixture json");
    axum::Json(value).into_response()
}

async fn stub_lucid(token: &str) -> Stub {
    let state = Arc::new(StubState {
        expected_token: Arc::new(Mutex::new(token.to_string())),
        requests: Arc::new(Mutex::new(Vec::new())),
    });
    let app = Router::new()
        .fallback(stub_dispatch)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub");
    let addr = listener.local_addr().expect("stub addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("stub serve");
    });
    Stub { addr, state }
}

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    stub: Stub,
    admin: LucidAdmin,
    token_file: PathBuf,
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
    let token = format!("test-control-token-{}", Uuid::new_v4());
    let token_file = std::env::temp_dir().join(format!(
        "towncompute-r3a-control-token-{}.txt",
        std::process::id()
    ));
    std::fs::write(&token_file, &token).expect("write control token file");
    // Tests in this binary run one at a time (TEST_LOCK) and the value is only
    // read by this process.
    std::env::set_var("TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE", &token_file);

    let stub = stub_lucid(&token).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(stub.url())
        .execute(&pool)
        .await
        .expect("point lucid at the stub");
    let app_state = state(&pool, &stub.url());
    let admin = app_state.lucid_admin.clone();
    let addr = serve(app_state).await;
    TestEnv {
        addr,
        db_url,
        stub,
        admin,
        token_file,
    }
}

async fn pool(env: &TestEnv) -> PgPool {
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

/// Put LUCID, the token file and the cached token back to a known state.
async fn reset(env: &TestEnv, pool: &PgPool) -> String {
    let token = format!("test-control-token-{}", Uuid::new_v4());
    env.stub.set_token(&token);
    std::fs::write(&env.token_file, &token).expect("write token");
    env.admin.forget_token().await;
    env.stub.clear();
    sqlx::query(
        "UPDATE org_settings SET lucid_base_url = $1, member_model = NULL, \
             local_only = false, monthly_allowance_cents = 100000, mode = 'enforce', \
             grace_days = 3, reminder_at_pct = 80, keep_chat_history = true, \
             chat_retention_days = NULL WHERE id",
    )
    .bind(env.stub.url())
    .execute(pool)
    .await
    .expect("reset settings");
    sqlx::query("DELETE FROM overflow_providers")
        .execute(pool)
        .await
        .expect("clear providers");
    token
}

async fn seed_admin(env: &TestEnv, pool: &PgPool) -> String {
    let email = format!("admin-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Admin", password)
        .await
        .expect("create admin");
    login(env, &email, password).await
}

async fn login(env: &TestEnv, email: &str, password: &str) -> String {
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "login");
    set_cookie(&response)
}

async fn seed_staff_member(env: &TestEnv, pool: &PgPool, admin_cookie: &str) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/staff", env.addr))
        .header(reqwest::header::COOKIE, admin_cookie)
        .json(&json!({ "email": email, "role": "staff" }))
        .send()
        .await
        .expect("invite staff");
    assert_eq!(invite.status(), 201, "staff invite");
    let token = invite.json::<Value>().await.expect("invite json")["token"]
        .as_str()
        .expect("token")
        .to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-invite", env.addr))
        .json(
            &json!({ "token": token, "name": "Plain Staff", "password": "another good password" }),
        )
        .send()
        .await
        .expect("accept staff invite");
    assert_eq!(accepted.status(), 200, "staff accept");
    let _ = pool;
    set_cookie(&accepted)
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
    assert_eq!(response.status(), 200, "accept notice in a test member");
}

async fn seed_member(env: &TestEnv, admin_cookie: &str) -> String {
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, admin_cookie)
        .json(&json!({ "email": email, "display_name": "Test Member" }))
        .send()
        .await
        .expect("invite member");
    assert_eq!(invite.status(), 201, "member invite");
    let token = invite.json::<Value>().await.expect("invite json")["token"]
        .as_str()
        .expect("token")
        .to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": token, "name": "Test Member", "password": "member password" }))
        .send()
        .await
        .expect("accept member invite");
    assert_eq!(accepted.status(), 200, "member accept");
    let cookie = set_cookie(&accepted);
    accept_notice(env, &cookie).await;
    cookie
}

async fn seed_guest(env: &TestEnv, admin_cookie: &str) -> String {
    let invite = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, admin_cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("guest invite");
    assert_eq!(invite.status(), 200, "guest invite");
    let code = invite.json::<Value>().await.expect("guest json")["code"]
        .as_str()
        .expect("code")
        .to_string();
    let redeemed = client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({
            "code": code,
            "name": "Guest Person",
            "email": format!("guest-{}@example.test", Uuid::new_v4())
        }))
        .send()
        .await
        .expect("guest redeem");
    assert_eq!(redeemed.status(), 200, "guest redeem");
    let cookie = set_cookie(&redeemed);
    accept_notice(env, &cookie).await;
    cookie
}

async fn get_json(env: &TestEnv, path: &str, cookie: &str) -> (StatusCode, Value) {
    let response = client()
        .get(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

async fn send_json(
    env: &TestEnv,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = client()
        .request(method, format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("request");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_sees_this_machine() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = get_json(env, "/admin/machines", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(body["reachable"], true);
    assert_eq!(body["this_machine"]["name"], "Halo");
    assert_eq!(
        body["this_machine"]["gpu_name"],
        "AMD Radeon(TM) 8060S Graphics"
    );
    assert_eq!(body["this_machine"]["os"], "Windows");
    assert_eq!(body["this_machine"]["busy"], false);
    assert_eq!(body["this_machine"]["queued"], 0);
    assert_eq!(body["this_machine"]["max_slots"], 1);
    assert!(body["this_machine"]["disk_free_bytes"].as_i64().unwrap() > 0);
    assert_eq!(
        body["models_on_this_machine"],
        json!(["phi4-mini"]),
        "only the downloaded model is on this computer"
    );
    assert_eq!(body["peers"]["count"], 1);
    assert_eq!(body["peers"]["authorized_count"], 0);

    // The stub saw the real Bearer token and loopback Host on every GET.
    let requests = env.stub.requests();
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|record| record
        .host
        .as_deref()
        .unwrap_or_default()
        .starts_with("127.0.0.1")));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn members_guests_and_plain_staff_are_forbidden() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let member = seed_member(env, &admin).await;
    let guest = seed_guest(env, &admin).await;
    let staff = seed_staff_member(env, &pool, &admin).await;

    for cookie in [&member, &guest, &staff] {
        let (status, _) = get_json(env, "/admin/machines", cookie).await;
        assert_eq!(status, 403, "machines is admin only");
        let (status, _) = get_json(env, "/admin/models", cookie).await;
        assert_eq!(status, 403, "models is admin only");
        let (status, _) = send_json(
            env,
            Method::PUT,
            "/admin/models/member-model",
            cookie,
            json!({ "model": "phi4-mini" }),
        )
        .await;
        assert_eq!(status, 403, "model choice is admin only");
        let (status, _) = send_json(
            env,
            Method::POST,
            "/admin/models/download",
            cookie,
            json!({ "model": "gemma4:12b" }),
        )
        .await;
        assert_eq!(status, 403, "download is admin only");
        let (status, _) = get_json(env, "/admin/models/download-progress", cookie).await;
        assert_eq!(status, 403, "download progress is admin only");
    }
    // Nothing was forwarded to LUCID for refused callers.
    assert!(env.stub.requests().is_empty());
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn lucid_down_is_reported_plainly() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(format!(
            "{}/v1",
            closed_provider_url().trim_end_matches("/v1")
        ))
        .execute(&pool)
        .await
        .expect("point at a closed port");

    let (status, body) = get_json(env, "/admin/machines", &admin).await;
    assert_eq!(status, 200, "down is not an error status");
    assert_eq!(body["reachable"], false);
    assert_eq!(
        body["message"],
        "The AI service on this computer is not answering."
    );

    let (status, body) = get_json(env, "/admin/models", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(body["reachable"], false);
    assert_eq!(body["models"].as_array().unwrap().len(), 0);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn control_token_never_reaches_a_response() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    let token = reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let mut bodies = Vec::new();
    for path in [
        "/admin/machines",
        "/admin/models",
        "/admin/models/download-progress",
    ] {
        let (_, body) = get_json(env, path, &admin).await;
        bodies.push(body.to_string());
    }
    let (_, body) = send_json(
        env,
        Method::PUT,
        "/admin/models/member-model",
        &admin,
        json!({ "model": "phi4-mini" }),
    )
    .await;
    bodies.push(body.to_string());

    for body in bodies {
        assert!(!body.contains(&token), "the control token leaked");
        assert!(
            !body.to_lowercase().contains("bearer"),
            "no auth header leaked"
        );
    }
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn member_model_is_saved_and_used() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let member = seed_member(env, &admin).await;

    let (status, body) = send_json(
        env,
        Method::PUT,
        "/admin/models/member-model",
        &admin,
        json!({ "model": "phi4-mini" }),
    )
    .await;
    assert_eq!(status, 200, "downloaded model accepted: {body}");
    assert_eq!(body["member_model"], "phi4-mini");

    let saved: Option<String> =
        sqlx::query_scalar("SELECT member_model FROM org_settings WHERE id")
            .fetch_one(&pool)
            .await
            .expect("read member model");
    assert_eq!(saved.as_deref(), Some("phi4-mini"));

    // A member's chat with no model uses the saved choice.
    common::lock_chats(env.addr, &member, Some("member password")).await;
    let (status, chat) = send_json(env, Method::POST, "/me/chats", &member, json!({})).await;
    assert_eq!(status, 201);
    let chat_id = chat["id"].as_str().expect("chat id").to_string();
    let message = common::page_body(
        env.addr,
        &member,
        chat_id.parse().expect("chat id"),
        json!({ "content": "hi" }),
    )
    .await;
    let response = client()
        .post(format!("http://{}/me/chats/{chat_id}/messages", env.addr))
        .header(reqwest::header::COOKIE, &member)
        .json(&message)
        .send()
        .await
        .expect("chat message");
    assert_eq!(response.status(), 200);
    let _ = response.text().await;
    let sent = env
        .stub
        .posts_to("/v1/chat/completions")
        .pop()
        .expect("chat reached the stub");
    assert_eq!(
        sent.body["model"], "phi4-mini",
        "router used the member model"
    );

    // An unlisted model is refused with a plain message.
    let (status, body) = send_json(
        env,
        Method::PUT,
        "/admin/models/member-model",
        &admin,
        json!({ "model": "not-a-real-model" }),
    )
    .await;
    assert_eq!(status, 400);
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("not on this computer"));
}

/// `phi4-mini` and `phi4-mini:latest` are the same model.
fn plain(name: &str) -> &str {
    name.strip_suffix(":latest").unwrap_or(name)
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn only_downloaded_models_are_on_this_computer() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = get_json(env, "/admin/models", &admin).await;
    assert_eq!(status, 200);
    let models = body["models"].as_array().unwrap();
    let downloaded: Vec<_> = models
        .iter()
        .filter(|model| model["downloaded"] == true)
        .collect();
    assert_eq!(downloaded.len(), 1, "only phi4-mini is downloaded");
    assert_eq!(downloaded[0]["name"], "phi4-mini");

    // `phi4-mini` and `phi4-mini:latest` appear once, as the downloaded row.
    let phi_rows: Vec<_> = models
        .iter()
        .filter(|model| plain(model["name"].as_str().unwrap_or_default()) == "phi4-mini")
        .collect();
    assert_eq!(phi_rows.len(), 1, "the same model is shown once");
    assert_eq!(phi_rows[0]["downloaded"], true);

    // Everything else fits but is not downloaded, so it can be downloaded.
    let gemma = models
        .iter()
        .find(|model| model["name"] == "gemma4:12b")
        .expect("gemma4:12b is listed");
    assert_eq!(gemma["downloaded"], false);
    assert_eq!(gemma["fits_hardware"], true);

    let (status, machines) = get_json(env, "/admin/machines", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(machines["models_on_this_machine"], json!(["phi4-mini"]));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn put_of_a_listed_but_not_downloaded_model_is_refused() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    // gemma4:12b is in LUCID's list and fits, but is not on this computer.
    let (status, body) = send_json(
        env,
        Method::PUT,
        "/admin/models/member-model",
        &admin,
        json!({ "model": "gemma4:12b" }),
    )
    .await;
    assert_eq!(status, 400, "not downloaded is refused: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("not on this computer"));

    let saved: Option<String> =
        sqlx::query_scalar("SELECT member_model FROM org_settings WHERE id")
            .fetch_one(&pool)
            .await
            .expect("read member model");
    assert_eq!(saved, None, "nothing was saved");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn default_model_with_latest_suffix_is_marked_in_use() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    // No saved choice, so the fallback default (`phi4-mini:latest`) is used
    // against LUCID's downloaded row named `phi4-mini`.
    let (status, body) = get_json(env, "/admin/models", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(body["member_model"], "phi4-mini:latest");
    let models = body["models"].as_array().unwrap();
    let in_use: Vec<_> = models
        .iter()
        .filter(|model| model["in_use_for_members"] == true)
        .collect();
    assert_eq!(in_use.len(), 1, "exactly one model is marked in use");
    assert_eq!(in_use[0]["name"], "phi4-mini");
    assert_eq!(in_use[0]["downloaded"], true);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn download_forwards_the_documented_body() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/models/download",
        &admin,
        json!({ "model": "gemma4:12b" }),
    )
    .await;
    assert_eq!(status, 200, "download accepted: {body}");

    // Wait for the background pull to finish.
    let mut state = "downloading".to_string();
    for _ in 0..100 {
        let (_, progress) = get_json(env, "/admin/models/download-progress", &admin).await;
        state = progress["state"].as_str().unwrap_or_default().to_string();
        if state != "downloading" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(state, "done", "download completed");

    let posts = env.stub.posts_to("/api/lucid/pull");
    assert_eq!(posts.len(), 1, "one pull request");
    let post = &posts[0];
    assert_eq!(
        post.body,
        json!({ "model": "gemma4:12b" }),
        "documented body only"
    );
    assert!(
        post.authorization
            .as_deref()
            .unwrap_or_default()
            .starts_with("Bearer "),
        "token sent"
    );
    assert!(post
        .host
        .as_deref()
        .unwrap_or_default()
        .starts_with("127.0.0.1"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn unauthorized_control_token_is_re_read_once() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    let old = reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    // First call caches the old token.
    let (status, _) = get_json(env, "/admin/machines", &admin).await;
    assert_eq!(status, 200);

    // LUCID rotates the token and the file is updated; the next call is
    // refused once, then succeeds with the re-read token.
    let new = format!("rotated-control-token-{}", Uuid::new_v4());
    env.stub.set_token(&new);
    std::fs::write(&env.token_file, &new).expect("write rotated token");
    let (status, body) = get_json(env, "/admin/machines", &admin).await;
    assert_eq!(status, 200, "retry after 401 succeeded: {body}");
    assert_eq!(body["reachable"], true);

    let statuses: Vec<_> = env
        .stub
        .requests()
        .into_iter()
        .filter(|record| record.path == "/api/lucid/status")
        .map(|record| record.authorization.unwrap_or_default())
        .collect();
    assert!(
        statuses.iter().any(|auth| auth == &format!("Bearer {old}")),
        "first call used the cached token"
    );
    assert!(
        statuses.iter().any(|auth| auth == &format!("Bearer {new}")),
        "retry used the re-read token"
    );
}

/// Make a member through the real invite flow and give them one saved chat
/// with two messages. Returns the person id, the chat id and their session.
async fn seed_member_with_a_chat(
    env: &TestEnv,
    pool: &PgPool,
    admin_cookie: &str,
) -> (Uuid, Uuid, String, String) {
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, admin_cookie)
        .json(&json!({ "email": email, "display_name": "Old Member" }))
        .send()
        .await
        .expect("member invite");
    assert_eq!(invite.status(), 201, "member invite");
    let token = invite.json::<Value>().await.expect("invite json")["token"]
        .as_str()
        .expect("token")
        .to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": token, "name": "Old Member", "password": "member password" }))
        .send()
        .await
        .expect("accept member invite");
    assert_eq!(accepted.status(), 200, "member accepted");
    let cookie = set_cookie(&accepted);
    let person_id: Uuid = accepted.json::<Value>().await.expect("member json")["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("uuid");
    let chat_id: Uuid =
        sqlx::query_scalar("INSERT INTO chats (person_id) VALUES ($1) RETURNING id")
            .bind(person_id)
            .fetch_one(pool)
            .await
            .expect("chat");
    for content in ["first question", "first answer"] {
        sqlx::query("INSERT INTO chat_messages (chat_id, role, content) VALUES ($1, 'user', $2)")
            .bind(chat_id)
            .bind(content)
            .execute(pool)
            .await
            .expect("message");
    }
    (person_id, chat_id, cookie, email)
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn staff_invite_for_an_existing_member_deletes_chats_and_logs_it() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let (_, admin_me) = get_json(env, "/auth/me", &admin).await;
    let admin_id: Uuid = admin_me["id"]
        .as_str()
        .expect("admin id")
        .parse()
        .expect("uuid");
    let (member_id, chat_id, member_cookie, email) =
        seed_member_with_a_chat(env, &pool, &admin).await;

    let (status, invite) = send_json(
        env,
        Method::POST,
        "/admin/staff",
        &admin,
        json!({ "email": email, "role": "staff" }),
    )
    .await;
    assert_eq!(status, 201, "staff invite for an existing member");
    let token = invite["token"].as_str().expect("token").to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-invite", env.addr))
        .json(&json!({ "token": token, "name": "Now Staff", "password": "brand new password" }))
        .send()
        .await
        .expect("accept staff invite");
    assert_eq!(accepted.status(), 200, "staff invite accepted");

    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(member_id)
        .fetch_one(&pool)
        .await
        .expect("count chats");
    assert_eq!(chats, 0, "the person's chats are hard-deleted");
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .fetch_one(&pool)
        .await
        .expect("count messages");
    assert_eq!(messages, 0, "the chat's messages are hard-deleted");
    let old_session = client()
        .get(format!("http://{}/auth/me", env.addr))
        .header(reqwest::header::COOKIE, &member_cookie)
        .send()
        .await
        .expect("old session");
    assert_eq!(old_session.status(), 401, "old sessions are ended");

    let (action, person_name, log_staff_id, log_staff_name, reason, chat_count): (
        String,
        Option<String>,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        i32,
    ) = sqlx::query_as(
        "SELECT action, person_name, staff_id, staff_name, reason, chat_count \
         FROM records_log WHERE person_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(member_id)
    .fetch_one(&pool)
    .await
    .expect("records log row");
    assert_eq!(action, "invite_reset");
    assert_eq!(person_name.as_deref(), Some("Now Staff"));
    assert_eq!(log_staff_id, Some(admin_id), "logs who made the invite");
    assert_eq!(log_staff_name.as_deref(), Some("Test Admin"));
    assert_eq!(chat_count, 1, "logs the chats deleted");
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("1 chats") && reason.contains("2 messages"),
        "logs both counts: {reason}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn staff_invite_for_a_new_email_deletes_nothing() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let (member_id, chat_id, _member_cookie, _email) =
        seed_member_with_a_chat(env, &pool, &admin).await;

    let new_email = format!("new-staff-{}@example.test", Uuid::new_v4());
    let (status, invite) = send_json(
        env,
        Method::POST,
        "/admin/staff",
        &admin,
        json!({ "email": new_email, "role": "staff" }),
    )
    .await;
    assert_eq!(status, 201, "staff invite for a new email");
    let token = invite["token"].as_str().expect("token").to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-invite", env.addr))
        .json(
            &json!({ "token": token, "name": "Brand New Staff", "password": "brand new password" }),
        )
        .send()
        .await
        .expect("accept staff invite");
    assert_eq!(accepted.status(), 200, "staff invite accepted");
    let new_id: Uuid = accepted.json::<Value>().await.expect("staff json")["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("uuid");
    assert_ne!(new_id, member_id);

    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(member_id)
        .fetch_one(&pool)
        .await
        .expect("count chats");
    assert_eq!(chats, 1, "an existing member's chats are untouched");
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .fetch_one(&pool)
        .await
        .expect("count messages");
    assert_eq!(messages, 2, "messages are untouched");
    let logged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM records_log WHERE person_id = $1 AND action = 'invite_reset'",
    )
    .bind(new_id)
    .fetch_one(&pool)
    .await
    .expect("count log rows");
    assert_eq!(logged, 0, "a new email writes no invite_reset line");
}
