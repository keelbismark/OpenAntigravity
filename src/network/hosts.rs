use std::env;
use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

// Pinning the proxy addresses into the hosts file.
//
// This is the fallback for the case NRPT cannot serve: with a VPN up, Windows
// sends the NRPT query through the tunnel no matter what the routing table says
// (see `split_route`), so the resolver answers with genuine Google addresses and
// the region gate fires again. `dns_client` gets the substituted address over
// the ISP link instead, and writing it here takes the DNS layer out of the loop
// entirely - both the Go language server and the Electron shell read this file.
//
// Only written while a tunnel is up. Without one the NRPT rules do the same job
// and stay correct as the proxy rotates addresses, which a static file does not.

const BEGIN: &str = "# OPEN_ANTIGRAVITY_HOSTS_BEGIN";
const END: &str = "# OPEN_ANTIGRAVITY_HOSTS_END";
const LEGACY_BEGIN: &str = crate::platform::legacy::HOSTS_FENCE_BEGIN;
const LEGACY_END: &str = crate::platform::legacy::HOSTS_FENCE_END;

const UTF8_BOM: [u8; 3] = [0xef, 0xbb, 0xbf];
const UTF16_LE_BOM: [u8; 2] = [0xff, 0xfe];
const UTF16_BE_BOM: [u8; 2] = [0xfe, 0xff];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewlineStyle {
    CrLf,
    Lf,
}

impl NewlineStyle {
    fn as_str(self) -> &'static str {
        match self {
            NewlineStyle::CrLf => "\r\n",
            NewlineStyle::Lf => "\n",
        }
    }

    fn as_bytes(self) -> &'static [u8] {
        self.as_str().as_bytes()
    }

    fn platform_default() -> Self {
        if cfg!(target_os = "windows") {
            NewlineStyle::CrLf
        } else {
            NewlineStyle::Lf
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostsEncoding {
    Utf8 { bom: bool },
    Utf16Le,
    Utf16Be,
}

fn detect_newline(bytes: &[u8]) -> NewlineStyle {
    if bytes.windows(2).any(|w| w == b"\r\n") {
        NewlineStyle::CrLf
    } else if bytes.contains(&b'\n') {
        NewlineStyle::Lf
    } else {
        NewlineStyle::platform_default()
    }
}

fn detect_encoding(raw: &[u8]) -> HostsEncoding {
    if raw.starts_with(&UTF16_LE_BOM) {
        HostsEncoding::Utf16Le
    } else if raw.starts_with(&UTF16_BE_BOM) {
        HostsEncoding::Utf16Be
    } else if raw.starts_with(&UTF8_BOM) {
        HostsEncoding::Utf8 { bom: true }
    } else {
        HostsEncoding::Utf8 { bom: false }
    }
}

fn decode_utf16(payload: &[u8], from_bytes: fn([u8; 2]) -> u16) -> Result<String, String> {
    if !payload.len().is_multiple_of(2) {
        return Err("hosts: повреждённая кодировка UTF-16 (нечётная длина)".to_string());
    }
    let units: Vec<u16> = payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| from_bytes(*chunk))
        .collect();
    String::from_utf16(&units)
        .map_err(|_| "hosts: повреждённая кодировка UTF-16 (некорректная пара)".to_string())
}

fn encode_utf16(bom: [u8; 2], text: &str, to_bytes: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(&bom);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&to_bytes(unit));
    }
    out
}

/// Decodes `hosts` bytes only for read-only inspection (`is_applied`).
/// Returns `None` if a UTF-16 file is truncated or malformed.
fn hosts_text_for_check(raw: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    match detect_encoding(raw) {
        HostsEncoding::Utf16Le => decode_utf16(&raw[2..], u16::from_le_bytes)
            .ok()
            .map(std::borrow::Cow::Owned),
        HostsEncoding::Utf16Be => decode_utf16(&raw[2..], u16::from_be_bytes)
            .ok()
            .map(std::borrow::Cow::Owned),
        HostsEncoding::Utf8 { bom } => {
            let body = if bom { &raw[3..] } else { raw };
            Some(String::from_utf8_lossy(body))
        }
    }
}

pub fn hosts_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let root = env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        PathBuf::from(root)
            .join("System32")
            .join("drivers")
            .join("etc")
            .join("hosts")
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/etc/hosts")
    }
}

pub fn is_applied() -> bool {
    let path = hosts_path();
    let Ok(raw) = fs::read(&path) else {
        return false;
    };
    is_applied_in_bytes(&raw)
}

fn is_applied_in_bytes(raw: &[u8]) -> bool {
    let Some(existing) = hosts_text_for_check(raw) else {
        return false;
    };
    (existing.contains(BEGIN) || existing.contains(LEGACY_BEGIN))
        && (existing.contains(END) || existing.contains(LEGACY_END))
        && crate::dns::core_namespaces()
            .iter()
            .any(|ns| existing.contains(ns))
}

/// Returns gate domain names pinned in the system `hosts` file outside
/// OpenAntigravity's own fenced block (e.g. left behind by another tool).
pub fn foreign_pins() -> Vec<String> {
    let Ok(raw) = fs::read(hosts_path()) else {
        return Vec::new();
    };
    foreign_pins_in_bytes(&raw)
}

pub(crate) fn foreign_pins_in_bytes(raw: &[u8]) -> Vec<String> {
    let Some(text) = hosts_text_for_check(raw) else {
        return Vec::new();
    };
    let watched: std::collections::BTreeSet<String> = crate::dns::core_namespaces()
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let mut found = Vec::new();
    let mut inside_ours = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with(BEGIN) || trimmed.starts_with(LEGACY_BEGIN) {
            inside_ours = true;
            continue;
        }
        if inside_ours {
            if trimmed.starts_with(END) || trimmed.starts_with(LEGACY_END) {
                inside_ours = false;
            }
            continue;
        }
        let code = line.split('#').next().unwrap_or_default();
        let mut fields = code.split_whitespace();
        if fields.next().is_none() {
            continue;
        }
        for host in fields {
            let low = host.trim_end_matches('.').to_ascii_lowercase();
            if watched.contains(&low) && !found.contains(&low) {
                found.push(low);
            }
        }
    }
    found
}

pub fn flush_cache() -> bool {
    crate::dns::flush_client_cache()
}

fn render_block_with_newline(entries: &[(String, Ipv4Addr)], newline: NewlineStyle) -> String {
    let nl = newline.as_str();
    // The markers carry the canaries: unlike the binary, this file is readable
    // on a victim machine without access to the tool that wrote it.
    let mut out = format!(
        "{} {} {}{}",
        BEGIN,
        crate::canary::STATIC_CANARY,
        crate::canary::RELEASE_TOKEN,
        nl
    );
    for (host, ip) in entries {
        out.push_str(&format!("{} {}{}", ip, host, nl));
    }
    out.push_str(END);
    out.push_str(nl);
    out
}

#[cfg(test)]
fn render_block(entries: &[(String, Ipv4Addr)]) -> String {
    render_block_with_newline(entries, NewlineStyle::CrLf)
}

/// Swaps our block for `block`, or drops it when `block` is `None`. Everything
/// outside the markers is preserved byte for byte - this file belongs to the
/// system and other tools write to it too, including single-byte non-UTF-8
/// encodings (e.g. CP1251 comments).
fn replace_block_bytes(existing: &[u8], block: Option<&[u8]>, newline: NewlineStyle) -> Vec<u8> {
    let mut out = Vec::with_capacity(existing.len() + block.map_or(0, |b| b.len() + 2));
    let mut inside = false;
    for line in existing.split_inclusive(|&b| b == b'\n') {
        let start = line
            .iter()
            .position(|b| !matches!(b, b' ' | b'\t'))
            .unwrap_or(line.len());
        let trimmed = &line[start..];
        if trimmed.starts_with(BEGIN.as_bytes()) || trimmed.starts_with(LEGACY_BEGIN.as_bytes()) {
            inside = true;
            continue;
        }
        if inside {
            if trimmed.starts_with(END.as_bytes()) || trimmed.starts_with(LEGACY_END.as_bytes()) {
                inside = false;
            }
            continue;
        }
        out.extend_from_slice(line);
    }

    if let Some(block) = block {
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.extend_from_slice(newline.as_bytes());
        }
        out.extend_from_slice(block);
    }
    out
}

/// Updates raw `hosts` file bytes while preserving the original encoding (UTF-8,
/// UTF-8 BOM, UTF-16 LE/BE BOM, or raw single-byte encodings) and line endings.
fn update_hosts_bytes(raw: &[u8], entries: Option<&[(String, Ipv4Addr)]>) -> Result<Vec<u8>, String> {
    match detect_encoding(raw) {
        HostsEncoding::Utf16Le => {
            let text = decode_utf16(&raw[2..], u16::from_le_bytes)?;
            let nl = detect_newline(text.as_bytes());
            let block = entries.map(|e| render_block_with_newline(e, nl));
            let updated_bytes =
                replace_block_bytes(text.as_bytes(), block.as_deref().map(str::as_bytes), nl);
            let updated_text = String::from_utf8(updated_bytes)
                .map_err(|_| "hosts: не удалось собрать обновлённый UTF-16".to_string())?;
            Ok(encode_utf16(UTF16_LE_BOM, &updated_text, u16::to_le_bytes))
        }
        HostsEncoding::Utf16Be => {
            let text = decode_utf16(&raw[2..], u16::from_be_bytes)?;
            let nl = detect_newline(text.as_bytes());
            let block = entries.map(|e| render_block_with_newline(e, nl));
            let updated_bytes =
                replace_block_bytes(text.as_bytes(), block.as_deref().map(str::as_bytes), nl);
            let updated_text = String::from_utf8(updated_bytes)
                .map_err(|_| "hosts: не удалось собрать обновлённый UTF-16".to_string())?;
            Ok(encode_utf16(UTF16_BE_BOM, &updated_text, u16::to_be_bytes))
        }
        HostsEncoding::Utf8 { bom } => {
            let body = if bom { &raw[3..] } else { raw };
            let nl = detect_newline(body);
            let block = entries.map(|e| render_block_with_newline(e, nl));
            let updated_body =
                replace_block_bytes(body, block.as_deref().map(str::as_bytes), nl);
            if bom {
                let mut out = Vec::with_capacity(UTF8_BOM.len() + updated_body.len());
                out.extend_from_slice(&UTF8_BOM);
                out.extend_from_slice(&updated_body);
                Ok(out)
            } else {
                Ok(updated_body)
            }
        }
    }
}

#[cfg(test)]
fn replace_block(existing: &str, block: Option<&str>) -> String {
    let nl = detect_newline(existing.as_bytes());
    let bytes = replace_block_bytes(existing.as_bytes(), block.map(str::as_bytes), nl);
    String::from_utf8(bytes).expect("replace_block preserves UTF-8 when given UTF-8 inputs")
}

/// Writes `content` to `path` atomically via a sibling temp file and rename.
/// On bind-mounted `/etc/hosts` (Linux/WSL), `rename` can fail with `EBUSY` or
/// `EXDEV`, so those specific errors fall back to an in-place write.
pub(crate) fn write_hosts_bytes(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return fs::write(path, content);
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| std::borrow::Cow::Borrowed("hosts"));
    let tmp = parent.join(format!(".{name}.{}.oagtmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let existing_perms = fs::metadata(path).ok().map(|m| m.permissions());
        let mut file = fs::File::create(&tmp)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        if let Some(perms) = existing_perms {
            let _ = fs::set_permissions(&tmp, perms);
        }
        match fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            // Bind-mounted /etc/hosts in containers and WSL2 cannot be replaced by rename.
            Err(e) if matches!(e.raw_os_error(), Some(16) | Some(18)) => fs::write(path, content),
            Err(e) => Err(e),
        }
    })();

    if write_res.is_err() || tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn rewrite(entries: Option<&[(String, Ipv4Addr)]>) -> Result<(), String> {
    let path = hosts_path();
    let existing = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            return Err(format!("hosts: не удалось прочитать файл ({e})"));
        }
    };
    let updated = update_hosts_bytes(&existing, entries)?;
    if updated == existing {
        return Ok(());
    }
    match write_hosts_bytes(&path, &updated) {
        Ok(()) => {
            flush_cache();
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(not(target_os = "windows"))]
            {
                if entries.is_some() {
                    crate::elevate::write_hosts_as_root(&updated)?;
                } else {
                    crate::elevate::remove_hosts_as_root()?;
                }
                flush_cache();
                Ok(())
            }
            #[cfg(target_os = "windows")]
            {
                Err("hosts: требуются права администратора".to_string())
            }
        }
        Err(e) => Err(format!("hosts: {}", e)),
    }
}

pub fn write_entries(entries: &[(String, Ipv4Addr)]) -> Result<(), String> {
    if entries.is_empty() {
        return remove_entries();
    }
    rewrite(Some(entries))
}

pub fn remove_entries() -> Result<(), String> {
    rewrite(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, Ipv4Addr)> {
        vec![(
            "cloudcode-pa.googleapis.com".to_string(),
            Ipv4Addr::new(87, 228, 47, 204),
        )]
    }

    #[test]
    fn foreign_lines_survive_untouched() {
        let original = "127.0.0.1 localhost\r\n# a comment\r\n10.0.0.1 intranet\r\n";
        let written = replace_block(original, Some(&render_block(&entries())));
        assert!(written.starts_with(original));
        assert!(written.contains("87.228.47.204 cloudcode-pa.googleapis.com"));
        assert_eq!(replace_block(&written, None), original);
    }

    #[test]
    fn rewriting_replaces_instead_of_appending() {
        let base = "127.0.0.1 localhost\r\n";
        let once = replace_block(base, Some(&render_block(&entries())));
        let twice = replace_block(&once, Some(&render_block(&entries())));
        assert_eq!(once, twice);
        assert_eq!(twice.matches(BEGIN).count(), 1);
    }

    #[test]
    fn a_file_without_a_trailing_newline_still_gets_a_clean_block() {
        let written = replace_block("127.0.0.1 localhost", Some(&render_block(&entries())));
        let sep = NewlineStyle::platform_default().as_str();
        assert!(written.contains(&format!("localhost{sep}# OPEN_ANTIGRAVITY_HOSTS_BEGIN")));
    }

    #[test]
    fn an_empty_file_gains_only_the_block() {
        let written = replace_block("", Some(&render_block(&entries())));
        assert!(written.starts_with(BEGIN));
        assert_eq!(replace_block(&written, None), "");
    }

    #[test]
    fn an_unterminated_block_does_not_eat_the_rest_of_the_file() {
        // Truncated write or hand edit: everything after the opening marker is
        // ours to drop, but the file must stay valid.
        let broken = format!("127.0.0.1 localhost\r\n{} x\r\n1.2.3.4 stray\r\n", BEGIN);
        assert_eq!(replace_block(&broken, None), "127.0.0.1 localhost\r\n");
    }

    #[test]
    fn the_block_carries_the_release_canary() {
        let block = render_block(&entries());
        assert!(block.contains(crate::canary::RELEASE_TOKEN));
        assert!(block.trim_end().ends_with(END));
    }

    #[test]
    fn test_is_applied_logic() {
        let block = render_block(&entries());
        assert!(block.contains(BEGIN));
        assert!(block.contains(END));
        assert!(crate::dns::core_namespaces().iter().any(|ns| block.contains(ns)));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_linux_hosts_path() {
        assert_eq!(hosts_path(), PathBuf::from("/etc/hosts"));
    }

    #[test]
    fn utf8_bom_is_preserved_and_detected() {
        let mut raw = UTF8_BOM.to_vec();
        raw.extend_from_slice(b"127.0.0.1 localhost\n");
        let updated = update_hosts_bytes(&raw, Some(&entries())).expect("utf8 bom update");
        assert!(updated.starts_with(&UTF8_BOM));
        assert!(is_applied_in_bytes(&updated));
        assert!(String::from_utf8_lossy(&updated).contains("localhost\n# OPEN_ANTIGRAVITY_HOSTS_BEGIN"));
        let reverted = update_hosts_bytes(&updated, None).expect("utf8 bom revert");
        assert_eq!(reverted, raw);
    }

    #[test]
    fn utf16_le_and_be_preserve_bom_and_foreign_entries() {
        let base = "127.0.0.1 localhost\r\n# Привет\r\n";
        let le_raw = encode_utf16(UTF16_LE_BOM, base, u16::to_le_bytes);
        let le_updated = update_hosts_bytes(&le_raw, Some(&entries())).expect("utf16le update");
        assert!(le_updated.starts_with(&UTF16_LE_BOM));
        assert!(is_applied_in_bytes(&le_updated));
        let le_reverted = update_hosts_bytes(&le_updated, None).expect("utf16le revert");
        assert_eq!(le_reverted, le_raw);

        let be_raw = encode_utf16(UTF16_BE_BOM, base, u16::to_be_bytes);
        let be_updated = update_hosts_bytes(&be_raw, Some(&entries())).expect("utf16be update");
        assert!(be_updated.starts_with(&UTF16_BE_BOM));
        assert!(is_applied_in_bytes(&be_updated));
        let be_reverted = update_hosts_bytes(&be_updated, None).expect("utf16be revert");
        assert_eq!(be_reverted, be_raw);
    }

    #[test]
    fn detects_foreign_pins_only_outside_our_fence() {
        let content = concat!(
            "# comment cloudcode-pa.googleapis.com\n",
            "127.0.0.1 localhost\n",
            "# OPEN_ANTIGRAVITY_HOSTS_BEGIN\n",
            "1.2.3.4 cloudcode-pa.googleapis.com\n",
            "# OPEN_ANTIGRAVITY_HOSTS_END\n",
            "5.6.7.8 daily-cloudcode-pa.googleapis.com.\n",
            "9.9.9.9 example.com\n",
        );
        let pins = foreign_pins_in_bytes(content.as_bytes());
        assert_eq!(pins, vec!["daily-cloudcode-pa.googleapis.com"]);
    }

    #[test]
    fn cp1251_comments_survive_byte_for_byte() {
        // "# Привет" in Windows-1251: non-UTF-8 single-byte sequence.
        let raw = b"127.0.0.1 localhost\r\n# \xcf\xf0\xe8\xe2\xe5\xf2\r\n";
        let updated = update_hosts_bytes(raw, Some(&entries())).expect("cp1251 update");
        assert!(updated.starts_with(raw));
        assert!(is_applied_in_bytes(&updated));
        let reverted = update_hosts_bytes(&updated, None).expect("cp1251 revert");
        assert_eq!(reverted.as_slice(), raw);
    }

    #[test]
    fn malformed_utf16_fails_closed() {
        let truncated = [0xff, 0xfe, b'1', 0x00, b'2'];
        assert!(update_hosts_bytes(&truncated, Some(&entries())).is_err());
        assert!(!is_applied_in_bytes(&truncated));
    }

    #[test]
    fn lf_newline_style_is_preserved() {
        let raw = b"127.0.0.1 localhost\n";
        let updated = update_hosts_bytes(raw, Some(&entries())).expect("lf update");
        assert!(!updated.windows(2).any(|w| w == b"\r\n"));
        assert_eq!(update_hosts_bytes(&updated, None).expect("lf revert"), raw);
    }

    #[test]
    fn atomic_write_round_trips_without_leaving_temp_files() {
        let dir = env::temp_dir().join(format!("oag_hosts_atomic_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("hosts");
        let data = b"127.0.0.1 localhost\n";
        write_hosts_bytes(&path, data).expect("first write");
        write_hosts_bytes(&path, b"127.0.0.1 localhost\n1.2.3.4 example.com\n").expect("replace");
        assert_eq!(
            fs::read(&path).expect("read"),
            b"127.0.0.1 localhost\n1.2.3.4 example.com\n"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .expect("readdir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".oagtmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file leaked: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
