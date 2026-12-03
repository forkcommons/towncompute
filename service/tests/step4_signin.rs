//! End-to-end proof for plan step 4: staff sign-in and sign-out.
//!
//! Ignored by default so plain `cargo test` (and CI without Postgres) skips it.
//! Run with: cargo test --test step4_signin -- --include-ignored
//! Requires Postgres at TEST_DATABASE_URL (see .env); recreates towncompute_test.

use std::net::SocketAddr;

use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use std::sync::OnceLock;

use tokio::net::TcpListener;
use towncompute_service::auth::{create_staff, hash_password};
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};
use uuid::Uuid;

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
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

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing env var {name} (load .env first)"))
}

/// Swap the database name at the end of a Postgres URL.
fn with_database(url: &str, database: &str) -> String {
    let base = url.rsplit_once('/').expect("URL has a /database").0;
    format!("{base}/{database}")
}

/// One clean database and one service instance for the whole test binary.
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
    let test_url = env("TEST_DATABASE_URL");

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

    let state = AppState {
        pool: pool.clone(),
        litellm: LitellmClient::new("http://127.0.0.1:4100", "test-master-key"),
        crypto: Crypto::from_base64(&env("TOWNCOMPUTE_KEY_ENC_KEY")).expect("valid enc key"),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: "http://127.0.0.1:4100".into(),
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

/// A unique staff account with a known password.
async fn seed_staff(pool: &PgPool) -> (String, String) {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple".to_string();
    create_staff(pool, &email, "Test Staff", &password)
        .await
        .expect("create staff");
    (email, password)
}

async fn login(env: &TestEnv, email: &str, password: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&serde_json::json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login")
}

async fn me(env: &TestEnv, cookie: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(format!("http://{}/auth/me", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET /auth/me")
}

fn set_cookie(response: &reqwest::Response) -> String {
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie header")
        .to_str()
        .expect("Set-Cookie is ASCII")
        .to_string()
}

fn cookie_pair(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn login_ok_sets_cookie_and_me_works() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (email, password) = seed_staff(&pool).await;

    let response = login(env, &email, &password).await;
    assert_eq!(response.status(), 200, "login should succeed");
    let set_cookie = set_cookie(&response);
    assert!(
        set_cookie.contains("tc_session="),
        "Set-Cookie should carry the session: {set_cookie}"
    );
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Strict"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/"), "{set_cookie}");
    assert!(set_cookie.contains("Max-Age=28800"), "{set_cookie}");
    assert!(!set_cookie.contains("Secure"), "local cookie is not Secure");

    let cookie = cookie_pair(&set_cookie);
    let response = me(env, &cookie).await;
    assert_eq!(response.status(), 200, "/auth/me with a live session");
    let body: serde_json::Value = response.json().await.expect("me JSON");
    assert_eq!(body["email"], email);
    assert_eq!(body["display_name"], "Test Staff");
    assert_eq!(body["role"], "staff");
    assert!(body["id"].as_str().is_some(), "me includes id: {body}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn wrong_password_is_refused() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (email, _password) = seed_staff(&pool).await;

    let response = login(env, &email, "definitely not the password").await;
    let status = response.status();
    let set_cookie = response.headers().get(reqwest::header::SET_COOKIE).cloned();
    let body = response.text().await.expect("refusal body");
    assert_eq!(status, 401, "wrong password must be refused; body: {body}");
    assert!(set_cookie.is_none(), "no cookie on a refused login");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn unknown_email_is_refused() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (email, _password) = seed_staff(&pool).await;

    let wrong_password = login(env, &email, "definitely not the password").await;
    assert_eq!(wrong_password.status(), 401);
    let wrong_body = wrong_password.text().await.expect("wrong-password body");

    let unknown_email = format!("nobody-{}@example.test", Uuid::new_v4());
    let unknown = login(env, &unknown_email, "definitely not the password").await;
    assert_eq!(unknown.status(), 401, "unknown email must be refused");
    let unknown_body = unknown.text().await.expect("unknown-email body");

    assert_eq!(
        wrong_body, unknown_body,
        "unknown email and wrong password must return the same body"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn logout_revokes_session() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let (email, password) = seed_staff(&pool).await;

    let response = login(env, &email, &password).await;
    let status = response.status();
    let set_cookie_header = response.headers().get(reqwest::header::SET_COOKIE).cloned();
    let body = response.text().await.expect("login body");
    assert_eq!(status, 200, "login failed: {body}");
    let cookie = cookie_pair(
        set_cookie_header
            .as_ref()
            .expect("Set-Cookie header")
            .to_str()
            .expect("Set-Cookie is ASCII"),
    );

    let response = reqwest::Client::new()
        .post(format!("http://{}/auth/logout", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("POST /auth/logout");
    assert_eq!(response.status(), 204, "logout returns 204");
    let cleared = set_cookie(&response);
    assert!(
        cleared.contains("Max-Age=0"),
        "logout clears the cookie: {cleared}"
    );

    let response = me(env, &cookie).await;
    assert_eq!(
        response.status(),
        401,
        "the old cookie must stop working after logout"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_requires_staff_session() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) \
         VALUES ('Admin Target', $1, 'staff') RETURNING id",
    )
    .bind(format!("admin-target-{}@example.test", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .expect("insert person");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) \
         VALUES ($1, 'staff', 'active') RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("insert account");

    let response = reqwest::Client::new()
        .post(format!(
            "http://{}/admin/accounts/{account_id}/key",
            env.addr
        ))
        .json(&serde_json::json!({ "max_budget": 5.0 }))
        .send()
        .await
        .expect("POST /admin/accounts/:id/key");
    assert_eq!(
        response.status(),
        401,
        "/admin routes require a staff session"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn patron_cannot_sign_in() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let email = format!("patron-{}@example.test", Uuid::new_v4());
    let password = "patron password";
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) \
         VALUES ('Patron', $1, 'patron') RETURNING id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .expect("insert patron");
    let password_hash = hash_password(password).expect("hash patron password");
    sqlx::query("INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, $2)")
        .bind(person_id)
        .bind(password_hash)
        .execute(&pool)
        .await
        .expect("insert patron credential");

    let response = login(env, &email, password).await;
    assert_eq!(response.status(), 401, "patrons cannot sign in");
    assert!(
        response
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .is_none(),
        "no cookie for a patron"
    );
}
