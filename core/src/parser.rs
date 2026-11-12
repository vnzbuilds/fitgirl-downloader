//! Repack page parsing and hoster link resolution.
//!
//! An [`Item`] is one downloadable part. `direct` is `None` for hosts whose real file URL expires quickly;
//! those are resolved right before the download starts, and again if the link dies mid-download.

use std::time::Duration;

use once_cell::sync::Lazy;
use percent_encoding::percent_decode_str;
use regex::Regex;
use reqwest::{redirect::Policy, Client};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};

use crate::USER_AGENT;

pub const DIRECT_FILES: &str = "Direct links";
pub const PASTES: &str = "Pastebin / Pastes";
/// Hosts the app can turn into a real file URL, most reliable first. FuckingFast is last: it usually sits
/// behind a Cloudflare browser check. DataNodes and the rest need a captcha in a browser and are not offered.
pub const DOWNLOADABLE: [&str; 4] = ["FileKeeper", "Pixeldrain", DIRECT_FILES, "FuckingFast"];

const KNOWN_HOSTS: [(&str, &[&str]); 10] = [
    ("FuckingFast", &["fuckingfast.co", "fuckingfast"]),
    ("FileKeeper", &["filekeeper.net", "filekeeper"]),
    ("Pixeldrain", &["pixeldrain.com"]),
    ("DataNodes", &["datanodes.to", "datanodes"]),
    ("MultiUpload", &["multiupload.net", "multiupload"]),
    ("FileRacer", &["fileracer.com", "fileracer"]),
    ("MediaFire", &["mediafire.com"]),
    ("Gofile", &["gofile.io"]),
    ("Krakenfiles", &["krakenfiles.com"]),
    ("FastClick", &["fastclick.to"]),
];
const SKIP_PARTS: [&str; 8] = [
    "fitgirl-repacks.site/category", "fitgirl-repacks.site/page", "fitgirl-repacks.site/tag", "wordpress.org",
    "disqus.com", "twitter.com", "facebook.com", "donate",
];

static ARCHIVE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(bin|rar|zip|7z|exe|iso|doi|\d{3})$").unwrap());
static URL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"https?://[^\s"'<>]+"#).unwrap());
static PIXELDRAIN_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"pixeldrain\.com/u/([a-zA-Z0-9]+)").unwrap());
static FF_DL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"window\.open\(\s*["'](https?://[^"']+/dl/[^"']+)["']"#).unwrap());

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub host: Option<String>,
    pub original: String,
    pub direct: Option<String>,
    pub filename: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Parsed {
    pub title: String,
    pub source_url: String,
    /// Hosts in display order with their parts.
    pub groups: Vec<(String, Vec<Item>)>,
}

impl Parsed {
    pub fn group(&self, host: &str) -> Option<&Vec<Item>> {
        self.groups.iter().find(|(h, _)| h == host).map(|(_, v)| v)
    }
    pub fn usable_hosts(&self) -> Vec<String> {
        DOWNLOADABLE.iter().filter(|h| self.group(h).is_some()).map(|h| h.to_string()).collect()
    }
}

pub fn referer_for(url: &str) -> &'static str {
    if url.contains("dlproxy") || url.contains("filekeeper") {
        "https://filekeeper.net/download"
    } else if url.contains("fuckingfast") {
        "https://fuckingfast.co/"
    } else {
        "https://fitgirl-repacks.site/"
    }
}

pub fn host_of(url: &str) -> Option<&'static str> {
    let low = url.to_lowercase();
    KNOWN_HOSTS.iter().find(|(_, doms)| doms.iter().any(|d| low.contains(d))).map(|(n, _)| *n)
}

fn is_repack_page(url: &str) -> bool {
    match url::Url::parse(url) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("").to_lowercase();
            host.ends_with("fitgirl-repacks.site") && !host.starts_with("paste.")
        }
        Err(_) => false,
    }
}

pub fn infer_filename(url: &str) -> String {
    let (path, fragment) = match url::Url::parse(url) {
        Ok(u) => (u.path().to_string(), u.fragment().unwrap_or("").to_string()),
        Err(_) => (url.to_string(), String::new()),
    };
    let fragment = percent_decode_str(&fragment).decode_utf8_lossy().to_string();
    let raw = if ARCHIVE_RE.is_match(&fragment) {
        fragment.rsplit('/').next().unwrap_or("").to_string()
    } else {
        percent_decode_str(path.rsplit('/').next().unwrap_or("")).decode_utf8_lossy().to_string()
    };
    let name: String = raw.chars().map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let name = name.trim().to_string();
    if name.chars().count() >= 3 {
        name
    } else {
        "fitgirl_part.bin".into()
    }
}

pub fn http_client() -> Client {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(20))
        .build()
        .expect("http client")
}

// ------------------------------------------------------------------ input
/// Accepts whatever the user pasted: a repack page URL, or any text containing hoster links.
pub async fn parse_input(client: &Client, text: &str) -> Result<Parsed, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Paste a FitGirl repack link first.".into());
    }
    let mut urls: Vec<String> = URL_RE
        .find_iter(text)
        .map(|m| m.as_str().trim_end_matches(|c| ".,;)".contains(c)).to_string())
        .collect();
    if urls.is_empty() && !text.contains(' ') && text.contains('.') {
        urls.push(format!("https://{text}"));
    }
    if let Some(page) = urls.iter().find(|u| is_repack_page(u)) {
        return parse_url(client, page).await;
    }
    let groups = categorize(urls.into_iter().map(|u| (u, String::new())).collect());
    let first = groups.first().and_then(|(_, v)| v.first()).map(|i| i.filename.clone());
    let Some(first) = first else {
        return Err("No FitGirl page or file host links found in the pasted text.".into());
    };
    static PART: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)(\.part\d+)?\.\w+$").unwrap());
    static SITE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[_ ]*-*[_ ]*fitgirl-repacks\.site[_ ]*-*[_ ]*").unwrap());
    let title = PART.replace(&first, "").to_string();
    let title = SITE.replace(&title, "").trim_matches(|c| " _-.".contains(c)).to_string();
    let title = if title.is_empty() { "FitGirl download".to_string() } else { title };
    Ok(Parsed { title, source_url: String::new(), groups })
}

pub async fn parse_url(client: &Client, url: &str) -> Result<Parsed, String> {
    let url = url.trim();
    let url = if url.starts_with("http://") || url.starts_with("https://") { url.to_string() } else { format!("https://{url}") };
    let resp = client
        .get(&url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Failed to fetch page: {e}"))?;
    let body = resp.text().await.map_err(|e| format!("Failed to fetch page: {e}"))?;

    let doc = Html::parse_document(&body);
    let pick = |css: &str| Selector::parse(css).ok().and_then(|s| doc.select(&s).next());
    let title_el = pick("h1.entry-title").or_else(|| pick("h1")).or_else(|| pick("title"));
    let raw_title = title_el.map(|e| e.text().collect::<String>().trim().to_string()).unwrap_or_else(|| "FitGirl Download".into());
    let title: String = raw_title.chars().filter(|c| !"\\/*?:\"<>|".contains(*c)).collect::<String>().replace('\u{2013}', "-").trim().to_string();

    let anchors = Selector::parse("a[href]").unwrap();
    let scope = pick("div.entry-content").map(|e| e.html()).map(|h| Html::parse_fragment(&h));
    let root = scope.as_ref().unwrap_or(&doc);
    let mut links = Vec::new();
    for a in root.select(&anchors) {
        let href = a.value().attr("href").unwrap_or("").trim();
        if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
            continue;
        }
        links.push((href.to_string(), a.text().collect::<String>().trim().to_string()));
    }
    Ok(Parsed { title, source_url: url, groups: categorize(links) })
}

pub fn categorize(links: Vec<(String, String)>) -> Vec<(String, Vec<Item>)> {
    let mut order: Vec<String> = KNOWN_HOSTS.iter().map(|(n, _)| n.to_string()).collect();
    order.push(PASTES.into());
    order.push(DIRECT_FILES.into());
    let mut buckets: Vec<(String, Vec<Item>)> = order.into_iter().map(|n| (n, Vec::new())).collect();
    let mut seen = std::collections::HashSet::new();

    let mut push = |host: &str, item: Item| {
        if let Some((_, v)) = buckets.iter_mut().find(|(n, _)| n == host) {
            v.push(item);
        }
    };
    for (url, text) in links {
        if !seen.insert(url.clone()) || SKIP_PARTS.iter().any(|p| url.contains(p)) {
            continue;
        }
        let host = host_of(&url);
        let filename = infer_filename(&url);
        let mut item = Item {
            host: host.map(String::from),
            original: url.clone(),
            direct: None,
            filename: filename.clone(),
            text: if text.is_empty() { filename.clone() } else { text.clone() },
        };
        match host {
            Some("Pixeldrain") => {
                item.direct = Some(pixeldrain_url(&url));
                push("Pixeldrain", item);
            }
            Some(h @ ("FileKeeper" | "FuckingFast")) => {
                if !ARCHIVE_RE.is_match(&filename) && text.contains('.') {
                    item.filename = text.clone();
                }
                push(h, item);
            }
            Some(h) => {
                item.direct = Some(url);
                push(h, item);
            }
            None if ["paste.fitgirl-repacks.site", "filecrypt.cc", "pastebin.com"].iter().any(|p| url.contains(p)) => {
                item.direct = Some(url);
                item.filename = "paste_link".into();
                item.text = if text.is_empty() { "Paste Link".into() } else { text };
                push(PASTES, item);
            }
            None => {
                let path = url::Url::parse(&url).map(|u| u.path().to_string()).unwrap_or_default();
                if ARCHIVE_RE.is_match(&path) {
                    item.host = Some(DIRECT_FILES.into());
                    item.direct = Some(url);
                    push(DIRECT_FILES, item);
                }
            }
        }
    }
    buckets.into_iter().filter(|(_, v)| !v.is_empty()).collect()
}

fn pixeldrain_url(url: &str) -> String {
    match PIXELDRAIN_RE.captures(url) {
        Some(c) => format!("https://pixeldrain.com/api/file/{}?download", &c[1]),
        None => url.to_string(),
    }
}

// -------------------------------------------------------------- resolving
/// A fresh direct file URL for an item, or a readable reason why not.
pub async fn resolve(item: &Item) -> Result<String, String> {
    match item.host.as_deref() {
        Some("FileKeeper") => resolve_filekeeper(&item.original).await,
        Some("FuckingFast") => resolve_fuckingfast(&item.original).await,
        Some("Pixeldrain") => Ok(pixeldrain_url(&item.original)),
        Some(h) if DOWNLOADABLE.contains(&h) => Ok(item.direct.clone().unwrap_or_else(|| item.original.clone())),
        None => Ok(item.direct.clone().unwrap_or_else(|| item.original.clone())),
        Some(h) => Err(format!("{h} needs a browser (captcha), pick another mirror")),
    }
}

/// Replays the landing page's own form: read the download code from `#download-countdown` and post it back.
/// The answer is a 302 to the file server. Anything else (ads page, captcha, password prompt) is rejected.
pub async fn resolve_filekeeper(url: &str) -> Result<String, String> {
    // The landing page is reached through a redirect that sets the session cookie, while the file link comes
    // back as a redirect we must NOT follow. Two clients share one cookie jar.
    let jar = std::sync::Arc::new(reqwest::cookie::Jar::default());
    let build = |policy: Policy| {
        Client::builder()
            .user_agent(USER_AGENT)
            .cookie_provider(jar.clone())
            .redirect(policy)
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())
    };
    let client = build(Policy::limited(5))?;
    let no_redirect = build(Policy::none())?;
    let sel = Selector::parse("#download-countdown").unwrap();
    let mut reason = "no answer from FileKeeper".to_string();

    for attempt in 0..4u64 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(1500 * attempt)).await;
        }
        let page = match client.get(url).header("Referer", "https://fitgirl-repacks.site/").send().await {
            Ok(r) => r,
            Err(e) => {
                reason = format!("FileKeeper connection problem: {}", short_err(&e));
                continue;
            }
        };
        let status = page.status().as_u16();
        if status == 404 {
            return Err("file was removed from FileKeeper".into());
        }
        if status == 429 || status == 503 {
            reason = format!("FileKeeper is rate limiting (HTTP {status})");
            continue;
        }
        let body = page.text().await.unwrap_or_default();
        let fields = {
            let doc = Html::parse_document(&body);
            doc.select(&sel).next().map(|el| {
                let a = |k: &str| el.value().attr(k).unwrap_or("").to_string();
                (a("data-code"), a("data-rand"), a("data-referer"), a("data-method"), a("data-has-captcha"), a("data-has-password"))
            })
        };
        let Some((code, rand, referer, method, captcha, password)) = fields else {
            reason = "FileKeeper page had no download button (file removed or page changed)".into();
            continue;
        };
        if captcha == "true" {
            return Err("FileKeeper asks for a captcha on this file".into());
        }
        if password == "true" {
            return Err("FileKeeper file is password protected".into());
        }
        let form = [
            ("op", "download2"), ("id", code.as_str()), ("rand", rand.as_str()), ("referer", referer.as_str()),
            ("method_free", method.as_str()), ("down_direct", "1"),
        ];
        match no_redirect.post(url).header("Referer", url).header("Origin", "https://filekeeper.net").form(&form).send().await {
            Ok(r) => {
                let loc = r.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                if r.status().is_redirection() && loc.starts_with("http") {
                    let host = url::Url::parse(&loc).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
                    if !host.contains("filekeeper.net") {
                        return Ok(loc);
                    }
                    reason = "FileKeeper sent the request back to its own page".into();
                } else {
                    reason = format!("FileKeeper did not hand out a file link (HTTP {})", r.status().as_u16());
                }
            }
            Err(e) => reason = format!("FileKeeper connection problem: {}", short_err(&e)),
        }
    }
    Err(reason)
}

/// The landing page carries the real link in its download script: `window.open("https://.../dl/...")`.
pub async fn resolve_fuckingfast(url: &str) -> Result<String, String> {
    let page_url = url.split('#').next().unwrap_or(url).to_string();
    let client = http_client();
    let mut reason = "no answer from FuckingFast".to_string();
    for attempt in 0..3u64 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(2 * attempt)).await;
        }
        let resp = match client.get(&page_url).header("Referer", "https://fitgirl-repacks.site/").send().await {
            Ok(r) => r,
            Err(e) => {
                reason = format!("FuckingFast connection problem: {}", short_err(&e));
                continue;
            }
        };
        let status = resp.status().as_u16();
        let challenged = resp.headers().get("cf-mitigated").is_some();
        let body = resp.text().await.unwrap_or_default();
        if challenged || body.chars().take(400).collect::<String>().contains("Just a moment") {
            return Err("FuckingFast is behind a Cloudflare browser check, use the FileKeeper mirror".into());
        }
        if status == 404 {
            return Err("file was removed from FuckingFast".into());
        }
        if let Some(c) = FF_DL_RE.captures(&body) {
            return Ok(c[1].to_string());
        }
        reason = format!("FuckingFast page had no download link (HTTP {status})");
    }
    Err(reason)
}

fn short_err(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "connect"
    } else {
        "request"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_comes_from_the_fragment_on_fuckingfast_links() {
        assert_eq!(
            infer_filename("https://fuckingfast.co/abc123#Game_--_fitgirl-repacks.site_--_.part01.rar"),
            "Game_--_fitgirl-repacks.site_--_.part01.rar"
        );
        assert_eq!(infer_filename("https://filekeeper.net/x/Game%20One.part02.rar"), "Game One.part02.rar");
        assert_eq!(infer_filename("https://host/a"), "fitgirl_part.bin");
    }

    #[test]
    fn links_are_grouped_by_host_and_only_archives_count_as_direct() {
        let groups = categorize(vec![
            ("https://filekeeper.net/aaa/G.part01.rar".into(), String::new()),
            ("https://filekeeper.net/aaa/G.part01.rar".into(), String::new()),
            ("https://pixeldrain.com/u/Zx9".into(), "G.part02.rar".into()),
            ("https://datanodes.to/zzz/G.part01.rar".into(), String::new()),
            ("https://example.com/readme.html".into(), String::new()),
            ("https://cdn.example.com/files/G.zip".into(), String::new()),
        ]);
        let names: Vec<_> = groups.iter().map(|(h, v)| (h.as_str(), v.len())).collect();
        assert_eq!(names, vec![("FileKeeper", 1), ("Pixeldrain", 1), ("DataNodes", 1), (DIRECT_FILES, 1)]);
        assert_eq!(groups[1].1[0].direct.as_deref(), Some("https://pixeldrain.com/api/file/Zx9?download"));
    }

    #[test]
    fn referers_match_the_host() {
        assert_eq!(referer_for("https://edge01.fetchio.cc/dlproxy/x"), "https://filekeeper.net/download");
        assert_eq!(referer_for("https://pixeldrain.com/api/file/x"), "https://fitgirl-repacks.site/");
    }
}
