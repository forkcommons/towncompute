//! Start, watch and swap llama.cpp: one `llama-server` process per model.
//!
//! A question needs a seat. Only an idle model is ever stopped to make room,
//! so a swap cannot cut off an answer.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{watch, Notify};

use super::models::{Hardware, Memory, Model};
use super::state::{lock, random_secret};

/// A very big model on a slow disk needs minutes to load.
const LOAD_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How long one waiting model may hold back new questions for the others.
const TURN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
/// How long a silent model program gets for a question of one word.
const PROOF: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 120 });
/// A question that ends after so long a silence is a reason to look.
const QUIET: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 55 });
/// After so long a doubt, new questions wait. Else people who ask all the time
/// would keep a program busy that hangs, and the proof would never come.
const HOLD: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 3 * 60 });

/// As with LUCID: a model that nobody used for this long frees its memory, and
/// no more than this many are loaded. `keep_loaded` models are not counted out.
const IDLE_UNLOAD: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 * 60 });
const MOST_LOADED: usize = 3;

/// What llama.cpp says about a file that it can never load. Other failures,
/// such as too little memory, can pass, so they do not count.
/// They count only in a line with `error loading model`: a bad picture file
/// is no reason to refuse the model.
const UNREADABLE: [&str; 7] = [
    "unknown model architecture",
    "unknown pre-tokenizer type",
    "wrong number of tensors",
    "missing tensor",
    "not within the file bounds",
    "key not found in model",
    "wrong array length",
];

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    Loading,
    Ready,
    Gone(String),
}

struct Loaded {
    serial: u64,
    port: u16,
    key: String,
    need: Memory,
    limit: Memory,
    slots: usize,
    active: usize,
    keep: bool,
    last_used: Instant,
    stage: watch::Receiver<Stage>,
    stop: Arc<Notify>,
    /// Counts every piece of an answer: a sign of life.
    signs: Arc<AtomicU64>,
    /// `watch_silent` looks at it, since this time.
    doubted: Option<Instant>,
}

#[derive(Default)]
struct Inner {
    loaded: BTreeMap<String, Loaded>,
    /// Stopped programs that may still hold memory.
    leaving: Vec<watch::Receiver<Stage>>,
    /// A model that waits until a busy one is free.
    waiting: Option<(String, Instant)>,
    serial: u64,
}

pub struct Runner {
    bin: PathBuf,
    hardware: Hardware,
    inner: Mutex<Inner>,
    /// Files (with their size) that this llama.cpp can never load.
    unreadable: Arc<Mutex<BTreeSet<(PathBuf, u64)>>>,
    /// Rings when a seat or memory becomes free.
    pub freed: Notify,
    pub http: reqwest::Client,
    #[cfg(windows)]
    job: win32job::Job,
}

pub enum Admit {
    Go(Seat),
    Busy,
}

/// The right to ask one question. Dropping it frees the place.
pub struct Seat {
    runner: Arc<Runner>,
    name: String,
    serial: u64,
    port: u16,
    key: String,
    stage: watch::Receiver<Stage>,
    signs: Arc<AtomicU64>,
    /// When the question was sent, or its newest piece of answer arrived.
    heard: Mutex<Option<Instant>>,
}

impl Drop for Seat {
    fn drop(&mut self) {
        // A time limit ended the question, or the person left. Whoever ended
        // it: after a long silence, find out whether the program hangs.
        if lock(&self.heard).is_some_and(|at| at.elapsed() >= QUIET) {
            if let Ok(here) = tokio::runtime::Handle::try_current() {
                here.spawn((self.runner.clone()).watch_silent(self.name.clone(), self.serial));
            }
        }
        let mut inner = lock(&self.runner.inner);
        if let Some(loaded) = inner.loaded.get_mut(&self.name) {
            if loaded.serial == self.serial {
                loaded.active = loaded.active.saturating_sub(1);
                loaded.last_used = Instant::now();
            }
        }
        drop(inner);
        self.runner.freed.notify_waiters();
    }
}

impl Seat {
    /// A piece of an answer arrived.
    pub fn sign_of_life(&self) {
        self.signs.fetch_add(1, Ordering::Relaxed);
        *lock(&self.heard) = Some(Instant::now());
    }

    /// Wait until the model is loaded.
    pub async fn ready(&mut self) -> Result<(), String> {
        let stage = self
            .stage
            .wait_for(|stage| *stage != Stage::Loading)
            .await
            .map(|stage| stage.clone());
        match stage {
            Ok(Stage::Ready) => Ok(()),
            Ok(Stage::Gone(why)) => Err(why),
            _ => Err("the model program stopped".into()),
        }
    }

    pub async fn ask(&self, body: axum::body::Bytes) -> Result<reqwest::Response, String> {
        *lock(&self.heard) = Some(Instant::now());
        self.runner
            .http
            .post(format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                self.port
            ))
            .bearer_auth(&self.key)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| format!("the model program did not answer: {error}"))
    }
}

/// llama.cpp starts with an empty environment: nothing of ours leaks into it.
pub fn llama_command(bin: &Path) -> Command {
    let mut command = Command::new(bin);
    command.env_clear().stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(unix)]
    command
        .env("PATH", "/usr/bin:/bin:/usr/local/bin")
        .env("XDG_CACHE_HOME", std::env::temp_dir());
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        command
            .env("SystemRoot", &root)
            .env("WINDIR", &root)
            // The installer's folder with the Visual C++ files is in PATH.
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        for name in ["TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.creation_flags(0x0800_0000); // no window
    }
    #[cfg(target_os = "linux")]
    // SAFETY: `prctl` is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            // The model stops when the engine stops, even after a crash.
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    command
}

impl Runner {
    pub fn new(bin: PathBuf, hardware: Hardware) -> Result<Arc<Self>> {
        #[cfg(windows)]
        let job = {
            // Windows ends every program in this job together with the engine.
            let job = win32job::Job::create()?;
            let mut limits = job.query_extended_limit_info()?;
            limits.limit_kill_on_job_close();
            job.set_extended_limit_info(&limits)?;
            job
        };
        Ok(Arc::new(Self {
            bin,
            hardware,
            inner: Mutex::default(),
            unreadable: Arc::default(),
            freed: Notify::new(),
            http: reqwest::Client::builder()
                .no_proxy()
                .connect_timeout(Duration::from_secs(5))
                .pool_max_idle_per_host(0)
                .build()?,
            #[cfg(windows)]
            job,
        }))
    }

    /// Stop the models that nobody used for a long time.
    pub fn unload_idle(&self) {
        let mut inner = lock(&self.inner);
        let old: Vec<String> = inner
            .loaded
            .iter()
            .filter(|(_, l)| l.active == 0 && !l.keep && l.last_used.elapsed() >= IDLE_UNLOAD)
            .map(|(name, _)| name.clone())
            .collect();
        for name in old {
            if let Some(loaded) = inner.loaded.remove(&name) {
                tracing::info!(model = %name, "nobody used this model; its memory is free now");
                loaded.stop.notify_one();
                inner.leaving.push(loaded.stage);
            }
        }
    }

    /// Take a seat, loading the model first when there is room for it.
    pub fn admit(self: &Arc<Self>, model: &Model) -> Admit {
        self.try_admit(model, true)
    }

    pub fn preload(self: &Arc<Self>, model: &Model) {
        if !lock(&self.inner).loaded.contains_key(&model.name) {
            drop(self.try_admit(model, false));
        }
    }

    fn try_admit(self: &Arc<Self>, model: &Model, may_push: bool) -> Admit {
        let mut inner = lock(&self.inner);
        let other_waits = inner
            .waiting
            .as_ref()
            .is_some_and(|(name, since)| *name != model.name && since.elapsed() < TURN);
        if let Some(loaded) = inner.loaded.get_mut(&model.name) {
            let held = loaded.doubted.is_some_and(|since| since.elapsed() > HOLD);
            if held || loaded.active >= loaded.slots || (other_waits && loaded.active > 0) {
                return Admit::Busy;
            }
            loaded.active += 1;
            loaded.last_used = Instant::now();
            let seat = Seat {
                runner: self.clone(),
                name: model.name.clone(),
                serial: loaded.serial,
                port: loaded.port,
                key: loaded.key.clone(),
                stage: loaded.stage.clone(),
                signs: loaded.signs.clone(),
                heard: Mutex::default(),
            };
            return Admit::Go(seat);
        }

        // Stop idle models, the oldest first, until this one has room. As with
        // LUCID, a model marked `keep_loaded` is never stopped for another one.
        let budget = inner
            .loaded
            .values()
            .fold(self.hardware.budget().smaller(model.limit), |least, l| {
                least.smaller(l.limit)
            });
        let mut idle: Vec<_> = inner
            .loaded
            .iter()
            .filter(|(_, l)| l.active == 0 && !l.keep)
            .map(|(name, l)| (l.last_used, name.clone()))
            .collect();
        idle.sort();
        let mut used = inner
            .loaded
            .values()
            .fold(Memory::default(), |sum, l| sum.plus(l.need));
        let mut stop = Vec::new();
        for (_, name) in idle {
            let room = inner.loaded.len() - stop.len() < MOST_LOADED;
            if (room && used.plus(model.need).fits_in(budget)) || !may_push {
                break;
            }
            let need = inner.loaded[&name].need;
            used.gpu -= need.gpu;
            used.ram -= need.ram;
            stop.push(name);
        }
        // A model that is bigger than the shared budget (its own rule allowed
        // it) may run alone.
        let alone = used == Memory::default();
        // Over `MOST_LOADED` with nothing left to stop, it loads anyway, as
        // with LUCID: kept or busy models must not shut out the others.
        if !alone && !used.plus(model.need).fits_in(budget) {
            // One turn, then the others get one: a renewed turn on every try
            // would shut out the users of the running model.
            let had_turn = inner
                .waiting
                .as_ref()
                .is_some_and(|(name, since)| *name == model.name && since.elapsed() < TURN * 2);
            if may_push && !other_waits && !had_turn {
                inner.waiting = Some((model.name.clone(), Instant::now()));
            }
            return Admit::Busy;
        }
        for name in stop {
            if let Some(loaded) = inner.loaded.remove(&name) {
                tracing::info!(model = %name, "stopping an idle model to make room");
                loaded.stop.notify_one();
                inner.leaving.push(loaded.stage);
            }
        }
        if inner
            .waiting
            .as_ref()
            .is_some_and(|(n, _)| *n == model.name)
        {
            inner.waiting = None;
        }
        inner
            .leaving
            .retain(|stage| !matches!(*stage.borrow(), Stage::Gone(_)));
        let leaving = inner.leaving.clone();

        let port = match free_port() {
            Ok(port) => port,
            Err(error) => {
                tracing::error!("no free port for a model: {error}");
                return Admit::Busy;
            }
        };
        inner.serial += 1;
        let (serial, key) = (inner.serial, random_secret());
        let (tell, stage) = watch::channel(Stage::Loading);
        let stop = Arc::new(Notify::new());
        let signs = Arc::new(AtomicU64::new(0));
        inner.loaded.insert(
            model.name.clone(),
            Loaded {
                serial,
                port,
                key: key.clone(),
                need: model.need,
                limit: model.limit,
                slots: model.slots(),
                active: 1,
                keep: model.keep_loaded(),
                last_used: Instant::now(),
                stage: stage.clone(),
                stop: stop.clone(),
                signs: signs.clone(),
                doubted: None,
            },
        );
        tokio::spawn(self.clone().own_process(
            model.clone(),
            serial,
            port,
            key.clone(),
            leaving,
            tell,
            stop,
        ));
        Admit::Go(Seat {
            runner: self.clone(),
            name: model.name.clone(),
            serial,
            port,
            key,
            stage,
            signs,
            heard: Mutex::default(),
        })
    }

    /// A program can hang without stopping, for example when the graphics
    /// driver hangs. A question that is too slow is not proof: a long one on a
    /// slow computer looks the same. So wait until nobody uses the program and
    /// ask it for one word. No reply at all means that it hangs.
    async fn watch_silent(self: Arc<Self>, name: String, serial: u64) {
        let mut before = None;
        loop {
            tokio::time::sleep(PROOF / 20).await;
            let look = {
                let mut inner = lock(&self.inner);
                let Some(loaded) = inner.loaded.get_mut(&name) else {
                    return;
                };
                if loaded.serial != serial || (before.is_none() && loaded.doubted.is_some()) {
                    return;
                }
                loaded.doubted.get_or_insert_with(Instant::now);
                let signs = loaded.signs.load(Ordering::Relaxed);
                if *before.get_or_insert(signs) != signs {
                    loaded.doubted = None;
                    return;
                }
                (loaded.active, loaded.port, loaded.key.clone())
            };
            let (active, port, key) = look;
            let alive = active == 0 && self.says_a_word(port, &key).await;
            let mut inner = lock(&self.inner);
            let Some(loaded) = inner.loaded.get_mut(&name) else {
                return;
            };
            if loaded.serial != serial {
                return;
            }
            if alive {
                loaded.doubted = None;
                return;
            }
            // A question that came in meanwhile may have held the program up.
            let quiet = Some(loaded.signs.load(Ordering::Relaxed)) == before;
            if active == 0 && loaded.active == 0 && quiet {
                tracing::error!(model = %name, "the model program hangs; it is started again");
                if let Some(loaded) = inner.loaded.remove(&name) {
                    loaded.stop.notify_one();
                    inner.leaving.push(loaded.stage);
                }
                return;
            }
        }
    }

    async fn says_a_word(&self, port: u16, key: &str) -> bool {
        let word = serde_json::json!({
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 1,
            "cache_prompt": false,
        });
        let ask = self
            .http
            .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
            .bearer_auth(key)
            .json(&word)
            .timeout(PROOF);
        // Also a refusal is a reply.
        ask.send().await.is_ok()
    }

    /// Owns one llama-server from start to end.
    #[allow(clippy::too_many_arguments)]
    async fn own_process(
        self: Arc<Self>,
        model: Model,
        serial: u64,
        port: u16,
        key: String,
        leaving: Vec<watch::Receiver<Stage>>,
        tell: watch::Sender<Stage>,
        stop: Arc<Notify>,
    ) {
        for mut old in leaving {
            let gone = old.wait_for(|stage| matches!(stage, Stage::Gone(_)));
            let _ = tokio::time::timeout(Duration::from_secs(20), gone).await;
        }
        let started = Instant::now();
        tracing::info!(model = %model.name, "loading");
        let why = match self.spawn(&model, port, &key) {
            Err(error) => format!("the model program did not start: {error}"),
            Ok((mut child, last_words, listens)) => {
                let loading =
                    tokio::time::timeout(LOAD_LIMIT, self.wait_ready(port, &key, listens));
                let why = tokio::select! {
                    status = child.wait() => stopped(status),
                    () = stop.notified() => "the model made room for another one".into(),
                    loaded = loading => match loaded {
                        Err(_) => "the model took too long to load".into(),
                        Ok(()) => {
                            let seconds = started.elapsed().as_secs_f32();
                            tracing::info!(model = %model.name, seconds, "loaded");
                            tell.send_replace(Stage::Ready);
                            tokio::select! {
                                status = child.wait() => stopped(status),
                                () = stop.notified() => "the model made room for another one".into(),
                            }
                        }
                    },
                };
                let _ = child.kill().await;
                if why.starts_with("the model program stopped") {
                    for line in lock(&last_words).iter() {
                        tracing::warn!(model = %model.name, "llama-server: {line}");
                    }
                }
                why
            }
        };
        tracing::info!(model = %model.name, "{why}");
        {
            let mut inner = lock(&self.inner);
            if inner
                .loaded
                .get(&model.name)
                .is_some_and(|l| l.serial == serial)
            {
                inner.loaded.remove(&model.name);
            }
        }
        tell.send_replace(Stage::Gone(why));
        self.freed.notify_waiters();
    }

    #[allow(clippy::type_complexity)]
    fn spawn(
        &self,
        model: &Model,
        port: u16,
        key: &str,
    ) -> Result<(
        Child,
        Arc<Mutex<VecDeque<String>>>,
        tokio::sync::oneshot::Receiver<()>,
    )> {
        let mut command = llama_command(&self.bin);
        command
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(model.arguments(&self.hardware))
            // Not an option: every user can read the options of a program.
            .env("LLAMA_API_KEY", key)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        #[cfg(windows)]
        if let Some(handle) = child.raw_handle() {
            self.job.assign_process(handle as isize)?;
        }
        let last_words = Arc::new(Mutex::new(VecDeque::new()));
        let (tell, listens) = tokio::sync::oneshot::channel();
        if let Some(stderr) = child.stderr.take() {
            let last_words = last_words.clone();
            let unreadable = self.unreadable.clone();
            let file = (model.path.clone(), model.size);
            tokio::spawn(async move {
                let mut tell = Some(tell);
                let mut lines = BufReader::new(stderr).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let line = String::from_utf8_lossy(&line[..line.len().min(400)]).into_owned();
                    if line.contains("listening on http") {
                        tell.take().map(|tell| tell.send(()));
                    }
                    // Only before it is loaded: later lines can hold other text.
                    if tell.is_some()
                        && line.contains("error loading model")
                        && UNREADABLE.iter().any(|sign| line.contains(sign))
                    {
                        lock(&unreadable).insert(file.clone());
                    }
                    let mut last = lock(&last_words);
                    if last.len() == 20 {
                        last.pop_front();
                    }
                    last.push_back(line);
                }
            });
        }
        Ok((child, last_words, listens))
    }

    /// Another program could take the port first and answer in place of ours.
    /// So our own child must say that it has the port: the system gives one
    /// port to one user only. llama.cpp answers 503 to this route until the
    /// model is loaded.
    async fn wait_ready(&self, port: u16, key: &str, listens: tokio::sync::oneshot::Receiver<()>) {
        if listens.await.is_err() {
            // Its output ended, so the program ends too. The caller sees that.
            std::future::pending::<()>().await;
        }
        loop {
            let ask = self
                .http
                .get(format!("http://127.0.0.1:{port}/props"))
                .bearer_auth(key)
                .timeout(Duration::from_secs(5))
                .send();
            if ask.await.is_ok_and(|answer| answer.status().is_success()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// llama.cpp said that it can never load this file. A file with another
    /// size, or a new start of the engine, gets a new chance.
    pub fn unreadable(&self, path: &Path, size: u64) -> bool {
        lock(&self.unreadable).contains(&(path.to_path_buf(), size))
    }

    /// (name, loaded, active, slots) of each started model.
    pub fn status(&self) -> Vec<(String, bool, usize, usize)> {
        lock(&self.inner)
            .loaded
            .iter()
            .map(|(name, l)| {
                let ready = *l.stage.borrow() == Stage::Ready;
                (name.clone(), ready, l.active, l.slots)
            })
            .collect()
    }
}

fn stopped(status: std::io::Result<std::process::ExitStatus>) -> String {
    match status {
        Ok(status) => format!("the model program stopped ({status})"),
        Err(error) => format!("the model program stopped ({error})"),
    }
}

fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port())
}
