//! Linux split-DNS routing via `systemd-resolved` dummy link (`oag0`).
//!
//! Creates a dummy link and attaches routing-only `~domain` entries pointing at
//! the local DNS relay (`127.0.0.53`) so all non-Antigravity lookups stay on the
//! system link. The default unprivileged user path remains the CONNECT proxy.

use std::collections::BTreeSet;
use std::path::PathBuf;

pub const LINK_NAME: &str = "oag0";
const STATE_DIR: &str = "/var/tmp/open-antigravity-dns";

pub fn state_path() -> PathBuf {
    PathBuf::from(STATE_DIR).join("domains.txt")
}

/// Converts bare domains into `systemd-resolved` routing-only `~domain` arguments.
pub fn domain_args(domains: &BTreeSet<String>) -> Vec<String> {
    let mut args = Vec::new();
    for domain in domains {
        let clean = domain.trim().trim_start_matches('.').to_ascii_lowercase();
        if clean.is_empty() || clean.contains(' ') {
            continue;
        }
        let prefixed = format!("~{clean}");
        if !args.contains(&prefixed) {
            args.push(prefixed);
        }
    }
    args
}

pub fn parse_domains(text: &str) -> BTreeSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.trim_start_matches('~').to_ascii_lowercase())
        .collect()
}

pub fn resolvectl_lists_domain(output: &str, domain: &str) -> bool {
    let needle = format!("~{}", domain.trim().trim_start_matches('.').to_ascii_lowercase());
    output
        .split_whitespace()
        .any(|token| token.eq_ignore_ascii_case(&needle))
}

#[cfg(target_os = "linux")]
pub fn apply(domains: &BTreeSet<String>, nameserver: &str) -> Result<usize, String> {
    if domains.is_empty() {
        return Ok(0);
    }
    let routed = domain_args(domains);
    if routed.is_empty() {
        return Ok(0);
    }
    let _ = revert();
    run_cmd("ip", &["link", "add", LINK_NAME, "type", "dummy"])?;
    run_cmd("ip", &["link", "set", LINK_NAME, "up"])?;
    let mut dom_cmd = vec!["domain", LINK_NAME];
    for item in &routed {
        dom_cmd.push(item.as_str());
    }
    run_cmd("resolvectl", &dom_cmd)?;
    run_cmd("resolvectl", &["dns", LINK_NAME, nameserver])?;
    let body = domains.iter().cloned().collect::<Vec<_>>().join("\n");
    crate::patcher::atomic::write_atomic(&state_path(), body.as_bytes())
        .map_err(|e| format!("не удалось записать состояние split-DNS: {e}"))?;
    let _ = std::process::Command::new("resolvectl")
        .arg("flush-caches")
        .status();
    Ok(routed.len())
}

#[cfg(target_os = "linux")]
pub fn revert() -> Result<usize, String> {
    let prev = std::fs::read_to_string(state_path())
        .ok()
        .map(|t| parse_domains(&t))
        .unwrap_or_default();
    let _ = std::process::Command::new("resolvectl")
        .args(["revert", LINK_NAME])
        .status();
    let _ = std::process::Command::new("ip")
        .args(["link", "del", LINK_NAME])
        .status();
    let _ = std::fs::remove_file(state_path());
    let _ = std::process::Command::new("resolvectl")
        .arg("flush-caches")
        .status();
    Ok(prev.len())
}

#[cfg(target_os = "linux")]
fn run_cmd(bin: &str, args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("не удалось запустить {bin}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(format!("{bin} завершился с ошибкой: {err}"))
    }
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub fn apply(_domains: &BTreeSet<String>, _nameserver: &str) -> Result<usize, String> {
    Err("доступно только на Linux".to_owned())
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub fn revert() -> Result<usize, String> {
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_routing_only_domains_and_matches_resolvectl() {
        let domains: BTreeSet<String> = [
            "daily-cloudcode-pa.googleapis.com".to_owned(),
            ".cloudcode-pa.googleapis.com".to_owned(),
        ]
        .into_iter()
        .collect();
        let args = domain_args(&domains);
        assert_eq!(
            args,
            vec![
                "~cloudcode-pa.googleapis.com",
                "~daily-cloudcode-pa.googleapis.com"
            ]
        );
        let sample = "Link 7 (oag0): ~daily-cloudcode-pa.googleapis.com ~cloudcode-pa.googleapis.com\n";
        assert!(resolvectl_lists_domain(sample, "daily-cloudcode-pa.googleapis.com"));
        assert!(!resolvectl_lists_domain(sample, "example.com"));
        assert_eq!(parse_domains(&args.join("\n")), parse_domains("cloudcode-pa.googleapis.com\ndaily-cloudcode-pa.googleapis.com\n"));
    }
}
