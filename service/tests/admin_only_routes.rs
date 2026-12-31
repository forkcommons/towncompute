//! Every staff route keeps the two-step rule, and every route that deletes or
//! changes what cannot be undone refuses staff who are not administrators.

mod common;

use std::collections::BTreeSet;

use common::{env_var, fresh_database, serve, state};
use reqwest::{header, Method};
use serde_json::{json, Value};
use sqlx::PgPool;
use towncompute_service::auth::{create_staff, hash_password};

const PASSWORD: &str = "correct horse battery staple";

/// Routes outside `/admin/`. None of them is for staff only. A new route goes
/// under `/admin/` when staff use it, or here when anyone else does.
const NOT_STAFF_ROUTES: &[&str] = &[
    "/health",
    "/helper/target-version",
    "/helper/report",
    "/helper/enroll-back",
    "/setup/status",
    "/setup/role",
    "/setup/role/status",
    "/setup",
    "/auth/login",
    "/auth/two-step",
    "/auth/logout",
    "/auth/me",
    "/auth/accept-invite",
    "/auth/accept-member-invite",
    "/auth/forgot-password",
    "/auth/reset-password",
    "/auth/check-token",
    "/me",
    "/me/usage",
    "/me/two-step",
    "/me/two-step/start",
    "/me/two-step/confirm",
    "/me/two-step/disable",
    "/me/notice",
    "/me/accept-notice",
    "/me/chat-key",
    "/me/chat-key/password",
    "/me/chat-key/start-over",
    "/me/chats",
    "/me/chats/{id}",
    "/me/chats/{id}/messages",
    "/feedback",
    "/guest/redeem",
    "/robots.txt",
    "/llms.txt",
    "/api/public/info",
    "/api/public/openapi.json",
    "/agent/mcp",
    "/v1/chat/completions",
    "/v1/models",
];

/// Every path the router names, read from its source.
fn route_paths() -> BTreeSet<String> {
    let source = include_str!("../src/lib.rs");
    let router = source
        .split_once("pub fn build_app(")
        .expect("build_app")
        .1
        .split_once("let app = if")
        .expect("end of the route list")
        .0;
    router
        .split(".route(")
        .skip(1)
        .map(|rest| {
            rest.split('"')
                .nth(1)
                .expect("a route path in quotes")
                .to_string()
        })
        .collect()
}

fn filled(path: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in path.chars() {
        match c {
            '{' => {
                inside = true;
                out.push_str("00000000-0000-0000-0000-000000000001");
            }
            '}' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

async fn environment() -> (std::net::SocketAddr, PgPool) {
    dotenvy::dotenv().ok();
    let (pool, _) = fresh_database(&env_var("TEST_DATABASE_URL")).await;
    let addr = serve(state(&pool, "http://127.0.0.1:9/v1")).await;
    (addr, pool)
}

async fn sign_in(addr: std::net::SocketAddr, email: &str) -> String {
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": PASSWORD }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "login for {email}");
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("cookie text")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

async fn call(
    addr: std::net::SocketAddr,
    cookie: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = reqwest::Client::new()
        .request(method, format!("http://{addr}{path}"))
        .header(header::COOKIE, cookie);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.expect("request");
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn every_staff_route_waits_for_two_step_setup() {
    common::runtime().block_on(async {
        let (addr, pool) = environment().await;
        create_staff(&pool, "boss@example.test", "Boss", PASSWORD)
            .await
            .expect("create admin");
        sqlx::query("UPDATE org_settings SET require_two_step = true")
            .execute(&pool)
            .await
            .expect("require two-step");
        let cookie = sign_in(addr, "boss@example.test").await;

        let paths = route_paths();
        let (admin, other): (Vec<_>, Vec<_>) =
            paths.iter().partition(|path| path.starts_with("/admin/"));
        for path in other {
            assert!(
                NOT_STAFF_ROUTES.contains(&path.as_str()),
                "{path} is new: put a staff route under /admin/, or list it here"
            );
        }
        assert!(admin.len() >= 80, "only {} staff routes read", admin.len());

        let mut open = Vec::new();
        for path in admin {
            let mut served = 0;
            for method in [Method::GET, Method::POST, Method::PUT, Method::DELETE] {
                let (status, body) = call(addr, &cookie, method.clone(), &filled(path), None).await;
                if status == 405 {
                    continue;
                }
                served += 1;
                if status != 403 || body["code"] != "two_step_setup_required" {
                    open.push(format!("{method} {path} -> {status}"));
                }
            }
            assert!(served > 0, "no method answers {path}");
        }
        assert!(
            open.is_empty(),
            "{} staff routes answer before two-step is set up:\n{}",
            open.len(),
            open.join("\n")
        );

        // What is needed to set it up, or to leave, stays open.
        for (method, path) in [
            (Method::GET, "/auth/me"),
            (Method::GET, "/me/two-step"),
            (Method::POST, "/me/two-step/start"),
            (Method::POST, "/auth/logout"),
        ] {
            let body = (path == "/me/two-step/start").then(|| json!({}));
            let (status, _) = call(addr, &cookie, method, path, body).await;
            assert!(status < 300, "{path} stays reachable, got {status}");
        }
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn staff_who_are_not_admins_cannot_delete_or_replace() {
    common::runtime().block_on(async {
        let (addr, pool) = environment().await;
        let person: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO people (display_name, email, role, staff_role) \
             VALUES ('Plain Staff', 'staff@example.test', 'staff', 'staff') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("staff person");
        sqlx::query("INSERT INTO staff_credentials (person_id, password_hash) VALUES ($1, $2)")
            .bind(person)
            .bind(hash_password(PASSWORD).expect("hash"))
            .execute(&pool)
            .await
            .expect("staff credential");
        let cookie = sign_in(addr, "staff@example.test").await;

        let id = "00000000-0000-0000-0000-000000000001";
        let cases: Vec<(Method, String, Option<Value>)> = vec![
            (Method::DELETE, format!("/admin/staff/{id}"), None),
            (Method::POST, format!("/admin/staff/{id}/reset"), None),
            (
                Method::POST,
                format!("/admin/staff/{id}/two-step/reset"),
                None,
            ),
            (Method::POST, format!("/admin/people/{id}/suspend"), None),
            (Method::POST, format!("/admin/people/{id}/remove"), None),
            (
                Method::DELETE,
                format!("/admin/people/{id}/records/chats"),
                Some(json!({ "reason": "x" })),
            ),
            (
                Method::POST,
                "/admin/records/unlocked-chats/delete".into(),
                Some(json!({ "chats": 1, "confirm": true })),
            ),
            (
                Method::PUT,
                "/admin/records/settings".into(),
                Some(json!({ "keep_chat_history": false, "confirm": true })),
            ),
            (Method::DELETE, format!("/admin/overflow/{id}"), None),
            (Method::DELETE, "/admin/lucid/peers/x/nickname".into(), None),
            (
                Method::PUT,
                "/admin/backups/settings".into(),
                Some(json!({ "folder": null, "keep_days": 1, "daily_time": "02:00" })),
            ),
            (Method::POST, "/admin/backups/run".into(), None),
            (Method::POST, "/admin/updates/install".into(), None),
            (Method::POST, "/admin/updates/revert".into(), None),
            (Method::POST, "/admin/lucid/restart".into(), None),
            (
                Method::PUT,
                "/admin/agent-access/policy".into(),
                Some(json!({
                    "public_agents": true,
                    "ai_training": false,
                    "delegated_agents": false
                })),
            ),
            (
                Method::POST,
                "/admin/agent-access/tokens".into(),
                Some(json!({
                    "label": "denied",
                    "scopes": ["read:health"]
                })),
            ),
            (
                Method::DELETE,
                format!("/admin/agent-access/tokens/{id}"),
                None,
            ),
        ];
        for (method, path, body) in cases {
            let (status, answer) = call(addr, &cookie, method.clone(), &path, body).await;
            assert_eq!(status, 403, "{method} {path}: {answer}");
        }
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn staff_routes_are_refused_when_the_two_step_rule_cannot_be_read() {
    common::runtime().block_on(async {
        let (addr, pool) = environment().await;
        create_staff(&pool, "boss@example.test", "Boss", PASSWORD)
            .await
            .expect("create admin");
        let cookie = sign_in(addr, "boss@example.test").await;
        sqlx::query("ALTER TABLE org_settings RENAME COLUMN require_two_step TO unreadable")
            .execute(&pool)
            .await
            .expect("make the rule unreadable");

        // One route of each session type.
        for path in ["/admin/staff", "/admin/backups"] {
            let (status, body) = call(addr, &cookie, Method::GET, path, None).await;
            assert_eq!(status, 503, "{path}: {body}");
            assert_eq!(body["code"], "two_step_check_failed", "{path}");
        }
        for (method, path) in [
            (Method::GET, "/auth/me"),
            (Method::POST, "/me/two-step/start"),
            (Method::POST, "/auth/logout"),
        ] {
            let body = (path == "/me/two-step/start").then(|| json!({}));
            let (status, _) = call(addr, &cookie, method, path, body).await;
            assert!(status < 300, "{path} stays reachable, got {status}");
        }
    });
}
