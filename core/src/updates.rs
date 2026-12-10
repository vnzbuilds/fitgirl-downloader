//! Update check: asks GitHub for the latest published release and compares versions.
//!
//! Nothing is downloaded or installed automatically. The app only learns the version number, the release
//! page and the installer link, and the person decides whether to open them.

use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub notes: String,
    pub published: String,
    pub installer: Option<String>,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
}

/// Reads GitHub's "latest release" JSON. The installer is the first `.exe` asset.
pub fn parse_release(json: &str) -> Result<Release, String> {
    let raw: RawRelease = serde_json::from_str(json).map_err(|e| format!("unexpected answer from GitHub ({e})"))?;
    Ok(Release {
        version: raw.tag_name.trim().trim_start_matches(['v', 'V']).to_string(),
        url: raw.html_url,
        notes: raw.body.unwrap_or_default(),
        published: raw.published_at.unwrap_or_default(),
        installer: raw
            .assets
            .into_iter()
            .find(|a| a.name.to_lowercase().ends_with(".exe"))
            .map(|a| a.browser_download_url),
    })
}

/// "v3.10.2-beta" becomes [3, 10, 2]: numbers only, so the comparison is numeric, not alphabetical.
pub fn version_parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(|c: char| c == '.' || c == '-' || c == '+')
        .take(3)
        .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0))
        .collect()
}

/// True when `candidate` is a higher version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (mut a, mut b) = (version_parts(candidate), version_parts(current));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// The latest published release of `owner/name` on GitHub.
pub async fn latest(repo: &str, current: &str) -> Result<Release, String> {
    let client = reqwest::Client::builder()
        .user_agent(format!("FitGirlDownloader/{current}"))
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "GitHub did not answer in time".to_string() } else { "could not reach GitHub".to_string() })?;
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    match status {
        200 => parse_release(&body),
        404 => Err("no published release was found on GitHub".into()),
        403 | 429 if body.to_lowercase().contains("rate limit") => Err("GitHub's hourly limit was reached, try again later".into()),
        403 if body.to_lowercase().contains("suspended") => Err("the project's GitHub account is unavailable".into()),
        other => Err(format!("GitHub answered HTTP {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("v3.2.0", "3.1.0"));
        assert!(is_newer("3.10.0", "3.9.9"));
        assert!(is_newer("4", "3.9.9"));
        assert!(!is_newer("3.1.0", "3.1.0"));
        assert!(!is_newer("v3.1", "3.1.0"));
        assert!(!is_newer("3.0.9", "3.1.0"));
        assert_eq!(version_parts("v3.2.1-beta"), vec![3, 2, 1]);
    }

    #[test]
    fn release_json_is_read_and_the_installer_found() {
        let json = r#"{"tag_name":"v3.2.0","html_url":"https://github.com/o/r/releases/tag/v3.2.0",
            "body":"Fixes","published_at":"2026-12-01T10:00:00Z",
            "assets":[{"name":"notes.txt","browser_download_url":"https://x/notes.txt"},
                      {"name":"FitGirlDownloader-Setup-3.2.0.exe","browser_download_url":"https://x/setup.exe"}]}"#;
        let r = parse_release(json).unwrap();
        assert_eq!(r.version, "3.2.0");
        assert_eq!(r.installer.as_deref(), Some("https://x/setup.exe"));
        assert_eq!(r.notes, "Fixes");
        assert!(parse_release("not json").is_err());
    }
}
