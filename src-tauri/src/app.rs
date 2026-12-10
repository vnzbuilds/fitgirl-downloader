//! Application state and the commands the page calls. All logic is here; `main.rs` only wires the window.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fgd_core::downloader::{Config, Engine, LogFn, Resolver, Status};
use fgd_core::extractor::{self, Extractor};
use fgd_core::parser::{self, Parsed};
use fgd_core::{format_bytes, safe_name};
use serde_json::{json, Value};
use tauri::{AppHandle, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;

pub const APP_NAME: &str = "FitGirl Downloader";
pub const AUTO: &str = "Auto (best available)";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "vincentperezzz/fitgirl-downloader";
const PROJECT_URL: &str = "https://github.com/vincentperezzz/fitgirl-downloader";
const TICK: Duration = Duration::from_millis(500);

#[derive(Clone, PartialEq, Debug)]
enum Phase {
    Idle,
    Analysing,
    Downloading,
    Extracting,
    Deleting,
}

impl Phase {
    fn name(&self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Analysing => "analysing",
            Phase::Downloading => "downloading",
            Phase::Extracting => "extracting",
            Phase::Deleting => "deleting",
        }
    }
}

struct Alert {
    kind: String, // "download" or "extract"
    message: String,
    files: Vec<String>,
}

struct LogLine {
    t: String,
    m: String,
    l: String,
}

struct Data {
    settings: Value,
    phase: Phase,
    status: (String, String),
    engine: Option<Arc<Engine>>,
    parsed: Option<Parsed>,
    parsed_text: Option<String>,
    title: String,
    mirrors: Vec<String>,
    mirror_used: String,
    folder: Option<PathBuf>,
    owned: Option<(PathBuf, PathBuf)>, // (base, folder): the only folder this app may delete
    jobs_ver: i64,
    log: Vec<LogLine>,
    speed: f64,
    eta: f64,
    last_bytes: Option<u64>,
    last_tick: Instant,
    started: Instant,
    extract: (f64, String),
    extract_thread: Option<std::thread::JoinHandle<()>>,
    alert: Option<Alert>,
    missing: std::collections::HashSet<String>, // finished parts that disappeared (antivirus)
    ext_sets: Vec<Vec<String>>, // lower-case part names of each archive set, in extraction order
    extracted: bool,
    ext_deleted: bool,
    ext_files: Vec<(String, u64)>, // every file the archives produced
    ext_missing: std::collections::HashSet<String>, // of those, the ones that are gone
    files_ver: i64,
}

pub struct Inner {
    data: Mutex<Data>,
    extractor: Extractor,
    has_7z: bool,
}

#[derive(Clone)]
pub struct Shared(pub Arc<Inner>);

fn settings_dir() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."));
    base.join("FitGirlDownloader")
}

fn default_download_dir() -> String {
    for c in [r"D:\Downloads".to_string(), std::env::var("USERPROFILE").map(|p| format!(r"{p}\Downloads")).unwrap_or_default()] {
        if !c.is_empty() && Path::new(&c).is_dir() {
            return c;
        }
    }
    std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())
}

fn load_settings() -> Value {
    let mut s = json!({"dest": null, "mirror": AUTO, "connections": 16, "files": 2, "extract": true,
                       "delete_archives": true, "panel_height": 0});
    if let Ok(bytes) = std::fs::read(settings_dir().join("settings.json")) {
        if let Ok(Value::Object(saved)) = serde_json::from_slice::<Value>(&bytes) {
            for (k, v) in saved {
                s[k] = v;
            }
        }
    }
    if s["settings_version"].as_i64().unwrap_or(0) < 2 {
        s["connections"] = json!(16); // new default: use the host's full range of parallel connections
        s["settings_version"] = json!(2);
    }
    if s["dest"].as_str().unwrap_or("").is_empty() {
        s["dest"] = json!(default_download_dir());
    }
    s
}

impl Shared {
    pub fn new() -> Shared {
        let app_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let tool = extractor::find_tool(app_dir.as_deref());
        let has_7z = tool.is_some();
        let shared = Shared(Arc::new(Inner {
            data: Mutex::new(Data {
                settings: load_settings(),
                phase: Phase::Idle,
                status: ("Ready.".into(), "muted".into()),
                engine: None,
                parsed: None,
                parsed_text: None,
                title: String::new(),
                mirrors: vec![AUTO.into(), "FileKeeper".into(), "Pixeldrain".into()],
                mirror_used: "--".into(),
                folder: None,
                owned: None,
                jobs_ver: 0,
                log: Vec::new(),
                speed: 0.0,
                eta: 0.0,
                last_bytes: None,
                last_tick: Instant::now(),
                started: Instant::now(),
                extract: (0.0, String::new()),
                extract_thread: None,
                alert: None,
                missing: Default::default(),
                ext_sets: Vec::new(),
                extracted: false,
                ext_deleted: false,
                ext_files: Vec::new(),
                ext_missing: Default::default(),
                files_ver: 0,
            }),
            extractor: Extractor::new(tool),
            has_7z,
        }));
        if !has_7z {
            shared.log("7-Zip was not found, so automatic extraction is off. Install 7-Zip to enable it.", "warn");
        }
        shared
    }

    fn log(&self, msg: &str, level: &str) {
        self.0.data.lock().unwrap().log.push(LogLine {
            t: chrono::Local::now().format("%H:%M:%S").to_string(),
            m: msg.to_string(),
            l: level.to_string(),
        });
    }

    fn set_status(d: &mut Data, text: &str, kind: &str) {
        d.status = (text.to_string(), kind.to_string());
    }

    fn persist(d: &Data) {
        let dir = settings_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(bytes) = serde_json::to_vec_pretty(&d.settings) {
            let _ = std::fs::write(dir.join("settings.json"), bytes);
        }
    }

    fn log_fn(&self) -> LogFn {
        let me = self.clone();
        Arc::new(move |m: &str, l: &str| me.log(m, l))
    }

    /// True while a download or extraction is running: closing the window should hide it, not stop the work.
    pub fn is_busy(&self) -> bool {
        matches!(self.0.data.lock().unwrap().phase, Phase::Downloading | Phase::Extracting | Phase::Deleting)
    }

    /// Short text for the tray tooltip (Windows allows about 127 characters).
    pub fn tray_text(&self) -> String {
        let d = self.0.data.lock().unwrap();
        let line = match d.phase {
            Phase::Downloading => match &d.engine {
                Some(e) => {
                    let s = e.snapshot();
                    let pct = if s.total_bytes > 0 { s.done_bytes as f64 / s.total_bytes as f64 * 100.0 } else { 0.0 };
                    let mb = d.speed / 1048576.0;
                    format!("Downloading {}/{} parts, {:.0}%, {:.1} MB/s", s.files_done, s.files_total, pct, mb)
                }
                None => "Downloading".into(),
            },
            Phase::Extracting => format!("Extracting {:.0}%", d.extract.0),
            Phase::Analysing => "Reading the repack page".into(),
            Phase::Deleting => "Deleting".into(),
            Phase::Idle if d.alert.is_some() => "Files were removed by your antivirus".into(),
            Phase::Idle => d.status.0.clone(),
        };
        format!("FitGirl Downloader: {line}").chars().take(120).collect()
    }

    /// Called when the window closes: stop work cleanly, partial files keep their resume state.
    pub fn shutdown(&self) {
        let engine = self.0.data.lock().unwrap().engine.clone();
        if let Some(e) = engine {
            e.stop();
            let t = Instant::now();
            while !e.is_finished() && t.elapsed() < Duration::from_secs(4) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        self.0.extractor.cancel();
        Self::persist(&self.0.data.lock().unwrap());
    }

    fn active_index(d: &Data, sel: Option<usize>) -> usize {
        let Some(e) = &d.engine else { return 0 };
        if let Some(s) = sel {
            if s < e.jobs.len() {
                return s;
            }
        }
        if let Some(i) = e.jobs.iter().position(|j| matches!(j.status(), Status::Downloading | Status::Resolving)) {
            return i;
        }
        e.jobs.iter().rposition(|j| j.status() == Status::Done).unwrap_or(0)
    }

    fn start_download(&self, d: &mut Data) {
        let parsed = d.parsed.clone().expect("parsed");
        let mut mirror = d.settings["mirror"].as_str().unwrap_or(AUTO).to_string();
        if parsed.group(&mirror).is_none() {
            mirror = parsed.usable_hosts()[0].clone();
        }
        let items = parsed.group(&mirror).cloned().unwrap_or_default();
        d.mirror_used = mirror.clone();
        let base = PathBuf::from(d.settings["dest"].as_str().unwrap_or("."));
        let folder = base.join(safe_name(&parsed.title));
        if let Err(e) = std::fs::create_dir_all(&folder) {
            Self::set_status(d, &format!("Cannot create the folder: {e}"), "red");
            return;
        }
        d.folder = Some(folder.clone());
        d.owned = Some((base, folder.clone()));
        Self::persist(d);

        let conns = d.settings["connections"].as_u64().unwrap_or(8) as usize;
        let files = d.settings["files"].as_u64().unwrap_or(2) as usize;
        let resolver: Resolver = Arc::new(|item| Box::pin(async move { parser::resolve(&item).await }));
        let engine = Engine::new(items.clone(), Config::new(folder.clone(), conns, files), resolver, self.log_fn());
        d.engine = Some(engine.clone());
        d.missing.clear();
        d.alert = None;
        d.extracted = false;
        d.ext_sets.clear();
        d.ext_files.clear();
        d.ext_missing.clear();
        d.files_ver += 1;
        d.jobs_ver += 1;
        d.speed = 0.0;
        d.eta = 0.0;
        d.last_bytes = None;
        d.last_tick = Instant::now();
        d.started = Instant::now();
        d.phase = Phase::Downloading;
        Self::set_status(d, &format!("Downloading {} parts from {mirror}", items.len()), "text");
        d.log.push(LogLine {
            t: chrono::Local::now().format("%H:%M:%S").to_string(),
            m: format!("Downloading {} parts from {mirror} to {}", items.len(), folder.display()),
            l: "info".into(),
        });
        engine.start();
        let me = self.clone();
        tauri::async_runtime::spawn(async move { me.ticker(engine).await });
    }

    async fn ticker(&self, engine: Arc<Engine>) {
        let mut ticks = 0u32;
        loop {
            tokio::time::sleep(TICK).await;
            let mut d = self.0.data.lock().unwrap();
            if d.phase != Phase::Downloading || !d.engine.as_ref().map(|e| Arc::ptr_eq(e, &engine)).unwrap_or(false) {
                return;
            }
            ticks += 1;
            if ticks % 6 == 0 {
                self.check_parts(&mut d, &engine);
            }
            let snap = engine.snapshot();
            let now = Instant::now();
            let last = *d.last_bytes.get_or_insert(snap.done_bytes); // first tick: resumed bytes are not speed
            let dt = now.duration_since(d.last_tick).as_secs_f64().max(0.001);
            let inst = snap.done_bytes.saturating_sub(last) as f64 / dt;
            d.speed = if d.speed == 0.0 { inst } else { 0.8 * d.speed + 0.2 * inst };
            d.last_bytes = Some(snap.done_bytes);
            d.last_tick = now;
            d.eta = if snap.total_bytes > 0 && d.speed > 50.0 * 1024.0 {
                snap.total_bytes.saturating_sub(snap.done_bytes) as f64 / d.speed
            } else {
                0.0
            };
            if engine.is_finished() {
                self.engine_done(&mut d, &engine);
                return;
            }
        }
    }

    /// Finished parts that are gone or the wrong size on disk. Real-time protection removes flagged files.
    fn check_parts(&self, d: &mut Data, engine: &Arc<Engine>) {
        let Some(folder) = d.folder.clone() else { return };
        let mut changed = false;
        for j in &engine.jobs {
            if j.status() != Status::Done {
                continue;
            }
            let ok = std::fs::metadata(folder.join(j.name())).map(|m| m.is_file() && (j.size() == 0 || m.len() == j.size())).unwrap_or(false);
            if !ok && d.missing.insert(j.name()) {
                changed = true;
            }
        }
        if changed {
            let mut files: Vec<String> = d.missing.iter().cloned().collect();
            files.sort();
            let msg = format!("Windows Defender or another antivirus removed {} downloaded file(s).", files.len());
            d.log.push(LogLine { t: chrono::Local::now().format("%H:%M:%S").to_string(), m: msg.clone(), l: "warn".into() });
            d.alert = Some(Alert { kind: "download".into(), message: msg, files });
        }
    }

    fn engine_done(&self, d: &mut Data, engine: &Arc<Engine>) {
        d.speed = 0.0;
        d.eta = 0.0;
        let add = |d: &mut Data, m: String, l: &str| {
            d.log.push(LogLine { t: chrono::Local::now().format("%H:%M:%S").to_string(), m, l: l.into() })
        };
        if engine.is_stopped() {
            d.phase = Phase::Idle;
            Self::set_status(d, "Paused. Press Resume to carry on where it left off.", "amber");
            add(d, "Paused. Partial files are kept and will resume.".into(), "warn");
            return;
        }
        let failed: Vec<_> = engine.jobs.iter().filter(|j| j.status() == Status::Failed).collect();
        if !failed.is_empty() {
            d.phase = Phase::Idle;
            Self::set_status(
                d,
                &format!("{} of {} parts failed. Press Resume to retry just those, or pick another mirror.", failed.len(), engine.jobs.len()),
                "red",
            );
            let first = failed[0].error();
            add(d, format!("{} part(s) failed: {first}", failed.len()), "err");
            return;
        }
        self.check_parts(d, engine);
        if !d.missing.is_empty() {
            d.phase = Phase::Idle;
            let n = d.missing.len();
            Self::set_status(d, &format!("{n} downloaded file(s) were removed by your antivirus. Restore them, or press Resume to download them again."), "amber");
            return;
        }
        let secs = d.started.elapsed().as_secs();
        add(d, format!("All {} parts downloaded in {}m {:02}s.", engine.jobs.len(), secs / 60, secs % 60), "ok");
        let folder = d.folder.clone().unwrap_or_default();
        let wants = d.settings["extract"].as_bool().unwrap_or(true);
        if wants && self.0.has_7z && !extractor::archive_sets(&folder).is_empty() {
            self.start_extraction(d, folder);
        } else {
            d.phase = Phase::Idle;
            Self::set_status(d, &format!("Download complete: {}", folder.display()), "green");
        }
    }

    fn start_extraction(&self, d: &mut Data, folder: PathBuf) {
        d.phase = Phase::Extracting;
        d.alert = None;
        d.extracted = false;
        d.ext_files.clear();
        d.ext_missing.clear();
        d.files_ver += 1;
        d.ext_sets = extractor::archive_sets(&folder)
            .iter()
            .map(|s| s.parts.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).collect())
            .collect();
        d.extract = (0.0, String::new());
        Self::set_status(d, "Extracting...", "amber");
        let delete_after = d.settings["delete_archives"].as_bool().unwrap_or(true);
        let me = self.clone();
        d.extract_thread = Some(std::thread::spawn(move || {
            let progress = |pct: f64, text: &str| me.0.data.lock().unwrap().extract = (pct, text.to_string());
            let log = |m: &str, l: &str| me.log(m, l);
            let result = me.0.extractor.extract(&folder, delete_after, &progress, &log);
            let mut d = me.0.data.lock().unwrap();
            if d.phase == Phase::Deleting {
                return;
            }
            d.phase = Phase::Idle;
            match result {
                Ok(outcome) if !outcome.missing.is_empty() => {
                    d.extract = (100.0, String::new());
                    d.extracted = false;
                    d.ext_sets.clear();
                    d.ext_missing = outcome.missing.iter().cloned().collect();
                    d.ext_files = outcome.files.clone();
                    d.files_ver += 1;
                    let n = outcome.missing.len();
                    let example = outcome.missing.first().cloned().unwrap_or_default();
                    let msg = format!("Windows Defender or another antivirus removed {n} extracted file(s), for example {example}. The archives were kept so you can extract again.");
                    Self::set_status(&mut d, &format!("{n} extracted file(s) were removed by your antivirus. The archives were kept."), "amber");
                    d.log.push(LogLine { t: chrono::Local::now().format("%H:%M:%S").to_string(), m: msg.clone(), l: "warn".into() });
                    d.alert = Some(Alert { kind: "extract".into(), message: msg, files: outcome.missing });
                }
                Ok(outcome) => {
                    d.extract = (100.0, String::new());
                    d.ext_files = outcome.files.clone();
                    d.ext_missing.clear();
                    d.files_ver += 1;
                    d.extracted = true;
                    d.ext_deleted = delete_after;
                    let kind = if folder.join("setup.exe").exists() { "Ready. Run setup.exe in the folder to install." } else { "Extraction finished." };
                    Self::set_status(&mut d, kind, "green");
                    d.log.push(LogLine { t: chrono::Local::now().format("%H:%M:%S").to_string(), m: format!("Extracted {} archive set(s). {}", outcome.sets, folder.display()), l: "ok".into() });
                }
                Err(msg) => {
                    d.extracted = false;
                    d.ext_sets.clear();
                    Self::set_status(&mut d, &msg, "red");
                    d.log.push(LogLine { t: chrono::Local::now().format("%H:%M:%S").to_string(), m: msg, l: "err".into() });
                }
            }
        }));
    }
}

// ------------------------------------------------------------------ commands
#[tauri::command]
pub fn bootstrap(shared: State<'_, Shared>) -> Value {
    let d = shared.0.data.lock().unwrap();
    json!({"name": APP_NAME, "settings": d.settings, "has_7z": shared.0.has_7z, "auto": AUTO})
}

#[tauri::command]
pub fn save_settings(shared: State<'_, Shared>, data: Value) -> bool {
    let mut d = shared.0.data.lock().unwrap();
    for key in ["connections", "files", "panel_height"] {
        if let Some(n) = data.get(key).and_then(|v| v.as_i64()) {
            d.settings[key] = json!(n);
        }
    }
    for key in ["extract", "delete_archives"] {
        if let Some(b) = data.get(key).and_then(|v| v.as_bool()) {
            d.settings[key] = json!(b);
        }
    }
    for key in ["dest", "mirror"] {
        if let Some(s) = data.get(key).and_then(|v| v.as_str()) {
            d.settings[key] = json!(s);
        }
    }
    Shared::persist(&d);
    true
}

#[tauri::command]
pub fn paste(app: AppHandle) -> String {
    app.clipboard().read_text().unwrap_or_default().trim().to_string()
}

fn pick_folder(app: &AppHandle, start: &str) -> Option<PathBuf> {
    app.dialog().file().set_directory(start).blocking_pick_folder().and_then(|p| p.into_path().ok())
}

#[tauri::command]
pub async fn browse(app: AppHandle, shared: State<'_, Shared>) -> Result<Option<String>, String> {
    let start = shared.0.data.lock().unwrap().settings["dest"].as_str().unwrap_or("").to_string();
    let picked = tauri::async_runtime::spawn_blocking(move || pick_folder(&app, &start)).await.map_err(|e| e.to_string())?;
    Ok(picked.map(|p| {
        let path = p.to_string_lossy().to_string();
        shared.0.data.lock().unwrap().settings["dest"] = json!(path);
        Shared::persist(&shared.0.data.lock().unwrap());
        path
    }))
}

#[tauri::command]
pub fn open_folder(shared: State<'_, Shared>) {
    let d = shared.0.data.lock().unwrap();
    let target = d.folder.clone().filter(|f| f.is_dir()).unwrap_or_else(|| PathBuf::from(d.settings["dest"].as_str().unwrap_or(".")));
    let _ = std::process::Command::new("explorer").arg(target).spawn();
}

#[tauri::command]
pub fn get_state(shared: State<'_, Shared>, log_since: usize, sel: Option<usize>, ver: i64) -> Value {
    let d = shared.0.data.lock().unwrap();
    let mut counts = json!({"all": 0, "downloading": 0, "queued": 0, "completed": 0, "extracted": 0, "failed": 0, "warning": 0});
    let mut jobs = Vec::new();
    let mut names = Value::Null;
    let mut conn = Value::Null;
    let mut overall = json!({"pct": 0.0, "done": 0, "total": 0, "exact": true, "speed": d.speed, "eta": d.eta,
        "parts_done": 0, "parts_total": 0, "conns": 0, "mirror": d.mirror_used});
    let mut active = 0;
    if d.engine.is_none() && ver != d.jobs_ver {
        names = json!([]); // the list was cleared (new download or delete)
    }
    if let Some(e) = &d.engine {
        if ver != d.jobs_ver {
            names = json!(e.jobs.iter().map(|j| j.name()).collect::<Vec<_>>());
        }
        let snap = e.snapshot();
        let pct = if snap.total_bytes > 0 {
            snap.done_bytes as f64 / snap.total_bytes as f64 * 100.0
        } else {
            snap.files_done as f64 / snap.files_total.max(1) as f64 * 100.0
        };
        overall["pct"] = json!(pct.min(100.0));
        overall["done"] = json!(snap.done_bytes);
        overall["total"] = json!(snap.total_bytes);
        overall["exact"] = json!(snap.exact);
        overall["sizes_known"] = json!(snap.sizes_known);
        overall["parts_done"] = json!(snap.files_done);
        overall["parts_total"] = json!(snap.files_total);
        overall["conns"] = json!(snap.connections);
        for j in &e.jobs {
            let removed = d.missing.contains(&j.name());
            let kind = match j.status() {
                _ if removed => "warning",
                Status::Done => "completed",
                Status::Failed => "failed",
                Status::Downloading | Status::Resolving => "downloading",
                _ => "queued",
            };
            let status = match j.status() {
                _ if removed => "Removed after download".to_string(),
                Status::Failed => {
                    let err = j.error();
                    if err.is_empty() { "Failed".to_string() } else { format!("Failed: {err}") }
                }
                Status::Downloading if j.conns() > 0 => format!("Downloading, {} conn", j.conns()),
                Status::Downloading => "Downloading".into(),
                Status::Resolving => "Getting link".into(),
                Status::Done => "Completed".into(),
                other => other.label().into(),
            };
            // Extraction progress: rows of the archive set being unpacked, and sets already unpacked.
            let mut kind = kind.to_string();
            let mut status = status;
            let mut frac = Value::Null;
            if !removed {
                if let Some(si) = d.ext_sets.iter().position(|s| s.contains(&j.name().to_lowercase())) {
                    if d.phase == Phase::Extracting {
                        let n = d.ext_sets.len() as f64;
                        let pos = d.extract.0 / 100.0 * n;
                        let cur = (pos.floor() as usize).min(d.ext_sets.len() - 1);
                        if si < cur {
                            kind = "extracted".into();
                            status = "Extracted".into();
                        } else if si == cur {
                            let p = ((pos - cur as f64) * 100.0).clamp(0.0, 100.0);
                            kind = "extracting".into();
                            status = format!("Extracting {p:.0}%");
                            frac = json!(p / 100.0);
                        } else {
                            status = "Waiting to extract".into();
                        }
                    } else if d.extracted {
                        kind = "extracted".into();
                        status = if d.ext_deleted { "Extracted, archive deleted".into() } else { "Extracted".into() };
                    }
                }
            }
            let bucket = if kind == "extracting" { "extracted" } else { kind.as_str() };
            counts["all"] = json!(counts["all"].as_u64().unwrap() + 1);
            counts[bucket] = json!(counts[bucket].as_u64().unwrap() + 1);
            jobs.push(json!([j.size(), j.done(), kind, status, j.conns(), frac]));
        }
        active = Shared::active_index(&d, sel);
        if let Some(job) = e.jobs.get(active) {
            conn = json!({"index": active, "name": job.name(), "size": job.size(), "done": job.done(),
                "status": job.status().label(), "segs": job.view()});
        }
    }
    if d.phase == Phase::Extracting {
        overall["pct"] = json!(d.extract.0);
    }
    let log: Vec<Value> = d.log.iter().skip(log_since).map(|l| json!({"t": l.t, "m": l.m, "l": l.l})).collect();
    json!({
        "ver": d.jobs_ver, "names": names, "state": d.phase.name(), "status": [d.status.0, d.status.1],
        "title": d.title, "jobs": jobs, "counts": counts, "overall": overall, "active": active, "conn": conn,
        "log": log, "log_total": d.log.len(), "mirrors": d.mirrors,
        "can_delete": d.owned.as_ref().map(|(_, f)| f.is_dir()).unwrap_or(false),
        "extract_text": d.extract.1,
        "extracted": d.extracted,
        "setup": d.folder.as_ref().filter(|_| d.extracted && d.phase == Phase::Idle).map(|f| f.join("setup.exe")).filter(|p| p.is_file()).map(|p| p.to_string_lossy().to_string()),
        "alert": d.alert.as_ref().map(|a| json!({"kind": a.kind, "message": a.message, "files": a.files,
            "can_fix": a.kind != "extract" || d.folder.as_ref().map(|f| !extractor::archive_sets(f).is_empty()).unwrap_or(false)})),
        "files": {"ver": d.files_ver, "total": d.ext_files.len(), "size": d.ext_files.iter().map(|f| f.1).sum::<u64>(), "missing": d.ext_missing.len()},
    })
}

#[tauri::command]
pub async fn start(shared: State<'_, Shared>, text: String) -> Result<(), String> {
    let text = text.trim().to_string();
    {
        let mut d = shared.0.data.lock().unwrap();
        if d.phase != Phase::Idle {
            return Ok(());
        }
        if d.extracted && (text.is_empty() || d.parsed_text.as_deref() == Some(text.as_str())) {
            Shared::set_status(&mut d, "Already extracted. Use New download for another game.", "green");
            return Ok(());
        }
        if text.is_empty() {
            if d.parsed.is_some() {
                // Resume after a pause with the box cleared: carry on with the loaded game.
                let me = shared.inner().clone();
                me.start_download(&mut d);
            } else {
                Shared::set_status(&mut d, "Paste a FitGirl repack link first.", "amber");
            }
            return Ok(());
        }
        if d.parsed.is_some() && d.parsed_text.as_deref() == Some(text.as_str()) {
            let me = shared.inner().clone();
            me.start_download(&mut d);
            return Ok(());
        }
        d.phase = Phase::Analysing;
        Shared::set_status(&mut d, "Reading the repack page...", "muted");
    }
    let me = shared.inner().clone();
    tauri::async_runtime::spawn(async move {
        let result = parser::parse_input(&parser::http_client(), &text).await;
        let mut d = me.0.data.lock().unwrap();
        d.phase = Phase::Idle;
        match result {
            Err(e) => {
                Shared::set_status(&mut d, &e, "red");
                d.log.push(LogLine { t: chrono::Local::now().format("%H:%M:%S").to_string(), m: e, l: "err".into() });
            }
            Ok(parsed) => {
                let usable = parsed.usable_hosts();
                let now = || chrono::Local::now().format("%H:%M:%S").to_string();
                if usable.is_empty() {
                    let found: Vec<_> = parsed.groups.iter().map(|(h, _)| h.clone()).collect();
                    let msg = format!(
                        "No mirror on this page can be downloaded without a browser (found: {}).",
                        if found.is_empty() { "none".into() } else { found.join(", ") }
                    );
                    Shared::set_status(&mut d, &msg, "red");
                    d.log.push(LogLine { t: now(), m: msg, l: "err".into() });
                    return;
                }
                d.mirrors = std::iter::once(AUTO.to_string()).chain(usable.iter().cloned()).collect();
                let keep = d.settings["mirror"].as_str().unwrap_or(AUTO).to_string();
                if keep != AUTO && !usable.contains(&keep) {
                    d.log.push(LogLine { t: now(), m: format!("{keep} is not on this page, using {} instead.", usable[0]), l: "warn".into() });
                    d.settings["mirror"] = json!(AUTO);
                }
                let summary: Vec<String> = usable.iter().map(|h| format!("{h} ({} parts)", parsed.group(h).map(|v| v.len()).unwrap_or(0))).collect();
                d.log.push(LogLine { t: now(), m: format!("{}: {}", parsed.title, summary.join(", ")), l: "info".into() });
                let skipped: Vec<_> = parsed.groups.iter().map(|(h, _)| h.clone()).filter(|h| !usable.contains(h) && !h.contains("Paste")).collect();
                if !skipped.is_empty() {
                    d.log.push(LogLine { t: now(), m: format!("Not usable without a browser: {}", skipped.join(", ")), l: "info".into() });
                }
                d.title = parsed.title.clone();
                d.parsed = Some(parsed);
                d.parsed_text = Some(text);
                me.start_download(&mut d);
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn stop(shared: State<'_, Shared>) {
    let mut d = shared.0.data.lock().unwrap();
    match d.phase {
        Phase::Downloading => {
            Shared::set_status(&mut d, "Pausing. Progress is saved.", "amber");
            if let Some(e) = &d.engine {
                e.stop();
            }
        }
        Phase::Extracting => shared.0.extractor.cancel(),
        _ => {}
    }
}

#[tauri::command]
pub async fn extract_now(app: AppHandle, shared: State<'_, Shared>) -> Result<(), String> {
    let (mut folder, start) = {
        let d = shared.0.data.lock().unwrap();
        if d.phase != Phase::Idle {
            return Ok(());
        }
        (d.folder.clone().filter(|f| f.is_dir()), d.settings["dest"].as_str().unwrap_or("").to_string())
    };
    if folder.as_ref().map(|f| extractor::archive_sets(f).is_empty()).unwrap_or(true) {
        let app2 = app.clone();
        folder = tauri::async_runtime::spawn_blocking(move || pick_folder(&app2, &start)).await.map_err(|e| e.to_string())?;
    }
    let Some(folder) = folder else { return Ok(()) };
    let me = shared.inner().clone();
    let mut d = me.0.data.lock().unwrap();
    if !me.0.has_7z {
        Shared::set_status(&mut d, "7-Zip was not found. Install 7-Zip to extract archives.", "red");
    } else if extractor::archive_sets(&folder).is_empty() {
        Shared::set_status(&mut d, "No archives to extract in that folder.", "amber");
    } else {
        d.folder = Some(folder.clone());
        me.start_extraction(&mut d, folder);
    }
    Ok(())
}

/// Clears the finished or stopped download from the window so the next link starts clean. Files stay on disk.
#[tauri::command]
pub fn new_download(shared: State<'_, Shared>) -> bool {
    let mut d = shared.0.data.lock().unwrap();
    if d.phase != Phase::Idle {
        return false;
    }
    d.engine = None;
    d.jobs_ver += 1;
    d.parsed = None;
    d.parsed_text = None;
    d.owned = None;
    d.folder = None;
    d.alert = None;
    d.missing.clear();
    d.extracted = false;
    d.ext_sets.clear();
    d.ext_files.clear();
    d.ext_missing.clear();
    d.files_ver += 1;
    d.title.clear();
    d.mirror_used = "--".into();
    d.speed = 0.0;
    d.eta = 0.0;
    d.extract = (0.0, String::new());
    Shared::set_status(&mut d, "Ready.", "muted");
    true
}

/// Starts the game's installer the way Explorer would, so Windows shows its administrator prompt.
/// Only the setup.exe of the game this window just extracted can be started.
#[tauri::command]
pub fn run_setup(shared: State<'_, Shared>) -> bool {
    let (path, dir) = {
        let d = shared.0.data.lock().unwrap();
        match &d.folder {
            Some(f) if d.extracted && f.join("setup.exe").is_file() => (f.join("setup.exe"), f.clone()),
            _ => return false,
        }
    };
    shell_open(&path, &dir)
}

#[cfg(windows)]
fn shell_open(path: &Path, dir: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, file, cwd) = (wide(std::ffi::OsStr::new("open")), wide(path.as_os_str()), wide(dir.as_os_str()));
    // ShellExecute returns a value greater than 32 on success
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), cwd.as_ptr(), SW_SHOWNORMAL) };
    r as isize > 32
}

#[cfg(not(windows))]
fn shell_open(path: &Path, _dir: &Path) -> bool {
    std::process::Command::new(path).spawn().is_ok()
}

/// Shows the window (it may be hidden in the tray) so a finished game is not missed.
#[tauri::command]
pub fn bring_to_front(app: AppHandle) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Name, version and where the project lives, for the About dialog.
#[tauri::command]
pub fn app_info(shared: State<'_, Shared>) -> Value {
    json!({"name": APP_NAME, "version": VERSION, "url": PROJECT_URL, "has_7z": shared.0.has_7z})
}

/// Asks GitHub for the latest release. Nothing is downloaded: the page shows the result and links.
#[tauri::command]
pub async fn check_updates() -> Value {
    match fgd_core::updates::latest(REPO, VERSION).await {
        Ok(r) if fgd_core::updates::is_newer(&r.version, VERSION) => json!({"status": "available", "current": VERSION,
            "latest": r.version, "url": r.url, "installer": r.installer, "notes": r.notes, "published": r.published}),
        Ok(r) => json!({"status": "current", "current": VERSION, "latest": r.version, "url": r.url}),
        Err(e) => json!({"status": "error", "current": VERSION, "message": e}),
    }
}

/// Opens a page of this project in the default browser. Only the project's own GitHub pages are allowed,
/// so nothing the page or a release note contains can make the app open another address.
#[tauri::command]
pub fn open_project_page(url: String) -> bool {
    let allowed = url == PROJECT_URL || url.starts_with(&format!("{PROJECT_URL}/"));
    if !allowed || url.contains(['"', ' ', '\n']) {
        return false;
    }
    std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &url]).spawn().is_ok()
}

/// Every file the archives produced, missing ones first: [path, size, present].
#[tauri::command]
pub fn get_files(shared: State<'_, Shared>) -> Value {
    let d = shared.0.data.lock().unwrap();
    let mut rows: Vec<(String, u64, bool)> = d.ext_files.iter().map(|(p, s)| (p.clone(), *s, !d.ext_missing.contains(p))).collect();
    rows.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    Value::Array(rows.into_iter().map(|(p, s, ok)| json!([p, s, ok])).collect())
}

/// Looks again at the extracted files: real-time protection often removes a flagged file some time after
/// it was written, for example when the game is first run.
#[tauri::command]
pub fn recheck_files(shared: State<'_, Shared>) -> bool {
    let (folder, files) = {
        let d = shared.0.data.lock().unwrap();
        match &d.folder {
            Some(f) if !d.ext_files.is_empty() && d.phase == Phase::Idle => (f.clone(), d.ext_files.clone()),
            _ => return false,
        }
    };
    let missing: std::collections::HashSet<String> = extractor::verify(&folder, &files).into_iter().collect();
    let mut d = shared.0.data.lock().unwrap();
    if missing == d.ext_missing {
        return false;
    }
    let newly = missing.difference(&d.ext_missing).count();
    d.ext_missing = missing.clone();
    d.files_ver += 1;
    let now = chrono::Local::now().format("%H:%M:%S").to_string();
    if missing.is_empty() {
        if d.alert.as_ref().map(|a| a.kind == "extract").unwrap_or(false) {
            d.alert = None;
        }
        d.log.push(LogLine { t: now, m: "All extracted files are back.".into(), l: "ok".into() });
    } else if newly > 0 {
        let mut names: Vec<String> = missing.into_iter().collect();
        names.sort();
        let msg = format!("Windows Defender or another antivirus removed {} extracted file(s), for example {}.", names.len(), names[0]);
        d.log.push(LogLine { t: now, m: msg.clone(), l: "warn".into() });
        d.alert = Some(Alert { kind: "extract".into(), message: msg, files: names });
    }
    true
}

/// Opens Windows Security at Virus and threat protection, where Protection history can restore a file.
#[tauri::command]
pub fn open_security() {
    let _ = std::process::Command::new("cmd").args(["/c", "start", "", "windowsdefender://threat/"]).spawn();
}

#[tauri::command]
pub fn clear_alert(shared: State<'_, Shared>) {
    let mut d = shared.0.data.lock().unwrap();
    d.alert = None;
}

#[tauri::command]
pub fn delete_info(shared: State<'_, Shared>) -> Value {
    let d = shared.0.data.lock().unwrap();
    delete_info_for(&d)
}

fn delete_info_for(d: &Data) -> Value {
    let Some((base, folder)) = &d.owned else { return json!({"error": "Nothing to delete."}) };
    if d.phase == Phase::Deleting || !folder.is_dir() || folder.as_os_str().len() <= 3 || folder.parent() != Some(base.as_path()) {
        return json!({"error": "Nothing to delete."}); // only ever the game folder directly inside the download folder
    }
    let (mut files, mut size) = (0u64, 0u64);
    let mut stack = vec![folder.clone()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                match e.metadata() {
                    Ok(m) if m.is_dir() => stack.push(e.path()),
                    Ok(m) => {
                        files += 1;
                        size += m.len();
                    }
                    _ => {}
                }
            }
        }
    }
    json!({"path": folder.to_string_lossy(), "files": files, "size": format_bytes(size),
           "running": matches!(d.phase, Phase::Downloading | Phase::Extracting)})
}

#[tauri::command]
pub fn delete_files(shared: State<'_, Shared>) -> bool {
    let me = shared.inner().clone();
    let (engine, extract_thread, folder) = {
        let mut d = me.0.data.lock().unwrap();
        let info = delete_info_for(&d);
        if info.get("error").is_some() {
            return false;
        }
        d.phase = Phase::Deleting;
        Shared::set_status(&mut d, "Deleting...", "amber");
        (d.engine.clone(), d.extract_thread.take(), PathBuf::from(info["path"].as_str().unwrap()))
    };
    std::thread::spawn(move || {
        if let Some(e) = &engine {
            if !e.is_finished() {
                e.stop();
                let t = Instant::now();
                while !e.is_finished() && t.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        me.0.extractor.cancel();
        if let Some(t) = extract_thread {
            let _ = t.join();
        }
        let mut error = None;
        for _ in 0..6 {
            match std::fs::remove_dir_all(&folder) {
                Ok(()) => {
                    error = None;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    error = None;
                    break;
                }
                Err(e) => {
                    error = Some(e.to_string());
                    std::thread::sleep(Duration::from_millis(700));
                }
            }
        }
        let mut d = me.0.data.lock().unwrap();
        d.engine = None;
        d.jobs_ver += 1;
        d.parsed = None;
        d.parsed_text = None; // next Download reads the page again
        d.speed = 0.0;
        d.eta = 0.0;
        d.extract = (0.0, String::new());
        d.title.clear();
        d.alert = None;
        d.missing.clear();
        d.extracted = false;
        d.ext_sets.clear();
        d.ext_files.clear();
        d.ext_missing.clear();
        d.files_ver += 1;
        d.mirror_used = "--".into();
        d.phase = Phase::Idle;
        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        match error {
            Some(e) => {
                Shared::set_status(&mut d, &format!("Could not delete everything: {e}"), "red");
                d.log.push(LogLine { t: now, m: format!("Delete failed for {}: {e}", folder.display()), l: "err".into() });
            }
            None => {
                d.owned = None;
                d.folder = None;
                Shared::set_status(&mut d, "Deleted the download folder.", "muted");
                d.log.push(LogLine { t: now, m: format!("Deleted {}", folder.display()), l: "warn".into() });
            }
        }
    });
    true
}
