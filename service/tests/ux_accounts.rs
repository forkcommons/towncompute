//! UX redesign: staff accounts, first-run setup, invites and roles.
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env). The test recreates
//! `towncompute_test` once and then drives every account flow against the real
//! router.

use std::net::SocketAddr;
use std::sync::OnceLock;

use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};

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

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn cookie_of(response: &reqwest::Response) -> String {
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("ASCII cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

async fn post(
    addr: SocketAddr,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> reqwest::Response {
    let mut request = client().post(format!("http://{addr}{path}")).json(&body);
    if let Some(cookie) = cookie {
        request = request.header(reqwest::header::COOKIE, cookie);
    }
    request.send().await.expect("POST request")
}

async fn get(addr: SocketAddr, path: &str, cookie: Option<&str>) -> reqwest::Response {
    let mut request = client().get(format!("http://{addr}{path}"));
    if let Some(cookie) = cookie {
        request = request.header(reqwest::header::COOKIE, cookie);
    }
    request.send().await.expect("GET request")
}

async fn setup_admin(env: &TestEnv) -> String {
    let response = post(
        env.addr,
        "/setup",
        None,
        json!({
            "org_name": "Testville",
            "name": "Ada Admin",
            "email": "admin@test.example",
            "password": "correct horse battery",
        }),
    )
    .await;
    assert_eq!(response.status(), 200, "first-run setup");
    let cookie = cookie_of(&response);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["staff_role"], "admin");
    body["id"].as_str().unwrap().to_string();
    cookie
}

async fn invite(_pool: &PgPool, env: &TestEnv, admin: &str, email: &str, role: &str) -> String {
    let response = post(
        env.addr,
        "/admin/staff",
        Some(admin),
        json!({ "email": email, "role": role }),
    )
    .await;
    assert_eq!(response.status(), 201, "create invite");
    let body: Value = response.json().await.unwrap();
    let token = body["token"].as_str().unwrap().to_string();
    assert!(!token.is_empty());
    token
}

#[ignore = "requires Postgres at TEST_DATABASE_URL"]
#[tokio::test]
async fn staff_account_lifecycle() {
    let env = test_env().await;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("test pool");

    // 1. Setup is offered once, creates an admin, and then closes.
    let status: Value = get(env.addr, "/setup/status", None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(status["needs_setup"], true);
    let admin = setup_admin(env).await;
    let me: Value = get(env.addr, "/auth/me", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(me["staff_role"], "admin");
    assert_eq!(me["display_name"], "Ada Admin");

    let second = post(
        env.addr,
        "/setup",
        None,
        json!({
            // The old field name must still deserialize for one release.
            "town_name": "Other",
            "name": "Mallory",
            "email": "mallory@test.example",
            "password": "correct horse battery",
        }),
    )
    .await;
    assert_eq!(second.status(), 409, "setup runs only once");
    let status: Value = get(env.addr, "/setup/status", None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(status["needs_setup"], false);
    assert_eq!(status["org_name"], "Testville");

    // 2. An invite works once and expires.
    let token = invite(&pool, env, &admin, "sam@test.example", "staff").await;
    let accepted = post(
        env.addr,
        "/auth/accept-invite",
        None,
        json!({ "token": token, "name": "Sam Staff", "password": "another good password" }),
    )
    .await;
    assert_eq!(accepted.status(), 200, "accept invite");
    let staff_me: Value = accepted.json().await.unwrap();
    assert_eq!(staff_me["staff_role"], "staff");
    assert_eq!(staff_me["display_name"], "Sam Staff");

    let reused = post(
        env.addr,
        "/auth/accept-invite",
        None,
        json!({ "token": token, "name": "Sam Again", "password": "another good password" }),
    )
    .await;
    assert_eq!(reused.status(), 400, "invite is single use");

    let expired = invite(&pool, env, &admin, "expired@test.example", "staff").await;
    sqlx::query(
        "UPDATE staff_invites SET expires_at = now() - interval '1 hour' \
         WHERE email = 'expired@test.example'",
    )
    .execute(&pool)
    .await
    .expect("expire invite");
    let expired_response = post(
        env.addr,
        "/auth/accept-invite",
        None,
        json!({ "token": expired, "name": "Late", "password": "another good password" }),
    )
    .await;
    assert_eq!(expired_response.status(), 400, "expired invite refused");

    // 3. Only admins manage staff; a plain staff member is refused.
    let sam = {
        let response = post(
            env.addr,
            "/auth/login",
            None,
            json!({ "email": "sam@test.example", "password": "another good password" }),
        )
        .await;
        assert_eq!(response.status(), 200);
        cookie_of(&response)
    };
    assert_eq!(
        get(env.addr, "/admin/staff", Some(&sam)).await.status(),
        403,
        "staff cannot list staff"
    );
    assert_eq!(
        post(
            env.addr,
            "/admin/staff",
            Some(&sam),
            json!({ "email": "x@test.example" })
        )
        .await
        .status(),
        403,
        "staff cannot invite"
    );

    // 4. Listing shows the admin and the staff member.
    let listed: Value = get(env.addr, "/admin/staff", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    let list = listed.as_array().unwrap();
    assert_eq!(list.len(), 2, "two staff members");

    // 5. Reset gives a one-time link that sets a new password.
    let reset = post(
        env.addr,
        &format!("/admin/staff/{}/reset", staff_me["id"].as_str().unwrap()),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(reset.status(), 201, "reset link");
    let reset_token = reset.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let changed = post(
        env.addr,
        "/auth/accept-invite",
        None,
        json!({ "token": reset_token, "name": "Sam Staff", "password": "brand new password" }),
    )
    .await;
    assert_eq!(changed.status(), 200, "reset accepted");
    let old_login = post(
        env.addr,
        "/auth/login",
        None,
        json!({ "email": "sam@test.example", "password": "another good password" }),
    )
    .await;
    assert_eq!(old_login.status(), 401, "old password no longer works");
    let new_login = post(
        env.addr,
        "/auth/login",
        None,
        json!({ "email": "sam@test.example", "password": "brand new password" }),
    )
    .await;
    assert_eq!(new_login.status(), 200, "new password works");

    // 6. Nobody can remove themselves; the last admin cannot be removed.
    let admin_id = me["id"].as_str().unwrap();
    let self_delete = client()
        .delete(format!("http://{}/admin/staff/{admin_id}", env.addr))
        .header(reqwest::header::COOKIE, &admin)
        .send()
        .await
        .unwrap();
    // Removing the only admin is refused as the last admin (or self first).
    assert_eq!(
        self_delete.status(),
        409,
        "cannot remove yourself/last admin"
    );

    // Promote a second admin, then the first can be removed by them.
    let admin_token = invite(&pool, env, &admin, "second@test.example", "admin").await;
    let second_admin = {
        let response = post(
            env.addr,
            "/auth/accept-invite",
            None,
            json!({ "token": admin_token, "name": "Bea Admin", "password": "bea good password" }),
        )
        .await;
        assert_eq!(response.status(), 200);
        cookie_of(&response)
    };
    let remove_first = client()
        .delete(format!("http://{}/admin/staff/{admin_id}", env.addr))
        .header(reqwest::header::COOKIE, &second_admin)
        .send()
        .await
        .unwrap();
    assert_eq!(
        remove_first.status(),
        204,
        "another admin can remove the first"
    );
    let gone: Value = get(env.addr, "/auth/me", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(gone["error"], "unauthorized", "removed admin is signed out");

    // The remaining admin is now the last admin and cannot be removed.
    let second_id = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM people WHERE email = 'second@test.example'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let last_delete = client()
        .delete(format!("http://{}/admin/staff/{second_id}", env.addr))
        .header(reqwest::header::COOKIE, &second_admin)
        .send()
        .await
        .unwrap();
    assert_eq!(last_delete.status(), 409, "last admin protected");
}
