//! New-version check against the build's own update feed.
//!
//! The feed is a small JSON document (`version.json`) served by whoever
//! distributes this build — by default the same site the archive came from.
//! Its address is baked at compile time with `OAG_UPDATE_URL` and can be
//! overridden at runtime with the same variable, so one binary can be pointed
//! at a mirror without a rebuild:
//!
//! ```json
//! {
//!   "version": "1.1.2",
//!   "notes": "что нового",
//!   "page": "https://host/страница-проекта",
//!   "url_windows": "https://host/OpenAntigravity_windows_v1.1.2.zip",
//!   "url_linux":   "https://host/OpenAntigravity_linux_v1.1.2.tar.gz"
//! }
//! ```
//!
//! Only `version` is required; every other field is optional and a missing
//! download link just means the banner falls back to `page`. When
//! `OAG_UPDATE_URL` is neither baked nor set at runtime the whole subsystem is
//! inert: no thread, no requests, no banner — a build shipped to nobody in
//! particular must not phone a feed its distributor never chose.
//!
//! Synchronous on purpose, like the rest of the crate: one HTTP/1.1 GET, over
//! rustls for `https://` and plain TCP for `http://` (a home VPS behind
//! Dokploy often has no certificate yet), the same pattern `doh.rs` and
//! `proxy.rs` already use. The GUI runs checks on their own thread and never
//! on the paint loop. Redirects (301–308) are followed, up to a small limit —
//! http→https upgrades and trailing-slash fixes are the norm, not the
//! exception, on such setups.

use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::ServerName;
use rustls::ClientConnection;
use serde::{Deserialize, Serialize};

mod http;
pub mod signature;
use http::*;

const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
const CACHE_FRESH_TTL: Duration = Duration::from_secs(30);
const ERROR_BACKOFF: &[Duration] = &[
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
];
const PROGRESS_MIN_BYTES: usize = 64 * 1024;
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const IO_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_BODY: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 3;

/// The version this binary shipped as, in the form the feed's `version` field
/// uses.
///
/// Read from `OAG_FULL_VERSION` (set by build.rs from the `VERSION` file) or falls back
/// to `CARGO_PKG_VERSION` from Cargo.toml.
pub fn current_version() -> &'static str {
    option_env!("OAG_FULL_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// The feed address: runtime `OAG_UPDATE_URL` wins over the value baked at
/// build time. Empty means "unset" in both places — `OAG_UPDATE_URL=` at
/// runtime can therefore silence a baked-in feed, which is the only way a
/// misbehaving mirror can be switched off without a rebuild.
pub fn update_url() -> Option<String> {
    if let Ok(v) = std::env::var("OAG_UPDATE_URL") {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    option_env!("OAG_UPDATE_URL")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The document the feed serves.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    /// Newest shipped version, e.g. `2.17.0.3` (a leading `v` is tolerated).
    pub version: String,
    /// One line on what changed; shown where the UI has room for it.
    #[serde(default)]
    pub notes: Option<String>,
    /// Release date or publication timestamp.
    #[serde(default)]
    pub date: Option<String>,
    /// Fallback link — the project page — opened when no archive matches the
    /// running platform.
    #[serde(default)]
    pub page: Option<String>,
    /// Archive for Windows builds.
    #[serde(default)]
    pub url_windows: Option<String>,
    /// Standalone installer for Windows builds (.exe).
    #[serde(default)]
    pub url_windows_setup: Option<String>,
    /// Portable zip archive for Windows builds (.zip).
    #[serde(default)]
    pub url_windows_portable: Option<String>,
    /// Archive for Linux/SteamOS builds.
    #[serde(default)]
    pub url_linux: Option<String>,
    /// AppImage for Linux/SteamOS builds.
    #[serde(default)]
    pub url_appimage: Option<String>,
    /// Expected SHA-256 hash for Windows download.
    #[serde(default)]
    pub sha256_windows: Option<String>,
    /// Expected SHA-256 hash for Windows setup installer.
    #[serde(default)]
    pub sha256_windows_setup: Option<String>,
    /// Archive for macOS builds.
    #[serde(default)]
    pub url_macos: Option<String>,
    /// Expected SHA-256 hash for macOS archive.
    #[serde(default)]
    pub sha256_macos: Option<String>,
    /// Expected SHA-256 hash for Linux download.
    #[serde(default)]
    pub sha256_linux: Option<String>,
    /// Expected SHA-256 hash for Linux AppImage.
    #[serde(default)]
    pub sha256_appimage: Option<String>,
    /// Fallback SHA-256 hash for any platform.
    #[serde(default)]
    pub sha256: Option<String>,
}

impl UpdateInfo {
    /// Strips leading 'v' / 'V' and whitespace for display.
    pub fn display_version(&self) -> &str {
        self.version
            .trim()
            .trim_start_matches(['v', 'V'])
    }

    /// Returns true if this feed entry is strictly newer than the running binary.
    pub fn is_newer_than_current(&self) -> bool {
        is_newer_version(&self.version, current_version())
    }

    /// Returns the expected SHA-256 checksum for the current platform if published.
    pub fn expected_sha256(&self) -> Option<&str> {
        #[cfg(target_os = "windows")]
        {
            self.sha256_windows.as_deref().or(self.sha256.as_deref())
        }
        #[cfg(target_os = "macos")]
        {
            self.sha256_macos.as_deref().or(self.sha256.as_deref())
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            if std::env::var("APPIMAGE").is_ok() && self.sha256_appimage.is_some() {
                self.sha256_appimage.as_deref()
            } else {
                self.sha256_linux
                    .as_deref()
                    .or(self.sha256_appimage.as_deref())
                    .or(self.sha256.as_deref())
            }
        }
    }

    /// The direct download archive or binary for the current platform.
    pub fn platform_download_url(&self) -> Option<&str> {
        #[cfg(target_os = "windows")]
        {
            // For in-app binary replacement, prefer portable zip archive over standalone installer .exe.
            if let Some(ref p) = self.url_windows_portable {
                return Some(p.as_str());
            }
            if let Some(ref w) = self.url_windows {
                if !w.to_ascii_lowercase().ends_with("_setup.exe") {
                    return Some(w.as_str());
                }
            }
            self.url_windows.as_deref().or(self.url_windows_portable.as_deref())
        }
        #[cfg(not(target_os = "windows"))]
        {
            if std::env::var("APPIMAGE").is_ok() && self.url_appimage.is_some() {
                self.url_appimage.as_deref()
            } else {
                self.url_linux.as_deref().or(self.url_appimage.as_deref())
            }
        }
    }

    /// Where a click on the banner should land: this platform's archive first,
    /// the other platform's as a distant second (a Linux user handed the
    /// Windows link can still see the page it came from), the project page
    /// last.
    pub fn landing_url(&self) -> Option<&str> {
        #[cfg(target_os = "windows")]
        {
            if crate::portable::enabled() {
                self.url_windows_portable
                    .as_deref()
                    .or(self.url_windows.as_deref())
                    .or(self.url_windows_setup.as_deref())
                    .or(self.url_linux.as_deref())
                    .or(self.page.as_deref())
            } else {
                self.url_windows_setup
                    .as_deref()
                    .or(self.url_windows.as_deref())
                    .or(self.url_windows_portable.as_deref())
                    .or(self.url_linux.as_deref())
                    .or(self.page.as_deref())
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.url_linux
                .as_deref()
                .or(self.url_appimage.as_deref())
                .or(self.url_windows.as_deref())
                .or(self.page.as_deref())
        }
    }
}

/// Cached check payload stored on disk. The URL is part of the key: a cache
/// filled from yesterday's mirror must not answer for today's.
#[derive(Debug, Serialize, Deserialize)]
struct CachedCheck {
    checked_at_unix: u64,
    url: String,
    info: UpdateInfo,
}

fn cache_path() -> PathBuf {
    std::env::temp_dir().join("open_antigravity_update_feed.json")
}

/// Compares two version strings (e.g. "2.11.0_4" vs "2.11.0", "2.17.0.3" vs
/// "2.17.0"). Returns true if `remote` is strictly newer than `current`.
pub fn is_newer_version(remote: &str, current: &str) -> bool {
    let parse_segments = |v: &str| -> Vec<u64> {
        let clean = v.trim().trim_start_matches(['v', 'V']);
        clean
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<u64>().ok())
            .collect()
    };

    let r_parts = parse_segments(remote);
    let c_parts = parse_segments(current);

    let max_len = r_parts.len().max(c_parts.len());
    for i in 0..max_len {
        let r = r_parts.get(i).copied().unwrap_or(0);
        let c = c_parts.get(i).copied().unwrap_or(0);
        if r > c {
            return true;
        } else if r < c {
            return false;
        }
    }
    false
}

/// Synchronously fetches and parses the feed, following redirects.
pub fn fetch_update_info() -> Result<UpdateInfo, String> {
    let url = update_url()
        .ok_or_else(|| "URL проверки обновлений не задан (OAG_UPDATE_URL)".to_string())?;
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cachebusting_url = if url.contains('?') {
        format!("{url}&_t={now_ts}")
    } else {
        format!("{url}?_t={now_ts}")
    };
    let mut current = parse_url(&cachebusting_url)?;

    for _ in 0..=MAX_REDIRECTS {
        let (status, location, body) = http_request(&current)?;
        match status {
            200 => {
                if let Some(pubkey_hex) = signature::configured_pubkey_hex() {
                    let sig_url = if let Some((base, q)) = url.split_once('?') {
                        format!("{base}.sig?{q}")
                    } else {
                        format!("{url}.sig")
                    };
                    let sig_parsed = parse_url(&sig_url)?;
                    let (sig_status, _, sig_body) = http_request(&sig_parsed)?;
                    if sig_status != 200 {
                        return Err(format!("не удалось получить подпись version.json.sig (HTTP {sig_status})"));
                    }
                    let sig_hex = String::from_utf8_lossy(&sig_body);
                    signature::verify_ed25519_hex(&body, pubkey_hex, &sig_hex)?;
                }
                let info: UpdateInfo = serde_json::from_slice(&body).map_err(|e| {
                    format!(
                        "failed to parse version.json ({}): {}",
                        String::from_utf8_lossy(body.get(..200.min(body.len())).unwrap_or(&[])),
                        e
                    )
                })?;
                return Ok(info);
            }
            301 | 302 | 303 | 307 | 308 => {
                let loc = location
                    .ok_or_else(|| format!("сервер вернул {status} без Location"))?;
                current = resolve_redirect(&current, &loc)?;
            }
            s => {
                return Err(format!(
                    "сервер обновлений вернул статус {s} ({}:{})",
                    current.host, current.port
                ))
            }
        }
    }
    Err(format!("слишком много перенаправлений (>{MAX_REDIRECTS})"))
}

/// Fetches one small JSON document from an allowlisted host, following
/// redirects. The TLS, chunked-body and redirect handling is the same stack the
/// update feed uses; callers must not reimplement it. Every hop is checked
/// against the allowlist, so a redirect cannot turn this into an arbitrary URL
/// fetch.
pub fn fetch_document(url: &str, allowed_hosts: &[&str]) -> Result<Vec<u8>, String> {
    let mut current = parse_url(url)?;
    for _ in 0..=MAX_REDIRECTS {
        if !current.tls {
            return Err(format!(
                "only https:// documents are allowed: {}",
                current.host
            ));
        }
        if !allowed_hosts
            .iter()
            .any(|host| host.eq_ignore_ascii_case(&current.host))
        {
            return Err(format!("host {} is not on the allowlist", current.host));
        }
        let (status, location, body) = http_request(&current)?;
        match status {
            200 => return Ok(body),
            301 | 302 | 303 | 307 | 308 => {
                let loc = location.ok_or_else(|| format!("сервер вернул {status} без Location"))?;
                current = resolve_redirect(&current, &loc)?;
            }
            s => return Err(format!("документ вернул статус {s} ({})", current.host)),
        }
    }
    Err(format!("слишком много перенаправлений (>{MAX_REDIRECTS})"))
}

/// Computes retry delay after consecutive check failures with deterministic
/// bounded jitter (0..20%) so clients do not synchronize retries after an outage.
fn backoff_delay(consecutive_errors: u32, jitter_seed: u64) -> Duration {
    let idx = (consecutive_errors.saturating_sub(1) as usize).min(ERROR_BACKOFF.len() - 1);
    let base_ms = ERROR_BACKOFF[idx].as_millis() as u64;
    let jitter_window = base_ms / 5;
    let jitter_ms = if jitter_window > 0 {
        jitter_seed % jitter_window
    } else {
        0
    };
    Duration::from_millis(base_ms + jitter_ms)
}

fn write_cache_atomic(path: &std::path::Path, serialized: &str) -> io::Result<()> {
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let res = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(serialized.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Checks the feed, using the on-disk cache only within `CACHE_FRESH_TTL` for
/// instant frame-0 startup display. `force = true` skips the cache — that is
/// what the manual «Проверить обновления» button and live refresh use. An
/// update returns `Ok(Some(info))`; a feed matching the running version returns
/// `Ok(None)`.
pub fn check_update_cached(force: bool) -> Result<Option<UpdateInfo>, String> {
    let url = update_url()
        .ok_or_else(|| "URL проверки обновлений не задан (OAG_UPDATE_URL)".to_string())?;
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let path = cache_path();
    if !force {
        if let Some(cached) = load_fresh_cache(&path, &url, now_unix) {
            return Ok(cached.is_newer_than_current().then_some(cached));
        }
    }

    let info = fetch_update_info()?;
    let cache_entry = CachedCheck {
        checked_at_unix: now_unix,
        url: url.clone(),
        info: info.clone(),
    };
    if let Ok(serialized) = serde_json::to_string(&cache_entry) {
        let _ = write_cache_atomic(&path, &serialized);
    }

    if info.is_newer_than_current() {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

/// The manual check the «Проверить обновления» button runs: always on the
/// wire, never answered from the cache. Its result goes to a place the user
/// is looking at, so errors are returned, not swallowed.
pub fn manual_check() -> Result<Option<UpdateInfo>, String> {
    check_update_cached(true)
}

/// Watches the feed for as long as the receiver lives.
///
/// Checked immediately on startup (serving from cache if available on frame 0,
/// followed by an immediate live network verification) and then every
/// `CHECK_INTERVAL`, or faster with jittered `ERROR_BACKOFF` after failures.
/// For immediate cooperative shutdown, use `spawn_watch_stoppable`.
pub fn spawn_watch(tx: std::sync::mpsc::Sender<UpdateInfo>, wake: Box<dyn Fn() + Send>) {
    spawn_watch_inner(tx, None, wake);
}

#[allow(dead_code)]
pub fn spawn_watch_stoppable(
    tx: std::sync::mpsc::Sender<UpdateInfo>,
    stop_rx: std::sync::mpsc::Receiver<()>,
    wake: Box<dyn Fn() + Send>,
) {
    spawn_watch_inner(tx, Some(stop_rx), wake);
}

fn wait_for_next_check(stop_rx: Option<&std::sync::mpsc::Receiver<()>>, delay: Duration) -> bool {
    match stop_rx {
        Some(rx) => match rx.recv_timeout(delay) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => true,
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => false,
        },
        None => {
            std::thread::sleep(delay);
            true
        }
    }
}

fn spawn_watch_inner(
    tx: std::sync::mpsc::Sender<UpdateInfo>,
    stop_rx: Option<std::sync::mpsc::Receiver<()>>,
    wake: Box<dyn Fn() + Send>,
) {
    if update_url().is_none() {
        return;
    }
    std::thread::Builder::new()
        .name("update-watch".to_string())
        .spawn(move || {
            // 1. Instant cache check: if a newer release was already cached, show it on frame 0
            if let Ok(Some(cached_info)) = check_update_cached(false) {
                if tx.send(cached_info).is_err() {
                    return;
                }
                wake();
            }

            let mut consecutive_errors: u32 = 0;

            // 2. Immediate live network check on startup to discover newly published versions
            match check_update_cached(true) {
                Ok(Some(info)) => {
                    if tx.send(info).is_err() {
                        return;
                    }
                    wake();
                }
                Ok(None) => {}
                Err(_e) => {
                    consecutive_errors = 1;
                    #[cfg(debug_assertions)]
                    eprintln!("startup update check failed: {}", _e);
                }
            }

            // 3. Periodic background check with jittered exponential backoff on errors
            loop {
                let wait = if consecutive_errors == 0 {
                    CHECK_INTERVAL
                } else {
                    let seed = (std::process::id() as u64)
                        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        ^ SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_nanos() as u64)
                            .unwrap_or(0);
                    backoff_delay(consecutive_errors, seed)
                };
                if !wait_for_next_check(stop_rx.as_ref(), wait) {
                    return;
                }
                match check_update_cached(true) {
                    Ok(Some(info)) => {
                        consecutive_errors = 0;
                        if tx.send(info).is_err() {
                            return;
                        }
                        wake();
                    }
                    Ok(None) => {
                        consecutive_errors = 0;
                    }
                    Err(_e) => {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        #[cfg(debug_assertions)]
                        eprintln!("periodic update check failed: {}", _e);
                    }
                }
            }
        })
        .ok();
}

/// Throttles download progress callbacks so high-speed streams do not spam the
/// UI thread with a repaint on every TCP read.
struct ProgressGate {
    last_bytes: usize,
    last_percent: Option<u8>,
    last_emit: Option<std::time::Instant>,
}

impl ProgressGate {
    fn new() -> Self {
        Self {
            last_bytes: 0,
            last_percent: None,
            last_emit: None,
        }
    }

    fn should_emit(
        &mut self,
        downloaded: usize,
        total: Option<usize>,
        now: std::time::Instant,
    ) -> bool {
        let percent = total.filter(|&t| t > 0).map(|t| {
            ((downloaded as f64 / t as f64) * 100.0).min(100.0) as u8
        });
        let finished = total.is_some_and(|t| t > 0 && downloaded >= t);
        let first = self.last_emit.is_none();
        let pct_changed = percent.is_some() && percent != self.last_percent;
        let enough_bytes = downloaded.saturating_sub(self.last_bytes) >= PROGRESS_MIN_BYTES;
        let enough_time = self
            .last_emit
            .is_some_and(|at| now.saturating_duration_since(at) >= PROGRESS_MIN_INTERVAL);
        if first || finished || pct_changed || enough_bytes || enough_time {
            self.last_bytes = downloaded;
            self.last_percent = percent;
            self.last_emit = Some(now);
            true
        } else {
            false
        }
    }
}

/// Progress state during auto-update.
#[derive(Debug, Clone)]
pub enum UpdateProgress {
    Downloading { percent: u8, text: String },
    Verifying,
    Extracting,
    Restarting,
    Failed(String),
}

enum DownloadResult {
    Done,
    Redirect(String),
}

fn stream_download_or_redirect<S: Read + Write>(
    stream: &mut S,
    url: &ParsedUrl,
    dest_path: &std::path::Path,
    on_progress: &dyn Fn(usize, Option<usize>),
) -> Result<DownloadResult, String> {
    let req = format!(
        "GET {} HTTP/1.1\r\n\
         Host: {}\r\n\
         User-Agent: open_antigravity/{}\r\n\
         Accept: */*\r\n\
         Accept-Encoding: identity\r\n\
         Connection: close\r\n\r\n",
        url.path,
        url.host,
        current_version()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("failed to send HTTP request: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("failed to flush HTTP request: {e}"))?;

    let mut header_buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_delim_pos;
    loop {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("failed to read response headers: {e}"))?;
        if n == 0 {
            return Err("connection closed before HTTP headers finished".to_string());
        }
        header_buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = header_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_delim_pos = pos;
            break;
        }
        if header_buf.len() > 64 * 1024 {
            return Err("response headers exceeded limit (>64KB)".to_string());
        }
    }

    let header_str = String::from_utf8_lossy(&header_buf[..header_delim_pos]);
    let initial_body = &header_buf[header_delim_pos + 4..];

    let mut lines = header_str.lines();
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("unreadable status line: {status_line}"))?;

    let mut location = None;
    let mut content_length = None;
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("location:") {
            location = Some(line[9..].trim().to_string());
        } else if lower.starts_with("content-length:") {
            content_length = line[15..].trim().parse::<usize>().ok();
        }
    }

    if (300..400).contains(&status) {
        let loc = location.ok_or_else(|| format!("HTTP {status} redirect without Location header"))?;
        return Ok(DownloadResult::Redirect(loc));
    }

    if status != 200 {
        if status == 404 {
            return Err("сервер вернул HTTP статус 404 (файлы релиза ещё загружаются на GitHub, подождите 2-3 минуты)".to_string());
        }
        return Err(format!("сервер вернул HTTP статус {status}"));
    }

    let mut file = fs::File::create(dest_path)
        .map_err(|e| format!("не удалось создать файл для сохранения {}: {e}", dest_path.display()))?;

    let mut downloaded = 0;
    if !initial_body.is_empty() {
        file.write_all(initial_body)
            .map_err(|e| format!("ошибка записи в файл: {e}"))?;
        downloaded += initial_body.len();
        on_progress(downloaded, content_length);
    }

    let mut buf = [0u8; 32768];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                file.write_all(&buf[..n])
                    .map_err(|e| format!("ошибка записи в файл: {e}"))?;
                downloaded += n;
                on_progress(downloaded, content_length);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("ошибка загрузки: {e}")),
        }
    }
    file.flush()
        .map_err(|e| format!("ошибка сохранения файла: {e}"))?;

    if let Some(expected) = content_length {
        if downloaded < expected {
            return Err(format!(
                "загрузка прервана: получено {downloaded} из {expected} байт"
            ));
        }
    }

    Ok(DownloadResult::Done)
}

/// Streams a file download from `url` directly to `dest_path`, following redirects.
pub fn download_file(
    url: &str,
    dest_path: &std::path::Path,
    on_progress: &dyn Fn(usize, Option<usize>),
) -> Result<(), String> {
    let mut current = parse_url(url)?;

    for _ in 0..=MAX_REDIRECTS {
        let mut sock = connect_tcp(&current.host, current.port)?;
        if current.tls {
            let server_name = ServerName::try_from(current.host.clone())
                .map_err(|e| format!("invalid TLS server name {}: {}", current.host, e))?;
            let mut conn = ClientConnection::new(tls_config(), server_name)
                .map_err(|e| format!("failed to initialize TLS: {}", e))?;
            let mut stream = rustls::Stream::new(&mut conn, &mut sock);
            match stream_download_or_redirect(&mut stream, &current, dest_path, on_progress)? {
                DownloadResult::Done => return Ok(()),
                DownloadResult::Redirect(loc) => {
                    current = resolve_redirect(&current, &loc)?;
                }
            }
        } else {
            match stream_download_or_redirect(&mut sock, &current, dest_path, on_progress)? {
                DownloadResult::Done => return Ok(()),
                DownloadResult::Redirect(loc) => {
                    current = resolve_redirect(&current, &loc)?;
                }
            }
        }
    }
    Err(format!("слишком много перенаправлений (>{MAX_REDIRECTS})"))
}

fn is_update_binary(path: &std::path::Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        name == "open_antigravity" || name.ends_with(".AppImage")
    }
}

fn collect_binaries(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_binaries(&path, out);
        } else if path.is_file() && is_update_binary(&path) {
            out.push(path);
        }
    }
}

fn find_binary_in_dir(dir: &std::path::Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    collect_binaries(dir, &mut candidates);

    #[cfg(target_os = "windows")]
    {
        for c in &candidates {
            if let Some(name) = c.file_name().and_then(|n| n.to_str()) {
                if name.eq_ignore_ascii_case("OpenAntigravity.exe")
                    || name.eq_ignore_ascii_case("open_antigravity.exe")
                {
                    return Some(c.clone());
                }
            }
        }
        candidates.into_iter().next()
    }
    #[cfg(not(target_os = "windows"))]
    {
        for c in &candidates {
            if let Some(name) = c.file_name().and_then(|n| n.to_str()) {
                if name == "open_antigravity" || name.ends_with(".AppImage") {
                    return Some(c.clone());
                }
            }
        }
        candidates.into_iter().next()
    }
}

/// Computes the hex SHA-256 checksum of a file.
pub fn compute_file_sha256(path: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path)
        .map_err(|e| format!("не удалось открыть файл для проверки хеша: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("ошибка чтения файла при вычислении хеша: {e}")),
        }
    }
    let result = hasher.finalize();
    Ok(format!("{:x}", result))
}

/// Verifies that `path` matches a non-empty 64-char hex SHA-256 checksum.
/// Fails closed if the expected hash is missing, empty, or malformed.
pub fn verify_file_sha256(path: &std::path::Path, expected_hex: &str) -> Result<(), String> {
    let clean_expected = expected_hex.trim().to_ascii_lowercase();
    if clean_expected.len() != 64 || !clean_expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("отсутствует или некорректна контрольная сумма SHA-256".to_string());
    }
    let actual = compute_file_sha256(path)?;
    if actual == clean_expected {
        Ok(())
    } else {
        Err(format!(
            "контрольная сумма не совпадает (ожидалось: {}, получено: {})",
            clean_expected, actual
        ))
    }
}

struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn staging_suffix() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut mixed = (nanos as u64)
        ^ ((nanos >> 64) as u64).rotate_left(17)
        ^ ((std::process::id() as u64) << 32)
        ^ seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    mixed ^= mixed >> 33;
    mixed = mixed.wrapping_mul(0xff51_afd7_ed55_8ccd);
    mixed ^= mixed >> 33;
    mixed
}

fn create_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

/// Creates a uniquely named staging directory (`0700` on Unix) so shared
/// `/tmp` names cannot be pre-created or symlinked by another local user.
fn create_staging_dir(prefix: &str) -> Result<StagingDir, String> {
    let base = std::env::temp_dir();
    let seed = staging_suffix();
    for attempt in 0..16_u64 {
        let suffix = seed
            .wrapping_add(attempt.wrapping_mul(0x9e37_79b9_7f4a_7c15))
            .rotate_left((attempt as u32).wrapping_mul(7));
        let path = base.join(format!("{prefix}{suffix:016x}"));
        match create_private_dir(&path) {
            Ok(()) => return Ok(StagingDir { path }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("не удалось создать временную папку: {e}")),
        }
    }
    Err("не удалось подобрать уникальное имя временной папки".to_string())
}

fn load_fresh_cache(path: &std::path::Path, url: &str, now_unix: u64) -> Option<UpdateInfo> {
    let data = fs::read_to_string(path).ok()?;
    let cached = serde_json::from_str::<CachedCheck>(&data).ok()?;
    if cached.url != url || now_unix < cached.checked_at_unix {
        return None;
    }
    let elapsed = Duration::from_secs(now_unix - cached.checked_at_unix);
    (elapsed < CACHE_FRESH_TTL).then_some(cached.info)
}

fn sweep_stale_update_dirs(temp: &std::path::Path) {
    let Ok(entries) = fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_stale_dir = path.is_dir()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("oag_update_"));
        if is_stale_dir {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn sweep_stale_old_exes(current_exe: &std::path::Path) {
    let Some(parent) = current_exe.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_old = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with("OpenAntigravity") && name.contains(".old"));
        if is_old {
            let _ = fs::remove_file(&path);
        }
    }
}

fn replace_exe_in_place(new_exe: &std::path::Path, current_exe: &std::path::Path, old_exe: &std::path::Path) -> bool {
    for _ in 0..15 {
        if fs::rename(current_exe, old_exe).is_err() {
            std::thread::sleep(Duration::from_millis(150));
            continue;
        }
        let mut copied = false;
        for _ in 0..10 {
            if fs::copy(new_exe, current_exe).is_ok() {
                copied = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if copied {
            let _ = fs::remove_file(old_exe);
            if let Some(parent) = new_exe.parent() {
                if parent.starts_with(std::env::temp_dir()) {
                    let _ = fs::remove_dir_all(parent);
                }
            }
            return true;
        }
        let _ = fs::rename(old_exe, current_exe);
        std::thread::sleep(Duration::from_millis(150));
    }
    false
}

/// Extracts update archive and returns path to the extracted binary.
pub fn extract_and_apply_update(archive_path: &std::path::Path) -> Result<PathBuf, String> {
    let temp = std::env::temp_dir();
    sweep_stale_update_dirs(&temp);

    let extract_dir = temp.join(format!("oag_update_{}", std::process::id()));
    if extract_dir.exists() {
        let _ = fs::remove_dir_all(&extract_dir);
    }
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("не удалось создать папку распаковки: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        let mut tar_cmd = std::process::Command::new("tar");
        tar_cmd.arg("-xf").arg(archive_path).arg("-C").arg(&extract_dir);
        let tar_ok = crate::utils::bounded_output(
            crate::utils::no_window(&mut tar_cmd),
            Duration::from_secs(60),
        )
        .is_some_and(|o| o.status.success());

        if !tar_ok {
            let escaped_archive = archive_path.display().to_string().replace('\'', "''");
            let escaped_dest = extract_dir.display().to_string().replace('\'', "''");
            let ps_script = format!(
                "Expand-Archive -Path '{escaped_archive}' -DestinationPath '{escaped_dest}' -Force"
            );
            let ps_ok = crate::utils::powershell_within(&ps_script, Duration::from_secs(60))
                .is_some_and(|o| o.status.success());
            if !ps_ok {
                return Err("не удалось распаковать архив обновления".to_string());
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let mut tar_cmd = std::process::Command::new("tar");
        tar_cmd
            .arg("-xzf")
            .arg(archive_path)
            .arg("-C")
            .arg(&extract_dir);
        let tar_ok = crate::utils::bounded_output(&mut tar_cmd, Duration::from_secs(60))
            .is_some_and(|o| o.status.success());
        if !tar_ok {
            return Err("не удалось распаковать архив обновления".to_string());
        }
    }

    find_binary_in_dir(&extract_dir)
        .ok_or_else(|| "бинарный файл приложения не найден в архиве обновления".to_string())
}

/// Replaces current binary with `new_exe` and restarts the process.
pub fn restart_with_new_binary(new_exe: &std::path::Path) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("не удалось определить путь к текущему приложению: {e}"))?;
    let current_pid = std::process::id();

    // Prepare arguments for restarted process: forward user arguments, strip any previous --wait-pid,
    // and append --wait-pid <current_pid> so the new instance waits for this one to exit and release its locks.
    let mut clean_args: Vec<String> = Vec::new();
    let mut skip_next = false;
    for arg in std::env::args().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--wait-pid" {
            skip_next = true;
            continue;
        }
        clean_args.push(arg);
    }
    clean_args.push("--wait-pid".to_string());
    clean_args.push(current_pid.to_string());

    #[cfg(target_os = "windows")]
    {
        // Whether the relay was installed before the update. It must be
        // re-installed from the NEW exe below: the relay lives in %ProgramData%,
        // and replacing only the window's exe used to leave the old relay
        // running with the old build (including old bug fixes) until the user
        // happened to press «Активировать». Remember the wish before stopping
        // anything, so an update never silently switches the bypass on.
        let relay_wanted = crate::portable::enabled() || crate::platform::service::is_enabled();

        // 1. Terminate all background processes holding current_exe
        crate::platform::service::stop_all_background();

        // 2. Generate unique .old file name to avoid collision with stale locked files
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let old_exe = current_exe.with_extension(format!("exe.old.{}", stamp));

        // Clean up any stale old files in the directory if possible
        sweep_stale_old_exes(&current_exe);

        // 3. Retry loop for in-place replacement (handles brief AV scans or lock releases)
        let in_place_ok = replace_exe_in_place(new_exe, &current_exe, &old_exe);

        if in_place_ok {
            // Reinstall the relay from the new exe before restarting the window,
            // but only if it was wanted. `enable()` copies current_exe() (now the
            // new build) into %ProgramData%, re-registers the task and starts it.
            // Failure is non-fatal: the window still updates and the relay's own
            // next enable/repair will bring it current.
            if relay_wanted {
                if let Err(e) = crate::platform::service::ensure_running() {
                    crate::dns_forwarder::log_proxy(&format!(
                        "после обновления не удалось переустановить службу: {e}"
                    ));
                }
            }
            crate::platform::single_instance::release_active_lock();
            let mut cmd = std::process::Command::new(&current_exe);
            cmd.args(&clean_args);
            cmd.spawn()
                .map_err(|e| format!("не удалось перезапустить обновлённое приложение: {e}"))?;
            std::process::exit(0);
        }

        // 4. In-place replacement failed (e.g. Program Files permissions).
        // Relaunch elevated via helper with UAC prompt, forwarding --wait-pid so the helper waits for this process to exit.
        let helper_params = format!("--apply-update \"{}\" --wait-pid {}", new_exe.display(), current_pid);
        if crate::utils::relaunch_elevated_with(&helper_params) {
            crate::platform::single_instance::release_active_lock();
            std::process::exit(0);
        }

        Err("не удалось обновить исполняемый файл (отказано в доступе)".to_string())
    }

    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(appimage_path) = std::env::var("APPIMAGE") {
            let target = PathBuf::from(appimage_path);
            let old = target.with_extension("AppImage.old");
            if old.exists() {
                let _ = fs::remove_file(&old);
            }
            let _ = fs::rename(&target, &old);
            fs::copy(new_exe, &target)
                .map_err(|e| format!("не удалось обновить AppImage: {e}"))?;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));

            crate::platform::single_instance::release_active_lock();

            let mut cmd = std::process::Command::new(&target);
            cmd.args(&clean_args);
            cmd.spawn()
                .map_err(|e| format!("не удалось перезапустить AppImage: {e}"))?;
            std::process::exit(0);
        } else {
            let old = current_exe.with_extension("old");
            if old.exists() {
                let _ = fs::remove_file(&old);
            }
            let _ = fs::rename(&current_exe, &old);
            fs::copy(new_exe, &current_exe)
                .map_err(|e| format!("не удалось заменить бинарник: {e}"))?;
            let _ = fs::set_permissions(&current_exe, fs::Permissions::from_mode(0o755));

            crate::platform::single_instance::release_active_lock();

            let mut cmd = std::process::Command::new(&current_exe);
            cmd.args(&clean_args);
            cmd.spawn()
                .map_err(|e| format!("не удалось перезапустить приложение: {e}"))?;
            std::process::exit(0);
        }
    }
}

/// Helper executed when launched with `--apply-update <new_binary>`.
/// This runs elevated, replaces the application binary, and relaunches it normally.
pub fn run_apply_update_helper(new_exe_str: &str) {
    let new_exe = PathBuf::from(new_exe_str);
    let current_exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            crate::utils::message_box("Open Antigravity Update", &format!("Ошибка пути: {e}"));
            std::process::exit(1);
        }
    };

    // If --wait-pid was provided, wait for the previous instance to exit
    if let Some(pos) = std::env::args().position(|a| a == "--wait-pid") {
        if let Some(pid_str) = std::env::args().nth(pos + 1) {
            if let Ok(pid) = pid_str.parse::<u32>() {
                crate::platform::single_instance::wait_for_process_exit(pid);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        // Remember the relay's state before replacing the exe; reinstall it
        // from the new build below only if it was already wanted.
        let relay_wanted = crate::portable::enabled() || crate::platform::service::is_enabled();

        // 1. Terminate all background relays and watchdogs that might still hold current_exe
        crate::platform::service::stop_all_background();

        // Extra settle time for Windows kernel to close handles
        std::thread::sleep(Duration::from_millis(250));

        // 2. Generate unique .old file name
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let old_exe = current_exe.with_extension(format!("exe.old.{}", stamp));

        // Clean up any stale old files in the directory if possible
        sweep_stale_old_exes(&current_exe);

        // 3. Retry loop: up to 30 attempts with 200ms delays (6 seconds total)
        // Handles file locks by antivirus scanners, lingering parent handles, etc.
        let mut rename_ok = false;
        let mut last_rename_err = String::new();
        for _ in 0..30 {
            match fs::rename(&current_exe, &old_exe) {
                Ok(_) => {
                    rename_ok = true;
                    break;
                }
                Err(e) => {
                    last_rename_err = e.to_string();
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }

        if !rename_ok {
            crate::utils::message_box(
                "Open Antigravity Update",
                &format!("Не удалось подготовить замену исполняемого файла: {last_rename_err}"),
            );
            std::process::exit(1);
        }

        let mut copy_ok = false;
        let mut last_copy_err = String::new();
        for _ in 0..25 {
            match fs::copy(&new_exe, &current_exe) {
                Ok(_) => {
                    copy_ok = true;
                    break;
                }
                Err(e) => {
                    last_copy_err = e.to_string();
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }

        if !copy_ok {
            let _ = fs::rename(&old_exe, &current_exe);
            crate::utils::message_box(
                "Open Antigravity Update",
                &format!("Не удалось скопировать обновлённый файл: {last_copy_err}"),
            );
            std::process::exit(1);
        }

        // Clean up old_exe
        let _ = fs::remove_file(&old_exe);

        // Reinstall the relay from the new exe (now at current_exe) if it was
        // wanted, so a button-driven update carries the fix into %ProgramData%
        // instead of leaving the old relay running. Non-fatal on failure.
        if relay_wanted {
            if let Err(e) = crate::platform::service::ensure_running() {
                crate::dns_forwarder::log_proxy(&format!(
                    "после обновления не удалось переустановить службу: {e}"
                ));
            }
        }

        // Clean up temporary extraction folder if it sits in temp
        if let Some(parent) = new_exe.parent() {
            let temp = std::env::temp_dir();
            if parent.starts_with(&temp) {
                let _ = fs::remove_dir_all(parent);
            }
        }

        // Spawn updated application normally (without helper flags)
        let mut clean_args: Vec<String> = Vec::new();
        let mut skip_next = false;
        for arg in std::env::args().skip(1) {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--apply-update" || arg == "--wait-pid" {
                skip_next = true;
                continue;
            }
            clean_args.push(arg);
        }

        let mut cmd = std::process::Command::new(&current_exe);
        cmd.args(&clean_args);
        if let Err(e) = cmd.spawn() {
            crate::utils::message_box(
                "Open Antigravity Update",
                &format!("Не удалось запустить обновлённое приложение: {e}"),
            );
            std::process::exit(1);
        }
        std::process::exit(0);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = new_exe;
        std::process::exit(0);
    }
}

/// Performs a full auto-update in background: download, extract, replace, restart.
pub fn perform_auto_update(
    info: &UpdateInfo,
    progress_tx: std::sync::mpsc::Sender<UpdateProgress>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let Some(url) = info.platform_download_url() else {
        let _ = progress_tx.send(UpdateProgress::Failed(
            "ссылка на скачивание для вашей платформы отсутствует".to_string(),
        ));
        wake();
        return;
    };

    if url.to_ascii_lowercase().ends_with("_setup.exe") {
        let _ = progress_tx.send(UpdateProgress::Failed(
            "Для обновления требуется zip-архив приложения, а не exe-установщик.".to_string(),
        ));
        wake();
        return;
    }

    let staging = match create_staging_dir("oag_stage_") {
        Ok(dir) => dir,
        Err(e) => {
            let _ = progress_tx.send(UpdateProgress::Failed(e));
            wake();
            return;
        }
    };
    let file_name = if url.ends_with(".AppImage") {
        "open_antigravity_update.AppImage"
    } else if url.ends_with(".tar.gz") {
        "open_antigravity_update.tar.gz"
    } else {
        "open_antigravity_update.zip"
    };
    let archive_path = staging.path().join(file_name);

    let tx_clone = progress_tx.clone();
    let wake_cb = wake.clone();

    let progress_gate = std::sync::Mutex::new(ProgressGate::new());
    let on_progress = move |downloaded: usize, total: Option<usize>| {
        let should_send = progress_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .should_emit(downloaded, total, std::time::Instant::now());
        if !should_send {
            return;
        }
        let (percent, text) = match total {
            Some(tot) if tot > 0 => {
                let p = ((downloaded as f64 / tot as f64) * 100.0).min(100.0) as u8;
                let mb_down = downloaded as f64 / (1024.0 * 1024.0);
                let mb_tot = tot as f64 / (1024.0 * 1024.0);
                (p, format!("{:.1} / {:.1} МБ ({}%)", mb_down, mb_tot, p))
            }
            _ => {
                let mb_down = downloaded as f64 / (1024.0 * 1024.0);
                (0, format!("{:.1} МБ", mb_down))
            }
        };
        let _ = tx_clone.send(UpdateProgress::Downloading { percent, text });
        wake_cb();
    };

    if let Err(e) = download_file(url, &archive_path, &on_progress) {
        let _ = progress_tx.send(UpdateProgress::Failed(format!("Ошибка загрузки: {e}")));
        wake();
        return;
    }

    // Fail closed: never install an update binary unless the feed supplies a valid SHA-256.
    let Some(expected_hash) = info.expected_sha256() else {
        let _ = progress_tx.send(UpdateProgress::Failed(
            "Обновление отклонено: фид не содержит контрольную сумму SHA-256.".to_string(),
        ));
        wake();
        return;
    };
    let _ = progress_tx.send(UpdateProgress::Verifying);
    wake();
    if let Err(e) = verify_file_sha256(&archive_path, expected_hash) {
        let _ = progress_tx.send(UpdateProgress::Failed(format!(
            "Ошибка проверки целостности: {e}"
        )));
        wake();
        return;
    }

    let new_binary = if url.ends_with(".AppImage") {
        let dest = std::env::temp_dir().join(format!("oag_appimage_{:016x}.AppImage", staging_suffix()));
        if let Err(e) = fs::rename(&archive_path, &dest).or_else(|_| fs::copy(&archive_path, &dest).map(|_| ())) {
            let _ = progress_tx.send(UpdateProgress::Failed(format!("Ошибка подготовки AppImage: {e}")));
            wake();
            return;
        }
        dest
    } else {
        let _ = progress_tx.send(UpdateProgress::Extracting);
        wake();
        match extract_and_apply_update(&archive_path) {
            Ok(bin) => bin,
            Err(e) => {
                let _ = progress_tx.send(UpdateProgress::Failed(format!("Ошибка установки: {e}")));
                wake();
                return;
            }
        }
    };

    let _ = progress_tx.send(UpdateProgress::Restarting);
    wake();
    std::thread::sleep(Duration::from_millis(600));

    if let Err(e) = restart_with_new_binary(&new_binary) {
        let _ = progress_tx.send(UpdateProgress::Failed(format!("Ошибка перезапуска: {e}")));
        wake();
    }
}

#[cfg(test)]
mod tests;
