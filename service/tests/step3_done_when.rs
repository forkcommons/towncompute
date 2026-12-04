//! End-to-end proof for plan step 3 (updated for the R1 router).
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env). A fake provider stands in
//! for the local engine; no gateway is involved.

mod common;

use serde_json::{json, Value};
use sqlx::Row;
use towncompute_service::auth::create_staff;

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn step3_done_when() {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;

    // The core tables exist.
    let rows = sqlx::query(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&pool)
    .await
    .expect("list tables");
    let tables: Vec<String> = rows
        .iter()
        .map(|r| r.get::<String, _>("table_name"))
        .collect();
    for expected in [
        "people",
        "accounts",
        "usage_receipts",
        "daily_metrics",
        "prices",
        "member_credentials",
        "member_invites",
        "router_events",
    ] {
        assert!(
            tables.iter().any(|t| t == expected),
            "missing table {expected}; got {tables:?}"
        );
    }

    let lucid = common::fake_provider(common::Reply::chat_reply("hello from the engine")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    let app_state = common::state(&pool, &lucid.url());
    let addr = common::serve(app_state).await;

    // A staff person with a password and an account.
    let staff_email = "step3@example.test";
    let staff_password = "step3 test password";
    let person_id = create_staff(&pool, staff_email, "Step Three Tester", staff_password)
        .await
        .expect("create staff");
    sqlx::query("INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'staff', 'active')")
        .bind(person_id)
        .execute(&pool)
        .await
        .expect("insert account");

    let http = reqwest::Client::new();
    let login = http
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": staff_email, "password": staff_password }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(login.status(), 200, "staff sign-in should succeed");
    let session_cookie = login
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("login Set-Cookie")
        .to_str()
        .expect("cookie is ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string();

    // The service's own per-person key.
    let key_response = http
        .post(format!("http://{addr}/admin/people/{person_id}/key"))
        .header(reqwest::header::COOKIE, &session_cookie)
        .send()
        .await
        .expect("POST /admin/people/:id/key");
    assert_eq!(key_response.status(), 200, "create key");
    let key: String = key_response.json::<Value>().await.expect("key JSON")["key"]
        .as_str()
        .expect("key")
        .to_string();
    assert!(key.starts_with("tc_"));

    // A chat through the router with that key.
    let chat = http
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(&key)
        .json(&json!({
            "model": "phi4-mini:latest",
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .send()
        .await
        .expect("POST /v1/chat/completions");
    assert_eq!(chat.status(), 200, "chat via the fake provider");
    let body: Value = chat.json().await.expect("chat JSON");
    assert_eq!(
        body["choices"][0]["message"]["content"],
        "hello from the engine"
    );

    let usage: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM usage_receipts WHERE served_by = 'lucid' AND tokens_out = 5",
    )
    .fetch_one(&pool)
    .await
    .expect("usage count");
    assert_eq!(usage, 1, "one usage row recorded");
}
