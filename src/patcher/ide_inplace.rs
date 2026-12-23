//! Same-length in-place IDE tier-gate patching (plain JS and `app.asar`) plus
//! Electron V8 bytecode cache cleanup.
//!
//! Replaces only the `<expr>.isGoogleInternal` operand following
//! `resetIsTierGCPTos() ,` or `;` with `true` padded by spaces, keeping script
//! size and ASAR offsets byte-identical. Archives whose script entry carries
//! `integrity` metadata are refused untouched.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::patcher::{asar, atomic, resign};

const ANCHOR: &[u8] = b"resetIsTierGCPTos()";
const MARKER: &[u8] = b"isGoogleInternal";
const REPLACEMENT: &[u8] = b"true";
const USER_DATA_NAMES: [&str; 3] = ["Antigravity", "Antigravity IDE", "Google Antigravity"];
const CACHE_PATHS: [&str; 2] = ["CachedData", "Code Cache/js"];

/// Outcome of scanning a script or ASAR archive for the `resetIsTierGCPTos()` gate.
#[derive(Debug, Default, Clone)]
pub struct GateScan {
    pub spans: Vec<Range<usize>>,
    pub existing: usize,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$')
}

fn is_identifier(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

fn skip_space(data: &[u8], mut at: usize) -> usize {
    while data.get(at).copied().is_some_and(is_space) {
        at += 1;
    }
    at
}

fn expression_end(data: &[u8], start: usize) -> Option<(usize, bool)> {
    let mut at = start;
    if !data.get(at).copied().is_some_and(is_identifier_start) {
        return None;
    }
    at += 1;
    while data.get(at).copied().is_some_and(is_identifier) {
        at += 1;
    }
    if matches!(&data[start..at], b"null" | b"true" | b"false") {
        return Some((at, false));
    }
    let mut segments = 1_usize;
    while data.get(at) == Some(&b'.') {
        let segment_start = at + 1;
        let Some(first) = data.get(segment_start).copied() else {
            break;
        };
        if !is_identifier_start(first) {
            break;
        }
        let mut end = segment_start + 1;
        while data.get(end).copied().is_some_and(is_identifier) {
            end += 1;
        }
        if &data[segment_start..end] == MARKER && segments >= 1 {
            return Some((end, true));
        }
        segments += 1;
        at = end;
    }
    if segments >= 2 {
        None
    } else {
        Some((at, false))
    }
}

/// Scans a plain JavaScript buffer for stock and already-patched tier gates.
pub fn scan_js(data: &[u8]) -> GateScan {
    let mut scan = GateScan::default();
    let finder = memchr::memmem::Finder::new(ANCHOR);
    let mut from = 0;
    while from < data.len() {
        let Some(relative) = finder.find(&data[from..]) else {
            break;
        };
        let anchor = from + relative;
        let mut at = skip_space(data, anchor + ANCHOR.len());
        let Some(separator) = data.get(at).copied() else {
            break;
        };
        if !matches!(separator, b',' | b';') {
            from = anchor + ANCHOR.len();
            continue;
        }
        at = skip_space(data, at + 1);
        if data
            .get(at..)
            .is_some_and(|rest| rest.starts_with(REPLACEMENT))
            && !data
                .get(at + REPLACEMENT.len())
                .copied()
                .is_some_and(is_identifier)
        {
            scan.existing += 1;
            from = at + REPLACEMENT.len();
            continue;
        }
        let Some((end, matched)) = expression_end(data, at) else {
            from = anchor + ANCHOR.len();
            continue;
        };
        if matched {
            scan.spans.push(at..end);
            from = end;
        } else {
            from = anchor + ANCHOR.len();
        }
    }
    scan
}

/// Applies all scanned spans in place, padding with spaces to preserve byte length.
pub fn apply_spans(data: &mut [u8], spans: &[Range<usize>]) {
    for span in spans {
        let Some(slot) = data.get_mut(span.clone()) else {
            continue;
        };
        slot.fill(b' ');
        let length = REPLACEMENT.len().min(slot.len());
        slot[..length].copy_from_slice(&REPLACEMENT[..length]);
    }
}

fn is_asar_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("asar"))
}

/// Scans a plain JS file or the IDE entries inside an `app.asar` archive.
pub fn scan_bytes(path: &Path, data: &[u8]) -> Result<GateScan, String> {
    if !is_asar_path(path) {
        return Ok(scan_js(data));
    }
    let scripts = asar::ide_scripts(data)?;
    let mut spans = Vec::new();
    let mut existing = 0;
    for script in scripts {
        let Some(slice) = data.get(script.range.clone()) else {
            return Err("диапазон скрипта ASAR выходит за пределы архива".to_owned());
        };
        let found = scan_js(slice);
        if !found.spans.is_empty() && script.integrity {
            return Err(format!(
                "{} содержит метаданные integrity; архив не изменён",
                script.name
            ));
        }
        let base = script.range.start;
        spans.extend(
            found
                .spans
                .into_iter()
                .map(|range| base + range.start..base + range.end),
        );
        existing += found.existing;
    }
    Ok(GateScan { spans, existing })
}

/// Attempts a same-length in-place patch on `path` (JS or `app.asar`).
///
/// Returns `Ok(Some(occurrences))` when patched or already patched in place,
/// `Ok(None)` when the `resetIsTierGCPTos()` gate is absent (so the caller may
/// fall back to legacy regex handling for plain JS), and `Err` on safety refusals
/// (e.g. ASAR `integrity` metadata or failed read-back verification).
pub fn try_patch_in_place(path: &Path, backup_fn: impl Fn(&Path)) -> Result<Option<usize>, String> {
    let _lock = atomic::Lock::acquire(path)?;
    let data = std::fs::read(path)
        .map_err(|error| format!("не удалось прочитать {}: {error}", path.display()))?;
    let scan = scan_bytes(path, &data)?;
    if scan.spans.is_empty() {
        return if scan.existing > 0 {
            Ok(Some(0))
        } else {
            Ok(None)
        };
    }
    resign::preflight(path)?;
    backup_fn(path);
    let mut patched = data.clone();
    apply_spans(&mut patched, &scan.spans);
    atomic::verify_unchanged(path, &data)?;
    let staged = atomic::write_staged(path, "ide-gate", &patched)?;
    atomic::install(&staged, path)?;
    resign::after_patch(path, &data)?;
    let verified = std::fs::read(path)
        .ok()
        .and_then(|bytes| scan_bytes(path, &bytes).ok())
        .is_some_and(|after| after.spans.is_empty() && after.existing > 0);
    if !verified {
        let rolled_back = atomic::write_atomic(path, &data).is_ok();
        if rolled_back {
            resign::after_resource_restore(path);
        }
        return Err(format!(
            "проверка после патча {} не прошла{}",
            path.display(),
            if rolled_back {
                "; оригинал восстановлен"
            } else {
                "; откат не удался"
            }
        ));
    }
    clear_bytecode_caches();
    Ok(Some(scan.spans.len()))
}

fn user_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(appdata);
        for name in USER_DATA_NAMES {
            dirs.push(base.join(name));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let base = PathBuf::from(home).join("Library").join("Application Support");
        for name in USER_DATA_NAMES {
            dirs.push(base.join(name));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        if let Some(base) = base {
            for name in USER_DATA_NAMES {
                dirs.push(base.join(name));
            }
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

fn clear_caches_in(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for root in roots {
        for relative in CACHE_PATHS {
            let path = root.join(relative);
            if std::fs::remove_dir_all(&path).is_ok() {
                removed.push(path);
            }
        }
    }
    removed
}

/// Removes Electron `CachedData` and `Code Cache/js` directories so the old
/// compiled tier-gate bytecode is never served after patching or restoring.
pub fn clear_bytecode_caches() {
    let _ = clear_caches_in(&user_data_dirs());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_asar(json: &str, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let json_bytes = json.as_bytes();
        let padded_len = (json_bytes.len() + 3) & !3;
        let payload_header_size = 8 + padded_len;
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&(payload_header_size as u32).to_le_bytes());
        out.extend_from_slice(&((4 + padded_len) as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(json_bytes);
        out.resize(out.len() + (padded_len - json_bytes.len()), 0);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn scans_and_patches_js_without_changing_length() {
        let data = b"a(); resetIsTierGCPTos() , this.isGoogleInternal; b()";
        let found = scan_js(data);
        assert_eq!(found.spans.len(), 1);
        assert_eq!(&data[found.spans[0].clone()], b"this.isGoogleInternal");
        let mut patched = data.to_vec();
        apply_spans(&mut patched, &found.spans);
        assert_eq!(patched.len(), data.len());
        assert_eq!(
            &patched[..],
            b"a(); resetIsTierGCPTos() , true                 ; b()"
        );
        let again = scan_js(&patched);
        assert_eq!(again.spans.len(), 0);
        assert_eq!(again.existing, 1);
    }

    #[test]
    fn handles_newlines_and_qualified_names_and_ignores_null() {
        let data = b"resetIsTierGCPTos()\n;\nwindow.flag.isGoogleInternal.next";
        let found = scan_js(data);
        assert_eq!(found.spans.len(), 1);
        assert_eq!(
            &data[found.spans[0].clone()],
            b"window.flag.isGoogleInternal"
        );
        assert!(scan_js(b"resetIsTierGCPTos(); null.isGoogleInternal").spans.is_empty());
        assert!(scan_js(b"resetIsTierGCPTos() + this.isGoogleInternal").spans.is_empty());
        assert_eq!(
            scan_js(b"resetIsTierGCPTos(), trueish.isGoogleInternal")
                .spans
                .len(),
            1
        );
    }

    #[test]
    fn refuses_asar_with_integrity_metadata_and_patches_clean_asar() {
        let script = b"resetIsTierGCPTos(), this.isGoogleInternal;";
        let protected_json = format!(
            "{{\"files\":{{\"out\":{{\"files\":{{\"main.js\":{{\"size\":{},\"offset\":\"0\",\"integrity\":{{\"algorithm\":\"SHA256\"}}}}}}}}}}}}",
            script.len()
        );
        let protected = build_asar(&protected_json, script);
        let err = scan_bytes(Path::new("app.asar"), &protected).expect_err("integrity refused");
        assert!(err.contains("integrity"), "{err}");

        let clean_json = format!(
            "{{\"files\":{{\"out\":{{\"files\":{{\"main.js\":{{\"size\":{},\"offset\":\"0\"}}}}}}}}}}",
            script.len()
        );
        let mut clean = build_asar(&clean_json, script);
        let len_before = clean.len();
        let found = scan_bytes(Path::new("app.asar"), &clean).expect("clean asar");
        assert_eq!(found.spans.len(), 1);
        apply_spans(&mut clean, &found.spans);
        assert_eq!(clean.len(), len_before);
        let after = scan_bytes(Path::new("app.asar"), &clean).expect("re-scan");
        assert!(after.spans.is_empty());
        assert_eq!(after.existing, 1);
    }

    #[test]
    fn clears_only_bytecode_cache_directories() {
        let root = std::env::temp_dir().join(format!("oag-ide-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("Antigravity");
        let cached = data.join("CachedData");
        let code_cache = data.join("Code Cache/js");
        std::fs::create_dir_all(&cached).expect("cached");
        std::fs::create_dir_all(&code_cache).expect("code cache");
        std::fs::write(data.join("settings.json"), b"{}").expect("settings");
        let removed = clear_caches_in(std::slice::from_ref(&data));
        assert_eq!(removed.len(), 2);
        assert!(!cached.exists());
        assert!(!code_cache.exists());
        assert!(data.join("settings.json").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
