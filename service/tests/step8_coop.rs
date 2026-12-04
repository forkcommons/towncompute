//! End-to-end proof for plan step 8 (updated for R1): co-op settings, encrypted
//! key storage and request-level fallback. Fake providers stand in for the
//! local engine and the co-op; no gateway is involved.

mod common;

use std::net::SocketAddr;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const COOP_BASE: &str = "https://gateway.inference.coop/v1";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    lucid: common::FakeProvider,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static SETTINGS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, db_url) = common::fresh_database(&test_url).await;
    let lucid = common::fake_provider(common::Reply::chat_reply("from lucid")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    sqlx::query("UPDATE org_settings SET monthly_allowance_cents = 100000, mode = 'enforce', grace_days = 3 WHERE id")
        .execute(&pool)
        .await
        .expect("allow chat");
    let addr = common::serve(common::state(&pool, &lucid.url())).await;
    TestEnv {
        addr,
        db_url,
        lucid,
    }
}

async fn test_pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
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
        .expect("ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

async fn seed_member_with_key(pool: &PgPool) -> (Uuid, String) {
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) \
         VALUES ('Member', $1, 'member') RETURNING id",
    )
    .bind(format!("member-{}@example.test", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("insert member");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .expect("insert account");
    sqlx::query(
        "UPDATE people SET notice_accepted_version =              (SELECT member_notice_version FROM org_settings WHERE id),              notice_accepted_at = now() WHERE id = $1",
    )
    .bind(person_id)
    .execute(pool)
    .await
    .expect("accept notice");

    let key = format!("tc_{}", Uuid::new_v4());
    let hash: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    sqlx::query("INSERT INTO tool_api_keys (person_id, key_hash, last4) VALUES ($1, $2, $3)")
        .bind(person_id)
        .bind(hash)
        .bind(&key[key.len() - 4..])
        .execute(pool)
        .await
        .expect("insert key");
    (account_id, key)
}

async fn put_coop(addr: SocketAddr, cookie: &str, body: Value) -> (reqwest::StatusCode, Value) {
    let response = reqwest::Client::new()
        .put(format!("http://{addr}/admin/settings/coop"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("PUT /admin/settings/coop");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

async fn get_coop(addr: SocketAddr, cookie: &str) -> Value {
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

async fn inject(addr: SocketAddr, key: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(key)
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

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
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
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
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

    let crypto = common::crypto();
    let plaintext = crypto.decrypt(&ciphertext, &nonce).expect("decrypt");
    assert_eq!(String::from_utf8(plaintext).unwrap(), secret);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn test_connection_reports_ok_and_error() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let coop = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [{ "id": "deepseek-flash-green" }, { "id": "glm-flash-green" }, { "id": "glm-tee" }],
        })))
        .mount(&coop)
        .await;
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

    let ok: Value = reqwest::Client::new()
        .post(format!("http://{}/admin/settings/coop/test", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("POST test")
        .json()
        .await
        .expect("test JSON");
    assert_eq!(ok["ok"], true, "mock co-op answers: {ok}");
    assert_eq!(ok["model_count"], 3);
    assert!(!ok.to_string().contains("sk-coop-test"), "key not echoed");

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

    let failed: Value = reqwest::Client::new()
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
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn enable_and_disable_toggle_the_row() {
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

    let row: (bool, String) =
        sqlx::query_as("SELECT enabled, model FROM overflow_providers WHERE kind = 'coop'")
            .fetch_one(&pool)
            .await
            .expect("co-op row");
    assert!(row.0, "co-op row is enabled");
    assert_eq!(row.1, "glm-flash-green");

    disable_coop(env.addr, &cookie).await;
    let enabled: bool =
        sqlx::query_scalar("SELECT enabled FROM overflow_providers WHERE kind = 'coop'")
            .fetch_one(&pool)
            .await
            .expect("co-op row");
    assert!(!enabled, "co-op row is disabled");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn fallback_goes_to_coop_when_lucid_down() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    disable_coop(env.addr, &cookie).await;

    let coop = common::fake_provider(common::Reply::chat_reply("from coop")).await;
    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": coop.url(),
            "model": "deepseek-flash-green",
            "enabled": true,
            "api_key": "sk-coop-test-0001",
        }),
    )
    .await;
    assert_eq!(status, 200, "enable co-op with a mock");
    env.lucid.set_reply(common::Reply::Status(500));

    let (account_id, key) = seed_member_with_key(&pool).await;
    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hello" }] }),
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

    disable_coop(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn lucid_up_serves_lucid() {
    let _lock = SETTINGS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    disable_coop(env.addr, &cookie).await;

    let coop = common::fake_provider(common::Reply::chat_reply("from coop")).await;
    let (status, _) = put_coop(
        env.addr,
        &cookie,
        json!({
            "base_url": coop.url(),
            "model": "deepseek-flash-green",
            "enabled": true,
            "api_key": "sk-coop-test-0001",
        }),
    )
    .await;
    assert_eq!(status, 200, "enable co-op");
    env.lucid.set_reply(common::Reply::chat_reply("from lucid"));

    let (account_id, key) = seed_member_with_key(&pool).await;
    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hello" }] }),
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

    disable_coop(env.addr, &cookie).await;
}
