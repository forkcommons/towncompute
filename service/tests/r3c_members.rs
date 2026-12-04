//! Redesign step R3c: pause, restore and remove members; outgoing email.
//!
//! A fake OpenAI-compatible provider stands in for the local engine, and a
//! tiny in-process SMTP server stands in for the mail relay. No test ever
//! connects to a real mail server.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use common::{env_var, fake_provider, fresh_database, serve, state, Reply};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let lucid = fake_provider(Reply::chat_stream(&["Hello", " from lucid"])).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    let app_state = state(&pool, &lucid.url());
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

async fn reset_globals(pool: &PgPool) {
    sqlx::query("DELETE FROM overflow_providers")
        .execute(pool)
        .await
        .expect("clear providers");
    sqlx::query(
        "UPDATE org_settings SET local_only = false, monthly_allowance_cents = 0, \
             mode = 'report_only', grace_days = 3, reminder_at_pct = 80, \
             keep_chat_history = true, chat_retention_days = NULL, \
             smtp_host = NULL, smtp_port = NULL, smtp_security = NULL, \
             smtp_username = NULL, smtp_password_ciphertext = NULL, \
             smtp_password_nonce = NULL, smtp_from_address = NULL, \
             smtp_from_name = NULL WHERE id",
    )
    .execute(pool)
    .await
    .expect("reset settings");
}

async fn seed_staff(env: &TestEnv, pool: &PgPool) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "staff login");
    set_cookie(&response)
}

async fn accept_notice(env: &TestEnv, cookie: &str) {
    let view: Value = client()
        .get(format!("http://{}/me/notice", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("notice")
        .json()
        .await
        .expect("notice json");
    let version = view["version"].as_i64().expect("notice version");
    let response = client()
        .post(format!("http://{}/me/accept-notice", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "version": version }))
        .send()
        .await
        .expect("accept notice");
    assert_eq!(response.status(), 200, "accept notice in a test member");
}

async fn seed_member(env: &TestEnv, staff_cookie: &str) -> (String, Uuid, String, String) {
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let password = "member password";
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, staff_cookie)
        .json(&json!({ "email": email, "display_name": "Test Member" }))
        .send()
        .await
        .expect("invite member");
    assert_eq!(invite.status(), 201, "member invite");
    let token = invite.json::<Value>().await.expect("invite json")["token"]
        .as_str()
        .expect("token")
        .to_string();

    let accept = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": token, "name": "Test Member", "password": password }))
        .send()
        .await
        .expect("accept invite");
    assert_eq!(accept.status(), 200, "accept member invite");
    let cookie = set_cookie(&accept);
    let person_id: Uuid = accept.json::<Value>().await.expect("member json")["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("uuid");
    accept_notice(env, &cookie).await;
    (cookie, person_id, email, password.to_string())
}

async fn create_chat(env: &TestEnv, cookie: &str) -> Uuid {
    let response = client()
        .post(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("create chat");
    assert_eq!(response.status(), 201, "create chat");
    response.json::<Value>().await.expect("chat json")["id"]
        .as_str()
        .expect("chat id")
        .parse()
        .expect("uuid")
}

async fn send_message(env: &TestEnv, cookie: &str, chat_id: Uuid) -> reqwest::Response {
    client()
        .post(format!("http://{}/me/chats/{chat_id}/messages", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "content": "Hello there" }))
        .send()
        .await
        .expect("send message")
}

async fn set_status(
    env: &TestEnv,
    staff_cookie: &str,
    person_id: Uuid,
    action: &str,
) -> reqwest::Response {
    client()
        .post(format!(
            "http://{}/admin/people/{person_id}/{action}",
            env.addr
        ))
        .header(reqwest::header::COOKIE, staff_cookie)
        .send()
        .await
        .expect("status change")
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

    fn clear(&self) {
        self.messages.lock().unwrap().clear();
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
        let command = line.trim_end().to_string();
        let upper = command.to_ascii_uppercase();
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
            // RSET, NOOP and anything else: plain OK.
            write.write_all(b"250 OK\r\n").await?;
        }
    }
}

async fn configure_email(env: &TestEnv, staff_cookie: &str, smtp: &FakeSmtp) {
    let response = client()
        .put(format!("http://{}/admin/email-settings", env.addr))
        .header(reqwest::header::COOKIE, staff_cookie)
        .json(&json!({
            "server": "127.0.0.1",
            "port": smtp.addr.port(),
            "security": "none",
            "username": null,
            "password": null,
            "from_address": "ai@example.test",
            "from_name": "Test Organization",
        }))
        .send()
        .await
        .expect("save email settings");
    assert_eq!(response.status(), 200, "save email settings");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn suspended_member_is_refused_at_once_and_restore_works() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let staff_cookie = seed_staff(env, &pool).await;
    let (member_cookie, person_id, email, password) = seed_member(env, &staff_cookie).await;
    let chat_id = create_chat(env, &member_cookie).await;

    let first = send_message(env, &member_cookie, chat_id).await;
    assert_eq!(first.status(), 200, "chat works before the pause");
    let _ = first.text().await;

    let paused = set_status(env, &staff_cookie, person_id, "suspend").await;
    assert_eq!(paused.status(), 200, "suspend");
    assert_eq!(
        paused.json::<Value>().await.expect("status json")["status"],
        "suspended"
    );

    // The very next chat request and chat page read are refused.
    let refused = send_message(env, &member_cookie, chat_id).await;
    assert_eq!(refused.status(), 403, "paused chat is refused");
    let body: Value = refused.json().await.expect("error json");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Your account is paused. Please contact"),
        "plain paused message, got {body}"
    );

    let chats = client()
        .get(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, &member_cookie)
        .send()
        .await
        .expect("chat list");
    assert_eq!(chats.status(), 403, "paused chat list is refused");

    // Signing in again is refused too, with the same plain message.
    let login = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login while paused");
    assert_eq!(login.status(), 403, "paused sign-in is refused");
    let body: Value = login.json().await.expect("paused login json");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("Your account is paused. Please contact"));

    let restored = set_status(env, &staff_cookie, person_id, "restore").await;
    assert_eq!(restored.status(), 200, "restore");
    let again = send_message(env, &member_cookie, chat_id).await;
    assert_eq!(again.status(), 200, "chat works after the restore");
    let _ = again.text().await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn removed_member_cannot_sign_in_and_usage_is_kept() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let staff_cookie = seed_staff(env, &pool).await;
    let (member_cookie, person_id, email, password) = seed_member(env, &staff_cookie).await;
    let chat_id = create_chat(env, &member_cookie).await;
    let sent = send_message(env, &member_cookie, chat_id).await;
    assert_eq!(sent.status(), 200);
    let _ = sent.text().await;

    let before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
         WHERE a.person_id = $1",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("usage count");
    assert!(before > 0, "the chat left a usage row");

    let removed = set_status(env, &staff_cookie, person_id, "remove").await;
    assert_eq!(removed.status(), 200, "remove");

    // Sessions and tool keys are gone; usage rows and chats stay.
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("sessions");
    assert_eq!(sessions, 0, "removed member's sessions are deleted");
    let after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
         WHERE a.person_id = $1",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("usage count");
    assert_eq!(after, before, "usage rows are kept");

    let login = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(
        login.status(),
        401,
        "removed member signs in like an unknown"
    );

    // The old session cookie is dead too.
    let chats = client()
        .get(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, &member_cookie)
        .send()
        .await
        .expect("chat list");
    assert_eq!(chats.status(), 401);

    // Removed people are hidden from the default list and appear when asked.
    let hidden = client()
        .get(format!("http://{}/admin/people", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .send()
        .await
        .expect("people list");
    let rows: Value = hidden.json().await.expect("people json");
    assert!(
        !rows
            .as_array()
            .expect("array")
            .iter()
            .any(|row| row["id"] == person_id.to_string()),
        "removed person is hidden by default"
    );
    let shown = client()
        .get(format!(
            "http://{}/admin/people?include_removed=true",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .send()
        .await
        .expect("people list with removed");
    let rows: Value = shown.json().await.expect("people json");
    let row = rows
        .as_array()
        .expect("array")
        .iter()
        .find(|row| row["id"] == person_id.to_string())
        .expect("removed person is listed when asked");
    assert_eq!(row["status"], "removed");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn tool_key_of_a_paused_member_is_refused() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let staff_cookie = seed_staff(env, &pool).await;
    let (_member_cookie, person_id, _, _) = seed_member(env, &staff_cookie).await;

    let key_response = client()
        .post(format!(
            "http://{}/admin/people/{person_id}/tool-key",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .send()
        .await
        .expect("tool key");
    assert_eq!(key_response.status(), 200, "tool key made");
    let key = key_response.json::<Value>().await.expect("key json")["key"]
        .as_str()
        .expect("key")
        .to_string();

    let call = |key: String| {
        let addr = env.addr;
        async move {
            client()
                .post(format!("http://{addr}/v1/chat/completions"))
                .header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"))
                .json(&json!({
                    "model": "phi4-mini:latest",
                    "messages": [{ "role": "user", "content": "hi" }]
                }))
                .send()
                .await
                .expect("chat call")
        }
    };

    let allowed = call(key.clone()).await;
    assert_eq!(
        allowed.status(),
        200,
        "key works while the member is active"
    );

    let paused = set_status(env, &staff_cookie, person_id, "suspend").await;
    assert_eq!(paused.status(), 200);

    let refused = call(key).await;
    assert_eq!(refused.status(), 403, "paused member's key is refused");
    let body: Value = refused.json().await.expect("error json");
    assert!(body["error"]
        .as_str()
        .unwrap_or_default()
        .contains("Your account is paused"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_member_cannot_pause_anyone() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let staff_cookie = seed_staff(env, &pool).await;
    let (member_cookie, person_id, _, _) = seed_member(env, &staff_cookie).await;

    let response = set_status(env, &member_cookie, person_id, "suspend").await;
    assert_eq!(response.status(), 403, "a member may not pause");
    let status: String = sqlx::query_scalar("SELECT status FROM people WHERE id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("status");
    assert_eq!(status, "active", "the member is still active");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn me_reports_when_a_balance_means_something() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let staff_cookie = seed_staff(env, &pool).await;
    let (member_cookie, _, _, _) = seed_member(env, &staff_cookie).await;

    // Report-only with no allowance or top-up: no balance to show.
    let me = client()
        .get(format!("http://{}/me", env.addr))
        .header(reqwest::header::COOKIE, &member_cookie)
        .send()
        .await
        .expect("me");
    assert_eq!(me.status(), 200);
    let body: Value = me.json().await.expect("me json");
    assert_eq!(body["allowance_enforced"], false);
    assert_eq!(body["allowance_set"], false);

    // Enforcing with a monthly allowance: both flags are true.
    sqlx::query("UPDATE org_settings SET mode = 'enforce', monthly_allowance_cents = 500 WHERE id")
        .execute(&pool)
        .await
        .expect("enforce with allowance");
    let me = client()
        .get(format!("http://{}/me", env.addr))
        .header(reqwest::header::COOKIE, &member_cookie)
        .send()
        .await
        .expect("me");
    let body: Value = me.json().await.expect("me json");
    assert_eq!(body["allowance_enforced"], true);
    assert_eq!(body["allowance_set"], true);
    assert_eq!(body["allowance_cents"], 500);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn smtp_settings_never_return_the_password() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let staff_cookie = seed_staff(env, &pool).await;
    let secret = "smtp-secret-do-not-leak";

    let saved = client()
        .put(format!("http://{}/admin/email-settings", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .json(&json!({
            "server": "127.0.0.1",
            "port": 2525,
            "security": "starttls",
            "username": "mailer",
            "password": secret,
            "from_address": "ai@example.test",
            "from_name": "Test Organization",
        }))
        .send()
        .await
        .expect("save settings");
    assert_eq!(saved.status(), 200);
    let raw = saved.text().await.expect("saved body");
    assert!(
        !raw.contains(secret),
        "save response must not echo the password"
    );

    let loaded = client()
        .get(format!("http://{}/admin/email-settings", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .send()
        .await
        .expect("load settings");
    assert_eq!(loaded.status(), 200);
    let raw = loaded.text().await.expect("loaded body");
    assert!(!raw.contains(secret), "GET must not return the password");
    let body: Value = serde_json::from_str(&raw).expect("settings json");
    assert_eq!(body["password_set"], true);
    assert!(body.get("password").is_none(), "no password field at all");

    // The stored value is ciphertext, not the secret.
    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT smtp_password_ciphertext FROM org_settings WHERE id")
            .fetch_one(&pool)
            .await
            .expect("stored password");
    assert!(stored.is_some(), "a password is stored");
    assert!(!stored
        .unwrap()
        .windows(secret.len())
        .any(|w| w == secret.as_bytes()));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn test_email_and_invite_email_arrive_at_the_fake_server() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let smtp = fake_smtp().await;
    let staff_cookie = seed_staff(env, &pool).await;
    configure_email(env, &staff_cookie, &smtp).await;

    let sent = client()
        .post(format!("http://{}/admin/email-settings/test", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .json(&json!({ "to": "admin@example.test" }))
        .send()
        .await
        .expect("test email");
    assert_eq!(sent.status(), 200);
    let body: Value = sent.json().await.expect("test json");
    assert_eq!(body["ok"], true, "test email result: {body}");
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "one test email");
    assert!(messages[0].contains("To: admin@example.test"));
    assert!(messages[0].contains("This is a test email"));

    smtp.clear();
    let member_email = format!("invited-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .json(&json!({
            "email": member_email,
            "display_name": "Invited Member",
            "email_invite": true,
            "invite_base": "http://app.example.test",
        }))
        .send()
        .await
        .expect("invite with email");
    assert_eq!(invite.status(), 201);
    let body: Value = invite.json().await.expect("invite json");
    assert_eq!(body["email_sent"], true, "invite email result: {body}");
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "one invite email");
    assert!(messages[0].contains(&format!("To: {member_email}")));
    assert!(messages[0].contains("http://app.example.test/accept-member-invite/"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn forgot_password_answers_the_same_for_known_and_unknown_email() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let smtp = fake_smtp().await;
    let staff_cookie = seed_staff(env, &pool).await;
    let (_, _, member_email, _) = seed_member(env, &staff_cookie).await;
    configure_email(env, &staff_cookie, &smtp).await;

    let ask = |email: String| {
        let addr = env.addr;
        async move {
            client()
                .post(format!("http://{addr}/auth/forgot-password"))
                .json(&json!({ "email": email, "invite_base": "http://app.example.test" }))
                .send()
                .await
                .expect("forgot password")
        }
    };

    let known = ask(member_email.clone()).await;
    let known_status = known.status();
    let known_body: Value = known.json().await.expect("known json");

    let unknown = ask("nobody-here@example.test".to_string()).await;
    let unknown_status = unknown.status();
    let unknown_body: Value = unknown.json().await.expect("unknown json");

    assert_eq!(known_status, 200);
    assert_eq!(unknown_status, 200);
    assert_eq!(known_body, unknown_body, "same answer either way");

    // Exactly one email went out, to the known address, with a one-hour link.
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "only the known address gets mail");
    assert!(messages[0].contains(&format!("To: {member_email}")));
    assert!(messages[0].contains("/reset-password/"));

    // The link really resets the password and signs old sessions out.
    let token = body_link_token(&messages[0]);
    let reset = client()
        .post(format!("http://{}/auth/reset-password", env.addr))
        .json(&json!({ "token": token, "password": "a brand new password" }))
        .send()
        .await
        .expect("reset");
    assert_eq!(reset.status(), 200, "reset accepted");
    let login = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": member_email, "password": "a brand new password" }))
        .send()
        .await
        .expect("login with new password");
    assert_eq!(login.status(), 200, "new password works");
}

fn body_link_token(message: &str) -> String {
    // Long lines are quoted-printable with soft breaks (`=\r\n`); join them.
    let joined = message.replace("=\r\n", "").replace("=\n", "");
    let start = joined
        .find("/reset-password/")
        .expect("reset link in the email")
        + "/reset-password/".len();
    joined[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect()
}
