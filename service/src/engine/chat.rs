//! Pick a computer for each question, and guard the answer on its way back.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use futures_util::StreamExt;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::time::{timeout, Instant};

use super::link::{self, Offer, Pick, Place, Report};
use super::models::{self, Model};
use super::receipt;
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
/// Tokens in one answer: without a wish, and at most.
const DEFAULT_ANSWER: u64 = 4096;
const MOST_ANSWER: u64 = 16384;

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

/// A place at a model, held until the end of an answer.
trait Held: Send + 'static {
    /// A piece of the answer arrived.
    fn sign_of_life(&self) {}
}

/// A helper looks after its own model programs.
impl Held for Place {}

impl Held for Seat {
    fn sign_of_life(&self) {
        Seat::sign_of_life(self);
    }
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
    if has_link(object.get("messages")) {
        return Err(bad("send a picture with the question, not as a link"));
    }
    // llama.cpp must not reuse text between people, also not on request.
    object.insert("cache_prompt".into(), json!(false));
    object.remove("id_slot");
    // As with LUCID: the model answers without thinking first. Thinking costs
    // time and can use up a short answer before its first word.
    object.insert(
        "chat_template_kwargs".into(),
        json!({"enable_thinking": false}),
    );
    // As with LUCID: an answer has a length limit.
    let new = object.remove("max_completion_tokens");
    let old = object.remove("max_tokens");
    let most = new.and_then(|most| most.as_u64());
    let most = most.or_else(|| old.and_then(|most| most.as_u64()));
    let most = most.unwrap_or(DEFAULT_ANSWER).clamp(1, MOST_ANSWER);
    object.insert("max_tokens".into(), json!(most));
    Ok(Question {
        model,
        streaming,
        body: json.to_string().into(),
    })
}

/// llama.cpp would fetch a link itself, also from inside the building's
/// network. So a picture must be in the question (`data:`).
fn has_link(messages: Option<&Value>) -> bool {
    let list = |value: Option<&Value>| value.and_then(Value::as_array).cloned();
    list(messages)
        .into_iter()
        .flatten()
        .filter_map(|message| list(message.get("content")))
        .flatten()
        .filter_map(|part| part.as_object().cloned())
        .flatten()
        .filter(|(key, value)| key.ends_with("_url") && !value.is_null())
        .any(|(_, value)| {
            let url = value.get("url").unwrap_or(&value).as_str();
            !url.is_some_and(|url| url.starts_with("data:"))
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
    let found = models::find(&engine, &question.model).await;
    // "Broken" and not "nobody has it": so the service tries a backup provider.
    let unreadable = found.as_ref().is_some_and(|model| model.unreadable);
    let here = found.filter(|model| model.fits);
    // As with LUCID: "stop" also stops this computer's own answers. A helper
    // may still answer.
    let paused = here.is_some() && engine.saved.get().manual_pause;
    let here = here.filter(|_| !paused);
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
                        Err(Failure::Slow) => {
                            engine.helpers.rest(&id, Duration::from_secs(30));
                            slow = true;
                        }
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
            if paused && tried.is_empty() {
                return problem(StatusCode::SERVICE_UNAVAILABLE, "this computer is paused");
            }
            let nobody_has_it = here.is_none() && tried.is_empty() && !unreadable;
            return if nobody_has_it {
                // "503" as with LUCID: the service then tries a backup provider.
                problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "no computer has this AI model",
                )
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
    // The service saves this one, and staff see it under "Activity".
    let label = helper.map(|id| format!("helper {}", link::short(id)));
    if let Some(label) = label.and_then(|label| HeaderValue::from_str(&label).ok()) {
        headers.insert("x-lucid-trust-label", label);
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
    guard(answer, question, seat, limit, edge, None).await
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
    let mut facts = Facts::new(question.body.len(), &question.model);
    facts.signer = Some((place.cert.clone(), question.body.clone()));
    guard(
        answer.map(Body::new),
        question,
        place,
        limit,
        true,
        Some(facts),
    )
    .await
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
/// `facts` checks what a helper claims about its answer.
async fn guard<P: Held>(
    answer: axum::http::Response<Body>,
    question: &Question,
    place: P,
    limit: Duration,
    edge: bool,
    mut facts: Option<Facts>,
) -> Result<Response, Failure> {
    let status = answer.status();
    if status.is_server_error() {
        return Err(Failure::Broken(format!("status {status}")));
    }
    let signature = answer.headers().get(receipt::HEADER);
    let signature = signature.and_then(|s| s.to_str().ok()).map(str::to_string);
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
        // Its own task, so that the time limits also run while the person's side
        // does not read. If nobody listens any more, the place is free at once.
        let (tell, hear) = tokio::sync::mpsc::channel::<Bytes>(8);
        let complete = Arc::new(AtomicBool::new(false));
        let is_complete = complete.clone();
        tokio::spawn(async move {
            let mut tail = Tail::default();
            let mut size = 0;
            let mut next = Some(first);
            let end = Instant::now() + WHOLE;
            let why = loop {
                let piece = match next.take() {
                    Some(piece) => piece,
                    None => {
                        let read = tokio::time::timeout_at(soon(end), pieces.next());
                        let read = tokio::select! {
                            read = read => read,
                            () = tell.closed() => return,
                        };
                        match read {
                            Ok(Some(Ok(piece))) => piece,
                            Ok(None) if tail.complete() => {
                                let last = facts.as_mut().map(Facts::rest).unwrap_or_default();
                                let sent = last.is_empty()
                                    || tokio::time::timeout_at(soon(end), tell.send(last))
                                        .await
                                        .is_ok_and(|sent| sent.is_ok());
                                if sent {
                                    complete.store(true, Ordering::SeqCst);
                                }
                                return;
                            }
                            Ok(None) => break "it ended without the end mark".to_string(),
                            Ok(Some(Err(error))) => break error.to_string(),
                            Err(_) => break "no next word in time".to_string(),
                        }
                    }
                };
                place.sign_of_life();
                size += piece.len();
                if size > MAX_ANSWER {
                    break "it was too long".to_string();
                }
                if Instant::now() >= end {
                    break "it took too long".to_string();
                }
                tail.add(&piece);
                let piece = match &mut facts {
                    Some(facts) => facts.stream(&piece),
                    None => piece,
                };
                if !piece.is_empty() {
                    match tokio::time::timeout_at(soon(end), tell.send(piece)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(_)) => return, // The person left.
                        Err(_) => break "nobody read it".to_string(),
                    }
                }
            };
            tracing::warn!("an answer was cut off: {why}");
        });
        let all = futures_util::stream::unfold(Some(hear), move |hear| {
            let complete = is_complete.clone();
            async move {
                let mut hear = hear?;
                match hear.recv().await {
                    Some(piece) => Some((Ok(piece), Some(hear))),
                    None if complete.load(Ordering::SeqCst) => None,
                    None if edge => Some((Ok(Bytes::from_static(CUT_OFF.as_bytes())), None)),
                    None => Some((Err(std::io::Error::other("cut off")), None)),
                }
            }
        });
        out.body(Body::from_stream(all))
    } else {
        let read = http_body_util::Limited::new(body, MAX_ANSWER).collect();
        let whole = timeout(limit, read)
            .await
            .map_err(|_| late(question))?
            .map_err(|error| Failure::Broken(error.to_string()))?
            .to_bytes();
        place.sign_of_life();
        drop(place);
        let whole = match &mut facts {
            Some(facts) => {
                if status.is_success() {
                    // As with LUCID: without a good receipt it is no answer.
                    let commitment = facts.receipt(&whole, signature.as_deref());
                    let Some(commitment) = commitment else {
                        return Err(Failure::Broken("no good receipt".into()));
                    };
                    out = out.header("x-lucid-receipt-verified", "true");
                    out = out.header("x-phase-receipt", STANDARD.encode(commitment));
                }
                facts.whole(whole)
            }
            None => whole,
        };
        // llama.cpp says "400" for a question that is too long. LUCID says
        // "500", and the service then tries a backup provider.
        if edge && status == StatusCode::BAD_REQUEST && too_long(&whole) {
            out = out.status(StatusCode::INTERNAL_SERVER_ERROR);
        }
        out.body(Body::from(whole))
    };
    built.map_err(|error| Failure::Broken(error.to_string()))
}

fn too_long(body: &[u8]) -> bool {
    let json: Value = serde_json::from_slice(body).unwrap_or_default();
    json["error"]["type"] == "exceed_context_size_error"
}

/// The end of the wait for the next step of a stream.
fn soon(end: Instant) -> Instant {
    (Instant::now() + NEXT_WORD).min(end)
}

/// Starts with an empty line, because half a line may be there already.
const CUT_OFF: &str = "\n\ndata: {\"error\":{\"message\":\"the computer stopped in the middle of \
the answer\",\"type\":\"server_error\",\"code\":502}}\n\n";

/// What a helper says about its own answer is not proof. It must not claim a
/// checked receipt, and what can cost credits must be possible: the model is
/// the one that was asked, and a token is at least one byte of text.
struct Facts {
    asked: usize,
    model: String,
    /// Bytes of text in the answer so far.
    answered: usize,
    /// A line that has not ended yet.
    line: Vec<u8>,
    /// The helper's key and the question it was sent.
    signer: Option<(Arc<Vec<u8>>, Bytes)>,
    /// What the helper signed a streamed answer with.
    signature: Option<String>,
    /// Of the answer as the helper sent it.
    hash: Sha256,
}

impl Facts {
    fn new(asked: usize, model: &str) -> Self {
        Self {
            asked,
            model: model.to_string(),
            answered: 0,
            line: Vec::new(),
            signer: None,
            signature: None,
            hash: Sha256::new(),
        }
    }

    /// What was signed, if the helper's signature fits it.
    fn receipt(&self, whole: &[u8], signature: Option<&str>) -> Option<[u8; 32]> {
        self.check_receipt(&Sha256::new_with_prefix(whole), signature)
    }

    fn check_receipt(&self, hash: &Sha256, signature: Option<&str>) -> Option<[u8; 32]> {
        let ((cert, question), signature) = (self.signer.as_ref()?, signature?);
        let commitment = receipt::commitment(question, hash);
        receipt::verify(cert, &commitment, signature).then_some(commitment)
    }

    /// Goes before the end mark of a streamed answer: everything up to here
    /// must be what was signed.
    fn verdict(&self) -> String {
        let chunk = match self.check_receipt(&self.hash, self.signature.as_deref()) {
            Some(_) => json!({"choices": [], "x_lucid_receipt_verified": "true"}),
            None => json!({
                "error": {"message": "the receipt of the answer is wrong or missing",
                    "type": "server_error"},
                "x_lucid_receipt_verified": "false",
            }),
        };
        format!("data: {chunk}\n\n")
    }

    fn stream(&mut self, piece: &[u8]) -> Bytes {
        let before = self.line.len();
        self.line.extend_from_slice(piece);
        let Some(end) = piece.iter().rposition(|byte| *byte == b'\n') else {
            return Bytes::new();
        };
        let end = before + end;
        let later = self.line.split_off(end + 1);
        let lines = std::mem::replace(&mut self.line, later);
        let mut out = Vec::with_capacity(lines.len());
        for line in lines.split_inclusive(|byte| *byte == b'\n') {
            out.extend(self.one(line));
        }
        out.into()
    }

    /// The end of a complete answer may have no line end.
    fn rest(&mut self) -> Bytes {
        let line = std::mem::take(&mut self.line);
        self.one(&line).into()
    }

    /// Reads a line exactly as the service does (`router.rs`): what is not
    /// JSON here is not JSON there.
    fn one(&mut self, line: &[u8]) -> Vec<u8> {
        let text = String::from_utf8_lossy(line);
        if let Some(signature) = text.strip_prefix(receipt::LINE) {
            self.signature = Some(signature.trim().to_string());
            return Vec::new();
        }
        // The same end mark that `Tail` looks for.
        if self.signer.is_some() && line.trim_ascii_end().ends_with(b"data: [DONE]") {
            let mut out = self.verdict().into_bytes();
            out.extend_from_slice(line);
            self.hash.update(line);
            return out;
        }
        self.hash.update(line);
        let json = text
            .trim()
            .strip_prefix("data:")
            .and_then(|json| serde_json::from_str(json.trim()).ok());
        match json {
            Some(json) => format!("data: {}\n", self.check(json)).into_bytes(),
            None => line.to_vec(),
        }
    }

    fn whole(&mut self, body: Bytes) -> Bytes {
        match serde_json::from_slice(&body) {
            Ok(json) => self.check(json).to_string().into(),
            Err(_) => body,
        }
    }

    fn check(&mut self, mut json: Value) -> Value {
        let Some(object) = json.as_object_mut() else {
            return json;
        };
        object.retain(|name, _| !name.starts_with("x_lucid"));
        if let Some(model) = object.get_mut("model") {
            if !model
                .as_str()
                .is_some_and(|model| models::same(model, &self.model))
            {
                *model = json!(self.model);
            }
        }
        self.answered += text_bytes(object.get("choices"));
        if let Some(usage) = object.get_mut("usage").and_then(Value::as_object_mut) {
            // The chat template and the model's own marks add some.
            let most = [
                ("prompt_tokens", self.asked + 4096),
                ("completion_tokens", self.answered + 256),
            ];
            for (name, most) in most {
                if let Some(count) = usage.get_mut(name) {
                    *count = json!(count.as_u64().unwrap_or(0).min(most as u64));
                }
            }
        }
        json
    }
}

/// The text a person or a program gets from these `choices`.
fn text_bytes(choices: Option<&Value>) -> usize {
    let long = |value: &Value| value.as_str().map_or(0, str::len);
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let parts = choices.map(list).unwrap_or_default();
    parts
        .iter()
        .flat_map(|choice| [&choice["delta"], &choice["message"]])
        .map(|part| {
            let calls = list(&part["tool_calls"]);
            let calls = calls.iter().map(|call| &call["function"]);
            let calls: usize = calls
                .map(|f| long(&f["name"]) + long(&f["arguments"]))
                .sum();
            long(&part["content"]) + long(&part["reasoning_content"]) + calls
        })
        .sum()
}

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
        Ok(answer) => signed(engine, body, question.streaming, answer).await,
        Err(Failure::Busy) => busy(),
        Err(Failure::Slow) => problem(StatusCode::GATEWAY_TIMEOUT, "the answer took too long"),
        Err(Failure::Broken(why)) => {
            tracing::warn!(model = %question.model, "no answer for the hub: {why}");
            problem(StatusCode::BAD_GATEWAY, "the AI model did not answer")
        }
    }
}

/// The answer for the hub, with this computer's signature.
async fn signed(
    engine: Arc<Engine>,
    question: Bytes,
    streaming: bool,
    answer: Response,
) -> Response {
    if !answer.status().is_success() {
        return answer;
    }
    let (mut parts, body) = answer.into_parts();
    if !streaming {
        // Already whole in memory, and no longer than `MAX_ANSWER`.
        let Ok(whole) = body.collect().await.map(|all| all.to_bytes()) else {
            return problem(StatusCode::BAD_GATEWAY, "the AI model did not answer");
        };
        let commitment = receipt::commitment(&question, &Sha256::new_with_prefix(&whole));
        let signature = engine.identity.sign(&commitment);
        if let Some(value) = signature.and_then(|s| HeaderValue::from_str(&s).ok()) {
            parts.headers.insert(receipt::HEADER, value);
        }
        return Response::from_parts(parts, Body::from(whole));
    }
    let signer = Signer {
        engine,
        question,
        hash: Sha256::new(),
        line: Vec::new(),
    };
    let pieces = futures_util::stream::unfold(
        Some((body.into_data_stream(), signer)),
        |state| async move {
            let (mut pieces, mut signer) = state?;
            match pieces.next().await {
                Some(Ok(piece)) => {
                    let out = signer.pass(&piece);
                    Some((Ok(out), Some((pieces, signer))))
                }
                Some(Err(error)) => Some((Err(error), None)),
                None => Some((Ok(signer.rest()), None)),
            }
        },
    );
    Response::from_parts(parts, Body::from_stream(pieces))
}

/// Passes whole lines of a stream on, and signs before the end mark.
struct Signer {
    engine: Arc<Engine>,
    question: Bytes,
    hash: Sha256,
    line: Vec<u8>,
}

impl Signer {
    fn pass(&mut self, piece: &[u8]) -> Bytes {
        self.line.extend_from_slice(piece);
        let Some(end) = self.line.iter().rposition(|byte| *byte == b'\n') else {
            return Bytes::new();
        };
        let later = self.line.split_off(end + 1);
        let lines = std::mem::replace(&mut self.line, later);
        let mut out = Vec::with_capacity(lines.len());
        for line in lines.split_inclusive(|byte| *byte == b'\n') {
            self.one(line, &mut out);
        }
        out.into()
    }

    fn rest(&mut self) -> Bytes {
        let line = std::mem::take(&mut self.line);
        let mut out = Vec::new();
        self.one(&line, &mut out);
        out.into()
    }

    fn one(&mut self, line: &[u8], out: &mut Vec<u8>) {
        if line.trim_ascii_end() == b"data: [DONE]" {
            let commitment = receipt::commitment(&self.question, &self.hash);
            if let Some(signature) = self.engine.identity.sign(&commitment) {
                out.extend_from_slice(receipt::LINE.as_bytes());
                out.extend_from_slice(signature.as_bytes());
                out.push(b'\n');
            }
        }
        self.hash.update(line);
        out.extend_from_slice(line);
    }
}

#[cfg(test)]
mod receipt_tests {
    use super::*;
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

    #[test]
    fn a_streamed_receipt_must_cover_everything_before_the_end_mark() {
        let made = rcgen::generate_simple_self_signed(vec!["helper".into()]).unwrap();
        let key = PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
        let key = PrivateKeyDer::Pkcs8(key);
        let question = Bytes::from_static(b"{}");
        let first = "data: {\"choices\":[]}\n\n";
        let commitment = receipt::commitment(&question, &Sha256::new_with_prefix(first));
        let signature = receipt::sign(&key, &commitment).unwrap();
        let signed = format!("{first}{}{signature}\n", receipt::LINE);
        let read = |stream: String| {
            let mut facts = Facts::new(2, "m");
            facts.signer = Some((Arc::new(made.cert.der().to_vec()), question.clone()));
            String::from_utf8(facts.stream(stream.as_bytes()).to_vec()).unwrap()
        };
        let good = read(format!("{signed}data: [DONE]\n"));
        assert!(
            good.contains(r#""x_lucid_receipt_verified":"true""#),
            "{good}"
        );
        assert!(!good.contains("error"), "{good}");
        // Words after the signature, and no signature at all.
        for bad in [
            format!("{signed}{first}data: [DONE]\n"),
            format!("{first}data: [DONE]\n"),
        ] {
            let out = read(bad);
            assert!(
                out.contains(r#""x_lucid_receipt_verified":"false""#),
                "{out}"
            );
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
    fn a_helper_cannot_invent_a_receipt_or_token_numbers() {
        let mut facts = Facts::new(100, "small");
        let line = "data: {\"x_\\u006cucid_receipt_verified\":\"true\",\"id\":\"a\",\
                    \"usage\":{\"prompt_tokens\":-5,\"completion_tokens\":99999999999}}\n\n";
        let (one, two) = line.split_at(30);
        assert!(facts.stream(one.as_bytes()).is_empty());
        let out = facts.stream(two.as_bytes());
        let text = std::str::from_utf8(&out).unwrap();
        let json: Value = serde_json::from_str(text.trim().strip_prefix("data:").unwrap()).unwrap();
        assert_eq!(
            json,
            json!({"id": "a", "usage": {"prompt_tokens": 0, "completion_tokens": 256}})
        );
        assert_eq!(facts.stream(b"data: [DONE]"), "");
        assert_eq!(facts.rest(), "data: [DONE]");
        for line in [
            &b"data: {\"x_lucid_trust_label\":\"y\",\"a\":\"\xff\"}\n"[..],
            "data:\u{a0}{\"x_lucid_trust_label\":\"y\"}\n".as_bytes(),
        ] {
            let out = facts.stream(line);
            assert!(!String::from_utf8_lossy(&out).contains("x_lucid"));
        }
        // Another model has another price, and hidden bytes are not an answer.
        let line = format!(
            "data: {}\n",
            json!({"model": "big", "pad": "x".repeat(9000), "usage": {"completion_tokens": 9000},
                "choices": [{"delta": {"content": "hello"}}]})
        );
        facts.stream(b": a long comment that nobody sees\n");
        let out = String::from_utf8(facts.stream(line.as_bytes()).to_vec()).unwrap();
        let json: Value = serde_json::from_str(out.trim().strip_prefix("data:").unwrap()).unwrap();
        assert_eq!(json["model"], "small");
        assert_eq!(json["usage"]["completion_tokens"], 256 + 5);
        let body = Bytes::from_static(br#"{"x_lucid_trust_label":"y","b":1}"#);
        assert_eq!(facts.whole(body), r#"{"b":1}"#);
    }

    #[test]
    fn a_picture_link_is_refused() {
        let ask = |url: &str| {
            let part = json!({"type": "image_url", "image_url": {"url": url}});
            let body = json!({"model": "m", "messages": [{"role": "user", "content": [part]}]});
            read_question(body.to_string().as_bytes()).is_ok()
        };
        assert!(ask("data:image/png;base64,AAAA"));
        assert!(!ask("http://192.168.0.1/"));
        assert!(!ask("file:///etc/passwd"));
        let empty = br#"{"model":"m","messages":[{"content":[{"text":"a","image_url":null}]}]}"#;
        assert!(read_question(empty).is_ok());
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
