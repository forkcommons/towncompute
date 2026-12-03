//! End-to-end proof for plan step 8: co-op overflow settings, encrypted key
//! storage, LiteLLM deployment registration, and request-level fallback.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --manifest-path service/Cargo.toml --test step8_coop -- --include-ignored
//!
//! Requires Postgres at TEST_DATABASE_URL and a running LiteLLM gateway at
//! LITELLM_BASE_URL (see .env). LUCID itself is not required: the routing
//! tests register temporary deployments that point at a local mock (the
//! "LUCID up" case) or at a closed port (the "LUCID down" case), so the
//! fallback path is proven deterministically. The live check in
//! `phase-logs/s8/live-check.md` exercises the real stopped-LUCID path.

use std::net::SocketAddr;
use std::sync::OnceLock;

use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::settings::COOP_MODEL_NAME;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP_TOKEN: &str = "test-app-token";
const COOP_BASE: &str = "https://gateway.inference.coop/v1";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    litellm_base: String,
    master_key: String,
    /// Unique per run so these tests can never touch a real gateway model.
    prefix: String,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
/// Co-op settings are one global row and `coop-overflow` is one deployment, so
/// every test in this file runs one at a time.
static SETTINGS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    })
}

fn env_var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing env var {name} (load .env first)"))
}

fn with_database(url: &str, database: &str) -> String {
    let base = url.rsplit_once('/').expect("URL has a /database").0;
    format!("{base}/{database}")
}

async fn test_pool(env: &TestEnv) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
}

async fn test_env() -> &'static TestEnv {
    ENV.get_or_init(|| async {
        runtime()
            .spawn(init())
            .await
            .expect("test environment initialized")
    })
    .await
}

async fn init() -> TestEnv {
    dotenvy::dotenv().ok();
    let test_url = env_var("TEST_DATABASE_URL");
    let litellm_base = env_var("LITELLM_BASE_URL");
    let master_key = env_var("LITELLM_MASTER_KEY");
    let prefix = format!("t{}-", &Uuid::new_v4().simple().to_string()[..8]);

    let admin_url = with_database(&test_url, "postgres");
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .expect("connect to postgres database");
    sqlx::query("DROP DATABASE IF EXISTS towncompute_test WITH (FORCE)")
        .execute(&mut admin)
        .await
        .expect("drop towncompute_test");
    sqlx::query("CREATE DATABASE towncompute_test")
        .execute(&mut admin)
        .await
        .expect("create towncompute_test");
    drop(admin);

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&test_url)
        .await
        .expect("connect to towncompute_test");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations run");

    let state = AppState {
        pool: pool.clone(),
        litellm: LitellmClient::new(&litellm_base, &master_key),
        crypto: Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key"),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: litellm_base.clone(),
        app_token: APP_TOKEN.into(),
        local_only_forced: false,
        litellm_prefix: prefix.clone(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let app = build_app(state);
    runtime().spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    TestEnv {
        addr,
        db_url: test_url,
        litellm_base,
        master_key,
        prefix,
    }
}

/// The co-op deployment name this run uses in the gateway.
fn coop_model(env: &TestEnv) -> String {
    format!("{}{}", env.prefix, COOP_MODEL_NAME)
}

async fn seed_staff_session(pool: &PgPool, addr: SocketAddr) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(response.status(), 200, "staff login");
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("Set-Cookie ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

/// A patron with an active, already-encrypted key. Returns `(account_id, email)`.
async fn seed_patron_with_key(pool: &PgPool, key: &str) -> (Uuid, String) {
    let email = format!("patron-{}@example.test", Uuid::new_v4());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('Patron', $1, 'patron') \
         RETURNING id",
    )
    .bind(&email)
    .fetch_one(pool)
    .await
    .expect("insert patron");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'patron', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .expect("insert account");

    let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("enc key");
    let (ciphertext, nonce) = crypto.encrypt(key.as_bytes()).expect("encrypt");
    sqlx::query(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(format!("tc-person-{person_id}"))
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(pool)
    .await
    .expect("insert key");

    (account_id, email)
}

async fn put_coop(
    addr: SocketAddr,
    cookie: &str,
    body: serde_json::Value,
) -> (reqwest::StatusCode, serde_json::Value) {
    let response = reqwest::Client::new()
        .put(format!("http://{addr}/admin/settings/coop"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("PUT /admin/settings/coop");
    let status = response.status();
    let value = response.json().await.unwrap_or(serde_json::Value::Null);
    (status, value)
}

async fn get_coop(addr: SocketAddr, cookie: &str) -> serde_json::Value {
    reqwest::Client::new()
        .get(format!("http://{addr}/admin/settings/coop"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET /admin/settings/coop")
        .json()
        .await
        .expect("settings JSON")
}

async fn disable_coop(addr: SocketAddr, cookie: &str) {
    let (status, _) = put_coop(
        addr,
        cookie,
        json!({ "base_url": COOP_BASE, "model": "deepseek-flash-green", "enabled": false }),
    )
    .await;
    assert_eq!(status, 200, "disable co-op");
}

/// `POST /model/new` on the real gateway with the master key.
async fn admin_add_model(env: &TestEnv, name: &str, api_base: &str) -> String {
    debug_assert!(
        name.starts_with(&env.prefix),
        "test may only create models with its own prefix, got {name}"
    );
    let response = reqwest::Client::new()
        .post(format!("{}/model/new", env.litellm_base))
        .bearer_auth(&env.master_key)
        .json(&json!({
            "model_name": name,
            "litellm_params": {
                "model": "openai/test-model",
                "api_base": api_base,
                "api_key": "test-upstream-key",
            },
            "model_info": { "towncompute": "step8-test" },
        }))
        .send()
        .await
        .expect("POST /model/new");
    assert!(
        response.status().is_success(),
        "add model {name}: {}",
        response.text().await.unwrap_or_default()
    );
    String::new()
}

async fn admin_delete_model(env: &TestEnv, name: &str) {
    // Safety: a test may only ever delete a model it namespaced itself.
    debug_assert!(
        env.prefix.is_empty() || name.starts_with(&env.prefix),
        "refusing to delete unprefixed model {name}"
    );
    if !env.prefix.is_empty() && !name.starts_with(&env.prefix) {
        panic!("refusing to delete unprefixed model {name}");
    }
    let client = reqwest::Client::new();
    let info: serde_json::Value = client
        .get(format!("{}/model/info", env.litellm_base))
        .bearer_auth(&env.master_key)
        .send()
        .await
        .expect("GET /model/info")
        .json()
        .await
        .unwrap_or(serde_json::Value::Null);
    if let Some(entries) = info.get("data").and_then(|data| data.as_array()) {
        for entry in entries {
            if entry.get("model_name").and_then(|name| name.as_str()) == Some(name) {
                let id = entry
                    .get("model_info")
                    .and_then(|info| info.get("id"))
                    .and_then(|id| id.as_str());
                if let Some(id) = id {
                    let _ = client
                        .post(format!("{}/model/delete", env.litellm_base))
                        .bearer_auth(&env.master_key)
                        .json(&json!({ "id": id }))
                        .send()
                        .await;
                }
            }
        }
    }
}

async fn model_exists(env: &TestEnv, name: &str) -> Option<serde_json::Value> {
    let info: serde_json::Value = reqwest::Client::new()
        .get(format!("{}/model/info", env.litellm_base))
        .bearer_auth(&env.master_key)
        .send()
        .await
        .expect("GET /model/info")
        .json()
        .await
        .expect("model info JSON");
    info.get("data")
        .and_then(|data| data.as_array())
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.get("model_name").and_then(|name| name.as_str()) == Some(name))
                .cloned()
        })
}

/// Generate a real LiteLLM key that may call `models`.
async fn generate_key(env: &TestEnv, models: &[String]) -> String {
    let response = reqwest::Client::new()
        .post(format!("{}/key/generate", env.litellm_base))
        .bearer_auth(&env.master_key)
        .json(&json!({
            "models": models,
            "max_budget": 5.0,
            "budget_duration": "30d",
        }))
        .send()
        .await
        .expect("POST /key/generate");
    let value: serde_json::Value = response.json().await.expect("key JSON");
    value
        .get("key")
        .or_else(|| value.get("token"))
        .and_then(|key| key.as_str())
        .expect("generated key")
        .to_string()
}

async fn delete_key(env: &TestEnv, key: &str) {
    let _ = reqwest::Client::new()
        .post(format!("{}/key/delete", env.litellm_base))
        .bearer_auth(&env.master_key)
        .json(&json!({ "keys": [key] }))
        .send()
        .await;
}

async fn inject(addr: SocketAddr, user: &str, body: serde_json::Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {APP_TOKEN}"),
        )
        .header("X-TownCompute-User", user)
        .json(&body)
        .send()
        .await
        .expect("POST /v1/chat/completions")
}

async fn served_by(pool: &PgPool, account_id: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "SELECT served_by FROM usage_receipts WHERE account_id = $1 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .expect("read served_by")
}

/// A minimal OpenAI-compatible co-op: `/v1/models` and `/v1/chat/completions`.
async fn mock_coop(marker: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer sk-coop-test-0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [
                { "id": "deepseek-flash-green" },
                { "id": "glm-flash-green" },
                { "id": "glm-tee" },
            ],
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": format!("coop-{marker}"),
            "object": "chat.completion",
            "model": "deepseek-flash-green",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "from coop" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 4, "completion_tokens": 3 },
        })))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn settings_never_return_key() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    let secret = "sk-secret-never-echo-9876";

    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": COOP_BASE,
            "model": "deepseek-flash-green",
            "enabled": false,
            "api_key": secret,
        }),
    )
    .await;
    assert_eq!(status, 200, "save settings");

    let settings = get_coop(env.addr, &cookie).await;
    let rendered = settings.to_string();
    assert!(
        !rendered.contains(secret) && !rendered.contains("never-echo"),
        "the key is never returned: {rendered}"
    );
    assert_eq!(settings["key_set"], true);
    assert_eq!(settings["key_last4"], "9876");
    assert!(settings.get("api_key").is_none(), "no api_key field");
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn key_is_stored_encrypted() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    let secret = "sk-encrypt-me-abcd1234";

    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": COOP_BASE,
            "model": "deepseek-flash-green",
            "enabled": false,
            "api_key": secret,
        }),
    )
    .await;
    assert_eq!(status, 200, "save settings");

    let (ciphertext, nonce, last4): (Vec<u8>, Vec<u8>, Option<String>) = sqlx::query_as(
        "SELECT key_ciphertext, key_nonce, key_last4 FROM overflow_providers \
         WHERE kind = 'coop'",
    )
    .fetch_one(&pool)
    .await
    .expect("settings row");
    assert_ne!(
        ciphertext,
        secret.as_bytes(),
        "stored bytes are not the key"
    );
    assert_eq!(last4.as_deref(), Some("1234"));

    let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("enc key");
    let plaintext = crypto.decrypt(&ciphertext, &nonce).expect("decrypt");
    assert_eq!(String::from_utf8(plaintext).unwrap(), secret);
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn test_connection_reports_ok_and_error() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let coop = mock_coop("ok").await;
    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": format!("{}/v1", coop.uri()),
            "model": "deepseek-flash-green",
            "enabled": false,
            "api_key": "sk-coop-test-0001",
        }),
    )
    .await;
    assert_eq!(status, 200, "save mock co-op settings");

    let ok: serde_json::Value = reqwest::Client::new()
        .post(format!("http://{}/admin/settings/coop/test", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("POST /admin/settings/coop/test")
        .json()
        .await
        .expect("test JSON");
    assert_eq!(ok["ok"], true, "mock co-op answers: {ok}");
    assert_eq!(ok["model_count"], 3);
    assert!(!ok.to_string().contains("sk-coop-test"), "key not echoed");

    // A co-op that answers 500 is reported as a failure with its status.
    let failing = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(500).set_body_string("upstream broke"))
        .mount(&failing)
        .await;
    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": format!("{}/v1", failing.uri()),
            "model": "deepseek-flash-green",
            "enabled": false,
        }),
    )
    .await;
    assert_eq!(status, 200, "save failing co-op settings");

    let failed: serde_json::Value = reqwest::Client::new()
        .post(format!("http://{}/admin/settings/coop/test", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("POST test")
        .json()
        .await
        .expect("test JSON");
    assert_eq!(failed["ok"], false, "500 is reported: {failed}");
    assert_eq!(failed["status"], 500);
    assert!(failed["error"]
        .as_str()
        .unwrap_or("")
        .contains("upstream broke"));
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn enable_registers_litellm_model() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    disable_coop(env.addr, &cookie).await;

    let (status, body) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": COOP_BASE,
            "model": "glm-flash-green",
            "enabled": true,
            "api_key": "sk-enable-test-5555",
        }),
    )
    .await;
    assert_eq!(status, 200, "enable co-op: {body}");
    assert_eq!(body["enabled"], true);

    let model = model_exists(env, &coop_model(env))
        .await
        .expect("coop-overflow deployment registered");
    assert_eq!(
        model["litellm_params"]["api_base"], COOP_BASE,
        "the deployment points at the configured co-op"
    );
    assert_eq!(
        model["litellm_params"]["model"], "openai/glm-flash-green",
        "the deployment uses the configured co-op model"
    );
    assert!(
        !model.to_string().contains("sk-enable-test"),
        "the co-op key is not readable back from /model/info"
    );

    disable_coop(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn disable_removes_it() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": COOP_BASE,
            "model": "deepseek-flash-green",
            "enabled": true,
            "api_key": "sk-disable-test-6666",
        }),
    )
    .await;
    assert_eq!(status, 200, "enable co-op");
    assert!(model_exists(env, &coop_model(env)).await.is_some());

    disable_coop(env.addr, &cookie).await;
    assert!(
        model_exists(env, &coop_model(env)).await.is_none(),
        "coop-overflow is deleted when disabled"
    );
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn fallback_goes_to_coop_when_lucid_down() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    disable_coop(env.addr, &cookie).await;

    let coop = mock_coop("down").await;
    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": format!("{}/v1", coop.uri()),
            "model": "deepseek-flash-green",
            "enabled": true,
            "api_key": "sk-coop-test-0001",
        }),
    )
    .await;
    assert_eq!(status, 200, "enable co-op with a mock");

    // A model group whose upstream is a closed port: the "LUCID down" case.
    let down = format!("{}tc-down-{}", env.prefix, Uuid::new_v4());
    admin_add_model(env, &down, "http://127.0.0.1:1/v1").await;
    let key = generate_key(env, &[down.clone(), coop_model(env)]).await;
    let (account_id, email) = seed_patron_with_key(&pool, &key).await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": down,
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("reply body");
    assert_eq!(status, 200, "fallback request succeeds: {text}");
    assert!(text.contains("from coop"), "the co-op answered: {text}");
    assert_eq!(
        served_by(&pool, account_id).await.as_deref(),
        Some("Inference Co-op"),
        "the usage row names the co-op provider"
    );

    delete_key(env, &key).await;
    admin_delete_model(env, &down).await;
    disable_coop(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn lucid_up_serves_lucid() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    disable_coop(env.addr, &cookie).await;

    // A healthy upstream standing in for LUCID.
    let lucid = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "lucid-up",
            "object": "chat.completion",
            "model": "test-model",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "from lucid" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 2, "completion_tokens": 2 },
        })))
        .mount(&lucid)
        .await;

    let up = format!("{}tc-up-{}", env.prefix, Uuid::new_v4());
    admin_add_model(env, &up, &format!("{}/v1", lucid.uri())).await;

    let coop = mock_coop("unused").await;
    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": format!("{}/v1", coop.uri()),
            "model": "deepseek-flash-green",
            "enabled": true,
            "api_key": "sk-coop-test-0001",
        }),
    )
    .await;
    assert_eq!(status, 200, "enable co-op");

    let key = generate_key(env, &[up.clone(), coop_model(env)]).await;
    let (account_id, email) = seed_patron_with_key(&pool, &key).await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": up,
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("reply body");
    assert_eq!(status, 200, "request succeeds: {text}");
    assert!(text.contains("from lucid"), "LUCID answered: {text}");
    assert_eq!(
        served_by(&pool, account_id).await.as_deref(),
        Some("lucid"),
        "the usage row says LUCID served it"
    );

    delete_key(env, &key).await;
    admin_delete_model(env, &up).await;
    disable_coop(env.addr, &cookie).await;
}
