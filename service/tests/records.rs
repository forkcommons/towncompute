//! Records rules: retention, export for a records request, deletion on
//! request, the records log, and the admin-only rule on every route.
//!
//! These tests talk to a real Postgres database at `TEST_DATABASE_URL` and are
//! ignored unless `--ignored` is passed, like the other database tests.

mod common;

use std::net::SocketAddr;

use common::{env_var, fresh_database, serve, state};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::{create_staff, hash_password};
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
    let app_state = state(&pool, "http://127.0.0.1:9/v1");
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
    sqlx::query(
        "UPDATE org_settings SET keep_chat_history = true, chat_retention_days = NULL WHERE id",
    )
    .execute(pool)
    .await
    .expect("reset settings");
    sqlx::query("DELETE FROM records_log")
        .execute(pool)
        .await
        .expect("clear records log");
    // Each test starts with no chats or receipts left by an earlier one, so
    // counts are its own.
    sqlx::query("DELETE FROM chats")
        .execute(pool)
        .await
        .expect("clear chats");
    sqlx::query("DELETE FROM usage_receipts")
        .execute(pool)
        .await
        .expect("clear receipts");
}

async fn login(env: &TestEnv, email: &str, password: &str) -> String {
    let response = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "login for {email}");
    set_cookie(&response)
}

async fn seed_admin(env: &TestEnv, pool: &PgPool) -> (Uuid, String) {
    let email = format!("records-admin-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    let id = create_staff(pool, &email, "Records Admin", password)
        .await
        .expect("create admin");
    (id, login(env, &email, password).await)
}

/// A staff member who is not an admin, so require_admin refuses them.
async fn seed_plain_staff(env: &TestEnv, pool: &PgPool) -> String {
    let email = format!("records-staff-{}@example.test", Uuid::new_v4());
    let password = "plain staff password";
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role, staff_role) \
         VALUES ('Plain Staff', $1, 'staff', 'staff') RETURNING id",
    )
    .bind(&email)
    .fetch_one(pool)
    .await
    .expect("staff person");
    sqlx::query("INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, $2)")
        .bind(person_id)
        .bind(hash_password(password).expect("hash"))
        .execute(pool)
        .await
        .expect("staff credential");
    login(env, &email, password).await
}

/// A member with one account, made directly for the records tests.
async fn seed_member(pool: &PgPool, name: &str) -> (Uuid, Uuid) {
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ($1, $2, 'member') RETURNING id",
    )
    .bind(name)
    .bind(format!("records-member-{}@example.test", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("member person");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .expect("member account");
    (person_id, account_id)
}

async fn add_chat(pool: &PgPool, person_id: Uuid, age_days: i32, text: &str) -> Uuid {
    let chat_id: Uuid = sqlx::query_scalar(
        "INSERT INTO chats (person_id, title, created_at, updated_at) \
         VALUES ($1, $3, now() - make_interval(days => $2), \
                 now() - make_interval(days => $2)) RETURNING id",
    )
    .bind(person_id)
    .bind(age_days)
    .bind(text)
    .fetch_one(pool)
    .await
    .expect("chat");
    sqlx::query("INSERT INTO chat_messages (chat_id, role, content) VALUES ($1, 'user', $2)")
        .bind(chat_id)
        .bind(text)
        .execute(pool)
        .await
        .expect("message");
    chat_id
}

async fn add_receipt(pool: &PgPool, account_id: Uuid, request_id: &str) {
    sqlx::query(
        "INSERT INTO usage_receipts \
         (account_id, request_id, model, tokens_in, tokens_out, spend_cents, served_by) \
         VALUES ($1, $2, 'test-model', 10, 5, 1.25, 'lucid')",
    )
    .bind(account_id)
    .bind(request_id)
    .execute(pool)
    .await
    .expect("receipt");
}

async fn retention_run(pool: &PgPool) -> i64 {
    let app_state = state(pool, "http://127.0.0.1:9/v1");
    towncompute_service::records::run_retention_once(&app_state)
        .await
        .expect("retention run")
}

/// Read stored (uncompressed) ZIP entries by walking local file headers.
fn unzip_stored(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 30 <= bytes.len() && &bytes[pos..pos + 4] == b"PK\x03\x04" {
        let size = u32::from_le_bytes(bytes[pos + 18..pos + 22].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes(bytes[pos + 26..pos + 28].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let name_start = pos + 30;
        let name = String::from_utf8(bytes[name_start..name_start + name_len].to_vec())
            .expect("utf8 name");
        let data_start = name_start + name_len + extra_len;
        out.push((name, bytes[data_start..data_start + size].to_vec()));
        pos = data_start + size;
    }
    out
}

fn entry<'a>(files: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    &files
        .iter()
        .find(|(key, _)| key == name)
        .unwrap_or_else(|| {
            panic!(
                "missing {name}; have {:?}",
                files.iter().map(|(k, _)| k).collect::<Vec<_>>()
            )
        })
        .1
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn retention_job_deletes_only_older_chats_and_logs_the_count() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    sqlx::query("UPDATE org_settings SET chat_retention_days = 30 WHERE id")
        .execute(&pool)
        .await
        .expect("retention rule");

    let (person_id, _) = seed_member(&pool, "Retention Member").await;
    let old = add_chat(&pool, person_id, 40, "old question").await;
    let recent = add_chat(&pool, person_id, 1, "recent question").await;

    let deleted = retention_run(&pool).await;
    assert_eq!(deleted, 1, "only the old chat is deleted");

    let old_left: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE id = $1")
        .bind(old)
        .fetch_one(&pool)
        .await
        .expect("old chat count");
    let recent_left: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE id = $1")
        .bind(recent)
        .fetch_one(&pool)
        .await
        .expect("recent chat count");
    assert_eq!(old_left, 0, "old chat gone");
    assert_eq!(recent_left, 1, "recent chat kept");
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(old)
        .fetch_one(&pool)
        .await
        .expect("message count");
    assert_eq!(messages, 0, "its messages went with it");

    let (action, count): (String, i32) = sqlx::query_as(
        "SELECT action, chat_count FROM records_log ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("log row");
    assert_eq!(action, "retention_delete");
    assert_eq!(count, 1);

    let logged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM records_log WHERE action = 'retention_delete'")
            .fetch_one(&pool)
            .await
            .expect("log count");
    assert_eq!(logged, 1, "one line for the run");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn turning_history_off_asks_for_confirmation_then_deletes() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, cookie) = seed_admin(env, &pool).await;
    let (person_id, _) = seed_member(&pool, "History Off Member").await;
    add_chat(&pool, person_id, 2, "kept today").await;
    add_chat(&pool, person_id, 4, "kept yesterday").await;

    let preview: Value = client()
        .get(format!(
            "http://{}/admin/records/preview?keep_chat_history=false",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("preview")
        .json()
        .await
        .expect("preview json");
    assert_eq!(preview["chats"], 2, "both chats would go");

    let refused = client()
        .put(format!("http://{}/admin/records/settings", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "keep_chat_history": false, "confirm": false }))
        .send()
        .await
        .expect("save without confirm");
    assert_eq!(refused.status(), 409, "needs confirmation");
    let body: Value = refused.json().await.expect("refusal json");
    assert_eq!(body["code"], "confirm_required");

    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("chats before");
    assert_eq!(before, 2, "nothing deleted without confirmation");

    let saved = client()
        .put(format!("http://{}/admin/records/settings", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "keep_chat_history": false, "confirm": true }))
        .send()
        .await
        .expect("save with confirm");
    assert_eq!(saved.status(), 200, "saved after confirmation");
    let saved: Value = saved.json().await.expect("saved json");
    assert_eq!(saved["keep_chat_history"], false);
    assert_eq!(saved["deleted_chats"], 2);

    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("chats after");
    assert_eq!(after, 0, "existing chats deleted");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn export_zip_has_the_four_files_and_is_logged() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (staff_id, cookie) = seed_admin(env, &pool).await;
    let (person_id, account_id) = seed_member(&pool, "Export Member").await;
    add_chat(&pool, person_id, 2, "the exported question").await;
    add_receipt(&pool, account_id, "req-export-1").await;

    let response = client()
        .get(format!(
            "http://{}/admin/people/{person_id}/records/export?reason=PR-2026-77",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("export");
    assert_eq!(response.status(), 200, "export answered");
    assert_eq!(
        response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/zip")
    );
    let bytes = response.bytes().await.expect("zip body");
    let files = unzip_stored(&bytes);
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec!["chats.json", "usage.csv", "person.json", "README.txt"]
    );

    let chats = String::from_utf8(entry(&files, "chats.json").to_vec()).expect("utf8 chats");
    // A member's chats are private: the export has their count and dates, and
    // says why the text is missing. Staff chats are in `locked_chats.rs`.
    assert!(
        !chats.contains("the exported question"),
        "no chat text: {chats}"
    );
    assert!(chats.contains("\"message_count\": 1"), "count: {chats}");
    assert!(chats.contains("not in this export"), "note: {chats}");
    assert!(chats.contains("created_at"), "timestamps: {chats}");
    let usage = String::from_utf8(entry(&files, "usage.csv").to_vec()).expect("utf8 usage");
    assert!(
        usage.starts_with("created_at,request_id"),
        "csv header: {usage}"
    );
    assert!(usage.contains("req-export-1"), "receipt row: {usage}");
    let person = String::from_utf8(entry(&files, "person.json").to_vec()).expect("utf8 person");
    assert!(person.contains("\"display_name\": \"Export Member\""));
    assert!(
        !person.to_lowercase().contains("\"password"),
        "no password fields: {person}"
    );
    let readme = String::from_utf8(entry(&files, "README.txt").to_vec()).expect("utf8 readme");
    assert!(readme.contains("PR-2026-77"), "reason in README: {readme}");
    assert!(readme.contains("Records Admin"), "who in README: {readme}");

    let (action, logged_person, logged_staff, reason, count): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        i32,
    ) = sqlx::query_as(
        "SELECT action, person_name, staff_name, reason, chat_count FROM records_log \
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("log row");
    assert_eq!(action, "export");
    assert_eq!(logged_person.as_deref(), Some("Export Member"));
    assert_eq!(logged_staff.as_deref(), Some("Records Admin"));
    assert_eq!(reason.as_deref(), Some("PR-2026-77"));
    assert_eq!(count, 1);

    let logged_staff_id: Option<Uuid> =
        sqlx::query_scalar("SELECT staff_id FROM records_log ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("staff id");
    assert_eq!(logged_staff_id, Some(staff_id));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn delete_on_request_removes_chats_but_keeps_receipts_and_is_logged() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, cookie) = seed_admin(env, &pool).await;
    let (person_id, account_id) = seed_member(&pool, "Deletion Member").await;
    add_chat(&pool, person_id, 3, "delete this question").await;
    add_receipt(&pool, account_id, "req-delete-1").await;

    let refused = client()
        .delete(format!(
            "http://{}/admin/people/{person_id}/records/chats",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "reason": "   " }))
        .send()
        .await
        .expect("delete without reason");
    assert_eq!(refused.status(), 400, "a reason is required");

    let deleted = client()
        .delete(format!(
            "http://{}/admin/people/{person_id}/records/chats",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "reason": "request 42" }))
        .send()
        .await
        .expect("delete on request");
    assert_eq!(deleted.status(), 200, "deleted");
    let body: Value = deleted.json().await.expect("delete json");
    assert_eq!(body["deleted_chats"], 1);

    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("chats");
    let messages: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chat_messages m JOIN chats c ON c.id = m.chat_id \
         WHERE c.person_id = $1",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("messages");
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM usage_receipts WHERE account_id = $1")
            .bind(account_id)
            .fetch_one(&pool)
            .await
            .expect("receipts");
    assert_eq!(chats, 0, "chats deleted");
    assert_eq!(messages, 0, "messages deleted");
    assert_eq!(receipts, 1, "usage receipt kept");

    let (action, reason): (String, Option<String>) =
        sqlx::query_as("SELECT action, reason FROM records_log ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("log row");
    assert_eq!(action, "delete_on_request");
    assert_eq!(reason.as_deref(), Some("request 42"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn every_records_route_refuses_a_non_admin() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, admin_cookie) = seed_admin(env, &pool).await;
    let cookie = seed_plain_staff(env, &pool).await;
    let (person_id, _) = seed_member(&pool, "Protected Member").await;
    add_chat(&pool, person_id, 2, "private question").await;

    let cases: Vec<(&str, reqwest::Method)> = vec![
        ("/admin/records/settings", reqwest::Method::GET),
        ("/admin/records/preview", reqwest::Method::GET),
        ("/admin/records/settings", reqwest::Method::PUT),
        ("/admin/records/log", reqwest::Method::GET),
        (
            "/admin/people/{id}/records/export?reason=x",
            reqwest::Method::GET,
        ),
        ("/admin/people/{id}/records/chats", reqwest::Method::DELETE),
    ];
    for (path, method) in cases {
        let path = path.replace("{id}", &person_id.to_string());
        let request = client()
            .request(method.clone(), format!("http://{}{path}", env.addr))
            .header(reqwest::header::COOKIE, &cookie);
        let response = if method == reqwest::Method::PUT {
            request
                .json(&json!({ "keep_chat_history": true, "confirm": true }))
                .send()
                .await
        } else if method == reqwest::Method::DELETE {
            request.json(&json!({ "reason": "x" })).send().await
        } else {
            request.send().await
        }
        .expect("request");
        assert_eq!(
            response.status(),
            403,
            "non-admin must be refused on {method} {path}"
        );
    }

    // The admin still can, so the routes exist rather than being 404s.
    let ok = client()
        .get(format!("http://{}/admin/records/settings", env.addr))
        .header(reqwest::header::COOKIE, &admin_cookie)
        .send()
        .await
        .expect("admin settings");
    assert_eq!(ok.status(), 200);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_records_log_is_read_only_and_filters_by_action() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, cookie) = seed_admin(env, &pool).await;
    let (person_id, _) = seed_member(&pool, "Log Member").await;

    sqlx::query(
        "INSERT INTO records_log (action, person_id, person_name, reason, chat_count) \
         VALUES ('export', $1, 'Log Member', 'r1', 2), \
                ('delete_on_request', $1, 'Log Member', 'r2', 3)",
    )
    .bind(person_id)
    .execute(&pool)
    .await
    .expect("seed log");

    let all: Value = client()
        .get(format!("http://{}/admin/records/log", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("log")
        .json()
        .await
        .expect("log json");
    assert_eq!(all.as_array().expect("array").len(), 2);

    let filtered: Value = client()
        .get(format!(
            "http://{}/admin/records/log?action=delete_on_request",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("filtered log")
        .json()
        .await
        .expect("filtered json");
    let rows = filtered.as_array().expect("array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["action"], "delete_on_request");

    let delete = client()
        .delete(format!("http://{}/admin/records/log", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("delete log");
    assert_eq!(delete.status(), 405, "the log has no delete route");

    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM records_log")
        .fetch_one(&pool)
        .await
        .expect("log rows");
    assert_eq!(left, 2, "nothing removed");
}
