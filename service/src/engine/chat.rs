//! Pick a computer for each question, and guard the answer on its way back.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::time::{timeout, Instant};

use super::link::{Offer, Pick, Place, Report};
use super::models::{self, Model};
use super::runner::{Admit, Seat};
use super::Engine;

/// The service waits and asks again after "busy", for up to 90 seconds.
const WAIT_FOR_PLACE: Duration = Duration::from_secs(20);
const MAX_WAITING: usize = 64;
/// From a loaded model to its first word.
const FIRST_WORD: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 110 });
/// For loading a model, when the answer comes in one piece.
const LOAD: Duration = Duration::from_secs(90);
/// Between two pieces of an answer.
const NEXT_WORD: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });
/// An answer sent in one piece, or loading a model at a helper.
const WHOLE: Duration = Duration::from_secs(15 * 60);
pub const MAX_QUESTION: usize = 32 * 1024 * 1024;
const MAX_ANSWER: usize = 32 * 1024 * 1024;

static WAITING: AtomicUsize = AtomicUsize::new(0);

pub fn waiting() -> usize {
    WAITING.load(Ordering::SeqCst)
}

/// Why a computer gave no answer. Nothing was sent to the person yet.
enum Failure {
    /// It is full now. Ask it again later.
    Busy,
    /// It broke. Another computer may try.
    Broken(String),
    /// Too slow for one long answer. Another computer would only repeat it.
    Slow,
}

pub fn problem(status: StatusCode, message: &str) -> Response {
    let body = Json(json!({ "error": { "message": message, "code": status.as_u16() } }));
    (status, body).into_response()
}

fn busy() -> Response {
    let mut response = problem(StatusCode::SERVICE_UNAVAILABLE, "all computers are busy");
    let headers = response.headers_mut();
    headers.insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    response
}

struct Question {
    model: String,
    streaming: bool,
    body: Bytes,
}

#[allow(clippy::result_large_err)]
fn read_question(body: &[u8]) -> Result<Question, Response> {
    let bad = |message| problem(StatusCode::BAD_REQUEST, message);
    let mut json: Value =
        serde_json::from_slice(body).map_err(|_| bad("the question is not valid JSON"))?;
    let Some(object) = json.as_object_mut() else {
        return Err(bad("the question is not valid JSON"));
    };
    let model = object.get("model").and_then(Value::as_str).unwrap_or("");
    if model.trim().is_empty() {
        return Err(bad("the question names no AI model"));
    }
    let model = model.trim().to_string();
    let streaming = object.get("stream").and_then(Value::as_bool) == Some(true);
    // llama.cpp must not reuse text between people, also not on request.
    object.insert("cache_prompt".into(), json!(false));
    object.remove("id_slot");
    Ok(Question {
        model,
        streaming,
        body: json.to_string().into(),
    })
}

/// `POST /v1/chat/completions` on this computer.
pub async fn ask(State(engine): State<Arc<Engine>>, headers: HeaderMap, body: Bytes) -> Response {
    let question = match read_question(&body) {
        Ok(question) => question,
        Err(response) => return response,
    };
    // Any value counts. When in doubt, the question stays here.
    let here_only = headers.contains_key(crate::local_only::HEADER);
    let here = models::find(&engine, &question.model)
        .await
        .filter(|model| model.fits);
    let give_up = Instant::now() + WAIT_FOR_PLACE;
    let mut tried_here = here.is_none();
    let mut tried: Vec<String> = Vec::new();
    let mut slow = false;
    let mut in_line: Option<Waiting> = None;
    loop {
        let freed = engine.runner.freed.notified();
        let mut full = false;
        if let Some(model) = here.as_ref().filter(|_| !tried_here) {
            match engine.runner.admit(model) {
                Admit::Busy => full = true,
                Admit::Go(seat) => {
                    in_line = None;
                    match answer_here(seat, &question, true).await {
                        Ok(answer) => return finish(answer, None),
                        Err(Failure::Busy) => full = true,
                        Err(Failure::Slow) => slow = true,
                        Err(Failure::Broken(why)) => {
                            tracing::warn!(model = %question.model, "no answer here: {why}");
                            tried_here = true;
                            continue;
                        }
                    }
                }
            }
        }
        if !here_only && !slow {
            match engine.helpers.pick(&engine, &question.model, &tried) {
                Pick::Nobody => {}
                Pick::Busy => full = true,
                Pick::Go(place) => {
                    in_line = None;
                    let id = place.id.clone();
                    match answer_there(place, &question).await {
                        Ok(answer) => return finish(answer, Some(&id)),
                        Err(Failure::Busy) => {
                            engine.helpers.rest(&id, Duration::from_secs(1));
                            full = true;
                        }
                        Err(Failure::Slow) => slow = true,
                        Err(Failure::Broken(why)) => {
                            tracing::warn!(helper = %id, "no answer from a helper: {why}");
                            tried.push(id);
                            continue;
                        }
                    }
                }
            }
        }
        if slow {
            return problem(StatusCode::GATEWAY_TIMEOUT, "the answer took too long");
        }
        if !full {
            let nobody_has_it = here.is_none() && tried.is_empty();
            return if nobody_has_it {
                problem(StatusCode::NOT_FOUND, "no computer has this AI model")
            } else {
                problem(StatusCode::BAD_GATEWAY, "no computer could answer")
            };
        }
        if Instant::now() >= give_up {
            return busy();
        }
        if in_line.is_none() {
            in_line = Waiting::start();
            if in_line.is_none() {
                return busy();
            }
        }
        let _ = timeout(Duration::from_millis(500), freed).await;
    }
}

/// One question that waits for a place.
struct Waiting;

impl Waiting {
    fn start() -> Option<Self> {
        let before = WAITING.fetch_add(1, Ordering::SeqCst);
        let waiting = Waiting;
        (before < MAX_WAITING).then_some(waiting)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Say which computer answered. No receipt headers: this engine makes no
/// signed receipts, so it must not claim any.
fn finish(mut answer: Response, helper: Option<&str>) -> Response {
    let headers = answer.headers_mut();
    let via = if helper.is_some() { "peer" } else { "local" };
    headers.insert("x-lucid-routed-via", HeaderValue::from_static(via));
    if let Some(id) = helper.and_then(|id| HeaderValue::from_str(id).ok()) {
        headers.insert("x-towncompute-helper", id);
    }
    answer
}

async fn answer_here(mut seat: Seat, question: &Question, edge: bool) -> Result<Response, Failure> {
    // The service hears nothing during a load, and drops a question that is not
    // streamed after 120 silent seconds. Say "busy" first; the load goes on.
    let patience = if question.streaming { WHOLE } else { LOAD };
    timeout(patience, seat.ready())
        .await
        .map_err(|_| Failure::Busy)?
        .map_err(Failure::Broken)?;
    let limit = if question.streaming {
        FIRST_WORD
    } else {
        WHOLE
    };
    let answer = timeout(limit, seat.ask(question.body.clone()))
        .await
        .map_err(|_| late(question))?
        .map_err(Failure::Broken)?;
    let answer: axum::http::Response<Body> =
        axum::http::Response::<reqwest::Body>::from(answer).map(Body::new);
    guard(answer, question, seat, limit, edge).await
}

async fn answer_there(mut place: Place, question: &Question) -> Result<Response, Failure> {
    let request = Request::post("http://helper/chat")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(question.body.clone()))
        .map_err(|error| Failure::Broken(error.to_string()))?;
    let asked = Instant::now();
    // The helper has its own, shorter limits. This one only stops a helper
    // that never says anything; a vanished one is noticed by the link itself.
    let answer = timeout(WHOLE + FIRST_WORD, place.sender.send_request(request))
        .await
        .map_err(|_| Failure::Slow)?
        .map_err(|error| Failure::Broken(error.to_string()))?;
    match answer.status() {
        StatusCode::SERVICE_UNAVAILABLE => return Err(Failure::Busy),
        // Believe "too slow" only after a long time.
        StatusCode::GATEWAY_TIMEOUT if asked.elapsed() > WHOLE / 2 => {
            return Err(Failure::Slow);
        }
        // The offer list was a few seconds old.
        StatusCode::NOT_FOUND => return Err(Failure::Broken("it has no such model".into())),
        // The question itself is wrong. Another computer would say the same.
        StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE => {}
        status if status.is_success() => {}
        status => return Err(Failure::Broken(format!("status {status}"))),
    }
    let limit = if question.streaming {
        FIRST_WORD
    } else {
        WHOLE
    };
    guard(answer.map(Body::new), question, place, limit, true).await
}

fn late(question: &Question) -> Failure {
    if question.streaming {
        Failure::Broken("no first word in time".into())
    } else {
        Failure::Slow
    }
}

/// Pass an answer on. `place` stays taken until the last byte.
///
/// Before the first piece, a failure lets another computer try. After it, the
/// person already sees words, so a failure must be visible: with `edge` it
/// becomes an error line, else the stream breaks and the hub writes that line.
async fn guard<P: Send + 'static>(
    answer: axum::http::Response<Body>,
    question: &Question,
    place: P,
    limit: Duration,
    edge: bool,
) -> Result<Response, Failure> {
    let status = answer.status();
    if status.is_server_error() {
        return Err(Failure::Broken(format!("status {status}")));
    }
    let mut out = Response::builder().status(status);
    if let Some(kind) = answer.headers().get(header::CONTENT_TYPE) {
        out = out.header(header::CONTENT_TYPE, kind);
    }
    let body = answer.into_body();
    let built = if question.streaming && status.is_success() {
        let mut pieces = body.into_data_stream();
        let first = timeout(limit, pieces.next())
            .await
            .map_err(|_| late(question))?
            .ok_or_else(|| Failure::Broken("empty answer".into()))?
            .map_err(|error| Failure::Broken(error.to_string()))?;
        let mut tail = Tail::default();
        tail.add(&first);
        let rest = futures_util::stream::unfold(
            Some((pieces, place, tail, first.len())),
            move |state| async move {
                let (mut pieces, place, mut tail, mut size) = state?;
                let why = match timeout(NEXT_WORD, pieces.next()).await {
                    Ok(Some(Ok(piece))) if size + piece.len() <= MAX_ANSWER => {
                        tail.add(&piece);
                        size += piece.len();
                        return Some((Ok(piece), Some((pieces, place, tail, size))));
                    }
                    Ok(None) if tail.complete() => return None,
                    Ok(None) => "it ended without the end mark".to_string(),
                    Ok(Some(Ok(_))) => "it was too long".to_string(),
                    Ok(Some(Err(error))) => error.to_string(),
                    Err(_) => "no next word in time".to_string(),
                };
                tracing::warn!("an answer was cut off: {why}");
                let last = if edge {
                    Ok(Bytes::from_static(CUT_OFF.as_bytes()))
                } else {
                    Err(std::io::Error::other(why))
                };
                Some((last, None))
            },
        );
        let all = futures_util::stream::once(async move { Ok(first) }).chain(rest);
        out.body(Body::from_stream(all))
    } else {
        let read = http_body_util::Limited::new(body, MAX_ANSWER).collect();
        let whole = timeout(limit, read)
            .await
            .map_err(|_| late(question))?
            .map_err(|error| Failure::Broken(error.to_string()))?
            .to_bytes();
        drop(place);
        out.body(Body::from(whole))
    };
    built.map_err(|error| Failure::Broken(error.to_string()))
}

/// Starts with an empty line, because half a line may be there already.
const CUT_OFF: &str = "\n\ndata: {\"error\":{\"message\":\"the computer stopped in the middle of \
the answer\",\"type\":\"server_error\",\"code\":502}}\n\n";

/// The last bytes of a stream. A complete answer ends with `data: [DONE]`.
#[derive(Default)]
struct Tail(Vec<u8>);

impl Tail {
    fn add(&mut self, piece: &[u8]) {
        self.0
            .extend_from_slice(&piece[piece.len().saturating_sub(32)..]);
        let extra = self.0.len().saturating_sub(32);
        self.0.drain(..extra);
    }
    fn complete(&self) -> bool {
        self.0.trim_ascii_end().ends_with(b"data: [DONE]")
    }
}

// --- What a helper answers over the link -------------------------------------

/// The hub can ask for these two things and nothing else.
pub fn link_router(engine: Arc<Engine>) -> Router {
    Router::new()
        .route("/report", get(link_report))
        .route("/chat", post(link_chat))
        .layer(DefaultBodyLimit::max(MAX_QUESTION))
        .with_state(engine)
}

async fn offered(engine: &Arc<Engine>) -> Vec<Model> {
    let offered = engine.saved.get().offered;
    models::here(engine)
        .await
        .into_iter()
        .filter(|model| model.fits && offered.iter().any(|name| models::same(name, &model.name)))
        .collect()
}

async fn link_report(State(engine): State<Arc<Engine>>) -> Json<Report> {
    let models = offered(&engine)
        .await
        .into_iter()
        .map(|model| Offer {
            slots: model.slots(),
            name: model.name,
            size: model.size,
        })
        .collect();
    let paused = engine.policy.paused(&engine.saved.get());
    Json(Report {
        paused: paused.map(str::to_string),
        models,
    })
}

async fn link_chat(State(engine): State<Arc<Engine>>, body: Bytes) -> Response {
    let question = match read_question(&body) {
        Ok(question) => question,
        Err(response) => return response,
    };
    if engine.policy.paused(&engine.saved.get()).is_some() {
        return busy();
    }
    let model = offered(&engine)
        .await
        .into_iter()
        .find(|model| models::same(&model.name, &question.model));
    let Some(model) = model else {
        return problem(StatusCode::NOT_FOUND, "this AI model is not offered");
    };
    let seat = match engine.runner.admit(&model) {
        Admit::Go(seat) => seat,
        Admit::Busy => return busy(),
    };
    match answer_here(seat, &question, false).await {
        Ok(answer) => answer,
        Err(Failure::Busy) => busy(),
        Err(Failure::Slow) => problem(StatusCode::GATEWAY_TIMEOUT, "the answer took too long"),
        Err(Failure::Broken(why)) => {
            tracing::warn!(model = %question.model, "no answer for the hub: {why}");
            problem(StatusCode::BAD_GATEWAY, "the AI model did not answer")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_mark_makes_an_answer_complete() {
        let mut tail = Tail::default();
        tail.add(b"data: {\"choices\":[]}\n\n");
        assert!(!tail.complete());
        tail.add(b"data: [DO");
        assert!(!tail.complete());
        tail.add(b"NE]\n\n");
        assert!(tail.complete());
        tail.add(b"data: more");
        assert!(!tail.complete());
    }

    #[test]
    fn a_question_can_never_switch_the_shared_cache_on() {
        let question = read_question(br#"{"model":" m ","cache_prompt":true,"id_slot":3}"#);
        let question = question.expect("valid question");
        let body: Value = serde_json::from_slice(&question.body).unwrap();
        assert_eq!(question.model, "m");
        assert!(!question.streaming);
        assert_eq!(body["cache_prompt"], json!(false));
        assert!(body.get("id_slot").is_none());
        assert!(read_question(b"[]").is_err());
        assert!(read_question(b"{}").is_err());
    }
}
