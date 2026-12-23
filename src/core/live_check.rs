//! Live end-to-end verification using `agy models` through the local proxy.
//!
//! Unlike a TCP port check, this runs a real CLI request and classifies failure
//! modes (`region`, `quota`, `auth`, `timeout`, `unpatched`, `http`) so users
//! and scripts receive an actionable verdict instead of a bare exit code.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

const LIVE_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Structured failure class returned by [`probe_agy_models`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    MissingCli,
    Region,
    Quota,
    Auth,
    Timeout,
    Unpatched,
    Http,
    Other,
}

impl FailureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::MissingCli => "missing_cli",
            Self::Region => "region",
            Self::Quota => "quota",
            Self::Auth => "auth",
            Self::Timeout => "timeout",
            Self::Unpatched => "unpatched",
            Self::Http => "http",
            Self::Other => "other",
        }
    }
}

/// Outcome of a live `agy models` check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveCheckReport {
    pub ok: bool,
    pub models: usize,
    pub failure: Option<FailureKind>,
    pub detail: String,
    pub proxy_url: String,
}

/// Classifies raw `agy models` process output without running any subprocess.
pub fn classify_output(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    timed_out: bool,
) -> (bool, usize, Option<FailureKind>, String) {
    if timed_out {
        return (
            false,
            0,
            Some(FailureKind::Timeout),
            "превышен таймаут ожидания agy models".to_owned(),
        );
    }
    let combined = format!("{stdout}\n{stderr}");
    let low = combined.to_ascii_lowercase();
    if exit_code == Some(0) {
        let models = stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("Available") && !line.starts_with("Model"))
            .count();
        if models > 0 {
            return (true, models, None, format!("получено моделей: {models}"));
        }
    }
    let kind = if low.contains("location is not supported")
        || low.contains("not available in your country")
        || low.contains("location_not_eligible")
        || low.contains("unsupported location")
    {
        FailureKind::Region
    } else if low.contains("not eligible") || low.contains("ineligible") {
        FailureKind::Unpatched
    } else if low.contains("quota") || low.contains("rate limit") || low.contains("429") {
        FailureKind::Quota
    } else if low.contains("unauthenticated")
        || low.contains("unauthorized")
        || low.contains("sign in")
        || low.contains("login required")
        || low.contains("401")
    {
        FailureKind::Auth
    } else if low.contains("http 5")
        || low.contains("http 4")
        || low.contains("status code")
        || low.contains("502 bad gateway")
        || low.contains("503 service unavailable")
    {
        FailureKind::Http
    } else {
        FailureKind::Other
    };
    let detail = combined
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("пустой ответ от agy models")
        .to_owned();
    (false, 0, Some(kind), detail)
}

/// Locates an `agy` binary across discovered installations and `PATH`.
pub fn find_agy_binary() -> Option<std::path::PathBuf> {
    for install in crate::discover_installs_fast() {
        for candidate in ["agy.exe", "agy"] {
            let path = install.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    #[cfg(target_os = "windows")]
    let names = ["agy.exe", "agy"];
    #[cfg(not(target_os = "windows"))]
    let names = ["agy"];
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Runs `agy models` routed through `proxy_url` with a hard timeout.
pub fn probe_agy_models(proxy_url: &str) -> LiveCheckReport {
    let Some(agy_path) = find_agy_binary() else {
        return LiveCheckReport {
            ok: false,
            models: 0,
            failure: Some(FailureKind::MissingCli),
            detail: "CLI agy не найден".to_owned(),
            proxy_url: proxy_url.to_owned(),
        };
    };
    run_agy_at(&agy_path, proxy_url, LIVE_TIMEOUT)
}

fn run_agy_at(agy_path: &Path, proxy_url: &str, timeout: Duration) -> LiveCheckReport {
    let mut cmd = Command::new(agy_path);
    cmd.arg("models")
        .env("HTTPS_PROXY", proxy_url)
        .env("HTTP_PROXY", proxy_url)
        .env(crate::endpoint::PROXY_ENV_VAR, proxy_url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match crate::utils::no_window(&mut cmd).spawn() {
        Ok(c) => c,
        Err(error) => {
            return LiveCheckReport {
                ok: false,
                models: 0,
                failure: Some(FailureKind::Other),
                detail: format!("не удалось запустить agy: {error}"),
                proxy_url: proxy_url.to_owned(),
            };
        }
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_thread = thread::spawn(move || read_pipe(stdout_pipe));
    let err_thread = thread::spawn(move || read_pipe(stderr_pipe));

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(_) => break None,
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    let (ok, models, failure, detail) =
        classify_output(status.and_then(|s| s.code()), &stdout, &stderr, timed_out);
    LiveCheckReport {
        ok,
        models,
        failure,
        detail,
        proxy_url: proxy_url.to_owned(),
    }
}

fn read_pipe<R: Read>(pipe: Option<R>) -> String {
    let Some(reader) = pipe else {
        return String::new();
    };
    let mut buf = String::new();
    let _ = reader.take(64 * 1024).read_to_string(&mut buf);
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_every_live_check_outcome() {
        let (ok, models, kind, _) = classify_output(Some(0), "gemini-2.5-pro\nclaude-sonnet\n", "", false);
        assert!(ok && models == 2 && kind.is_none());

        assert_eq!(
            classify_output(Some(1), "", "400 User location is not supported", false).2,
            Some(FailureKind::Region)
        );
        assert_eq!(
            classify_output(Some(1), "", "this account is not eligible", false).2,
            Some(FailureKind::Unpatched)
        );
        assert_eq!(
            classify_output(Some(1), "", "429 quota exceeded", false).2,
            Some(FailureKind::Quota)
        );
        assert_eq!(
            classify_output(Some(1), "", "401 unauthorized: please sign in", false).2,
            Some(FailureKind::Auth)
        );
        assert_eq!(
            classify_output(Some(1), "", "502 Bad Gateway", false).2,
            Some(FailureKind::Http)
        );
        assert_eq!(
            classify_output(None, "", "", true).2,
            Some(FailureKind::Timeout)
        );
        assert_eq!(
            classify_output(Some(1), "", "unexpected failure", false).2,
            Some(FailureKind::Other)
        );
        assert_eq!(FailureKind::Region.label(), "region");
    }
}
