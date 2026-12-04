//! End-to-end proof for plan step 7 (updated for R1): every chat request saves a
//! `usage_receipts` row with the four LUCID receipt values. A fake provider
//! stands in for the local engine.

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

/// A member with a `tc_` key. Returns `(account_id, plaintext_key)`.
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

async fn inject(addr: SocketAddr, key: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .expect("POST /v1/chat/completions")
}

type ReceiptRow = (
    String,
    String,
    i32,
    i32,
    f64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn latest_receipt(pool: &PgPool, account_id: Uuid) -> Option<ReceiptRow> {
    sqlx::query_as(
        "SELECT request_id, model, tokens_in, tokens_out, spend_cents::float8, \
         x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt \
         FROM usage_receipts WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .expect("read receipt")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn receipt_row_saved_with_four_headers() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, key) = seed_member_with_key(&pool).await;
    sqlx::query(
        "INSERT INTO prices (provider_kind, model, input_per_1k, output_per_1k) \
         VALUES ('lucid', 'phi4-mini:latest', 10, 10) \
         ON CONFLICT (provider_kind, model) DO UPDATE SET input_per_1k = 10, output_per_1k = 10",
    )
    .execute(&pool)
    .await
    .expect("price");
    env.lucid.set_reply(common::Reply::Json {
        status: 200,
        body: json!({
            "id": "peer-answer",
            "model": "phi4-mini:latest",
            "usage": { "prompt_tokens": 17, "completion_tokens": 9 },
            "choices": [{ "message": { "role": "assistant", "content": "hi" } }]
        }),
        headers: vec![
            ("x-lucid-routed-via".into(), "peer".into()),
            ("x-lucid-trust-label".into(), "verified-peer".into()),
            ("x-lucid-receipt-verified".into(), "true".into()),
            ("x-phase-receipt".into(), "receipt-abc123".into()),
        ],
    });

    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hello" }] }),
    )
    .await;
    assert_eq!(response.status(), 200, "request succeeded");

    let row = latest_receipt(&pool, account_id)
        .await
        .expect("receipt row saved");
    assert_eq!(row.1, "phi4-mini:latest");
    assert_eq!(row.2, 17, "tokens_in");
    assert_eq!(row.3, 9, "tokens_out");
    assert!((row.4 - 0.26).abs() < 1e-9, "priced spend: {}", row.4);
    assert_eq!(row.5.as_deref(), Some("peer"));
    assert_eq!(row.6.as_deref(), Some("verified-peer"));
    assert_eq!(row.7.as_deref(), Some("true"));
    assert_eq!(row.8.as_deref(), Some("receipt-abc123"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn receipt_row_saved_for_stream() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, key) = seed_member_with_key(&pool).await;
    env.lucid
        .set_reply(common::Reply::chat_stream(&["Hel", "lo"]));

    let response = inject(
        env.addr,
        &key,
        json!({
            "model": "phi4-mini:latest",
            "stream": true,
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("stream body");
    assert_eq!(status, 200, "stream request: {text}");
    assert!(text.contains("[DONE]"), "stream completes: {text}");
    assert!(
        !text.contains("prompt_tokens"),
        "the injected usage chunk is dropped for a caller that did not ask: {text}"
    );

    let sent = env.lucid.last().expect("forwarded request");
    assert_eq!(
        sent.body["stream_options"]["include_usage"], true,
        "service injects stream_options.include_usage"
    );

    let row = latest_receipt(&pool, account_id)
        .await
        .expect("stream receipt row saved");
    assert_eq!(row.2, 7, "tokens_in from final usage chunk");
    assert_eq!(row.3, 3, "tokens_out from final usage chunk");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn header_names_are_case_insensitive() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, key) = seed_member_with_key(&pool).await;
    env.lucid.set_reply(common::Reply::Json {
        status: 200,
        body: json!({ "id": "x", "model": "phi4-mini:latest" }),
        headers: vec![
            ("X-LUCID-Routed-Via".into(), "peer".into()),
            ("X-LUCID-Trust-Label".into(), "mixed-case".into()),
        ],
    });

    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hello" }] }),
    )
    .await;
    assert_eq!(response.status(), 200);

    let row = latest_receipt(&pool, account_id)
        .await
        .expect("receipt row");
    assert_eq!(row.5.as_deref(), Some("peer"));
    assert_eq!(row.6.as_deref(), Some("mixed-case"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn missing_headers_saved_as_null() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, key) = seed_member_with_key(&pool).await;
    env.lucid.set_reply(common::Reply::Json {
        status: 200,
        body: json!({
            "id": "x",
            "model": "phi4-mini:latest",
            "usage": { "prompt_tokens": 3, "completion_tokens": 4 }
        }),
        headers: vec![],
    });

    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hello" }] }),
    )
    .await;
    assert_eq!(response.status(), 200);

    let row = latest_receipt(&pool, account_id)
        .await
        .expect("row still saved without LUCID headers");
    assert_eq!(row.2, 3);
    assert_eq!(row.3, 4);
    assert!(row.5.is_none(), "x_lucid_routed_via is null");
    assert!(row.6.is_none(), "x_lucid_trust_label is null");
    assert!(row.7.is_none(), "x_lucid_receipt_verified is null");
    assert!(row.8.is_none(), "x_phase_receipt is null");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn row_write_failure_does_not_fail_request() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, key) = seed_member_with_key(&pool).await;
    env.lucid.set_reply(common::Reply::Json {
        status: 200,
        body: json!({
            "id": "x",
            "model": "phi4-mini:latest",
            // Overflows the `int` column, so the INSERT fails.
            "usage": { "prompt_tokens": 3_000_000_000_i64, "completion_tokens": 1 },
            "choices": [{ "message": { "role": "assistant", "content": "still fine" } }]
        }),
        headers: vec![],
    });

    let response = inject(
        env.addr,
        &key,
        json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hello" }] }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("reply body");
    assert_eq!(
        status, 200,
        "a receipt write failure does not fail the user: {text}"
    );
    assert!(
        text.contains("still fine"),
        "user still gets the reply: {text}"
    );

    let row = latest_receipt(&pool, account_id).await;
    assert!(row.is_none(), "the failed insert left no row");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_usage_lists_rows() {
    let _lock = LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff_cookie = seed_staff_session(&pool, env.addr).await;
    let (account_id, _key) = seed_member_with_key(&pool).await;
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());

    sqlx::query(
        "INSERT INTO usage_receipts \
         (account_id, request_id, model, tokens_in, tokens_out, spend_cents, \
          x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt) \
         VALUES ($1, $2, 'phi4-mini:latest', 2, 5, 0.5, 'peer', 'label', 'true', 'phase-r')",
    )
    .bind(account_id)
    .bind(&request_id)
    .execute(&pool)
    .await
    .expect("insert receipt");

    let response = reqwest::Client::new()
        .get(format!(
            "http://{}/admin/usage?account_id={account_id}&limit=10",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .send()
        .await
        .expect("GET /admin/usage");
    assert_eq!(response.status(), 200, "staff can list usage");
    let rows: Value = response.json().await.expect("usage JSON");
    let rows = rows.as_array().expect("usage is a JSON array");
    let row = rows
        .iter()
        .find(|row| row["request_id"] == request_id.as_str())
        .expect("the inserted receipt is listed");
    assert_eq!(row["x_lucid_routed_via"], "peer");
    assert_eq!(row["x_lucid_receipt_verified"], "true");
    assert_eq!(row["x_phase_receipt"], "phase-r");

    let anonymous = reqwest::get(format!(
        "http://{}/admin/usage?account_id={account_id}",
        env.addr
    ))
    .await
    .expect("anonymous GET");
    assert_eq!(anonymous.status(), 401, "staff session required");
}
