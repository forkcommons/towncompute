//! Redesign step R2: chat history for the member chat page.
//!
//! A fake OpenAI-compatible provider stands in for the local engine. Each test
//! signs in as a member through the real invite flow (or as a guest through a
//! real invite code) and talks to the `/me/chats` routes.

mod common;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;

use common::{env_var, fake_provider, fresh_database, serve, state, FakeProvider, Reply};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    lucid: FakeProvider,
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
    TestEnv {
        addr,
        db_url,
        lucid,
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

async fn reset_globals(pool: &PgPool) {
    sqlx::query("DELETE FROM overflow_providers")
        .execute(pool)
        .await
        .expect("clear providers");
    sqlx::query(
        "UPDATE org_settings SET local_only = false, monthly_allowance_cents = 100000, \
             mode = 'enforce', grace_days = 3, reminder_at_pct = 80, \
             keep_chat_history = true, chat_retention_days = NULL WHERE id",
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

async fn seed_member(env: &TestEnv, pool: &PgPool) -> (String, Uuid) {
    let staff_cookie = seed_staff(env, pool).await;
    let email = format!("member-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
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
        .json(&json!({ "token": token, "name": "Test Member", "password": "member password" }))
        .send()
        .await
        .expect("accept invite");
    assert_eq!(accept.status(), 200, "accept member invite");
    let cookie = set_cookie(&accept);

    let person_id: Uuid = sqlx::query_scalar("SELECT id FROM people WHERE email = $1")
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("member person");
    accept_notice(env, &cookie).await;
    common::lock_chats(env.addr, &cookie, Some("member password")).await;
    (cookie, person_id)
}

async fn seed_guest(env: &TestEnv, pool: &PgPool) -> String {
    let staff_cookie = seed_staff(env, pool).await;
    let invite = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("invite guest");
    assert_eq!(invite.status(), 200, "guest invite");
    let code = invite.json::<Value>().await.expect("invite json")["code"]
        .as_str()
        .expect("code")
        .to_string();
    let redeem = client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({
            "code": code,
            "name": "Guest Tester",
            "email": format!("guest-{}@example.test", Uuid::new_v4()),
        }))
        .send()
        .await
        .expect("redeem guest");
    assert_eq!(redeem.status(), 200, "guest redeem");
    let cookie = set_cookie(&redeem);
    accept_notice(env, &cookie).await;
    common::lock_chats(env.addr, &cookie, None).await;
    cookie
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

async fn send_message(
    env: &TestEnv,
    cookie: &str,
    chat_id: Uuid,
    body: Value,
) -> reqwest::Response {
    let body = common::page_body(env.addr, cookie, chat_id, body).await;
    client()
        .post(format!("http://{}/me/chats/{chat_id}/messages", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("send message")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn answer_is_streamed_and_stored_with_a_receipt() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid
        .set_reply(Reply::chat_stream(&["Hello", " from lucid"]));
    let (cookie, person_id) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;

    let response = send_message(env, &cookie, chat_id, json!({ "content": "Say hi" })).await;
    assert_eq!(response.status(), 200, "message accepted");
    let stream = response.text().await.expect("stream body");
    assert!(
        stream.contains("\"Hello\""),
        "chunks passed through: {stream}"
    );
    assert!(
        stream.contains("\"done\":true"),
        "final event sent: {stream}"
    );
    assert!(stream.contains("\"served_by\":\"lucid\""), "receipt event");

    let detail = common::read_chat(env.addr, &cookie, chat_id)
        .await
        .expect("chat");
    let messages = detail["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 2, "question and answer stored");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Say hi");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "Hello from lucid");
    assert!(
        messages[1]["usage_receipt_id"].is_string(),
        "answer carries its receipt"
    );

    let row: (String, Option<String>) = sqlx::query_as(
        "SELECT served_by, x_lucid_routed_via FROM usage_receipts \
         WHERE account_id = (SELECT id FROM accounts WHERE person_id = $1) \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(row.0, "lucid");
    assert_eq!(row.1.as_deref(), Some("local"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn chats_are_listed_newest_first_with_a_title() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    // This fake is shared by the tests in this file; do not rely on whichever
    // reply an earlier test left behind.
    env.lucid
        .set_reply(Reply::chat_stream(&["Hello", " from lucid"]));
    let (cookie, _) = seed_member(env, &pool).await;
    let first = create_chat(env, &cookie).await;
    send_message(
        env,
        &cookie,
        first,
        json!({ "content": "First question about water" }),
    )
    .await
    .text()
    .await
    .expect("first answer stream");

    let second = create_chat(env, &cookie).await;
    send_message(
        env,
        &cookie,
        second,
        json!({ "content": "Second question" }),
    )
    .await
    .text()
    .await
    .expect("second answer stream");

    let rows: Vec<Value> = client()
        .get(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("list chats")
        .json()
        .await
        .expect("chat list");
    assert_eq!(rows.len(), 2, "two chats");
    assert_eq!(rows[0]["id"], second.to_string(), "newest first");
    let title = |row: &Value| common::open_text(&cookie, row["title"].as_str().expect("title"));
    assert_eq!(title(&rows[0]), "Second question");
    assert_eq!(title(&rows[1]), "First question about water");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn deleting_a_chat_removes_it_for_good() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid
        .set_reply(Reply::chat_stream(&["Hello", " from lucid"]));
    let (cookie, person_id) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;
    let answer = send_message(
        env,
        &cookie,
        chat_id,
        json!({ "content": "A private question" }),
    )
    .await;
    assert_eq!(answer.status(), 200, "message stored");
    let _ = answer.text().await.expect("answer stream");

    let response = client()
        .delete(format!("http://{}/me/chats/{chat_id}", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("delete chat");
    assert_eq!(response.status(), 204);

    let missing = client()
        .get(format!("http://{}/me/chats/{chat_id}", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("get deleted chat");
    assert_eq!(missing.status(), 404, "deleted chat is gone");

    let rows: Vec<Value> = client()
        .get(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("list chats")
        .json()
        .await
        .expect("chat list");
    assert!(rows.is_empty(), "deleted chat is not listed");

    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("count chats");
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .fetch_one(&pool)
        .await
        .expect("count messages");
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
         WHERE a.person_id = $1",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("count receipts");
    assert_eq!(chats, 0, "chat row is hard-deleted");
    assert_eq!(messages, 0, "chat messages are hard-deleted");
    assert_eq!(receipts, 1, "usage receipt stays");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn history_off_stores_nothing() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    sqlx::query("UPDATE org_settings SET keep_chat_history = false WHERE id")
        .execute(&pool)
        .await
        .expect("history off");
    let (cookie, person_id) = seed_member(env, &pool).await;
    env.lucid.clear();

    let response = client()
        .post(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("create chat");
    assert_eq!(response.status(), 403, "no chat is created");
    assert_eq!(env.lucid.chat_count(), 0, "nothing is asked of the AI");

    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("chat count");
    let messages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM chat_messages m JOIN chats c ON c.id = m.chat_id WHERE c.person_id = $1")
            .bind(person_id)
            .fetch_one(&pool)
            .await
            .expect("message count");
    assert_eq!(chats, 0, "nothing stored");
    assert_eq!(messages, 0, "nothing stored");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn another_member_cannot_read_or_delete_my_chat() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (mine, _) = seed_member(env, &pool).await;
    let (other, _) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &mine).await;
    send_message(
        env,
        &mine,
        chat_id,
        json!({ "content": "Private question" }),
    )
    .await;

    let read = client()
        .get(format!("http://{}/me/chats/{chat_id}", env.addr))
        .header(reqwest::header::COOKIE, &other)
        .send()
        .await
        .expect("other read");
    assert_eq!(read.status(), 404, "another member sees a 404");

    let message = send_message(env, &other, chat_id, json!({ "content": "Hello?" })).await;
    assert_eq!(message.status(), 404, "another member cannot post");

    let delete = client()
        .delete(format!("http://{}/me/chats/{chat_id}", env.addr))
        .header(reqwest::header::COOKIE, &other)
        .send()
        .await
        .expect("other delete");
    assert_eq!(delete.status(), 404, "another member cannot delete");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_guest_can_chat_within_limits() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid
        .set_reply(Reply::chat_stream(&["Guest", " answer"]));
    let cookie = seed_guest(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;

    let response = send_message(env, &cookie, chat_id, json!({ "content": "Hello" })).await;
    assert_eq!(response.status(), 200, "guest message accepted");
    let stream = response.text().await.expect("stream body");
    assert!(stream.contains("Guest"), "guest gets an answer");

    let answer: String = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE chat_id = $1 AND role = 'assistant'",
    )
    .bind(chat_id)
    .fetch_one(&pool)
    .await
    .expect("stored answer");
    assert_eq!(common::open_text(&cookie, &answer), "Guest answer");

    let kind: String = sqlx::query_scalar(
        "SELECT a.kind FROM accounts a JOIN people p ON p.id = a.person_id \
         WHERE p.role = 'guest' ORDER BY a.created_at DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("guest account");
    assert_eq!(kind, "guest");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_refused_question_is_not_stored() {
    // COR-7: the question used to be written before the allowance check.
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    // A positive allowance with spend already past it (and zero grace) puts the
    // member over a real limit, so the engine cuts off. Allowance 0 with no
    // top-up would mean "no limit" and never refuse.
    sqlx::query(
        "UPDATE org_settings SET monthly_allowance_cents = 100, mode = 'enforce', grace_days = 0",
    )
    .execute(&pool)
    .await
    .expect("allowance set");
    let (cookie, person_id) = seed_member(env, &pool).await;
    let account_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM accounts WHERE person_id = $1 ORDER BY created_at LIMIT 1",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("member account");
    sqlx::query(
        "INSERT INTO usage_receipts (account_id, request_id, model, spend_cents, served_by) \
         VALUES ($1, $2, 'phi4-mini:latest', 500, 'lucid')",
    )
    .bind(account_id)
    .bind(format!("spend-{}", Uuid::new_v4()))
    .execute(&pool)
    .await
    .expect("insert spend past the allowance");
    let chat_id = create_chat(env, &cookie).await;

    let response = send_message(env, &cookie, chat_id, json!({ "content": "Say hi" })).await;
    assert_eq!(response.status(), 402, "refused with the allowance message");

    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .fetch_one(&pool)
        .await
        .expect("count messages");
    assert_eq!(messages, 0, "a refused question leaves no trace");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_failed_upstream_stores_nothing_and_charges_nothing() {
    // COR-5/COR-7: an upstream failure must not keep the question or a receipt.
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::Status(400));
    let (cookie, person_id) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;

    let response = send_message(env, &cookie, chat_id, json!({ "content": "Say hi" })).await;
    assert_eq!(response.status(), 502, "the failure is reported");

    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .fetch_one(&pool)
        .await
        .expect("count messages");
    assert_eq!(messages, 0, "no question and no answer");
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM usage_receipts WHERE account_id = \
             (SELECT id FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("count receipts");
    assert_eq!(receipts, 0, "nothing billed");
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM allowance_reservations WHERE account_id = \
             (SELECT id FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("count reservations");
    assert_eq!(held, 0, "the reservation is released");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn regenerate_keeps_the_old_answer_when_the_ai_fails() {
    // COR-6: the old answer was deleted before the new stream existed.
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_stream(&["First answer"]));
    let (cookie, _) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;
    let first = send_message(env, &cookie, chat_id, json!({ "content": "Say hi" })).await;
    assert_eq!(first.status(), 200);
    let _ = first.text().await.expect("first stream");

    env.lucid.set_reply(Reply::Status(400));
    let again = send_message(env, &cookie, chat_id, json!({ "regenerate": true })).await;
    assert_eq!(again.status(), 502, "the failed regenerate is reported");

    let answers: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM chat_messages WHERE chat_id = $1 AND role = 'assistant'",
    )
    .bind(chat_id)
    .fetch_all(&pool)
    .await
    .expect("answers");
    assert_eq!(answers.len(), 1, "one answer");
    assert_eq!(
        common::open_text(&cookie, &answers[0]),
        "First answer",
        "old answer kept"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn every_request_is_billed_even_when_the_provider_repeats_its_id() {
    // COR-8: the fake provider always answers id "chatcmpl-fake".
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_stream(&["One"]));
    let (cookie, person_id) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;

    let first = send_message(env, &cookie, chat_id, json!({ "content": "First" })).await;
    assert_eq!(first.status(), 200);
    let _ = first.text().await.expect("first stream");
    let second = send_message(env, &cookie, chat_id, json!({ "content": "Second" })).await;
    assert_eq!(second.status(), 200);
    let _ = second.text().await.expect("second stream");

    let (receipts, distinct_ids): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(DISTINCT id) FROM usage_receipts WHERE account_id = \
             (SELECT id FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("count receipts");
    assert_eq!(receipts, 2, "both requests are billed");
    assert_eq!(distinct_ids, 2, "each has its own id");
}

/// A provider that sends one answer chunk, waits for `release`, then finishes
/// the stream. Lets a test delete the chat while the answer is streaming.
async fn slow_provider_dispatch(
    State(release): State<Arc<tokio::sync::Notify>>,
    method: Method,
) -> Response {
    if method == Method::GET {
        return axum::Json(json!({
            "object": "list",
            "data": [{ "id": "phi4-mini:latest", "object": "model", "owned_by": "fake" }]
        }))
        .into_response();
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(4);
    tokio::spawn(async move {
        let first = json!({
            "id": "chatcmpl-slow",
            "model": "phi4-mini:latest",
            "choices": [{ "index": 0, "delta": { "content": "Hello" } }]
        });
        if tx
            .send(Ok(Bytes::from(format!("data: {first}\n\n"))))
            .await
            .is_err()
        {
            return;
        }
        release.notified().await;
        let usage = json!({
            "id": "chatcmpl-slow",
            "model": "phi4-mini:latest",
            "choices": [],
            "usage": { "prompt_tokens": 7, "completion_tokens": 3 }
        });
        let _ = tx
            .send(Ok(Bytes::from(format!(
                "data: {usage}\n\ndata: [DONE]\n\n"
            ))))
            .await;
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(
            tokio_stream::wrappers::ReceiverStream::new(rx),
        ))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn start_slow_provider(release: Arc<tokio::sync::Notify>) -> String {
    let app = Router::new()
        .fallback(slow_provider_dispatch)
        .with_state(release);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow provider");
    let addr = listener.local_addr().expect("slow provider addr");
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("slow provider serve");
    });
    format!("http://{addr}/v1")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_receipt_is_saved_when_the_chat_is_deleted_mid_stream() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (cookie, person_id) = seed_member(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;

    let release = Arc::new(tokio::sync::Notify::new());
    let slow_url = start_slow_provider(release.clone()).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(&slow_url)
        .execute(&pool)
        .await
        .expect("point lucid at the slow provider");

    // The provider sends one chunk and waits. Once the response headers arrive
    // the question is stored and the answer is still streaming.
    let response = send_message(env, &cookie, chat_id, json!({ "content": "Delete me" })).await;
    assert_eq!(response.status(), 200, "message accepted");
    let questions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chat_messages WHERE chat_id = $1 AND role = 'user'",
    )
    .bind(chat_id)
    .fetch_one(&pool)
    .await
    .expect("count questions");
    assert_eq!(questions, 1, "question is stored before the answer streams");

    let deleted = client()
        .delete(format!("http://{}/me/chats/{chat_id}", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("delete chat");
    assert_eq!(deleted.status(), 204, "chat deleted mid-stream");

    release.notify_one();
    let stream = response.text().await.expect("stream body");
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(env.lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid back at the fake");

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM usage_receipts WHERE account_id = \
             (SELECT id FROM accounts WHERE person_id = $1)",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .expect("count receipts");
    assert_eq!(receipts, 1, "the receipt is still saved");
    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("count chats");
    assert_eq!(chats, 0, "the chat stays deleted");
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .fetch_one(&pool)
        .await
        .expect("count messages");
    assert_eq!(messages, 0, "the answer is not saved into a deleted chat");
    assert!(
        stream.contains("\"done\":true"),
        "the final event is sent: {stream}"
    );
    assert!(
        stream.contains("\"receipt_id\":\""),
        "the final event reports the saved receipt: {stream}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn chats_past_the_retention_time_are_not_shown() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (cookie, _) = seed_member(env, &pool).await;
    let old = create_chat(env, &cookie).await;
    let new = create_chat(env, &cookie).await;
    sqlx::query(
        "UPDATE chats SET created_at = now() - interval '31 days', \
             updated_at = now() - interval '31 days' WHERE id = $1",
    )
    .bind(old)
    .execute(&pool)
    .await
    .expect("age the chat");
    sqlx::query("UPDATE org_settings SET chat_retention_days = 30 WHERE id")
        .execute(&pool)
        .await
        .expect("retention");

    let listed: Value = client()
        .get(format!("http://{}/me/chats", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("list chats")
        .json()
        .await
        .expect("list json");
    let ids: Vec<&str> = listed
        .as_array()
        .expect("chat list")
        .iter()
        .filter_map(|chat| chat["id"].as_str())
        .collect();
    assert_eq!(ids, [new.to_string()]);

    let opened = client()
        .get(format!("http://{}/me/chats/{old}", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("open old chat");
    assert_eq!(opened.status(), 404, "an old chat cannot be opened");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_guest_is_refused_when_the_spending_total_cannot_be_read() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid
        .set_reply(Reply::chat_stream(&["Guest", " answer"]));
    let cookie = seed_guest(env, &pool).await;
    let chat_id = create_chat(env, &cookie).await;
    // A total too large to read, outside the current allowance period, so
    // only the guest limit's own sum meets it.
    sqlx::query(
        "INSERT INTO usage_receipts (account_id, request_id, model, spend_cents, created_at) \
         SELECT id, 'unreadable', 'test-model', 1e19, now() - interval '2 years' \
         FROM accounts WHERE kind = 'guest' ORDER BY created_at DESC LIMIT 1",
    )
    .execute(&pool)
    .await
    .expect("receipt");

    let response = send_message(env, &cookie, chat_id, json!({ "content": "Hello" })).await;
    assert_eq!(response.status(), 503);
    let body: Value = response.json().await.expect("error json");
    assert_eq!(body["code"], "allowance_unavailable", "{body}");
}
