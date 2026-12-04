//! Hardening (updated for R1): upstream failures never show raw text to the
//! caller and guest redemption does not depend on any provider.

mod common;

use std::net::SocketAddr;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    lucid: common::FakeProvider,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let lucid = common::fake_provider(common::Reply::chat_reply("hi")).await;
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
    assert_eq!(response.status(), 200);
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

async fn seed_member_with_key(pool: &PgPool) -> String {
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) \
         VALUES ('Member', $1, 'member') RETURNING id",
    )
    .bind(format!("member-{}@example.test", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("insert member");
    sqlx::query("INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active')")
        .bind(person_id)
        .execute(pool)
        .await
        .expect("insert account");
    // This fixture tests upstream failures, not the notice; accept it first.
    sqlx::query(
        "UPDATE people SET notice_accepted_version = \
             (SELECT member_notice_version FROM org_settings WHERE id), \
             notice_accepted_at = now() WHERE id = $1",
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
    key
}

async fn set_lucid(pool: &PgPool, url: &str) {
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(url)
        .execute(pool)
        .await
        .expect("set lucid url");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn unreachable_provider_is_friendly() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    set_lucid(&pool, &common::closed_provider_url()).await;
    let key = seed_member_with_key(&pool).await;

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&key)
        .json(&json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hi" }] }))
        .send()
        .await
        .expect("chat");
    let status = response.status();
    let text = response.text().await.expect("body");
    assert_eq!(status, 503, "unreachable is a 503: {text}");
    assert!(text.contains("not reachable"), "friendly message: {text}");
    assert!(
        !text.contains("error sending request") && !text.contains("connect"),
        "no raw upstream text: {text}"
    );

    set_lucid(&pool, &env.lucid.url()).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn upstream_client_error_is_friendly_with_reference() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    set_lucid(&pool, &env.lucid.url()).await;
    env.lucid.set_reply(common::Reply::Json {
        status: 400,
        body: json!({ "error": "unknown field secret-internal-detail" }),
        headers: vec![],
    });
    let key = seed_member_with_key(&pool).await;

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&key)
        .json(&json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hi" }] }))
        .send()
        .await
        .expect("chat");
    let status = response.status();
    let text = response.text().await.expect("body");
    assert_eq!(status, 502, "upstream client error is a 502: {text}");
    assert!(text.contains("Reference"), "a reference is given: {text}");
    assert!(
        !text.contains("secret-internal-detail"),
        "raw upstream text is hidden: {text}"
    );

    env.lucid.set_reply(common::Reply::chat_reply("hi"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn guest_redeem_needs_no_provider() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    // The provider is down; redemption must not care.
    set_lucid(&pool, &common::closed_provider_url()).await;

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
    let code = invite["code"].as_str().expect("code").to_string();

    let response = reqwest::Client::new()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({
            "code": code,
            "name": "Guest Person",
            "email": format!("guest-{}@example.test", Uuid::new_v4()),
        }))
        .send()
        .await
        .expect("POST /guest/redeem");
    assert_eq!(response.status(), 200, "redeem does not need a provider");

    set_lucid(&pool, &env.lucid.url()).await;
}
