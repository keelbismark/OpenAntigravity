//! Binary target discovery and streaming/Go-gate patch inspection.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::binary::{rename_pairs, TEMP_SUFFIX};

const INSPECT_CHUNK_SIZE: usize = 1024 * 1024; // 1 MiB stream buffer

/// Returns every candidate native binary path for an Antigravity install.
///
/// The list is cross-platform on purpose: a Windows install never has the Linux
/// names and vice versa, and everything is filtered by `exists()`, so one list
/// serves both. On Linux the language-server filename carries a
/// `_linux_x64`-style platform suffix that can drift between builds, so instead
/// of hardcoding it the two `bin` directories are globbed for any
/// `language_server*` file - whatever the exact suffix, the signature scan then
/// decides whether it is really a target.
pub fn binary_targets(inst: &Path) -> Vec<PathBuf> {
    let resources_bin = inst.join("resources").join("bin");
    let ext_bin = inst
        .join("resources")
        .join("app")
        .join("extensions")
        .join("antigravity")
        .join("bin");

    let mut targets: Vec<PathBuf> = vec![
        // CLI: `agy.exe` on Windows, bare `agy` on Linux/macOS.
        inst.join("agy.exe"),
        inst.join("agy"),
        // Desktop's own language server.
        resources_bin.join("language_server.exe"),
        resources_bin.join("language_server"),
        // IDE's bundled language server, Windows-named.
        ext_bin.join("language_server_windows_x64.exe"),
        ext_bin.join("language_server.exe"),
    ];

    // Any other `language_server*` in the two bin dirs - catches the Linux/macOS
    // platform-suffixed names (`language_server_linux_x64`, `..._darwin_arm64`, …)
    // without pinning the exact spelling.
    for dir in [&ext_bin, &resources_bin] {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                // Never a patch temp: `language_server_linux_x64.<pid>.agtmp`
                // matches the prefix for the second or so it exists.
                let is_ls = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        n.starts_with("language_server")
                            && !n.ends_with(TEMP_SUFFIX)
                            && !n.ends_with(".oag_backup")
                            && !n.ends_with(".oaglock")
                            && !n.ends_with(".sha256")
                    });
                if is_ls && path.is_file() && !targets.contains(&path) {
                    targets.push(path);
                }
            }
        }
    }

    targets.retain(|p| p.exists());

    // On Unix a CLI like `agy` is frequently a symlink in a PATH dir pointing at
    // the real binary; resolve it so the patch edits the actual file, and dedup by
    // the resolved path so the same file reached two ways is not patched twice.
    #[cfg(unix)]
    {
        let mut seen = std::collections::HashSet::new();
        targets = targets
            .into_iter()
            .map(|p| fs::canonicalize(&p).unwrap_or(p))
            .filter(|p| seen.insert(p.clone()))
            .collect();
    }

    targets.dedup();
    targets
}

/// What a read-only look at one install found. Nothing here writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    /// Every recognised literal is patched - this file is done.
    Patched,
    /// Some literals are patched while at least one stock literal remains.
    Partial,
    /// The original name is present and the patched one is not.
    Unpatched,
    /// Neither name is there: a build we do not know how to patch.
    SignatureMissing,
    /// Could not be read at all (missing file, permissions).
    Unreadable(String),
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallState {
    pub files: Vec<(PathBuf, FileState)>,
}

#[allow(dead_code)]
impl InstallState {
    /// True only when every native binary we know about is patched.
    pub fn fully_patched(&self) -> bool {
        !self.files.is_empty()
            && self
                .files
                .iter()
                .all(|(_, state)| *state == FileState::Patched)
    }

    /// True when some are patched and some are not, or any file is partially patched.
    pub fn partially_patched(&self) -> bool {
        let has_any_partial = self
            .files
            .iter()
            .any(|(_, state)| *state == FileState::Partial);
        let has_patched = self
            .files
            .iter()
            .any(|(_, state)| matches!(*state, FileState::Patched | FileState::Partial));
        let has_not_patched = self
            .files
            .iter()
            .any(|(_, state)| *state != FileState::Patched);
        has_any_partial || (has_patched && has_not_patched)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

#[cfg(test)]
pub(crate) fn contains_subslice(data: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if data.len() < needle.len() {
        return false;
    }
    memchr::memmem::find(data, needle).is_some()
}

/// Inspects one binary file on disk in a streaming manner using a 1 MiB buffer
/// with overlap to prevent missing matches at buffer boundaries. For native
/// PE/ELF/Mach-O images, also folds in Go gate state (`unifiedLoginEnabled`,
/// semantic/free-tier gates, and inlined `AGY_UNIFIED_LOGIN` sites).
#[allow(dead_code)]
pub fn inspect_file(bin_path: &Path) -> FileState {
    let literal_state = inspect_file_stream(bin_path, INSPECT_CHUNK_SIZE);
    if matches!(literal_state, FileState::Unreadable(_) | FileState::Partial) {
        return literal_state;
    }
    if !starts_with_native_header(bin_path) {
        return literal_state;
    }
    let Ok(data) = fs::read(bin_path) else {
        return literal_state;
    };
    let gate_state = crate::patcher::gates::classify_state(&data);
    combine_literal_and_gate_state(literal_state, gate_state)
}

fn starts_with_native_header(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 256];
    let Ok(n) = file.read(&mut head) else {
        return false;
    };
    crate::patcher::vendor::is_native_container(&head[..n])
}

fn combine_literal_and_gate_state(
    literal: FileState,
    gate: crate::patcher::gates::GateState,
) -> FileState {
    use crate::patcher::gates::GateState;
    match (literal, gate) {
        (state, GateState::Unsupported) => state,
        (FileState::SignatureMissing, GateState::Stock) => FileState::Unpatched,
        (FileState::SignatureMissing, GateState::Patched) => FileState::Patched,
        (FileState::SignatureMissing, GateState::Partial) => FileState::Partial,
        (FileState::Patched, GateState::Stock | GateState::Partial) => FileState::Partial,
        (FileState::Unpatched, GateState::Patched | GateState::Partial) => FileState::Partial,
        (state, _) => state,
    }
}

pub(crate) fn inspect_file_stream(bin_path: &Path, chunk_size: usize) -> FileState {
    let pairs = rename_pairs();
    let max_needle = pairs
        .iter()
        .map(|(from, to)| from.len().max(to.len()))
        .max()
        .unwrap_or(10);
    let overlap_len = max_needle.saturating_sub(1);
    let finders: Vec<_> = pairs
        .iter()
        .map(|(from, to)| {
            (
                memchr::memmem::Finder::new(from.as_slice()),
                memchr::memmem::Finder::new(to.as_slice()),
            )
        })
        .collect();

    let mut file = match fs::File::open(bin_path) {
        Ok(f) => f,
        Err(e) => return FileState::Unreadable(e.to_string()),
    };

    let mut buf = vec![0u8; chunk_size.max(max_needle)];
    let mut overlap = 0;
    let mut found_unpatched = false;
    let mut found_patched = false;

    loop {
        let mut bytes_read = 0;
        while overlap + bytes_read < buf.len() {
            match file.read(&mut buf[overlap + bytes_read..]) {
                Ok(0) => break,
                Ok(n) => bytes_read += n,
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return FileState::Unreadable(e.to_string()),
            }
        }

        if bytes_read == 0 {
            break;
        }

        let valid_len = overlap + bytes_read;
        let slice = &buf[..valid_len];
        for (unpatched_finder, patched_finder) in &finders {
            if !found_patched && patched_finder.find(slice).is_some() {
                found_patched = true;
            }
            if !found_unpatched && unpatched_finder.find(slice).is_some() {
                found_unpatched = true;
            }
        }
        if found_patched && found_unpatched {
            return FileState::Partial;
        }

        if overlap + bytes_read < buf.len() {
            break;
        }

        overlap = overlap_len.min(valid_len);
        buf.copy_within(valid_len - overlap..valid_len, 0);
    }

    match (found_unpatched, found_patched) {
        (true, true) => FileState::Partial,
        (true, false) => FileState::Unpatched,
        (false, true) => FileState::Patched,
        (false, false) => FileState::SignatureMissing,
    }
}

/// Reads every native binary of one install and reports whether each carries the
/// patched name. Read-only: opens files for reading, writes nothing, spawns no
/// child process, kills no process.
#[allow(dead_code)]
pub fn inspect_install(install: &Path) -> InstallState {
    let targets = binary_targets(install);
    let mut files = Vec::with_capacity(targets.len());
    for target in targets {
        let state = inspect_file(&target);
        files.push((target, state));
    }
    InstallState { files }
}
