//! Unpacks downloaded repack archives with 7-Zip.
//!
//! The installer ships `7z.exe` + `7z.dll` in a `7zip` folder next to the app, so nothing else has to be
//! installed. When running from source, an installed 7-Zip is used instead.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use once_cell::sync::Lazy;
use regex::Regex;

static PART_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(.*?)(?:\.part(\d+))?\.(rar|zip|7z)$").unwrap());
static PROGRESS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\d{1,3})%(?:\s+\d+)?(?:\s+-\s+(.*))?").unwrap());

/// One archive set: the file 7-Zip starts from, and every part of it.
#[derive(Clone, Debug)]
pub struct ArchiveSet {
    pub starter: PathBuf,
    pub parts: Vec<PathBuf>,
}

/// What an extraction produced. `missing` lists files 7-Zip reported but that are gone or the wrong size
/// afterwards, which almost always means an antivirus removed them.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub sets: usize,
    pub missing: Vec<String>,
    /// Every file the archives produce: (relative path, size).
    pub files: Vec<(String, u64)>,
}

pub struct Extractor {
    pub tool: Option<PathBuf>,
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<Mutex<bool>>,
}

/// Finds 7-Zip: next to the app, in a `7zip` folder, or installed.
pub fn find_tool(app_dir: Option<&Path>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = app_dir {
        candidates.push(dir.join("7zip").join("7z.exe"));
        candidates.push(dir.join("7z.exe"));
    }
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Ok(root) = std::env::var(var) {
            candidates.push(PathBuf::from(root).join("7-Zip").join("7z.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Groups the archives in `folder` into sets, so `game.part01.rar ... part20.rar` is one set and a lone
/// `extras.rar` is another.
pub fn archive_sets(folder: &Path) -> Vec<ArchiveSet> {
    let mut groups: std::collections::BTreeMap<(String, String), Vec<(u32, PathBuf)>> = Default::default();
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let Some(c) = PART_RE.captures(name) else { continue };
        let key = (c[1].to_lowercase(), c[3].to_lowercase());
        let part = c.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
        groups.entry(key).or_default().push((part, path));
    }
    groups
        .into_values()
        .map(|mut parts| {
            parts.sort();
            ArchiveSet { starter: parts[0].1.clone(), parts: parts.into_iter().map(|(_, p)| p).collect() }
        })
        .collect()
}

#[cfg(windows)]
fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}
#[cfg(not(windows))]
fn hide_window(_: &mut Command) {}

/// Files an archive set will produce, as (relative path, size), read with `7z l -slt` without extracting.
pub fn list_entries(tool: &Path, starter: &Path) -> Vec<(String, u64)> {
    let mut cmd = Command::new(tool);
    cmd.args(["l", "-slt", "-sccUTF-8"]).arg(starter).stdin(Stdio::null()).stderr(Stdio::null());
    hide_window(&mut cmd);
    let Ok(out) = cmd.output() else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let Some(body) = text.split("----------").nth(1) else { return Vec::new() };
    let mut entries = Vec::new();
    let (mut path, mut size, mut is_dir) = (None::<String>, 0u64, false);
    let flush = |path: &mut Option<String>, size: &mut u64, is_dir: &mut bool, entries: &mut Vec<(String, u64)>| {
        if let (Some(p), false) = (path.take(), *is_dir) {
            entries.push((p, *size));
        }
        *size = 0;
        *is_dir = false;
    };
    for line in body.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            flush(&mut path, &mut size, &mut is_dir, &mut entries);
        } else if let Some((k, v)) = line.split_once(" = ") {
            match k.trim() {
                "Path" => path = Some(v.to_string()),
                "Size" => size = v.trim().parse().unwrap_or(0),
                "Folder" => is_dir = v.trim() == "+",
                "Attributes" if v.trim_start().starts_with('D') => is_dir = true,
                _ => {}
            }
        }
    }
    flush(&mut path, &mut size, &mut is_dir, &mut entries);
    entries
}

/// Expected files that are missing or the wrong size under `folder`.
pub fn verify(folder: &Path, expected: &[(String, u64)]) -> Vec<String> {
    expected
        .iter()
        .filter(|(p, size)| std::fs::metadata(folder.join(p)).map(|m| !m.is_file() || m.len() != *size).unwrap_or(true))
        .map(|(p, _)| p.clone())
        .collect()
}

impl Extractor {
    pub fn new(tool: Option<PathBuf>) -> Self {
        Extractor { tool, child: Arc::new(Mutex::new(None)), cancelled: Arc::new(Mutex::new(false)) }
    }

    pub fn cancel(&self) {
        *self.cancelled.lock().unwrap() = true;
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }

    /// Extracts every archive set in `folder`. `on_progress(percent, text)` is called as 7-Zip reports.
    /// Archives are deleted only after ALL sets extracted cleanly. Returns a message either way.
    pub fn extract(
        &self,
        folder: &Path,
        delete_after: bool,
        on_progress: &dyn Fn(f64, &str),
        log: &dyn Fn(&str, &str),
    ) -> Result<Outcome, String> {
        let Some(tool) = &self.tool else {
            return Err("7-Zip was not found. Install 7-Zip (7-zip.org) or use the installer build, which includes it.".into());
        };
        let sets = archive_sets(folder);
        if sets.is_empty() {
            return Err("No archives to extract in this folder.".into());
        }
        *self.cancelled.lock().unwrap() = false;
        // Know what should appear, so a file an antivirus removes afterwards cannot go unnoticed.
        let expected: Vec<(String, u64)> = sets.iter().flat_map(|s| list_entries(tool, &s.starter)).collect();

        for (i, set) in sets.iter().enumerate() {
            let name = set.starter.file_name().and_then(|n| n.to_str()).unwrap_or("archive").to_string();
            log(&format!("Extracting {name} ({} of {}).", i + 1, sets.len()), "info");
            let mut cmd = Command::new(tool);
            cmd.arg("x").arg(&set.starter).arg(format!("-o{}", folder.display())).args(["-y", "-bsp1", "-bso0"]);
            cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null());
            hide_window(&mut cmd);
            let mut child = cmd.spawn().map_err(|e| format!("Could not start 7-Zip: {e}"))?;
            let mut stdout = child.stdout.take();
            *self.child.lock().unwrap() = Some(child);

            let total = sets.len() as f64;
            let mut tail = String::new();
            let mut buf = Vec::<u8>::new();
            let mut block = [0u8; 256];
            if let Some(out) = stdout.as_mut() {
                loop {
                    let n = out.read(&mut block).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&block[..n]);
                    // 7-Zip redraws its progress with \r and backspaces
                    while let Some(at) = buf.iter().position(|b| matches!(b, b'\r' | b'\n' | 0x08)) {
                        let line = String::from_utf8_lossy(&buf[..at]).trim().to_string();
                        buf.drain(..=at);
                        if line.is_empty() {
                            continue;
                        }
                        if let Some(c) = PROGRESS_RE.captures(&line) {
                            let pct: f64 = c[1].parse().unwrap_or(0.0);
                            let text = c.get(2).map(|m| m.as_str().trim()).unwrap_or("");
                            let label = if text.is_empty() { name.clone() } else { format!("{name}: {text}") };
                            on_progress(((i as f64) + pct.min(100.0) / 100.0) / total * 100.0, &label);
                        } else {
                            tail = format!("{tail}\n{line}");
                            if tail.len() > 2000 {
                                tail = tail[tail.len() - 2000..].to_string();
                            }
                        }
                    }
                }
            }
            let status = self.child.lock().unwrap().take().and_then(|mut c| c.wait().ok());
            if *self.cancelled.lock().unwrap() {
                return Err("Extraction cancelled.".into());
            }
            let code = status.and_then(|s| s.code()).unwrap_or(-1);
            if code != 0 {
                let detail = tail.trim().lines().last().map(String::from).unwrap_or_else(|| format!("exit code {code}"));
                return Err(format!("Could not extract {name}: {detail}"));
            }
        }

        // Real-time protection often removes a file a moment after it is written, so look twice.
        let mut missing = verify(folder, &expected);
        if !expected.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(3));
            missing = verify(folder, &expected);
        }
        if !missing.is_empty() {
            log(&format!("{} extracted file(s) are missing, so the archives were kept.", missing.len()), "warn");
            return Ok(Outcome { sets: sets.len(), missing, files: expected });
        }

        if delete_after {
            let mut freed = 0u64;
            for set in &sets {
                for path in &set.parts {
                    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                    match std::fs::remove_file(path) {
                        Ok(()) => freed += size,
                        Err(e) => log(&format!("Could not delete {}: {e}", path.display()), "warn"),
                    }
                }
            }
            log(&format!("Deleted the archives, freed {:.2} GB.", freed as f64 / 1073741824.0), "info");
        }
        Ok(Outcome { sets: sets.len(), missing: Vec::new(), files: expected })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_part_archives_form_one_set_and_lone_archives_another() {
        let dir = std::env::temp_dir().join(format!("fgd_sets_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["Game.part02.rar", "Game.part01.rar", "Game.part10.rar", "extras.rar", "notes.txt", "Other.zip"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let sets = archive_sets(&dir);
        let starters: Vec<_> = sets.iter().map(|s| s.starter.file_name().unwrap().to_str().unwrap().to_string()).collect();
        assert!(starters.contains(&"Game.part01.rar".to_string()));
        assert!(starters.contains(&"extras.rar".to_string()));
        assert!(starters.contains(&"Other.zip".to_string()));
        assert_eq!(sets.len(), 3);
        let game = sets.iter().find(|s| s.starter.ends_with("Game.part01.rar")).unwrap();
        assert_eq!(game.parts.len(), 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn verify_reports_missing_and_wrong_size_files() {
        let dir = std::env::temp_dir().join(format!("fgd_verify_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"abc").unwrap();
        std::fs::write(dir.join("sub").join("c.bin"), b"12").unwrap();
        let expected = vec![
            ("a.txt".to_string(), 3),
            ("b.exe".to_string(), 5),
            (r"sub\c.bin".to_string(), 99),
        ];
        assert_eq!(verify(&dir, &expected), vec!["b.exe".to_string(), r"sub\c.bin".to_string()]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
