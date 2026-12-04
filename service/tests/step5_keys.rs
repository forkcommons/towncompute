//! End-to-end proof for plan step 5 (updated for R1): the service's own
//! per-person `tc_` keys authenticate the chat path. A fake provider stands in
//! for the local engine.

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
    let lucid = common::fake_provider(common::Reply::chat_reply("hello")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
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

async fn seed_member(pool: &PgPool) -> (Uuid, Uuid) {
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

    (person_id, account_id)
}

async fn issue_key(addr: SocketAddr, staff: &str, person_id: Uuid) -> String {
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/admin/people/{person_id}/tool-key"))
        .header(reqwest::header::COOKIE, staff)
        .send()
        .await
        .expect("POST tool-key");
    assert_eq!(response.status(), 200, "issue tool key");
    response.json::<Value>().await.expect("key JSON")["key"]
        .as_str()
        .expect("key")
        .to_string()
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn issue_key_stores_only_a_hash() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff = seed_staff_session(&pool, env.addr).await;
    let (person_id, _account) = seed_member(&pool).await;

    let key = issue_key(env.addr, &staff, person_id).await;
    assert!(key.starts_with("tc_"));

    let stored: (String, String) =
        sqlx::query_as("SELECT key_hash, last4 FROM tool_api_keys WHERE person_id = $1")
            .bind(person_id)
            .fetch_one(&pool)
            .await
            .expect("stored key");
    let expected: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(stored.0, expected, "only the SHA-256 hash is stored");
    assert!(!stored.0.contains(&key), "plaintext key is not stored");
    assert_eq!(stored.1, &key[key.len() - 4..]);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_uses_the_person_key_or_a_session() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff = seed_staff_session(&pool, env.addr).await;
    let (person_id, _account) = seed_member(&pool).await;
    let key = issue_key(env.addr, &staff, person_id).await;

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&key)
        .json(&json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }))
        .send()
        .await
        .expect("chat with key");
    assert_eq!(response.status(), 200, "chat with a tc_ key");

    let bad = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth("tc_not_a_real_key")
        .json(&json!({ "model": "phi4-mini:latest", "messages": [] }))
        .send()
        .await
        .expect("chat with bad key");
    assert_eq!(bad.status(), 401, "unknown key refused");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_refuses_missing_auth() {
    let env = test_env().await;
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .json(&json!({ "model": "phi4-mini:latest", "messages": [] }))
        .send()
        .await
        .expect("chat without auth");
    assert_eq!(response.status(), 401);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_refuses_the_old_shared_app_token() {
    let env = test_env().await;
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth("test-app-token")
        .json(&json!({ "model": "phi4-mini:latest", "messages": [] }))
        .send()
        .await
        .expect("chat with app token");
    assert_eq!(response.status(), 401);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_streams() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff = seed_staff_session(&pool, env.addr).await;
    let (person_id, account_id) = seed_member(&pool).await;
    let key = issue_key(env.addr, &staff, person_id).await;
    env.lucid
        .set_reply(common::Reply::chat_stream(&["Hel", "lo"]));

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&key)
        .json(&json!({
            "model": "phi4-mini:latest",
            "messages": [{"role":"user","content":"hi"}],
            "stream": true
        }))
        .send()
        .await
        .expect("stream chat");
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream")
    );
    let body = response.text().await.expect("stream body");
    assert!(body.contains("Hel"));
    assert!(body.contains("lo"));

    let tokens: (i32, i32) = sqlx::query_as(
        "SELECT tokens_in, tokens_out FROM usage_receipts WHERE account_id = $1 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(tokens, (7, 3));
}
