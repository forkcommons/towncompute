//! End-to-end proof for plan step 5: one LiteLLM key per person, and the
//! key injector that swaps in that person's key.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --test step5_keys -- --include-ignored
//! Requires Postgres at TEST_DATABASE_URL (see .env). LiteLLM is replaced by a
//! wiremock server so the key swap is deterministic; real spend is proven in
//! the step 5 end-to-end run against the gateway.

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
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP_TOKEN: &str = "test-app-token";

type StoredKey = (Vec<u8>, Vec<u8>, Option<chrono::DateTime<chrono::Utc>>);

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    /// Stands in for LiteLLM. Kept alive for the whole test binary.
    litellm: MockServer,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Long-lived runtime for the database pool and the service, shared by all
/// tests (each `#[tokio::test]` has its own, short-lived runtime).
fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    })
}

/// Each test gets its own pool on its own runtime: a shared pool would hold
/// connections tied to a runtime that shuts down when its first test ends.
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

/// A unique staff account with a known password, plus its session cookie.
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

async fn seed_patron(pool: &PgPool) -> (Uuid, String) {
    let email = format!("patron-{}@example.test", Uuid::new_v4());
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('Patron', $1, 'patron') \
         RETURNING id",
    )
    .bind(&email)
    .fetch_one(pool)
    .await
    .expect("insert patron");
    (id, email)
}

async fn issue_key(
    addr: SocketAddr,
    staff_cookie: &str,
    person_id: Uuid,
    max_budget: f64,
) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/admin/people/{person_id}/key"))
        .header(reqwest::header::COOKIE, staff_cookie)
        .json(&json!({ "max_budget": max_budget }))
        .send()
        .await
        .expect("POST /admin/people/:id/key")
}

async fn inject(
    addr: SocketAddr,
    token: &str,
    user: &str,
    body: serde_json::Value,
) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
        .header("X-TownCompute-User", user)
        .json(&body)
        .send()
        .await
        .expect("POST /v1/chat/completions")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn issue_key_stores_encrypted() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff_cookie = seed_staff_session(&pool, env.addr).await;
    let (person_id, _email) = seed_patron(&pool).await;

    let first_key = format!("sk-first-{}", Uuid::new_v4());
    let second_key = format!("sk-second-{}", Uuid::new_v4());
    Mock::given(method("POST"))
        .and(path("/key/generate"))
        .and(header("authorization", "Bearer test-master-key"))
        .and(body_partial_json(
            json!({ "metadata": { "person_id": person_id } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": first_key,
            "key_alias": format!("tc-person-{person_id}"),
            "max_budget": 2.0,
            "budget_duration": "30d",
        })))
        .up_to_n_times(1)
        .mount(&env.litellm)
        .await;
    Mock::given(method("POST"))
        .and(path("/key/generate"))
        .and(header("authorization", "Bearer test-master-key"))
        .and(body_partial_json(
            json!({ "metadata": { "person_id": person_id } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": second_key,
            "key_alias": format!("tc-person-{person_id}"),
            "max_budget": 2.0,
            "budget_duration": "30d",
        })))
        .mount(&env.litellm)
        .await;

    let response = issue_key(env.addr, &staff_cookie, person_id, 2.0).await;
    let status = response.status();
    let body = response.text().await.expect("issue body");
    assert_eq!(status, 200, "issue key: {body}");
    let issued: serde_json::Value = serde_json::from_str(&body).expect("issue JSON");
    assert_eq!(issued["person_id"], person_id.to_string());
    assert_eq!(
        issued["litellm_key_alias"],
        format!("tc-person-{person_id}")
    );

    let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("enc key");
    let rows: Vec<StoredKey> = sqlx::query_as(
        "SELECT ciphertext, nonce, revoked_at FROM encrypted_keys \
         WHERE person_id = $1 ORDER BY created_at",
    )
    .bind(person_id)
    .fetch_all(&pool)
    .await
    .expect("read stored keys");
    assert_eq!(rows.len(), 1, "one stored key");
    let (ciphertext, nonce, revoked_at) = &rows[0];
    assert!(revoked_at.is_none(), "the fresh key is active");
    assert_ne!(
        ciphertext.as_slice(),
        first_key.as_bytes(),
        "key is not plaintext"
    );
    assert!(
        !ciphertext
            .windows(first_key.len())
            .any(|window| window == first_key.as_bytes()),
        "ciphertext does not contain the plaintext key"
    );
    assert_eq!(
        crypto.decrypt(ciphertext, nonce).expect("decrypt"),
        first_key.as_bytes()
    );

    // Re-issue: the old key is revoked and exactly one key stays active.
    let response = issue_key(env.addr, &staff_cookie, person_id, 2.0).await;
    assert_eq!(response.status(), 200, "re-issue key");
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM encrypted_keys WHERE person_id = $1 AND revoked_at IS NULL",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("count active keys");
    assert_eq!(active, 1, "one active key per person");
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM encrypted_keys WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("count keys");
    assert_eq!(total, 2, "the old row is kept, only revoked");
    let newest: (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT ciphertext, nonce FROM encrypted_keys \
         WHERE person_id = $1 AND revoked_at IS NULL",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("active key row");
    assert_eq!(
        crypto
            .decrypt(&newest.0, &newest.1)
            .expect("decrypt newest"),
        second_key.as_bytes()
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_uses_person_key() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let staff_cookie = seed_staff_session(&pool, env.addr).await;
    let (alice_id, alice_email) = seed_patron(&pool).await;
    let (bob_id, bob_email) = seed_patron(&pool).await;
    let alice_key = format!("sk-alice-{}", Uuid::new_v4());
    let bob_key = format!("sk-bob-{}", Uuid::new_v4());

    for (person_id, key) in [(alice_id, &alice_key), (bob_id, &bob_key)] {
        Mock::given(method("POST"))
            .and(path("/key/generate"))
            .and(body_partial_json(
                json!({ "metadata": { "person_id": person_id } }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "key": key,
                "key_alias": format!("tc-person-{person_id}"),
                "max_budget": 5.0,
            })))
            .mount(&env.litellm)
            .await;
        let response = issue_key(env.addr, &staff_cookie, person_id, 5.0).await;
        assert_eq!(response.status(), 200, "issue key for {person_id}");
    }

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {alice_key}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-alice",
            "choices": [{ "message": { "role": "assistant", "content": "alice reply" } }],
        })))
        .mount(&env.litellm)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {bob_key}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "chatcmpl-bob",
            "choices": [{ "message": { "role": "assistant", "content": "bob reply" } }],
        })))
        .mount(&env.litellm)
        .await;

    let body = json!({
        "model": "lucid-phi4-mini",
        "messages": [{ "role": "user", "content": "hello" }],
    });
    let response = inject(env.addr, APP_TOKEN, &alice_email, body.clone()).await;
    let status = response.status();
    let text = response.text().await.expect("alice reply body");
    assert_eq!(status, 200, "alice request: {text}");
    assert!(text.contains("alice reply"), "alice got her reply: {text}");

    let response = inject(env.addr, APP_TOKEN, &bob_email, body).await;
    let status = response.status();
    let text = response.text().await.expect("bob reply body");
    assert_eq!(status, 200, "bob request: {text}");
    assert!(text.contains("bob reply"), "bob got his reply: {text}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_refuses_unknown_user() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let unknown = format!("nobody-{}@example.test", Uuid::new_v4());
    let marker = format!("marker-{}", Uuid::new_v4());
    let response = inject(
        env.addr,
        APP_TOKEN,
        &unknown,
        json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": marker }],
        }),
    )
    .await;
    assert_eq!(response.status(), 403, "unknown user is refused");
    // Nothing was forwarded to LiteLLM.
    let requests = env.litellm.received_requests().await.unwrap_or_default();
    assert!(
        !requests
            .iter()
            .any(|request| { String::from_utf8_lossy(&request.body).contains(&marker) }),
        "unknown user's body never reached LiteLLM"
    );
    drop(pool);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_refuses_bad_app_token() {
    let env = test_env().await;
    let (_person_id, email) = seed_patron(&test_pool(env).await).await;
    let response = inject(
        env.addr,
        "not-the-app-token",
        &email,
        json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    assert_eq!(response.status(), 401, "bad app token is refused");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn injector_streams() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (person_id, email) = seed_patron(&pool).await;
    let key = format!("sk-stream-{}", Uuid::new_v4());
    let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("enc key");
    let (ciphertext, nonce) = crypto.encrypt(key.as_bytes()).expect("encrypt");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'patron', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("insert account");
    sqlx::query(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(format!("tc-person-{person_id}"))
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(&pool)
    .await
    .expect("insert key");

    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
               data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n\
               data: [DONE]\n\n";
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {key}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-litellm-model-id", "lucid-phi4-mini")
                .set_body_raw(sse.as_bytes().to_vec(), "text/event-stream"),
        )
        .mount(&env.litellm)
        .await;

    let response = inject(
        env.addr,
        APP_TOKEN,
        &email,
        json!({
            "model": "lucid-phi4-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let litellm_header = response
        .headers()
        .get("x-litellm-model-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let text = response.text().await.expect("stream body");
    assert_eq!(status, 200, "streaming request: {text}");
    assert!(
        content_type.starts_with("text/event-stream"),
        "content type passed through: {content_type}"
    );
    assert!(
        text.lines()
            .filter(|line| line.starts_with("data:"))
            .count()
            >= 2,
        "SSE data lines are streamed: {text}"
    );
    assert!(text.contains("[DONE]"), "stream ends with [DONE]: {text}");
    assert_eq!(
        litellm_header.as_deref(),
        Some("lucid-phi4-mini"),
        "x-litellm headers pass through"
    );
}
