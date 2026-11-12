//! Engine tests against a local HTTP server that reproduces the failure modes real hosts show.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fgd_core::downloader::{Config, Engine, Resolver, Status};
use fgd_core::parser::Item;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn payload() -> Arc<Vec<u8>> {
    static P: std::sync::OnceLock<Arc<Vec<u8>>> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let mut v = b"Rar!\x1a\x07\x01\x00".to_vec();
        let mut x: u32 = 12345;
        v.extend((0..3 * 1024 * 1024).map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        }));
        Arc::new(v)
    })
    .clone()
}

#[derive(Default)]
struct Switches {
    no_ranges: AtomicBool,
    html: AtomicBool,
    drop_after: Mutex<Option<usize>>,
    slow: AtomicBool,
    hits: AtomicUsize,
}

struct Server {
    port: u16,
    sw: Arc<Switches>,
}

impl Server {
    async fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let sw = Arc::new(Switches::default());
        let sw2 = sw.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let sw = sw2.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    sw.hits.fetch_add(1, Ordering::SeqCst);
                    let text = String::from_utf8_lossy(&head).to_string();
                    let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let headers: HashMap<String, String> = text
                        .lines()
                        .skip(1)
                        .filter_map(|l| l.split_once(':'))
                        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
                        .collect();
                    if sw.html.load(Ordering::SeqCst) {
                        let body = "<!DOCTYPE html><html><body>Click here to download!</body></html>";
                        let r = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = sock.write_all(r.as_bytes()).await;
                        return;
                    }
                    if path.split('/').nth(1) != Some("a") {
                        let _ = sock.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        return;
                    }
                    let data = payload();
                    let (mut start, mut end) = (0usize, data.len() - 1);
                    let mut partial = false;
                    if let (Some(r), false) = (headers.get("range"), sw.no_ranges.load(Ordering::SeqCst)) {
                        if let Some((a, b)) = r.trim_start_matches("bytes=").split_once('-') {
                            start = a.parse().unwrap_or(0);
                            end = b.parse::<usize>().map(|e| e.min(data.len() - 1)).unwrap_or(data.len() - 1);
                            partial = true;
                        }
                    }
                    let head = if partial {
                        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len(), end - start + 1)
                    } else {
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len())
                    };
                    if sock.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let drop_after = *sw.drop_after.lock().unwrap();
                    let mut sent = 0usize;
                    let mut off = start;
                    while off <= end {
                        if drop_after.map(|d| sent >= d).unwrap_or(false) {
                            return;
                        }
                        let stop = (off + 16384).min(end + 1);
                        if sock.write_all(&data[off..stop]).await.is_err() {
                            return;
                        }
                        sent += stop - off;
                        off = stop;
                        if sw.slow.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(8)).await;
                        }
                    }
                });
            }
        });
        Server { port, sw }
    }

    fn url(&self, token: &str, name: &str) -> String {
        format!("http://127.0.0.1:{}/{}/{}", self.port, token, name)
    }
}

fn item(srv: &Server, name: &str, token: &str) -> Item {
    Item { host: None, original: "page".into(), direct: Some(srv.url(token, name)), filename: name.into(), text: name.into() }
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fgd_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cfg(dir: &PathBuf, conns: usize, files: usize) -> Config {
    let mut c = Config::new(dir.clone(), conns, files);
    c.min_split = 64 * 1024;
    c.file_rounds = 1;
    c
}

fn plain_resolver(srv_port: u16) -> Resolver {
    Arc::new(move |it: Item| {
        Box::pin(async move { Ok(format!("http://127.0.0.1:{srv_port}/a/{}", it.filename)) })
    })
}

fn quiet() -> fgd_core::downloader::LogFn {
    Arc::new(|_, _| {})
}

async fn finish(engine: &Arc<Engine>) {
    let t = Instant::now();
    while !engine.is_finished() {
        assert!(t.elapsed() < Duration::from_secs(90), "engine did not finish");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn same_as_payload(path: &PathBuf) -> bool {
    std::fs::read(path).map(|d| d == *payload()).unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_connection_download_is_byte_exact() {
    let srv = Server::start().await;
    let dir = temp_dir("exact");
    let items: Vec<Item> = (1..=3).map(|i| item(&srv, &format!("game.part{i}.rar"), "a")).collect();
    let engine = Engine::new(items, cfg(&dir, 8, 2), plain_resolver(srv.port), quiet());
    engine.start();
    finish(&engine).await;
    assert!(engine.ok(), "{:?}", engine.jobs.iter().map(|j| j.error()).collect::<Vec<_>>());
    for i in 1..=3 {
        let p = dir.join(format!("game.part{i}.rar"));
        assert!(same_as_payload(&p));
        assert!(!dir.join(format!("game.part{i}.rar.part")).exists());
        assert!(!dir.join(format!("game.part{i}.rar.part.json")).exists());
    }
    assert!(srv.sw.hits.load(Ordering::SeqCst) > 3 + 3 * 4, "should have used several connections");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_then_resume_keeps_downloaded_bytes() {
    let srv = Server::start().await;
    srv.sw.slow.store(true, Ordering::SeqCst);
    let dir = temp_dir("resume");
    let engine = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    engine.start();
    let t = Instant::now();
    while engine.jobs[0].done() < 400 * 1024 {
        assert!(t.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.stop();
    finish(&engine).await;
    let path = dir.join("game.part1.rar");
    assert!(dir.join("game.part1.rar.part.json").exists());
    assert!(!path.exists());
    assert!(engine.jobs[0].done() > 0);

    srv.sw.slow.store(false, Ordering::SeqCst);
    let engine2 = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    engine2.start();
    finish(&engine2).await;
    assert!(engine2.ok(), "{}", engine2.jobs[0].error());
    assert!(same_as_payload(&path));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_connections_are_retried() {
    let srv = Server::start().await;
    *srv.sw.drop_after.lock().unwrap() = Some(200 * 1024);
    let dir = temp_dir("drop");
    let engine = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    engine.start();
    finish(&engine).await;
    assert!(engine.ok(), "{}", engine.jobs[0].error());
    assert!(same_as_payload(&dir.join("game.part1.rar")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_link_is_refreshed_once() {
    let srv = Server::start().await;
    let dir = temp_dir("expired");
    let calls = Arc::new(AtomicUsize::new(0));
    let (c, port) = (calls.clone(), srv.port);
    let resolver: Resolver = Arc::new(move |it: Item| {
        let c = c.clone();
        Box::pin(async move {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(format!("http://127.0.0.1:{port}/a/{}", it.filename))
        })
    });
    let engine = Engine::new(vec![item(&srv, "game.part1.rar", "old")], cfg(&dir, 4, 1), resolver, quiet());
    engine.start();
    finish(&engine).await;
    assert!(engine.ok(), "{}", engine.jobs[0].error());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(same_as_payload(&dir.join("game.part1.rar")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn html_page_is_rejected_not_saved() {
    let srv = Server::start().await;
    srv.sw.html.store(true, Ordering::SeqCst);
    let dir = temp_dir("html");
    let engine = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    engine.start();
    finish(&engine).await;
    assert_eq!(engine.jobs[0].status(), Status::Failed);
    assert!(engine.jobs[0].error().contains("web page"), "{}", engine.jobs[0].error());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_without_ranges_falls_back_to_single_stream() {
    let srv = Server::start().await;
    srv.sw.no_ranges.store(true, Ordering::SeqCst);
    let dir = temp_dir("noranges");
    let engine = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    engine.start();
    finish(&engine).await;
    assert!(engine.ok(), "{}", engine.jobs[0].error());
    assert!(same_as_payload(&dir.join("game.part1.rar")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn finished_file_is_not_downloaded_again() {
    let srv = Server::start().await;
    let dir = temp_dir("again");
    let e1 = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    e1.start();
    finish(&e1).await;
    let hits = srv.sw.hits.load(Ordering::SeqCst);
    let e2 = Engine::new(vec![item(&srv, "game.part1.rar", "a")], cfg(&dir, 4, 1), plain_resolver(srv.port), quiet());
    e2.start();
    finish(&e2).await;
    assert_eq!(e2.jobs[0].status(), Status::Done);
    assert_eq!(srv.sw.hits.load(Ordering::SeqCst), hits);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_size_is_known_before_the_first_part_finishes() {
    let srv = Server::start().await;
    srv.sw.slow.store(true, Ordering::SeqCst);
    let dir = temp_dir("sizes");
    let items: Vec<Item> = (1..=5).map(|i| item(&srv, &format!("game.part{i}.rar"), "a")).collect();
    let engine = Engine::new(items, cfg(&dir, 1, 1), plain_resolver(srv.port), quiet());
    engine.start();
    let t = Instant::now();
    loop {
        let snap = engine.snapshot();
        if snap.exact {
            assert_eq!(snap.files_done, 0, "sizes should arrive before any part completes");
            assert_eq!(snap.total_bytes, 5 * payload().len() as u64);
            assert_eq!(snap.sizes_known, 5);
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "sizes were not measured in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.stop();
    finish(&engine).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parts_start_in_order_when_fewer_slots_than_parts() {
    let srv = Server::start().await;
    srv.sw.slow.store(true, Ordering::SeqCst);
    let dir = temp_dir("order");
    let items: Vec<Item> = (1..=4).map(|i| item(&srv, &format!("game.part{i}.rar"), "a")).collect();
    let engine = Engine::new(items, cfg(&dir, 1, 1), plain_resolver(srv.port), quiet());
    engine.start();
    let t = Instant::now();
    while engine.jobs[0].done() == 0 {
        assert!(t.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let statuses: Vec<Status> = engine.jobs.iter().map(|j| j.status()).collect();
    assert_eq!(statuses[0], Status::Downloading, "{statuses:?}");
    assert!(statuses[1..].iter().all(|s| *s == Status::Queued), "{statuses:?}");
    engine.stop();
    finish(&engine).await;
}
