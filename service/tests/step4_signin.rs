//! End-to-end proof for plan step 4: sign-in and sign-out (updated for R1).
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env); recreates towncompute_test.

mod common;

use std::net::SocketAddr;

use sqlx::PgPool;
use towncompute_service::auth::{create_staff, hash_password};
use uuid::Uuid;

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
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
    let app_state = common::state(&pool, "http://127.0.0.1:1/v1");
    let addr = common::serve(app_state).await;
    TestEnv { addr, db_url }
}

async fn test_pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
}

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
    assert!(set_cookie.contains("tc_session="), "{set_cookie}");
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
    assert_eq!(response.status(), 200);
    let cookie = cookie_pair(&set_cookie(&response));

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
        "old cookie stops working after logout"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_requires_staff_session() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role, staff_role) \
         VALUES ('Admin Target', $1, 'staff', 'admin') RETURNING id",
    )
    .bind(format!("admin-target-{}@example.test", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .expect("insert person");

    let response = reqwest::Client::new()
        .post(format!("http://{}/admin/people/{person_id}/key", env.addr))
        .send()
        .await
        .expect("POST /admin/people/:id/key");
    assert_eq!(
        response.status(),
        401,
        "/admin routes require a staff session"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn member_can_sign_in() {
    let env = test_env().await;
    let pool = test_pool(env).await;
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let password = "member password";
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) \
         VALUES ('Member', $1, 'member') RETURNING id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .expect("insert member");
    let password_hash = hash_password(password).expect("hash member password");
    sqlx::query("INSERT INTO member_credentials (person_id, password_hash) VALUES ($1, $2)")
        .bind(person_id)
        .bind(password_hash)
        .execute(&pool)
        .await
        .expect("insert member credential");

    let response = login(env, &email, password).await;
    assert_eq!(response.status(), 200, "members can sign in");
    assert!(
        response
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .is_some(),
        "member gets a session cookie"
    );
}
