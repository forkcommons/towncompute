//! End-to-end proof for plan step 8b: the overflow provider list.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --manifest-path service/Cargo.toml --test step8b_providers -- --include-ignored
//!
//! Requires Postgres at TEST_DATABASE_URL and a running LiteLLM gateway at
//! LITELLM_BASE_URL (see .env). The live local-Ollama test additionally needs
//! LUCID on port 11435 stopped and Ollama on 11434 serving `phi4-mini:latest`.

use std::net::SocketAddr;
use std::sync::OnceLock;

use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP_TOKEN: &str = "test-app-token";
const COOP_BASE: &str = "https://gateway.inference.coop/v1";
const OLLAMA_BASE: &str = "http://127.0.0.1:11434";
const OLLAMA_MODEL: &str = "phi4-mini:latest";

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
/// The provider list and the LiteLLM deployments are global, so every test in
/// this file runs one at a time.
static PROVIDERS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

async fn list_providers(addr: SocketAddr, cookie: &str) -> Vec<Value> {
    reqwest::Client::new()
        .get(format!("http://{addr}/admin/overflow"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET /admin/overflow")
        .json()
        .await
        .expect("provider list JSON")
}

async fn create_provider(
    addr: SocketAddr,
    cookie: &str,
    body: Value,
) -> (reqwest::StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/admin/overflow"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("POST /admin/overflow");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

async fn update_provider(
    addr: SocketAddr,
    cookie: &str,
    id: &str,
    body: Value,
) -> (reqwest::StatusCode, Value) {
    let response = reqwest::Client::new()
        .put(format!("http://{addr}/admin/overflow/{id}"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("PUT /admin/overflow/{id}");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

async fn delete_provider(addr: SocketAddr, cookie: &str, id: &str) -> reqwest::StatusCode {
    reqwest::Client::new()
        .delete(format!("http://{addr}/admin/overflow/{id}"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("DELETE /admin/overflow/{id}")
        .status()
}

async fn test_provider(addr: SocketAddr, cookie: &str, id: &str) -> Value {
    reqwest::Client::new()
        .post(format!("http://{addr}/admin/overflow/{id}/test"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("POST /admin/overflow/{id}/test")
        .json()
        .await
        .expect("test JSON")
}

async fn order_providers(addr: SocketAddr, cookie: &str, ids: &[&str]) -> Value {
    reqwest::Client::new()
        .put(format!("http://{addr}/admin/overflow/order"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "ids": ids }))
        .send()
        .await
        .expect("PUT /admin/overflow/order")
        .json()
        .await
        .expect("order JSON")
}

/// `POST /model/new` on the real gateway with the master key.
async fn admin_add_model(env: &TestEnv, name: &str, api_base: &str) {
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
            "model_info": { "towncompute": "step8b-test" },
        }))
        .send()
        .await
        .expect("POST /model/new");
    assert!(
        response.status().is_success(),
        "add model {name}: {}",
        response.text().await.unwrap_or_default()
    );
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
    let info: Value = client
        .get(format!("{}/model/info", env.litellm_base))
        .bearer_auth(&env.master_key)
        .send()
        .await
        .expect("GET /model/info")
        .json()
        .await
        .unwrap_or(Value::Null);
    if let Some(entries) = info.get("data").and_then(Value::as_array) {
        for entry in entries {
            if entry.get("model_name").and_then(Value::as_str) == Some(name) {
                if let Some(id) = entry
                    .get("model_info")
                    .and_then(|info| info.get("id"))
                    .and_then(Value::as_str)
                {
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

async fn model_exists(env: &TestEnv, name: &str) -> Option<Value> {
    let info: Value = reqwest::Client::new()
        .get(format!("{}/model/info", env.litellm_base))
        .bearer_auth(&env.master_key)
        .send()
        .await
        .expect("GET /model/info")
        .json()
        .await
        .expect("model info JSON");
    info.get("data")
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.get("model_name").and_then(Value::as_str) == Some(name))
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
    let value: Value = response.json().await.expect("key JSON");
    value
        .get("key")
        .or_else(|| value.get("token"))
        .and_then(Value::as_str)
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

async fn inject(addr: SocketAddr, user: &str, body: Value) -> reqwest::Response {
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

async fn create_ok(addr: SocketAddr, cookie: &str, body: Value) -> Value {
    let (status, value) = create_provider(addr, cookie, body).await;
    assert_eq!(status, 201, "create provider: {value}");
    value
}

/// Remove the providers a test created, keeping the migrated co-op row.
async fn delete_all_overflow(addr: SocketAddr, cookie: &str, prefix: &str) {
    for provider in list_providers(addr, cookie).await {
        // Keep only the migrated co-op row (base name `coop-overflow`);
        // remove every provider a test made, including test coop providers.
        let name = provider["litellm_model_name"].as_str().unwrap_or_default();
        let base = name.strip_prefix(prefix).unwrap_or(name);
        if base == "coop-overflow" {
            continue;
        }
        let id = provider["id"].as_str().expect("provider id");
        let _ = delete_provider(addr, cookie, id).await;
    }
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn list_never_returns_keys() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;

    let secret = "sk-list-secret-never-echo-4321";
    let created = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "coop",
            "label": "Co-op list test",
            "base_url": COOP_BASE,
            "model": "deepseek-flash-green",
            "enabled": false,
            "api_key": secret,
        }),
    )
    .await;
    assert_eq!(created["key_set"], true);
    assert_eq!(created["key_last4"], "4321");
    assert!(created.get("api_key").is_none(), "no api_key field");

    let listed = list_providers(env.addr, &cookie).await;
    let rendered = Value::Array(listed.clone()).to_string();
    assert!(
        !rendered.contains(secret) && !rendered.contains("never-echo"),
        "the list never returns the key: {rendered}"
    );
    let row = listed
        .iter()
        .find(|row| row["id"] == created["id"])
        .expect("created provider listed");
    assert_eq!(row["key_last4"], "4321");

    delete_all_overflow(env.addr, &cookie, &env.prefix).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn create_each_kind_registers_litellm_model() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;

    let cases = vec![
        (
            json!({
                "kind": "coop",
                "label": "Co-op kind",
                "base_url": COOP_BASE,
                "model": "deepseek-flash-green",
                "enabled": true,
                "api_key": "sk-kind-coop-0001",
            }),
            "openai/deepseek-flash-green",
        ),
        (
            json!({
                "kind": "ollama",
                "label": "Ollama kind",
                "base_url": OLLAMA_BASE,
                "model": "phi4-mini:latest",
                "enabled": true,
            }),
            "ollama_chat/phi4-mini:latest",
        ),
        (
            json!({
                "kind": "openai_compatible",
                "label": "OpenAI-compatible kind",
                "base_url": "http://127.0.0.1:18000/v1",
                "model": "local-model",
                "enabled": true,
                "api_key": "sk-kind-local-0002",
            }),
            "openai/local-model",
        ),
        (
            json!({
                "kind": "azure_openai",
                "label": "Azure kind",
                "base_url": "https://example.openai.azure.com",
                "model": "my-deployment",
                "api_version": "2024-10-21",
                "enabled": true,
                "api_key": "sk-kind-azure-0003",
            }),
            "azure/my-deployment",
        ),
    ];

    for (body, expected_model) in cases {
        let created = create_ok(env.addr, &cookie, body).await;
        let name = created["litellm_model_name"]
            .as_str()
            .expect("litellm_model_name")
            .to_string();
        assert!(
            name.starts_with(&env.prefix) && name[env.prefix.len()..].starts_with("overflow-"),
            "model name is prefixed: {name}"
        );
        let model = model_exists(env, &name).await.expect("registered model");
        assert_eq!(
            model["litellm_params"]["model"], expected_model,
            "LiteLLM model string for {name}"
        );
        assert_eq!(
            model["litellm_params"]["api_base"], created["base_url"],
            "api_base for {name}"
        );
        if created["kind"] == "azure_openai" {
            assert_eq!(
                model["litellm_params"]["api_version"], "2024-10-21",
                "api_version for {name}"
            );
        }
        assert!(
            !model.to_string().contains("sk-kind-"),
            "the provider key is not readable back from /model/info"
        );
    }

    delete_all_overflow(env.addr, &cookie, &env.prefix).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn disable_and_delete_remove_litellm_model() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;

    let created = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "openai_compatible",
            "label": "Disable me",
            "base_url": "http://127.0.0.1:18001/v1",
            "model": "disable-model",
            "enabled": true,
            "api_key": "sk-disable-7777",
        }),
    )
    .await;
    let id = created["id"].as_str().expect("id").to_string();
    let name = created["litellm_model_name"]
        .as_str()
        .expect("name")
        .to_string();
    assert!(model_exists(env, &name).await.is_some());

    // Disable: the deployment goes, the row and key stay.
    let (status, disabled) = update_provider(
        env.addr,
        &cookie,
        &id,
        json!({
            "kind": "openai_compatible",
            "label": "Disable me",
            "base_url": "http://127.0.0.1:18001/v1",
            "model": "disable-model",
            "enabled": false,
        }),
    )
    .await;
    assert_eq!(status, 200, "disable provider: {disabled}");
    assert_eq!(disabled["key_last4"], "7777", "the key is kept");
    assert!(
        model_exists(env, &name).await.is_none(),
        "the deployment is deleted when disabled"
    );

    // Re-enable with the stored key.
    let (status, enabled) = update_provider(
        env.addr,
        &cookie,
        &id,
        json!({
            "kind": "openai_compatible",
            "label": "Disable me",
            "base_url": "http://127.0.0.1:18001/v1",
            "model": "disable-model",
            "enabled": true,
        }),
    )
    .await;
    assert_eq!(status, 200, "re-enable provider: {enabled}");
    assert!(model_exists(env, &name).await.is_some());

    // Delete: the deployment and the row go.
    assert_eq!(
        delete_provider(env.addr, &cookie, &id).await,
        204,
        "delete provider"
    );
    assert!(model_exists(env, &name).await.is_none());
    assert!(
        list_providers(env.addr, &cookie)
            .await
            .iter()
            .all(|row| row["id"] != id.as_str()),
        "the deleted provider is gone from the list"
    );
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn order_sets_fallback_chain() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;

    // The first fallback answers 500; the second answers normally.
    let failing = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("first provider broke"))
        .mount(&failing)
        .await;
    let second_mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "second-served",
            "object": "chat.completion",
            "model": "second-model",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "from second" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 4, "completion_tokens": 3 },
        })))
        .mount(&second_mock)
        .await;

    let first = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "coop",
            "label": "First overflow",
            "base_url": format!("{}/v1", failing.uri()),
            "model": "first-model",
            "enabled": true,
            "api_key": "sk-order-first-0001",
        }),
    )
    .await;
    let second = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "openai_compatible",
            "label": "Second overflow",
            "base_url": format!("{}/v1", second_mock.uri()),
            "model": "second-model",
            "enabled": true,
            "api_key": "sk-order-second-0002",
        }),
    )
    .await;
    let (first_id, first_name) = (
        first["id"].as_str().unwrap().to_string(),
        first["litellm_model_name"].as_str().unwrap().to_string(),
    );
    let (second_id, second_name) = (
        second["id"].as_str().unwrap().to_string(),
        second["litellm_model_name"].as_str().unwrap().to_string(),
    );

    let ordered = order_providers(env.addr, &cookie, &[&first_id, &second_id]).await;
    let ids: Vec<&str> = ordered
        .as_array()
        .expect("ordered list")
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .filter(|id| *id == first_id.as_str() || *id == second_id.as_str())
        .collect();
    assert_eq!(ids, vec![first_id.as_str(), second_id.as_str()]);

    // A model group whose upstream is a closed port: the LUCID-down case.
    let down = format!("{}tc-down-{}", env.prefix, Uuid::new_v4());
    admin_add_model(env, &down, "http://127.0.0.1:1/v1").await;
    let key = generate_key(env, &[down.clone(), first_name, second_name]).await;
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
    assert!(
        text.contains("from second"),
        "the second provider answered: {text}"
    );
    assert_eq!(
        served_by(&pool, account_id).await.as_deref(),
        Some("Second overflow"),
        "the usage row says the second provider served it"
    );

    delete_key(env, &key).await;
    admin_delete_model(env, &down).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn coop_row_migrated() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;

    let rows: Vec<(String, String, String, bool, String)> = sqlx::query_as(
        "SELECT label, base_url, model, enabled, litellm_model_name \
         FROM overflow_providers WHERE kind = 'coop'",
    )
    .fetch_all(&pool)
    .await
    .expect("coop row");
    assert_eq!(rows.len(), 1, "exactly one co-op row");
    let (label, base_url, model, enabled, name) = &rows[0];
    assert_eq!(label, "Inference Co-op");
    assert_eq!(base_url, COOP_BASE);
    assert_eq!(model, "deepseek-flash-green");
    assert!(!enabled, "the migrated row starts disabled");
    assert_eq!(name, "coop-overflow", "the step 8 name is kept");

    let legacy: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.provider_settings')::text")
            .fetch_one(&pool)
            .await
            .expect("legacy table lookup");
    assert!(legacy.is_none(), "provider_settings is replaced");
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn test_route_per_kind() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;

    // Co-op and OpenAI-compatible: GET {base}/models with a bearer key.
    for (kind, key, count) in [
        ("coop", "sk-test-coop-1111", 2usize),
        ("openai_compatible", "sk-test-openai-2222", 1usize),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", format!("Bearer {key}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "object": "list",
                "data": (0..count).map(|i| json!({ "id": format!("model-{i}") })).collect::<Vec<_>>(),
            })))
            .mount(&server)
            .await;
        let created = create_ok(
            env.addr,
            &cookie,
            json!({
                "kind": kind,
                "label": format!("{kind} test"),
                "base_url": format!("{}/v1", server.uri()),
                "model": "test-model",
                "enabled": false,
                "api_key": key,
            }),
        )
        .await;
        let id = created["id"].as_str().unwrap();
        let result = test_provider(env.addr, &cookie, id).await;
        assert_eq!(result["ok"], true, "{kind} test: {result}");
        assert_eq!(result["model_count"], count, "{kind} test: {result}");
        assert!(!result.to_string().contains(key), "key not echoed");
    }

    // Ollama: GET {base}/api/tags, no key needed.
    let ollama = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [{ "name": "phi4-mini:latest" }],
        })))
        .mount(&ollama)
        .await;
    let created = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "ollama",
            "label": "ollama test",
            "base_url": ollama.uri(),
            "model": "phi4-mini:latest",
            "enabled": false,
        }),
    )
    .await;
    let result = test_provider(env.addr, &cookie, created["id"].as_str().unwrap()).await;
    assert_eq!(result["ok"], true, "ollama test: {result}");
    assert_eq!(result["model_count"], 1);

    // Azure: GET {base}/openai/deployments?api-version=... with an api-key header.
    let azure = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openai/deployments"))
        .and(query_param("api-version", "2024-10-21"))
        .and(header("api-key", "sk-test-azure-3333"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [{ "id": "a" }, { "id": "b" }, { "id": "c" }],
        })))
        .mount(&azure)
        .await;
    let created = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "azure_openai",
            "label": "azure test",
            "base_url": azure.uri(),
            "model": "deployment",
            "api_version": "2024-10-21",
            "enabled": false,
            "api_key": "sk-test-azure-3333",
        }),
    )
    .await;
    let result = test_provider(env.addr, &cookie, created["id"].as_str().unwrap()).await;
    assert_eq!(result["ok"], true, "azure test: {result}");
    assert_eq!(result["model_count"], 3);

    delete_all_overflow(env.addr, &cookie, &env.prefix).await;
}

#[tokio::test]
#[ignore = "live: needs LUCID stopped and local Ollama on 11434"]
async fn live_local_ollama_fallback() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;

    // The fallback path only exists when LUCID cannot answer.
    let lucid_up = tokio::net::TcpStream::connect("127.0.0.1:11435")
        .await
        .is_ok();
    assert!(
        !lucid_up,
        "stop LUCID on 127.0.0.1:11435 before running the live test"
    );
    let ollama_up = tokio::net::TcpStream::connect("127.0.0.1:11434")
        .await
        .is_ok();
    assert!(ollama_up, "Ollama is not listening on 127.0.0.1:11434");

    let provider = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "ollama",
            "label": "Local Ollama",
            "base_url": OLLAMA_BASE,
            "model": OLLAMA_MODEL,
            "enabled": true,
        }),
    )
    .await;
    let name = provider["litellm_model_name"]
        .as_str()
        .expect("litellm_model_name")
        .to_string();

    let key = generate_key(env, &["lucid-phi4-mini".to_string(), name]).await;
    let (account_id, email) = seed_patron_with_key(&pool, &key).await;

    // One live request, small output.
    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": "Reply with one word." }],
            "max_tokens": 32,
        }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("reply body");
    assert_eq!(status, 200, "the live fallback request succeeds: {text}");
    let receipt: Option<(String, String, i32, i32, Option<String>)> = sqlx::query_as(
        "SELECT model, litellm_request_id, tokens_in, tokens_out, served_by \
         FROM usage_receipts WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(&pool)
    .await
    .expect("live receipt");
    let (model, request_id, tokens_in, tokens_out, served) = receipt.expect("usage row saved");
    assert_eq!(
        served.as_deref(),
        Some("Local Ollama"),
        "served_by names the Ollama provider (request {request_id})"
    );
    eprintln!(
        "live ollama receipt: served_by={:?} model={} tokens_in={} tokens_out={}",
        served, model, tokens_in, tokens_out
    );

    delete_key(env, &key).await;
    delete_all_overflow(env.addr, &cookie, &env.prefix).await;
}
