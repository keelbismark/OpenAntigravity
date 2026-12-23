//! macOS `/etc/resolver/<domain>` split-DNS rule management with backup journal
//! and orphan marker cleanup.

use std::collections::BTreeSet;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;

const MARKER: &str = "# OpenAntigravity";
#[cfg(target_os = "macos")]
const RESOLVER_DIR: &str = "/etc/resolver";
const STATE_DIR: &str = "/var/tmp/open-antigravity-dns";

pub fn render_resolver_file(nameserver: &str) -> String {
    format!("{MARKER}\nnameserver {nameserver}\n")
}

pub fn is_marked_content(text: &str) -> bool {
    text.contains(MARKER)
}

pub fn state_path() -> PathBuf {
    PathBuf::from(STATE_DIR).join("state.tsv")
}

pub fn backup_dir() -> PathBuf {
    PathBuf::from(STATE_DIR).join("backups")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalEntry {
    Created(PathBuf),
    Backup { path: PathBuf, backup: PathBuf },
}

pub fn parse_journal(text: &str) -> Vec<JournalEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let Some(kind) = parts.next() else { continue };
        let Some(path) = parts.next() else { continue };
        match kind {
            "created" => entries.push(JournalEntry::Created(PathBuf::from(path))),
            "backup" => {
                if let Some(backup) = parts.next() {
                    entries.push(JournalEntry::Backup {
                        path: PathBuf::from(path),
                        backup: PathBuf::from(backup),
                    });
                }
            }
            _ => {}
        }
    }
    entries
}

pub fn format_journal(entries: &[JournalEntry]) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for entry in entries {
        match entry {
            JournalEntry::Created(path) => {
                let _ = writeln!(text, "created\t{}", path.display());
            }
            JournalEntry::Backup { path, backup } => {
                let _ = writeln!(text, "backup\t{}\t{}", path.display(), backup.display());
            }
        }
    }
    text
}

/// Applies `/etc/resolver/<domain>` rules pointing at `nameserver` (default `127.0.0.53`).
#[cfg(target_os = "macos")]
pub fn apply(domains: &BTreeSet<String>, nameserver: &str) -> Result<usize, String> {
    if domains.is_empty() {
        return Ok(0);
    }
    std::fs::create_dir_all(RESOLVER_DIR)
        .map_err(|e| format!("не удалось создать {RESOLVER_DIR}: {e}"))?;
    std::fs::create_dir_all(backup_dir())
        .map_err(|e| format!("не удалось создать каталог резервных копий: {e}"))?;
    let mut journal = Vec::new();
    let body = render_resolver_file(nameserver);
    let mut written = 0usize;
    for domain in domains {
        let clean = domain.trim().trim_start_matches('.').to_ascii_lowercase();
        if clean.is_empty() || clean.contains('/') || clean.contains("..") {
            continue;
        }
        let path = Path::new(RESOLVER_DIR).join(&clean);
        if path.exists() {
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            if !is_marked_content(&existing) {
                let backup = backup_dir().join(&clean);
                std::fs::copy(&path, &backup)
                    .map_err(|e| format!("не удалось сохранить копию {}: {e}", path.display()))?;
                journal.push(JournalEntry::Backup {
                    path: path.clone(),
                    backup,
                });
            } else {
                journal.push(JournalEntry::Created(path.clone()));
            }
        } else {
            journal.push(JournalEntry::Created(path.clone()));
        }
        crate::patcher::atomic::write_atomic(&path, body.as_bytes())
            .map_err(|e| format!("не удалось записать {}: {e}", path.display()))?;
        written += 1;
    }
    crate::patcher::atomic::write_atomic(&state_path(), format_journal(&journal).as_bytes())
        .map_err(|e| format!("не удалось записать журнал resolver: {e}"))?;
    flush_cache();
    Ok(written)
}

#[cfg(target_os = "macos")]
pub fn revert() -> Result<usize, String> {
    let mut removed = 0usize;
    if let Ok(text) = std::fs::read_to_string(state_path()) {
        for entry in parse_journal(&text) {
            match entry {
                JournalEntry::Created(path) => {
                    if std::fs::remove_file(&path).is_ok() {
                        removed += 1;
                    }
                }
                JournalEntry::Backup { path, backup } => {
                    if backup.exists() && std::fs::copy(&backup, &path).is_ok() {
                        let _ = std::fs::remove_file(&backup);
                        removed += 1;
                    }
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(RESOLVER_DIR) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && std::fs::read_to_string(&path).is_ok_and(|t| is_marked_content(&t))
                && std::fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
    }
    let _ = std::fs::remove_file(state_path());
    flush_cache();
    Ok(removed)
}

#[cfg(target_os = "macos")]
fn flush_cache() {
    let _ = std::process::Command::new("dscacheutil")
        .arg("-flushcache")
        .status();
    let _ = std::process::Command::new("killall")
        .args(["-HUP", "mDNSResponder"])
        .status();
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub fn apply(_domains: &BTreeSet<String>, _nameserver: &str) -> Result<usize, String> {
    Err("доступно только на macOS".to_owned())
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub fn revert() -> Result<usize, String> {
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolver_file_and_journal_round_trip() {
        let content = render_resolver_file("127.0.0.53");
        assert!(is_marked_content(&content));
        assert!(content.contains("nameserver 127.0.0.53"));
        assert!(!is_marked_content("nameserver 8.8.8.8\n"));

        let entries = vec![
            JournalEntry::Created(PathBuf::from("/etc/resolver/googleapis.com")),
            JournalEntry::Backup {
                path: PathBuf::from("/etc/resolver/google.com"),
                backup: PathBuf::from("/var/tmp/open-antigravity-dns/backups/google.com"),
            },
        ];
        assert_eq!(parse_journal(&format_journal(&entries)), entries);
    }
}
