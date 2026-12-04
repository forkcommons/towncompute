//! "Report a problem": members, guests and staff can report from inside the
//! product; staff list and close the reports; admins get a batched email.
//!
//! A tiny in-process SMTP server stands in for the mail relay. No test touches
//! a real mail server.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use common::{closed_provider_url, env_var, fresh_database, serve, state};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

/// Wait up to `seconds` for at least `count` messages to arrive.
async fn wait_for_messages(smtp: &FakeSmtp, count: usize, seconds: u64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while smtp.messages().len() < count {
        if std::time::Instant::now() >= deadline {
            panic!(
                "expected {count} emails, got {} after {seconds}s",
                smtp.messages().len()
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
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
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, db_url) = fresh_database(&test_url).await;
    let app_state = state(&pool, &closed_provider_url());
    let addr = serve(app_state).await;
    TestEnv { addr, db_url }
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

async fn reset(pool: &PgPool) {
    sqlx::query("TRUNCATE people, problem_reports RESTART IDENTITY CASCADE")
        .execute(pool)
        .await
        .expect("clear tables");
    sqlx::query(
        "UPDATE org_settings SET \
             smtp_host = NULL, smtp_port = NULL, smtp_security = NULL, \
             smtp_username = NULL, smtp_password_ciphertext = NULL, \
             smtp_password_nonce = NULL, smtp_from_address = NULL, \
             smtp_from_name = NULL, email_last_ok_at = NULL, email_last_error = NULL, \
             email_last_error_at = NULL, reports_email_at = NULL \
         WHERE id",
    )
    .execute(pool)
    .await
    .expect("reset settings");
}

static ADMIN_EMAIL: Mutex<String> = Mutex::new(String::new());

async fn seed_admin(env: &TestEnv, pool: &PgPool) -> String {
    let email = format!("admin-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Admin", password)
        .await
        .expect("create admin");
    *ADMIN_EMAIL.lock().unwrap() = email.clone();
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "admin login");
    set_cookie(&response)
}

async fn seed_member(env: &TestEnv, admin_cookie: &str) -> (String, String) {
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
        .json(&json!({
            "token": token,
            "name": "Test Member",
            "password": "member password"
        }))
        .send()
        .await
        .expect("accept invite");
    assert_eq!(accepted.status(), 200);
    (set_cookie(&accepted), email)
}

async fn seed_guest(env: &TestEnv, admin_cookie: &str) -> String {
    let created = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, admin_cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("create guest invite");
    assert_eq!(created.status(), 200);
    let code = created.json::<Value>().await.expect("guest json")["code"]
        .as_str()
        .expect("code")
        .to_string();
    let redeemed = client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({
            "code": code,
            "name": "Test Guest",
            "email": format!("guest-{}@example.test", Uuid::new_v4())
        }))
        .send()
        .await
        .expect("redeem guest invite");
    assert_eq!(redeemed.status(), 200, "guest redeem");
    set_cookie(&redeemed)
}

async fn post_report(env: &TestEnv, cookie: &str, message: &str) -> (reqwest::StatusCode, Value) {
    let response = client()
        .post(format!("http://{}/feedback", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .header(reqwest::header::USER_AGENT, "TestBrowser/1.0")
        .json(&json!({ "page": "/chat", "message": message, "contact_ok": true }))
        .send()
        .await
        .expect("report");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

async fn get_json(env: &TestEnv, path: &str, cookie: &str) -> (reqwest::StatusCode, Value) {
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

async fn post_done(env: &TestEnv, cookie: &str, id: &str) -> (reqwest::StatusCode, Value) {
    let response = client()
        .post(format!("http://{}/admin/reports/{id}/done", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("mark done");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

async fn configure_email(env: &TestEnv, cookie: &str, smtp: &FakeSmtp) {
    let (status, body) = {
        let response = client()
            .put(format!("http://{}/admin/email-settings", env.addr))
            .header(reqwest::header::COOKIE, cookie)
            .json(&json!({
                "server": "127.0.0.1",
                "port": smtp.addr.port(),
                "security": "none",
                "username": null,
                "password": null,
                "from_address": "towncompute@example.test",
                "from_name": "TownCompute"
            }))
            .send()
            .await
            .expect("save email settings");
        let status = response.status();
        let body = response.json::<Value>().await.unwrap_or(Value::Null);
        (status, body)
    };
    assert_eq!(status, 200, "email settings saved: {body}");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn members_guests_and_staff_can_report_but_signed_out_people_cannot() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let admin = seed_admin(env, &pool).await;
    let (member, _) = seed_member(env, &admin).await;
    let guest = seed_guest(env, &admin).await;

    for (cookie, role) in [(&admin, "staff"), (&member, "member"), (&guest, "guest")] {
        let (status, body) = post_report(env, cookie, "The answer stopped halfway.").await;
        assert_eq!(status, 201, "{role} can report: {body}");
    }

    let (status, _) = post_report(env, "", "No session here.").await;
    assert_eq!(status, 401, "signed-out people cannot report");

    // The service adds the version, the user agent and the person's role; the
    // message is stored exactly as typed (without surrounding space).
    #[derive(sqlx::FromRow)]
    struct StoredReport {
        role: String,
        app_version: Option<String>,
        user_agent: Option<String>,
        contact_ok: bool,
        message: Option<String>,
    }
    let rows: Vec<StoredReport> = sqlx::query_as(
        "SELECT role, app_version, user_agent, contact_ok, \
                    left(message, 40) AS message \
             FROM problem_reports ORDER BY created_at",
    )
    .fetch_all(&pool)
    .await
    .expect("read reports");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].role, "staff");
    assert_eq!(rows[1].role, "member");
    assert_eq!(rows[2].role, "guest");
    for row in &rows {
        assert_eq!(row.app_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(row.user_agent.as_deref(), Some("TestBrowser/1.0"));
        assert!(row.contact_ok, "contact_ok is kept");
        assert_eq!(row.message.as_deref(), Some("The answer stopped halfway."));
    }
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn empty_and_too_long_reports_are_refused() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = post_report(env, &admin, "   ").await;
    assert_eq!(status, 400, "an empty report is refused: {body}");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("what went wrong"));

    let long = "x".repeat(2001);
    let (status, body) = post_report(env, &admin, &long).await;
    assert_eq!(status, 400, "a too-long report is refused: {body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("2,000"));

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM problem_reports")
        .fetch_one(&pool)
        .await
        .expect("count reports");
    assert_eq!(count, 0, "nothing was saved");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn one_person_may_send_ten_reports_an_hour() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let admin = seed_admin(env, &pool).await;
    let (member, _) = seed_member(env, &admin).await;

    for n in 0..10 {
        let (status, body) = post_report(env, &member, &format!("Report {n}")).await;
        assert_eq!(status, 201, "report {n}: {body}");
    }
    let (status, body) = post_report(env, &member, "One too many").await;
    assert_eq!(
        status, 429,
        "the eleventh report in an hour is refused: {body}"
    );
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("Please try again later"));

    // The limit is per person: staff are not blocked by a member's reports.
    let (status, _) = post_report(env, &admin, "Admin report").await;
    assert_eq!(status, 201);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn staff_list_and_close_reports_while_members_cannot() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let admin = seed_admin(env, &pool).await;
    let (member, member_email) = seed_member(env, &admin).await;

    let (status, _) = post_report(env, &member, "The Send button did nothing.").await;
    assert_eq!(status, 201);

    let (status, body) = get_json(env, "/admin/reports", &member).await;
    assert_eq!(status, 403, "a member cannot list reports: {body}");
    let (status, _) = get_json(env, "/admin/reports/open-count", &member).await;
    assert_eq!(status, 403);

    let (status, body) = get_json(env, "/admin/reports", &admin).await;
    assert_eq!(status, 200);
    assert_eq!(body["open"], 1);
    let reports = body["reports"].as_array().expect("reports");
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report["message"], "The Send button did nothing.");
    assert_eq!(report["page"], "/chat");
    assert_eq!(report["role"], "member");
    assert_eq!(report["display_name"], "Test Member");
    assert_eq!(report["status"], "open");
    // The member's email address is never in the staff list.
    assert!(!body.to_string().contains(&member_email));

    let id = report["id"].as_str().expect("report id").to_string();
    let (status, closed) = post_done(env, &admin, &id).await;
    assert_eq!(status, 200, "mark done: {closed}");
    assert_eq!(closed["status"], "done");
    assert!(closed["done_at"].is_string());

    let (_, body) = get_json(env, "/admin/reports/open-count", &admin).await;
    assert_eq!(body["open"], 0);

    let (status, _) = post_done(env, &admin, &Uuid::new_v4().to_string()).await;
    assert_eq!(status, 404, "an unknown report is not found");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admins_get_one_summary_email_per_quarter_hour() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let smtp = fake_smtp().await;
    let admin = seed_admin(env, &pool).await;
    let (member, member_email) = seed_member(env, &admin).await;
    configure_email(env, &admin, &smtp).await;

    let (status, _) = post_report(env, &member, "First problem: the page froze.").await;
    assert_eq!(status, 201);
    let (status, _) = post_report(env, &member, "Second problem: a link was wrong.").await;
    assert_eq!(status, 201);

    wait_for_messages(&smtp, 1, 10).await;
    // Give a would-be second email time to arrive.
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "one email for two reports");
    let email = &messages[0];
    assert!(email.contains("First problem: the page froze."), "{email}");
    assert!(
        email.contains("Second problem: a link was wrong."),
        "{email}"
    );
    let admin_email = ADMIN_EMAIL.lock().unwrap().clone();
    assert!(email.contains(&admin_email), "sent to the admin: {email}");
    assert!(
        !email.contains(&member_email),
        "not to the reporting member"
    );

    // A third report inside the window adds no email.
    let (status, _) = post_report(env, &member, "Third problem.").await;
    assert_eq!(status, 201);
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    assert_eq!(
        smtp.messages().len(),
        1,
        "no second email inside 15 minutes"
    );

    // Once the window has passed, a new report sends one more summary. Age
    // both the timestamp and the older reports, as twenty minutes would.
    sqlx::query("UPDATE org_settings SET reports_email_at = now() - interval '20 minutes'")
        .execute(&pool)
        .await
        .expect("age the email timestamp");
    sqlx::query(
        "UPDATE problem_reports SET created_at = now() - interval '30 minutes' \
         WHERE message <> 'Fourth problem.'",
    )
    .execute(&pool)
    .await
    .expect("age the older reports");
    let (status, _) = post_report(env, &member, "Fourth problem.").await;
    assert_eq!(status, 201);
    wait_for_messages(&smtp, 2, 10).await;
    let messages = smtp.messages();
    assert_eq!(messages.len(), 2, "one email after the window");
    assert!(messages[1].contains("Fourth problem."), "{}", messages[1]);
    assert!(
        !messages[1].contains("First problem"),
        "the second summary carries only new reports"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn reports_are_saved_even_when_email_is_not_set_up() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset(&pool).await;
    let admin = seed_admin(env, &pool).await;

    let (status, body) = post_report(env, &admin, "No email is configured.").await;
    assert_eq!(status, 201, "{body}");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM problem_reports")
        .fetch_one(&pool)
        .await
        .expect("count reports");
    assert_eq!(count, 1);
    let last: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT reports_email_at FROM org_settings WHERE id")
            .fetch_one(&pool)
            .await
            .expect("read timestamp");
    assert!(last.is_none(), "no email window is claimed");
}
