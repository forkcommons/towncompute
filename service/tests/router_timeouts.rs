//! The router must cut an AI answer only when it stalls, never after a fixed
//! total time. A long answer that keeps streaming (the Dec 8 granite chats,
//! cut at exactly 120 s) arrives whole; an engine that sends nothing is still
//! stopped at the idle limit.
//!
//!   cargo test --test router_timeouts -- --include-ignored

mod common;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use futures_util::stream;
use serde_json::json;
use tokio::net::TcpListener;

/// The idle limit the router uses; the silent-engine test must outlast it.
const IDLE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy)]
enum Mode {
    /// Send `words` SSE chunks, one every `gap`, then end the stream.
    Stream { words: usize, gap: Duration },
    /// Send the response headers, then never a byte of body.
    Silent,
}

#[derive(Clone)]
struct Engine {
    addr: SocketAddr,
}

impl Engine {
    fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }
}

async fn start_engine(mode: Mode) -> Engine {
    let state = Arc::new(Mutex::new(mode));
    let app = Router::new()
        .route("/v1/chat/completions", post(handle))
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind engine");
    let addr = listener.local_addr().expect("engine addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve engine");
    });
    Engine { addr }
}

async fn handle(State(mode): State<Arc<Mutex<Mode>>>) -> Response {
    let mode = *mode.lock().expect("engine mode");
    let body = match mode {
        Mode::Silent => Body::from_stream(stream::pending::<Result<Bytes, Infallible>>()),
        Mode::Stream { words, gap } => {
            let chunks = stream::unfold(0usize, move |index| async move {
                if index >= words {
                    return None;
                }
                tokio::time::sleep(gap).await;
                let event = json!({
                    "id": "chatcmpl-fake",
                    "object": "chat.completion.chunk",
                    "model": "slow",
                    "choices": [{ "index": 0, "delta": { "content": format!("word-{index} ") } }],
                });
                let payload = format!("data: {event}\n\n");
                Some((Ok::<Bytes, Infallible>(Bytes::from(payload)), index + 1))
            });
            Body::from_stream(chunks)
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
        .body(body)
        .expect("engine response")
}

/// Point the organization's local engine at this fake.
async fn point_lucid_at(pool: &sqlx::PgPool, url: &str) {
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(url)
        .execute(pool)
        .await
        .expect("point the local engine at the fake");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_long_streamed_answer_is_not_cut() {
    dotenvy::dotenv().ok();
    // 70 words, one every 2 s: 140 s in all, past the old 120 s total limit.
    let engine = start_engine(Mode::Stream {
        words: 70,
        gap: Duration::from_secs(2),
    })
    .await;
    let (pool, _db_url) = common::fresh_database(&common::env_var("TEST_DATABASE_URL")).await;
    point_lucid_at(&pool, &engine.url()).await;
    let app = common::state(&pool, &engine.url());

    let started_at = Instant::now();
    let started = towncompute_service::router::chat_stream(
        &app,
        json!({
            "model": "slow",
            "stream": true,
            "messages": [{ "role": "user", "content": "a long answer please" }],
        }),
        true,
    )
    .await
    .expect("the stream starts");

    let mut response = started.response;
    let mut text = String::new();
    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(200), response.chunk())
            .await
            .expect("every chunk arrives")
            .expect("the stream does not fail");
        match chunk {
            Some(bytes) => text.push_str(&String::from_utf8_lossy(&bytes)),
            None => break,
        }
    }

    assert!(
        text.contains("word-69 "),
        "the whole answer arrived, got {} bytes: {text:?}",
        text.len()
    );
    assert!(
        started_at.elapsed() >= Duration::from_secs(139),
        "the answer really ran past the old 120 s total: {:?}",
        started_at.elapsed()
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_silent_engine_fails_at_the_idle_limit() {
    dotenvy::dotenv().ok();
    let engine = start_engine(Mode::Silent).await;
    let (pool, _db_url) = common::fresh_database(&common::env_var("TEST_DATABASE_URL")).await;
    point_lucid_at(&pool, &engine.url()).await;
    let app = common::state(&pool, &engine.url());

    let started_at = Instant::now();
    let result = towncompute_service::router::chat(
        &app,
        json!({
            "model": "slow",
            "messages": [{ "role": "user", "content": "hello" }],
        }),
        true,
    )
    .await;

    assert!(result.is_err(), "an engine that sends nothing is an error");
    let elapsed = started_at.elapsed();
    assert!(
        elapsed >= IDLE - Duration::from_secs(5),
        "it waited for the idle limit, not a shorter total: {elapsed:?}"
    );
}
