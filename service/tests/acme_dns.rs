//! The Hostinger DNS provider against a local mock HTTP server (part B).
//!
//! No real Hostinger API, Let's Encrypt or Cloudflare is contacted; the server
//! listens on a random loopback port and records every request.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::{routing::any, Router};
use serde_json::{json, Value};
use towncompute_service::acme_dns::{ApiToken, DnsProvider, HostingerProvider, HOSTINGER_API_BASE};

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    authorization: Option<String>,
    body: Value,
}

#[derive(Clone)]
struct MockState {
    status: StatusCode,
    reply: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

async fn record(
    State(state): State<MockState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state.requests.lock().unwrap().push(Recorded {
        method: method.to_string(),
        path: uri.path().to_string(),
        authorization: headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        body: parsed,
    });
    (state.status, state.reply.clone())
}

/// Start the mock and return its base URL plus the shared request log.
async fn mock(status: StatusCode, reply: &str) -> (String, Arc<Mutex<Vec<Recorded>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let state = MockState {
        status,
        reply: reply.to_string(),
        requests: requests.clone(),
    };
    let app = Router::new().fallback(any(record)).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock");
    let addr: SocketAddr = listener.local_addr().expect("mock addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve mock");
    });
    (format!("http://{addr}"), requests)
}

fn provider(base: &str) -> HostingerProvider {
    HostingerProvider::with_base_url(
        ApiToken::new("test-token-123"),
        Some("towncompute.net".into()),
        base,
    )
}

#[tokio::test]
async fn create_sends_the_exact_safe_body_and_the_bearer_token() {
    let (base, requests) = mock(StatusCode::OK, "{}").await;
    provider(&base)
        .create_txt("_acme-challenge.hub.towncompute.net", "the-txt-value")
        .await
        .expect("create should succeed");

    let sent = requests.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let request = &sent[0];
    assert_eq!(request.method, "PUT");
    assert_eq!(request.path, "/api/dns/v1/zones/towncompute.net");
    assert_eq!(
        request.authorization.as_deref(),
        Some("Bearer test-token-123")
    );
    assert_eq!(
        request.body,
        json!({
            "overwrite": false,
            "zone": [{
                "name": "_acme-challenge.hub",
                "type": "TXT",
                "ttl": 300,
                "records": [{ "content": "the-txt-value" }],
            }],
        })
    );
    assert_eq!(request.body["overwrite"], json!(false));
}

#[tokio::test]
async fn delete_removes_only_this_orders_value_from_a_shared_txt_set() {
    // A wildcard and an apex share `_acme-challenge.hub`: the other value must
    // survive (audit COR-11).
    let zone = json!([{
        "name": "_acme-challenge.hub",
        "type": "TXT",
        "ttl": 300,
        "records": [
            { "content": "value-to-remove" },
            { "content": "value-to-keep" }
        ]
    }])
    .to_string();
    let (base, requests) = mock(StatusCode::OK, &zone).await;
    provider(&base)
        .delete_txt("_acme-challenge.hub.towncompute.net", "value-to-remove")
        .await
        .expect("delete should succeed");

    let sent = requests.lock().unwrap();
    assert_eq!(sent.len(), 2, "one read, one update");
    assert_eq!(sent[0].method, "GET");
    let request = &sent[1];
    assert_eq!(request.method, "PUT");
    assert_eq!(request.path, "/api/dns/v1/zones/towncompute.net");
    assert_eq!(request.body["overwrite"], json!(true));
    let records = request.body["zone"][0]["records"]
        .as_array()
        .expect("records");
    assert_eq!(records, &vec![json!({ "content": "value-to-keep" })]);
}

#[tokio::test]
async fn delete_removes_the_whole_set_when_our_value_was_the_last_one() {
    let zone = json!([{
        "name": "_acme-challenge.hub",
        "type": "TXT",
        "ttl": 300,
        "records": [{ "content": "\"value-only\"" }]
    }])
    .to_string();
    let (base, requests) = mock(StatusCode::OK, &zone).await;
    provider(&base)
        .delete_txt("_acme-challenge.hub.towncompute.net", "value-only")
        .await
        .expect("delete should succeed");

    let sent = requests.lock().unwrap();
    assert_eq!(sent.len(), 2, "one read, one delete");
    let request = &sent[1];
    assert_eq!(request.method, "DELETE");
    assert_eq!(
        request.body,
        json!({ "filters": [{ "name": "_acme-challenge.hub", "type": "TXT" }] })
    );
}

#[tokio::test]
async fn a_401_is_reported_as_a_token_problem() {
    let (base, _requests) = mock(StatusCode::UNAUTHORIZED, "{\"message\":\"unauthorized\"}").await;
    let error = provider(&base)
        .create_txt("_acme-challenge.hub.towncompute.net", "value")
        .await
        .expect_err("401 must fail")
        .to_string();
    assert!(error.contains("API token"), "{error}");
    assert!(!error.contains("test-token-123"), "{error}");
}

#[tokio::test]
async fn a_422_is_reported_in_plain_words() {
    let (base, _requests) = mock(
        StatusCode::UNPROCESSABLE_ENTITY,
        "{\"message\":\"bad record\"}",
    )
    .await;
    let error = provider(&base)
        .create_txt("_acme-challenge.hub.towncompute.net", "value")
        .await
        .expect_err("422 must fail")
        .to_string();
    assert!(error.contains("422"), "{error}");
    assert!(error.contains("bad record"), "{error}");
}

#[tokio::test]
async fn a_domain_outside_the_zone_sends_no_request() {
    let (base, requests) = mock(StatusCode::OK, "{}").await;
    provider(&base)
        .create_txt("_acme-challenge.hub.other.net", "value")
        .await
        .expect_err("outside the zone must be refused");
    assert!(
        requests.lock().unwrap().is_empty(),
        "nothing may reach the DNS API"
    );
}

#[test]
fn the_default_base_is_hostinger_and_never_cloudflare() {
    // The env override only changes the request base at runtime; the constant
    // itself is the fixed built-in default, so assert it without a condition.
    assert_eq!(HOSTINGER_API_BASE, "https://developers.hostinger.com");
    assert!(!HOSTINGER_API_BASE.contains("cloudflare"));
}
