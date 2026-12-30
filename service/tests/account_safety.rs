//! Invites, first-run setup, staff removal, the member notice and the daily
//! totals. Every test needs Postgres at `TEST_DATABASE_URL`.

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use reqwest::header::{COOKIE, SET_COOKIE};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use sqlx::{Connection, PgPool};
use towncompute_service::auth::create_staff;
use uuid::Uuid;

const PASSWORD: &str = "correct horse battery staple";
const NEW_PASSWORD: &str = "another long passphrase";

/// A database of its own for each test, and the service in front of it.
async fn env() -> (PgPool, SocketAddr, String) {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (_, url) = common::fresh_database(&test_url).await;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .expect("test database");
    POOLS
        .try_with(|pools| pools.borrow_mut().push(pool.clone()))
        .ok();
    let addr = common::serve(common::state(&pool, "http://127.0.0.1:1/v1")).await;
    (pool, addr, url)
}

/// Each test holds up to ten connections, and a stock PostgreSQL allows 100.
static AT_ONCE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);

tokio::task_local! {
    /// The pools a test opened. Its server outlives it and would keep them.
    static POOLS: std::cell::RefCell<Vec<PgPool>>;
}

/// Run one test on the shared runtime, so the server outlives the call.
fn run<F: std::future::Future<Output = ()> + Send + 'static>(test: F) {
    common::runtime()
        .block_on(async {
            let _turn = AT_ONCE.acquire().await.expect("open");
            let closing = async {
                test.await;
                for pool in POOLS.with(|pools| pools.take()) {
                    let wait = std::time::Duration::from_secs(5);
                    tokio::time::timeout(wait, pool.close()).await.ok();
                }
            };
            common::runtime()
                .spawn(POOLS.scope(Default::default(), closing))
                .await
        })
        .expect("test");
}

/// Wait until `count` requests of this test's own database wait for a lock.
async fn wait_for_blocked(pool: &PgPool, count: i64) {
    for _ in 0..300 {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if blocked >= count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{count} requests should wait for a lock");
}

async fn send(
    addr: SocketAddr,
    method: Method,
    path: &str,
    cookie: &str,
    body: Value,
) -> (StatusCode, Value, Option<String>) {
    let request = reqwest::Client::new().request(method, format!("http://{addr}{path}"));
    let response = common::from_here(request)
        .header(COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .expect("request");
    let status = response.status();
    let cookie = response
        .headers()
        .get(SET_COOKIE)
        .map(|value| value.to_str().unwrap().split(';').next().unwrap().into());
    let body = response.json().await.unwrap_or(Value::Null);
    (status, body, cookie)
}

async fn login(addr: SocketAddr, email: &str, password: &str) -> (StatusCode, String) {
    let (status, _, cookie) = send(
        addr,
        Method::POST,
        "/auth/login",
        "",
        json!({ "email": email, "password": password }),
    )
    .await;
    (status, cookie.unwrap_or_default())
}

async fn admin(pool: &PgPool, addr: SocketAddr) -> (Uuid, String) {
    let email = format!("admin-{}@example.test", Uuid::new_v4());
    let id = create_staff(pool, &email, "Ada Admin", PASSWORD)
        .await
        .expect("admin");
    (id, login(addr, &email, PASSWORD).await.1)
}

async fn plain_staff(pool: &PgPool, addr: SocketAddr, email: &str) -> (Uuid, String) {
    let id = create_staff(pool, email, "Sam Staff", PASSWORD)
        .await
        .expect("staff");
    sqlx::query("UPDATE people SET staff_role = 'staff' WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .expect("plain staff");
    (id, login(addr, email, PASSWORD).await.1)
}

/// A member invite; returns `(invite id, token)`.
async fn member_invite(addr: SocketAddr, cookie: &str, email: &str) -> (String, String) {
    let (status, body, _) = send(
        addr,
        Method::POST,
        "/admin/members/invite",
        cookie,
        json!({ "email": email }),
    )
    .await;
    assert_eq!(status, 201, "invite: {body}");
    (
        body["id"].as_str().unwrap().into(),
        body["token"].as_str().unwrap().into(),
    )
}

async fn accept_member(addr: SocketAddr, token: &str, password: &str) -> StatusCode {
    send(
        addr,
        Method::POST,
        "/auth/accept-member-invite",
        "",
        json!({ "token": token, "name": "Mo Member", "password": password }),
    )
    .await
    .0
}

async fn accept_staff(addr: SocketAddr, token: &str) -> (StatusCode, Value, Option<String>) {
    send(
        addr,
        Method::POST,
        "/auth/accept-invite",
        "",
        json!({ "token": token, "name": "New Name", "password": NEW_PASSWORD }),
    )
    .await
}

async fn count(pool: &PgPool, query: &str, id: Uuid) -> i64 {
    sqlx::query_scalar(query)
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("count")
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn only_an_admin_can_resend_an_invite_for_someone_who_has_an_account() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (_, staff) = plain_staff(&pool, addr, "desk@example.test").await;

        let (_, first) = member_invite(addr, &boss, "mo@example.test").await;
        assert_eq!(accept_member(addr, &first, PASSWORD).await, 200);
        let (again, _) = member_invite(addr, &boss, "mo@example.test").await;

        let resend = format!("/admin/members/invites/{again}/resend");
        let (status, body, _) = send(addr, Method::POST, &resend, &staff, json!({})).await;
        assert_eq!(status, 403, "plain staff resend: {body}");
        assert!(body["token"].is_null(), "no token: {body}");

        // The admin way to set a member's password again still works.
        let (status, body, _) = send(addr, Method::POST, &resend, &boss, json!({})).await;
        assert_eq!(status, 200, "admin resend: {body}");
        let token = body["token"].as_str().unwrap();
        assert_eq!(accept_member(addr, token, NEW_PASSWORD).await, 200);
        assert_eq!(login(addr, "mo@example.test", NEW_PASSWORD).await.0, 200);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn an_admin_can_invite_a_member_again_to_reset_the_password() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (_, first) = member_invite(addr, &boss, "mo@example.test").await;
        assert_eq!(accept_member(addr, &first, PASSWORD).await, 200);
        let (_, again) = member_invite(addr, &boss, "mo@example.test").await;
        assert_eq!(accept_member(addr, &again, NEW_PASSWORD).await, 200);
        assert_eq!(login(addr, "mo@example.test", NEW_PASSWORD).await.0, 200);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn accepting_an_invite_cancels_the_other_open_invites_for_that_address() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (_, staff) = plain_staff(&pool, addr, "desk@example.test").await;
        let (status, body, _) = send(
            addr,
            Method::POST,
            "/admin/staff",
            &boss,
            json!({ "email": "mo@example.test" }),
        )
        .await;
        assert_eq!(status, 201, "{body}");
        let staff_token = body["token"].as_str().unwrap().to_string();
        let (_, one) = member_invite(addr, &staff, "mo@example.test").await;
        let (_, two) = member_invite(addr, &staff, "MO@example.test").await;

        assert_eq!(accept_member(addr, &one, PASSWORD).await, 200);
        assert_eq!(accept_member(addr, &two, NEW_PASSWORD).await, 400);
        assert_eq!(accept_staff(addr, &staff_token).await.0, 400);
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM member_invites \
             WHERE used_at IS NULL AND cancelled_at IS NULL AND expires_at > now()",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(open, 0);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn an_older_plain_staff_invite_cannot_take_over_an_account_made_later() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (_, staff) = plain_staff(&pool, addr, "desk@example.test").await;
        let (_, kept) = member_invite(addr, &staff, "mo@example.test").await;
        let (_, older_admin) = member_invite(addr, &boss, "mo@example.test").await;
        let (status, body, _) = send(
            addr,
            Method::POST,
            "/admin/people",
            &boss,
            json!({ "display_name": "Mo", "email": "mo@example.test" }),
        )
        .await;
        assert_eq!(status, 201, "{body}");
        assert_eq!(accept_member(addr, &kept, PASSWORD).await, 400, "staff's");
        // Made by an admin, but before the person existed.
        assert_eq!(accept_member(addr, &older_admin, PASSWORD).await, 400);
        let (_, fresh) = member_invite(addr, &boss, "mo@example.test").await;
        assert_eq!(accept_member(addr, &fresh, PASSWORD).await, 200);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_staff_reset_with_two_step_on_asks_for_the_code_before_a_session() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (id, _) = plain_staff(&pool, addr, "desk@example.test").await;
        sqlx::query(
            "INSERT INTO staff_two_step (person_id, secret_ciphertext, secret_nonce, confirmed_at) \
             VALUES ($1, $2, $3, now())",
        )
        .bind(id)
        .bind(vec![1u8; 32])
        .bind(vec![2u8; 12])
        .execute(&pool)
        .await
        .unwrap();
        let (status, body, _) = send(
            addr,
            Method::POST,
            &format!("/admin/staff/{id}/reset"),
            &boss,
            json!({}),
        )
        .await;
        assert_eq!(status, 201, "{body}");
        let before = count(
            &pool,
            "SELECT count(*) FROM sessions WHERE person_id = $1",
            id,
        )
        .await;

        let (status, body, cookie) = accept_staff(addr, body["token"].as_str().unwrap()).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["two_step_required"], true, "{body}");
        assert!(body["challenge"].as_str().is_some());
        assert_eq!(cookie, None, "no session cookie before the code");
        let after = count(
            &pool,
            "SELECT count(*) FROM sessions WHERE person_id = $1",
            id,
        )
        .await;
        assert!(after <= before, "no new session: {before} then {after}");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn first_run_setup_answers_only_this_computer_and_the_local_network() {
    run(async {
        let (pool, addr, _) = env().await;
        let setup = |from: Option<&'static str>| async move {
            let mut request = reqwest::Client::new()
                .post(format!("http://{addr}/setup"))
                .json(&json!({ "org_name": "Town", "name": "Ada",
                               "email": "ada@example.test", "password": PASSWORD }));
            if let Some(from) = from {
                request = request.header("x-forwarded-for", from);
            }
            request.send().await.expect("setup").status()
        };
        assert_eq!(setup(Some("203.0.113.9")).await, 403, "from outside");
        let staff: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(staff, 0);
        assert_eq!(setup(Some("192.168.1.20")).await, 200, "from the LAN");
        assert_eq!(setup(None).await, 403, "the proxy did not say who");
        assert_eq!(setup(Some("127.0.0.1")).await, 409, "already done");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn first_run_setup_works_from_this_computer() {
    run(async {
        let (_, addr, _) = env().await;
        let (status, body, cookie) = send(
            addr,
            Method::POST,
            "/setup",
            "",
            json!({ "org_name": "Town", "name": "Ada",
                    "email": "ada@example.test", "password": PASSWORD }),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert!(cookie.is_some());
    });
}

async fn seed_chat_and_receipt(pool: &PgPool, person: Uuid) {
    let account: Uuid = sqlx::query_scalar("SELECT id FROM accounts WHERE person_id = $1")
        .bind(person)
        .fetch_one(pool)
        .await
        .expect("account");
    let chat: Uuid = sqlx::query_scalar(
        "INSERT INTO chats (person_id, title) VALUES ($1, 'Water main') RETURNING id",
    )
    .bind(person)
    .fetch_one(pool)
    .await
    .expect("chat");
    sqlx::query("INSERT INTO chat_messages (chat_id, role, content) VALUES ($1, 'user', 'q')")
        .bind(chat)
        .execute(pool)
        .await
        .expect("message");
    sqlx::query("INSERT INTO usage_receipts (request_id, account_id, model) VALUES ($1, $2, 'm')")
        .bind(Uuid::new_v4().to_string())
        .bind(account)
        .execute(pool)
        .await
        .expect("receipt");
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn removing_a_staff_member_keeps_their_chats_and_receipts() {
    run(async {
        let (pool, addr, _) = env().await;
        let (boss_id, boss) = admin(&pool, addr).await;
        let (id, desk) = plain_staff(&pool, addr, "desk@example.test").await;
        seed_chat_and_receipt(&pool, id).await;
        // They had also made a guest invite and saved a backup AI service.
        sqlx::query(
            "INSERT INTO guests (invited_by, code_hash, expires_at) VALUES ($1, 'h', now())",
        )
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO overflow_providers (label, kind, base_url, model, model_name, updated_by) \
             VALUES ('b', 'ollama', 'http://x', 'n', 'n', $1)",
        )
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        // A password link made before the removal.
        let (_, link, _) = send(
            addr,
            Method::POST,
            &format!("/admin/staff/{id}/reset"),
            &boss,
            json!({}),
        )
        .await;
        let old_link = link["token"].as_str().unwrap().to_string();

        let path = format!("/admin/staff/{id}");
        let (status, body, _) = send(addr, Method::DELETE, &path, &boss, json!({})).await;
        assert_eq!(status, 204, "{body}");

        assert_eq!(
            count(&pool, "SELECT count(*) FROM chats WHERE person_id = $1", id).await,
            1
        );
        let receipts =
            "SELECT count(*) FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
                        WHERE a.person_id = $1";
        assert_eq!(count(&pool, receipts, id).await, 1);
        let status_now: String = sqlx::query_scalar("SELECT status FROM people WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status_now, "removed");
        let line: (String, i32, Option<Uuid>, Option<String>) = sqlx::query_as(
            "SELECT action, chat_count, staff_id, reason FROM records_log WHERE person_id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .expect("records log line");
        assert_eq!(
            (line.0.as_str(), line.1, line.2),
            ("staff_removed", 1, Some(boss_id))
        );
        assert!(line.3.unwrap().contains("desk@example.test"));

        // No way back in.
        assert_eq!(
            send(addr, Method::GET, "/auth/me", &desk, json!({}))
                .await
                .0,
            401
        );
        assert_eq!(login(addr, "desk@example.test", PASSWORD).await.0, 401);
        assert_eq!(accept_staff(addr, &old_link).await.0, 400);
        let (_, list, _) = send(addr, Method::GET, "/admin/staff", &boss, json!({})).await;
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        assert_eq!(
            send(addr, Method::DELETE, &path, &boss, json!({})).await.0,
            404
        );

        // The export still has the chat and the address.
        let export = reqwest::Client::new()
            .get(format!(
                "http://{addr}/admin/people/{id}/records/export?reason=request"
            ))
            .header(COOKIE, &boss)
            .send()
            .await
            .unwrap();
        assert_eq!(export.status(), 200);
        let zip = String::from_utf8_lossy(&export.bytes().await.unwrap()).into_owned();
        assert!(zip.contains("Water main"), "chat in export");
        assert!(zip.contains("desk@example.test"), "address in export");

        // The address can be invited again. The new account starts empty and
        // the old chats stay where they are.
        let (status, body, _) = send(
            addr,
            Method::POST,
            "/admin/staff",
            &boss,
            json!({ "email": "desk@example.test" }),
        )
        .await;
        assert_eq!(status, 201, "{body}");
        let (status, me, cookie) = accept_staff(addr, body["token"].as_str().unwrap()).await;
        assert_eq!(status, 200, "{me}");
        assert_ne!(me["id"].as_str().unwrap(), id.to_string());
        let cookie = cookie.unwrap();
        let (_, chats, _) = send(addr, Method::GET, "/me/chats", &cookie, json!({})).await;
        assert_eq!(chats.as_array().map(Vec::len), Some(0), "{chats}");
        assert_eq!(
            count(&pool, "SELECT count(*) FROM chats WHERE person_id = $1", id).await,
            1
        );
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_removed_staff_members_address_can_be_added_as_a_member() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (id, _) = plain_staff(&pool, addr, "desk@example.test").await;
        let path = format!("/admin/staff/{id}");
        let gone = send(addr, Method::DELETE, &path, &boss, json!({})).await;
        assert_eq!(gone.0, 204, "{}", gone.1);
        let (_, token) = member_invite(addr, &boss, "desk@example.test").await;
        assert_eq!(accept_member(addr, &token, PASSWORD).await, 200);
        assert_eq!(login(addr, "desk@example.test", PASSWORD).await.0, 200);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn the_records_log_says_chats_go_when_not_used_for_the_set_days() {
    run(async {
        let (pool, _, _) = env().await;
        sqlx::query("UPDATE org_settings SET chat_retention_days = 30")
            .execute(&pool)
            .await
            .unwrap();
        let state = common::state(&pool, "http://127.0.0.1:1/v1");
        towncompute_service::records::run_retention_once(&state)
            .await
            .expect("retention");
        let reason: String =
            sqlx::query_scalar("SELECT reason FROM records_log WHERE action = 'retention_delete'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(reason, "automatic: no new question for 30 days");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn routing_events_older_than_ninety_days_are_cleaned_up() {
    run(async {
        let (pool, _, _) = env().await;
        sqlx::query(
            "INSERT INTO router_events (kind, at) VALUES \
             ('old', now() - interval '91 days'), ('new', now() - interval '89 days')",
        )
        .execute(&pool)
        .await
        .unwrap();
        towncompute_service::audit::cleanup(&pool)
            .await
            .expect("cleanup");
        let left: Vec<String> = sqlx::query_scalar("SELECT kind FROM router_events")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, ["new"]);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn daily_totals_count_who_answered() {
    run(async {
        let (pool, addr, _) = env().await;
        let (id, _) = admin(&pool, addr).await;
        let account: Uuid = sqlx::query_scalar("SELECT id FROM accounts WHERE person_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let today = chrono::Local::now().date_naive();
        for (served_by, via) in [
            ("lucid", Some("local")),
            ("strata", Some("local")),
            ("lucid", Some("peer")),
            ("lucid", Some("coop")),
            ("lucid", Some("trusted-circle-sharded")),
            ("Town backup", None),
            ("lucid", None),
        ] {
            sqlx::query(
                "INSERT INTO usage_receipts \
                 (request_id, account_id, model, served_by, x_lucid_routed_via) \
                 VALUES ($1, $2, 'm', $3, $4)",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(account)
            .bind(served_by)
            .bind(via)
            .execute(&pool)
            .await
            .unwrap();
        }
        let row = towncompute_service::metrics::run_for_day(&pool, today)
            .await
            .expect("metrics");
        let expected =
            json!({ "this_computer": 2, "other_computer": 3, "backup": 1, "unknown": 1 });
        assert_eq!(serde_json::to_value(row).unwrap()["answered_by"], expected);
        let listed = towncompute_service::metrics::list_daily(&pool, 14)
            .await
            .expect("list");
        assert_eq!(
            serde_json::to_value(&listed).unwrap()[0]["answered_by"],
            expected
        );

        // An answer that arrives after the day's total was stored still shows.
        sqlx::query(
            "INSERT INTO usage_receipts \
             (request_id, account_id, model, served_by, x_lucid_routed_via) \
             VALUES ('late', $1, 'm', 'lucid', 'local')",
        )
        .bind(account)
        .execute(&pool)
        .await
        .unwrap();
        let listed = towncompute_service::metrics::list_daily(&pool, 14)
            .await
            .expect("list");
        assert_eq!(
            serde_json::to_value(&listed).unwrap()[0]["answered_by"]["this_computer"],
            json!(3)
        );

        // A day whose receipts are no longer all there is not guessed at.
        sqlx::query("DELETE FROM usage_receipts WHERE served_by IN ('strata', 'Town backup')")
            .execute(&pool)
            .await
            .unwrap();
        let listed = towncompute_service::metrics::list_daily(&pool, 14)
            .await
            .expect("list");
        assert_eq!(
            serde_json::to_value(&listed).unwrap()[0]["answered_by"],
            Value::Null
        );
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_staff_invite_made_before_the_person_existed_cannot_set_their_password() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let invite = json!({ "email": "later@example.test" });
        let (status, body, _) = send(addr, Method::POST, "/admin/staff", &boss, invite).await;
        assert_eq!(status, 201, "{body}");
        let person = json!({ "display_name": "Later", "email": "later@example.test" });
        let (status, added, _) = send(addr, Method::POST, "/admin/people", &boss, person).await;
        assert_eq!(status, 201, "{added}");

        let (status, me, _) = accept_staff(addr, body["token"].as_str().unwrap()).await;
        assert_eq!(status, 400, "{me}");
        let role: String = sqlx::query_scalar("SELECT role FROM people WHERE email = $1")
            .bind("later@example.test")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(role, "member");
    });
}

/// A paused or removed member cannot be invited: the invite would delete their
/// unlocked chats and they still could not sign in.
async fn shut_out_member_is_not_invited(action: &str, words: &str) {
    let (pool, addr, _) = env().await;
    let (_, boss) = admin(&pool, addr).await;
    let address = "kim@example.test";
    let (_, first) = member_invite(addr, &boss, address).await;
    assert_eq!(accept_member(addr, &first, PASSWORD).await, 200);
    let id: Uuid = sqlx::query_scalar("SELECT id FROM people WHERE email = $1")
        .bind(address)
        .fetch_one(&pool)
        .await
        .unwrap();
    seed_chat_and_receipt(&pool, id).await;
    // Links made while the member was still active.
    let (invite_id, link) = member_invite(addr, &boss, address).await;
    let (status, staff_link, _) = send(
        addr,
        Method::POST,
        "/admin/staff",
        &boss,
        json!({ "email": address }),
    )
    .await;
    assert_eq!(status, 201, "{staff_link}");
    let path = format!("/admin/people/{id}/{action}");
    let (status, body, _) = send(addr, Method::POST, &path, &boss, json!({})).await;
    assert_eq!(status, 200, "{body}");

    let resend = format!("/admin/members/invites/{invite_id}/resend");
    let mine = json!({ "token": link, "name": "Kim", "password": NEW_PASSWORD });
    let theirs = json!({
        "token": staff_link["token"], "name": "Kim", "password": NEW_PASSWORD
    });
    for (path, cookie, request) in [
        (
            "/admin/members/invite",
            boss.as_str(),
            json!({ "email": address }),
        ),
        (resend.as_str(), boss.as_str(), json!({})),
        ("/admin/staff", boss.as_str(), json!({ "email": address })),
        ("/auth/accept-member-invite", "", mine),
        ("/auth/accept-invite", "", theirs),
    ] {
        let (status, body, _) = send(addr, Method::POST, path, cookie, request).await;
        assert_eq!(status, 409, "{path}: {body}");
        assert!(body["error"].as_str().unwrap().contains(words), "{body}");
    }

    let chats = "SELECT count(*) FROM chats WHERE person_id = $1";
    assert_eq!(count(&pool, chats, id).await, 1, "nothing is deleted");
    let role: String = sqlx::query_scalar("SELECT role FROM people WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(role, "member");
    let used: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM member_invites WHERE used_at IS NOT NULL) \
              + (SELECT count(*) FROM staff_invites WHERE used_at IS NOT NULL)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(used, 1, "only the first invite was used");
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn inviting_a_paused_member_is_refused_and_deletes_nothing() {
    run(shut_out_member_is_not_invited("suspend", "Restore them"));
}

async fn post(addr: SocketAddr, path: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
    let (status, body, _) = send(addr, Method::POST, path, cookie, body).await;
    (status, body)
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn removing_a_staff_member_closes_what_they_made() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (gone, theirs) = admin(&pool, addr).await;
        let (desk, _) = plain_staff(&pool, addr, "desk@example.test").await;

        let ask = json!({ "email": "friend@example.test", "role": "admin" });
        let (_, staff_link) = post(addr, "/admin/staff", &theirs, ask).await;
        let reset = format!("/admin/staff/{desk}/reset");
        let (_, reset_link) = post(addr, &reset, &theirs, json!({})).await;
        let (_, member_link) = member_invite(addr, &theirs, "new@example.test").await;
        let (status, used) = post(addr, "/admin/guests", &theirs, json!({})).await;
        assert_eq!(status, 200, "{used}");
        let guest =
            |code: &Value, email: &str| json!({ "code": code, "name": "Gus", "email": email });
        let first = guest(&used["code"], "gus@example.test");
        assert_eq!(post(addr, "/guest/redeem", "", first).await.0, 200);
        sqlx::query("UPDATE guests SET created_at = now() - interval '40 days'")
            .execute(&pool)
            .await
            .unwrap();
        let (status, open) = post(addr, "/admin/guests", &theirs, json!({})).await;
        assert_eq!(status, 200, "{open}");
        sqlx::query(
            "INSERT INTO tool_api_keys (person_id, key_hash, last4) VALUES ($1, 'k', 'abcd')",
        )
        .bind(gone)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO password_resets (person_id, token_hash, expires_at) \
             VALUES ($1, '\\x01', now() + interval '1 hour')",
        )
        .bind(gone)
        .execute(&pool)
        .await
        .unwrap();
        towncompute_service::two_step::create_challenge(&pool, gone)
            .await
            .unwrap();
        let kept: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT expires_at FROM guests WHERE redeemed_at IS NOT NULL")
                .fetch_one(&pool)
                .await
                .unwrap();

        let path = format!("/admin/staff/{gone}");
        let (status, body, _) = send(addr, Method::DELETE, &path, &boss, json!({})).await;
        assert_eq!(status, 204, "{body}");

        for link in [&staff_link, &reset_link] {
            let token = link["token"].as_str().unwrap();
            assert_eq!(accept_staff(addr, token).await.0, 400, "{link}");
        }
        assert_eq!(accept_member(addr, &member_link, PASSWORD).await, 400);
        let late = guest(&open["code"], "late@example.test");
        assert_eq!(post(addr, "/guest/redeem", "", late).await.0, 400);
        for table in ["tool_api_keys", "password_resets", "login_challenges"] {
            let left = format!("SELECT count(*) FROM {table} WHERE person_id = $1");
            assert_eq!(count(&pool, &left, gone).await, 0, "{table}");
        }
        let now_kept: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT expires_at FROM guests WHERE redeemed_at IS NOT NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            kept, now_kept,
            "a guest who already joined keeps their access"
        );
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_link_does_not_work_when_its_maker_may_no_longer_make_it() {
    run(async {
        let (pool, addr, _) = env().await;
        let (maker, theirs) = admin(&pool, addr).await;
        let ask = |email: &str| json!({ "email": email, "role": "admin" });
        let (_, demoted) = post(addr, "/admin/staff", &theirs, ask("one@example.test")).await;
        let (_, unknown) = post(addr, "/admin/staff", &theirs, ask("two@example.test")).await;
        let (_, plain) = member_invite(addr, &theirs, "three@example.test").await;
        let (_, orphan) = member_invite(addr, &theirs, "four@example.test").await;
        sqlx::query("UPDATE people SET staff_role = 'staff' WHERE id = $1")
            .bind(maker)
            .execute(&pool)
            .await
            .unwrap();
        for table in ["staff_invites", "member_invites"] {
            let email = if table == "staff_invites" {
                "two@example.test"
            } else {
                "four@example.test"
            };
            sqlx::query(&format!(
                "UPDATE {table} SET created_by = NULL WHERE email = $1"
            ))
            .bind(email)
            .execute(&pool)
            .await
            .unwrap();
        }

        for link in [&demoted, &unknown] {
            let token = link["token"].as_str().unwrap();
            assert_eq!(accept_staff(addr, token).await.0, 400, "{link}");
        }
        assert_eq!(accept_member(addr, &orphan, PASSWORD).await, 400);
        // Plain staff may invite a new member, so that link still works.
        assert_eq!(accept_member(addr, &plain, PASSWORD).await, 200);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_closed_link_is_closed_for_an_accept_that_had_already_started() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (gone, theirs) = admin(&pool, addr).await;
        post(
            addr,
            "/admin/staff",
            &theirs,
            json!({ "email": "a@example.test" }),
        )
        .await;
        post(
            addr,
            "/admin/staff",
            &boss,
            json!({ "email": "desk@example.test" }),
        )
        .await;
        let (_, other) = post(
            addr,
            "/admin/staff",
            &boss,
            json!({ "email": "desk@example.test" }),
        )
        .await;
        post(addr, "/admin/guests", &theirs, json!({})).await;

        // An accept that began before anything was closed.
        let mut early = pool.begin().await.unwrap();
        sqlx::query("SELECT now()")
            .execute(&mut *early)
            .await
            .unwrap();

        let token = other["token"].as_str().unwrap();
        assert_eq!(accept_staff(addr, token).await.0, 200);
        let path = format!("/admin/staff/{gone}");
        let (status, body, _) = send(addr, Method::DELETE, &path, &boss, json!({})).await;
        assert_eq!(status, 204, "{body}");

        let open: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM staff_invites \
                      WHERE used_at IS NULL AND expires_at > now()) \
                  + (SELECT count(*) FROM guests WHERE expires_at > now())",
        )
        .fetch_one(&mut *early)
        .await
        .unwrap();
        assert_eq!(open, 0);
    });
}

/// Run two removals while the rows are held, so both are in flight together.
async fn remove_together(
    pool: &PgPool,
    addr: SocketAddr,
    first: (Uuid, String),
    second: (Uuid, String),
) -> Vec<u16> {
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM people WHERE id IN ($1, $2) FOR UPDATE")
        .bind(first.0)
        .bind(second.0)
        .execute(&mut *hold)
        .await
        .unwrap();
    let spawn = |(id, cookie): (Uuid, String)| {
        tokio::spawn(async move {
            let path = format!("/admin/staff/{id}");
            send(addr, Method::DELETE, &path, &cookie, json!({}))
                .await
                .0
                .as_u16()
        })
    };
    let one = spawn(first);
    let two = spawn(second);
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    hold.commit().await.unwrap();
    let mut answers = vec![one.await.unwrap(), two.await.unwrap()];
    answers.sort_unstable();
    answers
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn two_removals_of_one_person_at_once_remove_them_once() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (id, _) = plain_staff(&pool, addr, "desk@example.test").await;
        let pair = (id, boss.clone());
        let answers = remove_together(&pool, addr, pair.clone(), pair).await;
        assert_eq!(answers, [204, 404]);
        let address: Option<String> =
            sqlx::query_scalar("SELECT former_email FROM people WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(address.as_deref(), Some("desk@example.test"));
        let lines = "SELECT count(*) FROM records_log WHERE person_id = $1";
        assert_eq!(count(&pool, lines, id).await, 1);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn two_admins_cannot_remove_each_other() {
    run(async {
        let (pool, addr, _) = env().await;
        let (a, a_cookie) = admin(&pool, addr).await;
        let (b, b_cookie) = admin(&pool, addr).await;
        let answers = remove_together(&pool, addr, (b, a_cookie), (a, b_cookie)).await;
        let left: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM people WHERE staff_role = 'admin' AND status = 'active'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(left, 1, "{answers:?}");
        assert!(
            [400, 401, 403].contains(&answers[1]),
            "the second is refused, not broken: {answers:?}"
        );
        assert_eq!(
            answers.iter().filter(|s| **s == 204).count(),
            1,
            "{answers:?}"
        );
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn planning_a_web_search_never_asks_a_backup_service() {
    run(async {
        let (pool, _, _) = env().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let backup = stub(calls.clone(), "127.0.0.1").await;
        sqlx::query("UPDATE org_settings SET lucid_base_url = 'http://127.0.0.1:1/v1'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO overflow_providers (label, kind, base_url, model, model_name, enabled) \
             VALUES ('Town backup', 'openai_compatible', $1, 'n', 'n', true)",
        )
        .bind(&backup)
        .execute(&pool)
        .await
        .unwrap();
        let state = common::state(&pool, "http://127.0.0.1:1/v1");
        let question = "What is the latest news today?";
        let plan = towncompute_service::web_search::plan(
            &state,
            "m",
            &[json!({ "role": "user", "content": question })],
            question,
            "2026-12-30",
            false,
            tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        )
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no call to the backup");
        assert_eq!(plan.planner.as_str(), "keywords");
        assert_eq!(plan.queries, [question]);
    });
}

/// An engine that answers every request with one short reply.
async fn stub(calls: Arc<AtomicUsize>, host: &str) -> String {
    let app = axum::Router::new().fallback(move || {
        let calls = calls.clone();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            axum::Json(json!({
                "status": "ok",
                "choices": [{ "message": { "role": "assistant", "content": "NO_SEARCH" },
                              "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 1, "completion_tokens": 1 }
            }))
        }
    });
    let listener = tokio::net::TcpListener::bind((host, 0))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("stub") });
    format!("http://{addr}/v1")
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL and a network address"]
fn an_answer_from_strata_on_another_computer_counts_as_another_computer() {
    run(async {
        let (pool, _, _) = env().await;
        // The address this computer has on its network: not loopback.
        let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        probe.connect("192.0.2.1:9").unwrap();
        let lan = probe.local_addr().unwrap().ip().to_string();
        let engine = stub(Arc::new(AtomicUsize::new(0)), &lan).await;
        // The macOS firewall, when on, holds back calls to an unsigned test
        // program, also from this computer. Linux and Windows run this always.
        let reached = reqwest::Client::new()
            .get(&engine)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
        if cfg!(target_os = "macos") && reached.is_err() {
            eprintln!("SKIPPED: the firewall of this Mac blocks the test program");
            return;
        }
        reached.expect("the stand-in engine answers on the network address");
        sqlx::query(
            "UPDATE org_settings SET strata_enabled = true, strata_base_url = $1, \
             strata_models = '[\"big\"]' WHERE id",
        )
        .bind(&engine)
        .execute(&pool)
        .await
        .unwrap();
        let state = common::state(&pool, "http://127.0.0.1:1/v1");
        let request = json!({
            "model": "big", "messages": [{ "role": "user", "content": "hi" }]
        });
        let routed = towncompute_service::router::chat(&state, request, false)
            .await
            .unwrap_or_else(|_| panic!("no answer"));
        assert_eq!(routed.served_by, "strata");
        assert_eq!(routed.routed_via.as_deref(), Some("peer"));
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn receipts_can_be_looked_up_by_day_without_reading_them_all() {
    run(async {
        let (pool, _, _) = env().await;
        let indexed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_indexes \
             WHERE tablename = 'usage_receipts' AND indexdef LIKE '%(created_at)')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(indexed);
    });
}

/// The text between the first pair of `$tag$` marks in a migration.
fn quoted<'a>(sql: &'a str, tag: &str) -> &'a str {
    sql.split(&format!("${tag}$")).nth(1).expect(tag)
}

#[test]
fn the_old_notices_in_the_new_migration_are_the_ones_stored_before() {
    let matched = include_str!("../migrations/0042_removed_staff_and_member_notice.sql");
    let stored = [
        (
            "old_0017",
            include_str!("../migrations/0017_member_notice_invites.sql"),
            "notice",
        ),
        (
            "old_0019",
            include_str!("../migrations/0019_records.sql"),
            "new",
        ),
        (
            "old",
            include_str!("../migrations/0041_locked_chats.sql"),
            "new",
        ),
    ];
    for language in ["en", "es"] {
        for (here, there, tag) in stored {
            assert_eq!(
                quoted(matched, &format!("{here}_{language}")),
                quoted(there, &format!("{tag}_{language}")),
            );
        }
    }
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn an_old_notice_that_was_only_saved_is_still_replaced() {
    common::runtime().block_on(async {
        let pool = database_at(41).await;
        // Saving on the settings page trims the text; a browser may send CRLF.
        sqlx::query(
            "UPDATE org_settings SET \
             member_notice_md_en = btrim(member_notice_md_en, E' \n'), \
             member_notice_md_es = replace(btrim(member_notice_md_es, E' \n'), E'\n', E'\r\n')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let before = notice(&pool).await;
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let after = notice(&pool).await;
        assert_eq!(after.2, before.2 + 1);
        assert!(after.0.contains("Web search"));
        assert!(after.1.contains("Búsqueda en internet"));
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_notice_edited_in_one_language_is_left_alone_in_both() {
    common::runtime().block_on(async {
        for edited in ["member_notice_md_en", "member_notice_md_es"] {
            let pool = database_at(41).await;
            sqlx::query(&format!("UPDATE org_settings SET {edited} = 'Our rules'"))
                .execute(&pool)
                .await
                .unwrap();
            let before = notice(&pool).await;
            sqlx::migrate!("./migrations").run(&pool).await.unwrap();
            assert_eq!(notice(&pool).await, before, "{edited}");
        }
    });
}

const ONLY_ADMIN: &str = "only admin";

async fn admins_left(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM people WHERE staff_role = 'admin' AND status = 'active'",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn email_of(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT email FROM people WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn the_only_admin_is_not_invited_as_plain_staff() {
    run(async {
        let (pool, addr, _) = env().await;
        let (id, boss) = admin(&pool, addr).await;
        let mine = json!({ "email": email_of(&pool, id).await, "role": "staff" });
        let (status, body) = post(addr, "/admin/staff", &boss, mine).await;
        assert_eq!(status, 409, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains(ONLY_ADMIN),
            "{body}"
        );
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn accepting_plain_staff_invites_cannot_leave_no_admin() {
    run(async {
        let (pool, addr, _) = env().await;
        let (a, a_cookie) = admin(&pool, addr).await;
        let (b, b_cookie) = admin(&pool, addr).await;
        // While there are two admins each may step down, but not both.
        let mut tokens = Vec::new();
        for (id, cookie) in [(a, &a_cookie), (b, &b_cookie)] {
            let mine = json!({ "email": email_of(&pool, id).await, "role": "staff" });
            let (status, body) = post(addr, "/admin/staff", cookie, mine).await;
            assert_eq!(status, 201, "{body}");
            tokens.push(body["token"].as_str().unwrap().to_string());
        }
        let mut hold = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM people FOR UPDATE")
            .execute(&mut *hold)
            .await
            .unwrap();
        let accepts: Vec<_> = tokens
            .into_iter()
            .map(|token| tokio::spawn(async move { accept_staff(addr, &token).await }))
            .collect();
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        hold.commit().await.unwrap();
        let mut answers = Vec::new();
        for accept in accepts {
            let (status, body, _) = accept.await.unwrap();
            if status == 409 {
                assert!(
                    body["error"].as_str().unwrap().contains(ONLY_ADMIN),
                    "{body}"
                );
            }
            answers.push(status.as_u16());
        }
        answers.sort_unstable();
        assert_eq!(admins_left(&pool).await, 1, "{answers:?}");
        assert_eq!(answers, [200, 409]);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn two_open_links_of_one_address_accepted_at_once_do_not_collide() {
    run(async {
        let (pool, addr, _) = env().await;
        let (boss_id, _) = admin(&pool, addr).await;
        sqlx::query("INSERT INTO people (display_name, email, role) VALUES ('Mo', 'mo@example.test', 'member')")
            .execute(&pool)
            .await
            .unwrap();
        let tokens = ["first-open-link", "second-open-link"];
        for token in tokens {
            sqlx::query(
                "INSERT INTO member_invites (token_hash, email, created_by, expires_at) \
                 VALUES (sha256($1::bytea), 'mo@example.test', $2, now() + interval '1 day')",
            )
            .bind(token.as_bytes())
            .bind(boss_id)
            .execute(&pool)
            .await
            .unwrap();
        }
        let mut hold = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM people FOR UPDATE")
            .execute(&mut *hold)
            .await
            .unwrap();
        let accepts: Vec<_> = tokens
            .into_iter()
            .map(|token| {
                tokio::spawn(async move { accept_member(addr, token, NEW_PASSWORD).await })
            })
            .collect();
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        hold.commit().await.unwrap();
        let mut answers = Vec::new();
        for accept in accepts {
            answers.push(accept.await.unwrap().as_u16());
        }
        answers.sort_unstable();
        assert_eq!(answers, [200, 400]);
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_guest_code_is_useless_once_its_maker_is_no_longer_staff() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (desk, desk_cookie) = plain_staff(&pool, addr, "desk@example.test").await;
        let (status, made) = post(addr, "/admin/guests", &desk_cookie, json!({})).await;
        assert_eq!(status, 200, "{made}, by {boss}");
        sqlx::query("DELETE FROM staff_credentials WHERE person_id = $1")
            .bind(desk)
            .execute(&pool)
            .await
            .unwrap();
        let guest = json!({ "code": made["code"], "name": "Gus", "email": "gus@example.test" });
        let (status, body) = post(addr, "/guest/redeem", "", guest).await;
        assert_eq!(status, 400, "{body}");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_notice_saved_before_0041_is_still_replaced() {
    common::runtime().block_on(async {
        // Staff pressed Save on the older text, which trims it; 0041 then left
        // it alone.
        for saved_at in [18, 40] {
            let pool = database_at(saved_at).await;
            sqlx::query(
                "UPDATE org_settings SET \
                 member_notice_md_en = btrim(member_notice_md_en, E' \n'), \
                 member_notice_md_es = btrim(member_notice_md_es, E' \n')",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::migrate!("./migrations").run(&pool).await.unwrap();
            let after = notice(&pool).await;
            assert!(
                after.0.contains("Where your question goes"),
                "saved at {saved_at}"
            );
            assert!(
                after.1.contains("A dónde va tu pregunta"),
                "saved at {saved_at}"
            );
            assert!(after.0.contains("extra AI server"), "saved at {saved_at}");
            assert!(
                after.1.contains("servidor de IA adicional"),
                "saved at {saved_at}"
            );
        }
    });
}

/// The migrations up to `last`, run into a new empty database.
async fn database_at(last: i64) -> PgPool {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (_, url) = common::fresh_database(&test_url).await;
    let mut admin = sqlx::PgConnection::connect(&url).await.expect("connect");
    sqlx::raw_sql("DROP SCHEMA public CASCADE; CREATE SCHEMA public")
        .execute(&mut admin)
        .await
        .expect("empty database");
    let pool = sqlx::PgPool::connect(&url).await.expect("pool");
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.migrations = migrator
        .migrations
        .iter()
        .filter(|migration| migration.version <= last)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    migrator.run(&pool).await.expect("old migrations");
    pool
}

async fn notice(pool: &PgPool) -> (String, String, i32) {
    sqlx::query_as(
        "SELECT member_notice_md_en, member_notice_md_es, member_notice_version FROM org_settings",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn an_unedited_member_notice_is_replaced_and_shown_once_more() {
    common::runtime().block_on(async {
        let pool = database_at(41).await;
        let before = notice(&pool).await;
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let after = notice(&pool).await;
        assert_eq!(after.2, before.2 + 1, "one new version");
        for word in [
            "Web search",
            "Backup AI service",
            "helper computer",
            "Local-only",
        ] {
            assert!(after.0.contains(word), "{word}");
        }
        for word in [
            "Búsqueda en internet",
            "Servicio de IA de respaldo",
            "computadora ayudante",
            "Solo local",
        ] {
            assert!(after.1.contains(word), "{word}");
        }
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn an_edited_member_notice_is_left_alone() {
    common::runtime().block_on(async {
        let pool = database_at(41).await;
        sqlx::query(
            "UPDATE org_settings SET member_notice_md_en = 'Our rules', \
             member_notice_md_es = 'Nuestras reglas', member_notice_version = 7",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        assert_eq!(
            notice(&pool).await,
            ("Our rules".into(), "Nuestras reglas".into(), 7)
        );
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_paused_admin_does_not_count_as_a_second_admin() {
    run(async {
        let (pool, addr, _) = env().await;
        let (id, boss) = admin(&pool, addr).await;
        let (other, _) = admin(&pool, addr).await;
        // An older version could leave a paused person with a staff sign-in.
        sqlx::query("UPDATE people SET status = 'suspended' WHERE id = $1")
            .bind(other)
            .execute(&pool)
            .await
            .unwrap();
        let mine = json!({ "email": email_of(&pool, id).await, "role": "staff" });
        let (status, body) = post(addr, "/admin/staff", &boss, mine).await;
        assert_eq!(status, 409, "{body}");
        // The paused one can still be removed.
        let (status, body, _) = send(
            addr,
            Method::DELETE,
            &format!("/admin/staff/{other}"),
            &boss,
            json!({}),
        )
        .await;
        assert_eq!(status, 204, "{body}");
    });
}

/// A guest who has asked one question, as a redeemed invite leaves them.
async fn guest_with_a_receipt(pool: &PgPool, addr: SocketAddr, boss: &str) -> (Uuid, String) {
    let (status, made) = post(addr, "/admin/guests", boss, json!({})).await;
    assert_eq!(status, 200, "{made}");
    let email = "gus@example.test".to_string();
    let body = json!({ "code": made["code"], "name": "Gus", "email": email });
    let (status, redeemed) = post(addr, "/guest/redeem", "", body).await;
    assert_eq!(status, 200, "{redeemed}");
    let person: Uuid = redeemed["guest_person_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    seed_receipt(pool, person, 199).await;
    (person, email)
}

async fn seed_receipt(pool: &PgPool, person: Uuid, cents: i64) {
    sqlx::query(
        "INSERT INTO usage_receipts (request_id, account_id, model, served_by, \
             x_lucid_routed_via, spend_cents) \
         SELECT $1, id, 'm', 'lucid', 'local', $3 FROM accounts WHERE person_id = $2",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(person)
    .bind(cents)
    .execute(pool)
    .await
    .unwrap();
}

/// No longer a guest: their own kind of account, no end date, the old usage kept.
async fn assert_no_longer_a_guest(pool: &PgPool, addr: SocketAddr, person: Uuid, kind: &str) {
    let (role, account): (String, String) = sqlx::query_as(
        "SELECT p.role, a.kind FROM people p JOIN accounts a ON a.person_id = p.id \
         WHERE p.id = $1",
    )
    .bind(person)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!((role.as_str(), account.as_str()), (kind, kind));
    let open = count(
        pool,
        "SELECT count(*) FROM guests WHERE guest_person_id = $1 AND expired_at IS NULL",
        person,
    )
    .await;
    assert_eq!(open, 0, "the guest window is closed");
    let receipts = count(
        pool,
        "SELECT count(*) FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
         WHERE a.person_id = $1",
        person,
    )
    .await;
    assert_eq!(receipts, 1);
    // What runs when a guest window ends must not touch them.
    let state = common::state(pool, &format!("http://{addr}/v1"));
    towncompute_service::guests::expire_due(
        &state,
        chrono::Utc::now() + chrono::Duration::days(400),
    )
    .await
    .unwrap();
    let ways_in = count(
        pool,
        "SELECT (SELECT count(*) FROM member_credentials WHERE person_id = $1) \
              + (SELECT count(*) FROM staff_credentials WHERE person_id = $1)",
        person,
    )
    .await;
    assert_eq!(ways_in, 1);
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_guest_who_accepts_a_member_invite_is_a_member() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (person, email) = guest_with_a_receipt(&pool, addr, &boss).await;
        let (_, token) = member_invite(addr, &boss, &email).await;
        assert_eq!(accept_member(addr, &token, NEW_PASSWORD).await, 200);
        assert_no_longer_a_guest(&pool, addr, person, "member").await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_guest_who_accepts_a_staff_invite_is_staff() {
    run(async {
        let (pool, addr, _) = env().await;
        let (_, boss) = admin(&pool, addr).await;
        let (person, email) = guest_with_a_receipt(&pool, addr, &boss).await;
        let ask = json!({ "email": email, "role": "staff" });
        let (status, link) = post(addr, "/admin/staff", &boss, ask).await;
        assert_eq!(status, 201, "{link}");
        let (status, body, _) = accept_staff(addr, link["token"].as_str().unwrap()).await;
        assert_eq!(status, 200, "{body}");
        assert_no_longer_a_guest(&pool, addr, person, "staff").await;
    });
}

/// A guest who may chat, on a server whose AI answers.
async fn chatting_guest(pool: &PgPool, addr: SocketAddr, boss: &str) -> (Uuid, String, String) {
    let (status, made) = post(addr, "/admin/guests", boss, json!({})).await;
    assert_eq!(status, 200, "{made}");
    let email = "gus@example.test".to_string();
    let body = json!({ "code": made["code"], "name": "Gus", "email": email });
    let (status, redeemed, cookie) = send(addr, Method::POST, "/guest/redeem", "", body).await;
    assert_eq!(status, 200, "{redeemed}");
    let person: Uuid = redeemed["guest_person_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    accept_the_notice(pool, person).await;
    (person, email, cookie.expect("guest session"))
}

async fn accept_the_notice(pool: &PgPool, person: Uuid) {
    sqlx::query(
        "UPDATE people SET notice_accepted_version = \
             (SELECT member_notice_version FROM org_settings) WHERE id = $1",
    )
    .bind(person)
    .execute(pool)
    .await
    .unwrap();
}

async fn env_with_answers() -> (PgPool, SocketAddr) {
    let (pool, _, _) = env().await;
    let engine = stub(Arc::new(AtomicUsize::new(0)), "127.0.0.1").await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1")
        .bind(&engine)
        .execute(&pool)
        .await
        .unwrap();
    let addr = common::serve(common::state(&pool, &engine)).await;
    (pool, addr)
}

/// Ask and read the whole answer, so that its reservation is settled.
async fn ask(addr: SocketAddr, path: &str, cookie: &str, body: Value) -> (u16, String) {
    let response = reqwest::Client::new()
        .post(format!("http://{addr}{path}"))
        .header(COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.text().await.unwrap())
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_guest_has_only_a_few_questions_in_the_air_at_once() {
    run(async {
        let (pool, addr) = env_with_answers().await;
        let (_, boss) = admin(&pool, addr).await;
        let (person, _, cookie) = chatting_guest(&pool, addr, &boss).await;
        common::lock_chats(addr, &cookie, None).await;
        let (status, chat) = post(addr, "/me/chats", &cookie, json!({})).await;
        assert_eq!(status, 201, "{chat}");
        let chat: Uuid = chat["id"].as_str().unwrap().parse().unwrap();
        let in_chat = format!("/me/chats/{chat}/messages");
        // Questions still being answered hold a reservation each.
        let open = "INSERT INTO allowance_reservations (account_id, amount_cents, expires_at) \
                    SELECT id, 0, now() + interval '5 minutes' FROM accounts WHERE person_id = $1";
        let held = "SELECT count(*) FROM allowance_reservations r \
                    JOIN accounts a ON a.id = r.account_id WHERE a.person_id = $1";
        for in_the_air in 1..=3 {
            sqlx::query(open).bind(person).execute(&pool).await.unwrap();
            let question = json!({ "messages": [{ "role": "user", "content": "hi" }] });
            let typed = common::page_body(addr, &cookie, chat, json!({ "content": "hi" })).await;
            for (path, body) in [
                ("/v1/chat/completions", question),
                (in_chat.as_str(), typed),
            ] {
                let (status, said) = ask(addr, path, &cookie, body).await;
                if in_the_air < 3 {
                    assert_eq!(status, 200, "{path}, {in_the_air} open: {said}");
                } else {
                    assert_eq!(status, 429, "{path}: {said}");
                    assert!(said.contains("guest_busy"), "{said}");
                }
                // Only the reservations put there above are left.
                let mut left = -1;
                for _ in 0..50 {
                    left = count(&pool, held, person).await;
                    if left == in_the_air {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                assert_eq!(left, in_the_air, "{path}");
            }
        }
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn the_guest_limit_ends_when_the_guest_becomes_a_member() {
    run(async {
        let (pool, addr) = env_with_answers().await;
        let (_, boss) = admin(&pool, addr).await;
        let (person, email, cookie) = chatting_guest(&pool, addr, &boss).await;
        seed_receipt(&pool, person, 200).await;
        let question = json!({ "messages": [{ "role": "user", "content": "hi" }] });
        let (status, said) = ask(addr, "/v1/chat/completions", &cookie, question.clone()).await;
        assert_eq!(status, 402, "{said}");
        assert!(said.contains("guest_limit"), "{said}");
        let (_, token) = member_invite(addr, &boss, &email).await;
        assert_eq!(accept_member(addr, &token, NEW_PASSWORD).await, 200);
        let (_, mine) = login(addr, &email, NEW_PASSWORD).await;
        accept_the_notice(&pool, person).await;
        let (status, said) = ask(addr, "/v1/chat/completions", &mine, question).await;
        assert_eq!(status, 200, "{said}");
    });
}

/// A staff invite for `member` is being accepted when `action` arrives.
async fn during_a_staff_accept(action: &str) {
    let (pool, addr, _) = env().await;
    let (_, boss) = admin(&pool, addr).await;
    new_member(addr, &boss, KIM, PASSWORD).await;
    let id = id_of(&pool, KIM).await;
    let ask = json!({ "email": KIM, "role": "staff" });
    let (status, link) = post(addr, "/admin/staff", &boss, ask).await;
    assert_eq!(status, 201, "{link}");
    let token = link["token"].as_str().unwrap().to_string();
    // The accept takes its turn and then waits for this row; the other request
    // has already seen a member and waits for its turn.
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM people WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *hold)
        .await
        .unwrap();
    let accept = tokio::spawn(async move { accept_staff(addr, &token).await });
    wait_for_blocked(&pool, 1).await;
    let path = format!("/admin/people/{id}/{action}");
    let other = tokio::spawn(async move { post(addr, &path, &boss, json!({})).await });
    wait_for_blocked(&pool, 2).await;
    hold.commit().await.unwrap();
    assert_eq!(accept.await.unwrap().0, 200);
    let (status, body) = other.await.unwrap();
    assert_eq!(status, 400, "{body}");
    let (role, now): (String, String) =
        sqlx::query_as("SELECT role, status FROM people WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((role.as_str(), now.as_str()), ("staff", "active"));
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_pause_that_meets_a_staff_accept_does_not_pause_the_new_staff_member() {
    run(during_a_staff_accept("suspend"));
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_removal_that_meets_a_staff_accept_does_not_remove_the_new_staff_member() {
    run(during_a_staff_accept("remove"));
}

const KIM: &str = "kim@example.test";

async fn new_member(addr: SocketAddr, boss: &str, email: &str, password: &str) -> String {
    let (_, link) = member_invite(addr, boss, email).await;
    assert_eq!(accept_member(addr, &link, password).await, 200);
    login(addr, email, password).await.1
}

async fn id_of(pool: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM people WHERE email = $1")
        .bind(email)
        .fetch_one(pool)
        .await
        .expect("person")
}

async fn remove_member(addr: SocketAddr, boss: &str, id: Uuid) {
    let path = format!("/admin/people/{id}/remove");
    let (status, body) = post(addr, &path, boss, json!({})).await;
    assert_eq!(status, 200, "{body}");
}

async fn get(addr: SocketAddr, path: &str, cookie: &str) -> (StatusCode, Value) {
    let (status, body, _) = send(addr, Method::GET, path, cookie, json!({})).await;
    (status, body)
}

/// The People list's row for `id`, removed people included.
async fn row_of(addr: SocketAddr, boss: &str, id: Uuid) -> Value {
    let (status, rows) = get(addr, "/admin/people?include_removed=true", boss).await;
    assert_eq!(status, 200, "{rows}");
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id.to_string().as_str())
        .expect("listed")
        .clone()
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_removed_members_address_starts_a_new_empty_account() {
    run(async {
        let (pool, addr, _) = env().await;
        let (boss_id, boss) = admin(&pool, addr).await;
        let theirs = new_member(addr, &boss, KIM, PASSWORD).await;
        let old = id_of(&pool, KIM).await;
        seed_chat_and_receipt(&pool, old).await;
        let chat: Uuid = sqlx::query_scalar("SELECT id FROM chats WHERE person_id = $1")
            .bind(old)
            .fetch_one(&pool)
            .await
            .unwrap();
        for statement in [
            "INSERT INTO chat_keys (person_id, public_key, recovery_locked) \
             VALUES ($1, decode(repeat('ab', 32), 'hex'), '{}')",
            "INSERT INTO tool_api_keys (person_id, key_hash, last4) VALUES ($1, 'h', 'abcd')",
            "INSERT INTO password_resets (person_id, token_hash, expires_at) \
             VALUES ($1, 'h', now() + interval '1 hour')",
        ] {
            sqlx::query(statement)
                .bind(old)
                .execute(&pool)
                .await
                .unwrap();
        }
        let (_, waiting) = member_invite(addr, &boss, KIM).await;

        remove_member(addr, &boss, old).await;
        // Every way in is gone.
        assert_eq!(get(addr, "/me/chats", &theirs).await.0, 401);
        assert_eq!(login(addr, KIM, PASSWORD).await.0, 401);
        assert_eq!(accept_member(addr, &waiting, NEW_PASSWORD).await, 400);
        for table in [
            "member_credentials",
            "sessions",
            "tool_api_keys",
            "password_resets",
        ] {
            let left = format!("SELECT count(*) FROM {table} WHERE person_id = $1");
            assert_eq!(count(&pool, &left, old).await, 0, "{table}");
        }

        // An administrator can still tell who had which address.
        let row = row_of(addr, &boss, old).await;
        assert_eq!(
            (&row["email"], &row["former_email"]),
            (&Value::Null, &json!(KIM))
        );
        assert_eq!(
            row_of(addr, &boss, boss_id).await["former_email"],
            Value::Null
        );
        let (_, desk) = plain_staff(&pool, addr, "desk@example.test").await;
        assert_eq!(row_of(addr, &desk, old).await["former_email"], Value::Null);
        for said in [
            "SELECT count(*) FROM records_log WHERE person_id = $1 \
             AND action = 'member_removed' AND reason LIKE '%kim@example.test%'",
            "SELECT count(*) FROM staff_audit_log WHERE target_id = $1 \
             AND detail->>'address' = 'kim@example.test'",
        ] {
            assert_eq!(count(&pool, said, old).await, 1, "{said}");
        }
        // Removing them again keeps the address.
        remove_member(addr, &boss, old).await;
        assert_eq!(row_of(addr, &boss, old).await["former_email"], KIM);

        let (_, link) = member_invite(addr, &boss, KIM).await;
        let asked = post(
            addr,
            "/auth/check-token",
            "",
            json!({ "token": link, "kind": "member" }),
        )
        .await
        .1;
        assert_eq!(asked["has_lock"], false, "{asked}");
        assert_eq!(accept_member(addr, &link, NEW_PASSWORD).await, 200);
        let new = id_of(&pool, KIM).await;
        assert_ne!(new, old);
        let (status, mine) = login(addr, KIM, NEW_PASSWORD).await;
        assert_eq!(status, 200);
        sqlx::query(
            "UPDATE people SET notice_accepted_version = \
                 (SELECT member_notice_version FROM org_settings) WHERE id = $1",
        )
        .bind(new)
        .execute(&pool)
        .await
        .unwrap();
        let (status, chats) = get(addr, "/me/chats", &mine).await;
        assert_eq!(status, 200, "{chats}");
        assert!(!chats.to_string().contains("Water main"), "{chats}");
        assert_eq!(get(addr, &format!("/me/chats/{chat}"), &mine).await.0, 404);
        for (query, expected) in [
            ("SELECT count(*) FROM chat_keys WHERE person_id = $1", 0),
            ("SELECT count(*) FROM chats WHERE person_id = $1", 0),
        ] {
            assert_eq!(count(&pool, query, new).await, expected, "{query}");
        }
        for query in [
            "SELECT count(*) FROM chats WHERE person_id = $1",
            "SELECT count(*) FROM chat_keys WHERE person_id = $1",
            "SELECT count(*) FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
             WHERE a.person_id = $1",
        ] {
            assert_eq!(count(&pool, query, old).await, 1, "kept: {query}");
        }

        // "Add person" takes a removed address too.
        remove_member(addr, &boss, new).await;
        let add = json!({ "display_name": "Kim", "email": KIM });
        let (status, body) = post(addr, "/admin/people", &boss, add).await;
        assert_eq!(status, 201, "{body}");
    });
}

/// name, email, former email, passwords, sessions, chats.
type Person = (String, Option<String>, Option<String>, i64, i64, i64);

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn members_removed_before_this_version_free_their_address() {
    common::runtime().block_on(async {
        let pool = database_at(41).await;
        for (name, email, status) in [
            ("Old", "old@example.test", "removed"),
            ("Upper", "Case@example.test", "removed"),
            ("Lower", "case@example.test", "removed"),
            ("Gone", "Live@example.test", "removed"),
            ("Living", "live@example.test", "active"),
            ("Paused", "paused@example.test", "suspended"),
        ] {
            sqlx::query(
                "WITH p AS (INSERT INTO people (display_name, email, role, status) \
                            VALUES ($1, $2, 'member', $3) RETURNING id), \
                      a AS (INSERT INTO accounts (person_id, kind) SELECT id, 'member' FROM p), \
                      c AS (INSERT INTO member_credentials (person_id, password_hash) \
                            SELECT id, 'x' FROM p), \
                      h AS (INSERT INTO chats (person_id, title) SELECT id, 'Kept' FROM p) \
                 INSERT INTO sessions (person_id, token_hash, expires_at) \
                 SELECT id, convert_to($2, 'UTF8'), now() + interval '1 day' FROM p",
            )
            .bind(name)
            .bind(email)
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
        }
        for email in ["old@example.test", "live@example.test"] {
            sqlx::query(
                "INSERT INTO member_invites (token_hash, email, expires_at) \
                 VALUES (convert_to($1, 'UTF8'), $1, now() + interval '1 day')",
            )
            .bind(email)
            .execute(&pool)
            .await
            .unwrap();
        }
        // Somebody who was removed while staff: a password, an open staff
        // invite to the address and a guest code they made.
        let gone: Uuid = sqlx::query_scalar(
            "INSERT INTO people (display_name, email, role, staff_role, status) \
             VALUES ('Was staff', 'desk@example.test', 'staff', 'admin', 'removed') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for statement in [
            "INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, 'x')",
            "INSERT INTO staff_invites (token_hash, email, role, expires_at, created_by) \
             VALUES ('t', 'desk@example.test', 'staff', now() + interval '1 day', $1)",
            "INSERT INTO guests (invited_by, code_hash, expires_at) \
             VALUES ($1, encode(sha256('their-code'), 'hex'), now() + interval '1 day')",
        ] {
            sqlx::query(statement)
                .bind(gone)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        let people: Vec<Person> = sqlx::query_as(
            "SELECT p.display_name, p.email, p.former_email, \
                    (SELECT count(*) FROM member_credentials c WHERE c.person_id = p.id), \
                    (SELECT count(*) FROM sessions s WHERE s.person_id = p.id), \
                    (SELECT count(*) FROM chats h WHERE h.person_id = p.id) \
             FROM people p WHERE p.role = 'member' ORDER BY p.display_name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let row = |name: &str, email: Option<&str>, former: Option<&str>, ways: i64| {
            (
                name.to_string(),
                email.map(String::from),
                former.map(String::from),
                ways,
                ways,
                1,
            )
        };
        assert_eq!(
            people,
            [
                row("Gone", None, Some("Live@example.test"), 0),
                row("Living", Some("live@example.test"), None, 1),
                row("Lower", None, Some("case@example.test"), 0),
                row("Old", None, Some("old@example.test"), 0),
                row("Paused", Some("paused@example.test"), None, 1),
                row("Upper", None, Some("Case@example.test"), 0),
            ]
        );
        let open: Vec<String> = sqlx::query_scalar(
            "SELECT email FROM member_invites WHERE cancelled_at IS NULL ORDER BY 1",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(open, ["live@example.test"]);
        let left: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM staff_credentials WHERE person_id = $1) \
                  + (SELECT count(*) FROM staff_invites \
                     WHERE email = 'desk@example.test' AND expires_at > now())",
        )
        .bind(gone)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(left, 0);
        let addr = common::serve(common::state(&pool, "http://127.0.0.1:1/v1")).await;
        let redeem = |code: Value| {
            let body = json!({ "code": code, "name": "Gus", "email": "old@example.test" });
            post(addr, "/guest/redeem", "", body)
        };
        assert_eq!(redeem(json!("their-code")).await.0, 400);
        let (_, boss) = admin(&pool, addr).await;
        let (_, made) = post(addr, "/admin/guests", &boss, json!({})).await;
        let (status, body) = redeem(made["code"].clone()).await;
        assert_eq!(status, 200, "the freed address: {body}");
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn guests_an_older_version_left_half_way_are_repaired() {
    common::runtime().block_on(async {
        let pool = database_at(41).await;
        // name, role, status, table that holds their password (or none).
        for (name, role, status, password) in [
            ("to-member", "guest", "active", Some("member_credentials")),
            ("to-staff", "staff", "active", Some("staff_credentials")),
            ("only-guest", "guest", "active", None),
            (
                "paused-staff",
                "staff",
                "suspended",
                Some("staff_credentials"),
            ),
            (
                "paused-guest",
                "guest",
                "suspended",
                Some("member_credentials"),
            ),
            (
                "removed-staff",
                "staff",
                "removed",
                Some("staff_credentials"),
            ),
        ] {
            let kind = if name == "paused-staff" {
                "member"
            } else {
                "guest"
            };
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO people (display_name, email, role, status) VALUES ($1, $1, $2, $3) \
                 RETURNING id",
            )
            .bind(name)
            .bind(role)
            .bind(status)
            .fetch_one(&pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO accounts (person_id, kind) VALUES ($1, $2)")
                .bind(id)
                .bind(kind)
                .execute(&pool)
                .await
                .unwrap();
            if let Some(table) = password {
                sqlx::query(&format!(
                    "INSERT INTO {table} (person_id, password_hash) VALUES ($1, 'x')"
                ))
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
            }
            if kind == "guest" {
                sqlx::query(
                    "INSERT INTO guests (invited_by, code_hash, expires_at, redeemed_at, \
                                         guest_person_id) \
                     VALUES ($1, $2, now() + interval '30 days', now(), $1)",
                )
                .bind(id)
                .bind(name)
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let now: Vec<(String, String, String, String, Option<bool>)> = sqlx::query_as(
            "SELECT p.display_name, p.role, p.status, a.kind, \
                    (SELECT g.expired_at IS NOT NULL FROM guests g WHERE g.guest_person_id = p.id) \
             FROM people p JOIN accounts a ON a.person_id = p.id ORDER BY 1",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let row = |name: &str, role: &str, status: &str, kind: &str, ended: Option<bool>| {
            (name.into(), role.into(), status.into(), kind.into(), ended)
        };
        assert_eq!(
            now,
            [
                row("only-guest", "guest", "active", "guest", Some(false)),
                row("paused-guest", "member", "suspended", "member", Some(true)),
                row("paused-staff", "staff", "suspended", "member", None),
                row("removed-staff", "staff", "removed", "staff", Some(true)),
                row("to-member", "member", "active", "member", Some(true)),
                row("to-staff", "staff", "active", "staff", Some(true)),
            ]
        );
        let lines: Vec<String> =
            sqlx::query_scalar("SELECT detail FROM guest_ledger ORDER BY detail")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            lines,
            [
                "given a member account",
                "given a member account",
                "given a staff account",
                "given a staff account"
            ]
        );
        let state = common::state(&pool, "http://127.0.0.1:1/v1");
        let later = chrono::Utc::now() + chrono::Duration::days(400);
        towncompute_service::guests::expire_due(&state, later)
            .await
            .unwrap();
        let passwords: i64 = sqlx::query_scalar("SELECT count(*) FROM member_credentials")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(passwords, 2);
    });
}
