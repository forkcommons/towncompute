//! Member extras: the notice at first sign-in and pending invites.
//!
//! A fake OpenAI-compatible provider stands in for the local engine. Every
//! test database is a throwaway `towncompute_test_extras_*` database on the
//! test Postgres server.

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{env_var, fake_provider, runtime, serve, state, with_database, FakeProvider, Reply};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use towncompute_service::auth::create_staff;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static NEXT_DB: AtomicUsize = AtomicUsize::new(0);

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    /// Kept alive so the fake provider's server task and port outlive `init`.
    #[allow(dead_code)]
    lucid: FakeProvider,
    lucid_url: String,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();

/// A clean throwaway database whose name marks it as belonging to this work.
async fn fresh_extras_database(test_url: &str) -> (PgPool, String) {
    let name = format!(
        "towncompute_test_extras_{}_{}",
        std::process::id(),
        NEXT_DB.fetch_add(1, Ordering::SeqCst)
    );
    let admin_url = with_database(test_url, "postgres");
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .expect("connect to postgres database");
    sqlx::query(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .execute(&mut admin)
        .await
        .expect("drop test database");
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&mut admin)
        .await
        .expect("create test database");
    drop(admin);
    let url = with_database(test_url, &name);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
        .expect("connect to test database");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations run");
    (pool, url)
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
    let (pool, db_url) = fresh_extras_database(&test_url).await;
    let lucid = fake_provider(Reply::chat_stream(&["Hello", " from lucid"])).await;
    let lucid_url = lucid.url();
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(&lucid_url)
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    let app_state = state(&pool, &lucid_url);
    let addr = serve(app_state).await;
    TestEnv {
        addr,
        db_url,
        lucid,
        lucid_url,
    }
}

async fn pool(env: &TestEnv) -> PgPool {
    PgPoolOptions::new()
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

/// Put every shared org setting back the way `init()` left it. Tests share one
/// database and one service, so a test that changes a setting must not leak it
/// into whichever test runs next.
async fn reset_org(env: &TestEnv) {
    let pool = pool(env).await;
    sqlx::query("DELETE FROM overflow_providers")
        .execute(&pool)
        .await
        .expect("clear providers");
    sqlx::query(
        "UPDATE org_settings SET lucid_base_url = $1, local_only = false, \
             monthly_allowance_cents = 0, mode = 'report_only', grace_days = 3, \
             reminder_at_pct = 80, keep_chat_history = true, \
             chat_retention_days = NULL, smtp_host = NULL, smtp_port = NULL, \
             smtp_security = NULL, smtp_username = NULL, \
             smtp_password_ciphertext = NULL, smtp_password_nonce = NULL, \
             smtp_from_address = NULL, smtp_from_name = NULL WHERE id",
    )
    .bind(&env.lucid_url)
    .execute(&pool)
    .await
    .expect("reset settings");
}

async fn seed_staff_with_role(env: &TestEnv, pool: &PgPool, role: &str) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    let id = create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    if role != "admin" {
        sqlx::query("UPDATE people SET staff_role = $2 WHERE id = $1")
            .bind(id)
            .bind(role)
            .execute(pool)
            .await
            .expect("set staff role");
    }
    login(env, &email, password).await
}

async fn login(env: &TestEnv, email: &str, password: &str) -> String {
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "login");
    set_cookie(&response)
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
    let (cookie, id) = accept_member(env, &token, password).await;
    (cookie, id, email, password.to_string())
}

async fn accept_member(env: &TestEnv, token: &str, password: &str) -> (String, Uuid) {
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
    (cookie, person_id)
}

async fn notice(env: &TestEnv, cookie: &str) -> Value {
    client()
        .get(format!("http://{}/me/notice", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("notice")
        .json()
        .await
        .expect("notice json")
}

async fn accept_notice(env: &TestEnv, cookie: &str, version: i32) -> reqwest::Response {
    client()
        .post(format!("http://{}/me/accept-notice", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "version": version }))
        .send()
        .await
        .expect("accept notice")
}

/// One chat call through the OpenAI-shaped route.
async fn chat(env: &TestEnv, cookie: &str) -> reqwest::Response {
    client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({
            "model": "phi4-mini:latest",
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("chat call")
}

async fn create_chat(env: &TestEnv, cookie: &str) -> reqwest::Response {
    client()
        .post(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("create chat")
}

async fn body_code(response: reqwest::Response) -> (u16, Option<String>) {
    let status = response.status().as_u16();
    let body: Value = response.json().await.expect("error json");
    (
        status,
        body.get("code").and_then(Value::as_str).map(str::to_string),
    )
}

async fn list_invites(env: &TestEnv, staff_cookie: &str) -> Value {
    client()
        .get(format!("http://{}/admin/members/invites", env.addr))
        .header(reqwest::header::COOKIE, staff_cookie)
        .send()
        .await
        .expect("invite list")
        .json()
        .await
        .expect("invite list json")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn member_must_accept_the_notice_before_chatting() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_org(env).await;
    let staff = seed_staff_with_role(env, &pool, "admin").await;
    let (member, _person, _, _) = seed_member(env, &staff).await;

    // /me still works, so the welcome page can load.
    let me = client()
        .get(format!("http://{}/me", env.addr))
        .header(reqwest::header::COOKIE, &member)
        .send()
        .await
        .expect("me");
    assert_eq!(me.status(), 200, "/me works before accepting");
    let me: Value = me.json().await.expect("me json");
    assert_eq!(me["role"], "member");
    let auth_me = client()
        .get(format!("http://{}/auth/me", env.addr))
        .header(reqwest::header::COOKIE, &member)
        .send()
        .await
        .expect("auth me");
    let auth_me: Value = auth_me.json().await.expect("auth me json");
    assert_eq!(auth_me["notice_required"], true);

    let view = notice(env, &member).await;
    let version = view["version"].as_i64().expect("version") as i32;
    assert_eq!(view["accepted_version"], Value::Null);
    assert!(view["en"].as_str().unwrap_or_default().contains("Privacy"));
    assert!(view["es"].as_str().unwrap_or_default().contains("Aviso"));

    let refused = chat(env, &member).await;
    let (status, code) = body_code(refused).await;
    assert_eq!(status, 403, "chat is refused before accepting");
    assert_eq!(code.as_deref(), Some("notice_required"));

    let chats = create_chat(env, &member).await;
    let (status, code) = body_code(chats).await;
    assert_eq!(status, 403, "chat pages are refused before accepting");
    assert_eq!(code.as_deref(), Some("notice_required"));

    let accepted = accept_notice(env, &member, version).await;
    assert_eq!(accepted.status(), 200, "accept the notice");

    let working = chat(env, &member).await;
    assert_eq!(working.status(), 200, "chat works after accepting");
    let _ = working.text().await;
    assert_eq!(
        create_chat(env, &member).await.status(),
        201,
        "chats work after accepting"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_new_notice_version_asks_again_and_the_editor_is_admin_only() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_org(env).await;
    let admin = seed_staff_with_role(env, &pool, "admin").await;
    let plain_staff = seed_staff_with_role(env, &pool, "staff").await;
    let (member, _, _, _) = seed_member(env, &admin).await;

    let version = notice(env, &member).await["version"]
        .as_i64()
        .expect("version") as i32;
    assert_eq!(accept_notice(env, &member, version).await.status(), 200);
    assert_eq!(chat(env, &member).await.status(), 200);

    // A plain staff member can read the notice but not save it.
    let read = client()
        .get(format!("http://{}/admin/notice", env.addr))
        .header(reqwest::header::COOKIE, &plain_staff)
        .send()
        .await
        .expect("read notice");
    assert_eq!(read.status(), 200, "staff can read the notice");
    let denied = client()
        .put(format!("http://{}/admin/notice", env.addr))
        .header(reqwest::header::COOKIE, &plain_staff)
        .json(&json!({ "en": "# New", "es": "# Nuevo" }))
        .send()
        .await
        .expect("save notice");
    assert_eq!(denied.status(), 403, "only an admin saves the notice");

    // An admin saves a new version, and the member is asked again.
    let saved = client()
        .put(format!("http://{}/admin/notice", env.addr))
        .header(reqwest::header::COOKIE, &admin)
        .json(&json!({
            "en": "# Privacy notice\n\nUpdated English text.",
            "es": "# Aviso de privacidad\n\nTexto actualizado en español."
        }))
        .send()
        .await
        .expect("save notice");
    assert_eq!(saved.status(), 200, "admin saves the notice");
    let saved: Value = saved.json().await.expect("saved json");
    assert_eq!(saved["version"], version + 1);

    let (status, code) = body_code(chat(env, &member).await).await;
    assert_eq!(status, 403, "a changed notice blocks chat again");
    assert_eq!(code.as_deref(), Some("notice_required"));

    let view = notice(env, &member).await;
    assert_eq!(view["version"], version + 1);
    assert_eq!(view["accepted_version"], version);
    assert_eq!(
        accept_notice(env, &member, version + 1).await.status(),
        200,
        "accept the new version"
    );
    assert_eq!(chat(env, &member).await.status(), 200);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn guest_must_accept_the_notice_too() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_org(env).await;
    let staff = seed_staff_with_role(env, &pool, "admin").await;

    let created = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, &staff)
        .json(&json!({}))
        .send()
        .await
        .expect("create guest invite");
    assert_eq!(created.status(), 200, "guest invite");
    let code = created.json::<Value>().await.expect("guest json")["code"]
        .as_str()
        .expect("code")
        .to_string();

    let redeemed = client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({
            "code": code,
            "name": "Guest Tester",
            "email": format!("guest-{}@example.test", Uuid::new_v4())
        }))
        .send()
        .await
        .expect("redeem");
    assert_eq!(redeemed.status(), 200, "redeem guest invite");
    let guest = set_cookie(&redeemed);

    let (status, code) = body_code(chat(env, &guest).await).await;
    assert_eq!(status, 403, "guest chat is refused before accepting");
    assert_eq!(code.as_deref(), Some("notice_required"));

    let version = notice(env, &guest).await["version"]
        .as_i64()
        .expect("version") as i32;
    assert_eq!(accept_notice(env, &guest, version).await.status(), 200);
    assert_eq!(
        chat(env, &guest).await.status(),
        200,
        "guest chats after accepting"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn pending_invites_are_listed_and_resend_or_cancel_ends_the_old_link() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_org(env).await;
    let staff = seed_staff_with_role(env, &pool, "admin").await;

    let email = format!("pending-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, &staff)
        .json(&json!({ "email": email, "display_name": "Pending Person" }))
        .send()
        .await
        .expect("invite");
    assert_eq!(invite.status(), 201);
    let invite: Value = invite.json().await.expect("invite json");
    let invite_id = invite["id"].as_str().expect("id").to_string();
    let old_token = invite["token"].as_str().expect("token").to_string();

    let rows = list_invites(env, &staff).await;
    let row = rows
        .as_array()
        .expect("array")
        .iter()
        .find(|row| row["id"] == invite_id.as_str())
        .expect("pending invite is listed");
    assert_eq!(row["email"], email);
    assert_eq!(row["emailed"], false);
    assert!(row["sent_at"].is_string() && row["expires_at"].is_string());

    // Resend: a new token comes back, the old one stops working.
    let resent = client()
        .post(format!(
            "http://{}/admin/members/invites/{invite_id}/resend",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff)
        .json(&json!({ "invite_base": "http://app.example.test" }))
        .send()
        .await
        .expect("resend");
    assert_eq!(resent.status(), 200, "resend");
    let resent: Value = resent.json().await.expect("resend json");
    let new_token = resent["token"].as_str().expect("new token").to_string();
    assert_ne!(new_token, old_token, "resend makes a new token");
    assert_eq!(
        resent["email_sent"], false,
        "email is not set up in this test"
    );

    let old = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": old_token, "name": "Old Link", "password": "old password 1" }))
        .send()
        .await
        .expect("old token");
    assert_eq!(old.status(), 400, "the old link no longer works");

    let (_, person_id) = accept_member(env, &new_token, "new password 1").await;
    let rows = list_invites(env, &staff).await;
    assert!(
        !rows
            .as_array()
            .expect("array")
            .iter()
            .any(|row| row["id"] == invite_id.as_str()),
        "an accepted invite leaves the waiting list"
    );
    let person: (String,) = sqlx::query_as("SELECT email FROM people WHERE id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("accepted person");
    assert_eq!(person.0, email);

    // Cancel: a fresh invite's link stops working and leaves the list.
    let email = format!("cancel-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, &staff)
        .json(&json!({ "email": email }))
        .send()
        .await
        .expect("invite to cancel");
    let invite: Value = invite.json().await.expect("invite json");
    let cancel_id = invite["id"].as_str().expect("id").to_string();
    let cancel_token = invite["token"].as_str().expect("token").to_string();

    let cancelled = client()
        .post(format!(
            "http://{}/admin/members/invites/{cancel_id}/cancel",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff)
        .send()
        .await
        .expect("cancel");
    assert_eq!(cancelled.status(), 200, "cancel");

    let dead = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": cancel_token, "name": "No One", "password": "no password 1" }))
        .send()
        .await
        .expect("cancelled token");
    assert_eq!(dead.status(), 400, "a cancelled link does not work");
    let rows = list_invites(env, &staff).await;
    assert!(
        !rows
            .as_array()
            .expect("array")
            .iter()
            .any(|row| row["id"] == cancel_id.as_str()),
        "a cancelled invite leaves the waiting list"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn member_facing_refusals_carry_a_stable_code() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_org(env).await;
    let staff = seed_staff_with_role(env, &pool, "admin").await;
    let (member, person_id, _, _) = seed_member(env, &staff).await;

    // Paused.
    let version = notice(env, &member).await["version"]
        .as_i64()
        .expect("version") as i32;
    assert_eq!(accept_notice(env, &member, version).await.status(), 200);
    client()
        .post(format!(
            "http://{}/admin/people/{person_id}/suspend",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff)
        .send()
        .await
        .expect("suspend");
    let (status, code) = body_code(chat(env, &member).await).await;
    assert_eq!(status, 403);
    assert_eq!(code.as_deref(), Some("account_paused"), "paused code");
    client()
        .post(format!(
            "http://{}/admin/people/{person_id}/restore",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff)
        .send()
        .await
        .expect("restore");

    // Out of allowance: enforce a cutoff and spend past it.
    sqlx::query(
        "UPDATE org_settings SET mode = 'enforce', monthly_allowance_cents = 1, grace_days = 0 \
         WHERE id",
    )
    .execute(&pool)
    .await
    .expect("enforce allowance");
    sqlx::query(
        "INSERT INTO usage_receipts (account_id, request_id, model, spend_cents) \
         SELECT a.id, $2, 'phi4-mini:latest', 100 FROM accounts a WHERE a.person_id = $1",
    )
    .bind(person_id)
    .bind(format!("spend-{}", Uuid::new_v4()))
    .execute(&pool)
    .await
    .expect("spend over the allowance");
    let (status, code) = body_code(chat(env, &member).await).await;
    assert_eq!(status, 402, "over the allowance");
    assert_eq!(code.as_deref(), Some("allowance_exceeded"));

    // The AI cannot be reached.
    sqlx::query(
        "UPDATE org_settings SET mode = 'report_only', monthly_allowance_cents = 0 WHERE id",
    )
    .execute(&pool)
    .await
    .expect("report only again");
    let closed = common::closed_provider_url();
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(&closed)
        .execute(&pool)
        .await
        .expect("point lucid at a closed port");
    let (status, code) = body_code(chat(env, &member).await).await;
    assert_eq!(status, 503, "the AI is unreachable");
    assert_eq!(code.as_deref(), Some("ai_busy"));
}
