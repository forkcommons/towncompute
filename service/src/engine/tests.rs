use super::*;

#[test]
fn it_takes_the_start_options_of_lucidd() {
    let line = "--mode worker --worker llama-cpp --identity-path /var/lib/tc/lucid/identity.key \
                --control-token-file /var/lib/tc/lucid/identity.key.control-token \
                --llama-server-binary /opt/llama-server --node-config /var/lib/tc/lucid/node.toml \
                --model-dir /var/lib/tc/models --listen-address /ip4/0.0.0.0/tcp/4005 \
                --no-default-bootstrap --bootstrap-peer /ip4/10.0.0.1/tcp/4002/p2p/abc";
    if cfg!(windows) {
        return; // The paths above are not full paths there.
    }
    let args = || line.split_whitespace().map(str::to_string);
    let options = Options::parse(args(), |name| match name {
        "LUCIDD_PORT" => Some("11440".into()),
        "TOWNCOMPUTE_MODE" => Some("helper".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(options.dir, PathBuf::from("/var/lib/tc/engine"));
    assert_eq!((options.api_port, options.link_port), (11440, 4005));
    assert!(!options.hub);
    assert!(Options::parse(args(), |_| None).unwrap().hub);
    // The control routes never listen on the network.
    let open = |name: &str| (name == "LUCIDD_HOST").then(|| "0.0.0.0".to_string());
    assert!(Options::parse(args(), open).is_err());
    assert!(Options::parse(["--what".to_string(), "x".into()], |_| None).is_err());
}

#[test]
fn the_best_graphics_card_wins() {
    let text = "Available devices:\n  Vulkan0: AMD Radeon(TM) 780M (Graphics) (1024 MiB, 900 MiB free)\n  \
                Vulkan1: NVIDIA RTX (16384 MiB, 16000 MiB free)\n  Vulkan2: llvmpipe (LLVM 19) (64000 MiB, 1 MiB free)\n";
    let hardware = models::Hardware::from_devices(text, 64 << 30);
    assert_eq!(hardware.gpu_name.as_deref(), Some("NVIDIA RTX"));
    assert_eq!(hardware.device.as_deref(), Some("Vulkan1"));
    assert_eq!(hardware.budget().gpu, (16u64 << 30) / 100 * 80);
    // A real computer: the Intel chip may borrow more than the card has.
    let text = "  Vulkan0: NVIDIA GeForce GTX 1660 Ti (6390 MiB, 5882 MiB free)\n  \
                Vulkan1: Intel(R) UHD Graphics 630 (CFL GT2) (11389 MiB, 10250 MiB free)\n";
    let hardware = models::Hardware::from_devices(text, 15 << 30);
    assert_eq!(hardware.device.as_deref(), Some("Vulkan0"));
    assert!(!hardware.shared);
    // Borrowed memory counts one time.
    let text = "  Vulkan0: AMD Radeon 780M Graphics (48898 MiB, 46453 MiB free)\n";
    let hardware = models::Hardware::from_devices(text, 40 << 30);
    let budget = hardware.budget();
    assert_eq!((budget.gpu, budget.ram), ((40u64 << 30) / 100 * 80, 0));
    let none = models::Hardware::from_devices("", 10_000);
    assert_eq!((none.backend.as_str(), none.budget().ram), ("cpu", 5_000));
}

#[test]
fn heat_needs_to_drop_5_degrees_before_helping_again() {
    let saved = state::Saved::default();
    let hot = policy::next(policy::Readings::default(), Some(75.0), false, Some(76.0));
    assert!(policy::reason(&saved, hot).is_some());
    let still = policy::next(hot, Some(75.0), false, Some(72.0));
    assert!(policy::reason(&saved, still).is_some());
    let cool = policy::next(still, Some(75.0), false, Some(69.0));
    assert_eq!(policy::reason(&saved, cool), None);
    let battery = policy::next(cool, Some(75.0), true, None);
    assert!(policy::reason(&saved, battery).is_some());
    // Windows: a laptop without its plug, with it, and two desktop computers.
    assert!(policy::windows_on_battery(0, 1));
    assert!(!policy::windows_on_battery(1, 8));
    assert!(!policy::windows_on_battery(0, 128));
    assert!(!policy::windows_on_battery(255, 255));
}

#[test]
fn the_same_line_is_not_said_again_and_again() {
    let seldom = state::Seldom::default();
    assert_eq!(seldom.now(), Some(0));
    assert_eq!((seldom.now(), seldom.now()), (None, None));
}

#[test]
fn a_helper_searches_only_its_own_small_networks() {
    let hub = state::HubRef {
        id: "x".into(),
        addresses: vec!["192.168.0.7:4010".into()],
    };
    let own = ["192.168.0.9", "192.168.0.10", "8.8.8.8", "100.64.0.1"].map(String::from);
    let places = link::neighbours(&own, &hub);
    assert_eq!(places.len(), 252);
    assert!(places.contains(&"192.168.0.200:4010".to_string()));
    assert!(places.iter().all(|place| place.starts_with("192.168.0.")));
    assert!(!places.contains(&"192.168.0.9:4010".to_string()));
}

#[test]
fn the_hubs_network_is_searched_on_a_computer_with_many_networks() {
    let hub = state::HubRef {
        id: "x".into(),
        addresses: vec!["100.64.0.5:4010".into(), "192.168.0.7:4010".into()],
    };
    let own = [
        "172.17.0.1",
        "172.18.0.1",
        "172.19.0.1",
        "172.20.0.1",
        "172.21.0.1",
        "192.168.0.9",
    ]
    .map(String::from);
    let places = link::neighbours(&own, &hub);
    assert_eq!(places.len(), 6 * 253);
    assert!(places[0].starts_with("192.168.0."));
}

/// Tests with a pretend llama-server. It is a Python script, so these tests
/// need Linux or a Mac. The real program is tested on the test computers.
#[cfg(unix)]
mod together {
    use super::*;
    use serde_json::{json, Value};
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};
    use tokio::net::TcpListener;

    const FAKE: &str = r#"#!/usr/bin/python3
import sys, os, json, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
if '--list-devices' in sys.argv: sys.exit(0)
def arg(n): return sys.argv[sys.argv.index(n) + 1]
name, key = arg('--alias'), 'Bearer ' + os.environ['LLAMA_API_KEY']
assert '--no-cache-prompt' in sys.argv
if name == 'strange': sys.exit("E llama_model_load: error loading model: unknown model architecture: 'x'")
if name == 'picture': sys.exit("E clip_init: missing tensor 'v.x'")
if name == 'unlucky': sys.exit('E llama_model_load: error loading model: unable to allocate buffer')
HANGS = False
class H(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def do_GET(self):
        ok = self.headers['Authorization'] == key
        self.send_response(200 if ok else 401); self.send_header('Content-Length', '0'); self.end_headers()
    def piece(self, s):
        b = s.encode(); self.wfile.write(b'%x\r\n%s\r\n' % (len(b), b)); self.wfile.flush()
    def do_POST(self):
        q = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        text = q['messages'][-1]['content']
        global HANGS
        if text == 'hang all': HANGS = True
        while HANGS: time.sleep(30)
        if text == 'pid': text = str(os.getpid())
        if text == 'asked': text = '%s %s' % (q['max_tokens'], q['chat_template_kwargs']['enable_thinking'])
        if text == 'too long':
            b = json.dumps({'error': {'type': 'exceed_context_size_error'}}).encode()
            self.send_response(400); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b); return
        if text == 'die first ' + name: os._exit(1)
        if text == 'hang first': time.sleep(30)
        if not q.get('stream'):
            b = json.dumps({'text': name + ':' + text}).encode()
            self.send_response(200); self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b); return
        self.send_response(200); self.send_header('Content-Type', 'text/event-stream')
        self.send_header('Transfer-Encoding', 'chunked'); self.end_headers()
        for i in range(10):
            self.piece('data: %s-%d\n\n' % (text, i))
            if text == 'die later' and i == 3: os._exit(1)
            if text == 'hang later' and i == 3: time.sleep(30)
            time.sleep(0.2 if text.startswith('slow') else 0.01)
        self.piece('data: [DONE]\n\n'); self.piece('')
        self.wfile.write(b'0\r\n\r\n')
server = ThreadingHTTPServer(('127.0.0.1', int(arg('--port'))), H)
print('listening on http://127.0.0.1', file=sys.stderr, flush=True)
server.serve_forever()
"#;

    struct Pc {
        engine: Arc<Engine>,
        url: String,
        root: PathBuf,
        link: u16,
    }

    impl Drop for Pc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// One computer with these models: (name, size in percent of its memory).
    async fn pc(hub: bool, models: &[(&str, u64)]) -> Pc {
        let root = std::env::temp_dir().join(format!("tc-engine-{}", uuid::Uuid::new_v4()));
        let folder = root.join("models");
        std::fs::create_dir_all(&folder).unwrap();
        let bin = root.join("llama-server");
        std::fs::write(&bin, FAKE).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut system = sysinfo::System::new();
        system.refresh_memory();
        for (name, percent) in models {
            // An empty file with a size takes no disk space.
            let file = std::fs::File::create(folder.join(format!("{name}.gguf"))).unwrap();
            file.set_len(system.total_memory() / 100 * percent + 1)
                .unwrap();
        }
        let api = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let link = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let link_port = link.local_addr().unwrap().port();
        let engine = start(Options {
            dir: root.join("engine"),
            control_token_file: root.join("lucid/token"),
            llama_server: bin,
            node_config: Some(root.join("node.toml")),
            model_dirs: vec![folder],
            api_host: "127.0.0.1".into(),
            api_port: 0,
            link_port,
            hub,
        })
        .await
        .unwrap();
        let url = format!("http://{}", api.local_addr().unwrap());
        if hub {
            tokio::spawn(link::accept_helpers(engine.clone(), link));
        } else {
            tokio::spawn(link::dial_hub(engine.clone()));
        }
        let routes = api::router(engine.clone());
        tokio::spawn(async move { axum::serve(api, routes).await });
        Pc {
            engine,
            url,
            root,
            link: link_port,
        }
    }

    impl Pc {
        async fn get(&self, path: &str) -> Value {
            let ask = reqwest::Client::new().get(format!("{}/api/lucid{path}", self.url));
            let answer = ask.bearer_auth(&self.engine.token).send().await.unwrap();
            assert!(answer.status().is_success(), "{path}");
            answer.json().await.unwrap()
        }
        async fn post(&self, path: &str, body: Value) -> (u16, Value) {
            let ask = reqwest::Client::new().post(format!("{}{path}", self.url));
            let ask = ask.bearer_auth(&self.engine.token).json(&body);
            let answer = ask.send().await.unwrap();
            (
                answer.status().as_u16(),
                answer.json().await.unwrap_or_default(),
            )
        }
        fn question(&self, model: &str, text: &str, stream: bool) -> reqwest::RequestBuilder {
            let body = json!({"model": model, "stream": stream,
                "messages": [{"role": "user", "content": text}]});
            reqwest::Client::new()
                .post(format!("{}/v1/chat/completions", self.url))
                .json(&body)
        }
        /// (status, which computer, text)
        async fn ask(&self, model: &str, text: &str) -> (u16, String, String) {
            let answer = self.question(model, text, true).send().await.unwrap();
            let via = answer.headers().get("x-lucid-routed-via").cloned();
            let via = via.map_or(String::new(), |v| v.to_str().unwrap().to_string());
            (answer.status().as_u16(), via, answer.text().await.unwrap())
        }
        async fn invitation(&self) -> String {
            let (code, made) = self.post("/api/lucid/invitations", json!({})).await;
            assert_eq!(code, 201);
            let mut parsed = link::Invitation::decode(made["invitation"].as_str().unwrap());
            // The test talks over the loopback, not over the network card.
            if let Some(link::Invitation::Join { addresses, .. }) = &mut parsed {
                *addresses = vec![format!("127.0.0.1:{}", self.link)];
            }
            parsed.unwrap().encode()
        }
        async fn state(&self) -> String {
            let status = self.get("/status").await;
            status["enrollment"]["state"].as_str().unwrap().to_string()
        }
        async fn join(&self, hub: &Pc) {
            let invitation = hub.invitation().await;
            let (code, _) = self
                .post("/api/lucid/enroll", json!({ "invitation": invitation }))
                .await;
            assert_eq!(code, 202);
            until("joined", || async { self.state().await == "connected" }).await;
        }
        async fn offer(&self, name: &str) {
            let body = json!({"model_name": name, "enable": true, "confirm_permission": true});
            assert_eq!(self.post("/api/lucid/provide", body).await.0, 200);
        }
    }

    async fn until<F: std::future::Future<Output = bool>>(what: &str, check: impl Fn() -> F) {
        let start = Instant::now();
        while !check().await {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The line a helper's streamed answer has before its end mark.
    const RECEIPT: &str = "data: {\"choices\":[],\"x_lucid_receipt_verified\":\"true\"}\n\n";

    fn from_helper(text: &str) -> String {
        whole(text).replace("data: [DONE]", &format!("{RECEIPT}data: [DONE]"))
    }

    fn whole(text: &str) -> String {
        let lines: String = (0..10).map(|i| format!("data: {text}-{i}\n\n")).collect();
        lines + "data: [DONE]\n\n"
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_helper_joins_and_answers_and_private_questions_stay_here() {
        let hub = pc(true, &[("small", 1)]).await;
        let helper = pc(false, &[("big", 1)]).await;
        helper.join(&hub).await;
        // Not offered yet, so the hub does not see it.
        assert_eq!(hub.ask("big", "hi").await.0, 503);
        helper.offer("big").await;
        until("offer seen", || async {
            hub.get("/models").await.to_string().contains("big")
        })
        .await;

        let answer = hub.ask("big:latest", "hi").await;
        assert_eq!(answer, (200, "peer".into(), from_helper("hi")));
        assert_eq!(
            hub.ask("small", "yo").await,
            (200, "local".into(), whole("yo"))
        );
        let one = hub
            .question("big", "one piece", false)
            .send()
            .await
            .unwrap();
        assert_eq!(
            one.json::<Value>().await.unwrap(),
            json!({"text": "big:one piece"})
        );

        let private = hub.question("big", "secret", true);
        let private = private.header(crate::local_only::HEADER, "1").send().await;
        assert_eq!(private.unwrap().status().as_u16(), 503);

        // What the service and the scripts read.
        let cluster = hub.get("/cluster").await;
        let id = cluster["enrolled_peers"][0]["peer_id"].as_str().unwrap();
        assert_eq!(id, helper.engine.identity.id);
        assert!(crate::helper_agent::valid_peer_id(id));
        assert_eq!(cluster["enrolled_peers"][0]["models"], json!(["big"]));
        assert_eq!(cluster["connected_peers"][0]["peer_id"], json!(id));

        // A paused helper gets no questions.
        let (code, _) = helper
            .post("/api/lucid/settings", json!({"manual_pause": true}))
            .await;
        assert_eq!(code, 200);
        until("paused", || async {
            hub.engine
                .helpers
                .reports()
                .values()
                .all(|r| r.paused.is_some())
        })
        .await;
        assert_eq!(hub.ask("big", "hi").await.0, 503);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_is_asked_as_lucid_asks_it() {
        let pc = pc(true, &[("m", 1)]).await;
        let ask = |text: &str, more: Value| {
            let mut body = json!({"model": "m", "messages": [{"role": "user", "content": text}]});
            body.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            pc.post("/v1/chat/completions", body)
        };
        // No thinking, and a length limit: without a wish, and at most.
        assert_eq!(ask("asked", json!({})).await.1["text"], "m:4096 False");
        let wish = json!({"max_tokens": 9_000_000});
        assert_eq!(ask("asked", wish).await.1["text"], "m:16384 False");
        let wish = json!({"max_completion_tokens": null, "max_tokens": 7});
        assert_eq!(ask("asked", wish).await.1["text"], "m:7 False");
        let wish = json!({"max_completion_tokens": 7});
        assert_eq!(ask("asked", wish).await.1["text"], "m:7 False");
        // A question that is too long counts as a failure, so the service
        // tries a backup provider.
        assert_eq!(ask("too long", json!({})).await.0, 500);
        // "Stop" also stops this computer's own answers.
        pc.post("/api/lucid/settings", json!({"manual_pause": true}))
            .await;
        assert_eq!(pc.ask("m", "hi").await.0, 503);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_model_that_nobody_uses_frees_its_memory() {
        let pc = pc(true, &[("a", 1), ("b", 1), ("c", 1), ("d", 1)]).await;
        for name in ["a", "b", "c", "d"] {
            assert_eq!(pc.ask(name, "hi").await.0, 200);
        }
        assert_eq!(pc.engine.runner.status().len(), 3);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        pc.engine.runner.unload_idle();
        assert!(pc.engine.runner.status().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_from_a_helper_has_a_checked_receipt() {
        let hub = pc(true, &[]).await;
        let helper = pc(false, &[("big", 1)]).await;
        let invitation = hub.invitation().await;
        helper
            .post("/api/lucid/enroll", json!({ "invitation": invitation }))
            .await;
        helper
            .post(
                "/api/lucid/provide",
                json!({"model_name": "big", "enable": true, "confirm_permission": true}),
            )
            .await;
        until("offered", || async {
            !hub.engine.helpers.reports().is_empty() && hub.ask("big", "hi").await.0 == 200
        })
        .await;

        let whole = hub
            .question("big", "one piece", false)
            .send()
            .await
            .unwrap();
        assert_eq!(whole.headers()["x-lucid-receipt-verified"], "true");
        assert!(whole.headers().contains_key("x-phase-receipt"));

        let (code, via, text) = hub.ask("big", "hi").await;
        assert_eq!((code, via.as_str()), (200, "peer"));
        let verified = r#"data: {"choices":[],"x_lucid_receipt_verified":"true"}"#;
        assert!(text.contains(verified), "{text}");
        assert!(!text.contains("tc-receipt"), "{text}");
        assert!(text.trim_end().ends_with("data: [DONE]"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_good_invitation_lets_a_computer_in_and_only_once() {
        let hub = pc(true, &[]).await;
        let first = pc(false, &[]).await;
        let second = pc(false, &[]).await;
        let invitation = hub.invitation().await;
        let enroll = |text: &str| json!({ "invitation": text });
        first.post("/api/lucid/enroll", enroll(&invitation)).await;
        until("joined", || async { first.state().await == "connected" }).await;

        // Used once: the second computer is refused.
        second.post("/api/lucid/enroll", enroll(&invitation)).await;
        until("refused", || async { second.state().await == "idle" }).await;

        // Expired.
        let (late, _) = link::invite(&hub.engine, -1).unwrap();
        let Some(link::Invitation::Join {
            hub: id, secret, ..
        }) = link::Invitation::decode(&late)
        else {
            panic!("no invitation")
        };
        let addresses = vec![format!("127.0.0.1:{}", hub.link)];
        let make = |hub: String, secret: String| {
            let addresses = addresses.clone();
            link::Invitation::Join {
                hub,
                secret,
                addresses,
            }
            .encode()
        };
        let text = make(id.clone(), secret);
        second.post("/api/lucid/enroll", enroll(&text)).await;
        until("expired", || async { second.state().await == "idle" }).await;

        // The invitation of another hub: this helper must not talk to ours,
        // and must not send the secret.
        let other = pc(true, &[]).await;
        let (good, _) = link::invite(&hub.engine, 60).unwrap();
        let Some(link::Invitation::Join { secret, .. }) = link::Invitation::decode(&good) else {
            panic!("no invitation")
        };
        let text = make(other.engine.identity.id.clone(), secret);
        second.post("/api/lucid/enroll", enroll(&text)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(second.state().await, "pending");
        assert_eq!(
            hub.engine.saved.get().invites.len(),
            1,
            "the secret was used"
        );
        // What the join scripts look for in the raw text.
        let connected = r#""state":"connected""#;
        assert!(!second.get("/status").await.to_string().contains(connected));
        assert!(first.get("/status").await.to_string().contains(connected));

        // A known computer uses its new invitation up.
        first
            .post("/api/lucid/enroll", enroll(&hub.invitation().await))
            .await;
        until("used up", || async {
            first.state().await == "connected" && hub.engine.saved.get().invites.len() == 1
        })
        .await;

        // A refusal by another hub shows, although the old hub still works.
        let (late, _) = link::invite(&other.engine, -1).unwrap();
        let Some(link::Invitation::Join {
            hub: id, secret, ..
        }) = link::Invitation::decode(&late)
        else {
            panic!("no invitation")
        };
        let text = link::Invitation::Join {
            hub: id,
            secret,
            addresses: vec![format!("127.0.0.1:{}", other.link)],
        };
        first
            .post("/api/lucid/enroll", enroll(&text.encode()))
            .await;
        until("linked to the old hub", || async {
            first.engine.join.hub().is_some() && first.state().await != "pending"
        })
        .await;
        assert_eq!(first.state().await, "idle");
        assert!(!first.get("/status").await.to_string().contains(connected));

        // The step back from a helper never adds a computer.
        let (_, back) = second.post("/api/lucid/invitations", json!({})).await;
        let answer = hub.post(
            "/api/lucid/enroll",
            enroll(back["invitation"].as_str().unwrap()),
        );
        assert_eq!(answer.await.0, 400);
        let (_, back) = first.post("/api/lucid/invitations", json!({})).await;
        let answer = hub.post(
            "/api/lucid/enroll",
            enroll(back["invitation"].as_str().unwrap()),
        );
        assert_eq!(answer.await.0, 200);
        let known: Vec<_> = hub.engine.saved.get().helpers.into_keys().collect();
        assert_eq!(known, std::slice::from_ref(&first.engine.identity.id));

        // No secret is kept in readable form.
        let file = std::fs::read_to_string(hub.root.join("engine/state.json")).unwrap();
        assert!(!file.contains(&invitation[20..60]));
        let mode = |name: &str| {
            let path = hub.root.join("engine").join(name);
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(
            (mode("link-key.der"), mode("state.json"), mode("")),
            (0o600, 0o600, 0o700)
        );
    }

    // A Mac has only one loopback address, so it cannot play many strangers.
    #[cfg_attr(not(target_os = "linux"), ignore)]
    #[tokio::test(flavor = "multi_thread")]
    async fn strangers_cannot_stop_helpers_from_joining() {
        let hub = pc(true, &[]).await;
        // Many silent connections from another address, and some noise.
        let mut open = Vec::new();
        for number in 0..200 {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            // From many addresses, and also from the helper's own.
            let from = format!("127.0.0.{}:0", number % 20 + 1);
            socket.bind(from.parse().unwrap()).unwrap();
            let to = format!("127.0.0.1:{}", hub.link).parse().unwrap();
            let mut tcp = socket.connect(to).await.unwrap();
            if number % 2 == 0 {
                use tokio::io::AsyncWriteExt;
                let _ = tcp.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
            }
            open.push(tcp);
        }
        let helper = pc(false, &[]).await;
        helper.join(&hub).await;
        assert_eq!(hub.get("/status").await["peer_count"], json!(1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_computer_that_breaks_is_replaced_or_reported() {
        let hub = pc(true, &[("m", 1)]).await;
        let helper = pc(false, &[("m", 1)]).await;
        helper.join(&hub).await;
        helper.offer("m").await;
        until("offer seen", || async {
            hub.engine
                .helpers
                .reports()
                .values()
                .any(|r| !r.models.is_empty())
        })
        .await;
        // Breaks here before the first word, and also at the helper: an error.
        assert_eq!(hub.ask("m", "die first m").await.0, 502);
        // The next question starts the program again.
        assert_eq!(
            hub.ask("m", "again").await,
            (200, "local".into(), whole("again"))
        );

        // Two at once: one runs here, one at the helper.
        let (a, b) = tokio::join!(hub.ask("m", "slow a"), hub.ask("m", "slow b"));
        // One of the two came from the helper, with its receipt.
        let plain = |text: String| text.replace(RECEIPT, "");
        assert_eq!((plain(a.2), plain(b.2)), (whole("slow a"), whole("slow b")));
        let mut via = [a.1, b.1];
        via.sort();
        assert_eq!(via, ["local", "peer"]);

        // Breaks in the middle: here, and at the helper.
        for text in ["die later", "hang later"] {
            let busy = hub.ask("m", "slow x");
            let other = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                hub.ask("m", text).await
            };
            let (fine, broken) = tokio::join!(busy, other);
            assert_eq!(fine.2, whole("slow x"));
            assert_eq!(broken.1, "peer");
            assert!(broken.2.starts_with(&format!("data: {text}-0\n\n")));
            assert!(broken.2.contains("stopped in the middle"), "{}", broken.2);
            assert!(!broken.2.contains("[DONE]"));
            let here = hub.ask("m", text).await;
            assert_eq!(here.1, "local");
            assert!(here.2.contains("stopped in the middle"), "{}", here.2);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_person_who_leaves_frees_the_place() {
        let hub = pc(true, &[("m", 1)]).await;
        assert_eq!(hub.ask("m", "first").await.0, 200);
        let mut answer = hub.question("m", "hang later", true).send().await.unwrap();
        answer.chunk().await.unwrap();
        assert_eq!(hub.engine.runner.status()[0].2, 1);
        drop(answer);
        until("place free", || async {
            hub.engine.runner.status()[0].2 == 0
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_helper_gets_four_questions_at_most() {
        let hub = pc(true, &[]).await;
        let helper = pc(false, &[("a", 1), ("b", 1)]).await;
        let profile = |name| {
            format!(
                "[[model_profiles]]\nmodel = \"{name}\"\nparallel_slots = 8\nctx_per_slot = 4096\n"
            )
        };
        std::fs::write(helper.root.join("node.toml"), profile("a") + &profile("b")).unwrap();
        helper.join(&hub).await;
        helper.offer("a").await;
        helper.offer("b").await;
        let pick = |name: &str| match hub.engine.helpers.pick(&hub.engine, name, &[]) {
            link::Pick::Go(place) => Some(place),
            _ => None,
        };
        until("offers seen", || async {
            pick("a").is_some() && pick("b").is_some()
        })
        .await;
        let mut taken = vec![pick("a"), pick("a"), pick("a"), pick("b")];
        assert!(taken.iter().all(Option::is_some));
        assert!(
            pick("a").is_none() && pick("b").is_none(),
            "4 for all models"
        );
        taken.pop();
        assert!(pick("a").is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_helper_has_one_link_only() {
        let hub = pc(true, &[]).await;
        let helper = pc(false, &[]).await;
        helper.join(&hub).await;
        until("linked", || async {
            hub.engine.helpers.reports().len() == 1
        })
        .await;
        // The same helper dials a second time, without waiting for the first.
        tokio::spawn(link::dial_hub(helper.engine.clone()));
        until("replaced", || async {
            let (open, made) = hub.engine.helpers.links();
            open == 1 && made >= 2
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_removed_helper_is_out_at_once_and_needs_a_new_code() {
        let hub = pc(true, &[]).await;
        let helper = pc(false, &[("m", 1)]).await;
        helper.join(&hub).await;
        helper.offer("m").await;
        until("offer seen", || async { hub.ask("m", "hi").await.0 == 200 }).await;
        let id = helper.engine.identity.id.clone();
        let label = hub.question("m", "hi", true).send().await.unwrap();
        let label = label.headers()["x-lucid-trust-label"].to_str().unwrap();
        assert_eq!(label, format!("helper {}", &id[..8]));

        let remove = || hub.post("/api/lucid/peers/remove", json!({ "peer_id": id }));
        // A second code that its owner did not use yet.
        let spare = hub.invitation().await;
        assert_eq!(remove().await.0, 200);
        let ask = json!({ "invitation": spare });
        until("link closed", || async {
            hub.engine.helpers.links().0 == 0 && hub.engine.helpers.reports().is_empty()
        })
        .await;
        assert_eq!(hub.ask("m", "hi").await.0, 503);
        until("told", || async { helper.state().await == "idle" }).await;
        let status = helper.get("/status").await;
        let message = status["enrollment"]["message"].as_str().unwrap();
        assert!(message.contains("removed"), "{message}");
        assert_eq!(remove().await.0, 400, "not known any more");
        assert_eq!(hub.get("/cluster").await["enrolled_peers"], json!([]));

        helper.post("/api/lucid/enroll", ask).await;
        until("refused", || async { helper.engine.join.refused() }).await;

        helper.join(&hub).await;
        until("back", || async { hub.ask("m", "hi").await.0 == 200 }).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_hub_is_found_by_its_key_at_another_address() {
        let hub = pc(true, &[]).await;
        let other = pc(true, &[]).await;
        let helper = pc(false, &[]).await;
        helper.join(&hub).await;
        let at = |pc: &Pc| format!("127.0.0.1:{}", pc.link);
        let known = helper.engine.saved.get().hub.unwrap();
        assert_eq!(helper.get("/status").await["hub_host"], "127.0.0.1");
        // Nobody there, a web server, another hub, and the right one.
        let web = hub.url.strip_prefix("http://").unwrap().to_string();
        let wrong = vec!["127.0.0.1:1".to_string(), web, at(&other)];
        let found = link::find_hub(&helper.engine, &known, wrong.clone()).await;
        assert_eq!(found, None);
        let all = [wrong, vec![at(&hub)]].concat();
        let found = link::find_hub(&helper.engine, &known, all).await;
        assert_eq!(found, Some(at(&hub)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn staff_are_told_that_the_key_file_was_lost() {
        let hub = pc(true, &[]).await;
        let helper = pc(false, &[]).await;
        assert_eq!(hub.get("/status").await["notice"], Value::Null);
        helper.join(&hub).await;
        for pc in [&hub, &helper] {
            assert_eq!(pc.get("/status").await["notice"], Value::Null);
            let old = |saved: &mut state::Saved| {
                let old = Some("the old key".to_string());
                saved.own_id.clone_from(&old);
                for helper in saved.helpers.values_mut() {
                    helper.hub_key.clone_from(&old);
                }
            };
            pc.engine.saved.change(old).unwrap();
            let notice = pc.get("/status").await["notice"].to_string();
            assert!(notice.contains("lost"), "{notice}");
        }
        // Another computer joins: the first one must still join again.
        pc(false, &[]).await.join(&hub).await;
        assert_ne!(hub.get("/status").await["notice"], Value::Null);
        helper.join(&hub).await;
        for pc in [&hub, &helper] {
            until("the notice ends", || async {
                pc.get("/status").await["notice"] == Value::Null
            })
            .await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_code_is_reported_at_once() {
        let hub = pc(true, &[]).await;
        let helper = pc(false, &[]).await;
        let status = helper.get("/status").await;
        assert_eq!(status["enrollment"]["refused"], json!(false));
        let mut invitation = link::Invitation::decode(&hub.invitation().await).unwrap();
        if let link::Invitation::Join { secret, .. } = &mut invitation {
            *secret = "wrong".into();
        }
        let ask = json!({ "invitation": invitation.encode() });
        helper.post("/api/lucid/enroll", ask).await;
        until("refused", || async {
            helper.get("/status").await["enrollment"]["refused"] == json!(true)
        })
        .await;
    }

    fn pinned(name: &str) -> String {
        format!(
            "[[model_profiles]]\nmodel = \"{name}\"\nparallel_slots = 1\n\
             ctx_per_slot = 4096\nkeep_loaded = true\n"
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_model_without_room_beside_a_kept_one_is_refused_at_once() {
        // Half of the memory may be used.
        let hub = pc(
            true,
            &[("keep", 30), ("late", 30), ("big", 30), ("small", 1)],
        )
        .await;
        let settings = pinned("keep") + &pinned("late");
        std::fs::write(hub.root.join("node.toml"), settings).unwrap();
        assert_eq!(hub.ask("keep", "hi").await.0, 200);
        let start = Instant::now();
        assert_eq!(hub.ask("big", "hi").await.0, 503);
        assert_eq!(hub.ask("late", "hi").await.0, 503);
        assert!(start.elapsed() < Duration::from_secs(5), "it waited");
        assert_eq!(hub.ask("small", "hi").await.0, 200);
        assert_eq!(hub.ask("keep", "hi").await.0, 200);
        let models = hub.get("/models").await;
        let row = |name: &str| {
            let rows = models["models"].as_array().unwrap();
            rows.iter().find(|m| m["name"] == name).unwrap().clone()
        };
        assert_eq!(row("big")["blocked_by"], "keep");
        assert_eq!(row("late")["blocked_by"], "keep");
        assert_eq!(row("small")["blocked_by"], Value::Null);
        assert_eq!(row("keep")["fits_local"], json!(true));
        let offer = json!({"model_name": "big", "enable": true, "confirm_permission": true});
        let (code, why) = hub.post("/api/lucid/provide", offer).await;
        assert_eq!(code, 400);
        assert!(why["message"].as_str().unwrap().contains("keep always"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_that_llama_cannot_read_is_offered_no_more() {
        let hub = pc(true, &[("strange", 1), ("unlucky", 1), ("picture", 1)]).await;
        let usable = |name: &'static str| {
            let hub = &hub;
            async move {
                let models = hub.get("/models").await;
                let rows = models["models"].as_array().unwrap();
                let row = rows.iter().find(|m| m["name"] == name).unwrap();
                assert_ne!(row["fits_hardware"], row["unreadable"]);
                row["fits_hardware"] == json!(true)
            }
        };
        assert!(usable("strange").await);
        assert_eq!(hub.ask("strange", "hi").await.0, 502);
        until("refused", || async { !usable("strange").await }).await;
        // 502 and not "nobody has it": the service tries a backup provider.
        assert_eq!(hub.ask("strange", "hi").await.0, 502);
        let offer = json!({"model_name": "strange", "enable": true, "confirm_permission": true});
        let (code, why) = hub.post("/api/lucid/provide", offer).await;
        assert_eq!(code, 400);
        assert!(why["message"].as_str().unwrap().contains("cannot read"));
        // Too little memory can pass, so this one gets a new chance.
        // A bad picture file says nothing about the model.
        for name in ["unlucky", "picture"] {
            assert_eq!(hub.ask(name, "hi").await.0, 502);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(usable(name).await);
        }
        // Another file with the same name gets one too.
        let file = std::fs::File::options()
            .write(true)
            .open(hub.root.join("models/strange.gguf"));
        file.unwrap().set_len(5000).unwrap();
        assert!(usable("strange").await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_model_program_that_hangs_is_started_again() {
        let hub = pc(true, &[("m", 1)]).await;
        let pid = || async {
            let answer = hub.question("m", "pid", false).send().await.unwrap();
            answer.json::<Value>().await.unwrap()["text"].clone()
        };
        let first = pid().await;
        // One slow question is no proof.
        assert_eq!(hub.ask("m", "hang first").await.0, 502);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(pid().await, first);
        assert_eq!(hub.ask("m", "hang all").await.0, 502);
        let stopped = || async { hub.engine.runner.status().is_empty() };
        until("stopped", stopped).await;
        let second = pid().await;
        assert_ne!(second, first);
        // The person, or the service, may give up before the engine does.
        let ask = hub.question("m", "hang all", false);
        let gone = ask.timeout(Duration::from_secs(3)).send().await;
        assert!(gone.is_err());
        until("stopped again", stopped).await;
        let third = pid().await;
        assert_ne!(third, second);
        // People who ask all the time do not keep it alive.
        assert_eq!(hub.ask("m", "hang all").await.0, 502);
        let crowd = async {
            loop {
                let ask = hub
                    .question("m", "hi", true)
                    .timeout(Duration::from_secs(2));
                let _ = ask.send().await;
            }
        };
        tokio::select! {
            () = crowd => {}
            () = until("started again", || async {
                let started = hub.engine.runner.status();
                hub.ask("m", "hi").await.0 == 200 && !started.is_empty()
            }) => {}
        }
        assert_ne!(pid().await, third);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_finds_models_of_lm_studio_and_ollama_in_an_added_folder() {
        let hub = pc(true, &[]).await;
        let write = |path: &str, text: &str| {
            let path = hub.root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("lm/maker/Gem-GGUF/gem-Q4.gguf", "x");
        write("lm/maker/Gem-GGUF/mmproj-model-f16.gguf", "x");
        write("lm/a/b/c/d/too-deep.gguf", "x");
        let (sum, eye) = ("a".repeat(64), "b".repeat(64));
        write(&format!("ol/blobs/sha256-{sum}"), "xy");
        write(&format!("ol/blobs/sha256-{eye}"), "x");
        let layer = |kind: &str, sum: &str| {
            json!({"mediaType": format!("application/vnd.ollama.image.{kind}"),
                "digest": format!("sha256:{sum}")})
        };
        let good = json!({"layers": [layer("model", &sum), layer("projector", &eye)]});
        let tag = "ol/manifests/registry.ollama.ai/library/gemma/4b";
        write(tag, &good.to_string());
        let there = "ol/manifests/hf.co/maker/other/latest";
        write(
            there,
            &json!({"layers": [layer("model", &sum)]}).to_string(),
        );
        let bad = json!({"layers": [layer("model", "../../../../etc/passwd")]});
        write(
            "ol/manifests/registry.ollama.ai/library/bad/1",
            &bad.to_string(),
        );
        write("ol/manifests/registry.ollama.ai/library/half/1", "{");
        let link = hub
            .root
            .join("ol/manifests/registry.ollama.ai/library/link");
        std::os::unix::fs::symlink(hub.root.join("ol/manifests/hf.co/maker/other"), link).unwrap();
        for folder in ["lm", "ol"] {
            let add = json!({"action": "add", "path": hub.root.join(folder)});
            assert_eq!(hub.post("/api/lucid/folders", add).await.0, 200);
        }
        let here = models::here(&hub.engine).await;
        let names: Vec<_> = here.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["gem-Q4", "hf.co/maker/other:latest", "gemma:4b"]);
        let eyes: Vec<_> = here.iter().map(|m| m.projector.is_some()).collect();
        assert_eq!(eyes, [true, false, true]);
        assert_eq!(
            hub.ask("gemma:4b", "hi").await,
            (200, "local".into(), whole("hi"))
        );
        assert_eq!(hub.ask("GEM-q4", "hi").await.0, 200);
    }

    #[test]
    fn a_secret_that_lucid_left_is_replaced_once() {
        let root = std::env::temp_dir().join(format!("tc-token-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("token");
        std::fs::write(&file, "an old secret of lucid").unwrap();
        let first = state::control_token(&file, &root).unwrap();
        assert_ne!(first, "an old secret of lucid");
        assert_eq!(state::control_token(&file, &root).unwrap(), first);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_swap_waits_for_the_answer_to_end() {
        // Each model takes 30% of the memory and half may be used.
        let hub = pc(true, &[("a", 30), ("b", 30), ("huge", 90)]).await;
        let slow = hub.ask("a", "slow a");
        let other = async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            hub.ask("b", "b").await
        };
        let (a, b) = tokio::join!(slow, other);
        assert_eq!((a.2, b.2), (whole("slow a"), whole("b")));
        let loaded: Vec<_> = hub
            .engine
            .runner
            .status()
            .into_iter()
            .map(|m| m.0)
            .collect();
        assert_eq!(loaded, ["b"]);
        assert_eq!(hub.ask("huge", "x").await.0, 503);
        let models = hub.get("/models").await;
        let huge = models["models"].as_array().unwrap().iter();
        let huge = huge.clone().find(|m| m["name"] == "huge").unwrap();
        assert_eq!(huge["fits_local"], json!(false));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_waiting_model_gets_one_turn_and_no_more() {
        let hub = pc(true, &[("a", 30), ("b", 30)]).await;
        let here = models::here(&hub.engine).await;
        let find = |name: &str| here.iter().find(|m| m.name == name).unwrap().clone();
        let (mut a, b) = (find("a"), find("b"));
        let profile = json!({"model": "a", "parallel_slots": 4, "ctx_per_slot": 4096});
        a.profile = Some(serde_json::from_value(profile).unwrap());
        let go = |model: &models::Model| match hub.engine.runner.admit(model) {
            runner::Admit::Go(seat) => Some(seat),
            runner::Admit::Busy => None,
        };
        let running = go(&a).expect("the first question");
        assert!(go(&b).is_none(), "no room");
        assert!(go(&a).is_none(), "it is the turn of b");
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1200) {
            assert!(go(&b).is_none());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(go(&a).is_some(), "b had its turn");
        drop(running);
        assert!(go(&b).is_some(), "now there is room");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_imported_model_survives_the_deleted_download() {
        let hub = pc(true, &[("gemma-1b", 1)]).await;
        let (code, _) = hub.post("/api/pull", json!({"name": "gemma:1b"})).await;
        assert_eq!(code, 200);
        let names = |models: Value| {
            let rows = models["models"].as_array().unwrap().clone();
            let names = rows.iter().map(|m| m["name"].as_str().unwrap().to_string());
            names.collect::<Vec<_>>()
        };
        assert_eq!(names(hub.get("/models").await), ["gemma:1b"]);
        std::fs::remove_file(hub.root.join("models/gemma-1b.gguf")).unwrap();
        assert_eq!(names(hub.get("/models").await), ["gemma:1b"]);
        assert_eq!(hub.ask("gemma:1b", "hi").await.0, 200);
        for bad in ["../x", "", "none"] {
            assert_eq!(hub.post("/api/pull", json!({ "name": bad })).await.0, 400);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn web_pages_and_programs_without_the_token_are_refused() {
        let hub = pc(true, &[]).await;
        let http = reqwest::Client::new();
        let url = format!("{}/api/lucid/status", hub.url);
        let code =
            |ask: reqwest::RequestBuilder| async { ask.send().await.unwrap().status().as_u16() };
        assert_eq!(code(http.get(&url)).await, 401);
        assert_eq!(code(http.get(&url).bearer_auth("wrong")).await, 401);
        assert_eq!(
            code(http.get(&url).bearer_auth(&hub.engine.token)).await,
            200
        );
        let tags = format!("{}/api/tags", hub.url);
        assert_eq!(code(http.get(&tags)).await, 200);
        assert_eq!(
            code(http.get(&tags).header("origin", "https://x.example")).await,
            403
        );
        assert_eq!(code(http.get(&tags).header("host", "x.example")).await, 403);
        // Splitting is off, and cannot be switched on.
        let on = json!({"cluster_enabled": true});
        assert_eq!(hub.post("/api/lucid/settings", on).await.0, 409);
        let off = json!({"cluster_enabled": false, "cluster_rpc_peers": []});
        assert_eq!(hub.post("/api/lucid/settings", off).await.0, 200);
        let limit = json!({"thermal_limit_c": null});
        assert_eq!(hub.post("/api/lucid/settings", limit).await.0, 200);
        assert_eq!(
            hub.get("/status").await["policy"]["thermal_limit_c"],
            Value::Null
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_damaged_settings_file_stops_the_engine() {
        let hub = pc(true, &[]).await;
        let path = hub.root.join("engine/state.json");
        std::fs::write(&path, "{").unwrap();
        assert!(state::Store::open(path).is_err());
        // Two engines never share a folder, and a damaged key stops the start.
        assert!(start(hub.engine.options.clone()).await.is_err());
        let folder = hub.root.join("engine");
        std::fs::write(folder.join("link-key.der"), "").unwrap();
        assert!(link::Identity::load_or_make(&folder).is_err());
    }
}

/// A small model file: 128 bytes normal, 320 bytes experts, 64 bytes table.
#[test]
fn it_counts_expert_and_table_bytes() {
    let mut file: Vec<u8> = Vec::new();
    let text = |out: &mut Vec<u8>, s: &str| {
        out.extend((s.len() as u64).to_le_bytes());
        out.extend(s.as_bytes());
    };
    file.extend(b"GGUF");
    file.extend(3u32.to_le_bytes());
    file.extend(3u64.to_le_bytes());
    file.extend(3u64.to_le_bytes());
    text(&mut file, "general.name");
    file.extend(8u32.to_le_bytes());
    text(&mut file, "x");
    text(&mut file, "tokens");
    file.extend(9u32.to_le_bytes());
    file.extend(8u32.to_le_bytes());
    file.extend(2u64.to_le_bytes());
    text(&mut file, "a");
    text(&mut file, "bb");
    text(&mut file, "general.alignment");
    file.extend(4u32.to_le_bytes());
    file.extend(32u32.to_le_bytes());
    for (name, start) in [
        ("blk.0.attn.weight", 0u64),
        ("blk.0.ffn_up_exps.weight", 128),
        ("per_layer_token_embd.weight", 448),
    ] {
        text(&mut file, name);
        file.extend(1u32.to_le_bytes());
        file.extend(1u64.to_le_bytes());
        file.extend(0u32.to_le_bytes());
        file.extend(start.to_le_bytes());
    }
    file.resize(file.len().div_ceil(32) * 32 + 448 + 64, 0);
    let path = std::env::temp_dir().join(format!("tc-gguf-{}", uuid::Uuid::new_v4()));
    std::fs::write(&path, &file).unwrap();
    let parts = gguf::read(&path).unwrap();
    assert_eq!((parts.experts, parts.table), (320, 64));
    std::fs::write(&path, &file[..60]).unwrap();
    assert!(gguf::read(&path).is_err());
    std::fs::remove_file(&path).unwrap();
}
