//! TownCompute's own small AI engine: `towncompute-service engine`.
//!
//! It stands in for `lucidd` when `TOWNCOMPUTE_ENGINE=own`. It takes the same
//! start options, listens on the same local address and answers the same
//! routes, so the dashboard and the install scripts work with either engine.
//!
//! - `models`: which model files are here and which ones fit.
//! - `runner`: starts, watches and swaps llama.cpp, one process per model.
//! - `link`: one encrypted link per helper, with pinned keys.
//! - `chat`: picks a computer for each question and guards the answer.
//! - `policy`: pause, battery and heat.
//! - `api`: the local routes.
//!
//! Splitting one model over several computers is not in this engine. So a
//! question marked "this computer only" cannot leave this computer.

mod api;
mod chat;
mod gguf;
mod link;
mod models;
mod policy;
mod receipt;
mod runner;
mod state;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Context, Result};

/// Start options, spelled as `lucidd` spells them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// This engine's own folder (keys, settings, its copies of models).
    pub dir: PathBuf,
    pub control_token_file: PathBuf,
    pub llama_server: PathBuf,
    /// LUCID's settings file. Read for the model settings, never written.
    pub node_config: Option<PathBuf>,
    pub model_dirs: Vec<PathBuf>,
    pub api_host: String,
    pub api_port: u16,
    pub link_port: u16,
    /// A hub accepts helpers. A helper dials its hub.
    pub hub: bool,
}

impl Options {
    pub fn parse(
        args: impl IntoIterator<Item = String>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let mut out = Options {
            api_host: env("LUCIDD_HOST").unwrap_or_else(|| "127.0.0.1".into()),
            api_port: 11435,
            link_port: 4002,
            hub: env("TOWNCOMPUTE_MODE").is_none_or(|mode| mode.trim() != "helper"),
            ..Options::default()
        };
        if let Some(port) = env("LUCIDD_PORT") {
            out.api_port = port.trim().parse().context("LUCIDD_PORT")?;
        }
        if let Some(port) = env("LUCIDD_P2P_PORT") {
            out.link_port = port.trim().parse().context("LUCIDD_P2P_PORT")?;
        }
        let mut identity: Option<PathBuf> = None;
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            if name == "--no-default-bootstrap" {
                continue;
            }
            let value = args
                .next()
                .with_context(|| format!("{name} needs a value"))?;
            match name.as_str() {
                "--identity-path" => identity = Some(value.into()),
                "--control-token-file" => out.control_token_file = value.into(),
                "--llama-server-binary" => out.llama_server = value.into(),
                "--node-config" => out.node_config = Some(value.into()),
                "--model-dir" => out.model_dirs.push(value.into()),
                "--listen-address" => {
                    if let Some(port) = value.split("/tcp/").nth(1) {
                        let port = port.split('/').next().unwrap_or_default();
                        out.link_port = port.parse().context("--listen-address")?;
                    }
                }
                // The invitation already carries the hub's addresses, so the
                // bootstrap list is not needed. The other two choose parts of
                // LUCID that this engine does not have.
                "--bootstrap-peer" | "--mode" | "--worker" => {}
                other => bail!("unknown option {other}"),
            }
        }
        let identity = identity.context("--identity-path is missing")?;
        let root = identity
            .parent()
            .and_then(|lucid| lucid.parent())
            .context("--identity-path has no parent folder")?;
        out.dir = root.join("engine");
        if out.control_token_file.as_os_str().is_empty() {
            bail!("--control-token-file is missing");
        }
        if !out.llama_server.is_absolute() {
            bail!("--llama-server-binary must be a full path");
        }
        // The control routes are protected by a token only, so never offer
        // them to the network.
        if !matches!(out.api_host.as_str(), "127.0.0.1" | "localhost") {
            bail!("LUCIDD_HOST must be 127.0.0.1");
        }
        Ok(out)
    }
}

/// Everything the parts share.
pub(crate) struct Engine {
    /// Held while the engine runs: two engines must not share one folder.
    _only_one: std::fs::File,
    pub options: Options,
    pub token: String,
    pub identity: link::Identity,
    pub saved: state::Store,
    pub hardware: models::Hardware,
    pub runner: Arc<runner::Runner>,
    pub policy: policy::Policy,
    /// Hub: the helpers with an open link.
    pub helpers: link::Helpers,
    /// Helper: the state of joining a hub.
    pub join: link::Join,
}

/// Entry point for `towncompute-service engine ...`; returns the exit code.
pub async fn run() -> i32 {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let options = Options::parse(std::env::args().skip(2), |name| std::env::var(name).ok());
    let result = match options {
        Ok(options) => serve(options).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!("the AI engine stopped: {error:#}");
            1
        }
    }
}

pub(crate) async fn start(options: Options) -> Result<Arc<Engine>> {
    std::fs::create_dir_all(options.dir.join("models"))
        .with_context(|| format!("create {}", options.dir.display()))?;
    state::protect(&options.dir)?;
    let only_one = std::fs::File::create(options.dir.join("lock"))?;
    if only_one.try_lock().is_err() {
        bail!("another AI engine uses {}", options.dir.display());
    }
    let hardware = models::Hardware::probe(&options.llama_server).await;
    tracing::info!(gpu = ?hardware.gpu_name, backend = %hardware.backend, "hardware");
    let engine = Arc::new(Engine {
        _only_one: only_one,
        token: state::control_token(&options.control_token_file, &options.dir)?,
        identity: link::Identity::load_or_make(&options.dir)?,
        saved: state::Store::open(options.dir.join("state.json"))?,
        runner: runner::Runner::new(options.llama_server.clone(), hardware.clone())?,
        policy: policy::Policy::default(),
        helpers: link::Helpers::default(),
        join: link::Join::default(),
        hardware,
        options,
    });
    if let Some(notice) = engine.notice() {
        tracing::error!("{notice}");
    }
    Ok(engine)
}

impl Engine {
    /// Something that staff must know and repair, in plain words.
    pub fn notice(&self) -> Option<&'static str> {
        let saved = self.saved.get();
        let other = |id: &Option<String>| id.as_ref().is_some_and(|id| *id != self.identity.id);
        let lost = if self.options.hub {
            saved.helpers.values().any(|helper| other(&helper.hub_key))
        } else {
            other(&saved.own_id)
        };
        let hub = "The key of this computer was lost, and it has a new one. \
                   Every helper must join again with a new code. This message \
                   ends when each one has joined again or is removed.";
        let helper = "The key of this computer was lost, and it has a new one. \
                      Join the hub again with a new code.";
        lost.then_some(if self.options.hub { hub } else { helper })
    }
}

async fn serve(options: Options) -> Result<()> {
    let engine = start(options).await?;
    let api =
        tokio::net::TcpListener::bind((engine.options.api_host.as_str(), engine.options.api_port))
            .await
            .with_context(|| format!("listen on port {}", engine.options.api_port))?;
    tokio::spawn(policy::watch(engine.clone()));
    tokio::spawn(keep_loaded(engine.clone()));
    if engine.options.hub {
        let listener = tokio::net::TcpListener::bind(("0.0.0.0", engine.options.link_port))
            .await
            .with_context(|| format!("listen on port {}", engine.options.link_port))?;
        tokio::spawn(link::accept_helpers(engine.clone(), listener));
    } else {
        tokio::spawn(link::dial_hub(engine.clone()));
    }
    tracing::info!(
        port = engine.options.api_port,
        hub = engine.options.hub,
        "TownCompute engine ready"
    );
    axum::serve(api, api::router(engine)).await?;
    Ok(())
}

/// Load the models marked `keep_loaded` at the start, and again if one stops.
/// A model that keeps failing is tried less and less often.
async fn keep_loaded(engine: Arc<Engine>) {
    let second = std::time::Duration::from_secs(1);
    let mut tries: std::collections::HashMap<String, (std::time::Instant, std::time::Duration)> =
        Default::default();
    loop {
        for model in models::here(&engine).await {
            if !model.fits || !model.profile.as_ref().is_some_and(|p| p.keep_loaded) {
                continue;
            }
            let started = engine.runner.status();
            if let Some((_, ready, ..)) = started.iter().find(|m| m.0 == model.name) {
                if *ready {
                    tries.remove(&model.name);
                }
                continue;
            }
            let now = std::time::Instant::now();
            let wait = match tries.get(&model.name) {
                Some((next, _)) if *next > now => continue,
                Some((_, wait)) => (*wait * 2).min(second * 600),
                None => second * 20,
            };
            tries.insert(model.name.clone(), (now + wait, wait));
            engine.runner.preload(&model);
        }
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    }
}

#[cfg(test)]
mod tests;
