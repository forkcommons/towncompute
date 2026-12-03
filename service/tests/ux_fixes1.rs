//! UX fixes 1: people roles, adding residents, organization allowance settings.
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env); recreates
//! `towncompute_test`. Run with:
//!   cargo test --test ux_fixes1 -- --include-ignored

use std::net::SocketAddr;
use std::sync::OnceLock;

use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection};
use tokio::net::TcpListener;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::LitellmClient;
use towncompute_service::{build_app, AppState};

struct TestEnv {
    addr: SocketAddr,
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

    // None of these routes call LiteLLM.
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

    TestEnv { addr }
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

async fn put(addr: SocketAddr, path: &str, cookie: Option<&str>, body: Value) -> reqwest::Response {
    let mut request = client().put(format!("http://{addr}{path}")).json(&body);
    if let Some(cookie) = cookie {
        request = request.header(reqwest::header::COOKIE, cookie);
    }
    request.send().await.expect("PUT request")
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
    cookie_of(&response)
}

#[ignore = "requires Postgres at TEST_DATABASE_URL"]
#[tokio::test]
async fn people_and_org_settings() {
    let env = test_env().await;
    let admin = setup_admin(env).await;

    // 1. The people list names the staff role, so an admin is not shown as
    //    "Staff".
    let people: Value = get(env.addr, "/admin/people", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    let rows = people.as_array().expect("people array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["role"], "staff");
    assert_eq!(rows[0]["staff_role"], "admin");

    // 2. A staff member can add a resident from the dashboard. This creates
    //    the person and their account, so a key can be made for them.
    let created = post(
        env.addr,
        "/admin/people",
        Some(&admin),
        json!({ "display_name": "Rita Resident", "email": "Rita@Example.Test" }),
    )
    .await;
    assert_eq!(created.status(), 201, "add a resident");
    let resident: Value = created.json().await.unwrap();
    assert_eq!(resident["role"], "patron");
    assert_eq!(resident["email"], "rita@example.test", "email normalized");
    assert!(
        !resident["account_id"].is_null(),
        "account created with person"
    );

    let people: Value = get(env.addr, "/admin/people", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    let rows = people.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let rita = rows
        .iter()
        .find(|row| row["email"] == "rita@example.test")
        .expect("resident listed");
    assert_eq!(rita["role"], "patron");
    assert!(rita["staff_role"].is_null());
    assert!(!rita["account_id"].is_null());
    assert_eq!(rita["has_active_key"], false);

    // Duplicate email is refused.
    let duplicate = post(
        env.addr,
        "/admin/people",
        Some(&admin),
        json!({ "display_name": "Rita Again", "email": "rita@example.test" }),
    )
    .await;
    assert_eq!(duplicate.status(), 409, "email must be unique");
    let duplicate_body: Value = duplicate.json().await.unwrap();
    assert!(duplicate_body["error"]
        .as_str()
        .unwrap()
        .contains("already"));

    // Validation.
    let bad_email = post(
        env.addr,
        "/admin/people",
        Some(&admin),
        json!({ "display_name": "No Email", "email": "not-an-email" }),
    )
    .await;
    assert_eq!(bad_email.status(), 400, "email must be valid");
    let no_name = post(
        env.addr,
        "/admin/people",
        Some(&admin),
        json!({ "display_name": "  ", "email": "nameless@example.test" }),
    )
    .await;
    assert_eq!(no_name.status(), 400, "name is required");
    assert_eq!(
        post(
            env.addr,
            "/admin/people",
            None,
            json!({ "display_name": "Anon", "email": "anon@example.test" })
        )
        .await
        .status(),
        401,
        "needs a staff session"
    );

    // 3. Organization allowance settings start at the migration defaults and
    //    are readable by any staff member.
    let settings: Value = get(env.addr, "/admin/org-settings", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(settings["monthly_allowance_cents"], 0);
    assert_eq!(settings["mode"], "report_only");
    assert_eq!(settings["reminder_at_pct"], 80);
    assert_eq!(settings["grace_days"], 3);

    // Only an admin can change them.
    let saved = put(
        env.addr,
        "/admin/org-settings",
        Some(&admin),
        json!({
            "monthly_allowance_cents": 2500,
            "mode": "enforce",
            "reminder_at_pct": 75,
            "grace_days": 5,
        }),
    )
    .await;
    assert_eq!(saved.status(), 200, "admin saves settings");
    let saved: Value = saved.json().await.unwrap();
    assert_eq!(saved["monthly_allowance_cents"], 2500);
    assert_eq!(saved["mode"], "enforce");
    assert_eq!(saved["reminder_at_pct"], 75);
    assert_eq!(saved["grace_days"], 5);

    let reread: Value = get(env.addr, "/admin/org-settings", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(reread["monthly_allowance_cents"], 2500);
    assert_eq!(reread["mode"], "enforce");

    // The allowance list now reports the new amount and mode.
    let allowance: Value = get(env.addr, "/admin/allowance", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    let rows = allowance.as_array().unwrap();
    // The first admin created at setup has no account row; the resident does.
    assert_eq!(rows.len(), 1, "the resident account is listed");
    assert_eq!(rows[0]["email"], "rita@example.test");
    assert_eq!(rows[0]["mode"], "enforce");

    // Validation of every field.
    let bad_mode = put(
        env.addr,
        "/admin/org-settings",
        Some(&admin),
        json!({
            "monthly_allowance_cents": 100,
            "mode": "sometimes",
            "reminder_at_pct": 80,
            "grace_days": 3,
        }),
    )
    .await;
    assert_eq!(bad_mode.status(), 400, "mode must be known");
    let bad_pct = put(
        env.addr,
        "/admin/org-settings",
        Some(&admin),
        json!({
            "monthly_allowance_cents": 100,
            "mode": "report_only",
            "reminder_at_pct": 0,
            "grace_days": 3,
        }),
    )
    .await;
    assert_eq!(bad_pct.status(), 400, "reminder percent 1..100");
    let bad_cents = put(
        env.addr,
        "/admin/org-settings",
        Some(&admin),
        json!({
            "monthly_allowance_cents": -1,
            "mode": "report_only",
            "reminder_at_pct": 80,
            "grace_days": 3,
        }),
    )
    .await;
    assert_eq!(bad_cents.status(), 400, "allowance cannot be negative");

    // 4. A plain staff member reads the settings but cannot save them.
    let invite = post(
        env.addr,
        "/admin/staff",
        Some(&admin),
        json!({ "email": "sam@test.example", "role": "staff" }),
    )
    .await;
    assert_eq!(invite.status(), 201);
    let token = invite.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let accepted = post(
        env.addr,
        "/auth/accept-invite",
        None,
        json!({ "token": token, "name": "Sam Staff", "password": "another good password" }),
    )
    .await;
    assert_eq!(accepted.status(), 200);
    let staff = cookie_of(&accepted);

    assert_eq!(
        get(env.addr, "/admin/org-settings", Some(&staff))
            .await
            .status(),
        200,
        "staff can read settings"
    );
    assert_eq!(
        put(
            env.addr,
            "/admin/org-settings",
            Some(&staff),
            json!({
                "monthly_allowance_cents": 1,
                "mode": "enforce",
                "reminder_at_pct": 50,
                "grace_days": 1,
            })
        )
        .await
        .status(),
        403,
        "staff cannot save settings"
    );

    // The staff list now shows one Admin and one Staff.
    let people: Value = get(env.addr, "/admin/people", Some(&admin))
        .await
        .json()
        .await
        .unwrap();
    let rows = people.as_array().unwrap();
    let sam = rows
        .iter()
        .find(|row| row["email"] == "sam@test.example")
        .expect("staff listed");
    assert_eq!(sam["role"], "staff");
    assert_eq!(sam["staff_role"], "staff");
}
