//! `POST /setup/role` before the first admin exists: who on the network can
//! reach it, and which codes it takes.
//!
//! Requires Postgres at TEST_DATABASE_URL.

mod common;

use axum::http::StatusCode;
use serde_json::{json, Value};
use towncompute_service::auth::create_staff;
use towncompute_service::join_code::JoinCode;

fn code(bootstrap: &str) -> String {
    JoinCode {
        invitation: "lucid://join/abc".into(),
        bootstrap: vec![bootstrap.into()],
        hub_url: "http://10.0.0.5:8090".into(),
        back_token: "tok".into(),
        hub_pin: None,
        hub_cert: None,
    }
    .encode()
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_visitor_on_the_network_reaches_setup_role_only_before_setup() {
    common::runtime().block_on(async {
        dotenvy::dotenv().ok();
        let test_url = common::env_var("TEST_DATABASE_URL");
        let (pool, _db_url) = common::fresh_database(&test_url).await;
        let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
        let data_dir = std::env::temp_dir().join(format!("tc-role-route-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&data_dir).expect("data dir");
        state.data_dir = data_dir.clone();
        // The test connects from 127.0.0.1; as a trusted proxy it can say which
        // address the visitor has.
        state.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
        let addr = common::serve(state).await;

        let post = |from: &'static str, code: String| async move {
            let response = reqwest::Client::new()
                .post(format!("http://{addr}/setup/role"))
                .header("x-forwarded-for", from)
                .json(&json!({ "join_code": code }))
                .send()
                .await
                .expect("POST /setup/role");
            let status = response.status();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            (
                status,
                body["error"].as_str().unwrap_or_default().to_string(),
            )
        };

        let crafted = code("/ip4/10.0.0.5/tcp/4002\nTOWNCOMPUTE_INSTALL_DIR=/tmp/x");
        // No sign-in and no cookie: a computer on the local network gets in.
        let (status, error) = post("192.168.1.50", crafted.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert!(
            error.contains("does not accept"),
            "a clear message: {error}"
        );
        assert!(
            !data_dir.join("setup").join("role-request.json").exists(),
            "nothing is handed to the root trigger"
        );
        // An address outside the local network does not.
        let (status, _) = post("203.0.113.9", code("/ip4/10.0.0.5/tcp/4002")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // Once an admin exists, nobody does.
        create_staff(
            &pool,
            "boss@example.test",
            "Boss",
            "correct horse battery staple",
        )
        .await
        .expect("create staff");
        let (status, _) = post("192.168.1.50", crafted).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        pool.close().await;
        let _ = std::fs::remove_dir_all(&data_dir);
    });
}
