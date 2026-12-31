//! Tests for ForkCommons Agent-Ready Standard v1.0 runtime surface, hard human-only
//! gates, delegated MCP endpoint, fail-closed corruption handling, route truth,
//! and Windows loopback socket stability.

use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use reqwest::{header, Method};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use towncompute_service::agent_access::{
    build_public_openapi, render_llms_txt, AgentAccess, AgentPolicy, MAX_MCP_BODY_BYTES,
};
use towncompute_service::crypto::Crypto;
use towncompute_service::{build_app, AppState, TlsChoice};
use uuid::Uuid;

fn temp_data_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "towncompute-agent-ready-{label}-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).expect("create temp data dir");
    dir
}

fn lazy_state(data_dir: PathBuf) -> AppState {
    AppState {
        // Lazy pool never opens a connection for public discovery or gate tests.
        pool: PgPoolOptions::new()
            .connect_lazy("postgres://towncompute:unused@127.0.0.1:1/towncompute")
            .expect("lazy pool"),
        crypto: Crypto::from_base64("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=")
            .expect("valid key"),
        default_model: "phi4-mini:latest".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        lucid_base_url: "http://127.0.0.1:9/v1".into(),
        search_url: None,
        search_plan_model: None,
        local_only_forced: false,
        dashboard_dir: None,
        lucid_admin: towncompute_service::lucid_admin::LucidAdmin::from_env(),
        database_url: None,
        data_dir,
        trusted_proxies: Vec::new(),
        tls: TlsChoice::None,
        acme: towncompute_service::acme::AcmeSlot::new(None),
    }
}

async fn spawn_app(data_dir: PathBuf) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = build_app(lazy_state(data_dir));
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

fn router_paths_from_source() -> BTreeSet<String> {
    let source = include_str!("../src/lib.rs");
    let router = source
        .split_once("pub fn build_app(")
        .expect("build_app")
        .1
        .split_once("let app = if")
        .expect("end of route list")
        .0;
    router
        .split(".route(")
        .skip(1)
        .map(|rest| {
            rest.split('"')
                .nth(1)
                .expect("route path string")
                .to_string()
        })
        .collect()
}

fn sha256_hex(raw: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(raw.as_bytes());
    let mut hash = String::new();
    for b in digest {
        hash.push_str(&format!("{b:02x}"));
    }
    hash
}

fn seed_state(data_dir: &std::path::Path, policy: AgentPolicy, token_raw: Option<&str>) -> Uuid {
    let id = Uuid::new_v4();
    let tokens = match token_raw {
        Some(raw) => json!([{
            "id": id,
            "label": "Test agent",
            "prefix": "tc_agent_test00...",
            "token_hash": sha256_hex(raw),
            "scopes": ["read:health", "read:models"],
            "rate_limit_rpm": 60,
            "created_at": chrono::Utc::now().to_rfc3339(),
            "expires_at": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
            "revoked_at": Value::Null,
            "created_by": "Tester"
        }]),
        None => json!([]),
    };
    let state = json!({
        "schema_version": 1,
        "policy": policy,
        "tokens": tokens,
        "audit": []
    });
    std::fs::write(
        data_dir.join("agent-access.json"),
        serde_json::to_vec_pretty(&state).expect("json"),
    )
    .expect("write state");
    id
}

#[test]
fn route_truth_openapi_manifest_and_llms_match_router() {
    let routes = router_paths_from_source();
    let openapi = build_public_openapi();
    let paths = openapi["paths"].as_object().expect("openapi paths");
    assert_eq!(paths.len(), 5, "only 5 public/health endpoints in OpenAPI");
    for path in paths.keys() {
        assert!(routes.contains(path), "OpenAPI path {path} not in router");
        assert!(
            !path.starts_with("/admin")
                && !path.starts_with("/auth")
                && !path.starts_with("/me")
                && !path.starts_with("/setup")
                && !path.starts_with("/helper")
                && !path.starts_with("/guest")
                && !path.starts_with("/v1")
                && !path.starts_with("/agent"),
            "private path leaked into public OpenAPI: {path}"
        );
    }

    let manifest_raw = include_str!("../../install-manifest.json");
    let manifest: Value = serde_json::from_str(manifest_raw).expect("manifest json");
    for ep in manifest["health_endpoints"]
        .as_array()
        .expect("health_endpoints")
    {
        let p = ep.as_str().expect("path");
        assert!(routes.contains(p), "manifest health endpoint {p} missing");
    }
    let pub_ep = manifest["public_endpoints"]
        .as_object()
        .expect("public_endpoints");
    for key in ["robots_txt", "llms_txt", "openapi_public", "mcp_agent"] {
        if let Some(p) = pub_ep.get(key).and_then(Value::as_str) {
            assert!(routes.contains(p), "manifest {key} {p} missing");
        }
    }
    for ep in manifest["operator_controls"]["policy_endpoints"]
        .as_array()
        .expect("policy_endpoints")
    {
        let p = ep.as_str().expect("path");
        assert!(routes.contains(p), "manifest policy endpoint {p} missing");
    }
    if let Some(p) = manifest["operator_controls"]["audit_endpoint"].as_str() {
        assert!(routes.contains(p), "manifest audit endpoint {p} missing");
    }

    // org_name newlines must be sanitized so Markdown structure cannot be spoofed.
    let llms = render_llms_txt("Town\n## Fake Policy", &AgentPolicy::default());
    assert!(!llms.contains("\n## Fake Policy"));
    for expected in [
        "/health",
        "/robots.txt",
        "/llms.txt",
        "/api/public/info",
        "/api/public/openapi.json",
        "/agent/mcp",
    ] {
        assert!(llms.contains(expected), "llms.txt missing {expected}");
        assert!(routes.contains(expected), "router missing {expected}");
    }
}

#[tokio::test]
async fn public_discovery_respects_policy_and_does_not_create_sidecar() {
    let dir = temp_data_dir("discovery");
    let (addr, handle) = spawn_app(dir.clone()).await;
    let client = reqwest::Client::new();

    // Default posture: public_agents=true, ai_training=false, delegated_agents=false.
    let robots = client
        .get(format!("http://{addr}/robots.txt"))
        .send()
        .await
        .expect("robots");
    assert_eq!(robots.status(), 200);
    assert_eq!(
        robots
            .headers()
            .get("content-signal")
            .and_then(|v| v.to_str().ok()),
        Some("ai-train=no, search=yes, ai-input=yes")
    );
    let robots_text = robots.text().await.expect("robots text");
    assert!(robots_text.contains("Allow: /api/public/"));
    assert!(robots_text.contains("Disallow: /admin/"));
    assert!(robots_text.contains("User-agent: GPTBot"));
    assert!(robots_text.contains("User-agent: ClaudeBot"));

    let llms = client
        .get(format!("http://{addr}/llms.txt"))
        .send()
        .await
        .expect("llms");
    assert_eq!(llms.status(), 200);
    assert!(llms
        .text()
        .await
        .expect("text")
        .contains("/api/public/openapi.json"));

    let info = client
        .get(format!("http://{addr}/api/public/info"))
        .send()
        .await
        .expect("info");
    assert_eq!(info.status(), 200);
    let info_json: Value = info.json().await.expect("json");
    assert_eq!(info_json["agent_readiness_level"], 3);
    assert_eq!(info_json["policy"]["ai_training"], false);
    assert_eq!(info_json["policy"]["delegated_agents"], false);

    let openapi = client
        .get(format!("http://{addr}/api/public/openapi.json"))
        .send()
        .await
        .expect("openapi");
    assert_eq!(openapi.status(), 200);
    let oai_json: Value = openapi.json().await.expect("json");
    assert_eq!(oai_json["openapi"], "3.1.0");

    // Read-only startup must never create agent-access.json.
    assert!(
        !dir.join("agent-access.json").exists(),
        "read-only requests must not write agent-access.json"
    );

    // Turning ai_training on updates robots.txt Content-Signal and removes training Disallow blocks.
    seed_state(
        &dir,
        AgentPolicy {
            public_agents: true,
            ai_training: true,
            delegated_agents: false,
        },
        None,
    );
    let robots_open = client
        .get(format!("http://{addr}/robots.txt"))
        .send()
        .await
        .expect("robots");
    assert_eq!(
        robots_open
            .headers()
            .get("content-signal")
            .and_then(|v| v.to_str().ok()),
        Some("ai-train=yes, search=yes, ai-input=yes")
    );
    assert!(!robots_open.text().await.expect("text").contains("GPTBot"));

    // Turning public_agents off blocks discovery endpoints with 403 and Disallow: /.
    seed_state(
        &dir,
        AgentPolicy {
            public_agents: false,
            ai_training: false,
            delegated_agents: false,
        },
        None,
    );
    let robots_closed = client
        .get(format!("http://{addr}/robots.txt"))
        .send()
        .await
        .expect("robots");
    assert_eq!(
        robots_closed
            .headers()
            .get("content-signal")
            .and_then(|v| v.to_str().ok()),
        Some("ai-train=no, search=no, ai-input=no")
    );
    assert!(robots_closed
        .text()
        .await
        .expect("text")
        .contains("Disallow: /"));
    for path in ["/llms.txt", "/api/public/info", "/api/public/openapi.json"] {
        let resp = client
            .get(format!("http://{addr}{path}"))
            .send()
            .await
            .expect("get");
        assert_eq!(resp.status(), 403, "{path} must return 403 when disabled");
    }

    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn human_only_gate_blocks_all_agent_bearer_variants() {
    let dir = temp_data_dir("gate");
    let (addr, handle) = spawn_app(dir.clone()).await;
    let client = reqwest::Client::new();

    let headers = [
        "Bearer tc_agent_abc123",
        "Bearer  tc_agent_abc123",
        "bearer\ttc_agent_abc123",
        "BEARER TC_AGENT_abc123",
    ];
    let blocked_paths = [
        "/admin/agent-access",
        "/admin/staff",
        "/auth/me",
        "/me/chats",
        "/setup",
        "/v1/models",
        "/agent/mcp/",
        "//agent/mcp",
        "/agent/%6dcp",
        "/AGENT/MCP",
    ];
    for auth in headers {
        for path in blocked_paths {
            let resp = client
                .get(format!("http://{addr}{path}"))
                .header(header::AUTHORIZATION, auth)
                .send()
                .await
                .expect("request");
            assert_eq!(resp.status(), 403, "{auth} -> {path} must be 403");
            let body: Value = resp.json().await.expect("json");
            assert_eq!(body["code"], "human_only_gate");
        }
    }

    // Mutating methods + duplicate Authorization header must also be blocked.
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let resp = client
            .request(
                method.clone(),
                format!("http://{addr}/admin/agent-access/policy"),
            )
            .header(header::AUTHORIZATION, "Bearer benign_token")
            .header(header::AUTHORIZATION, "Bearer tc_agent_smuggled")
            .send()
            .await
            .expect("dup auth request");
        assert_eq!(resp.status(), 403, "{method} duplicate header must be 403");
        let body: Value = resp.json().await.expect("json");
        assert_eq!(body["code"], "human_only_gate");
    }

    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn mcp_lifecycle_scopes_full_audit_ping_isolation_and_body_cap() {
    let dir = temp_data_dir("mcp");
    let (addr, handle) = spawn_app(dir.clone()).await;
    let client = reqwest::Client::new();
    let mcp_url = format!("http://{addr}/agent/mcp");

    // Default-disabled returns 403.
    let disabled = client
        .post(&mcp_url)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
        .send()
        .await
        .expect("disabled mcp");
    assert_eq!(disabled.status(), 403);

    // Enabled with valid token (scopes: read:health, read:models).
    let token = "tc_agent_valid_test_token_0123456789abcdef";
    seed_state(
        &dir,
        AgentPolicy {
            public_agents: true,
            ai_training: false,
            delegated_agents: true,
        },
        Some(token),
    );

    // Unauthenticated probe returns 401 with WWW-Authenticate.
    let unauth = client
        .post(&mcp_url)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
        .send()
        .await
        .expect("unauth");
    assert_eq!(unauth.status(), 401);
    assert!(unauth.headers().get(header::WWW_AUTHENTICATE).is_some());

    // Invalid token returns 401 + WWW-Authenticate and must not grow disk audit entries.
    let bad = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, "Bearer tc_agent_wrong_token")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
        .send()
        .await
        .expect("bad");
    assert_eq!(bad.status(), 401);
    assert!(bad.headers().get(header::WWW_AUTHENTICATE).is_some());

    // 1. initialize
    let init = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
        .send()
        .await
        .expect("init");
    assert_eq!(init.status(), 200);
    assert!(init.headers().get("x-ratelimit-limit").is_some());

    // 2. notifications/initialized
    let notif = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await
        .expect("notif");
    assert_eq!(notif.status(), 202);

    // 3. tools/list
    let list: Value = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .send()
        .await
        .expect("list")
        .json()
        .await
        .expect("json");
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|t| t["name"].as_str().expect("name"))
        .collect();
    assert!(names.contains(&"towncompute_public_info"));
    assert!(names.contains(&"towncompute_models_summary"));
    assert!(!names.contains(&"towncompute_usage_summary"));

    // 4. allowed tools/call
    let call_ok: Value = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "towncompute_models_summary" }
        }))
        .send()
        .await
        .expect("call ok")
        .json()
        .await
        .expect("json");
    assert_eq!(call_ok["result"]["isError"], false);

    // 5. scope-denied tools/call
    let call_denied: Value = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "towncompute_usage_summary" }
        }))
        .send()
        .await
        .expect("call denied")
        .json()
        .await
        .expect("json");
    assert_eq!(call_denied["error"]["code"], -32003);

    // 6. unknown tool
    let call_unknown: Value = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "does_not_exist" }
        }))
        .send()
        .await
        .expect("call unknown")
        .json()
        .await
        .expect("json");
    assert_eq!(call_unknown["error"]["code"], -32602);

    // 7. missing params.name
    let call_missing = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {}
        }))
        .send()
        .await
        .expect("call missing");
    assert_eq!(call_missing.status(), 400);

    // 8. unknown method
    let unknown_method: Value = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({ "jsonrpc": "2.0", "id": 7, "method": "foo/bar" }))
        .send()
        .await
        .expect("unknown method")
        .json()
        .await
        .expect("json");
    assert_eq!(unknown_method["error"]["code"], -32601);

    // Pings must stay in memory and never evict persisted tool-read audit entries.
    for i in 0..5 {
        let ping = client
            .post(&mcp_url)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({ "jsonrpc": "2.0", "id": 100 + i, "method": "ping" }))
            .send()
            .await
            .expect("ping");
        assert_eq!(ping.status(), 200);
    }

    let persisted: Value =
        serde_json::from_slice(&std::fs::read(dir.join("agent-access.json")).expect("read"))
            .expect("json");
    let audit = persisted["audit"].as_array().expect("audit");
    assert_eq!(
        audit.len(),
        8,
        "all 8 non-ping authenticated calls must be persisted"
    );
    for entry in audit {
        assert_eq!(entry["token_name"], "Test agent");
        assert!(entry["path_or_tool"].as_str().is_some());
    }

    // Body size cap (64 KiB).
    let oversized = vec![b' '; MAX_MCP_BODY_BYTES + 128];
    let too_big = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(oversized)
        .send()
        .await
        .expect("oversized");
    assert_eq!(too_big.status(), 413);

    // Revoking token immediately returns 401.
    let mut updated = persisted;
    updated["tokens"][0]["revoked_at"] = json!(chrono::Utc::now().to_rfc3339());
    std::fs::write(
        dir.join("agent-access.json"),
        serde_json::to_vec_pretty(&updated).expect("json"),
    )
    .expect("write");
    let revoked = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({ "jsonrpc": "2.0", "id": 8, "method": "initialize" }))
        .send()
        .await
        .expect("revoked");
    assert_eq!(revoked.status(), 401);

    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn corrupt_and_metadata_errors_fail_closed_and_quarantine_once() {
    for (name, bad_payload) in [
        ("syntax", r#"{ "schema_version": 1, broken"#.to_string()),
        ("missing_fields", "{}".to_string()),
        (
            "bad_schema_version",
            json!({
                "schema_version": 99,
                "policy": {
                    "public_agents": true,
                    "ai_training": false,
                    "delegated_agents": false
                },
                "tokens": [],
                "audit": []
            })
            .to_string(),
        ),
        (
            "wrong_type",
            json!({
                "schema_version": 1,
                "policy": {
                    "public_agents": "false",
                    "ai_training": false,
                    "delegated_agents": false
                },
                "tokens": [],
                "audit": []
            })
            .to_string(),
        ),
        (
            "unknown_field",
            json!({
                "schema_version": 1,
                "policy": {
                    "public_agents": true,
                    "ai_training": false,
                    "delegated_agents": false,
                    "typo": true
                },
                "tokens": [],
                "audit": []
            })
            .to_string(),
        ),
    ] {
        let dir = temp_data_dir(name);
        std::fs::write(dir.join("agent-access.json"), &bad_payload).expect("write bad");
        let access = AgentAccess::for_data_dir(&dir);

        // Two reads must fail closed and create exactly one quarantine copy.
        let s1 = access.snapshot();
        let s2 = access.snapshot();
        assert!(
            s1.corrupt_state && s2.corrupt_state,
            "{name} must report corrupt"
        );
        assert!(!s1.policy.public_agents && !s1.policy.delegated_agents && !s1.policy.ai_training);

        let backups: Vec<_> = std::fs::read_dir(&dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("agent-access.json.corrupt-")
            })
            .collect();
        assert_eq!(backups.len(), 1, "{name} must quarantine exactly once");
        assert_eq!(
            std::fs::read_to_string(backups[0].path()).expect("read backup"),
            bad_payload
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("agent-access.json")).expect("read orig"),
            bad_payload
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A directory at agent-access.json triggers metadata/read error and must fail CLOSED.
    let dir = temp_data_dir("dir_as_state");
    std::fs::create_dir_all(dir.join("agent-access.json")).expect("mkdir");
    let (addr, handle) = spawn_app(dir.clone()).await;
    let client = reqwest::Client::new();
    let llms = client
        .get(format!("http://{addr}/llms.txt"))
        .send()
        .await
        .expect("llms");
    assert_eq!(llms.status(), 403, "unreadable state must fail closed");
    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn held_file_lock_does_not_block_health_endpoint() {
    let dir = temp_data_dir("lock");
    seed_state(&dir, AgentPolicy::default(), None);
    let lock_path = dir.join("agent-access.json.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .expect("open lock");
    lock_file.lock().expect("hold exclusive lock");

    let (addr, handle) = spawn_app(dir.clone()).await;
    let client = reqwest::Client::new();

    // Start a request that touches agent-access.json (runs in spawn_blocking).
    let blocked_client = client.clone();
    let llms_task = tokio::spawn(async move {
        blocked_client
            .get(format!("http://{addr}/llms.txt"))
            .send()
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // /health must still answer immediately while the sidecar lock is held.
    let start = Instant::now();
    let health = client
        .get(format!("http://{addr}/health"))
        .send()
        .await
        .expect("health");
    assert_eq!(health.status(), 200);
    assert!(
        start.elapsed() < std::time::Duration::from_millis(500),
        "/health was stalled by held agent-access file lock: {:?}",
        start.elapsed()
    );

    // The blocked request times out cleanly and fails closed (403), never failing open.
    let llms = llms_task.await.expect("join").expect("llms resp");
    assert_eq!(llms.status(), 403);

    drop(lock_file);
    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rate_limit_enforces_429_with_retry_after() {
    let dir = temp_data_dir("ratelimit");
    let token = "tc_agent_ratelimit_token_0123456789abcdef";
    let id = Uuid::new_v4();
    let state = json!({
        "schema_version": 1,
        "policy": {
            "public_agents": true,
            "ai_training": false,
            "delegated_agents": true
        },
        "tokens": [{
            "id": id,
            "label": "Tight limit",
            "prefix": "tc_agent_rateli...",
            "token_hash": sha256_hex(token),
            "scopes": ["read:health"],
            "rate_limit_rpm": 2,
            "created_at": chrono::Utc::now().to_rfc3339(),
            "expires_at": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
            "revoked_at": Value::Null,
            "created_by": "Tester"
        }],
        "audit": []
    });
    std::fs::write(
        dir.join("agent-access.json"),
        serde_json::to_vec_pretty(&state).expect("json"),
    )
    .expect("write");

    let (addr, handle) = spawn_app(dir.clone()).await;
    let client = reqwest::Client::new();
    let mcp_url = format!("http://{addr}/agent/mcp");

    for _ in 0..2 {
        let resp = client
            .post(&mcp_url)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
            .send()
            .await
            .expect("ok");
        assert_eq!(resp.status(), 200);
    }
    let limited = client
        .post(&mcp_url)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))
        .send()
        .await
        .expect("limited");
    assert_eq!(limited.status(), 429);
    assert!(limited.headers().get(header::RETRY_AFTER).is_some());

    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn doctor_json_checks_config_sidecar_and_never_leaks_secrets() {
    let bin = env!("CARGO_BIN_EXE_towncompute-service");
    let dir = temp_data_dir("doctor");
    let fake_secret = "SUPER_SECRET_ENC_KEY_XYZ";
    let fake_db_pw = "SUPER_SECRET_DB_PASSWORD_XYZ";

    // Missing DB and key -> exit 1.
    let missing_out = Command::new(bin)
        .args(["doctor", "--json"])
        .env("TOWNCOMPUTE_DATA_DIR", &dir)
        .env_remove("DATABASE_URL")
        .env_remove("TOWNCOMPUTE_KEY_ENC_KEY")
        .env_remove("TOWNCOMPUTE_AGENT_ACCESS_PATH")
        .output()
        .expect("run doctor missing");
    assert_eq!(missing_out.status.code(), Some(1));
    let missing_json: Value = serde_json::from_slice(&missing_out.stdout).expect("json");
    assert_eq!(missing_json["ok"], false);

    // Unreachable DB with secrets set -> exit 1 and zero secret leakage.
    let unreachable_out = Command::new(bin)
        .args(["doctor", "--json"])
        .env("TOWNCOMPUTE_DATA_DIR", &dir)
        .env(
            "DATABASE_URL",
            format!("postgres://user:{fake_db_pw}@127.0.0.1:1/db"),
        )
        .env("TOWNCOMPUTE_KEY_ENC_KEY", fake_secret)
        .env_remove("TOWNCOMPUTE_AGENT_ACCESS_PATH")
        .output()
        .expect("run doctor unreachable");
    assert_eq!(unreachable_out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&unreachable_out.stdout);
    let stderr = String::from_utf8_lossy(&unreachable_out.stderr);
    assert!(!stdout.contains(fake_secret) && !stderr.contains(fake_secret));
    assert!(!stdout.contains(fake_db_pw) && !stderr.contains(fake_db_pw));

    // --skip-db with valid key and healthy sidecar -> exit 0.
    let ok_out = Command::new(bin)
        .args(["doctor", "--json", "--skip-db"])
        .env("TOWNCOMPUTE_DATA_DIR", &dir)
        .env("TOWNCOMPUTE_KEY_ENC_KEY", fake_secret)
        .env_remove("DATABASE_URL")
        .env_remove("TOWNCOMPUTE_AGENT_ACCESS_PATH")
        .output()
        .expect("run doctor ok");
    assert_eq!(ok_out.status.code(), Some(0));
    let ok_json: Value = serde_json::from_slice(&ok_out.stdout).expect("json");
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["agent_access"]["corrupt"], false);

    // Invalid BIND_ADDR with --skip-db -> exit 1.
    let bad_bind = Command::new(bin)
        .args(["doctor", "--json", "--skip-db"])
        .env("TOWNCOMPUTE_DATA_DIR", &dir)
        .env("TOWNCOMPUTE_KEY_ENC_KEY", fake_secret)
        .env("BIND_ADDR", "not-an-addr")
        .env_remove("TOWNCOMPUTE_AGENT_ACCESS_PATH")
        .output()
        .expect("run doctor bad bind");
    assert_eq!(bad_bind.status.code(), Some(1));

    // Corrupt sidecar -> exit 1 and doctor does NOT create a quarantine backup file.
    std::fs::write(dir.join("agent-access.json"), "{corrupt").expect("write");
    let bad_out = Command::new(bin)
        .args(["doctor", "--json", "--skip-db"])
        .env("TOWNCOMPUTE_DATA_DIR", &dir)
        .env("TOWNCOMPUTE_KEY_ENC_KEY", fake_secret)
        .env_remove("DATABASE_URL")
        .env_remove("TOWNCOMPUTE_AGENT_ACCESS_PATH")
        .output()
        .expect("run doctor corrupt");
    assert_eq!(bad_out.status.code(), Some(1));
    let bad_json: Value = serde_json::from_slice(&bad_out.stdout).expect("json");
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["agent_access"]["corrupt"], true);
    let backups: Vec<_> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .collect();
    assert!(backups.is_empty(), "doctor must be non-mutating");

    // Directory at sidecar path -> exit 1.
    let dir2 = temp_data_dir("doctor_dir");
    std::fs::create_dir_all(dir2.join("agent-access.json")).expect("mkdir");
    let dir_out = Command::new(bin)
        .args(["doctor", "--json", "--skip-db"])
        .env("TOWNCOMPUTE_DATA_DIR", &dir2)
        .env("TOWNCOMPUTE_KEY_ENC_KEY", fake_secret)
        .env_remove("DATABASE_URL")
        .env_remove("TOWNCOMPUTE_AGENT_ACCESS_PATH")
        .output()
        .expect("run doctor dir");
    assert_eq!(dir_out.status.code(), Some(1));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[tokio::test]
async fn fifty_loop_ephemeral_http_socket_smoke() {
    let dir = temp_data_dir("socket50");
    let client = reqwest::Client::new();
    for i in 0..50 {
        let (addr, handle) = spawn_app(dir.clone()).await;
        let resp = client
            .get(format!("http://{addr}/health"))
            .send()
            .await
            .unwrap_or_else(|e| panic!("loop {i} failed: {e}"));
        assert_eq!(resp.status(), 200);
        handle.abort();
        let _ = handle.await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}
