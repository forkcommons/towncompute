//! The routes for this computer and its local network, asked through a trusted
//! proxy (the test service trusts loopback).

mod common;

use common::{env_var, fresh_database, serve, state};
use serde_json::json;

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn local_routes_refuse_a_visitor_the_proxy_does_not_place_nearby() {
    common::runtime().block_on(async {
        dotenvy::dotenv().ok();
        let (pool, _) = fresh_database(&env_var("TEST_DATABASE_URL")).await;
        let addr = serve(state(&pool, "http://127.0.0.1:9/v1")).await;
        let client = reqwest::Client::new();
        let ask = |forwarded: Option<&'static str>, post: bool, path: &'static str| {
            let url = format!("http://{addr}{path}");
            let mut request = if post {
                client.post(url).json(&json!({
                    "join_code": "x", "peer_id": "abc", "version": "1.0.0", "os": "linux"
                }))
            } else {
                client.get(url)
            };
            if let Some(value) = forwarded {
                request = request.header("x-forwarded-for", value);
            }
            async move { request.send().await.expect("request").status().as_u16() }
        };
        let routes = [
            (true, "/setup/role"),
            (false, "/setup/role/status"),
            (false, "/helper/target-version"),
            (true, "/helper/report"),
        ];

        // The refusal says why, and what to do about it.
        for (post, path) in routes {
            let url = format!("http://{addr}{path}");
            let request = if post {
                client.post(url).json(&json!({
                    "join_code": "x", "peer_id": "abc", "version": "1.0.0", "os": "linux"
                }))
            } else {
                client.get(url)
            };
            let response = request.send().await.expect("request");
            assert_eq!(response.status().as_u16(), 403, "{path}");
            let body: serde_json::Value = response.json().await.expect("json");
            assert_eq!(body["code"], "proxy_visitor_unknown", "{path}: {body}");
            let text = body["error"].as_str().unwrap_or_default();
            assert!(text.contains("proxy's address"), "{path}: {text}");
        }
        // A visitor the proxy does name, and names as outside, is just refused.
        let outside: serde_json::Value = client
            .get(format!("http://{addr}/helper/target-version"))
            .header("x-forwarded-for", "203.0.113.7")
            .send()
            .await
            .expect("request")
            .json()
            .await
            .expect("json");
        assert_eq!(outside["error"], "forbidden", "{outside}");

        for (post, path) in routes {
            for forwarded in [
                None,
                Some("203.0.113.7"),
                Some("203.0.113.7:51234"),
                Some("[2001:db8::1]:443"),
                Some("unknown"),
                Some("192.168.1.5, unknown"),
            ] {
                let status = ask(forwarded, post, path).await;
                assert_eq!(status, 403, "{path} with {forwarded:?}");
            }
            for forwarded in ["192.168.1.5", "192.168.1.5:40000", "::ffff:192.168.1.5"] {
                let status = ask(Some(forwarded), post, path).await;
                assert_ne!(status, 403, "{path} with {forwarded}");
            }
        }
    });
}
