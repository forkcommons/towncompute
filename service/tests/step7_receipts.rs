//! End-to-end proof for plan step 7: every injector request saves a
//! `usage_receipts` row with the four LUCID receipt values.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --test step7_receipts -- --include-ignored
//! Requires Postgres at TEST_DATABASE_URL (see .env). LiteLLM is replaced by a
//! wiremock server, so the header/stream shapes are deterministic; the real
//! peer-routed request is proven in the step 7 end-to-end run.

use std::net::SocketAddr;
use std::sync::OnceLock;

use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;
use wiremock::matchers::{header, method, path};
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

async fn test_pool(env: &TestEnv) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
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

    let litellm = MockServer::start().await;

    let state = AppState {
        pool: pool.clone(),
        litellm: LitellmClient::new(litellm.uri(), "test-master-key"),
        crypto: Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key"),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: litellm.uri(),
        app_token: APP_TOKEN.into(),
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
        litellm,
    }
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
        .expect("Set-Cookie ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

/// A patron with an active, already-encrypted key. Returns
/// `(account_id, email, plaintext_key)`.
async fn seed_patron_with_key(pool: &PgPool) -> (Uuid, String, String) {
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

    (account_id, email, key)
}

async fn inject(addr: SocketAddr, user: &str, body: serde_json::Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {APP_TOKEN}"),
        )
        .header("X-TownCompute-User", user)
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

async fn receipt_for(pool: &PgPool, account_id: Uuid, request_id: &str) -> Option<ReceiptRow> {
    sqlx::query_as(
        "SELECT litellm_request_id, model, tokens_in, tokens_out, spend_cents::float8, \
         x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt \
         FROM usage_receipts WHERE account_id = $1 AND litellm_request_id = $2",
    )
    .bind(account_id)
    .bind(request_id)
    .fetch_optional(pool)
    .await
    .expect("read receipt")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn receipt_row_saved_with_four_headers() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, email, key) = seed_patron_with_key(&pool).await;
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {key}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-lucid-routed-via", "peer")
                .insert_header("x-lucid-trust-label", "verified-peer")
                .insert_header("x-lucid-receipt-verified", "true")
                .insert_header("x-phase-receipt", "receipt-abc123")
                .insert_header("x-litellm-response-cost", "0.0123")
                .set_body_json(json!({
                    "id": request_id,
                    "model": "lucid-peer-phi4-mini",
                    "usage": { "prompt_tokens": 17, "completion_tokens": 9 },
                    "choices": [{ "message": { "role": "assistant", "content": "hi" } }],
                })),
        )
        .mount(&env.litellm)
        .await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "lucid-peer-phi4-mini",
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("reply body");
    assert_eq!(status, 200, "request succeeded: {text}");

    let row = receipt_for(&pool, account_id, &request_id)
        .await
        .expect("receipt row saved");
    assert_eq!(row.0, request_id);
    assert_eq!(row.1, "lucid-peer-phi4-mini");
    assert_eq!(row.2, 17, "tokens_in");
    assert_eq!(row.3, 9, "tokens_out");
    assert!((row.4 - 1.23).abs() < 1e-9, "spend cents: {}", row.4);
    assert_eq!(row.5.as_deref(), Some("peer"));
    assert_eq!(row.6.as_deref(), Some("verified-peer"));
    assert_eq!(row.7.as_deref(), Some("true"));
    assert_eq!(row.8.as_deref(), Some("receipt-abc123"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn receipt_row_saved_for_stream() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, email, key) = seed_patron_with_key(&pool).await;
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());

    let sse = format!(
        "data: {}\n\n\
         data: {}\n\n\
         data: {{\"id\":\"{request_id}\",\"model\":\"lucid-phi4-mini\",\"choices\":[],\
         \"usage\":{{\"prompt_tokens\":11,\"completion_tokens\":5}}}}\n\n\
         data: [DONE]\n\n",
        json!({ "id": request_id, "choices": [{ "delta": { "content": "Hel" } }] }),
        json!({ "id": request_id, "choices": [{ "delta": { "content": "lo" } }] }),
    );
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {key}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-lucid-routed-via", "peer")
                .insert_header("x-lucid-trust-label", "verified-peer")
                .insert_header("x-lucid-receipt-verified", "true")
                .insert_header("x-phase-receipt", "receipt-stream")
                .set_body_raw(sse.as_bytes().to_vec(), "text/event-stream"),
        )
        .mount(&env.litellm)
        .await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "lucid-phi4-mini",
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

    // The service asked LiteLLM for usage because the caller did not.
    let requests = env.litellm.received_requests().await.unwrap_or_default();
    assert!(
        requests.iter().any(|request| {
            let body = String::from_utf8_lossy(&request.body);
            body.contains("\"include_usage\":true")
        }),
        "service injects stream_options.include_usage"
    );

    let row = receipt_for(&pool, account_id, &request_id)
        .await
        .expect("stream receipt row saved");
    assert_eq!(row.2, 11, "tokens_in from final usage chunk");
    assert_eq!(row.3, 5, "tokens_out from final usage chunk");
    assert_eq!(row.5.as_deref(), Some("peer"));
    assert_eq!(row.8.as_deref(), Some("receipt-stream"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn prefixed_and_bare_header_names_both_work() {
    let env = test_env().await;
    let pool = test_pool(env).await;

    let (bare_account, bare_email, bare_key) = seed_patron_with_key(&pool).await;
    let bare_id = format!("chatcmpl-{}", Uuid::new_v4());
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {bare_key}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-lucid-routed-via", "peer")
                .insert_header("x-lucid-trust-label", "bare-label")
                .set_body_json(json!({ "id": bare_id, "model": "lucid-phi4-mini" })),
        )
        .mount(&env.litellm)
        .await;

    let (prefixed_account, prefixed_email, prefixed_key) = seed_patron_with_key(&pool).await;
    let prefixed_id = format!("chatcmpl-{}", Uuid::new_v4());
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {prefixed_key}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("llm_provider-x-lucid-routed-via", "peer")
                .insert_header("llm_provider-x-lucid-trust-label", "prefixed-label")
                .insert_header("llm_provider-x-phase-receipt", "prefixed-receipt")
                .set_body_json(json!({ "id": prefixed_id, "model": "lucid-phi4-mini" })),
        )
        .mount(&env.litellm)
        .await;

    for email in [&bare_email, &prefixed_email] {
        let response = inject(
            env.addr,
            email,
            json!({
                "model": "lucid-phi4-mini",
                "messages": [{ "role": "user", "content": "hello" }],
            }),
        )
        .await;
        assert_eq!(response.status(), 200, "request for {email}");
    }

    let bare = receipt_for(&pool, bare_account, &bare_id)
        .await
        .expect("bare header row");
    assert_eq!(bare.5.as_deref(), Some("peer"));
    assert_eq!(bare.6.as_deref(), Some("bare-label"));

    let prefixed = receipt_for(&pool, prefixed_account, &prefixed_id)
        .await
        .expect("prefixed header row");
    assert_eq!(
        prefixed.5.as_deref(),
        Some("peer"),
        "llm_provider- prefixed headers are read too"
    );
    assert_eq!(prefixed.6.as_deref(), Some("prefixed-label"));
    assert_eq!(prefixed.8.as_deref(), Some("prefixed-receipt"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn missing_headers_saved_as_null() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, email, key) = seed_patron_with_key(&pool).await;
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {key}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": request_id,
            "model": "lucid-phi4-mini",
            "usage": { "prompt_tokens": 3, "completion_tokens": 4 },
        })))
        .mount(&env.litellm)
        .await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 200, "request succeeded");

    let row = receipt_for(&pool, account_id, &request_id)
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
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (account_id, email, key) = seed_patron_with_key(&pool).await;
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {key}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": request_id,
            "model": "lucid-phi4-mini",
            // Overflows the `int` column, so the INSERT fails.
            "usage": { "prompt_tokens": 3_000_000_000_i64, "completion_tokens": 1 },
            "choices": [{ "message": { "role": "assistant", "content": "still fine" } }],
        })))
        .mount(&env.litellm)
        .await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": "hello" }],
        }),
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

    let row = receipt_for(&pool, account_id, &request_id).await;
    assert!(row.is_none(), "the failed insert left no row");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_usage_lists_rows() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff_cookie = seed_staff_session(&pool, env.addr).await;
    let (account_id, _email, _key) = seed_patron_with_key(&pool).await;
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());

    sqlx::query(
        "INSERT INTO usage_receipts \
         (account_id, litellm_request_id, model, tokens_in, tokens_out, spend_cents, \
          x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt) \
         VALUES ($1, $2, 'lucid-peer-phi4-mini', 2, 5, 0.5, 'peer', 'label', 'true', 'phase-r')",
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
    let rows: serde_json::Value = response.json().await.expect("usage JSON");
    let rows = rows.as_array().expect("usage is a JSON array");
    let row = rows
        .iter()
        .find(|row| row["litellm_request_id"] == request_id.as_str())
        .expect("the inserted receipt is listed");
    assert_eq!(row["x_lucid_routed_via"], "peer");
    assert_eq!(row["x_lucid_receipt_verified"], "true");
    assert_eq!(row["x_phase_receipt"], "phase-r");

    // Without a staff session the endpoint refuses.
    let anonymous = reqwest::get(format!(
        "http://{}/admin/usage?account_id={account_id}",
        env.addr
    ))
    .await
    .expect("anonymous GET");
    assert_eq!(anonymous.status(), 401, "staff session required");
}
