//! Segmented downloader: several files at once, several connections per file.
//!
//! Each file is split into byte ranges fetched in parallel into `<name>.part`. Progress is kept in
//! `<name>.part.json`, so a stopped or crashed download resumes where it left off. A connection that runs out
//! of work takes over half of the largest unfinished range, so a slow connection never holds a file back.
//! Expired links are re-resolved through the resolver and the transfer carries on.
//!
//! Nothing is accepted on trust: the first bytes of every file are checked, so an ads page or an HTML error
//! served in place of the archive fails the part instead of being saved as a broken `.rar`.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::parser::{referer_for, Item};
use crate::USER_AGENT;

const SAVE_EVERY: Duration = Duration::from_secs(2);
const WORKER_TRIES: u32 = 6;
const EXPIRED: [u16; 4] = [401, 403, 404, 410];

static NAME_EXT_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\.[A-Za-z0-9]{2,4}$").unwrap());
static DISPOSITION_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)filename\*?=(?:UTF-8'')?"?([^";]+)"?"#).unwrap());
static TOTAL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"/(\d+)\s*$").unwrap());
static RANGE_START_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)bytes\s+(\d+)-").unwrap());

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Status {
    Queued,
    Resolving,
    Downloading,
    Done,
    Failed,
    Stopped,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Queued => "Queued",
            Status::Resolving => "Getting link",
            Status::Downloading => "Downloading",
            Status::Done => "Done",
            Status::Failed => "Failed",
            Status::Stopped => "Stopped",
        }
    }
}

enum Fail {
    /// The user stopped the engine.
    Stopped,
    /// This file cannot be downloaded; the message is shown to the user.
    Fatal(String),
    /// Transient problem; the range is released and tried again.
    Retry(String),
}

#[derive(Clone, Debug)]
pub struct Seg {
    pub start: u64,
    pub end: u64, // exclusive
    pub pos: u64,
    pub owned: bool,
}

impl Seg {
    fn left(&self) -> u64 {
        self.end.saturating_sub(self.pos)
    }
}

/// One connection range as the UI sees it.
#[derive(Clone, Debug, Serialize)]
pub struct View(pub u64, pub u64, pub u64, pub bool);

struct JobInner {
    name: String,
    size: u64,
    status: Status,
    error: String,
    segments: Vec<Seg>,
    fatal: bool,
    last_error: String,
}

pub struct Job {
    pub item: Item,
    inner: Mutex<JobInner>,
    url: tokio::sync::Mutex<Option<String>>,
    done: AtomicU64,
    conns: AtomicUsize,
}

impl Job {
    fn new(item: Item) -> Self {
        let name = if item.filename.is_empty() { "fitgirl_part.bin".to_string() } else { item.filename.clone() };
        Job {
            url: tokio::sync::Mutex::new(item.direct.clone()),
            inner: Mutex::new(JobInner {
                name,
                size: 0,
                status: Status::Queued,
                error: String::new(),
                segments: Vec::new(),
                fatal: false,
                last_error: String::new(),
            }),
            item,
            done: AtomicU64::new(0),
            conns: AtomicUsize::new(0),
        }
    }
    pub fn name(&self) -> String {
        self.inner.lock().unwrap().name.clone()
    }
    pub fn size(&self) -> u64 {
        self.inner.lock().unwrap().size
    }
    pub fn status(&self) -> Status {
        self.inner.lock().unwrap().status
    }
    pub fn error(&self) -> String {
        self.inner.lock().unwrap().error.clone()
    }
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }
    pub fn conns(&self) -> usize {
        self.conns.load(Ordering::Relaxed)
    }
    fn set_status(&self, s: Status) {
        self.inner.lock().unwrap().status = s;
    }
    fn set_error(&self, e: &str) {
        self.inner.lock().unwrap().error = e.to_string();
    }
    fn set_size(&self, n: u64) {
        self.inner.lock().unwrap().size = n;
    }
    fn fatal(&self) -> bool {
        self.inner.lock().unwrap().fatal
    }
    fn fail_all(&self, msg: String) {
        let mut g = self.inner.lock().unwrap();
        g.last_error = msg;
        g.fatal = true;
    }
    fn set_last_error(&self, msg: String) {
        self.inner.lock().unwrap().last_error = msg;
    }

    /// Snapshot for the UI: per connection range `(start, position, end, active)`, by start.
    pub fn view(&self) -> Vec<View> {
        let g = self.inner.lock().unwrap();
        let mut out: Vec<View> = g.segments.iter().map(|s| View(s.start, s.pos, s.end, s.owned)).collect();
        if out.is_empty() && g.size > 0 {
            let pos = if g.status == Status::Done { g.size } else { self.done() };
            out.push(View(0, pos, g.size, g.status == Status::Downloading && self.conns() > 0));
        }
        out.sort_by_key(|v| v.0);
        out
    }
}

pub type ResolveFuture = Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;
pub type Resolver = Arc<dyn Fn(Item) -> ResolveFuture + Send + Sync>;
pub type LogFn = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Clone)]
pub struct Config {
    pub dest_dir: PathBuf,
    pub connections: usize,
    pub parallel_files: usize,
    /// Ranges smaller than this are not split further.
    pub min_split: u64,
    /// Whole-file attempts; each one resumes from the saved state.
    pub file_rounds: u32,
}

impl Config {
    pub fn new(dest_dir: PathBuf, connections: usize, parallel_files: usize) -> Self {
        Config {
            dest_dir,
            connections: connections.max(1),
            parallel_files: parallel_files.max(1),
            min_split: 4 * 1024 * 1024,
            file_rounds: 3,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Snapshot {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub exact: bool,
    pub files_done: usize,
    pub files_failed: usize,
    pub files_total: usize,
    pub connections: usize,
    /// Parts whose real size is known.
    pub sizes_known: usize,
}

pub struct Engine {
    pub jobs: Vec<Arc<Job>>,
    cfg: Config,
    resolver: Resolver,
    client: Client,
    log: LogFn,
    stop_tx: watch::Sender<bool>,
    finished: AtomicBool,
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn state_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part.json");
    PathBuf::from(s)
}

fn looks_like_html(head: &[u8]) -> bool {
    let head = &head[..head.len().min(24)];
    let start = head.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(head.len());
    let text = String::from_utf8_lossy(&head[start..]).to_lowercase();
    ["<!doctype", "<html", "<head", "<?xml", "<body", "<script"].iter().any(|p| text.starts_with(p))
}

/// Reject web pages and, for known archive types, anything without the right magic bytes.
fn check_signature(name: &str, head: &[u8]) -> Result<(), Fail> {
    if looks_like_html(head) {
        return Err(Fail::Fatal("the host sent a web page instead of the file".into()));
    }
    let low = name.to_lowercase();
    if low.ends_with(".rar") && head.len() >= 4 && !head.starts_with(b"Rar!") {
        return Err(Fail::Fatal("the host sent data that is not a RAR archive".into()));
    }
    if low.ends_with(".7z") && head.len() >= 2 && !head.starts_with(b"7z") {
        return Err(Fail::Fatal("the host sent data that is not a 7z archive".into()));
    }
    if low.ends_with(".zip") && head.len() >= 2 && !head.starts_with(b"PK") {
        return Err(Fail::Fatal("the host sent data that is not a ZIP archive".into()));
    }
    Ok(())
}

#[cfg(windows)]
fn write_at(f: &std::fs::File, buf: &[u8], off: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_write(f, buf, off)
}
#[cfg(unix)]
fn write_at(f: &std::fs::File, buf: &[u8], off: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(f, buf, off)
}

fn write_all_at(f: &std::fs::File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = write_at(f, buf, off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct SavedState {
    size: u64,
    segments: Vec<(u64, u64, u64)>,
}

impl Engine {
    pub fn new(items: Vec<Item>, cfg: Config, resolver: Resolver, log: LogFn) -> Arc<Self> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .http1_only() // separate TCP connections, so parallel ranges really are parallel
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(40))
            .pool_max_idle_per_host(64)
            .build()
            .expect("http client");
        let (stop_tx, _) = watch::channel(false);
        Arc::new(Engine {
            jobs: items.into_iter().map(|i| Arc::new(Job::new(i))).collect(),
            cfg,
            resolver,
            client,
            log,
            stop_tx,
            finished: AtomicBool::new(false),
        })
    }

    // ---------------------------------------------------------------- control
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            let _ = std::fs::create_dir_all(&me.cfg.dest_dir);
            me.run().await;
            me.finished.store(true, Ordering::SeqCst);
        });
        // Measure every part up front so the overall total is exact long before the last part starts.
        let scan = self.clone();
        tokio::spawn(async move { scan.measure_sizes().await });
    }

    /// Reads each part's real size from the host (a 16-byte ranged request reveals the total) with ten
    /// requests at a time. Failures are ignored here: the download itself reports them with the reason.
    async fn measure_sizes(self: &Arc<Self>) {
        let gate = Arc::new(Semaphore::new(10));
        let mut set = JoinSet::new();
        for job in self.jobs.iter().cloned() {
            let (me, gate) = (self.clone(), gate.clone());
            set.spawn(async move {
                let Ok(_permit) = gate.acquire_owned().await else { return };
                if me.is_stopped() || me.is_finished() || job.size() > 0 {
                    return;
                }
                let path = me.job_path(&job);
                if path.is_file() && !part_path(&path).exists() {
                    // finished in an earlier session: the size is on disk, no request needed
                    if let Ok(meta) = std::fs::metadata(&path) {
                        job.set_size(meta.len());
                    }
                    return;
                }
                if let Ok((size, _)) = me.probe_n(&job, 2).await {
                    if size > 0 && job.size() == 0 {
                        job.set_size(size);
                    }
                }
            });
        }
        while set.join_next().await.is_some() {}
    }

    /// Stop quickly; partial files keep their resume state.
    pub fn stop(&self) {
        self.stop_tx.send_replace(true);
    }

    pub fn is_stopped(&self) -> bool {
        *self.stop_tx.borrow()
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    pub fn ok(&self) -> bool {
        self.jobs.iter().all(|j| j.status() == Status::Done)
    }

    pub fn snapshot(&self) -> Snapshot {
        let known: Vec<u64> = self.jobs.iter().map(|j| j.size()).filter(|s| *s > 0).collect();
        let unknown = self.jobs.len() - known.len();
        let sum: u64 = known.iter().sum();
        let avg = if known.is_empty() { 0 } else { sum / known.len() as u64 };
        let statuses: Vec<Status> = self.jobs.iter().map(|j| j.status()).collect();
        Snapshot {
            done_bytes: self.jobs.iter().map(|j| j.done()).sum(),
            total_bytes: sum + avg * unknown as u64,
            exact: unknown == 0,
            files_done: statuses.iter().filter(|s| **s == Status::Done).count(),
            files_failed: statuses.iter().filter(|s| **s == Status::Failed).count(),
            files_total: self.jobs.len(),
            connections: self.jobs.iter().map(|j| j.conns()).sum(),
            sizes_known: known.len(),
        }
    }

    async fn wait_stop(&self) {
        let mut rx = self.stop_tx.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }

    /// Sleeps; returns true if the engine was stopped meanwhile.
    async fn sleep_stop(&self, d: Duration) -> bool {
        if self.is_stopped() {
            return true;
        }
        tokio::select! { _ = tokio::time::sleep(d) => false, _ = self.wait_stop() => true }
    }

    fn say(&self, msg: &str, level: &str) {
        (self.log)(msg, level);
    }

    // -------------------------------------------------------------------- run
    async fn run(self: &Arc<Self>) {
        let mut pending: Vec<Arc<Job>> = self.jobs.clone();
        for round in 0..self.cfg.file_rounds {
            if round > 0 {
                self.say(
                    &format!("Retrying {} failed part(s), attempt {} of {}.", pending.len(), round + 1, self.cfg.file_rounds),
                    "warn",
                );
                if self.sleep_stop(Duration::from_secs(5 * round as u64)).await {
                    break;
                }
            }
            let gate = Arc::new(Semaphore::new(self.cfg.parallel_files));
            let mut set = JoinSet::new();
            for job in pending.iter().cloned() {
                // Take the slot here, not inside the task, so parts start strictly in order.
                let Ok(permit) = gate.clone().acquire_owned().await else { break };
                if self.is_stopped() {
                    break;
                }
                let me = self.clone();
                set.spawn(async move {
                    let _permit = permit;
                    me.download_file(job).await;
                });
            }
            while set.join_next().await.is_some() {}
            pending = self.jobs.iter().filter(|j| j.status() == Status::Failed).cloned().collect();
            if pending.is_empty() || self.is_stopped() {
                break;
            }
        }
    }

    fn job_path(&self, job: &Job) -> PathBuf {
        self.cfg.dest_dir.join(job.name())
    }

    async fn download_file(self: &Arc<Self>, job: Arc<Job>) {
        if self.is_stopped() {
            if job.status() != Status::Done {
                job.set_status(Status::Stopped);
            }
            return;
        }
        job.set_error("");
        let path = self.job_path(&job);
        if path.is_file() && !part_path(&path).exists() {
            if let Ok(meta) = std::fs::metadata(&path) {
                if meta.len() > 0 {
                    job.set_size(meta.len());
                    job.done.store(meta.len(), Ordering::Relaxed); // finished in an earlier session
                    job.set_status(Status::Done);
                    return;
                }
            }
        }
        job.set_status(Status::Resolving);
        match self.run_file(&job).await {
            Ok(()) => {
                job.set_status(Status::Done);
                self.say(&format!("Finished {}", job.name()), "ok");
            }
            Err(Fail::Stopped) => job.set_status(Status::Stopped),
            Err(Fail::Fatal(m)) | Err(Fail::Retry(m)) => {
                if self.is_stopped() {
                    job.set_status(Status::Stopped);
                    return;
                }
                job.set_status(Status::Failed);
                job.set_error(&m);
                self.say(&format!("{}: {}", job.name(), m), "err");
            }
        }
    }

    async fn run_file(self: &Arc<Self>, job: &Arc<Job>) -> Result<(), Fail> {
        let (size, ranged) = self.probe(job).await?;
        job.set_size(size);
        job.set_status(Status::Downloading);
        if ranged && size > 0 {
            self.download_ranged(job).await
        } else {
            self.download_stream(job).await
        }
    }

    // --------------------------------------------------------------- requests
    async fn get(&self, url: &str, range: Option<&str>) -> Result<reqwest::Response, reqwest::Error> {
        let mut req = self
            .client
            .get(url)
            .header("Accept", "*/*")
            .header("Accept-Encoding", "identity")
            .header("Referer", referer_for(url));
        if let Some(r) = range {
            req = req.header("Range", r);
        }
        req.send().await
    }

    /// Direct URL for the job. `stale` is a URL that just failed: fetch a fresh one, but only once even if
    /// several connections report the same dead link at the same time.
    async fn resolve(&self, job: &Job, stale: Option<&str>) -> Result<String, Fail> {
        let mut guard = job.url.lock().await;
        if let Some(u) = guard.as_ref() {
            if Some(u.as_str()) != stale {
                return Ok(u.clone());
            }
        }
        let url = (self.resolver)(job.item.clone()).await.map_err(|e| {
            Fail::Fatal(if e.is_empty() { "could not get a download link".to_string() } else { e })
        })?;
        if stale.is_some() {
            self.say(&format!("Refreshed the link for {}.", job.name()), "info");
        }
        *guard = Some(url.clone());
        Ok(url)
    }

    /// Ask for the first bytes. Returns (size or 0, supports ranges).
    async fn probe(&self, job: &Arc<Job>) -> Result<(u64, bool), Fail> {
        self.probe_n(job, 5).await
    }

    async fn probe_n(&self, job: &Arc<Job>, attempts: u32) -> Result<(u64, bool), Fail> {
        let mut last = "no answer from the host".to_string();
        for attempt in 0..attempts {
            if attempt > 0 && self.sleep_stop(Duration::from_secs(2u64.pow(attempt).min(20))).await {
                return Err(Fail::Stopped);
            }
            if self.is_stopped() {
                return Err(Fail::Stopped);
            }
            let url = self.resolve(job, None).await?;
            let resp = match self.get(&url, Some("bytes=0-15")).await {
                Ok(r) => r,
                Err(e) => {
                    last = format!("connection problem ({})", classify(&e));
                    continue;
                }
            };
            let status = resp.status().as_u16();
            if EXPIRED.contains(&status) {
                last = format!("host answered HTTP {status}");
                self.resolve(job, Some(&url)).await?;
                continue;
            }
            if status != 200 && status != 206 {
                last = format!("host answered HTTP {status}");
                continue;
            }
            let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let ctype = header("content-type").to_lowercase();
            let disposition = header("content-disposition");
            let content_range = header("content-range");
            let length = resp.content_length().unwrap_or(0);
            let mut resp = resp;
            let head = match tokio::time::timeout(Duration::from_secs(30), resp.chunk()).await {
                Ok(Ok(Some(c))) => c,
                Ok(Ok(None)) => Default::default(),
                Ok(Err(e)) => {
                    last = format!("connection problem ({})", classify(&e));
                    continue;
                }
                Err(_) => {
                    last = "connection problem (timeout)".into();
                    continue;
                }
            };
            if ctype.contains("text/html") {
                return Err(Fail::Fatal("the host sent a web page instead of the file".into()));
            }
            self.adopt_server_name(job, &disposition);
            check_signature(&job.name(), &head)?;
            if status == 206 {
                if let Some(c) = TOTAL_RE.captures(&content_range) {
                    return Ok((c[1].parse().unwrap_or(0), true));
                }
                last = "host sent a broken Content-Range".into();
                continue;
            }
            return Ok((length, false));
        }
        Err(Fail::Fatal(last))
    }

    /// Use the server's file name when the link itself did not carry a usable one.
    fn adopt_server_name(&self, job: &Job, disposition: &str) {
        let current = job.name();
        if NAME_EXT_RE.is_match(&current) && current != "fitgirl_part.bin" {
            return;
        }
        if let Some(c) = DISPOSITION_RE.captures(disposition) {
            let decoded = percent_encoding::percent_decode_str(&c[1]).decode_utf8_lossy().to_string();
            let name: String = decoded.chars().map(|ch| if "<>:\"/\\|?*".contains(ch) { '_' } else { ch }).collect();
            let name = name.trim().to_string();
            if !name.is_empty() {
                job.inner.lock().unwrap().name = name;
            }
        }
    }

    // ---------------------------------------------------------- ranged download
    fn load_state(&self, state: &Path, part: &Path, size: u64) -> Option<Vec<Seg>> {
        let saved: SavedState = serde_json::from_slice(&std::fs::read(state).ok()?).ok()?;
        if saved.size != size || std::fs::metadata(part).ok()?.len() != size {
            return None;
        }
        let mut segs: Vec<Seg> = Vec::new();
        for (s, e, p) in saved.segments {
            if !(s <= p && p <= e && e <= size) {
                return None;
            }
            segs.push(Seg { start: s, end: e, pos: p, owned: false });
        }
        segs.sort_by_key(|s| s.start);
        let mut pos = 0;
        for s in &segs {
            if s.start != pos {
                return None; // must tile the file exactly
            }
            pos = s.end;
        }
        (pos == size).then_some(segs)
    }

    fn save_state(&self, job: &Job, state: &Path) {
        let (size, segments) = {
            let g = job.inner.lock().unwrap();
            (g.size, g.segments.iter().map(|s| (s.start, s.end, s.pos)).collect::<Vec<_>>())
        };
        let tmp = state.with_extension("json.tmp");
        if let Ok(bytes) = serde_json::to_vec(&SavedState { size, segments }) {
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, state);
            }
        }
    }

    async fn download_ranged(self: &Arc<Self>, job: &Arc<Job>) -> Result<(), Fail> {
        let size = job.size();
        let path = self.job_path(job);
        let (part, state) = (part_path(&path), state_path(&path));

        let segs = match self.load_state(&state, &part, size) {
            Some(s) => {
                self.say(&format!("Resuming {}.", job.name()), "info");
                s
            }
            None => {
                let free = fs2::available_space(&self.cfg.dest_dir).unwrap_or(u64::MAX);
                if free < size + 64 * 1024 * 1024 {
                    return Err(Fail::Fatal(format!("not enough free disk space for {}", job.name())));
                }
                let f = std::fs::File::create(&part).map_err(|e| Fail::Fatal(e.to_string()))?;
                f.set_len(size).map_err(|e| Fail::Fatal(e.to_string()))?;
                let n = (size / self.cfg.min_split.max(1)).max(1).min(self.cfg.connections as u64);
                let step = size / n;
                (0..n)
                    .map(|i| Seg {
                        start: i * step,
                        end: if i == n - 1 { size } else { (i + 1) * step },
                        pos: i * step,
                        owned: false,
                    })
                    .collect()
            }
        };
        {
            let mut g = job.inner.lock().unwrap();
            let done: u64 = segs.iter().map(|s| s.pos - s.start).sum();
            g.segments = segs;
            g.last_error.clear();
            g.fatal = false;
            job.done.store(done, Ordering::Relaxed);
        }
        self.save_state(job, &state);

        let mut workers = JoinSet::new();
        for _ in 0..self.cfg.connections {
            let (me, job, part) = (self.clone(), job.clone(), part.clone());
            workers.spawn(async move { me.worker(job, part).await });
        }
        let mut saved = Instant::now();
        loop {
            tokio::select! {
                r = workers.join_next() => { if r.is_none() { break; } }
                _ = tokio::time::sleep(Duration::from_millis(200)) => {
                    if saved.elapsed() >= SAVE_EVERY {
                        self.save_state(job, &state);
                        saved = Instant::now();
                    }
                }
            }
        }
        self.save_state(job, &state);

        let complete = job.inner.lock().unwrap().segments.iter().all(|s| s.left() == 0);
        if complete {
            std::fs::rename(&part, &path).map_err(|e| Fail::Fatal(e.to_string()))?;
            let _ = std::fs::remove_file(&state);
            return Ok(());
        }
        if self.is_stopped() {
            return Err(Fail::Stopped);
        }
        let last = job.inner.lock().unwrap().last_error.clone();
        Err(Fail::Fatal(if last.is_empty() { "the download kept failing".into() } else { last }))
    }

    /// Next range for an idle connection: an unowned one, else half of the largest busy one.
    fn take(&self, job: &Job) -> Option<usize> {
        let mut g = job.inner.lock().unwrap();
        let free = g.segments.iter().enumerate().filter(|(_, s)| !s.owned && s.left() > 0).max_by_key(|(_, s)| s.left()).map(|(i, _)| i);
        if let Some(i) = free {
            g.segments[i].owned = true;
            return Some(i);
        }
        let min = self.cfg.min_split;
        let victim = g.segments.iter().enumerate().filter(|(_, s)| s.owned && s.left() >= 2 * min).max_by_key(|(_, s)| s.left()).map(|(i, _)| i)?;
        let mid = g.segments[victim].pos + g.segments[victim].left() / 2;
        let end = g.segments[victim].end;
        g.segments[victim].end = mid;
        g.segments.push(Seg { start: mid, end, pos: mid, owned: true });
        Some(g.segments.len() - 1)
    }

    async fn worker(self: Arc<Self>, job: Arc<Job>, part: PathBuf) {
        let file = match std::fs::OpenOptions::new().write(true).open(&part) {
            Ok(f) => Arc::new(f),
            Err(e) => {
                job.set_last_error(e.to_string());
                return;
            }
        };
        let mut failures = 0u32;
        while !self.is_stopped() && !job.fatal() {
            let Some(idx) = self.take(&job) else { return };
            job.conns.fetch_add(1, Ordering::Relaxed);
            let res = self.fetch_segment(&job, idx, &file).await;
            job.conns.fetch_sub(1, Ordering::Relaxed);
            job.inner.lock().unwrap().segments[idx].owned = false;
            match res {
                Ok(()) => failures = 0,
                Err(Fail::Stopped) => return,
                Err(Fail::Fatal(m)) => {
                    job.fail_all(m); // no point letting the other connections carry on
                    return;
                }
                Err(Fail::Retry(m)) => {
                    if self.is_stopped() {
                        return;
                    }
                    failures += 1;
                    job.set_last_error(m);
                    if failures >= WORKER_TRIES {
                        return;
                    }
                    let wait = 1.5f64.powi(failures as i32).min(20.0);
                    if self.sleep_stop(Duration::from_secs_f64(wait)).await {
                        return;
                    }
                }
            }
        }
    }

    async fn fetch_segment(&self, job: &Arc<Job>, idx: usize, file: &Arc<std::fs::File>) -> Result<(), Fail> {
        let url = self.resolve(job, None).await?;
        let (start, end) = {
            let g = job.inner.lock().unwrap();
            (g.segments[idx].pos, g.segments[idx].end)
        };
        if start >= end {
            return Ok(());
        }
        let resp = self
            .get(&url, Some(&format!("bytes={}-{}", start, end - 1)))
            .await
            .map_err(|e| Fail::Retry(format!("connection problem ({})", classify(&e))))?;
        let status = resp.status().as_u16();
        if EXPIRED.contains(&status) {
            self.resolve(job, Some(&url)).await?;
            return Err(Fail::Retry(format!("link expired (HTTP {status})")));
        }
        if status != 206 {
            return Err(Fail::Retry(format!("host answered HTTP {status}")));
        }
        let range_ok = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| RANGE_START_RE.captures(v).and_then(|c| c[1].parse::<u64>().ok()))
            == Some(start);
        if !range_ok {
            return Err(Fail::Retry("host sent the wrong byte range".into()));
        }
        let is_html = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|v| v.to_lowercase().contains("text/html")).unwrap_or(false);
        if is_html {
            self.resolve(job, Some(&url)).await?;
            return Err(Fail::Retry("host sent a web page instead of the file".into()));
        }

        let name = job.name();
        let mut stream = resp.bytes_stream();
        let mut first = true;
        loop {
            let next = tokio::select! {
                n = stream.next() => n,
                _ = self.wait_stop() => return Err(Fail::Stopped),
            };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| Fail::Retry(format!("connection problem ({})", classify(&e))))?;
            if job.fatal() {
                return Ok(());
            }
            if first {
                first = false;
                if start == 0 {
                    check_signature(&name, &chunk[..chunk.len().min(16)])?;
                }
            }
            let (pos, seg_end) = {
                let g = job.inner.lock().unwrap();
                (g.segments[idx].pos, g.segments[idx].end) // `end` shrinks if another connection took the tail
            };
            let allowed = seg_end.saturating_sub(pos);
            if allowed == 0 {
                return Ok(());
            }
            let n = (chunk.len() as u64).min(allowed) as usize;
            let f = file.clone();
            let data = chunk.slice(..n);
            tokio::task::spawn_blocking(move || write_all_at(&f, &data, pos))
                .await
                .map_err(|e| Fail::Fatal(e.to_string()))?
                .map_err(|e| Fail::Fatal(format!("could not write to disk: {e}")))?;
            let finished = {
                let mut g = job.inner.lock().unwrap();
                let s = &mut g.segments[idx];
                let adv = (n as u64).min(s.end.saturating_sub(s.pos));
                s.pos += adv;
                job.done.fetch_add(adv, Ordering::Relaxed);
                s.pos >= s.end
            };
            if finished {
                return Ok(());
            }
        }
        if job.inner.lock().unwrap().segments[idx].left() > 0 {
            return Err(Fail::Retry("connection closed early".into()));
        }
        Ok(())
    }

    // ------------------------------------------------- single-stream fallback
    /// For hosts without range support: one connection, restart from zero on failure.
    async fn download_stream(self: &Arc<Self>, job: &Arc<Job>) -> Result<(), Fail> {
        let path = self.job_path(job);
        let part = part_path(&path);
        let mut last = String::new();
        for attempt in 0..4u32 {
            if attempt > 0 && self.sleep_stop(Duration::from_secs(2u64.pow(attempt).min(20))).await {
                return Err(Fail::Stopped);
            }
            let url = self.resolve(job, None).await?;
            job.done.store(0, Ordering::Relaxed);
            let resp = match self.get(&url, None).await {
                Ok(r) => r,
                Err(e) => {
                    last = format!("connection problem ({})", classify(&e));
                    continue;
                }
            };
            let status = resp.status().as_u16();
            if EXPIRED.contains(&status) {
                self.resolve(job, Some(&url)).await?;
                last = format!("link expired (HTTP {status})");
                continue;
            }
            if status != 200 {
                last = format!("host answered HTTP {status}");
                continue;
            }
            let expected = job.size();
            job.conns.store(1, Ordering::Relaxed);
            let result = self.copy_stream(job, resp, &part).await;
            job.conns.store(0, Ordering::Relaxed);
            match result {
                Ok(()) => {
                    let done = job.done();
                    if expected > 0 && done != expected {
                        last = "connection closed early".into();
                        continue;
                    }
                    job.set_size(done);
                    std::fs::rename(&part, &path).map_err(|e| Fail::Fatal(e.to_string()))?;
                    return Ok(());
                }
                Err(Fail::Retry(m)) => last = m,
                Err(e) => return Err(e),
            }
        }
        Err(Fail::Fatal(if last.is_empty() { "the download kept failing".into() } else { last }))
    }

    async fn copy_stream(&self, job: &Arc<Job>, resp: reqwest::Response, part: &Path) -> Result<(), Fail> {
        use std::io::Write;
        let mut file = std::fs::File::create(part).map_err(|e| Fail::Fatal(e.to_string()))?;
        let name = job.name();
        let mut stream = resp.bytes_stream();
        let mut first = true;
        loop {
            let next = tokio::select! {
                n = stream.next() => n,
                _ = self.wait_stop() => return Err(Fail::Stopped),
            };
            let Some(chunk) = next else { return Ok(()) };
            let chunk = chunk.map_err(|e| Fail::Retry(format!("connection problem ({})", classify(&e))))?;
            if first {
                first = false;
                check_signature(&name, &chunk[..chunk.len().min(16)])?;
            }
            file.write_all(&chunk).map_err(|e| Fail::Fatal(format!("could not write to disk: {e}")))?;
            job.done.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        }
    }
}

fn classify(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "connect"
    } else if e.is_body() || e.is_decode() {
        "interrupted"
    } else {
        "request"
    }
}
