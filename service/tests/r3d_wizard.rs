//! Redesign step R3d: the setup wizard.
//!
//! Certificate checks, the TLS start choice and self-signed generation run
//! without a database. Saved progress, the TLS settings and the test chat go
//! through the real routes against a throwaway Postgres database and a fake
//! OpenAI-compatible provider.

mod common;

use std::path::{Path, PathBuf};

use common::{env_var, fake_provider, fresh_database, serve, state, Reply};
use rcgen::{date_time_ymd, CertificateParams, DnType, KeyPair};
use serde_json::{json, Value};
use towncompute_service::{choose_tls, AcmeChoice, TlsChoice};
use uuid::Uuid;

// ---------------------------------------------------------------- cert helpers

fn write_pair(dir: &Path, name: &str, host: &str, expired: bool) -> (PathBuf, PathBuf) {
    let mut params = CertificateParams::new(vec![host.to_string()]).expect("params");
    params
        .distinguished_name
        .push(DnType::CommonName, host.to_string());
    if expired {
        params.not_before = date_time_ymd(2019, 1, 1);
        params.not_after = date_time_ymd(2020, 1, 1);
    }
    let key = KeyPair::generate().expect("key");
    let cert = params.self_signed(&key).expect("self signed");
    let cert_path = dir.join(format!("{name}-cert.pem"));
    let key_path = dir.join(format!("{name}-key.pem"));
    std::fs::write(&cert_path, cert.pem()).expect("write cert");
    std::fs::write(&key_path, key.serialize_pem()).expect("write key");
    (cert_path, key_path)
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "towncompute-r3d-{label}-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

// ------------------------------------------------------------------ unit tests

#[test]
fn tls_choice_env_wins_over_saved_settings() {
    let data = Path::new("C:/tmp/data");
    let choice = choose_tls(
        Some(PathBuf::from("env-cert.pem")),
        Some(PathBuf::from("env-key.pem")),
        Some("self_signed"),
        Some("wizard-cert.pem"),
        Some("wizard-key.pem"),
        AcmeChoice {
            domain: None,
            staging: true,
        },
        data,
    );
    assert_eq!(
        choice,
        TlsChoice::Custom {
            cert: PathBuf::from("env-cert.pem"),
            key: PathBuf::from("env-key.pem"),
        }
    );
}

#[test]
fn tls_choice_uses_saved_pair_when_env_is_empty() {
    let data = Path::new("C:/tmp/data");
    let choice = choose_tls(
        None,
        None,
        Some("cert"),
        Some("C:/certs/site.pem"),
        Some("C:/certs/site-key.pem"),
        AcmeChoice {
            domain: None,
            staging: true,
        },
        data,
    );
    assert_eq!(
        choice,
        TlsChoice::Custom {
            cert: PathBuf::from("C:/certs/site.pem"),
            key: PathBuf::from("C:/certs/site-key.pem"),
        }
    );
}

#[test]
fn tls_choice_self_signed_uses_the_data_folder_and_none_is_plain() {
    let data = Path::new("C:/tmp/data");
    assert_eq!(
        choose_tls(
            None,
            None,
            Some("self_signed"),
            None,
            None,
            AcmeChoice {
                domain: None,
                staging: true
            },
            data
        ),
        TlsChoice::SelfSigned {
            cert: PathBuf::from("C:/tmp/data/tls/self-signed-cert.pem"),
            key: PathBuf::from("C:/tmp/data/tls/self-signed-key.pem"),
        }
    );
    assert_eq!(
        choose_tls(
            None,
            None,
            Some("none"),
            None,
            None,
            AcmeChoice {
                domain: None,
                staging: true
            },
            data
        ),
        TlsChoice::None
    );
    assert_eq!(
        choose_tls(
            None,
            None,
            None,
            None,
            None,
            AcmeChoice {
                domain: None,
                staging: true
            },
            data
        ),
        TlsChoice::None
    );
}

#[test]
fn cert_check_accepts_a_matching_pair_that_covers_the_address() {
    let dir = temp_dir("accept");
    let (cert, key) = write_pair(&dir, "site", "ai.example.org", false);
    let cert_pem = std::fs::read(&cert).expect("cert");
    let key_pem = std::fs::read(&key).expect("key");
    let info = towncompute_service::wizard::check_cert_pair(&cert_pem, &key_pem, "ai.example.org")
        .expect("matching pair");
    assert!(info.covers_host);
    assert!(info.host == "ai.example.org");
    assert!(!info.issuer.is_empty());
    assert!(!info.expires_at.is_empty());
}

#[test]
fn cert_check_rejects_a_mismatched_key() {
    let dir = temp_dir("mismatch");
    let (cert, _key) = write_pair(&dir, "one", "ai.example.org", false);
    let (_other_cert, other_key) = write_pair(&dir, "two", "ai.example.org", false);
    let cert_pem = std::fs::read(&cert).expect("cert");
    let key_pem = std::fs::read(&other_key).expect("key");
    let error = towncompute_service::wizard::check_cert_pair(&cert_pem, &key_pem, "ai.example.org")
        .expect_err("mismatch refused");
    assert_eq!(error, "The key does not match the certificate.");
}

#[test]
fn cert_check_rejects_an_expired_certificate() {
    let dir = temp_dir("expired");
    let (cert, key) = write_pair(&dir, "old", "ai.example.org", true);
    let cert_pem = std::fs::read(&cert).expect("cert");
    let key_pem = std::fs::read(&key).expect("key");
    let error = towncompute_service::wizard::check_cert_pair(&cert_pem, &key_pem, "ai.example.org")
        .expect_err("expired refused");
    assert!(error.starts_with("This certificate expired"), "{error}");
}

#[test]
fn cert_check_rejects_an_address_the_certificate_does_not_cover() {
    let dir = temp_dir("host");
    let (cert, key) = write_pair(&dir, "site", "ai.example.org", false);
    let cert_pem = std::fs::read(&cert).expect("cert");
    let key_pem = std::fs::read(&key).expect("key");
    let error =
        towncompute_service::wizard::check_cert_pair(&cert_pem, &key_pem, "other.example.org")
            .expect_err("wrong host refused");
    assert!(error.contains("is not for other.example.org"), "{error}");
}

#[test]
fn self_signed_generation_writes_files_that_load() {
    let dir = temp_dir("self-signed");
    let info = towncompute_service::wizard::generate_self_signed("127.0.0.1", &dir)
        .expect("generate self signed");
    let cert_path = PathBuf::from(&info.cert_path);
    let key_path = PathBuf::from(&info.key_path);
    assert!(cert_path.is_file());
    assert!(key_path.is_file());
    let cert_pem = std::fs::read(&cert_path).expect("cert");
    let key_pem = std::fs::read(&key_path).expect("key");
    let checked = towncompute_service::wizard::check_cert_pair(&cert_pem, &key_pem, "127.0.0.1")
        .expect("load");
    assert!(checked.covers_host);
}

#[test]
fn self_signed_generation_expires_within_a_year_and_is_marked_as_a_test() {
    let dir = temp_dir("one-year");
    let info = towncompute_service::wizard::generate_self_signed("127.0.0.1", &dir)
        .expect("generate self signed");
    let cert_pem = std::fs::read_to_string(&info.cert_path).expect("cert");
    let expires = towncompute_service::health::cert_expiry(&cert_pem).expect("expiry");
    let days = (expires - chrono::Utc::now()).num_days();
    assert!(
        (360..=366).contains(&days),
        "a one-year test certificate, got {days} days"
    );
    assert!(
        towncompute_service::health::is_test_certificate(&cert_pem),
        "the test certificate is marked by its organization name"
    );
}

// --------------------------------------------------------------- database tests

struct TestEnv {
    addr: std::net::SocketAddr,
    data_dir: PathBuf,
    pool: sqlx::PgPool,
}

async fn setup_env(label: &str) -> TestEnv {
    dotenvy::dotenv().ok();
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, _pool_url) = fresh_database(&test_url).await;
    let provider = fake_provider(Reply::chat_reply("Hello from the test chat.")).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(provider.url())
        .execute(&pool)
        .await
        .expect("point lucid at the fake provider");
    let data_dir = temp_dir(label);
    let mut app_state = state(&pool, &provider.url());
    app_state.data_dir = data_dir.clone();
    let addr = serve(app_state).await;
    TestEnv {
        addr,
        data_dir,
        pool,
    }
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

/// Create the first admin through the real setup route and return its cookie.
async fn admin(env: &TestEnv) -> String {
    let response = common::from_here(client().post(format!("http://{}/setup", env.addr)))
        .json(&json!({
            "org_name": "Riverton",
            "name": "Robin Admin",
            "email": format!("admin-{}@example.test", Uuid::new_v4()),
            "password": "correct horse battery staple",
        }))
        .send()
        .await
        .expect("setup");
    assert_eq!(response.status(), 200, "setup");
    set_cookie(&response)
}

async fn get(env: &TestEnv, path: &str, cookie: &str) -> (reqwest::StatusCode, Value) {
    let response = client()
        .get(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("get");
    let status = response.status();
    (
        status,
        response.json::<Value>().await.unwrap_or(Value::Null),
    )
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn setup_progress_is_saved_and_resumed() {
    let env = setup_env("progress").await;
    let cookie = admin(&env).await;

    let (status, body) = get(&env, "/admin/setup", &cookie).await;
    assert_eq!(status, 200);
    assert_eq!(body["step"], 2, "setup starts at the address step");
    assert_eq!(body["completed"], false);

    let saved = client()
        .put(format!("http://{}/admin/setup", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "step": 4, "public_host": "https://AI.Example.org/", "public_port": 443 }))
        .send()
        .await
        .expect("save progress");
    assert_eq!(saved.status(), 200, "save progress");
    let body: Value = saved.json().await.expect("json");
    assert_eq!(body["step"], 4);
    assert_eq!(body["public_host"], "ai.example.org");

    // A later sign-in reads the same place back.
    let (_, resumed) = get(&env, "/admin/setup", &cookie).await;
    assert_eq!(resumed["step"], 4);
    assert_eq!(resumed["public_port"], 443);
    assert_eq!(resumed["completed"], false);

    // Finishing records the time; reopening starts at step 1.
    let done = client()
        .put(format!("http://{}/admin/setup", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "completed": true, "contact": "Help desk, 555-0100" }))
        .send()
        .await
        .expect("finish");
    assert_eq!(done.status(), 200);
    let (_, finished) = get(&env, "/admin/setup", &cookie).await;
    assert_eq!(finished["completed"], true);
    assert!(finished["setup_completed_at"].is_string());
    assert_eq!(finished["step"], 1);
    assert_eq!(finished["support_contact"], "Help desk, 555-0100");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn self_signed_choice_writes_files_and_is_saved() {
    let env = setup_env("tls").await;
    let cookie = admin(&env).await;
    client()
        .put(format!("http://{}/admin/setup", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "step": 3, "public_host": "127.0.0.1", "public_port": 8443 }))
        .send()
        .await
        .expect("address")
        .error_for_status()
        .expect("address saved");

    let response = client()
        .put(format!("http://{}/admin/setup/tls", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "mode": "self_signed" }))
        .send()
        .await
        .expect("make certificate");
    assert_eq!(response.status(), 200, "tls saved");
    let body: Value = response.json().await.expect("json");
    assert_eq!(body["tls_mode"], "self_signed");
    assert_eq!(body["restart_required"], true);
    assert_eq!(
        body["message"],
        "Restart TownCompute to use the new settings."
    );
    assert!(body["certificate"]["covers_host"]
        .as_bool()
        .unwrap_or(false));
    assert!(PathBuf::from(body["tls_cert_path"].as_str().expect("path")).is_file());
    assert!(PathBuf::from(body["tls_key_path"].as_str().expect("path")).is_file());
    assert!(env.data_dir.join("tls").is_dir());

    let (_, state) = get(&env, "/admin/setup", &cookie).await;
    assert_eq!(state["tls_mode"], "self_signed");
    assert_eq!(state["tls_cert_path"], body["tls_cert_path"]);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn test_chat_returns_the_answer_and_receipt_fields() {
    let env = setup_env("chat").await;
    let cookie = admin(&env).await;

    let response = client()
        .post(format!("http://{}/admin/setup/test-chat", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "question": "Say hello." }))
        .send()
        .await
        .expect("test chat");
    assert_eq!(response.status(), 200, "test chat");
    let body: Value = response.json().await.expect("json");
    assert_eq!(body["answer"], "Hello from the test chat.");
    assert_eq!(body["served_by"], "lucid");
    assert_eq!(body["routed_via"], "local");
    assert_eq!(body["trust_label"], "verified-local");
    assert_eq!(body["receipt_verified"], "true");
    assert_eq!(body["phase_receipt"], "receipt-abc");
    assert_eq!(body["provider_kind"], "lucid");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn test_chat_answered_by_a_backup_never_says_this_organization() {
    let env = setup_env("backup").await;
    let cookie = admin(&env).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(common::closed_provider_url())
        .execute(&env.pool)
        .await
        .expect("point lucid at a closed port");
    let backup = fake_provider(Reply::Json {
        status: 200,
        body: json!({
            "id": "chatcmpl-backup",
            "model": "cloud-model",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "Hello from the backup." },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        }),
        headers: vec![],
    })
    .await;
    sqlx::query(
        "INSERT INTO overflow_providers \
         (kind, label, base_url, model, enabled, priority, model_name) \
         VALUES ('openai_compatible', 'Cloud helper', $1, 'cloud-model', true, 1, 'p-backup')",
    )
    .bind(backup.url())
    .execute(&env.pool)
    .await
    .expect("insert backup provider");

    let response = client()
        .post(format!("http://{}/admin/setup/test-chat", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "question": "Say hello." }))
        .send()
        .await
        .expect("test chat");
    assert_eq!(response.status(), 200, "test chat");
    let body: Value = response.json().await.expect("json");
    assert_eq!(body["answer"], "Hello from the backup.");
    assert_eq!(body["served_by"], "Cloud helper");
    assert_eq!(body["provider_kind"], "openai_compatible");
    assert!(
        !body.to_string().contains("this organization's computers"),
        "a backup answer must not be called local: {body}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn test_chat_unreachable_ai_is_plain_words_without_the_invalid_request_prefix() {
    let env = setup_env("unreachable").await;
    let cookie = admin(&env).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(common::closed_provider_url())
        .execute(&env.pool)
        .await
        .expect("point lucid at a closed port");

    let response = client()
        .post(format!("http://{}/admin/setup/test-chat", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({ "question": "Say hello." }))
        .send()
        .await
        .expect("test chat");
    assert_eq!(response.status(), 400, "an unreachable AI is a bad request");
    let body: Value = response.json().await.expect("json");
    assert_eq!(
        body["error"],
        "The AI service on this computer is not answering. Open Your machines to check it."
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn wizard_routes_refuse_non_admins() {
    let env = setup_env("forbidden").await;
    let admin_cookie = admin(&env).await;

    let email = format!("member-{}@example.test", Uuid::new_v4());
    let invite = client()
        .post(format!("http://{}/admin/members/invite", env.addr))
        .header(reqwest::header::COOKIE, &admin_cookie)
        .json(&json!({ "email": email, "display_name": "Test Member" }))
        .send()
        .await
        .expect("invite");
    assert_eq!(invite.status(), 201);
    let token = invite.json::<Value>().await.expect("json")["token"]
        .as_str()
        .expect("token")
        .to_string();
    let accepted = client()
        .post(format!("http://{}/auth/accept-member-invite", env.addr))
        .json(&json!({ "token": token, "name": "Test Member", "password": "member password" }))
        .send()
        .await
        .expect("accept");
    assert_eq!(accepted.status(), 200);
    let member_cookie = set_cookie(&accepted);

    for (method, path, body) in [
        ("GET", "/admin/setup", json!({})),
        ("PUT", "/admin/setup", json!({})),
        (
            "POST",
            "/admin/setup/check-cert",
            json!({ "cert_path": "x", "key_path": "y" }),
        ),
        ("PUT", "/admin/setup/tls", json!({ "mode": "none" })),
        ("POST", "/admin/setup/test-chat", json!({})),
    ] {
        let request = match method {
            "GET" => client().get(format!("http://{}{path}", env.addr)),
            "POST" => client().post(format!("http://{}{path}", env.addr)),
            _ => client().put(format!("http://{}{path}", env.addr)),
        };
        let response = request
            .header(reqwest::header::COOKIE, &member_cookie)
            .json(&body)
            .send()
            .await
            .expect("request");
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        assert_eq!(status, 403, "{method} {path} refuses a member: {body}");
    }
}
