//! End-to-end proof for plan step 3.
//!
//! Ignored by default so plain `cargo test` (and CI without LiteLLM) skips it.
//! Run with: cargo test --test step3_done_when -- --ignored
//! Requires the gateway stack (Postgres + LiteLLM) from start-gateway.ps1.

use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, Row};
use tokio::net::TcpListener;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing env var {name} (load .env first)"))
}

/// Swap the database name at the end of a Postgres URL.
fn with_database(url: &str, database: &str) -> String {
    let base = url.rsplit_once('/').expect("URL has a /database").0;
    format!("{base}/{database}")
}

#[tokio::test]
#[ignore = "requires the TownCompute gateway (Postgres + LiteLLM) running"]
async fn step3_done_when() {
    dotenvy::dotenv().ok();
    let test_url = env("TEST_DATABASE_URL");

    // Clean database: drop and recreate towncompute_test from the `postgres` db.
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

    // Run the service's migrations on the clean database.
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&test_url)
        .await
        .expect("connect to towncompute_test");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations run");

    // All 8 tables exist.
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
        "encrypted_keys",
        "allowance_log",
        "credit_ledger",
        "guests",
        "usage_receipts",
        "daily_metrics",
    ] {
        assert!(
            tables.iter().any(|t| t == expected),
            "missing table {expected}; got {tables:?}"
        );
    }

    // A staff person (with a password) and an account to own the key.
    let staff_email = "step3@example.test";
    let staff_password = "step3 test password";
    let person_id = towncompute_service::auth::create_staff(
        &pool,
        staff_email,
        "Step Three Tester",
        staff_password,
    )
    .await
    .expect("create staff");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) \
         VALUES ($1, 'staff', 'active') RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("insert account");

    // Start the service on an ephemeral loopback port.
    let crypto = Crypto::from_base64(&env("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key");
    let state = AppState {
        pool: pool.clone(),
        litellm: LitellmClient::new(
            std::env::var("LITELLM_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:4100".into()),
            env("LITELLM_MASTER_KEY"),
        ),
        crypto: crypto.clone(),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: std::env::var("LITELLM_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:4100".into()),
        app_token: "test-app-token".into(),
        local_only_forced: false,
        litellm_prefix: String::new(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, build_app(state)).await.unwrap();
    });

    // Sign in as staff; /admin routes now require a session.
    let http = reqwest::Client::new();
    let login = http
        .post(format!("http://{addr}/auth/login"))
        .json(&serde_json::json!({
            "email": staff_email,
            "password": staff_password
        }))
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

    // Create a key with a 5.00 budget through the service.
    let response = http
        .post(format!("http://{addr}/admin/accounts/{account_id}/key"))
        .header(reqwest::header::COOKIE, session_cookie)
        .json(&serde_json::json!({
            "max_budget": 5.00,
            "models": ["lucid-phi4-mini"]
        }))
        .send()
        .await
        .expect("POST /admin/accounts/:id/key");
    let status = response.status();
    let body: serde_json::Value = response.json().await.expect("key response JSON");
    assert_eq!(status, 200, "create key failed: {body}");
    assert_eq!(body["max_budget"].as_f64(), Some(5.0));

    // One encrypted row, and the ciphertext does not contain the plaintext key.
    let row = sqlx::query(
        "SELECT litellm_key_alias, ciphertext, nonce FROM encrypted_keys WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_all(&pool)
    .await
    .expect("read encrypted_keys");
    assert_eq!(row.len(), 1, "expected exactly one encrypted key row");
    let ciphertext: Vec<u8> = row[0].get("ciphertext");
    let nonce: Vec<u8> = row[0].get("nonce");
    let alias: String = row[0].get("litellm_key_alias");
    let plaintext = crypto.decrypt(&ciphertext, &nonce).expect("decrypt key");
    let plaintext = String::from_utf8(plaintext).expect("key is UTF-8");
    assert!(!plaintext.is_empty(), "decrypted key is empty");
    assert!(
        !contains_subslice(&ciphertext, plaintext.as_bytes()),
        "ciphertext contains the plaintext key"
    );
    assert_eq!(nonce.len(), 12, "AES-GCM nonce should be 12 bytes");

    // LiteLLM itself reports max_budget == 5.0 for the created key.
    let info_response = http
        .get(format!("{}/key/info", env("LITELLM_BASE_URL")))
        .bearer_auth(env("LITELLM_MASTER_KEY"))
        .query(&[("key", plaintext.as_str())])
        .send()
        .await
        .expect("GET /key/info");
    assert_eq!(info_response.status(), 200);
    let info: serde_json::Value = info_response.json().await.expect("key info JSON");
    let max_budget = info
        .get("max_budget")
        .or_else(|| info.get("info").and_then(|i| i.get("max_budget")))
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()));
    assert_eq!(max_budget, Some(5.0), "LiteLLM key info: {info}");
    assert!(
        !alias.is_empty(),
        "encrypted_keys row should record the LiteLLM key alias"
    );
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    needle.len() <= haystack.len() && haystack.windows(needle.len()).any(|w| w == needle)
}
