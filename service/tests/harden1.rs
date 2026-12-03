//! Hardening proofs (brief tc-harden1).
//!
//! Every LiteLLM model and key alias this file creates carries a unique
//! per-run prefix (`t<8 hex>-`), and cleanup deletes only names with that
//! prefix. A guard runs the same cleanup on panic, so this file can never
//! delete a real model in a shared gateway.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --manifest-path service/Cargo.toml --test harden1 -- --include-ignored
//!
//! Requires Postgres at TEST_DATABASE_URL and a running LiteLLM gateway at
//! LITELLM_BASE_URL (see .env).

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

const APP_TOKEN: &str = "test-app-token";
const CLOSED_BASE: &str = "http://127.0.0.1:1";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    litellm_base: String,
    master_key: String,
    prefix: String,
    crypto: Crypto,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
/// Every test in this file mutates the same provider table and shares one
/// prefix, so they run one at a time.
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn app_state(env: &TestEnv, pool: PgPool, litellm_base: &str) -> AppState {
    AppState {
        pool,
        litellm: LitellmClient::new(litellm_base, &env.master_key),
        crypto: env.crypto.clone(),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: litellm_base.to_string(),
        app_token: APP_TOKEN.into(),
        local_only_forced: false,
        litellm_prefix: env.prefix.clone(),
    }
}

async fn serve(state: AppState) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let app = build_app(state);
    runtime().spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    addr
}

async fn init() -> TestEnv {
    dotenvy::dotenv().ok();
    let test_url = env_var("TEST_DATABASE_URL");
    let litellm_base = env_var("LITELLM_BASE_URL");
    let master_key = env_var("LITELLM_MASTER_KEY");
    let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key");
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

    let env = TestEnv {
        addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        db_url: test_url,
        litellm_base,
        master_key,
        prefix,
        crypto,
    };
    let addr = serve(app_state(&env, pool, &env.litellm_base)).await;
    TestEnv { addr, ..env }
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
async fn seed_patron_with_key(env: &TestEnv, pool: &PgPool, key: &str) -> (Uuid, String) {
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

    let (ciphertext, nonce) = env.crypto.encrypt(key.as_bytes()).expect("encrypt");
    sqlx::query(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(format!("{}tc-person-{person_id}", env.prefix))
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(pool)
    .await
    .expect("insert key");

    (account_id, email)
}

async fn model_names(env: &TestEnv) -> Vec<String> {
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
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("model_name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

async fn model_exists(env: &TestEnv, name: &str) -> bool {
    model_names(env).await.iter().any(|present| present == name)
}

/// Delete every model whose name carries this run's prefix. Never touches a
/// name without the prefix.
async fn delete_prefixed_models(base: &str, master_key: &str, prefix: &str) {
    if prefix.is_empty() {
        return;
    }
    let client = reqwest::Client::new();
    let info: Value = match client
        .get(format!("{base}/model/info"))
        .bearer_auth(master_key)
        .send()
        .await
    {
        Ok(response) => response.json().await.unwrap_or(Value::Null),
        Err(_) => return,
    };
    if let Some(entries) = info.get("data").and_then(Value::as_array) {
        for entry in entries {
            let Some(name) = entry.get("model_name").and_then(Value::as_str) else {
                continue;
            };
            if !name.starts_with(prefix) {
                continue;
            }
            let Some(id) = entry
                .get("model_info")
                .and_then(|info| info.get("id"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let _ = client
                .post(format!("{base}/model/delete"))
                .bearer_auth(master_key)
                .json(&json!({ "id": id }))
                .send()
                .await;
        }
    }
}

/// Cleanup that also runs when a test panics.
struct PrefixGuard<'a> {
    env: &'a TestEnv,
}

impl Drop for PrefixGuard<'_> {
    fn drop(&mut self) {
        let base = self.env.litellm_base.clone();
        let master = self.env.master_key.clone();
        let prefix = self.env.prefix.clone();
        // A separate thread with its own runtime: dropping may happen inside
        // the test runtime, where block_on would panic.
        let _ = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("cleanup runtime");
            rt.block_on(delete_prefixed_models(&base, &master, &prefix));
        })
        .join();
    }
}

/// `POST /model/new`, refusing any name outside this run's prefix.
async fn add_model(env: &TestEnv, name: &str, api_base: &str) {
    assert!(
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
            "model_info": { "towncompute": "harden1-test" },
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

/// Delete one model by name, refusing anything outside this run's prefix.
async fn delete_model(env: &TestEnv, name: &str) {
    assert!(
        env.prefix.is_empty() || name.starts_with(&env.prefix),
        "refusing to delete unprefixed model {name}"
    );
    let client = reqwest::Client::new();
    let info: Value = client
        .get(format!("{}/model/info", env.litellm_base))
        .bearer_auth(&env.master_key)
        .send()
        .await
        .expect("GET /model/info")
        .json()
        .await
        .expect("model info JSON");
    if let Some(entries) = info.get("data").and_then(Value::as_array) {
        for entry in entries {
            if entry.get("model_name").and_then(Value::as_str) != Some(name) {
                continue;
            }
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

async fn create_provider(addr: SocketAddr, cookie: &str, body: Value) -> Value {
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/admin/overflow"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("POST /admin/overflow");
    let status = response.status();
    let value: Value = response.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 201, "create provider: {value}");
    value
}

async fn delete_provider(addr: SocketAddr, cookie: &str, id: &str) {
    let _ = reqwest::Client::new()
        .delete(format!("http://{addr}/admin/overflow/{id}"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn created_model_names_carry_the_prefix() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let _guard = PrefixGuard { env };
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let provider = create_provider(
        env.addr,
        &cookie,
        json!({
            "kind": "openai_compatible",
            "label": "Prefix test",
            "base_url": "http://127.0.0.1:18000/v1",
            "model": "prefix-model",
            "enabled": true,
            "api_key": "sk-prefix-test-0001",
        }),
    )
    .await;
    let name = provider["litellm_model_name"]
        .as_str()
        .expect("litellm_model_name")
        .to_string();
    assert!(
        name.starts_with(&env.prefix),
        "the created deployment is prefixed: {name}"
    );
    assert!(model_exists(env, &name).await, "the prefixed model exists");

    // The migration's co-op row uses a base name; the effective name is
    // prefixed and the real `coop-overflow` is untouched.
    let rows: Vec<String> = sqlx::query_scalar("SELECT litellm_model_name FROM overflow_providers")
        .fetch_all(&pool)
        .await
        .expect("provider names");
    assert!(
        rows.iter().any(|row| row == "coop-overflow"),
        "the co-op base name is still stored: {rows:?}"
    );

    let id = provider["id"].as_str().expect("id");
    delete_provider(env.addr, &cookie, id).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn selfcheck_recreates_a_missing_prefixed_model() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let _guard = PrefixGuard { env };
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let provider = create_provider(
        env.addr,
        &cookie,
        json!({
            "kind": "openai_compatible",
            "label": "Self-check test",
            "base_url": "http://127.0.0.1:18000/v1",
            "model": "selfcheck-model",
            "enabled": true,
            "api_key": "sk-selfcheck-0001",
        }),
    )
    .await;
    let id = provider["id"].as_str().expect("id").to_string();
    let name = provider["litellm_model_name"]
        .as_str()
        .expect("litellm_model_name")
        .to_string();
    assert!(model_exists(env, &name).await);

    // Simulate something outside the service deleting the deployment.
    delete_model(env, &name).await;
    assert!(!model_exists(env, &name).await, "the model is gone");

    let state = app_state(env, pool.clone(), &env.litellm_base);
    towncompute_service::overflow::ensure_models(&state)
        .await
        .expect("self-check runs");
    assert!(
        model_exists(env, &name).await,
        "the self-check re-created {name}"
    );

    delete_provider(env.addr, &cookie, &id).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn created_key_alias_carries_the_prefix() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let _guard = PrefixGuard { env };
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let email = format!("member-{}@example.test", Uuid::new_v4());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('Member', $1, 'patron') \
         RETURNING id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .expect("insert member");

    let response = reqwest::Client::new()
        .post(format!("http://{}/admin/people/{person_id}/key", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST /admin/people/:id/key");
    assert_eq!(response.status(), 200, "create key");
    let body: Value = response.json().await.expect("key JSON");
    let alias = body["litellm_key_alias"]
        .as_str()
        .expect("litellm_key_alias")
        .to_string();
    assert!(
        alias.starts_with(&env.prefix),
        "the key alias is prefixed: {alias}"
    );

    // Remove the key this run created, by its prefixed alias only.
    assert!(alias.starts_with(&env.prefix));
    let client = LitellmClient::new(&env.litellm_base, &env.master_key);
    let _ = client.delete_key_alias(&alias).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn unreachable_gateway_guest_redeem_is_friendly() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let _guard = PrefixGuard { env };
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let invite: Value = reqwest::Client::new()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST /admin/guests")
        .json()
        .await
        .expect("invite JSON");
    let code = invite["code"].as_str().expect("invite code").to_string();

    // A second app instance whose gateway address is a closed port.
    let closed = serve(app_state(env, pool, CLOSED_BASE)).await;
    let response = reqwest::Client::new()
        .post(format!("http://{closed}/guest/redeem"))
        .json(&json!({
            "code": code,
            "name": "Guest Person",
            "email": format!("guest-{}@example.test", Uuid::new_v4()),
        }))
        .send()
        .await
        .expect("POST /guest/redeem");
    let status = response.status();
    let text = response.text().await.expect("redeem body");
    assert_eq!(status, 503, "gateway down is a 503: {text}");
    assert!(
        text.contains("not reachable"),
        "the guest sees the friendly message: {text}"
    );
    assert!(
        !text.contains("LiteLLM") && !text.contains("HTTP request failed"),
        "no raw upstream text reaches the guest: {text}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn unreachable_gateway_injector_is_friendly() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let _guard = PrefixGuard { env };
    let pool = test_pool(env).await;

    let key = generate_key(env, &["lucid-phi4-mini".to_string()]).await;
    let (_account_id, email) = seed_patron_with_key(env, &pool, &key).await;

    let closed = serve(app_state(env, pool, CLOSED_BASE)).await;
    let response = reqwest::Client::new()
        .post(format!("http://{closed}/v1/chat/completions"))
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {APP_TOKEN}"),
        )
        .header("X-TownCompute-User", &email)
        .json(&json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": "hello" }],
        }))
        .send()
        .await
        .expect("POST /v1/chat/completions");
    let status = response.status();
    let text = response.text().await.expect("injector body");
    assert_eq!(status, 503, "gateway down is a 503: {text}");
    assert!(
        text.contains("not reachable"),
        "the caller sees the friendly message: {text}"
    );
    assert!(
        !text.contains("LiteLLM") && !text.contains("error sending request"),
        "no raw upstream text reaches the caller: {text}"
    );

    delete_key(env, &key).await;
}

#[tokio::test]
#[ignore = "requires Postgres and a running LiteLLM gateway"]
async fn cleanup_leaves_real_models_alone() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let _guard = PrefixGuard { env };

    let name = format!("{}cleanup-{}", env.prefix, Uuid::new_v4());
    add_model(env, &name, "http://127.0.0.1:18000/v1").await;
    assert!(model_exists(env, &name).await);

    delete_prefixed_models(&env.litellm_base, &env.master_key, &env.prefix).await;
    assert!(
        !model_exists(env, &name).await,
        "the prefixed model is gone"
    );

    let names = model_names(env).await;
    for real in ["lucid-phi4-mini", "lucid-peer-phi4-mini", "coop-overflow"] {
        assert!(
            names.iter().any(|present| present == real),
            "the real model {real} survives cleanup; models: {names:?}"
        );
    }
    assert!(
        names
            .iter()
            .all(|present| !present.starts_with(&env.prefix)),
        "no prefixed model is left; models: {names:?}"
    );
}
