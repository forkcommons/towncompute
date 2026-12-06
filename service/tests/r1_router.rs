//! Redesign step R1: the service's own router, member sign-in, `tc_` keys,
//! guests and HTTPS. A fake OpenAI-compatible provider stands in for the local
//! engine and for backup providers; no gateway is involved.

mod common;

use std::net::SocketAddr;

use common::{env_var, fake_provider, fresh_database, serve, state, FakeProvider, Reply};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

/// Serialize tests: they share one database and change global settings.
static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    lucid: FakeProvider,
    backup: FakeProvider,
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
    let lucid = fake_provider(Reply::chat_reply("hello from lucid")).await;
    let backup = fake_provider(Reply::chat_reply("hello from backup")).await;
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
        backup,
    }
}

async fn pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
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

/// Reset state that tests mutate.
async fn reset_globals(pool: &PgPool) {
    sqlx::query("DELETE FROM overflow_providers")
        .execute(pool)
        .await
        .expect("clear providers");
    sqlx::query("DELETE FROM router_events")
        .execute(pool)
        .await
        .expect("clear router events");
    sqlx::query(
        "UPDATE org_settings SET local_only = false, monthly_allowance_cents = 100000, \
             mode = 'enforce', grace_days = 3, reminder_at_pct = 80 WHERE id",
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

/// Full member invite flow: staff invites, the member sets a password, signs in.
async fn seed_member(env: &TestEnv, pool: &PgPool) -> (String, String, String, Uuid, Uuid) {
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
    let account_id: Uuid = sqlx::query_scalar("SELECT id FROM accounts WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(pool)
        .await
        .expect("member account");
    accept_notice(env, &cookie).await;
    (staff_cookie, email, cookie, person_id, account_id)
}

async fn insert_provider(
    pool: &PgPool,
    kind: &str,
    label: &str,
    base_url: &str,
    model: &str,
    priority: i32,
    budget: Option<i64>,
) -> Uuid {
    let model_name = format!("p-{}", &Uuid::new_v4().simple().to_string()[..8]);
    sqlx::query_scalar(
        "INSERT INTO overflow_providers \
         (kind, label, base_url, model, enabled, priority, model_name, monthly_budget_cents) \
         VALUES ($1, $2, $3, $4, true, $5, $6, $7) RETURNING id",
    )
    .bind(kind)
    .bind(label)
    .bind(base_url)
    .bind(model)
    .bind(priority)
    .bind(model_name)
    .bind(budget)
    .fetch_one(pool)
    .await
    .expect("insert provider")
}

async fn chat(env: &TestEnv, auth: [(&str, &str); 1], body: Value) -> reqwest::Response {
    let mut request = client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .json(&body);
    for (name, value) in auth {
        request = request.header(name, value);
    }
    request.send().await.expect("chat request")
}

fn cookie_auth(cookie: &str) -> [(&'static str, &str); 1] {
    [("cookie", cookie)]
}

fn bearer_auth(key: &str) -> [(&'static str, &str); 1] {
    [(
        "authorization",
        Box::leak(format!("Bearer {key}").into_boxed_str()),
    )]
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn routes_to_local_first_and_records_receipt() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_reply("hello from lucid"));
    let (_, _, cookie, _, account_id) = seed_member(env, &pool).await;
    env.lucid.clear();
    env.backup.clear();

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 200, "chat via lucid");
    let body: Value = response.json().await.expect("reply json");
    assert_eq!(body["choices"][0]["message"]["content"], "hello from lucid");

    assert_eq!(env.lucid.chat_count(), 1, "local provider was called");
    assert_eq!(env.backup.chat_count(), 0, "backup was not called");

    let row: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT served_by, x_lucid_routed_via, model FROM usage_receipts \
         WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(row.0, "lucid");
    assert_eq!(row.1.as_deref(), Some("local"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn strips_fields_the_target_does_not_accept() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_reply("ok"));
    let (_, _, cookie, _, _) = seed_member(env, &pool).await;
    env.lucid.clear();

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({
            "model": "phi4-mini:latest",
            "messages": [{"role":"user","content":"hi"}],
            "temperature": 0.2,
            "extra_headers": {"x-lucid-local-only": "1"},
            "fallbacks": [{"*": ["overflow-x"]}],
            "response_format": {"type": "json_object"}
        }),
    )
    .await;
    assert_eq!(response.status(), 200);
    let sent = env.lucid.last().expect("lucid request");
    assert!(
        sent.body.get("extra_headers").is_none(),
        "extra_headers stripped"
    );
    assert!(sent.body.get("fallbacks").is_none(), "fallbacks stripped");
    assert!(
        sent.body.get("response_format").is_none(),
        "response_format stripped"
    );
    assert_eq!(sent.body["temperature"], 0.2);
    assert!(sent.body.get("messages").is_some());
}

/// A reasoning answer from the fake engine: `think: false` must remove the
/// thinking text and the reasoning fields before the client sees it.
fn reasoning_reply() -> Reply {
    Reply::Json {
        status: 200,
        body: json!({
            "id": "chatcmpl-reasoning",
            "object": "chat.completion",
            "model": "phi4-mini:latest",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "\u{3C}thinking\u{3E}secret plan\u{3C}/thinking\u{3E}The answer.",
                    "reasoning_content": "secret plan",
                    "reasoning": "secret plan"
                },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        }),
        headers: Vec::new(),
    }
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn ollama_fields_are_accepted_when_thinking_is_off() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(reasoning_reply());
    let (_, _, cookie, _, _) = seed_member(env, &pool).await;
    env.lucid.clear();

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({
            "model": "phi4-mini:latest",
            "messages": [{"role":"user","content":"hi"}],
            "think": false,
            "keep_alive": "5m",
            "options": {"num_ctx": 8192}
        }),
    )
    .await;

    // The Ollama fields are not an error and never reach the engine.
    assert_eq!(response.status(), 200, "Ollama fields accepted");
    let body: Value = response.json().await.expect("reply json");
    let message = &body["choices"][0]["message"];
    assert_eq!(message["content"], "The answer.", "thinking text removed");
    assert!(
        message.get("reasoning_content").is_none(),
        "reasoning_content removed"
    );
    assert!(message.get("reasoning").is_none(), "reasoning removed");

    let sent = env.lucid.last().expect("lucid request");
    assert!(sent.body.get("think").is_none(), "think not forwarded");
    assert!(
        sent.body.get("keep_alive").is_none(),
        "keep_alive not forwarded"
    );
    assert!(sent.body.get("options").is_none(), "options not forwarded");
    assert!(sent.body.get("num_ctx").is_none(), "num_ctx not forwarded");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn ollama_fields_keep_reasoning_when_thinking_is_on() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(reasoning_reply());
    let (_, _, cookie, _, _) = seed_member(env, &pool).await;
    env.lucid.clear();

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({
            "model": "phi4-mini:latest",
            "messages": [{"role":"user","content":"hi"}],
            "think": true,
            "keep_alive": 0,
            "options": {"num_ctx": 4096}
        }),
    )
    .await;

    assert_eq!(response.status(), 200, "Ollama fields accepted");
    let body: Value = response.json().await.expect("reply json");
    let message = &body["choices"][0]["message"];
    assert_eq!(
        message["content"], "\u{3C}thinking\u{3E}secret plan\u{3C}/thinking\u{3E}The answer.",
        "reasoning kept when think is true"
    );
    assert_eq!(message["reasoning_content"], "secret plan");

    let sent = env.lucid.last().expect("lucid request");
    assert!(sent.body.get("think").is_none(), "think not forwarded");
    assert!(
        sent.body.get("keep_alive").is_none(),
        "keep_alive not forwarded"
    );
    assert!(sent.body.get("options").is_none(), "options not forwarded");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn ollama_think_false_strips_reasoning_from_a_stream() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::Raw {
        status: 200,
        content_type: "text/event-stream".into(),
        body: [
            "data: {\"id\":\"c1\",\"model\":\"phi4-mini:latest\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\u{3C}thi\",\"reasoning_content\":\"secret\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"model\":\"phi4-mini:latest\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"nking\u{3E}secret plan\u{3C}/thinking\u{3E}The answer.\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"model\":\"phi4-mini:latest\",\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\n",
            "data: [DONE]\n\n",
        ]
        .concat(),
        headers: Vec::new(),
    });
    let (_, _, cookie, _, _) = seed_member(env, &pool).await;
    env.lucid.clear();

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({
            "model": "phi4-mini:latest",
            "messages": [{"role":"user","content":"hi"}],
            "stream": true,
            "think": false,
            "keep_alive": "10m",
            "options": {"num_ctx": 8192}
        }),
    )
    .await;

    assert_eq!(response.status(), 200, "Ollama fields accepted");
    let text = response.text().await.expect("stream body");
    assert!(!text.contains("secret"), "reasoning removed: {text}");
    assert!(text.contains("The answer."), "answer kept: {text}");

    let sent = env.lucid.last().expect("lucid request");
    assert!(sent.body.get("think").is_none(), "think not forwarded");
    assert!(
        sent.body.get("keep_alive").is_none(),
        "keep_alive not forwarded"
    );
    assert!(sent.body.get("options").is_none(), "options not forwarded");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn falls_back_to_a_backup_on_5xx() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, _, cookie, _, account_id) = seed_member(env, &pool).await;
    env.lucid.set_reply(Reply::Status(500));
    env.backup.set_reply(Reply::chat_reply("hello from backup"));
    env.lucid.clear();
    env.backup.clear();
    insert_provider(
        &pool,
        "openai_compatible",
        "Backup",
        &env.backup.url(),
        "backup-model",
        1,
        None,
    )
    .await;

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 200, "fallback answer");
    let body: Value = response.json().await.expect("reply json");
    assert_eq!(
        body["choices"][0]["message"]["content"],
        "hello from backup"
    );
    assert_eq!(env.lucid.chat_count(), 1);
    assert_eq!(env.backup.chat_count(), 1);
    assert_eq!(env.backup.last().unwrap().body["model"], "backup-model");

    let served: Option<String> = sqlx::query_scalar(
        "SELECT served_by FROM usage_receipts WHERE account_id = $1 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(served.as_deref(), Some("Backup"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn connect_error_is_reported_as_unreachable() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, _, cookie, _, _) = seed_member(env, &pool).await;
    env.lucid.set_reply(Reply::Status(500));
    let closed = common::closed_provider_url();
    insert_provider(
        &pool,
        "openai_compatible",
        "Dead",
        &closed,
        "dead-model",
        1,
        None,
    )
    .await;

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 503, "no provider answered");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_never_falls_back() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    sqlx::query("UPDATE org_settings SET local_only = true WHERE id")
        .execute(&pool)
        .await
        .expect("local only on");
    let (_, _, cookie, _, _) = seed_member(env, &pool).await;
    env.lucid.set_reply(Reply::Status(500));
    env.backup.set_reply(Reply::chat_reply("should not happen"));
    env.backup.clear();
    insert_provider(
        &pool,
        "openai_compatible",
        "Backup",
        &env.backup.url(),
        "backup-model",
        1,
        None,
    )
    .await;

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 503, "local-only never falls back");
    assert_eq!(env.backup.chat_count(), 0);

    // The local-only header is sent to the engine.
    let sent = env.lucid.last().expect("lucid request");
    assert_eq!(
        sent.headers
            .get("x-lucid-local-only")
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
    sqlx::query("UPDATE org_settings SET local_only = false WHERE id")
        .execute(&pool)
        .await
        .expect("local only off");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn budget_cap_stops_a_backup_provider() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, _, cookie, _, account_id) = seed_member(env, &pool).await;
    env.lucid.set_reply(Reply::Status(500));
    env.backup.set_reply(Reply::chat_reply("should not happen"));
    env.backup.clear();
    let provider_id = insert_provider(
        &pool,
        "openai_compatible",
        "Capped",
        &env.backup.url(),
        "cap-model",
        1,
        Some(1),
    )
    .await;

    // A usage row already at the cap this month.
    sqlx::query(
        "INSERT INTO usage_receipts (account_id, provider_id, request_id, model, spend_cents, served_by) \
         VALUES ($1, $2, $3, 'cap-model', 5, 'Capped')",
    )
    .bind(account_id)
    .bind(provider_id)
    .bind(format!("prior-{}", Uuid::new_v4()))
    .execute(&pool)
    .await
    .expect("prior spend");

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 503, "capped provider is skipped");
    assert_eq!(env.backup.chat_count(), 0, "capped provider was not called");

    let refused: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM router_events WHERE kind = 'budget_refused' AND provider_id = $1",
    )
    .bind(provider_id)
    .fetch_one(&pool)
    .await
    .expect("event count");
    assert!(refused >= 1, "budget refusal was logged");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn records_tokens_cost_and_receipt_headers() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    sqlx::query(
        "INSERT INTO prices (provider_kind, model, input_per_1k, output_per_1k) \
         VALUES ('lucid', 'phi4-mini:latest', 1, 2) \
         ON CONFLICT (provider_kind, model) DO UPDATE SET \
             input_per_1k = EXCLUDED.input_per_1k, output_per_1k = EXCLUDED.output_per_1k",
    )
    .execute(&pool)
    .await
    .expect("price row");
    let (_, _, cookie, _, account_id) = seed_member(env, &pool).await;
    env.lucid.set_reply(Reply::chat_reply("priced"));

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 200);

    type Row = (
        i32,
        i32,
        f64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let row: Row = sqlx::query_as(
        "SELECT tokens_in, tokens_out, spend_cents::float8, x_lucid_routed_via, \
                    x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt \
             FROM usage_receipts WHERE account_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!((row.0, row.1), (10, 5));
    assert!(
        (row.2 - 0.02).abs() < 1e-9,
        "cost = 10/1000*1 + 5/1000*2: {}",
        row.2
    );
    assert_eq!(row.3.as_deref(), Some("local"));
    assert_eq!(row.4.as_deref(), Some("verified-local"));
    assert_eq!(row.5.as_deref(), Some("true"));
    assert_eq!(row.6.as_deref(), Some("receipt-abc"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn member_can_sign_in_and_chat() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_reply("hello from lucid"));
    let (_, email, _, _, _) = seed_member(env, &pool).await;

    let login = client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": "member password" }))
        .send()
        .await
        .expect("member login");
    assert_eq!(login.status(), 200, "member sign-in");
    let cookie = set_cookie(&login);
    let body: Value = login.json().await.expect("login json");
    assert_eq!(body["role"], "member");

    let me = client()
        .get(format!("http://{}/me", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET /me");
    assert_eq!(me.status(), 200, "member /me");
    let summary: Value = me.json().await.expect("me json");
    assert_eq!(summary["role"], "member");
    assert!(summary["balance_cents"].as_i64().is_some());

    let response = chat(
        env,
        cookie_auth(&cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 200, "member chat with session cookie");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn tc_key_authenticates_the_chat_path() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_reply("hello from lucid"));
    let (staff_cookie, _, _, person_id, _) = seed_member(env, &pool).await;

    let key_response = client()
        .post(format!(
            "http://{}/admin/people/{person_id}/tool-key",
            env.addr
        ))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .send()
        .await
        .expect("create tool key");
    assert_eq!(key_response.status(), 200, "tool key");
    let key: String = key_response.json::<Value>().await.expect("key json")["key"]
        .as_str()
        .expect("key")
        .to_string();
    assert!(key.starts_with("tc_"));

    let response = chat(
        env,
        bearer_auth(&key),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 200, "chat with a tc_ key");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn shared_app_token_path_is_gone() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let _pool = pool(env).await;
    reset_globals(&_pool).await;

    // An arbitrary bearer token (the old shared app token) is refused.
    let response = chat(
        env,
        bearer_auth("test-app-token"),
        json!({ "model": "phi4-mini:latest", "messages": [] }),
    )
    .await;
    assert_eq!(response.status(), 401, "shared app token refused");

    // The old X-TownCompute-User header no longer authenticates anything.
    let response = client()
        .post(format!("http://{}/v1/chat/completions", env.addr))
        .header("authorization", "Bearer test-app-token")
        .header("x-towncompute-user", "someone@example.test")
        .json(&json!({ "model": "phi4-mini:latest", "messages": [] }))
        .send()
        .await
        .expect("header chat");
    assert_eq!(response.status(), 401, "user header path removed");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn guest_session_is_limited() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    env.lucid.set_reply(Reply::chat_reply("hello from lucid"));
    let staff_cookie = seed_staff(env, &pool).await;

    let invite = client()
        .post(format!("http://{}/admin/guests", env.addr))
        .header(reqwest::header::COOKIE, &staff_cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("guest invite");
    assert_eq!(invite.status(), 200, "guest invite");
    let code = invite.json::<Value>().await.expect("guest json")["code"]
        .as_str()
        .expect("code")
        .to_string();

    let redeem = client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({ "code": code, "name": "Guest Person", "email": format!("guest-{}@example.test", Uuid::new_v4()) }))
        .send()
        .await
        .expect("redeem");
    assert_eq!(redeem.status(), 200, "guest redeem");
    let guest_cookie = set_cookie(&redeem);
    let guest_person: Uuid = redeem.json::<Value>().await.expect("redeem json")["guest_person_id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("uuid");
    accept_notice(env, &guest_cookie).await;

    // Below the limit the guest can chat.
    let response = chat(
        env,
        cookie_auth(&guest_cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 200, "guest can chat");

    // Push the account past the cap; the next request is refused.
    let account_id: Uuid = sqlx::query_scalar("SELECT id FROM accounts WHERE person_id = $1")
        .bind(guest_person)
        .fetch_one(&pool)
        .await
        .expect("guest account");
    sqlx::query(
        "INSERT INTO usage_receipts (account_id, request_id, model, spend_cents, served_by) \
         VALUES ($1, $2, 'phi4-mini:latest', 250, 'lucid')",
    )
    .bind(account_id)
    .bind(format!("guest-{}", Uuid::new_v4()))
    .execute(&pool)
    .await
    .expect("guest spend");
    let response = chat(
        env,
        cookie_auth(&guest_cookie),
        json!({ "model": "phi4-mini:latest", "messages": [{"role":"user","content":"hi"}] }),
    )
    .await;
    assert_eq!(response.status(), 402, "guest cap reached");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn admin_routes_refuse_members() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;
    let (_, _, member_cookie, _, _) = seed_member(env, &pool).await;

    let response = client()
        .get(format!("http://{}/admin/people", env.addr))
        .header(reqwest::header::COOKIE, &member_cookie)
        .send()
        .await
        .expect("admin as member");
    assert_eq!(response.status(), 401, "/admin refuses members");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn https_serves_dashboard_and_me() {
    let _guard = TEST_LOCK.lock().await;
    let env = test_env().await;
    let pool = pool(env).await;
    reset_globals(&pool).await;

    // A self-signed certificate for 127.0.0.1 and localhost.
    let params =
        rcgen::CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("cert params");
    let key_pair = rcgen::KeyPair::generate().expect("key pair");
    let cert = params.self_signed(&key_pair).expect("self-signed cert");
    let cert_pem = cert.pem();
    let key_pem = key_pair.serialize_pem();

    // A tiny built dashboard to serve.
    let dir = std::env::temp_dir().join(format!("tc-dashboard-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&dir)
        .await
        .expect("dashboard dir");
    tokio::fs::write(dir.join("index.html"), "<h1>TownCompute index</h1>")
        .await
        .expect("index.html");

    let (email, password) = ("https-staff@example.test".to_string(), "https password");
    create_staff(&pool, &email, "HTTPS Staff", password)
        .await
        .expect("create staff");

    let mut app_state = state(&pool, &env.lucid.url());
    app_state.dashboard_dir = Some(dir.clone());
    app_state.cookie_secure = true;
    towncompute_service::install_crypto_provider();
    let app = towncompute_service::build_app(app_state);
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert_pem.clone().into_bytes(),
        key_pem.into_bytes(),
    )
    .await
    .expect("tls config");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind tls");
    let addr = listener.local_addr().expect("tls addr");
    drop(listener);
    common::runtime().spawn(async move {
        axum_server::bind_rustls(addr, tls)
            .serve(app.into_make_service_with_connect_info::<std::net::SocketAddr>())
            .await
            .expect("serve tls");
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let http = reqwest::Client::builder()
        .add_root_certificate(
            reqwest::Certificate::from_pem(cert_pem.as_bytes()).expect("root cert"),
        )
        .build()
        .expect("tls client");

    let index = http
        .get(format!("https://127.0.0.1:{}/", addr.port()))
        .send()
        .await
        .expect("GET / over TLS");
    assert_eq!(index.status(), 200, "dashboard index over TLS");
    assert!(index
        .text()
        .await
        .expect("index body")
        .contains("TownCompute index"));

    let login = http
        .post(format!("https://127.0.0.1:{}/auth/login", addr.port()))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login over TLS");
    assert_eq!(login.status(), 200, "sign-in over TLS");
    let set_cookie = login
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("ASCII")
        .to_string();
    assert!(
        set_cookie.contains("Secure"),
        "Secure cookie on TLS: {set_cookie}"
    );
    let cookie = set_cookie
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string();

    let me = http
        .get(format!("https://127.0.0.1:{}/me", addr.port()))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET /me over TLS");
    assert_eq!(me.status(), 200, "/me over TLS");
    let _ = tokio::fs::remove_dir_all(&dir).await;
}
