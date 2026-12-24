//! Which model files are on this computer, how to start each one, and whether
//! it fits in memory.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;

use super::{gguf, Engine};
use crate::lucid_admin::strip_latest;

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
/// The room for one conversation when a model has no settings of its own.
const DEFAULT_CONTEXT: u64 = 8192;

/// One `[[model_profiles]]` entry of LUCID's settings file.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub model: String,
    pub parallel_slots: u32,
    pub ctx_per_slot: u32,
    pub n_cpu_moe: Option<u32>,
    #[serde(default)]
    pub lazy_table: bool,
    pub moe_cache_mib: Option<u64>,
    pub threads: Option<u32>,
    pub batch: Option<u32>,
    pub reasoning: Option<Reasoning>,
    #[serde(default)]
    pub keep_loaded: bool,
    #[serde(default)]
    pub kv_q8: bool,
    #[serde(default = "gpu_reserve")]
    pub gpu_reserve_mib: u64,
    #[serde(default = "ram_reserve")]
    pub ram_reserve_gib: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reasoning {
    On,
    Off,
    Auto,
}

fn gpu_reserve() -> u64 {
    2048
}
fn ram_reserve() -> u64 {
    8
}

/// The parts of LUCID's settings file that this engine uses.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NodeConfig {
    pub model_dirs: Vec<PathBuf>,
    pub model_profiles: Vec<Profile>,
}

pub fn node_config(path: Option<&Path>) -> NodeConfig {
    let Some(text) = path.and_then(|path| std::fs::read_to_string(path).ok()) else {
        return NodeConfig::default();
    };
    match toml::from_str::<NodeConfig>(&text) {
        Ok(mut config) => {
            config.model_profiles.retain(|profile| {
                let ok = (1..=32).contains(&profile.parallel_slots)
                    && (1..=1_048_576).contains(&profile.ctx_per_slot);
                if !ok {
                    tracing::warn!(model = %profile.model, "ignoring bad model settings");
                }
                ok
            });
            config
        }
        Err(error) => {
            tracing::warn!("could not read the model settings: {error}");
            NodeConfig::default()
        }
    }
}

/// Memory in bytes: on the graphics card, and normal memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub gpu: u64,
    pub ram: u64,
}

impl Memory {
    pub fn plus(self, other: Memory) -> Memory {
        Memory {
            gpu: self.gpu.saturating_add(other.gpu),
            ram: self.ram.saturating_add(other.ram),
        }
    }
    pub fn smaller(self, other: Memory) -> Memory {
        Memory {
            gpu: self.gpu.min(other.gpu),
            ram: self.ram.min(other.ram),
        }
    }
    pub fn fits_in(self, budget: Memory) -> bool {
        self.gpu <= budget.gpu && self.ram <= budget.ram
    }
}

/// Known by its name, the same rule as LUCID: Intel (except Arc) and the
/// graphics part of an AMD processor borrow normal memory.
fn has_own_memory(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name.contains("nvidia") || name.contains("geforce") {
        true
    } else if name.contains("intel") {
        name.contains("arc")
    } else if name.contains("amd") || name.contains("radeon") {
        ["rx ", "pro w", "firepro"]
            .iter()
            .any(|own| name.contains(own))
    } else {
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct Hardware {
    pub backend: String,
    pub gpu_name: Option<String>,
    pub gpu_total: u64,
    /// The graphics chip has no memory of its own; it uses the normal memory.
    pub shared: bool,
    pub ram_total: u64,
    /// The one card to use when a computer has more than one (Vulkan). Without
    /// this, llama.cpp may spread a model over a slow built-in card.
    pub device: Option<String>,
}

impl Hardware {
    /// Ask llama.cpp itself which graphics card it can use.
    pub async fn probe(llama_server: &Path) -> Self {
        let mut command = super::runner::llama_command(llama_server);
        command.arg("--list-devices");
        let out = tokio::time::timeout(Duration::from_secs(60), command.output()).await;
        let text = match &out {
            Ok(Ok(out)) => {
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                text
            }
            _ => {
                tracing::warn!("llama-server did not list the graphics cards");
                String::new()
            }
        };
        let mut system = sysinfo::System::new();
        system.refresh_memory();
        Self::from_devices(&text, system.total_memory())
    }

    /// Lines look like `  Vulkan0: AMD Radeon 780M (32768 MiB, 31000 MiB free)`.
    pub fn from_devices(text: &str, ram_total: u64) -> Self {
        let mut best = Hardware {
            backend: "cpu".into(),
            ram_total,
            ..Hardware::default()
        };
        let mut devices = 0;
        for line in text.lines() {
            let Some((device, rest)) = line.trim().split_once(": ") else {
                continue;
            };
            let backend = match device.trim_end_matches(|c: char| c.is_ascii_digit()) {
                "CUDA" => "cuda",
                "Vulkan" => "vulkan",
                "Metal" | "MTL" => "metal",
                _ => continue,
            };
            let Some((name, memory)) = rest.rsplit_once(" (") else {
                continue;
            };
            let total = memory
                .split(" MiB")
                .next()
                .and_then(|mib| mib.trim().parse::<u64>().ok())
                .unwrap_or(0)
                * MIB;
            // A software graphics card is slower than plain CPU use.
            if name.to_ascii_lowercase().contains("llvmpipe") {
                continue;
            }
            devices += 1;
            // A real card wins from a chip that borrows normal memory, also
            // when the chip may borrow more than the card has.
            let shared = backend == "vulkan" && !has_own_memory(name);
            let better =
                best.gpu_name.is_none() || (!shared, total) > (!best.shared, best.gpu_total);
            if better {
                best.shared = shared;
                best.device = (backend == "vulkan").then(|| device.to_string());
                best.backend = backend.into();
                best.gpu_name = Some(name.trim().to_string());
                best.gpu_total = total;
            }
        }
        if devices < 2 {
            best.device = None;
        }
        best
    }

    /// The same shares as LUCID: 80% of a graphics card, 65% of a Mac's shared
    /// memory, half of the normal memory with no graphics card.
    pub fn budget(&self) -> Memory {
        let share = |bytes: u64, percent: u64| bytes / 100 * percent;
        match self.backend.as_str() {
            "metal" => Memory {
                gpu: share(self.ram_total, 65),
                ram: self.ram_total,
            },
            "cpu" => Memory {
                gpu: 0,
                ram: share(self.ram_total, 50),
            },
            _ if self.shared => Memory {
                gpu: share(self.gpu_total.min(self.ram_total), 80),
                ram: 0,
            },
            _ => Memory {
                gpu: share(self.gpu_total, 80),
                ram: self.ram_total,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub profile: Option<Profile>,
    /// The file with which the model can see pictures.
    pub projector: Option<PathBuf>,
    pub need: Memory,
    pub fits: bool,
    /// The model that always stays loaded and leaves no room for this one.
    /// Then `fits` is false: a question for it could only wait for nothing.
    pub blocked_by: Option<String>,
    /// llama.cpp cannot load this file. Then `fits` is false too.
    pub unreadable: bool,
    /// The memory all models together may use while this one is loaded.
    pub limit: Memory,
}

impl Model {
    pub fn slots(&self) -> usize {
        self.profile
            .as_ref()
            .map_or(1, |p| p.parallel_slots as usize)
    }

    pub fn keep_loaded(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.keep_loaded)
    }

    /// The same options LUCID gives to llama-server (`build_llama_command`),
    /// without the ones for splitting. The cache options stay off on purpose:
    /// a shared cache would let one person measure what another one asked.
    pub fn arguments(&self, hardware: &Hardware) -> Vec<String> {
        let context = self.profile.as_ref().map_or(DEFAULT_CONTEXT, |p| {
            u64::from(p.parallel_slots) * u64::from(p.ctx_per_slot)
        });
        let mut args: Vec<String> = Vec::new();
        let mut add = |parts: &[&str]| args.extend(parts.iter().map(|part| part.to_string()));
        add(&["--model", &self.path.to_string_lossy()]);
        add(&["--alias", &self.name]);
        add(&["--ctx-size", &context.to_string()]);
        add(&["--parallel", &self.slots().to_string()]);
        let gpu = hardware.backend != "cpu";
        add(&["--n-gpu-layers", if gpu { "all" } else { "0" }]);
        if let Some(device) = &hardware.device {
            add(&["--device", device]);
        }
        match &self.projector {
            Some(path) => add(&["--mmproj", &path.to_string_lossy()]),
            None => add(&["--no-mmproj-auto"]),
        }
        add(&["--cors-origins", "localhost", "--no-cors-credentials"]);
        add(&["--no-webui", "--no-slots", "--jinja", "--no-cache-prompt"]);
        add(&["--cache-ram", "0", "--cache-reuse", "0"]);
        if let Some(p) = &self.profile {
            if p.kv_q8 {
                add(&["--cache-type-k", "q8_0", "--cache-type-v", "q8_0"]);
            }
            if let Some(n) = p.n_cpu_moe {
                add(&["--n-cpu-moe", &n.to_string()]);
            }
            if let Some(mib) = p.moe_cache_mib {
                add(&["--moe-cache-mib", &mib.to_string()]);
            }
            if p.lazy_table {
                add(&["--load-mode", "mmap", "--lazy-mode", "on"]);
                add(&["-ot", "per_layer_token_embd=CPU"]);
            }
            if let Some(threads) = p.threads {
                add(&["-t", &threads.to_string()]);
            }
            if let Some(batch) = p.batch {
                add(&["-b", &batch.to_string(), "-ub", &batch.to_string()]);
            }
            if let Some(reasoning) = p.reasoning {
                let value = match reasoning {
                    Reasoning::On => "on",
                    Reasoning::Off => "off",
                    Reasoning::Auto => "auto",
                };
                add(&["--reasoning", value]);
            }
        }
        args
    }
}

pub fn same(a: &str, b: &str) -> bool {
    strip_latest(a.trim()).eq_ignore_ascii_case(strip_latest(b.trim()))
}

/// A picture reader that goes with a model; it is not a model itself.
fn is_projector(stem: &str) -> bool {
    let stem = stem.to_ascii_lowercase();
    stem == "mmproj"
        || ["mmproj-", "mmproj_", "mmproj."]
            .iter()
            .any(|p| stem.starts_with(p))
        || stem.contains("-mmproj")
        || stem.contains("_mmproj")
}

/// `<model>-mmproj.gguf` or `mmproj-<model>.gguf` beside the model.
fn projector(model: &Path) -> Option<PathBuf> {
    let stem = model.file_stem()?.to_str()?;
    let folder = model.parent()?;
    [format!("{stem}-mmproj.gguf"), format!("mmproj-{stem}.gguf")]
        .into_iter()
        .map(|name| folder.join(name))
        .find(|path| path.is_file())
}

/// `name-00001-of-00004` gives (`name`, 1, 4).
fn part_of(stem: &str) -> Option<(&str, u32, u32)> {
    let (rest, total) = stem.rsplit_once("-of-")?;
    let (name, part) = rest.rsplit_once('-')?;
    let number = |text: &str| (text.len() == 5).then(|| text.parse().ok()).flatten();
    Some((name, number(part)?, number(total)?))
}

/// One model on the disk.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Found {
    name: String,
    /// All its files, the first part first.
    files: Vec<PathBuf>,
    projector: Option<PathBuf>,
}

/// LM Studio keeps a model in `<maker>/<model>/`. The limits are for somebody
/// who adds a whole disk: these folders are read for every question.
const DEEP: usize = 3;
const MOST_FOLDERS: usize = 300;
const MOST_ENTRIES: usize = 5000;

/// The models in a folder and in the folders inside it.
fn scan_deep(folder: &Path) -> Vec<Found> {
    if let Some(models) = ollama(folder) {
        return models;
    }
    let mut all = scan(folder);
    let mut level = vec![folder.to_path_buf()];
    let mut seen = 0;
    for _ in 0..DEEP {
        let mut next = Vec::new();
        for folder in level {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            for entry in entries.take(MOST_ENTRIES) {
                if seen < MOST_FOLDERS && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    seen += 1;
                    next.push(entry.path());
                }
            }
        }
        next.sort();
        for folder in &next {
            let mut models = scan(folder);
            // Here a folder holds one model, and its picture file has any name.
            let mut pictures = files(folder)
                .into_iter()
                .filter(|(stem, _)| is_projector(stem));
            if let (Some((_, one)), None) = (pictures.next(), pictures.next()) {
                for model in &mut models {
                    model.projector.get_or_insert_with(|| one.clone());
                }
            }
            all.extend(models);
        }
        level = next;
    }
    all
}

/// Ollama's own folder. `manifests/<server>/<owner>/<model>/<tag>` names the
/// files in `blobs`, which have a checksum as their name. `None`: not such a
/// folder.
fn ollama(folder: &Path) -> Option<Vec<Found>> {
    let (manifests, blobs) = (folder.join("manifests"), folder.join("blobs"));
    if !manifests.is_dir() || !blobs.is_dir() {
        return None;
    }
    // Real folders and files only. A link could lead anywhere on the disk.
    let mut left = MOST_ENTRIES;
    let mut level = vec![manifests.clone()];
    for depth in 1..=4 {
        let mut next = Vec::new();
        for folder in level {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if left == 0 {
                    break;
                }
                left -= 1;
                let right = |kind: std::fs::FileType| match depth {
                    4 => kind.is_file(),
                    _ => kind.is_dir(),
                };
                if entry.file_type().is_ok_and(right) {
                    next.push(entry.path());
                }
            }
        }
        next.sort();
        level = next;
    }
    let models = level
        .iter()
        .take(MOST_FOLDERS)
        .filter_map(|tag| ollama_model(&manifests, &blobs, tag));
    Some(models.collect())
}

fn ollama_model(manifests: &Path, blobs: &Path, manifest: &Path) -> Option<Found> {
    #[derive(Deserialize)]
    struct Manifest {
        layers: Vec<Layer>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Layer {
        media_type: String,
        digest: String,
    }
    let mut text = Vec::new();
    let file = std::fs::File::open(manifest).ok()?;
    file.take(1 << 20).read_to_end(&mut text).ok()?;
    let layers = serde_json::from_slice::<Manifest>(&text).ok()?.layers;
    let blob = |kind: &str| {
        let kind = format!("application/vnd.ollama.image.{kind}");
        let layer = layers.iter().find(|layer| layer.media_type == kind)?;
        let sum = layer.digest.strip_prefix("sha256:")?;
        // It becomes a file name, so it must be a checksum and nothing else.
        let good = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        let path = blobs.join(format!("sha256-{sum}"));
        (good && path.is_file()).then_some(path)
    };
    let parts: Option<Vec<&str>> = manifest
        .strip_prefix(manifests)
        .ok()?
        .iter()
        .map(|part| part.to_str())
        .collect();
    let [server, owner, model, tag] = parts?[..] else {
        return None;
    };
    // The names that Ollama itself shows.
    let name = match (server, owner) {
        ("registry.ollama.ai", "library") => format!("{model}:{tag}"),
        ("registry.ollama.ai", _) => format!("{owner}/{model}:{tag}"),
        _ => format!("{server}/{owner}/{model}:{tag}"),
    };
    Some(Found {
        name,
        files: vec![blob("model")?],
        projector: blob("projector"),
    })
}

/// The `.gguf` files directly in one folder, with their names.
fn files(folder: &Path) -> Vec<(String, PathBuf)> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| {
            let kind = path.extension();
            kind.is_some_and(|kind| kind.eq_ignore_ascii_case("gguf")) && path.is_file()
        })
        .filter_map(|path| Some((path.file_stem()?.to_str()?.to_string(), path)))
        .collect()
}

/// The models directly in one folder.
fn scan(folder: &Path) -> Vec<Found> {
    let mut whole = Vec::new();
    let mut split: BTreeMap<(String, u32), BTreeMap<u32, PathBuf>> = BTreeMap::new();
    let mut add = |name: String, files: Vec<PathBuf>| {
        let projector = projector(&files[0]);
        whole.push(Found {
            name,
            files,
            projector,
        });
    };
    for (stem, path) in files(folder) {
        if is_projector(&stem) {
            continue;
        }
        match part_of(&stem) {
            Some((name, part, total)) => {
                let key = (name.to_string(), total);
                split.entry(key).or_default().insert(part, path);
            }
            None => add(stem, vec![path]),
        }
    }
    for ((name, total), parts) in split {
        // Show a split file only when every part is there.
        if parts.len() == total as usize && parts.contains_key(&1) {
            add(name, parts.into_values().collect());
        }
    }
    whole.sort();
    whole
}

/// Every folder with models, the engine's own first.
pub fn folders(engine: &Engine) -> Vec<PathBuf> {
    let mut all = vec![engine.options.dir.join("models")];
    all.extend(engine.options.model_dirs.iter().cloned());
    all.extend(node_config(engine.options.node_config.as_deref()).model_dirs);
    all.extend(engine.saved.get().folders);
    let mut seen = Vec::new();
    all.retain(|folder| {
        let new = !seen.contains(folder);
        seen.push(folder.clone());
        new
    });
    all
}

/// Every model on this computer. Reads folders, so it runs off the main loop.
pub async fn here(engine: &std::sync::Arc<Engine>) -> Vec<Model> {
    let engine = engine.clone();
    tokio::task::spawn_blocking(move || list(&engine))
        .await
        .unwrap_or_default()
}

pub async fn find(engine: &std::sync::Arc<Engine>, name: &str) -> Option<Model> {
    here(engine)
        .await
        .into_iter()
        .find(|model| same(&model.name, name))
}

fn list(engine: &Engine) -> Vec<Model> {
    let names = engine.saved.get().names;
    let own = engine.options.dir.join("models");
    let config = node_config(engine.options.node_config.as_deref());
    let mut models: Vec<Model> = Vec::new();
    let mut imported: Vec<(String, u64)> = Vec::new();
    for folder in folders(engine) {
        let found = if folder == own {
            scan(&folder)
        } else {
            scan_deep(&folder)
        };
        for one in found {
            let stem = one.name;
            let size = one
                .files
                .iter()
                .filter_map(|file| std::fs::metadata(file).ok())
                .map(|meta| meta.len())
                .sum();
            let name = if folder == own {
                imported.push((stem.clone(), size));
                names.get(&stem).cloned().unwrap_or(stem)
            } else if imported.contains(&(stem.clone(), size)) {
                continue; // The original of a file we already imported.
            } else {
                stem
            };
            if models.iter().any(|model| same(&model.name, &name)) {
                continue;
            }
            let profile = config
                .model_profiles
                .iter()
                .find(|profile| same(&profile.model, &name))
                .cloned();
            let need = need(&engine.hardware, size, profile.as_ref(), &one.files);
            let limit = limit(&engine.hardware, &profile);
            let unreadable = engine.runner.unreadable(&one.files[0], size);
            let fits = !unreadable && need.is_some_and(|need| need.fits_in(limit));
            models.push(Model {
                name,
                path: one.files[0].clone(),
                size,
                profile,
                projector: one.projector,
                need: need.unwrap_or_default(),
                limit,
                fits,
                blocked_by: None,
                unreadable,
            });
        }
    }
    block(&engine.hardware, &mut models);
    models
}

/// A model marked `keep_loaded` is never stopped for another one. So a model
/// without room beside it can never run here, and must not be offered. Of two
/// such models that do not fit together, the first one counts.
fn block(hardware: &Hardware, models: &mut [Model]) {
    let mut used = Memory::default();
    let mut budget = hardware.budget();
    let mut kept: Option<String> = None;
    for pinned in [true, false] {
        for model in models.iter_mut() {
            if !model.fits || model.keep_loaded() != pinned {
                continue;
            }
            let Some(name) = &kept else {
                // The first one may run alone, also when it needs more than the
                // usual share: its own limit allowed that.
                if pinned {
                    kept = Some(model.name.clone());
                    used = model.need;
                    budget = budget.smaller(model.limit);
                }
                continue;
            };
            let (all, limit) = (used.plus(model.need), budget.smaller(model.limit));
            if !all.fits_in(limit) {
                model.fits = false;
                model.blocked_by = Some(name.clone());
            } else if pinned {
                (used, budget) = (all, limit);
            }
        }
    }
}

fn limit(hardware: &Hardware, profile: &Option<Profile>) -> Memory {
    let mut budget = hardware.budget();
    if let Some(p) = profile {
        if p.n_cpu_moe.is_some() {
            let reserve = p.ram_reserve_gib.saturating_mul(GIB);
            let ram = hardware.ram_total.saturating_sub(reserve);
            if hardware.shared {
                budget.gpu = budget.gpu.min(ram);
            } else {
                budget.ram = ram;
            }
        }
    }
    budget
}

/// The memory a model needs, or `None` when this computer cannot run it.
fn need(
    hardware: &Hardware,
    size: u64,
    profile: Option<&Profile>,
    files: &[PathBuf],
) -> Option<Memory> {
    let gpu = hardware.backend != "cpu";
    match profile.filter(|p| p.n_cpu_moe.is_some()) {
        // Experts in normal memory, the rest on the graphics card. The numbers
        // assume a graphics card, so a computer without one is refused.
        Some(_) if !gpu => None,
        Some(p) => {
            let mut experts = 0u64;
            let mut table = 0u64;
            for file in files {
                match gguf::read(file) {
                    Ok(parts) => {
                        experts += parts.experts;
                        table += parts.table;
                    }
                    Err(error) => {
                        tracing::warn!(file = %file.display(), "cannot read model: {error:#}");
                        return None;
                    }
                }
            }
            let need = Memory {
                gpu: size
                    .saturating_sub(experts)
                    .saturating_sub(table)
                    .saturating_add(p.moe_cache_mib.unwrap_or(0).saturating_mul(MIB))
                    .saturating_add(p.gpu_reserve_mib.saturating_mul(MIB)),
                ram: experts,
            };
            Some(if hardware.shared {
                Memory {
                    gpu: need.gpu.saturating_add(need.ram),
                    ram: 0,
                }
            } else {
                need
            })
        }
        None if gpu => Some(Memory { gpu: size, ram: 0 }),
        None => Some(Memory { gpu: 0, ram: size }),
    }
}

/// Keep our own copy of a downloaded model. The dashboard deletes the file it
/// downloaded after this, so a listing of that file is not enough.
///
/// A hard link needs no extra disk space. On another disk the file is copied.
pub fn import(engine: &Engine, name: &str) -> Result<()> {
    let safe = !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c));
    ensure!(safe, "That model name cannot be used.");
    let stem = name.replace(':', "-");
    let own = engine
        .options
        .dir
        .join("models")
        .join(format!("{stem}.gguf"));
    let source = folders(engine)
        .into_iter()
        .skip(1)
        .map(|folder| folder.join(format!("{stem}.gguf")))
        .find(|path| path.is_file());
    let Some(source) = source else {
        if own.is_file() {
            return Ok(());
        }
        bail!("There is no file {stem}.gguf in the model folder.");
    };
    let size = std::fs::metadata(&source)?.len();
    let part = own.with_extension("gguf.part");
    let _ = std::fs::remove_file(&part);
    if std::fs::hard_link(&source, &part).is_err() {
        std::fs::copy(&source, &part).context("copy the model file")?;
    }
    if std::fs::metadata(&part)?.len() != size {
        let _ = std::fs::remove_file(&part);
        bail!("The model file changed while it was copied. Try again.");
    }
    std::fs::rename(&part, &own).context("save the model file")?;
    engine
        .saved
        .change(|saved| saved.names.insert(stem, name.to_string()))?;
    Ok(())
}
