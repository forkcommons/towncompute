//! End-to-end proof for plan step 8b (updated for R1): the backup provider list
//! and per-kind routing. Fake providers stand in for every backend.

mod common;

use std::net::SocketAddr;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const COOP_BASE: &str = "https://gateway.inference.coop/v1";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    lucid: common::FakeProvider,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static PROVIDERS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let lucid = common::fake_provider(common::Reply::chat_reply("from lucid")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(lucid.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake");
    sqlx::query("UPDATE org_settings SET monthly_allowance_cents = 100000, mode = 'enforce', grace_days = 3 WHERE id")
        .execute(&pool)
        .await
        .expect("allow chat");
    let addr = common::serve(common::state(&pool, &lucid.url())).await;
    TestEnv {
        addr,
        db_url,
        lucid,
    }
}

async fn test_pool(env: &TestEnv) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
}

async fn seed_staff_session(pool: &PgPool, addr: SocketAddr) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(response.status(), 200, "staff login");
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

async fn seed_member_with_key(pool: &PgPool) -> (Uuid, String) {
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) \
         VALUES ('Member', $1, 'member') RETURNING id",
    )
    .bind(format!("member-{}@example.test", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("insert member");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .expect("insert account");
    sqlx::query(
        "UPDATE people SET notice_accepted_version =              (SELECT member_notice_version FROM org_settings WHERE id),              notice_accepted_at = now() WHERE id = $1",
    )
    .bind(person_id)
    .execute(pool)
    .await
    .expect("accept notice");

    let key = format!("tc_{}", Uuid::new_v4());
    let hash: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    sqlx::query("INSERT INTO tool_api_keys (person_id, key_hash, last4) VALUES ($1, $2, $3)")
        .bind(person_id)
        .bind(hash)
        .bind(&key[key.len() - 4..])
        .execute(pool)
        .await
        .expect("insert key");
    (account_id, key)
}

async fn list_providers(addr: SocketAddr, cookie: &str) -> Vec<Value> {
    reqwest::Client::new()
        .get(format!("http://{addr}/admin/overflow"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET /admin/overflow")
        .json()
        .await
        .expect("provider list")
}

async fn create_provider(
    addr: SocketAddr,
    cookie: &str,
    body: Value,
) -> (reqwest::StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/admin/overflow"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("POST /admin/overflow");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

async fn create_ok(addr: SocketAddr, cookie: &str, body: Value) -> Value {
    let (status, value) = create_provider(addr, cookie, body).await;
    assert_eq!(status, 201, "create provider: {value}");
    value
}

async fn delete_provider(addr: SocketAddr, cookie: &str, id: &str) -> reqwest::StatusCode {
    reqwest::Client::new()
        .delete(format!("http://{addr}/admin/overflow/{id}"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("DELETE /admin/overflow/:id")
        .status()
}

async fn delete_all(addr: SocketAddr, cookie: &str) {
    for provider in list_providers(addr, cookie).await {
        let id = provider["id"].as_str().expect("provider id");
        let _ = delete_provider(addr, cookie, id).await;
    }
}

async fn test_provider(addr: SocketAddr, cookie: &str, id: &str) -> Value {
    reqwest::Client::new()
        .post(format!("http://{addr}/admin/overflow/{id}/test"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("POST test")
        .json()
        .await
        .expect("test JSON")
}

async fn inject(addr: SocketAddr, key: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .expect("POST /v1/chat/completions")
}

async fn served_by(pool: &PgPool, account_id: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "SELECT served_by FROM usage_receipts WHERE account_id = $1 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .expect("read served_by")
}

const KIND_BODIES: &[(&str, &str, &str)] = &[
    ("coop", COOP_BASE, "deepseek-flash-green"),
    ("ollama", "http://127.0.0.1:11434", "phi4-mini:latest"),
    (
        "openai_compatible",
        "http://127.0.0.1:18000/v1",
        "local-model",
    ),
    (
        "azure_openai",
        "https://example.openai.azure.com",
        "my-deployment",
    ),
];

fn provider_body(kind: &str, base_url: &str, model: &str, enabled: bool) -> Value {
    let mut body = json!({
        "kind": kind,
        "label": format!("{kind} test"),
        "base_url": base_url,
        "model": model,
        "enabled": enabled,
    });
    if kind == "coop" || kind == "azure_openai" || kind == "openai_compatible" {
        body["api_key"] = json!(format!("sk-{kind}-1234"));
    }
    if kind == "azure_openai" {
        body["api_version"] = json!("2024-10-21");
    }
    body
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn list_never_returns_keys() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all(env.addr, &cookie).await;

    let secret = "sk-list-secret-never-echo-4321";
    let created = create_ok(
        env.addr,
        &cookie,
        json!({
            "kind": "coop",
            "label": "Co-op list test",
            "base_url": COOP_BASE,
            "model": "deepseek-flash-green",
            "enabled": false,
            "api_key": secret,
        }),
    )
    .await;
    assert_eq!(created["key_set"], true);
    assert_eq!(created["key_last4"], "4321");
    assert!(created.get("api_key").is_none(), "no api_key field");

    let listed = list_providers(env.addr, &cookie).await;
    let rendered = Value::Array(listed.clone()).to_string();
    assert!(
        !rendered.contains(secret) && !rendered.contains("never-echo"),
        "the list never returns the key: {rendered}"
    );
    let row = listed
        .iter()
        .find(|row| row["id"] == created["id"])
        .expect("created provider listed");
    assert_eq!(row["key_last4"], "4321");

    delete_all(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn create_each_kind_is_stored() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all(env.addr, &cookie).await;

    for (kind, base, model) in KIND_BODIES {
        let created = create_ok(env.addr, &cookie, provider_body(kind, base, model, true)).await;
        assert_eq!(created["kind"], *kind);
        let name = created["model_name"].as_str().expect("model_name");
        assert!(name.starts_with("overflow-"), "model name: {name}");
        assert_eq!(created["base_url"], *base);
        assert_eq!(created["model"], *model);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM overflow_providers")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, KIND_BODIES.len() as i64);

    delete_all(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn disable_and_delete() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all(env.addr, &cookie).await;

    let created = create_ok(
        env.addr,
        &cookie,
        provider_body(
            "openai_compatible",
            "http://127.0.0.1:18000/v1",
            "local-model",
            true,
        ),
    )
    .await;
    let id = created["id"].as_str().expect("id");

    let mut body = provider_body(
        "openai_compatible",
        "http://127.0.0.1:18000/v1",
        "local-model",
        false,
    );
    body["api_key"] = json!(Value::Null);
    let response = reqwest::Client::new()
        .put(format!("http://{}/admin/overflow/{id}", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&body)
        .send()
        .await
        .expect("PUT provider");
    assert_eq!(response.status(), 200);
    let enabled: bool = sqlx::query_scalar("SELECT enabled FROM overflow_providers WHERE id = $1")
        .bind(Uuid::parse_str(id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("row");
    assert!(!enabled, "disabled");

    assert_eq!(delete_provider(env.addr, &cookie, id).await, 204);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM overflow_providers WHERE id = $1")
        .bind(Uuid::parse_str(id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, 0, "deleted");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn order_sets_priority() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all(env.addr, &cookie).await;

    let first = create_ok(
        env.addr,
        &cookie,
        provider_body("openai_compatible", "http://127.0.0.1:18000/v1", "a", true),
    )
    .await;
    let second = create_ok(
        env.addr,
        &cookie,
        provider_body("openai_compatible", "http://127.0.0.1:18001/v1", "b", true),
    )
    .await;
    let ids = json!([second["id"].clone(), first["id"].clone()]);
    let ordered: Vec<Value> = reqwest::Client::new()
        .put(format!("http://{}/admin/overflow/order", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "ids": ids }))
        .send()
        .await
        .expect("PUT order")
        .json()
        .await
        .expect("ordered list");
    assert_eq!(ordered[0]["id"], second["id"]);
    assert_eq!(ordered[1]["id"], first["id"]);

    delete_all(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn test_route_per_kind() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    delete_all(env.addr, &cookie).await;

    // ollama: GET /api/tags
    let ollama = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [{ "name": "phi4-mini:latest" }]
        })))
        .mount(&ollama)
        .await;
    let created = create_ok(
        env.addr,
        &cookie,
        provider_body("ollama", &ollama.uri(), "phi4-mini:latest", true),
    )
    .await;
    let result = test_provider(env.addr, &cookie, created["id"].as_str().unwrap()).await;
    assert_eq!(result["ok"], true, "ollama test: {result}");

    // openai_compatible: GET /v1/models
    let openai = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "local-model" }]
        })))
        .mount(&openai)
        .await;
    let created = create_ok(
        env.addr,
        &cookie,
        provider_body(
            "openai_compatible",
            &format!("{}/v1", openai.uri()),
            "local-model",
            true,
        ),
    )
    .await;
    let result = test_provider(env.addr, &cookie, created["id"].as_str().unwrap()).await;
    assert_eq!(result["ok"], true, "openai test: {result}");

    // azure_openai: GET /openai/deployments?api-version=...
    let azure = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/openai/deployments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [{ "id": "my-deployment" }]
        })))
        .mount(&azure)
        .await;
    let created = create_ok(
        env.addr,
        &cookie,
        provider_body("azure_openai", &azure.uri(), "my-deployment", true),
    )
    .await;
    let result = test_provider(env.addr, &cookie, created["id"].as_str().unwrap()).await;
    assert_eq!(result["ok"], true, "azure test: {result}");

    delete_all(env.addr, &cookie).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn each_kind_routes_through_the_router() {
    let _lock = PROVIDERS_LOCK.lock().await;
    let env = test_env().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;

    let cases = [
        ("coop", "coop-model"),
        ("ollama", "ollama-model"),
        ("openai_compatible", "openai-model"),
        ("azure_openai", "azure-deployment"),
    ];
    for (kind, model) in cases {
        delete_all(env.addr, &cookie).await;
        let backend = common::fake_provider(common::Reply::chat_reply("from backup")).await;
        env.lucid.set_reply(common::Reply::Status(500));
        let base = if kind == "azure_openai" {
            format!("http://{}", backend.addr())
        } else {
            backend.url()
        };
        create_ok(env.addr, &cookie, provider_body(kind, &base, model, true)).await;

        let (account_id, key) = seed_member_with_key(&pool).await;
        let response = inject(
            env.addr,
            &key,
            json!({ "model": "phi4-mini:latest", "messages": [{ "role": "user", "content": "hi" }] }),
        )
        .await;
        let status = response.status();
        let text = response.text().await.expect("reply body");
        assert_eq!(status, 200, "{kind} fallback: {text}");
        assert!(text.contains("from backup"), "{kind} answered: {text}");

        let sent = backend.last().expect("backend request");
        assert_eq!(sent.body["model"], model, "{kind} sends its model");
        if kind == "azure_openai" {
            assert_eq!(
                sent.headers.get("api-key").and_then(|v| v.to_str().ok()),
                Some("sk-azure_openai-1234"),
                "azure uses the api-key header"
            );
        }
        let served = served_by(&pool, account_id).await;
        assert!(served.is_some(), "{kind} recorded served_by");
    }

    delete_all(env.addr, &cookie).await;
}
