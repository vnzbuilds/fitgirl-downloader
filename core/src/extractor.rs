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
    ) -> Result<String, String> {
        let Some(tool) = &self.tool else {
            return Err("7-Zip was not found. Install 7-Zip (7-zip.org) or use the installer build, which includes it.".into());
        };
        let sets = archive_sets(folder);
        if sets.is_empty() {
            return Err("No archives to extract in this folder.".into());
        }
        *self.cancelled.lock().unwrap() = false;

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
        Ok(format!("Extracted {} archive set(s).", sets.len()))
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
}
