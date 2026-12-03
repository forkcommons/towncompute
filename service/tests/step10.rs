//! Plan step 10: guest invite rules, daily metrics with energy estimates, and
//! per-person tool API keys for the VS Code plugin.
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env). Run with:
//! cargo test --manifest-path service/Cargo.toml --test step10 -- --include-ignored

use std::net::SocketAddr;
use std::sync::OnceLock;

use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use towncompute_service::crypto::Crypto;
use towncompute_service::guests::expire_due;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP_TOKEN: &str = "test-app-token";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    litellm: MockServer,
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

fn app_state(pool: PgPool, litellm_base: &str) -> AppState {
    AppState {
        pool,
        litellm: LitellmClient::new(litellm_base, "master-secret"),
        crypto: Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key"),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: litellm_base.to_string(),
        app_token: APP_TOKEN.into(),
        local_only_forced: false,
        litellm_prefix: String::new(),
    }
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
    assert!(
        test_url.contains("towncompute_test"),
        "TEST_DATABASE_URL must point at towncompute_test"
    );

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

    let litellm = MockServer::start().await;
    let state = app_state(pool, &litellm.uri());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let app = build_app(state);
    runtime().spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    TestEnv {
        addr,
        db_url: test_url,
        litellm,
    }
}

async fn test_pool(env: &TestEnv) -> PgPool {
    PgPoolOptions::new()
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

/// A patron with an active, encrypted key. Returns `(person_id, account_id, email)`.
async fn seed_patron_with_key(pool: &PgPool) -> (Uuid, Uuid, String) {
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
    (person_id, account_id, email)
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

    // The refusal is recorded in the ledger for abuse checks.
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
async fn redeem_creates_a_capped_guest_key_and_ledger_rows() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;

    Mock::given(method("POST"))
        .and(path("/key/generate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "sk-guest-test",
            "max_budget": 2.0
        })))
        .mount(&env.litellm)
        .await;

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
    let body: Value = response.json().await.expect("redeem JSON");
    assert_eq!(body.get("ok"), Some(&json!(true)));
    assert_eq!(
        body.get("message").and_then(Value::as_str),
        Some("You can now use the chat page.")
    );
    let guest_person_id: Uuid = body
        .get("guest_person_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .expect("guest_person_id");

    // The key was requested with the $2 cap, no budget reset, and a 60-day life.
    let requests = env
        .litellm
        .received_requests()
        .await
        .expect("received requests");
    let generate = requests
        .iter()
        .find(|request| request.url.path() == "/key/generate")
        .expect("key generate request");
    let sent: Value = serde_json::from_slice(&generate.body).expect("generate body JSON");
    assert_eq!(sent.get("max_budget"), Some(&json!(2.0)));
    assert!(
        sent.get("budget_duration").is_none(),
        "guest budget never resets"
    );
    assert_eq!(sent.get("duration"), Some(&json!("60d")));

    // Person, account and encrypted key exist.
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
    let keys: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM encrypted_keys WHERE person_id = $1 AND revoked_at IS NULL",
    )
    .bind(guest_person_id)
    .fetch_one(&pool)
    .await
    .expect("guest key");
    assert_eq!(keys, 1);

    // The redeemed invite is active for 60 days and the ledger records both steps.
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

    // The dashboard lists the guest as active with $0 used of $2.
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
async fn expiry_revokes_the_key_and_writes_a_ledger_row() {
    let env = test_env().await;
    let pool = test_pool(env).await;

    // A redeemed guest whose window has already ended.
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
    let key = format!("sk-{}", Uuid::new_v4());
    let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("enc key");
    let (ciphertext, nonce) = crypto.encrypt(key.as_bytes()).expect("encrypt");
    let alias = format!("tc-guest-{}", Uuid::new_v4());
    sqlx::query(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(&alias)
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(&pool)
    .await
    .expect("guest key");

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

    Mock::given(method("POST"))
        .and(path("/key/delete"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.litellm)
        .await;

    let state = app_state(pool.clone(), &env.litellm.uri());
    let count = expire_due(&state, Utc::now()).await.expect("expiry sweep");
    assert!(count >= 1, "the due guest is expired");

    let revoked: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM encrypted_keys WHERE person_id = $1")
            .bind(person_id)
            .fetch_one(&pool)
            .await
            .expect("key row");
    assert!(revoked.is_some(), "local key is revoked");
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

    let (_person, account_id, _email) = seed_patron_with_key(&pool).await;
    for (id, tokens_in, tokens_out, spend, served) in [
        ("req-a", 100, 1000, 1.5, "lucid"),
        ("req-b", 50, 500, 0.5, "overflow"),
    ] {
        sqlx::query(
            "INSERT INTO usage_receipts \
             (account_id, litellm_request_id, model, tokens_in, tokens_out, spend_cents, \
              served_by, created_at) \
             VALUES ($1, $2, 'lucid-phi4-mini', $3, $4, $5, $6, '2020-01-02T12:00:00+00')",
        )
        .bind(account_id)
        .bind(id)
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
    // 1500 output tokens / 1000 * 0.3 Wh placeholder factor.
    assert!((energy - 0.45).abs() < 1e-6, "energy {energy}");
    let served = row.get("served_by").expect("served_by");
    assert_eq!(served.get("lucid"), Some(&json!(1)));
    assert_eq!(served.get("overflow"), Some(&json!(1)));

    // Stored and readable through the dashboard route.
    let stored: (i64, f64) = sqlx::query_as(
        "SELECT requests, energy_wh_est::float8 FROM daily_metrics WHERE day = '2020-01-02'",
    )
    .fetch_one(&pool)
    .await
    .expect("daily row");
    assert_eq!(stored.0, 2);
    assert!((stored.1 - 0.45).abs() < 1e-6);

    let response = client()
        .get(format!("http://{}/admin/metrics?days=14", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET /admin/metrics");
    let rows: Value = response.json().await.expect("metrics list");
    assert!(!rows.as_array().expect("array").is_empty());
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn tool_api_key_authenticates_the_injector_without_a_user_header() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (cookie, _staff) = seed_staff_session(&pool, env.addr).await;
    let (person_id, account_id, _email) = seed_patron_with_key(&pool).await;

    // Make the tool key from People & keys.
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

    // The listing says the person has a tool key, without returning it.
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

    // The plugin's exact request: bearer tool key, no X-TownCompute-User.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .insert_header("x-litellm-response-cost", "$0.0010")
                .set_body_json(json!({
                    "id": "chatcmpl-step10",
                    "model": "lucid-phi4-mini",
                    "choices": [{ "index": 0, "message": { "role": "assistant", "content": "hi" } }],
                    "usage": { "prompt_tokens": 12, "completion_tokens": 7 }
                })),
        )
        .mount(&env.litellm)
        .await;

    let response = client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth(&key)
        .json(&json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .send()
        .await
        .expect("POST /v1/chat/completions");
    assert_eq!(response.status(), 200, "tool key chat succeeds");

    let receipt: (i32, i32, f64) = sqlx::query_as(
        "SELECT tokens_in, tokens_out, spend_cents::float8 FROM usage_receipts \
         WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(receipt.0, 12);
    assert_eq!(receipt.1, 7);
    assert!((receipt.2 - 0.1).abs() < 1e-6, "cost {0}", receipt.2);

    // A wrong tool key is refused.
    let response = client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .bearer_auth("tc_not_a_real_key")
        .json(&json!({ "model": "x", "messages": [] }))
        .send()
        .await
        .expect("bad tool key");
    assert_eq!(response.status(), 401);
}
