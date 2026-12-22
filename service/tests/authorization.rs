//! Authorization audit fixes for the `fix/audit-authz` branch.
//!
//! Every test here creates its own throwaway database; they need Postgres at
//! `TEST_DATABASE_URL` (see `.env`).

mod common;

use std::net::SocketAddr;

use reqwest::{Client, Response, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use uuid::Uuid;

const PASSWORD: &str = "correct horse battery staple";

struct Env {
    addr: SocketAddr,
    pool: PgPool,
}

async fn env() -> Env {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let state = common::state(&pool, "http://127.0.0.1:1/v1");
    let addr = common::serve(state).await;
    Env { addr, pool }
}

fn client() -> Client {
    Client::new()
}

async fn login(env: &Env, email: &str, password: &str) -> Response {
    client()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login")
}

async fn cookie_of(response: &Response) -> String {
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

async fn sign_in(env: &Env, email: &str) -> String {
    let response = login(env, email, PASSWORD).await;
    assert_eq!(response.status(), StatusCode::OK, "sign in as {email}");
    cookie_of(&response).await
}

/// A staff person who is not an administrator: the role the audit found could
/// reach admin-only work.
async fn seed_non_admin(env: &Env, email: &str, name: &str) -> Uuid {
    let id = create_staff(&env.pool, email, name, PASSWORD)
        .await
        .expect("create staff");
    sqlx::query("UPDATE people SET staff_role = 'staff' WHERE id = $1")
        .bind(id)
        .execute(&env.pool)
        .await
        .expect("demote to plain staff");
    id
}

async fn seed_admin(env: &Env, email: &str, name: &str) -> Uuid {
    create_staff(&env.pool, email, name, PASSWORD)
        .await
        .expect("create staff")
}

async fn post(env: &Env, path: &str, cookie: &str, body: Value) -> Response {
    client()
        .post(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("POST")
}

async fn put(env: &Env, path: &str, cookie: &str, body: Value) -> Response {
    client()
        .put(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("PUT")
}

async fn body(response: Response) -> Value {
    response.json().await.unwrap_or(Value::Null)
}

/// Create a member and account directly, returning `(person_id, account_id)`.
async fn seed_member(env: &Env, email: &str) -> (Uuid, Uuid) {
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('A Member', $1, 'member') \
         RETURNING id",
    )
    .bind(email)
    .fetch_one(&env.pool)
    .await
    .expect("insert member");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&env.pool)
    .await
    .expect("insert account");
    (person_id, account_id)
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn plain_staff_cannot_top_up_an_account() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        seed_non_admin(&env, "staff@example.test", "Plain Staff").await;
        let (_, account_id) = seed_member(&env, "member@example.test").await;
        let staff = sign_in(&env, "staff@example.test").await;
        let admin = sign_in(&env, "root@example.test").await;

        let refused = post(
            &env,
            &format!("/admin/accounts/{account_id}/topup"),
            &staff,
            json!({ "amount_cents": 5000 }),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::FORBIDDEN,
            "staff cannot mint credit"
        );

        let allowed = post(
            &env,
            &format!("/admin/accounts/{account_id}/topup"),
            &admin,
            json!({ "amount_cents": 5000 }),
        )
        .await;
        assert_eq!(allowed.status(), StatusCode::OK, "an admin can");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn plain_staff_cannot_create_or_change_members() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        seed_non_admin(&env, "staff@example.test", "Plain Staff").await;
        let (member_id, _) = seed_member(&env, "member@example.test").await;
        let staff = sign_in(&env, "staff@example.test").await;

        let created = post(
            &env,
            "/admin/people",
            &staff,
            json!({ "display_name": "New Person", "email": "new@example.test" }),
        )
        .await;
        assert_eq!(
            created.status(),
            StatusCode::FORBIDDEN,
            "staff cannot create people"
        );

        for action in ["suspend", "restore", "remove"] {
            let response = post(
                &env,
                &format!("/admin/people/{member_id}/{action}"),
                &staff,
                json!({}),
            )
            .await;
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "staff cannot {action} a resident"
            );
        }
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn plain_staff_cannot_mint_another_persons_tool_key() {
    common::runtime().block_on(async {
        let env = env().await;
        let admin_id = seed_admin(&env, "root@example.test", "Root").await;
        seed_non_admin(&env, "staff@example.test", "Plain Staff").await;
        let staff = sign_in(&env, "staff@example.test").await;

        let refused = post(
            &env,
            &format!("/admin/people/{admin_id}/tool-key"),
            &staff,
            json!({}),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::FORBIDDEN,
            "staff cannot mint a key for the admin"
        );
        env.pool.close().await;
    });
}

fn guest_code_hash(code: &str) -> String {
    Sha256::digest(code.trim().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn seed_guest_invite(env: &Env, invited_by: Uuid, code: &str) {
    sqlx::query(
        "INSERT INTO guests (invited_by, code_hash, expires_at) \
         VALUES ($1, $2, now() + interval '30 days')",
    )
    .bind(invited_by)
    .bind(guest_code_hash(code))
    .execute(&env.pool)
    .await
    .expect("insert guest invite");
}

async fn redeem(env: &Env, code: &str, email: &str) -> Response {
    client()
        .post(format!("http://{}/guest/redeem", env.addr))
        .json(&json!({ "code": code, "name": "A Guest", "email": email }))
        .send()
        .await
        .expect("POST /guest/redeem")
}

async fn seed_guest(env: &Env, email: &str) -> Uuid {
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('A Guest', $1, 'guest') \
         RETURNING id",
    )
    .bind(email)
    .fetch_one(&env.pool)
    .await
    .expect("insert guest");
    sqlx::query("INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'guest', 'active')")
        .bind(person_id)
        .execute(&env.pool)
        .await
        .expect("insert guest account");
    person_id
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_member_invite_cannot_rewrite_a_staff_account() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        seed_non_admin(&env, "staff@example.test", "Plain Staff").await;
        let admin_id = seed_admin(&env, "other-admin@example.test", "Other Admin").await;
        let staff = sign_in(&env, "staff@example.test").await;
        let root = sign_in(&env, "root@example.test").await;

        // Plain staff cannot invite an address that already belongs to
        // someone.
        let refused = post(
            &env,
            "/admin/members/invite",
            &staff,
            json!({ "email": "other-admin@example.test" }),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::FORBIDDEN,
            "staff cannot invite an existing admin"
        );

        // An admin can make the invite, but accepting it must not rewrite the
        // staff person's role.
        let made = post(
            &env,
            "/admin/members/invite",
            &root,
            json!({ "email": "other-admin@example.test" }),
        )
        .await;
        assert_eq!(made.status(), StatusCode::CREATED);
        let token = body(made).await["token"]
            .as_str()
            .expect("invite token")
            .to_string();
        let accepted = client()
            .post(format!("http://{}/auth/accept-member-invite", env.addr))
            .json(&json!({
                "token": token,
                "name": "Renamed",
                "password": "a brand new password",
            }))
            .send()
            .await
            .expect("accept invite");
        assert_eq!(
            accepted.status(),
            StatusCode::BAD_REQUEST,
            "a staff address cannot accept a member invite"
        );

        let (role, staff_role, name): (String, Option<String>, String) =
            sqlx::query_as("SELECT role, staff_role, display_name FROM people WHERE id = $1")
                .bind(admin_id)
                .fetch_one(&env.pool)
                .await
                .expect("load admin");
        assert_eq!(role, "staff", "role preserved");
        assert_eq!(staff_role.as_deref(), Some("admin"), "admin role preserved");
        assert_eq!(name, "Other Admin", "name preserved");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_guest_cannot_reset_into_a_password_account() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        let guest_id = seed_guest(&env, "guest@example.test").await;
        let (member_id, _) = seed_member(&env, "member@example.test").await;

        // Email must be configured for forgot-password to make a reset row.
        sqlx::query(
            "UPDATE org_settings SET smtp_host = 'mail.example.test', \
                 smtp_from_address = 'hub@example.test', smtp_security = 'starttls' WHERE id",
        )
        .execute(&env.pool)
        .await
        .expect("configure email");
        sqlx::query("INSERT INTO known_origins (origin) VALUES ('http://localhost:8090')")
            .execute(&env.pool)
            .await
            .expect("remember the dashboard origin");

        for email in ["guest@example.test", "member@example.test"] {
            let response = client()
                .post(format!("http://{}/auth/forgot-password", env.addr))
                .json(&json!({
                    "email": email,
                    "invite_base": "http://localhost:8090",
                }))
                .send()
                .await
                .expect("forgot password");
            assert_eq!(response.status(), StatusCode::OK);
        }
        let guest_resets: i64 =
            sqlx::query_scalar("SELECT count(*) FROM password_resets WHERE person_id = $1")
                .bind(guest_id)
                .fetch_one(&env.pool)
                .await
                .expect("count guest resets");
        let member_resets: i64 =
            sqlx::query_scalar("SELECT count(*) FROM password_resets WHERE person_id = $1")
                .bind(member_id)
                .fetch_one(&env.pool)
                .await
                .expect("count member resets");
        assert_eq!(guest_resets, 0, "a guest gets no reset link");
        assert_eq!(member_resets, 1, "a member does");

        // Even a reset row planted for a guest must not create a password.
        let token = "a-planted-guest-reset-token";
        let hash = sha2::Sha256::digest(token.as_bytes()).to_vec();
        sqlx::query(
            "INSERT INTO password_resets (person_id, token_hash, expires_at) \
             VALUES ($1, $2, now() + interval '1 hour')",
        )
        .bind(guest_id)
        .bind(&hash)
        .execute(&env.pool)
        .await
        .expect("plant guest reset");
        let response = client()
            .post(format!("http://{}/auth/reset-password", env.addr))
            .json(&json!({ "token": token, "password": "a brand new password" }))
            .send()
            .await
            .expect("reset password");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let credentials: i64 =
            sqlx::query_scalar("SELECT count(*) FROM member_credentials WHERE person_id = $1")
                .bind(guest_id)
                .fetch_one(&env.pool)
                .await
                .expect("count guest credentials");
        assert_eq!(credentials, 0, "a guest never gets a password");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn guest_expiry_removes_any_password_credential() {
    common::runtime().block_on(async {
        let env = env().await;
        let guest_id = seed_guest(&env, "expiring@example.test").await;
        sqlx::query(
            "INSERT INTO guests (invited_by, code_hash, expires_at, redeemed_at, guest_person_id) \
             VALUES ($1, $2, now() - interval '1 minute', now() - interval '61 days', $1)",
        )
        .bind(guest_id)
        .bind(format!("hash-{guest_id}"))
        .execute(&env.pool)
        .await
        .expect("insert expired guest");
        let hash = towncompute_service::auth::hash_password("a guest password").expect("hash");
        sqlx::query("INSERT INTO member_credentials (person_id, password_hash) VALUES ($1, $2)")
            .bind(guest_id)
            .bind(hash)
            .execute(&env.pool)
            .await
            .expect("plant credential");

        let state = common::state(&env.pool, "http://127.0.0.1:1/v1");
        towncompute_service::guests::expire_due(&state, chrono::Utc::now())
            .await
            .expect("expire guests");
        let credentials: i64 =
            sqlx::query_scalar("SELECT count(*) FROM member_credentials WHERE person_id = $1")
                .bind(guest_id)
                .fetch_one(&env.pool)
                .await
                .expect("count credentials");
        assert_eq!(credentials, 0, "an expired guest has no password");
        env.pool.close().await;
    });
}

fn now_code(secret: &str, offset_steps: i64) -> String {
    let seconds = chrono::Utc::now().timestamp() + offset_steps * 30;
    towncompute_service::totp::code_at(secret, seconds).expect("valid secret")
}

async fn enable_two_step(env: &Env, cookie: &str) -> String {
    let started = post(env, "/me/two-step/start", cookie, json!({})).await;
    assert_eq!(started.status(), StatusCode::OK, "start two-step");
    let secret = body(started).await["secret"]
        .as_str()
        .expect("secret")
        .to_string();
    let confirmed = post(
        env,
        "/me/two-step/confirm",
        cookie,
        json!({ "code": now_code(&secret, 0) }),
    )
    .await;
    assert_eq!(confirmed.status(), StatusCode::OK, "confirm two-step");
    secret
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn second_step_attempts_are_capped_and_keep_the_lock() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        let cookie = sign_in(&env, "root@example.test").await;
        enable_two_step(&env, &cookie).await;

        let response = login(&env, "root@example.test", PASSWORD).await;
        let challenge = body(response).await["challenge"]
            .as_str()
            .expect("challenge")
            .to_string();

        // Five wrong codes: the challenge is spent and the account locks.
        let mut statuses = Vec::new();
        for _ in 0..5 {
            let response = post(
                &env,
                "/auth/two-step",
                "",
                json!({ "challenge": challenge, "code": "000000" }),
            )
            .await;
            statuses.push(response.status());
        }
        assert_eq!(statuses[0], StatusCode::FORBIDDEN);
        assert_eq!(
            statuses[4],
            StatusCode::TOO_MANY_REQUESTS,
            "the fifth wrong code locks the account: {statuses:?}"
        );

        // The spent challenge cannot be tried again.
        let again = post(
            &env,
            "/auth/two-step",
            "",
            json!({ "challenge": challenge, "code": "000000" }),
        )
        .await;
        assert_eq!(again.status(), StatusCode::BAD_REQUEST);

        // A right password does not clear the lock before the second step.
        let locked = login(&env, "root@example.test", PASSWORD).await;
        assert_eq!(
            locked.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "the password step must not lift the lock"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn replacing_two_step_needs_the_current_password() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        let cookie = sign_in(&env, "root@example.test").await;
        enable_two_step(&env, &cookie).await;

        let refused = post(&env, "/me/two-step/start", &cookie, json!({})).await;
        assert_eq!(
            refused.status(),
            StatusCode::BAD_REQUEST,
            "password required"
        );
        let refused = post(
            &env,
            "/me/two-step/start",
            &cookie,
            json!({ "password": "wrong password" }),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::BAD_REQUEST,
            "wrong password refused"
        );

        let started = post(
            &env,
            "/me/two-step/start",
            &cookie,
            json!({ "password": PASSWORD }),
        )
        .await;
        assert_eq!(started.status(), StatusCode::OK);
        let secret = body(started).await["secret"]
            .as_str()
            .expect("secret")
            .to_string();

        let refused = post(
            &env,
            "/me/two-step/confirm",
            &cookie,
            json!({ "code": now_code(&secret, 0) }),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::BAD_REQUEST,
            "password required to confirm"
        );

        let confirmed = post(
            &env,
            "/me/two-step/confirm",
            &cookie,
            json!({ "code": now_code(&secret, 0), "password": PASSWORD }),
        )
        .await;
        assert_eq!(
            confirmed.status(),
            StatusCode::OK,
            "password completes the re-enroll"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn every_response_carries_security_headers() {
    common::runtime().block_on(async {
        let env = env().await;
        let response = client()
            .get(format!("http://{}/health", env.addr))
            .send()
            .await
            .expect("GET /health");
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        let csp = headers["content-security-policy"]
            .to_str()
            .expect("CSP text");
        assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
        assert!(
            headers.get("strict-transport-security").is_none(),
            "no HSTS without TLS"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn clear_text_email_cannot_carry_a_username() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        let admin = sign_in(&env, "root@example.test").await;
        let refused = put(
            &env,
            "/admin/email-settings",
            &admin,
            json!({
                "server": "mail.example.test",
                "port": 25,
                "security": "none",
                "username": "hub",
                "password": "a mail password",
                "from_address": "hub@example.test",
            }),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::BAD_REQUEST,
            "credentials must not cross the network in clear text"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn cleanup_removes_expired_sessions() {
    common::runtime().block_on(async {
        let env = env().await;
        let (person, _) = seed_member(&env, "member@example.test").await;
        sqlx::query(
            "INSERT INTO sessions (person_id, token_hash, expires_at) \
             VALUES ($1, $2, now() - interval '2 days')",
        )
        .bind(person)
        .bind(vec![7u8; 32])
        .execute(&env.pool)
        .await
        .expect("insert expired session");
        towncompute_service::audit::cleanup(&env.pool)
            .await
            .expect("cleanup");
        let sessions: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sessions WHERE person_id = $1")
                .bind(person)
                .fetch_one(&env.pool)
                .await
                .expect("count sessions");
        assert_eq!(sessions, 0, "expired sessions do not accumulate");
        env.pool.close().await;
    });
}

#[cfg(unix)]
#[test]
fn generated_private_keys_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!(
        "towncompute-key-mode-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    let info = towncompute_service::wizard::generate_self_signed("localhost", &dir)
        .expect("make a self-signed certificate");
    let mode = std::fs::metadata(&info.key_path)
        .expect("key metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the TLS private key is owner-only");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn guest_redemption_gives_one_answer_and_a_limit() {
    common::runtime().block_on(async {
        let env = env().await;
        let admin = seed_admin(&env, "root@example.test", "Root").await;
        seed_guest_invite(&env, admin, "a-good-invite-code").await;

        let used = redeem(&env, "a-good-invite-code", "first@example.test").await;
        assert_eq!(used.status(), StatusCode::OK);

        // Reusing the code and trying an address that already has a person
        // give the same plain answer: the endpoint cannot say which.
        let reused = redeem(&env, "a-good-invite-code", "second@example.test").await;
        assert_eq!(reused.status(), StatusCode::BAD_REQUEST);
        let reused_body = body(reused).await;
        let taken = redeem(&env, "unknown-code", "first@example.test").await;
        assert_eq!(taken.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            reused_body["error"],
            body(taken).await["error"],
            "one answer for every unusable code"
        );

        // A small per-address limit still applies.
        let mut last = StatusCode::OK;
        for _ in 0..25 {
            last = redeem(&env, "another-wrong-code", "nobody@example.test")
                .await
                .status();
            if last == StatusCode::TOO_MANY_REQUESTS {
                break;
            }
        }
        assert_eq!(
            last,
            StatusCode::TOO_MANY_REQUESTS,
            "the address is limited"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn forgot_password_is_throttled_per_email() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_member(&env, "member@example.test").await;
        sqlx::query(
            "UPDATE org_settings SET smtp_host = 'mail.example.test', \
                 smtp_from_address = 'hub@example.test', smtp_security = 'starttls' WHERE id",
        )
        .execute(&env.pool)
        .await
        .expect("configure email");
        sqlx::query("INSERT INTO known_origins (origin) VALUES ('http://localhost:8090')")
            .execute(&env.pool)
            .await
            .expect("remember the dashboard origin");

        for _ in 0..5 {
            let response = client()
                .post(format!("http://{}/auth/forgot-password", env.addr))
                .json(&json!({
                    "email": "member@example.test",
                    "invite_base": "http://localhost:8090",
                }))
                .send()
                .await
                .expect("forgot password");
            assert_eq!(response.status(), StatusCode::OK, "the answer stays quiet");
        }
        let resets: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM password_resets r JOIN people p ON p.id = r.person_id \
             WHERE p.email = 'member@example.test'",
        )
        .fetch_one(&env.pool)
        .await
        .expect("count resets");
        assert_eq!(resets, 3, "a dedupe window stops repeated mail");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn plain_staff_cannot_choose_where_prompts_go() {
    common::runtime().block_on(async {
        let env = env().await;
        seed_admin(&env, "root@example.test", "Root").await;
        seed_non_admin(&env, "staff@example.test", "Plain Staff").await;
        let staff = sign_in(&env, "staff@example.test").await;
        let admin = sign_in(&env, "root@example.test").await;

        let provider = json!({
            "kind": "openai_compatible",
            "label": "Outside",
            "base_url": "https://example.com/v1",
            "model": "some-model",
            "enabled": false,
        });
        let refused = post(&env, "/admin/overflow", &staff, provider.clone()).await;
        assert_eq!(
            refused.status(),
            StatusCode::FORBIDDEN,
            "staff cannot add a provider"
        );

        let coop = json!({
            "base_url": "https://example.com/v1",
            "model": "some-model",
            "enabled": false,
        });
        let refused = put(&env, "/admin/settings/coop", &staff, coop.clone()).await;
        assert_eq!(
            refused.status(),
            StatusCode::FORBIDDEN,
            "staff cannot change co-op"
        );

        // The admin's write still works, but a cloud metadata endpoint is
        // refused: the router must never be aimed at one.
        let metadata = json!({
            "kind": "openai_compatible",
            "label": "Metadata",
            "base_url": "http://169.254.169.254/latest/meta-data",
            "model": "some-model",
            "enabled": false,
        });
        let refused = post(&env, "/admin/overflow", &admin, metadata).await;
        assert_eq!(
            refused.status(),
            StatusCode::BAD_REQUEST,
            "metadata is refused"
        );
        env.pool.close().await;
    });
}
