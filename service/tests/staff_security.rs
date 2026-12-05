//! Plan step 4: two-step sign-in, lockout after bad passwords, staff activity.
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env). Each test creates its own
//! throwaway database.

mod common;

use std::net::SocketAddr;

use chrono::Utc;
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

async fn login(env: &Env, email: &str, password: &str, ip: &str) -> Response {
    client()
        .post(format!("http://{}/auth/login", env.addr))
        .header("x-forwarded-for", ip)
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login")
}

async fn set_cookie(response: &Response) -> String {
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie header")
        .to_str()
        .expect("Set-Cookie is ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

async fn get(env: &Env, path: &str, cookie: &str) -> Response {
    client()
        .get(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET")
}

async fn post(env: &Env, path: &str, cookie: Option<&str>, body: Value) -> Response {
    let mut request = client()
        .post(format!("http://{}{path}", env.addr))
        .json(&body);
    if let Some(cookie) = cookie {
        request = request.header(reqwest::header::COOKIE, cookie);
    }
    request.send().await.expect("POST")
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

async fn login_cookie(env: &Env, email: &str, password: &str, ip: &str) -> String {
    let response = login(env, email, password, ip).await;
    assert_eq!(response.status(), StatusCode::OK, "sign-in should succeed");
    set_cookie(&response).await
}

fn now_code(secret: &str, offset_steps: i64) -> String {
    let seconds = Utc::now().timestamp() + offset_steps * 30;
    towncompute_service::totp::code_at(secret, seconds).expect("valid secret")
}

/// Start and confirm two-step sign-in; returns the secret and recovery codes.
async fn enable_two_step(env: &Env, cookie: &str) -> (String, Vec<String>) {
    let response = post(env, "/me/two-step/start", Some(cookie), json!({})).await;
    assert_eq!(response.status(), StatusCode::OK, "start two-step");
    let start = body(response).await;
    let secret = start["secret"].as_str().expect("secret").to_string();
    assert!(start["otpauth_uri"]
        .as_str()
        .expect("uri")
        .starts_with("otpauth://totp/"));

    let code = now_code(&secret, 0);
    let response = post(
        env,
        "/me/two-step/confirm",
        Some(cookie),
        json!({ "code": code }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "confirm two-step");
    let confirmed = body(response).await;
    let codes = confirmed["recovery_codes"]
        .as_array()
        .expect("recovery codes")
        .iter()
        .map(|value| value.as_str().expect("code").to_string())
        .collect();
    (secret, codes)
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn required_two_step_blocks_admin_until_setup() {
    common::runtime().block_on(async {
        let env = env().await;
        let email = "boss@example.test";
        let person = create_staff(&env.pool, email, "Boss", PASSWORD)
            .await
            .expect("create staff");
        sqlx::query("UPDATE org_settings SET require_two_step = true")
            .execute(&env.pool)
            .await
            .expect("require two-step");

        let response = login(&env, email, PASSWORD, "192.0.2.1").await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = set_cookie(&response).await;
        let me = body(response).await;
        assert_eq!(me["two_step_required_setup"], true, "{me}");

        let denied = get(&env, "/admin/staff", &cookie).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(body(denied).await["code"], "two_step_setup_required");

        let status = get(&env, "/me/two-step", &cookie).await;
        assert_eq!(status.status(), StatusCode::OK);
        let status = body(status).await;
        assert_eq!(status["required"], true);
        assert_eq!(status["enabled"], false);

        let (_secret, codes) = enable_two_step(&env, &cookie).await;
        assert_eq!(codes.len(), 10);

        let allowed = get(&env, "/admin/staff", &cookie).await;
        assert_eq!(
            allowed.status(),
            StatusCode::OK,
            "setup unlocks the dashboard"
        );

        // /auth/me now reports the setup as done.
        let me = body(get(&env, "/auth/me", &cookie).await).await;
        assert_eq!(me["two_step_enabled"], true);
        assert_eq!(me["two_step_required_setup"], false);
        assert_eq!(me["id"].as_str(), Some(person.to_string().as_str()));
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn sign_in_with_code_and_replay_refused() {
    common::runtime().block_on(async {
        let env = env().await;
        let email = "staff@example.test";
        create_staff(&env.pool, email, "Staff", PASSWORD)
            .await
            .expect("create staff");
        let cookie = login_cookie(&env, email, PASSWORD, "192.0.2.2").await;
        let (secret, _codes) = enable_two_step(&env, &cookie).await;

        // The password step no longer makes a session: it answers with a
        // challenge and no cookie.
        let response = login(&env, email, PASSWORD, "192.0.2.2").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .is_none());
        let challenge = body(response).await;
        assert_eq!(challenge["two_step_required"], true);
        let challenge = challenge["challenge"]
            .as_str()
            .expect("challenge")
            .to_string();

        let code = now_code(&secret, 1);
        let response = post(
            &env,
            "/auth/two-step",
            None,
            json!({ "challenge": challenge, "code": code }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "second step signs in");
        let cookie = set_cookie(&response).await;
        let me = body(response).await;
        assert_eq!(me["email"], email);

        let me = get(&env, "/auth/me", &cookie).await;
        assert_eq!(me.status(), StatusCode::OK, "the session is live");

        // The same code in a fresh challenge is a replay and is refused.
        let response = login(&env, email, PASSWORD, "192.0.2.2").await;
        let challenge = body(response).await["challenge"]
            .as_str()
            .expect("challenge")
            .to_string();
        let replay = post(
            &env,
            "/auth/two-step",
            None,
            json!({ "challenge": challenge, "code": code }),
        )
        .await;
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);
        let refused_cookie = replay.headers().get(reqwest::header::SET_COOKIE).is_none();
        assert_eq!(body(replay).await["code"], "two_step_bad_code");
        assert!(refused_cookie, "a refused code makes no session");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn recovery_code_works_once() {
    common::runtime().block_on(async {
        let env = env().await;
        let email = "recover@example.test";
        create_staff(&env.pool, email, "Recover", PASSWORD)
            .await
            .expect("create staff");
        let cookie = login_cookie(&env, email, PASSWORD, "192.0.2.3").await;
        let (_secret, codes) = enable_two_step(&env, &cookie).await;

        async fn try_code(env: &Env, email: &str, code: &str) -> Response {
            let response = login(env, email, PASSWORD, "192.0.2.3").await;
            let challenge = body(response).await["challenge"]
                .as_str()
                .expect("challenge")
                .to_string();
            post(
                env,
                "/auth/two-step",
                None,
                json!({ "challenge": challenge, "code": code }),
            )
            .await
        }

        assert_eq!(
            try_code(&env, email, &codes[0]).await.status(),
            StatusCode::OK,
            "a recovery code signs in"
        );
        assert_eq!(
            try_code(&env, email, &codes[0]).await.status(),
            StatusCode::FORBIDDEN,
            "the same recovery code cannot be used twice"
        );
        let third = try_code(&env, email, &codes[1]).await;
        assert_eq!(third.status(), StatusCode::OK, "another code still works");
        assert!(third.headers().get(reqwest::header::SET_COOKIE).is_some());
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn account_lockout_after_five_wrong_passwords_and_admin_unlock() {
    common::runtime().block_on(async {
        let env = env().await;
        let email = "locked@example.test";
        let person = create_staff(&env.pool, email, "Locked", PASSWORD)
            .await
            .expect("create staff");
        let admin_email = "unlocker@example.test";
        create_staff(&env.pool, admin_email, "Unlocker", PASSWORD)
            .await
            .expect("create admin");
        let admin_cookie = login_cookie(&env, admin_email, PASSWORD, "192.0.2.4").await;

        for attempt in 1..=5 {
            let response = login(&env, email, "wrong password", "198.51.100.4").await;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "wrong password {attempt}"
            );
        }

        // Even the right password is refused while the lock lasts.
        let response = login(&env, email, PASSWORD, "198.51.100.4").await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let locked = body(response).await;
        assert_eq!(locked["code"], "locked");
        assert_eq!(locked["minutes_left"], 15, "{locked}");
        assert!(locked["error"]
            .as_str()
            .expect("message")
            .contains("15 minute"));

        let staff = body(get(&env, "/admin/staff", &admin_cookie).await).await;
        let row = staff
            .as_array()
            .expect("staff list")
            .iter()
            .find(|row| row["id"].as_str() == Some(person.to_string().as_str()))
            .expect("the locked staff row");
        assert!(row["locked_until"].is_string(), "{row}");

        let response = post(
            &env,
            &format!("/admin/staff/{person}/unlock"),
            Some(&admin_cookie),
            json!({}),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let response = login(&env, email, PASSWORD, "198.51.100.4").await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "unlocked account signs in"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn lockout_expires_after_fifteen_minutes() {
    common::runtime().block_on(async {
        let env = env().await;
        let email = "expiry@example.test";
        create_staff(&env.pool, email, "Expiry", PASSWORD)
            .await
            .expect("create staff");
        for _ in 0..5 {
            let _ = login(&env, email, "wrong", "198.51.100.5").await;
        }
        // Move the lock into the past, as fifteen quiet minutes would.
        sqlx::query("UPDATE login_lockouts SET until = now() - interval '1 minute'")
            .execute(&env.pool)
            .await
            .expect("expire lock");
        let response = login(&env, email, PASSWORD, "198.51.100.5").await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "expired lock lets them in"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn address_lockout_after_twenty_failures() {
    common::runtime().block_on(async {
        let env = env().await;
        let victim = "victim@example.test";
        create_staff(&env.pool, victim, "Victim", PASSWORD)
            .await
            .expect("create staff");
        let ip = "203.0.113.9";

        for index in 0..20 {
            let email = format!("nobody-{index}@example.test");
            let response = login(&env, &email, "wrong", ip).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }

        let response = login(&env, victim, PASSWORD, ip).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let body = body(response).await;
        assert_eq!(body["code"], "locked");

        // A different address is not affected.
        let response = login(&env, victim, PASSWORD, "203.0.113.10").await;
        assert_eq!(response.status(), StatusCode::OK);
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn lockout_does_not_reveal_whether_the_email_exists() {
    common::runtime().block_on(async {
        let env = env().await;
        let real = "known@example.test";
        create_staff(&env.pool, real, "Known", PASSWORD)
            .await
            .expect("create staff");

        for _ in 0..5 {
            let _ = login(&env, real, "wrong", "203.0.113.20").await;
            let _ = login(&env, "nobody@example.test", "wrong", "203.0.113.21").await;
        }

        let known = login(&env, real, PASSWORD, "203.0.113.20").await;
        let unknown = login(&env, "nobody@example.test", "anything", "203.0.113.21").await;
        assert_eq!(known.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(unknown.status(), StatusCode::TOO_MANY_REQUESTS);
        let known = body(known).await;
        let unknown = body(unknown).await;
        assert_eq!(known["code"], unknown["code"]);
        assert_eq!(known["minutes_left"], unknown["minutes_left"]);
        assert_eq!(known["error"], unknown["error"], "same plain words");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn password_reset_link_works_during_a_lock() {
    common::runtime().block_on(async {
        let env = env().await;
        let email = "reset@example.test";
        let person = create_staff(&env.pool, email, "Reset", PASSWORD)
            .await
            .expect("create staff");
        for _ in 0..5 {
            let _ = login(&env, email, "wrong", "203.0.113.30").await;
        }

        let token = "a-one-time-reset-token-for-the-test";
        let hash = Sha256::digest(token.as_bytes()).to_vec();
        sqlx::query(
            "INSERT INTO password_resets (person_id, token_hash, expires_at) \
             VALUES ($1, $2, now() + interval '1 hour')",
        )
        .bind(person)
        .bind(&hash)
        .execute(&env.pool)
        .await
        .expect("insert reset link");

        let response = post(
            &env,
            "/auth/reset-password",
            None,
            json!({ "token": token, "password": "a brand new password" }),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "reset works during a lock"
        );

        let response = login(&env, email, "a brand new password", "203.0.113.30").await;
        assert_eq!(response.status(), StatusCode::OK, "new password signs in");
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn activity_records_each_action_without_secrets() {
    common::runtime().block_on(async {
        let env = env().await;
        let admin = "admin@example.test";
        create_staff(&env.pool, admin, "Admin", PASSWORD)
            .await
            .expect("create admin");
        // A wrong password, then a right one (which clears the counter).
        let _ = login(&env, admin, "wrong", "203.0.113.40").await;
        let cookie = login_cookie(&env, admin, PASSWORD, "203.0.113.44").await;

        // Staff invite, reset link, and removal.
        let invited = post(
            &env,
            "/admin/staff",
            Some(&cookie),
            json!({ "email": "invited@example.test", "role": "staff" }),
        )
        .await;
        assert_eq!(invited.status(), StatusCode::CREATED);
        let removable = create_staff(&env.pool, "remove-me@example.test", "Remove Me", PASSWORD)
            .await
            .expect("create staff");
        let reset_target = create_staff(&env.pool, "reset-me@example.test", "Reset Me", PASSWORD)
            .await
            .expect("create staff");
        let reset = post(
            &env,
            &format!("/admin/staff/{reset_target}/reset"),
            Some(&cookie),
            json!({}),
        )
        .await;
        assert_eq!(reset.status(), StatusCode::CREATED);
        let removed = client()
            .delete(format!("http://{}/admin/staff/{removable}", env.addr))
            .header(reqwest::header::COOKIE, &cookie)
            .send()
            .await
            .expect("DELETE staff");
        assert_eq!(removed.status(), StatusCode::NO_CONTENT);

        // A member: create, pause, restore, remove.
        let created = post(
            &env,
            "/admin/people",
            Some(&cookie),
            json!({ "display_name": "Member One", "email": "member@example.test" }),
        )
        .await;
        assert_eq!(created.status(), StatusCode::CREATED);
        let created = body(created).await;
        let member = created["id"].as_str().expect("member id").to_string();
        let account = created["account_id"]
            .as_str()
            .expect("account id")
            .to_string();
        for action in ["suspend", "restore", "remove"] {
            let response = post(
                &env,
                &format!("/admin/people/{member}/{action}"),
                Some(&cookie),
                json!({}),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK, "{action}");
        }

        // Guest invite, allowance top-up, settings, backup providers.
        let guest = post(&env, "/admin/guests", Some(&cookie), json!({})).await;
        assert_eq!(guest.status(), StatusCode::OK);
        let topup = post(
            &env,
            &format!("/admin/accounts/{account}/topup"),
            Some(&cookie),
            json!({ "amount_cents": 500 }),
        )
        .await;
        assert_eq!(topup.status(), StatusCode::OK);

        let settings = body(get(&env, "/admin/org-settings", &cookie).await).await;
        let response = put(
            &env,
            "/admin/org-settings",
            &cookie,
            json!({
                "monthly_allowance_cents": settings["monthly_allowance_cents"],
                "mode": settings["mode"],
                "reminder_at_pct": 75,
                "grace_days": settings["grace_days"],
                "local_only": settings["local_only"],
                "require_two_step": false,
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);

        let provider = post(
            &env,
            "/admin/overflow",
            Some(&cookie),
            json!({
                "kind": "openai_compatible",
                "label": "Backup Service",
                "base_url": "https://backup.example.test/v1",
                "model": "test-model",
                "enabled": true,
                "api_key": "sk-secret-audit-key"
            }),
        )
        .await;
        assert_eq!(provider.status(), StatusCode::CREATED);
        let provider = body(provider).await;
        let provider_id = provider["id"].as_str().expect("provider id").to_string();
        let edited = put(
            &env,
            &format!("/admin/overflow/{provider_id}"),
            &cookie,
            json!({
                "kind": "openai_compatible",
                "label": "Backup Service Renamed",
                "base_url": "https://backup.example.test/v1",
                "model": "test-model",
                "enabled": true
            }),
        )
        .await;
        assert_eq!(edited.status(), StatusCode::OK);
        let deleted = client()
            .delete(format!("http://{}/admin/overflow/{provider_id}", env.addr))
            .header(reqwest::header::COOKIE, &cookie)
            .send()
            .await
            .expect("DELETE provider");
        assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

        // Two-step on and off for the admin; reset for another staff member.
        let (_secret, _codes) = enable_two_step(&env, &cookie).await;
        let disabled = post(
            &env,
            "/me/two-step/disable",
            Some(&cookie),
            json!({ "password": PASSWORD }),
        )
        .await;
        assert_eq!(disabled.status(), StatusCode::OK);
        let other = create_staff(&env.pool, "other@example.test", "Other", PASSWORD)
            .await
            .expect("create staff");
        let other_cookie = login_cookie(&env, "other@example.test", PASSWORD, "203.0.113.41").await;
        let _ = enable_two_step(&env, &other_cookie).await;
        let reset = post(
            &env,
            &format!("/admin/staff/{other}/two-step/reset"),
            Some(&cookie),
            json!({}),
        )
        .await;
        assert_eq!(reset.status(), StatusCode::OK);

        // A lockout and the admin unlock.
        let lock_me = create_staff(&env.pool, "lock-me@example.test", "Lock Me", PASSWORD)
            .await
            .expect("create staff");
        for _ in 0..5 {
            let _ = login(&env, "lock-me@example.test", "wrong", "203.0.113.42").await;
        }
        let unlock = post(
            &env,
            &format!("/admin/staff/{lock_me}/unlock"),
            Some(&cookie),
            json!({}),
        )
        .await;
        assert_eq!(unlock.status(), StatusCode::NO_CONTENT);

        // Every listed action has a row.
        let actions: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT action FROM staff_audit_log")
                .fetch_all(&env.pool)
                .await
                .expect("read actions");
        for expected in [
            "sign_in",
            "sign_in_failure",
            "two_step_enabled",
            "two_step_disabled",
            "two_step_reset",
            "locked_out",
            "unlocked",
            "staff_invited",
            "staff_removed",
            "staff_password_reset",
            "member_paused",
            "member_restored",
            "member_removed",
            "guest_invite_created",
            "allowance_changed",
            "settings_changed",
            "backup_provider_added",
            "backup_provider_edited",
            "backup_provider_removed",
        ] {
            assert!(
                actions.iter().any(|action| action == expected),
                "missing {expected}; have {actions:?}"
            );
        }

        // No password, API key or one-time code reached a row.
        let dumped: Vec<String> = sqlx::query_scalar(
            "SELECT coalesce(detail::text, '') || coalesce(target_name, '') \
                 FROM staff_audit_log",
        )
        .fetch_all(&env.pool)
        .await
        .expect("read rows");
        for row in &dumped {
            assert!(!row.contains(PASSWORD), "password leaked: {row}");
            assert!(!row.contains("sk-secret-audit-key"), "key leaked: {row}");
            assert!(
                !row.contains("a-one-time-reset-token"),
                "token leaked: {row}"
            );
        }

        // The admin reads the log and exports it as CSV.
        let listed = get(&env, "/admin/audit", &cookie).await;
        assert_eq!(listed.status(), StatusCode::OK);
        let listed = body(listed).await;
        assert!(listed["total"].as_i64().unwrap_or(0) >= 19, "{listed}");
        assert!(listed["rows"].as_array().expect("rows").len() <= 100);

        let csv = get(&env, "/admin/audit.csv?action=staff_invited", &cookie).await;
        assert_eq!(csv.status(), StatusCode::OK);
        assert_eq!(
            csv.headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("text/csv; charset=utf-8")
        );
        let text = csv.text().await.expect("csv body");
        assert!(
            text.starts_with("When,Who,Action,About,Details\n"),
            "{text}"
        );
        assert!(text.contains("staff_invited"), "{text}");

        // Plain staff and members cannot read it.
        create_staff(&env.pool, "plain@example.test", "Plain", PASSWORD)
            .await
            .expect("create staff");
        sqlx::query("UPDATE people SET staff_role = 'staff' WHERE email = 'plain@example.test'")
            .execute(&env.pool)
            .await
            .expect("make plain staff");
        let plain_cookie = login_cookie(&env, "plain@example.test", PASSWORD, "203.0.113.43").await;
        assert_eq!(
            get(&env, "/admin/audit", &plain_cookie).await.status(),
            StatusCode::FORBIDDEN
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn activity_is_newest_first_and_paginates() {
    common::runtime().block_on(async {
        let env = env().await;
        let admin = "pager@example.test";
        create_staff(&env.pool, admin, "Pager", PASSWORD)
            .await
            .expect("create admin");
        let cookie = login_cookie(&env, admin, PASSWORD, "203.0.113.50").await;
        // Start from only the seeded rows, not the sign-in just recorded.
        sqlx::query("DELETE FROM staff_audit_log")
            .execute(&env.pool)
            .await
            .expect("clear rows");

        sqlx::query(
            "INSERT INTO staff_audit_log (actor_name, action, detail, created_at) \
             SELECT 'seed', 'sign_in', '{}'::jsonb, now() - (n || ' minutes')::interval \
             FROM generate_series(1, 150) AS n",
        )
        .execute(&env.pool)
        .await
        .expect("seed rows");

        let first = body(get(&env, "/admin/audit", &cookie).await).await;
        assert_eq!(first["page"], 1);
        assert_eq!(first["pages"], 2);
        assert_eq!(first["total"], 150);
        let rows = first["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 100);
        let newest = rows[0]["created_at"].as_str().expect("time");
        let last = rows[99]["created_at"].as_str().expect("time");
        assert!(newest > last, "newest first: {newest} vs {last}");

        let second = body(get(&env, "/admin/audit?page=2", &cookie).await).await;
        assert_eq!(second["page"], 2);
        assert_eq!(second["rows"].as_array().expect("rows").len(), 50);

        let filtered = body(get(&env, "/admin/audit?action=settings_changed", &cookie).await).await;
        assert_eq!(filtered["total"], 0);

        let nobody = Uuid::new_v4();
        let by_staff =
            body(get(&env, &format!("/admin/audit?staff_id={nobody}"), &cookie).await).await;
        assert_eq!(by_staff["total"], 0);
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn activity_older_than_one_year_is_deleted() {
    common::runtime().block_on(async {
        let env = env().await;
        sqlx::query(
            "INSERT INTO staff_audit_log (actor_name, action, detail, created_at) VALUES \
             ('old', 'sign_in', '{}'::jsonb, now() - interval '400 days'), \
             ('new', 'sign_in', '{}'::jsonb, now())",
        )
        .execute(&env.pool)
        .await
        .expect("seed rows");
        let deleted = towncompute_service::audit::cleanup(&env.pool)
            .await
            .expect("cleanup");
        assert_eq!(deleted, 1);
        let left: Vec<String> = sqlx::query_scalar("SELECT actor_name FROM staff_audit_log")
            .fetch_all(&env.pool)
            .await
            .expect("read rows");
        assert_eq!(left, vec!["new".to_string()]);
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn unknown_two_step_challenge_is_refused() {
    common::runtime().block_on(async {
        let env = env().await;
        let response = post(
            &env,
            "/auth/two-step",
            None,
            json!({ "challenge": Uuid::new_v4().to_string(), "code": "123456" }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(response
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .is_none());
        env.pool.close().await;
    });
}
