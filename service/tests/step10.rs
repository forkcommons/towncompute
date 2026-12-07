//! Plan step 10 (updated for R1): guest invite rules, daily metrics with energy
//! estimates, and per-person `tc_` keys.

mod common;

use std::net::SocketAddr;

use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::{create_session, create_staff};
use towncompute_service::guests::expire_due;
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

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn seed_staff_session(pool: &PgPool, addr: SocketAddr) -> (String, Uuid) {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    let staff_id = create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = client()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(response.status(), 200, "staff login");
    let cookie = response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("Set-Cookie ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string();
    (cookie, staff_id)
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

async fn create_guest(addr: SocketAddr, cookie: &str) -> (reqwest::StatusCode, Value) {
    let response = client()
        .post(format!("http://{addr}/admin/guests"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST /admin/guests");
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn one_guest_invite_per_inviter_per_30_days() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;

    let (status, body) = create_guest(env.addr, &cookie).await;
    assert_eq!(status, 200, "first invite is allowed");
    let code = body.get("code").and_then(Value::as_str).expect("code");
    assert!(code.len() >= 32, "32 bytes of entropy, URL-safe");
    let expires = body
        .get("expires_at")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .expect("expires_at");
    let days = (expires - Utc::now()).num_days();
    assert!(
        (29..=30).contains(&days),
        "unredeemed invite lasts 30 days, got {days}"
    );

    let (status, body) = create_guest(env.addr, &cookie).await;
    assert_eq!(status, 409, "second invite inside 30 days is refused");
    let message = body.get("error").and_then(Value::as_str).unwrap_or("");
    assert!(
        message.contains("one guest every 30 days"),
        "plain message, got {message:?}"
    );

    let blocked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM guest_ledger WHERE event = 'blocked' AND actor = $1",
    )
    .bind(_staff)
    .fetch_one(&pool)
    .await
    .expect("ledger count");
    assert_eq!(blocked, 1);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn redeem_creates_a_capped_guest_session_and_ledger_rows() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;

    let (status, body) = create_guest(env.addr, &cookie).await;
    assert_eq!(status, 200);
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .expect("code")
        .to_string();

    let email = format!("guest-{}@example.test", Uuid::new_v4());
    let response = client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({ "code": code, "name": "Guest Person", "email": email }))
        .send()
        .await
        .expect("POST /guest/redeem");
    assert_eq!(response.status(), 200, "redeem succeeds");
    assert!(
        response
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .is_some(),
        "redeem signs the guest in"
    );
    let body: Value = response.json().await.expect("redeem JSON");
    assert_eq!(body.get("ok"), Some(&json!(true)));
    let guest_person_id: Uuid = body
        .get("guest_person_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .expect("guest_person_id");

    let role: String = sqlx::query_scalar("SELECT role FROM people WHERE id = $1")
        .bind(guest_person_id)
        .fetch_one(&pool)
        .await
        .expect("guest person");
    assert_eq!(role, "guest");
    let kind: String = sqlx::query_scalar("SELECT a.kind FROM accounts a WHERE a.person_id = $1")
        .bind(guest_person_id)
        .fetch_one(&pool)
        .await
        .expect("guest account");
    assert_eq!(kind, "guest");

    let (redeemed_at, expires_at): (Option<DateTime<Utc>>, DateTime<Utc>) =
        sqlx::query_as("SELECT redeemed_at, expires_at FROM guests WHERE guest_person_id = $1")
            .bind(guest_person_id)
            .fetch_one(&pool)
            .await
            .expect("guest row");
    assert!(redeemed_at.is_some());
    assert!((expires_at - Utc::now()).num_days() >= 59);
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT event FROM guest_ledger WHERE guest_id = \
             (SELECT id FROM guests WHERE guest_person_id = $1) ORDER BY at",
    )
    .bind(guest_person_id)
    .fetch_all(&pool)
    .await
    .expect("ledger rows");
    assert_eq!(events, vec!["invited", "redeemed"]);

    let response = client()
        .get(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET /admin/guests");
    let rows: Value = response.json().await.expect("guests JSON");
    let row = rows
        .as_array()
        .expect("array")
        .iter()
        .find(|row| row.get("guest_email").and_then(Value::as_str) == Some(email.as_str()))
        .expect("redeemed guest listed");
    assert_eq!(row.get("status").and_then(Value::as_str), Some("active"));
    assert_eq!(row.get("cap_cents"), Some(&json!(200)));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn expiry_revokes_the_session_and_writes_a_ledger_row() {
    let env = test_env().await;
    let pool = test_pool(env).await;

    let email = format!("expired-{}@example.test", Uuid::new_v4());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('Guest', $1, 'guest') RETURNING id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .expect("guest person");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'guest', 'active') RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("guest account");
    create_session(&pool, person_id)
        .await
        .expect("guest session");

    let staff_id = create_staff(&pool, "expiry-staff@example.test", "Staff", "password123")
        .await
        .expect("staff");
    let past = Utc::now() - Duration::days(1);
    let guest_id: Uuid = sqlx::query_scalar(
        "INSERT INTO guests (invited_by, code_hash, expires_at, redeemed_at, guest_person_id, account_id) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(staff_id)
    .bind(format!("hash-{}", Uuid::new_v4()))
    .bind(past)
    .bind(past)
    .bind(person_id)
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("guest row");

    let state = common::state(&pool, &env.lucid.url());
    let count = expire_due(&state, Utc::now()).await.expect("expiry sweep");
    assert!(count >= 1, "the due guest is expired");

    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("sessions");
    assert_eq!(sessions, 0, "guest sessions are revoked");
    let expired_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT expired_at FROM guests WHERE id = $1")
            .bind(guest_id)
            .fetch_one(&pool)
            .await
            .expect("guest row");
    assert!(expired_at.is_some(), "guest is marked expired");
    let ledger: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM guest_ledger WHERE guest_id = $1 AND event = 'expired'",
    )
    .bind(guest_id)
    .fetch_one(&pool)
    .await
    .expect("ledger");
    assert_eq!(ledger, 1);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn metrics_run_writes_a_row_with_an_energy_estimate() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;
    let (_person, account_id) = seed_member(&pool).await;

    for (id, tokens_in, tokens_out, spend, served) in [
        ("req-a", 100, 1000, 1.5, "lucid"),
        ("req-b", 50, 500, 0.5, "Backup"),
    ] {
        sqlx::query(
            "INSERT INTO usage_receipts \
             (account_id, request_id, model, tokens_in, tokens_out, spend_cents, \
              served_by, created_at) \
             VALUES ($1, $2, 'phi4-mini:latest', $3, $4, $5, $6, '2020-01-02T12:00:00+00')",
        )
        .bind(account_id)
        .bind(format!("{id}-{}", Uuid::new_v4()))
        .bind(tokens_in)
        .bind(tokens_out)
        .bind(spend)
        .bind(served)
        .execute(&pool)
        .await
        .expect("usage row");
    }

    let response = client()
        .post(format!(
            "http://{}/admin/metrics/run?day=2020-01-02",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("POST /admin/metrics/run");
    assert_eq!(response.status(), 200);
    let row: Value = response.json().await.expect("metrics JSON");
    assert_eq!(row.get("requests"), Some(&json!(2)));
    assert_eq!(row.get("tokens_in"), Some(&json!(150)));
    assert_eq!(row.get("tokens_out"), Some(&json!(1500)));
    assert_eq!(row.get("tokens"), Some(&json!(1650)));
    assert_eq!(row.get("peer_routed"), Some(&json!(1)));
    let spend = row
        .get("spend_cents")
        .and_then(Value::as_f64)
        .expect("spend");
    assert!((spend - 2.0).abs() < 1e-6, "spend {spend}");
    let energy = row
        .get("energy_wh_est")
        .and_then(Value::as_f64)
        .expect("energy");
    assert!((energy - 0.7875).abs() < 1e-6, "energy {energy}");

    let stored: (i64, f64) = sqlx::query_as(
        "SELECT requests, energy_wh_est::float8 FROM daily_metrics WHERE day = '2020-01-02'",
    )
    .fetch_one(&pool)
    .await
    .expect("daily row");
    assert_eq!(stored.0, 2);
    assert!((stored.1 - 0.7875).abs() < 1e-6);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn tool_api_key_authenticates_the_injector() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;
    let (person_id, account_id) = seed_member(&pool).await;

    let response = client()
        .post(format!(
            "http://{}/admin/people/{person_id}/tool-key",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("POST tool-key");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("tool key JSON");
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .expect("key")
        .to_string();
    assert!(key.starts_with("tc_"), "tool keys start with tc_");
    assert_eq!(
        body.get("last4").and_then(Value::as_str),
        Some(&key[key.len() - 4..])
    );

    let people: Value = client()
        .get(format!("http://{}/admin/people", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET people")
        .json()
        .await
        .expect("people JSON");
    let row = people
        .as_array()
        .expect("array")
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(person_id.to_string().as_str()))
        .expect("person row");
    assert_eq!(row.get("has_tool_key"), Some(&json!(true)));
    assert!(
        !people.to_string().contains(&key),
        "tool key is never returned"
    );

    env.lucid.set_reply(common::Reply::Json {
        status: 200,
        body: json!({
            "id": "chatcmpl-step10",
            "model": "phi4-mini:latest",
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": "hi" } }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 7 }
        }),
        headers: vec![],
    });

    let response = client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&key)
        .json(&json!({
            "model": "phi4-mini:latest",
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .send()
        .await
        .expect("POST /v1/chat/completions");
    assert_eq!(response.status(), 200, "tool key chat succeeds");

    let receipt: (i32, i32, Option<String>) = sqlx::query_as(
        "SELECT tokens_in, tokens_out, served_by FROM usage_receipts \
         WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(receipt.0, 12);
    assert_eq!(receipt.1, 7);
    assert_eq!(receipt.2.as_deref(), Some("lucid"));

    let response = client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth("tc_not_a_real_key")
        .json(&json!({ "model": "x", "messages": [] }))
        .send()
        .await
        .expect("bad tool key");
    assert_eq!(response.status(), 401);
}
