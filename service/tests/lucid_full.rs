//! Full LUCID control: every documented control action from "Your machines".
//!
//! A stub LUCID stands in for the real engine. It checks the Bearer token and
//! the loopback Host, records every request, and lets each test choose the
//! answer LUCID gives.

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

const PROBE_JSON: &str = r#"{
  "hardware": {"device_name":"Halo","os":"windows","cpu_cores":32},
  "existing_inference": [],
  "runtime": {"status":"ready"},
  "discovered_models": [],
  "onboarding_completed": false,
  "providing_enabled": true
}"#;

const CLUSTER_JSON: &str = r#"{
  "cluster_enabled": true,
  "cluster_rpc_peers": [],
  "cluster_tensor_split": null,
  "cluster_helper_budget_bytes": null,
  "cluster_auto_split": true,
  "cluster_slice_overrides": {},
  "quorum": [{
    "model": "gemma4:12b",
    "model_cid": "0000000000000000000000000000000000000000000000000000000000000000",
    "ctx_size": 4096,
    "required_slices": 2,
    "online_slices": 1,
    "state": "waiting",
    "reason": "one helper is offline",
    "slice_bytes": 3690691840,
    "local_slices": 1,
    "helpers": [{"label":"Helper 1","slices":1,"backend":"vulkan","status":"stale"}]
  }],
  "active_rpc_offload": false,
  "shard_stage_bridge_configured": true,
  "trust_tier": "trusted-circle",
  "trust_label": "trusted-circle-sharded",
  "untrusted_sharding_allowed": false,
  "local_node": {
    "peer_id": "12D3KooWLOCAL",
    "verifying_key_hex": "1111111111111111111111111111111111111111111111111111111111111111",
    "device_name": "Halo",
    "available_memory_bytes": 53687091200,
    "backend": "vulkan",
    "summary": "AMD Radeon"
  },
  "connected_peers": [{"peer_id":"12D3KooWTESTPEER","path":"direct","authorized":false}],
  "enrolled_peers": [],
  "models": []
}"#;

/// `(action, outcome, detail, person_name, message)` from `lucid_actions`.
type ActionRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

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
    /// `POST /cluster/rebalance` answers 409 while true.
    rebalance_conflict: Arc<Mutex<bool>>,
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

    fn set_rebalance_conflict(&self, value: bool) {
        *self.state.rebalance_conflict.lock().unwrap() = value;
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

    fn gets_to(&self, path: &str) -> Vec<Recorded> {
        self.requests()
            .into_iter()
            .filter(|record| record.method == "GET" && record.path == path)
            .collect()
    }
}

fn json_status(status: StatusCode, body: Value) -> Response {
    (status, axum::Json(body)).into_response()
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

    if !host
        .as_deref()
        .map(|host| host.starts_with("127.0.0.1") || host.starts_with("localhost"))
        .unwrap_or(false)
    {
        return StatusCode::FORBIDDEN.into_response();
    }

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

    stub.requests.lock().unwrap().push(Recorded {
        method: method.to_string(),
        path: path.clone(),
        authorization,
        host,
        body: body.clone(),
    });

    if method == Method::GET {
        let fixture = match path.as_str() {
            "/api/lucid/status" => STATUS_JSON,
            "/api/lucid/peers" => PEERS_JSON,
            "/api/lucid/models" => MODELS_JSON,
            "/api/lucid/runtime" => RUNTIME_JSON,
            "/api/lucid/telemetry" => TELEMETRY_JSON,
            "/api/lucid/probe" => PROBE_JSON,
            "/api/lucid/cluster" => CLUSTER_JSON,
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        let value: Value = serde_json::from_str(fixture).expect("fixture json");
        return axum::Json(value).into_response();
    }

    match path.as_str() {
        "/api/lucid/settings" => json_status(
            StatusCode::OK,
            json!({
                "onboarding_completed": false,
                "serve_model_content": true,
                "cluster_enabled": true,
                "cluster_rpc_peers": [],
                "cluster_tensor_split": null,
                "cluster_helper_budget_bytes": null,
                "cluster_auto_split": true,
                "cluster_slice_overrides": {},
                "restart_required": true,
                "policy": {
                    "manual_pause": true,
                    "auto_pause_on_battery": true,
                    "thermal_limit_c": 70.0
                }
            }),
        ),
        "/api/lucid/peers/remove" => json_status(StatusCode::OK, json!({ "removed": true })),
        "/api/lucid/provide" => {
            if body.get("enable").and_then(Value::as_bool) == Some(true)
                && body.get("confirm_permission").and_then(Value::as_bool) != Some(true)
            {
                return json_status(
                    StatusCode::PRECONDITION_REQUIRED,
                    json!({"error":"confirm_permission is required to offer a model"}),
                );
            }
            json_status(
                StatusCode::OK,
                json!({
                    "providing_enabled": true,
                    "approved_provide_models": ["phi4-mini"],
                    "imported_cid": null,
                    "runtime_ready": true,
                    "restart_required": false
                }),
            )
        }
        "/api/lucid/folders" => {
            let path = body.get("path").and_then(Value::as_str).unwrap_or_default();
            if path.contains("nope") {
                return json_status(
                    StatusCode::BAD_REQUEST,
                    json!({"error":"That folder does not hold AI model files."}),
                );
            }
            json_status(
                StatusCode::OK,
                json!({"model_dirs": [path], "probe": {"onboarding_completed": false}}),
            )
        }
        "/api/lucid/invitations" => json_status(
            StatusCode::CREATED,
            json!({
                "invitation": "lucid://join/example-code",
                "expires_at": "2026-12-04T12:15:00Z",
                "grant_expires_at": "2026-12-11T12:00:00Z"
            }),
        ),
        "/api/lucid/enroll" => {
            let invitation = body
                .get("invitation")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if invitation.contains("bad") {
                return json_status(
                    StatusCode::BAD_REQUEST,
                    json!({"error":"That invitation link is not valid or has expired."}),
                );
            }
            json_status(
                StatusCode::ACCEPTED,
                json!({"state":"pending","message":"Asked to join. Waiting for the other computer."}),
            )
        }
        "/api/lucid/probe/refresh" => {
            let value: Value = serde_json::from_str(PROBE_JSON).expect("probe");
            json_status(StatusCode::OK, value)
        }
        "/api/lucid/runtime/setup" => json_status(
            StatusCode::OK,
            json!({
                "detail": "Using the engine already on this computer.",
                "runtime": {"status": "ready"}
            }),
        ),
        "/api/lucid/cluster/rebalance" => {
            if *stub.rebalance_conflict.lock().unwrap() {
                return json_status(
                    StatusCode::CONFLICT,
                    json!({"error":"Cluster is not in automatic mode."}),
                );
            }
            let value: Value = serde_json::from_str(CLUSTER_JSON).expect("cluster");
            json_status(StatusCode::OK, value)
        }
        "/api/lucid/cluster/plan" => json_status(
            StatusCode::OK,
            json!({
                "verified": true,
                "required_memory_bytes": 123456789_u64,
                "signed_plan": {"plan_id": "plan-1", "stages": []}
            }),
        ),
        "/api/lucid/cluster/execute" => json_status(
            StatusCode::OK,
            json!({
                "verified": true,
                "trust_label": "trusted-circle-sharded",
                "job_id": "job-1",
                "output_base64": "aGk=",
                "verification": {},
                "receipts": []
            }),
        ),
        "/api/lucid/pull" => json_status(
            StatusCode::OK,
            json!({"status":"installed","model_id":"gemma4:12b","cid":"00","size_bytes":1}),
        ),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn stub_lucid(token: &str) -> Stub {
    let state = Arc::new(StubState {
        expected_token: Arc::new(Mutex::new(token.to_string())),
        requests: Arc::new(Mutex::new(Vec::new())),
        rebalance_conflict: Arc::new(Mutex::new(false)),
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
        "towncompute-lucid-full-token-{}.txt",
        std::process::id()
    ));
    std::fs::write(&token_file, &token).expect("write control token file");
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

async fn reset(env: &TestEnv, pool: &PgPool) -> String {
    let token = format!("test-control-token-{}", Uuid::new_v4());
    env.stub.set_token(&token);
    env.stub.set_rebalance_conflict(false);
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
    sqlx::query("DELETE FROM lucid_peer_names")
        .execute(pool)
        .await
        .expect("clear peer names");
    sqlx::query("DELETE FROM lucid_actions")
        .execute(pool)
        .await
        .expect("clear action log");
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

async fn seed_staff_member(env: &TestEnv, admin_cookie: &str) -> String {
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
    assert_eq!(response.status(), 200, "accept notice");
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
async fn every_read_action_reaches_lucid_with_the_token() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = get_json(env, "/admin/lucid/overview", &admin).await;
    assert_eq!(status, 200, "overview: {body}");
    assert_eq!(body["reachable"], true);
    assert_eq!(body["this_machine"]["name"], "Halo");
    assert_eq!(body["peers"][0]["peer_id"], "12D3KooWTESTPEER");
    assert_eq!(body["cluster"]["cluster_enabled"], true);
    assert_eq!(body["probe"]["providing_enabled"], true);

    for path in [
        "/api/lucid/status",
        "/api/lucid/peers",
        "/api/lucid/telemetry",
        "/api/lucid/models",
        "/api/lucid/runtime",
        "/api/lucid/cluster",
        "/api/lucid/probe",
    ] {
        assert!(
            !env.stub.gets_to(path).is_empty(),
            "overview must read {path}"
        );
    }
    for record in env.stub.requests() {
        assert!(
            record
                .authorization
                .as_deref()
                .unwrap_or_default()
                .starts_with("Bearer "),
            "every control read sends the token"
        );
        assert!(record
            .host
            .as_deref()
            .unwrap_or_default()
            .starts_with("127.0.0.1"));
    }

    // The individual GET routes exist too, for any staff member to read.
    for route in [
        "/admin/lucid/status",
        "/admin/lucid/telemetry",
        "/admin/lucid/probe",
        "/admin/lucid/runtime",
        "/admin/lucid/cluster",
        "/admin/lucid/models",
        "/admin/lucid/peers",
    ] {
        let (status, _) = get_json(env, route, &admin).await;
        assert_eq!(status, 200, "{route}");
    }
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn settings_forward_only_documented_fields() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/settings",
        &admin,
        json!({ "manual_pause": true, "thermal_limit_c": 70.0 }),
    )
    .await;
    assert_eq!(status, 200, "settings: {body}");
    assert_eq!(body["restart_required"], true);

    let posts = env.stub.posts_to("/api/lucid/settings");
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0].body,
        json!({ "manual_pause": true, "thermal_limit_c": 70.0 }),
        "only the fields the page set"
    );

    // A heat limit outside the documented range is refused before LUCID.
    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/settings",
        &admin,
        json!({ "thermal_limit_c": 200.0 }),
    )
    .await;
    assert_eq!(status, 400, "bad heat limit: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("40 and 105"));
    assert_eq!(env.stub.posts_to("/api/lucid/settings").len(), 1);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn provide_requires_confirmation_and_forwards_exactly() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/provide",
        &admin,
        json!({ "model_name": "phi4-mini", "enable": true }),
    )
    .await;
    assert_eq!(status, 428, "LUCID asks for confirmation: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("confirm"));

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/provide",
        &admin,
        json!({
            "model_name": "phi4-mini",
            "enable": true,
            "confirm_permission": true
        }),
    )
    .await;
    assert_eq!(status, 200, "confirmed: {body}");
    let posts = env.stub.posts_to("/api/lucid/provide");
    assert_eq!(posts.len(), 2, "the first was forwarded and refused");
    assert_eq!(
        posts[1].body,
        json!({
            "model_name": "phi4-mini",
            "enable": true,
            "confirm_permission": true
        }),
        "documented body only"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn models_in_ollama_folders_are_on_this_computer() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = get_json(env, "/admin/lucid/overview", &admin).await;
    assert_eq!(status, 200, "overview: {body}");
    let models = body["models"].as_array().expect("models");

    // LUCID imported phi4-mini, so it is downloaded and on this computer.
    let local = models
        .iter()
        .find(|model| model["name"] == "phi4-mini")
        .expect("phi4-mini");
    assert_eq!(local["downloaded"], true);
    assert_eq!(local["on_this_computer"], true);

    // gemma4:12b sits in an Ollama folder. LUCID has not imported it yet, so
    // it is not downloaded, but its files are still on this computer.
    let ollama = models
        .iter()
        .find(|model| model["name"] == "gemma4:12b")
        .expect("gemma4:12b");
    assert_eq!(ollama["source"], "ollama");
    assert_eq!(ollama["downloaded"], false, "LUCID has not imported it");
    assert!(ollama["local_path"].as_str().is_some(), "the file is known");
    assert_eq!(ollama["on_this_computer"], true);

    // The model list behind the chooser says the same, without changing what
    // "downloaded" means there.
    let (status, body) = get_json(env, "/admin/models", &admin).await;
    assert_eq!(status, 200, "models: {body}");
    let models = body["models"].as_array().expect("models");
    let ollama = models
        .iter()
        .find(|model| model["name"] == "gemma4:12b")
        .expect("gemma4:12b");
    assert_eq!(ollama["downloaded"], false);
    assert_eq!(ollama["on_this_computer"], true);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn folders_add_remove_and_validation_message() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/folders",
        &admin,
        json!({ "action": "add", "path": "D:\\models" }),
    )
    .await;
    assert_eq!(status, 200, "folder add: {body}");
    assert_eq!(body["model_dirs"], json!(["D:\\models"]));

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/folders",
        &admin,
        json!({ "action": "add", "path": "D:\\nope" }),
    )
    .await;
    assert_eq!(status, 400, "bad folder: {body}");
    assert_eq!(
        body["error"], "That folder does not hold AI model files.",
        "LUCID's own message is shown"
    );

    let posts = env.stub.posts_to("/api/lucid/folders");
    assert_eq!(
        posts[0].body,
        json!({ "action": "add", "path": "D:\\models" })
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn invitation_and_join_forward_exactly() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/invitations",
        &admin,
        json!({ "ttl_seconds": 900 }),
    )
    .await;
    assert_eq!(status, 200, "invitation: {body}");
    assert_eq!(body["invitation"], "lucid://join/example-code");
    assert_eq!(body["expires_at"], "2026-12-04T12:15:00Z");

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/enroll",
        &admin,
        json!({ "invitation": "lucid://join/example-code" }),
    )
    .await;
    assert_eq!(status, 200, "enroll: {body}");
    assert_eq!(body["state"], "pending");

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/enroll",
        &admin,
        json!({ "invitation": "lucid://join/bad-code" }),
    )
    .await;
    assert_eq!(status, 400, "bad code: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("not valid"));

    assert_eq!(
        env.stub.posts_to("/api/lucid/invitations")[0].body,
        json!({ "ttl_seconds": 900 })
    );
    assert_eq!(
        env.stub.posts_to("/api/lucid/enroll")[0].body,
        json!({ "invitation": "lucid://join/example-code" })
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn probe_refresh_and_runtime_setup() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/probe/refresh",
        &admin,
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "probe refresh: {body}");
    assert_eq!(body["providing_enabled"], true);

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/runtime/setup",
        &admin,
        json!({ "action": "download_pinned", "confirm_permission": true }),
    )
    .await;
    assert_eq!(status, 200, "runtime setup: {body}");
    assert_eq!(body["detail"], "Using the engine already on this computer.");

    assert_eq!(
        env.stub.posts_to("/api/lucid/runtime/setup")[0].body,
        json!({ "action": "download_pinned", "confirm_permission": true })
    );

    // Only the two documented actions are accepted.
    let (status, _) = send_json(
        env,
        Method::POST,
        "/admin/lucid/runtime/setup",
        &admin,
        json!({ "action": "nonsense" }),
    )
    .await;
    assert_eq!(status, 400);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn rebalance_success_and_409_in_plain_words() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/cluster/rebalance",
        &admin,
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "rebalance: {body}");
    assert_eq!(body["cluster_enabled"], true);
    assert_eq!(
        env.stub.posts_to("/api/lucid/cluster/rebalance")[0].body,
        json!({})
    );

    env.stub.set_rebalance_conflict(true);
    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/cluster/rebalance",
        &admin,
        json!({}),
    )
    .await;
    assert_eq!(status, 409, "conflict is explained: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("not splitting big models automatically"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn plan_builds_peer_capacities_and_returns_required_memory() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/cluster/plan",
        &admin,
        json!({
            "model_name": "gemma4:12b",
            "total_layers": 40,
            "size_bytes": 7381383680_u64,
            "peers": [
                { "peer_id": "12D3KooWLOCAL", "available_memory_bytes": 53687091200_u64, "backend": "vulkan" },
                { "peer_id": "12D3KooWTESTPEER", "available_memory_bytes": 17179869184_u64 }
            ]
        }),
    )
    .await;
    assert_eq!(status, 200, "plan: {body}");
    assert_eq!(body["required_memory_bytes"], 123456789);

    let post = &env.stub.posts_to("/api/lucid/cluster/plan")[0];
    assert_eq!(post.body["model_name"], "gemma4:12b");
    assert_eq!(post.body["total_layers"], 40);
    assert_eq!(post.body["size_bytes"], 7381383680_u64);
    let peers = post.body["peers"].as_array().expect("peers");
    assert_eq!(peers.len(), 2);
    for peer in peers {
        let key = peer["verifying_key_hex"].as_str().expect("key");
        assert_eq!(key.len(), 64, "a 32-byte hex key");
        assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(peer["available_memory_bytes"].as_u64().is_some());
        assert!(peer["backend"].as_str().is_some());
    }
    assert_eq!(peers[1]["backend"], "local", "default backend");

    // A plan needs at least two computers.
    let (status, _) = send_json(
        env,
        Method::POST,
        "/admin/lucid/cluster/plan",
        &admin,
        json!({
            "model_name": "gemma4:12b",
            "peers": [{"peer_id":"one","available_memory_bytes":1_u64}]
        }),
    )
    .await;
    assert_eq!(status, 400);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn execute_base64_encodes_input_and_passes_signed_plan() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let signed_plan = json!({ "plan_id": "plan-1", "stages": [] });
    let (status, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/cluster/execute",
        &admin,
        json!({ "signed_plan": signed_plan, "input": "hello" }),
    )
    .await;
    assert_eq!(status, 200, "execute: {body}");
    assert_eq!(body["trust_label"], "trusted-circle-sharded");

    let post = &env.stub.posts_to("/api/lucid/cluster/execute")[0];
    assert_eq!(post.body["input_base64"], "aGVsbG8=");
    assert_eq!(post.body["signed_plan"], signed_plan);
    assert_eq!(post.body.get("job_id"), None, "no empty job id sent");

    let (status, _) = send_json(
        env,
        Method::POST,
        "/admin/lucid/cluster/execute",
        &admin,
        json!({ "signed_plan": "not a plan", "input": "hello" }),
    )
    .await;
    assert_eq!(status, 400);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn nickname_crud_on_peers() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = send_json(
        env,
        Method::PUT,
        "/admin/lucid/peers/12D3KooWTESTPEER/nickname",
        &admin,
        json!({ "nickname": "Library desk 2" }),
    )
    .await;
    assert_eq!(status, 200, "nickname: {body}");
    assert_eq!(body["nickname"], "Library desk 2");

    let (status, body) = get_json(env, "/admin/lucid/peers", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(body["peers"][0]["nickname"], "Library desk 2");

    // Blank names are refused.
    let (status, _) = send_json(
        env,
        Method::PUT,
        "/admin/lucid/peers/12D3KooWTESTPEER/nickname",
        &admin,
        json!({ "nickname": "   " }),
    )
    .await;
    assert_eq!(status, 400);

    let response = client()
        .delete(format!(
            "http://{}/admin/lucid/peers/12D3KooWTESTPEER/nickname",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &admin)
        .send()
        .await
        .expect("delete nickname");
    assert_eq!(response.status(), 200);
    let (_, body) = get_json(env, "/admin/lucid/peers", &admin).await;
    assert_eq!(body["peers"][0]["nickname"], Value::Null);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn only_an_admin_removes_a_computer_and_it_is_logged() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let remove = |cookie: Option<String>| {
        let url = format!("http://{}/admin/lucid/peers/12D3KooWTESTPEER", env.addr);
        let request = client().delete(url);
        let request = match cookie {
            Some(cookie) => request.header(reqwest::header::COOKIE, cookie),
            None => request,
        };
        async move { request.send().await.expect("remove").status().as_u16() }
    };
    assert_eq!(remove(None).await, 401);
    assert_eq!(remove(Some(admin)).await, 200);
    let logged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM lucid_actions WHERE action = 'peer_remove'")
            .fetch_one(&pool)
            .await
            .expect("action log");
    assert_eq!(logged, 1);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn every_change_is_written_to_the_action_log() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, _) = send_json(
        env,
        Method::POST,
        "/admin/lucid/settings",
        &admin,
        json!({ "manual_pause": true }),
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = send_json(
        env,
        Method::POST,
        "/admin/lucid/folders",
        &admin,
        json!({ "action": "add", "path": "D:\\nope" }),
    )
    .await;
    assert_eq!(status, 400, "refused by LUCID");

    let rows: Vec<ActionRow> = sqlx::query_as(
        "SELECT action, outcome, detail, person_name, message \
             FROM lucid_actions ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .expect("read action log");
    assert_eq!(rows.len(), 2, "one line per change: {rows:?}");
    assert_eq!(rows[0].0, "settings");
    assert_eq!(rows[0].1, "ok");
    assert_eq!(rows[0].3.as_deref(), Some("Test Admin"));
    assert_eq!(rows[1].0, "folders");
    assert_eq!(rows[1].1, "refused");
    assert_eq!(rows[1].2.as_deref(), Some("D:\\nope"));
    assert!(rows[1].4.as_deref().unwrap_or_default().contains("folder"));

    let (status, body) = get_json(env, "/admin/lucid/actions", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(body["actions"].as_array().unwrap().len(), 2);
    assert_eq!(body["actions"][0]["action"], "folders");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn plain_staff_may_view_but_not_change() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let staff = seed_staff_member(env, &admin).await;

    let (status, body) = get_json(env, "/admin/lucid/overview", &staff).await;
    assert_eq!(status, 200, "plain staff may look: {body}");
    assert_eq!(body["reachable"], true);

    env.stub.clear();
    for (method, path, body) in [
        (
            Method::POST,
            "/admin/lucid/settings",
            json!({"manual_pause": true}),
        ),
        (
            Method::POST,
            "/admin/lucid/provide",
            json!({"model_name":"phi4-mini","enable":false}),
        ),
        (
            Method::POST,
            "/admin/lucid/folders",
            json!({"action":"add","path":"D:\\models"}),
        ),
        (Method::POST, "/admin/lucid/invitations", json!({})),
        (
            Method::POST,
            "/admin/lucid/enroll",
            json!({"invitation":"lucid://join/x"}),
        ),
        (Method::POST, "/admin/lucid/probe/refresh", json!({})),
        (
            Method::POST,
            "/admin/lucid/runtime/setup",
            json!({"action":"pin_detected"}),
        ),
        (Method::POST, "/admin/lucid/cluster/rebalance", json!({})),
        (
            Method::POST,
            "/admin/lucid/cluster/execute",
            json!({"signed_plan":{},"input":"x"}),
        ),
        (
            Method::PUT,
            "/admin/lucid/peers/abc/nickname",
            json!({"nickname":"x"}),
        ),
    ] {
        let (status, body) = send_json(env, method, path, &staff, body).await;
        assert_eq!(status, 403, "plain staff refused on {path}: {body}");
    }
    assert!(
        env.stub.requests().is_empty(),
        "nothing was forwarded for refused callers"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn members_and_guests_cannot_read_or_change() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let member = seed_member(env, &admin).await;

    for path in ["/admin/lucid/overview", "/admin/lucid/peers"] {
        let (status, _) = get_json(env, path, &member).await;
        assert_eq!(status, 403, "{path} is staff only");
    }
    assert!(env.stub.requests().is_empty());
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
    let (_, body) = get_json(env, "/admin/lucid/overview", &admin).await;
    bodies.push(body.to_string());
    let (_, body) = send_json(
        env,
        Method::POST,
        "/admin/lucid/settings",
        &admin,
        json!({ "manual_pause": true }),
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
async fn lucid_down_is_reported_plainly() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(closed_provider_url())
        .execute(&pool)
        .await
        .expect("point at a closed port");

    let (status, body) = get_json(env, "/admin/lucid/overview", &admin).await;
    assert_eq!(status, 200, "down is not an error status");
    assert_eq!(body["reachable"], false);
    assert_eq!(
        body["message"],
        "The AI service on this computer is not answering."
    );
}
