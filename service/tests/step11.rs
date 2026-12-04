//! Plan step 11 (updated for R1): local-only mode. The router never falls back
//! to a backup provider and marks every request for the local engine.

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
    backup: common::FakeProvider,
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
    let lucid = common::fake_provider(common::Reply::chat_reply("from lucid")).await;
    let backup = common::fake_provider(common::Reply::chat_reply("from backup")).await;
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
        backup,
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

async fn set_local_only(addr: SocketAddr, cookie: &str, on: bool) -> reqwest::StatusCode {
    reqwest::Client::new()
        .put(format!("http://{addr}/admin/org-settings"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({
            "monthly_allowance_cents": 100000,
            "mode": "enforce",
            "reminder_at_pct": 80,
            "grace_days": 3,
            "local_only": on,
        }))
        .send()
        .await
        .expect("PUT org-settings")
        .status()
}

async fn insert_enabled_provider(pool: &PgPool, label: &str, base_url: &str, model: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO overflow_providers \
         (kind, label, base_url, model, enabled, priority, model_name) \
         VALUES ('openai_compatible', $1, $2, $3, true, 1, $4) RETURNING id",
    )
    .bind(label)
    .bind(base_url)
    .bind(model)
    .bind(format!("p-{}", &Uuid::new_v4().simple().to_string()[..8]))
    .fetch_one(pool)
    .await
    .expect("insert provider")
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

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_adds_header_and_skips_fallbacks() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    insert_enabled_provider(&pool, "Backup", &env.backup.url(), "backup-model").await;
    assert_eq!(set_local_only(env.addr, &cookie, true).await, 200);

    env.lucid.set_reply(common::Reply::Status(500));
    env.backup.clear();
    let (_account, key) = seed_member_with_key(&pool).await;
    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hi" }] }),
    )
    .await;
    assert_eq!(response.status(), 503, "local-only never falls back");
    assert_eq!(env.backup.chat_count(), 0, "backup not called");
    let sent = env.lucid.last().expect("lucid request");
    assert_eq!(
        sent.headers
            .get("x-lucid-local-only")
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );

    sqlx::query("DELETE FROM overflow_providers")
        .execute(&pool)
        .await
        .expect("clear providers");
    set_local_only(env.addr, &cookie, false).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_refuses_a_backup_model_without_forwarding() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    insert_enabled_provider(&pool, "Backup", &env.backup.url(), "backup-model").await;
    assert_eq!(set_local_only(env.addr, &cookie, true).await, 200);
    env.lucid.clear();
    env.backup.clear();

    let (_account, key) = seed_member_with_key(&pool).await;
    let response = inject(
        env.addr,
        &key,
        json!({ "model": "backup-model", "messages": [{ "role": "user", "content": "hi" }] }),
    )
    .await;
    assert_eq!(response.status(), 403, "backup model refused in local-only");
    assert_eq!(
        env.lucid.chat_count(),
        0,
        "nothing forwarded locally either"
    );
    assert_eq!(env.backup.chat_count(), 0);

    sqlx::query("DELETE FROM overflow_providers")
        .execute(&pool)
        .await
        .expect("clear providers");
    set_local_only(env.addr, &cookie, false).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_still_serves_the_local_model() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    assert_eq!(set_local_only(env.addr, &cookie, true).await, 200);
    env.lucid
        .set_reply(common::Reply::chat_reply("local answer"));
    env.lucid.clear();

    let (account_id, key) = seed_member_with_key(&pool).await;
    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hi" }] }),
    )
    .await;
    assert_eq!(response.status(), 200, "local answer in local-only");
    let body: Value = response.json().await.expect("reply");
    assert_eq!(body["choices"][0]["message"]["content"], "local answer");
    let served: Option<String> = sqlx::query_scalar(
        "SELECT served_by FROM usage_receipts WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(served.as_deref(), Some("lucid"));

    set_local_only(env.addr, &cookie, false).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn forced_local_only_cannot_be_turned_off() {
    let _lock = LOCK.lock().await;
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let lucid = common::fake_provider(common::Reply::chat_reply("local")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("lucid url");
    let mut app_state = common::state(&pool, &lucid.url());
    app_state.local_only_forced = true;
    let addr = common::serve(app_state).await;

    let email = format!("staff-{}@example.test", Uuid::new_v4());
    create_staff(&pool, &email, "Staff", "correct horse battery")
        .await
        .expect("staff");
    let login = reqwest::Client::new()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": "correct horse battery" }))
        .send()
        .await
        .expect("login");
    let cookie = login
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("pair")
        .to_string();

    let status = set_local_only(addr, &cookie, false).await;
    assert_eq!(status, 400, "forced local-only cannot be switched off");
}
