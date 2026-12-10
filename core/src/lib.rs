//! FitGirl Downloader engine, with no UI code in it.
//!
//! * [`parser`]     turns a repack page (or pasted hoster links) into download items and resolves real file URLs
//! * [`downloader`] segmented, resumable multi-connection downloads that reject ads pages served as files
//! * [`extractor`]  groups archives into sets and unpacks them with 7-Zip

pub mod downloader;
pub mod extractor;
pub mod parser;
pub mod updates;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

pub fn format_bytes(n: u64) -> String {
    let f = n as f64;
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", f / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MB", f / 1048576.0)
    } else {
        format!("{:.2} GB", f / 1073741824.0)
    }
}

/// Windows refuses these characters in file and folder names.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !"<>:\"/\\|?*".contains(*c)).collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "fitgirl_downloads".into()
    } else {
        cleaned
    }
}
