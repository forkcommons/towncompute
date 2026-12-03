//! Plan step 9: dashboard admin reads.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --test step9_admin_reads -- --include-ignored
//! Requires Postgres at TEST_DATABASE_URL (see .env).

use std::net::SocketAddr;
use std::sync::OnceLock;

use chrono::{Datelike, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::allowance::period_start_for;
use towncompute_service::auth::create_staff;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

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

    // No LiteLLM is needed for these read routes.
    let state = AppState {
        pool,
        litellm: LitellmClient::new("http://127.0.0.1:1", "unused"),
        crypto: Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key"),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: "http://127.0.0.1:1".into(),
        app_token: "test-app-token".into(),
        local_only_forced: false,
        litellm_prefix: String::new(),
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
    }
}

async fn test_pool(env: &TestEnv) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
}

/// Create a staff user, sign in, and return `(cookie, staff_person_id)`.
async fn seed_staff_session(pool: &PgPool, addr: SocketAddr) -> (String, Uuid) {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    let staff_id = create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = reqwest::Client::new()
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

/// A patron with an active, already-encrypted key. Returns
/// `(person_id, account_id, email, plaintext_key)`.
async fn seed_patron_with_key(pool: &PgPool) -> (Uuid, Uuid, String, String) {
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

    let key = format!("sk-{}", Uuid::new_v4());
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

    (person_id, account_id, email, key)
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn get_json(addr: SocketAddr, cookie: &str, path: &str) -> (reqwest::StatusCode, Value) {
    let response = client()
        .get(format!("http://{addr}{path}"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET request");
    let status = response.status();
    let body = response.json().await.expect("JSON body");
    (status, body)
}

fn find_row<'a>(rows: &'a Value, id: &Uuid) -> &'a Value {
    rows.as_array()
        .expect("array")
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(&id.to_string()))
        .unwrap_or_else(|| panic!("row for {id} not found"))
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_reads_require_a_staff_session() {
    let env = test_env().await;
    for path in ["/admin/people", "/admin/allowance", "/admin/guests"] {
        let response = client()
            .get(format!("http://{}{path}", env.addr))
            .send()
            .await
            .expect("GET without session");
        assert_eq!(response.status(), 401, "{path} requires a staff session");
    }
    let response = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .json(&json!({}))
        .send()
        .await
        .expect("POST without session");
    assert_eq!(response.status(), 401, "guest creation requires a session");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn people_listing_reports_key_status_without_key_material() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;
    let (person_id, account_id, _email, key) = seed_patron_with_key(&pool).await;

    let (status, body) = get_json(env.addr, &cookie, "/admin/people").await;
    assert_eq!(status, 200);
    let row = find_row(&body, &person_id);
    assert_eq!(
        row.get("account_id").and_then(Value::as_str),
        Some(account_id.to_string().as_str())
    );
    assert_eq!(row.get("has_active_key"), Some(&json!(true)));
    assert!(
        row.get("key_created_at").and_then(Value::as_str).is_some(),
        "key created_at is reported"
    );
    assert_eq!(row.get("role").and_then(Value::as_str), Some("patron"));

    let text = body.to_string();
    assert!(!text.contains(&key), "the key is never returned");
    assert!(!text.contains("ciphertext"), "ciphertext is never returned");
    assert!(!text.contains("nonce"), "nonce is never returned");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn allowance_listing_reports_period_spend_and_state() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;
    let (_person_id, account_id, _email, _key) = seed_patron_with_key(&pool).await;

    let now = Utc::now();
    let created_at: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT created_at FROM accounts WHERE id = $1")
            .bind(account_id)
            .fetch_one(&pool)
            .await
            .expect("account created_at");
    let period_start = period_start_for(created_at.date_naive().day(), now.fixed_offset());

    sqlx::query(
        "INSERT INTO allowance_log (account_id, period_start, amount_cents, reason) \
         VALUES ($1, $2, 1000, 'monthly')",
    )
    .bind(account_id)
    .bind(period_start)
    .execute(&pool)
    .await
    .expect("allowance_log");
    sqlx::query(
        "INSERT INTO credit_ledger (account_id, delta_cents, reason) VALUES ($1, 250, 'topup')",
    )
    .bind(account_id)
    .execute(&pool)
    .await
    .expect("credit_ledger");
    for (id, cents) in [("admin-reads-1", 30.0), ("admin-reads-2", 20.0)] {
        sqlx::query(
            "INSERT INTO usage_receipts \
             (account_id, litellm_request_id, model, tokens_in, tokens_out, spend_cents) \
             VALUES ($1, $2, 'lucid-phi4-mini', 10, 5, $3)",
        )
        .bind(account_id)
        .bind(id)
        .bind(cents)
        .execute(&pool)
        .await
        .expect("usage_receipts");
    }

    let (status, body) = get_json(env.addr, &cookie, "/admin/allowance").await;
    assert_eq!(status, 200);
    let row = body
        .as_array()
        .expect("array")
        .iter()
        .find(|row| row.get("account_id").and_then(Value::as_str) == Some(&account_id.to_string()))
        .unwrap_or_else(|| panic!("allowance row for {account_id} not found"));

    assert_eq!(
        row.get("period_start").and_then(Value::as_str),
        Some(period_start.to_string().as_str())
    );
    assert!(row.get("period_end").and_then(Value::as_str).is_some());
    assert_eq!(
        row.get("allowance_cents").and_then(Value::as_i64),
        Some(1000)
    );
    assert_eq!(row.get("topup_cents").and_then(Value::as_i64), Some(250));
    let spend = row
        .get("spend_cents")
        .and_then(Value::as_f64)
        .expect("spend_cents");
    assert!((spend - 50.0).abs() < 1e-9, "spend sums receipts: {spend}");
    assert_eq!(row.get("balance_cents").and_then(Value::as_i64), Some(1200));
    assert_eq!(row.get("state").and_then(Value::as_str), Some("ok"));
    let mode = row.get("mode").and_then(Value::as_str).expect("mode");
    assert!(mode == "report_only" || mode == "enforce", "mode: {mode}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn guest_invite_code_is_shown_once_and_only_the_hash_is_stored() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, staff_id) = seed_staff_session(&pool, env.addr).await;

    let response = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST /admin/guests");
    assert_eq!(response.status(), 200);
    let created: Value = response.json().await.expect("JSON body");
    let code = created
        .get("code")
        .and_then(Value::as_str)
        .expect("plaintext code returned once")
        .to_string();
    let guest_id = created.get("id").and_then(Value::as_str).expect("id");
    assert_eq!(
        created.get("invited_by").and_then(Value::as_str),
        Some(staff_id.to_string().as_str())
    );
    assert!(!code.is_empty());

    let expected_hash: String = Sha256::digest(code.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let stored: String = sqlx::query_scalar("SELECT code_hash FROM guests WHERE id = $1::uuid")
        .bind(guest_id)
        .fetch_one(&pool)
        .await
        .expect("stored guest");
    assert_eq!(stored, expected_hash, "only the hash is stored");
    assert_ne!(stored, code, "the plaintext code is not stored");

    let (status, body) = get_json(env.addr, &cookie, "/admin/guests").await;
    assert_eq!(status, 200);
    let text = body.to_string();
    assert!(!text.contains(&code), "the list never reveals the code");
    let row = body
        .as_array()
        .expect("array")
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(guest_id))
        .expect("guest row");
    assert_eq!(
        row.get("code_prefix").and_then(Value::as_str),
        Some(&stored[..12])
    );
    assert!(row.get("expires_at").and_then(Value::as_str).is_some());
    assert!(row.get("redeemed_at").map(Value::is_null).unwrap_or(false));
}
