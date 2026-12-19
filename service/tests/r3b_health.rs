//! Redesign step R3b: System status, email alerts and backups.
//!
//! A stub LUCID server answers the control API, a tiny in-process SMTP server
//! catches alert email, and the real PostgreSQL tools make and restore dumps of
//! a throwaway test database. No test touches a live database, a real mail
//! server or a provider on the network.

mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use common::{closed_provider_url, env_var, fresh_database, serve, state};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use towncompute_service::health::{self, HealthPart, HealthReport, PartState};
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const STATUS_JSON: &str = include_str!("fixtures/lucid/status.json");
const MODELS_JSON: &str = include_str!("fixtures/lucid/models.json");

/// A per-run folder under the system temp directory, so the backup tests do
/// not depend on a Windows-only path or write into the checkout on Linux CI.
fn backup_root() -> PathBuf {
    std::env::temp_dir().join("towncompute-r3b-backups")
}

// ---------------------------------------------------------------------------
// A small LUCID control stub
// ---------------------------------------------------------------------------

struct StubState {
    token: String,
    requests: Mutex<Vec<String>>,
}

#[derive(Clone)]
struct Stub {
    addr: SocketAddr,
    state: Arc<StubState>,
}

impl Stub {
    fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }
}

async fn stub_dispatch(
    State(stub): State<Arc<StubState>>,
    method: Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> Response {
    let path = uri.path().to_string();
    stub.requests
        .lock()
        .unwrap()
        .push(format!("{method} {path}"));
    let host_ok = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(|host| host.starts_with("127.0.0.1") || host.starts_with("localhost"))
        .unwrap_or(false);
    if !host_ok {
        return StatusCode::FORBIDDEN.into_response();
    }
    let authorized = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(|value| value == format!("Bearer {}", stub.token))
        .unwrap_or(false);
    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let body = match path.as_str() {
        "/api/lucid/status" => STATUS_JSON,
        "/api/lucid/models" => MODELS_JSON,
        "/api/lucid/cluster" => r#"{"enrolled_peers":[],"connected_peers":[]}"#,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let value: Value = serde_json::from_str(body).expect("fixture json");
    axum::Json(value).into_response()
}

async fn stub_lucid(token: &str) -> Stub {
    let state = Arc::new(StubState {
        token: token.to_string(),
        requests: Mutex::new(Vec::new()),
    });
    let app = Router::new()
        .fallback(stub_dispatch)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub");
    let addr = listener.local_addr().expect("stub addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("stub serve");
    });
    Stub { addr, state }
}

// ---------------------------------------------------------------------------
// A tiny SMTP server: enough of ESMTP for lettre with no TLS and no auth.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FakeSmtp {
    addr: SocketAddr,
    messages: Arc<Mutex<Vec<String>>>,
}

impl FakeSmtp {
    fn messages(&self) -> Vec<String> {
        self.messages.lock().unwrap().clone()
    }
}

async fn fake_smtp() -> FakeSmtp {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind smtp");
    let addr = listener.local_addr().expect("smtp addr");
    let messages = Arc::new(Mutex::new(Vec::new()));
    let store = messages.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let store = store.clone();
            tokio::spawn(async move {
                let _ = smtp_session(socket, store).await;
            });
        }
    });
    FakeSmtp { addr, messages }
}

async fn smtp_session(
    socket: tokio::net::TcpStream,
    messages: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let (read, mut write) = socket.into_split();
    let mut reader = BufReader::new(read);
    write.write_all(b"220 fake-smtp ready\r\n").await?;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let upper = line.trim_end().to_ascii_uppercase();
        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            write
                .write_all(b"250-fake-smtp\r\n250 SIZE 10485760\r\n")
                .await?;
        } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
            write.write_all(b"250 OK\r\n").await?;
        } else if upper == "DATA" {
            write
                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                .await?;
            let mut message = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await? == 0 {
                    break;
                }
                if line.trim_end() == "." {
                    break;
                }
                message.push_str(&line);
            }
            messages.lock().unwrap().push(message);
            write.write_all(b"250 OK queued\r\n").await?;
        } else if upper == "QUIT" {
            write.write_all(b"221 Bye\r\n").await?;
            return Ok(());
        } else {
            write.write_all(b"250 OK\r\n").await?;
        }
    }
}

// ---------------------------------------------------------------------------
// Test environment
// ---------------------------------------------------------------------------

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    db_name: String,
    stub: Stub,
    app_state: towncompute_service::AppState,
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

fn pg_bin_dir() -> String {
    if let Ok(value) = std::env::var("TOWNCOMPUTE_PG_BIN_DIR") {
        if !value.trim().is_empty() {
            return value;
        }
    }
    if let Some(dir) = pg_bin_dir_on_path() {
        return dir;
    }
    let known = PathBuf::from(r"C:\dev\tc-build\pgtest\pkg\bin");
    assert!(
        known.join("pg_dump.exe").is_file(),
        "set TOWNCOMPUTE_PG_BIN_DIR to the PostgreSQL bin folder"
    );
    known.to_string_lossy().to_string()
}

fn pg_bin_dir_on_path() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for entry in std::env::split_paths(&path) {
        for name in ["pg_dump", "pg_dump.exe"] {
            if entry.join(name).is_file() {
                return Some(entry.to_string_lossy().to_string());
            }
        }
    }
    None
}

async fn init() -> TestEnv {
    dotenvy::dotenv().ok();
    std::env::set_var("TOWNCOMPUTE_PG_BIN_DIR", pg_bin_dir());
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, db_url) = fresh_database(&test_url).await;

    let token = format!("r3b-control-token-{}", Uuid::new_v4());
    let token_file = std::env::temp_dir().join(format!(
        "towncompute-r3b-control-token-{}.txt",
        std::process::id()
    ));
    std::fs::write(&token_file, &token).expect("write control token file");
    std::env::set_var("TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE", &token_file);

    let stub = stub_lucid(&token).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(stub.url())
        .execute(&pool)
        .await
        .expect("point lucid at the stub");

    let mut app_state = state(&pool, &stub.url());
    app_state.database_url = Some(db_url.clone());
    let addr = serve(app_state.clone()).await;
    let db_name = db_url
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
        .to_string();

    TestEnv {
        addr,
        db_url,
        db_name,
        stub,
        app_state,
    }
}

async fn pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to test database")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn set_cookie(response: &reqwest::Response) -> String {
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

/// Put every setting this file touches back to a known state.
async fn reset(env: &TestEnv, pool: &PgPool) {
    sqlx::query(
        "TRUNCATE people, alert_events, backups, overflow_providers, daily_metrics \
         RESTART IDENTITY CASCADE",
    )
    .execute(pool)
    .await
    .expect("clear tables");
    sqlx::query(
        "UPDATE org_settings SET lucid_base_url = $1, member_model = NULL, \
             local_only = false, monthly_allowance_cents = 0, mode = 'report_only', \
             grace_days = 3, reminder_at_pct = 80, keep_chat_history = true, \
             chat_retention_days = NULL, \
             smtp_host = NULL, smtp_port = NULL, smtp_security = NULL, \
             smtp_username = NULL, smtp_password_ciphertext = NULL, \
             smtp_password_nonce = NULL, smtp_from_address = NULL, \
             smtp_from_name = NULL, email_last_ok_at = NULL, email_last_error = NULL, \
             email_last_error_at = NULL, backup_folder = NULL, \
             backup_keep_days = 14, backup_daily_time = '02:30', backup_enabled = true \
         WHERE id",
    )
    .bind(env.stub.url())
    .execute(pool)
    .await
    .expect("reset settings");
}

/// A domain no rule treats as a test domain, so alert mail is not skipped.
/// Nothing leaves the machine: every mail goes to the in-process fake SMTP.
const ALERT_TEST_DOMAIN: &str = "alerttest.towncompute.dev";

async fn seed_admin(env: &TestEnv, pool: &PgPool) -> String {
    let email = format!("admin-{}@{ALERT_TEST_DOMAIN}", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Admin", password)
        .await
        .expect("create admin");
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "admin login");
    set_cookie(&response)
}

async fn seed_member(env: &TestEnv, admin_cookie: &str) -> String {
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, admin_cookie)
        .json(&json!({ "email": email, "display_name": "Test Member" }))
        .send()
        .await
        .expect("invite member");
    assert_eq!(invite.status(), 201);
    let token = invite.json::<Value>().await.expect("invite json")["token"]
        .as_str()
        .expect("token")
        .to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": token, "name": "Test Member", "password": "member password" }))
        .send()
        .await
        .expect("accept invite");
    assert_eq!(accepted.status(), 200);
    set_cookie(&accepted)
}

async fn get_json(env: &TestEnv, path: &str, cookie: &str) -> (StatusCode, Value) {
    let response = client()
        .get(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

async fn send_json(
    env: &TestEnv,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = client()
        .request(method, format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("request");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

fn part<'a>(report: &'a Value, key: &str) -> &'a Value {
    report["parts"]
        .as_array()
        .expect("parts")
        .iter()
        .find(|part| part["key"] == key)
        .unwrap_or_else(|| panic!("part {key} missing from {report}"))
}

async fn configure_email(env: &TestEnv, cookie: &str, smtp: &FakeSmtp) {
    let (status, body) = send_json(
        env,
        Method::PUT,
        "/admin/email-settings",
        cookie,
        json!({
            "server": "127.0.0.1",
            "port": smtp.addr.port(),
            "security": "none",
            "username": null,
            "password": null,
            "from_address": "ai@example.test",
            "from_name": "Test Organization",
        }),
    )
    .await;
    assert_eq!(status, 200, "save email settings: {body}");
}

fn password_from_url(url: &str) -> String {
    let userinfo = url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('@').next())
        .unwrap_or_default();
    userinfo
        .split_once(':')
        .map(|(_, password)| password.to_string())
        .unwrap_or_default()
}

fn fresh_folder(label: &str) -> String {
    let folder = backup_root().join(format!("test-{label}-{}", Uuid::new_v4().simple()));
    let path = folder.as_path();
    if path.exists() {
        std::fs::remove_dir_all(path).ok();
    }
    std::fs::create_dir_all(path).expect("create test backup folder");
    folder.to_string_lossy().into_owned()
}

async fn save_backup_settings(env: &TestEnv, cookie: &str, folder: &str) -> Value {
    let (status, body) = send_json(
        env,
        Method::PUT,
        "/admin/backups/settings",
        cookie,
        json!({
            "folder": folder,
            "keep_days": 14,
            "daily_time": "02:30",
            "enabled": true,
        }),
    )
    .await;
    assert_eq!(status, 200, "save backup settings: {body}");
    body
}

// ---------------------------------------------------------------------------
// System status
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn health_reports_every_part_in_plain_words() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, report) = get_json(env, "/admin/health", &admin).await;
    assert_eq!(status, 200, "health: {report}");
    assert!(report["checked_at"].is_string());
    assert_eq!(report["overall"], "warning", "unset things are warnings");

    assert_eq!(part(&report, "database")["state"], "ok");
    assert_eq!(part(&report, "ai")["state"], "ok");
    assert!(part(&report, "ai")["message"]
        .as_str()
        .unwrap_or_default()
        .contains("phi4-mini"));
    assert_eq!(part(&report, "email")["state"], "warning");
    assert_eq!(part(&report, "backups")["state"], "warning");
    assert_eq!(part(&report, "https")["state"], "warning");
    assert!(part(&report, "https")["message"]
        .as_str()
        .unwrap_or_default()
        .contains("cannot connect safely"));
    assert_eq!(part(&report, "providers")["state"], "warning");
    // Free space depends on the machine running the tests, so accept either
    // healthy state; the point here is the plain wording.
    assert!(matches!(
        part(&report, "disk")["state"].as_str(),
        Some("ok" | "warning")
    ));
    assert!(part(&report, "disk")["message"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase()
        .contains("free space"));

    // The stub saw a GET on the control API with the real token.
    assert!(env
        .stub
        .state
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|line| line.contains("/api/lucid/status")));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_dead_ai_service_is_a_problem() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(format!(
            "{}/v1",
            closed_provider_url().trim_end_matches("/v1")
        ))
        .execute(&pool)
        .await
        .expect("point at a closed port");

    let (status, report) = get_json(env, "/admin/health", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(part(&report, "ai")["state"], "problem");
    assert_eq!(
        part(&report, "ai")["message"],
        "The AI service on this computer is not answering."
    );
    assert_eq!(report["overall"], "problem");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn members_and_guests_get_403_from_health() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let member = seed_member(env, &admin).await;

    let (status, _) = get_json(env, "/admin/health", &member).await;
    assert_eq!(status, 403, "a member may not read system status");
    let (status, _) = get_json(env, "/admin/alerts", &member).await;
    assert_eq!(status, 403);
    let (status, _) = get_json(env, "/admin/backups", &member).await;
    assert_eq!(status, 403);
    let (status, _) = send_json(env, Method::POST, "/admin/backups/run", &member, json!({})).await;
    assert_eq!(status, 403);
}

// ---------------------------------------------------------------------------
// Alerts
// ---------------------------------------------------------------------------

fn report_with(key: &str, name: &str, state: PartState, message: &str) -> HealthReport {
    HealthReport {
        overall: state,
        checked_at: chrono::Utc::now(),
        parts: vec![HealthPart {
            key: key.to_string(),
            name: name.to_string(),
            state,
            message: message.to_string(),
            detail: None,
            link: None,
        }],
    }
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_alert_is_emailed_once_when_it_breaks_and_once_when_it_is_fixed() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let smtp = fake_smtp().await;
    let admin = seed_admin(env, &pool).await;
    configure_email(env, &admin, &smtp).await;

    let broken = report_with(
        "database",
        "Database",
        PartState::Problem,
        "The database is not answering.",
    );
    let events = health::process_alerts(&env.app_state, &broken).await;
    assert_eq!(events.len(), 1, "a new problem is recorded");
    assert!(events[0].emailed, "the problem was emailed");
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "exactly one alert email");
    assert!(
        messages[0].contains("needs attention"),
        "got {}",
        messages[0]
    );
    assert!(messages[0].contains("To: "), "an admin address is set");

    // The same problem inside six hours is not emailed again.
    health::process_alerts(&env.app_state, &broken).await;
    assert_eq!(smtp.messages().len(), 1, "no repeat inside six hours");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM alert_events")
        .fetch_one(&pool)
        .await
        .expect("alert count");
    assert_eq!(rows, 1, "no duplicate event either");

    // A fix sends one "working again" email and records an ok event.
    let fixed = report_with(
        "database",
        "Database",
        PartState::Ok,
        "The database is working.",
    );
    let events = health::process_alerts(&env.app_state, &fixed).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].state, "ok");
    assert!(events[0].emailed);
    let messages = smtp.messages();
    assert_eq!(messages.len(), 2, "one fixed email");
    assert!(messages[1].contains("working again"), "got {}", messages[1]);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_warning_after_a_fix_is_recorded_but_not_emailed() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let smtp = fake_smtp().await;
    let admin = seed_admin(env, &pool).await;
    configure_email(env, &admin, &smtp).await;

    let warning = report_with(
        "disk",
        "Disk space",
        PartState::Warning,
        "Free space is getting low.",
    );
    let fixed = report_with("disk", "Disk space", PartState::Ok, "Plenty of free space.");
    health::process_alerts(&env.app_state, &warning).await;
    health::process_alerts(&env.app_state, &fixed).await;
    assert_eq!(smtp.messages().len(), 2, "one warning and one fixed mail");

    // It flips back to warning soon after: recorded, not mailed.
    let events = health::process_alerts(&env.app_state, &warning).await;
    assert_eq!(events.len(), 1, "the flip is recorded");
    assert_eq!(events[0].state, "warning");
    assert!(!events[0].emailed, "but no second warning mail");
    assert_eq!(smtp.messages().len(), 2, "still two mails");

    // A problem still mails at once.
    let problem = report_with(
        "disk",
        "Disk space",
        PartState::Problem,
        "There is very little free space left.",
    );
    let events = health::process_alerts(&env.app_state, &problem).await;
    assert!(events[0].emailed, "a problem is never held back");
    assert_eq!(smtp.messages().len(), 3);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn alert_mail_skips_reserved_test_addresses() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let smtp = fake_smtp().await;
    let admin = seed_admin(env, &pool).await;
    configure_email(env, &admin, &smtp).await;

    // A second admin whose address can never receive mail.
    let reserved = format!("reserved-{}@example.test", Uuid::new_v4());
    create_staff(&pool, &reserved, "Reserved", "correct horse battery staple")
        .await
        .expect("create reserved admin");

    let broken = report_with(
        "database",
        "Database",
        PartState::Problem,
        "The database is not answering.",
    );
    let events = health::process_alerts(&env.app_state, &broken).await;
    assert_eq!(events.len(), 1);
    assert!(events[0].emailed, "the real admin is still mailed");

    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "exactly one mail, not one per admin");
    assert!(
        !messages[0].contains(&reserved),
        "the reserved test address is skipped: {}",
        messages[0]
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_long_problem_is_emailed_again_after_six_hours() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let smtp = fake_smtp().await;
    let admin = seed_admin(env, &pool).await;
    configure_email(env, &admin, &smtp).await;

    let broken = report_with(
        "disk",
        "Disk space",
        PartState::Problem,
        "There is very little free space left.",
    );
    health::process_alerts(&env.app_state, &broken).await;
    assert_eq!(smtp.messages().len(), 1);

    // Pretend the first reminder went out seven hours ago.
    sqlx::query("UPDATE alert_events SET created_at = now() - interval '7 hours'")
        .execute(&pool)
        .await
        .expect("backdate the event");
    health::process_alerts(&env.app_state, &broken).await;
    assert_eq!(smtp.messages().len(), 2, "one reminder after six hours");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_alert_is_recorded_but_not_emailed_when_email_is_not_set_up() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let _admin = seed_admin(env, &pool).await;

    let broken = report_with(
        "backups",
        "Backups",
        PartState::Problem,
        "The last backup did not finish.",
    );
    let events = health::process_alerts(&env.app_state, &broken).await;
    assert_eq!(events.len(), 1);
    assert!(!events[0].emailed, "no email without a mail server");

    let (status, alerts) = get_json(env, "/admin/alerts", &_admin).await;
    assert_eq!(status, 200);
    assert_eq!(alerts.as_array().expect("alerts").len(), 1);
    assert_eq!(alerts[0]["part"], "backups");
    assert_eq!(alerts[0]["emailed"], false);
}

// ---------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn back_up_now_writes_a_dump_the_tools_can_read() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let folder = fresh_folder("run");
    save_backup_settings(env, &admin, &folder).await;

    let (status, row) = send_json(env, Method::POST, "/admin/backups/run", &admin, json!({})).await;
    assert_eq!(status, 200, "backup run: {row}");
    assert_eq!(row["ok"], true, "backup succeeded: {row}");
    let file_name = row["file_name"].as_str().expect("file name");
    assert!(
        file_name.starts_with("towncompute-") && file_name.ends_with(".dump"),
        "got {file_name}"
    );
    let path = Path::new(&folder).join(file_name);
    let bytes = std::fs::read(&path).expect("dump file exists");
    assert!(bytes.len() > 100, "the dump has content");
    assert_eq!(&bytes[..5], b"PGDMP", "pg_dump custom format");
    assert!(row["size_bytes"].as_i64().unwrap_or(0) > 0);

    // The list shows it, and the health page now says the backups are fine.
    let (status, list) = get_json(env, "/admin/backups", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(list.as_array().expect("list").len(), 1);
    let (_, report) = get_json(env, "/admin/health", &admin).await;
    assert_eq!(part(&report, "backups")["state"], "ok");
    // The password never reaches a response.
    let password = password_from_url(&env.db_url);
    if !password.is_empty() {
        assert!(!row.to_string().contains(&password));
        assert!(!report.to_string().contains(&password));
    }

    // A second backup a second later has a different name and both are listed.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let (_, second) = send_json(env, Method::POST, "/admin/backups/run", &admin, json!({})).await;
    assert_eq!(second["ok"], true);
    assert_ne!(second["file_name"], row["file_name"]);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn retention_deletes_only_files_this_module_wrote() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let _pool = pool(env).await;

    let folder = fresh_folder("retention");
    let old_backup = Path::new(&folder).join("towncompute-20200101-000000.dump");
    let other_dump = Path::new(&folder).join("towncompute-notes.dump");
    let near_miss = Path::new(&folder).join("towncompute-20200101-000000.dump.bak");
    let recent = Path::new(&folder).join("towncompute-29990101-000000.dump");
    for path in [&old_backup, &other_dump, &near_miss, &recent] {
        std::fs::write(path, b"x").expect("write test file");
    }

    let removed = towncompute_service::backups::cleanup(&folder, 14)
        .await
        .expect("cleanup");
    assert_eq!(
        removed,
        vec!["towncompute-20200101-000000.dump".to_string()]
    );
    assert!(!old_backup.exists(), "the old backup is gone");
    assert!(other_dump.exists(), "a file with another name stays");
    assert!(near_miss.exists(), "a near miss stays");
    assert!(recent.exists(), "a recent backup stays");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn check_restores_into_a_throwaway_database_and_drops_it() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    let folder = fresh_folder("check");
    save_backup_settings(env, &admin, &folder).await;

    let (status, row) = send_json(env, Method::POST, "/admin/backups/run", &admin, json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(row["ok"], true);
    let id = row["id"].as_str().expect("id");

    let (status, result) = send_json(
        env,
        Method::POST,
        &format!("/admin/backups/{id}/check"),
        &admin,
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "check: {result}");
    assert_eq!(result["ok"], true);
    assert_eq!(
        result["people"].as_i64().unwrap_or(-1),
        1,
        "the admin is in the backup"
    );
    assert!(result["message"]
        .as_str()
        .unwrap_or_default()
        .contains("This backup works: 1 person, 0 chats"));

    // Only the database this check created matters. Another test run may make
    // its own restore-check database at the same time; looking at all of them
    // made this test fail.
    let created = result["check_database"]
        .as_str()
        .expect("the check reports the database it created");
    assert!(
        created.starts_with("towncompute_restore_check_"),
        "unexpected name {created}"
    );
    let still_there: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM pg_database WHERE datname = $1")
            .bind(created)
            .fetch_optional(&pool)
            .await
            .expect("look for the restore-check database");
    assert!(
        still_there.is_none(),
        "the restore-check database was dropped"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_restore_command_refuses_an_existing_database() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let _pool = pool(env).await;

    let file = std::env::temp_dir().join(format!("r3b-restore-{}.dump", Uuid::new_v4()));
    std::fs::write(&file, b"not a real dump").expect("write file");
    let error =
        towncompute_service::backups::restore_into_new_database(&env.db_url, &file, &env.db_name)
            .await
            .expect_err("restoring into an existing database is refused");
    assert!(
        error.contains("already exists"),
        "plain refusal, got {error}"
    );

    // A name that is not a plain lowercase identifier is refused too.
    let error = towncompute_service::backups::restore_into_new_database(
        &env.db_url,
        &file,
        "Bad Name; DROP TABLE people",
    )
    .await
    .expect_err("a bad name is refused");
    assert!(error.contains("lowercase letters"), "got {error}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn backup_failure_is_recorded_and_says_why() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(env, &pool).await;
    let admin = seed_admin(env, &pool).await;
    // A folder below a file cannot be created.
    let blocker = std::env::temp_dir().join(format!("r3b-blocker-{}", Uuid::new_v4()));
    std::fs::write(&blocker, b"x").expect("write blocker");
    save_backup_settings(env, &admin, &blocker.to_string_lossy()).await;

    let (status, body) =
        send_json(env, Method::POST, "/admin/backups/run", &admin, json!({})).await;
    assert_eq!(status, 400, "an unusable folder is refused: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("backup folder could not be made"));
}

// ---------------------------------------------------------------------------
// HTTPS status follows the wizard's choice
// ---------------------------------------------------------------------------

/// Write a PEM pair under a fresh temp folder and return the two paths.
fn write_cert_pair(params: rcgen::CertificateParams, label: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("r3b-{label}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("make cert folder");
    let key = rcgen::KeyPair::generate().expect("key");
    let cert = params.self_signed(&key).expect("certificate");
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, cert.pem()).expect("write cert");
    std::fs::write(&key_path, key.serialize_pem()).expect("write key");
    (cert_path, key_path)
}

#[tokio::test]
async fn https_status_says_none_and_links_to_the_wizard() {
    let part = health::https_part_for(
        &towncompute_service::TlsChoice::None,
        &towncompute_service::TlsChoice::None,
        false,
        None,
    )
    .await;
    assert_eq!(part.state, PartState::Warning);
    assert!(
        part.message.contains("cannot connect safely"),
        "{}",
        part.message
    );
    let link = part.link.expect("a link to the wizard");
    assert_eq!(link.href, "/setup");
}

#[tokio::test]
async fn https_status_names_a_test_certificate() {
    let dir = std::env::temp_dir().join(format!("r3b-test-cert-{}", Uuid::new_v4()));
    let info = towncompute_service::wizard::generate_self_signed("localhost", &dir)
        .expect("test certificate");
    let running = towncompute_service::TlsChoice::Custom {
        cert: PathBuf::from(info.cert_path),
        key: PathBuf::from(info.key_path),
    };
    let part = health::https_part_for(&running, &running, false, None).await;
    assert_eq!(part.state, PartState::Warning);
    assert!(
        part.message.contains("test certificate"),
        "{}",
        part.message
    );
    assert!(health::is_test_certificate(
        &std::fs::read_to_string(running.files().unwrap().0).unwrap()
    ));
}

#[tokio::test]
async fn https_status_accepts_a_real_certificate() {
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).expect("params");
    params.not_after = rcgen::date_time_ymd(2030, 6, 1);
    let (cert, key) = write_cert_pair(params, "real-cert");
    let running = towncompute_service::TlsChoice::Custom { cert, key };
    let part = health::https_part_for(&running, &running, false, None).await;
    assert_eq!(part.state, PartState::Ok);
    assert!(
        part.message
            .contains("Members connect over HTTPS. Certificate valid until"),
        "{}",
        part.message
    );
    assert!(part.message.contains("2030-06-01"), "{}", part.message);
}

#[tokio::test]
async fn https_status_warns_when_a_restart_is_needed() {
    let running = towncompute_service::TlsChoice::None;
    let saved = towncompute_service::TlsChoice::SelfSigned {
        cert: PathBuf::from("cert.pem"),
        key: PathBuf::from("key.pem"),
    };
    let part = health::https_part_for(&running, &saved, false, None).await;
    assert_eq!(part.state, PartState::Warning);
    assert!(
        part.message.contains("New HTTPS settings are saved"),
        "{}",
        part.message
    );

    // The environment wins, so a saved change is not a pending restart.
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).expect("params");
    params.not_after = rcgen::date_time_ymd(2030, 6, 1);
    let (cert, key) = write_cert_pair(params, "env-cert");
    let running = towncompute_service::TlsChoice::Custom { cert, key };
    let part =
        health::https_part_for(&running, &towncompute_service::TlsChoice::None, true, None).await;
    assert_eq!(part.state, PartState::Ok);
}
