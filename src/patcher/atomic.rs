//! Atomic file replacement and inter-process locking for patched binaries.
//!
//! Multiple patchers (GUI, CLI, watchdog) can inspect the same binary at once.
//! Each target therefore uses an advisory `.oaglock` file and a unique staged
//! temp file. Staged files are synced to disk and (on macOS) code-signed before
//! being atomically renamed into place.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

static SEQUENCE: AtomicU64 = AtomicU64::new(1);

const LOCK_WAIT: Duration = Duration::from_secs(120);
const LOCK_STALE: Duration = Duration::from_secs(5 * 60);
const REPLACE_RETRIES: u32 = 10;
const REPLACE_RETRY_WAIT: Duration = Duration::from_millis(200);
const HASH_CHUNK_BYTES: usize = 1024 * 1024;

/// Advisory lock guarding a single target path until dropped.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
}

impl Lock {
    pub fn acquire(target: &Path) -> Result<Self, String> {
        Self::acquire_with_wait(target, LOCK_WAIT)
    }

    pub fn acquire_with_wait(target: &Path, wait: Duration) -> Result<Self, String> {
        let path = lock_path(target);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let started = SystemTime::now();
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let _ = writeln!(file, "pid={}\ntime={}", std::process::id(), now_secs());
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if is_stale_lock(&path) {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    let waited = SystemTime::now()
                        .duration_since(started)
                        .unwrap_or_default();
                    if waited >= wait {
                        return Err(format!(
                            "файл {} сейчас обновляется другим процессом OpenAntigravity; повторите позже",
                            target.display()
                        ));
                    }
                    sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    return Err(format!(
                        "не удалось создать lock-файл {}: {error}",
                        path.display()
                    ));
                }
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn is_stale_lock(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age > LOCK_STALE)
}

pub fn lock_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map_or_default(std::ffi::OsStr::to_os_string);
    name.push(".oaglock");
    target.with_file_name(name)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn temp_path(target: &Path, tag: &str) -> PathBuf {
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let name = target.file_name().map_or_else(
        || "file".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let temp = format!(".{name}.{}.{sequence}.{tag}.agtmp", std::process::id());
    target.with_file_name(temp)
}

fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Returns true when the replacement failed because another process holds the file.
pub fn is_busy(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33)))
}

/// Formats a replacement failure with an actionable hint when the file is locked.
pub fn replacement_error(target: &Path, error: &std::io::Error) -> String {
    format!(
        "не удалось заменить {}: {error}{}",
        target.display(),
        if is_busy(error) {
            "; файл занят другим процессом — закройте Antigravity и повторите"
        } else {
            ""
        }
    )
}

/// Writes `data` to a unique synced temporary file beside `target`, preserving
/// permissions and owner on Unix.
pub fn write_staged(target: &Path, tag: &str, data: &[u8]) -> Result<PathBuf, String> {
    let temporary = temp_path(target, tag);
    let mut file = create_private(&temporary)
        .map_err(|error| format!("не удалось создать {}: {error}", temporary.display()))?;
    if let Err(error) = file.write_all(data).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("не удалось записать {}: {error}", temporary.display()));
    }
    drop(file);
    #[cfg(unix)]
    preserve_metadata(target, &temporary);
    Ok(temporary)
}

/// Renames a staged file over `target` with brief retries on Windows sharing locks.
pub fn install(temporary: &Path, target: &Path) -> Result<(), String> {
    let mut attempt = 0_u32;
    loop {
        attempt += 1;
        match std::fs::rename(temporary, target) {
            Ok(()) => {
                sync_parent(target);
                return Ok(());
            }
            Err(error)
                if cfg!(windows) && is_busy(&error) && attempt < REPLACE_RETRIES =>
            {
                sleep(REPLACE_RETRY_WAIT);
            }
            Err(error) => {
                let _ = std::fs::remove_file(temporary);
                return Err(replacement_error(target, &error));
            }
        }
    }
}

/// Writes `data` to `destination` via a private synced temp file and atomic rename.
pub fn write_atomic(destination: &Path, data: &[u8]) -> Result<(), String> {
    let temporary = temp_path(destination, "write");
    let written = (|| -> Result<(), String> {
        let mut file = create_private(&temporary)
            .map_err(|error| format!("не удалось создать {}: {error}", temporary.display()))?;
        file.write_all(data)
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("не удалось записать {}: {error}", temporary.display()))
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    #[cfg(unix)]
    preserve_owner(destination, &temporary);
    install(&temporary, destination)
}

/// Streams `path` through SHA-256 and returns the lowercase hex digest.
pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK_BYTES];
    loop {
        let read = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Returns the lowercase SHA-256 hex digest of an in-memory buffer.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Confirms `target` is still byte-identical to `expected` immediately before replacing it.
///
/// Guards against a background auto-update replacing the binary between read and write.
pub fn verify_unchanged(target: &Path, expected: &[u8]) -> Result<(), String> {
    let metadata = std::fs::metadata(target)
        .map_err(|error| format!("не удалось прочитать {}: {error}", target.display()))?;
    if metadata.len() != expected.len() as u64 {
        return Err(format!(
            "{} изменился во время подготовки патча; запись отменена, повторите попытку",
            target.display()
        ));
    }
    let actual = sha256_file_hex(target)
        .map_err(|error| format!("не удалось прочитать {}: {error}", target.display()))?;
    if actual != sha256_hex(expected) {
        return Err(format!(
            "{} изменился во время подготовки патча; запись отменена, повторите попытку",
            target.display()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn preserve_metadata(target: &Path, temporary: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = std::fs::metadata(target) else {
        let _ = std::fs::set_permissions(temporary, std::fs::Permissions::from_mode(0o755));
        return;
    };
    let mode = metadata.permissions().mode() & 0o777;
    let _ = std::fs::set_permissions(temporary, std::fs::Permissions::from_mode(mode));
    let (uid, gid) = owner_for(&metadata, target);
    let _ = std::os::unix::fs::chown(temporary, Some(uid), Some(gid));
}

#[cfg(unix)]
fn preserve_owner(target: &Path, temporary: &Path) {
    let Ok(metadata) = std::fs::metadata(target) else {
        return;
    };
    let (uid, gid) = owner_for(&metadata, target);
    let _ = std::os::unix::fs::chown(temporary, Some(uid), Some(gid));
}

#[cfg(unix)]
fn owner_for(metadata: &std::fs::Metadata, target: &Path) -> (u32, u32) {
    use std::os::unix::fs::MetadataExt;
    if metadata.uid() == 0 {
        if let Some(parent) = target.parent() {
            if let Ok(parent_metadata) = std::fs::metadata(parent) {
                if parent_metadata.uid() != 0 {
                    return (parent_metadata.uid(), parent_metadata.gid());
                }
            }
        }
    }
    (metadata.uid(), metadata.gid())
}

fn sync_parent(target: &Path) {
    #[cfg(unix)]
    if let Some(parent) = target.parent() {
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = target;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "oag-atomic-{name}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        path
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let root = temp_dir("lock");
        let target = root.join("binary");
        let first = Lock::acquire(&target).expect("first lock");
        let wait = Duration::from_millis(40);
        assert!(Lock::acquire_with_wait(&target, wait).is_err());
        drop(first);
        assert!(Lock::acquire_with_wait(&target, wait).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_atomic_replaces_destination_and_cleans_temp() {
        let root = temp_dir("write");
        let destination = root.join("destination");
        write_atomic(&destination, b"first").expect("atomic write");
        assert_eq!(std::fs::read(&destination).expect("read"), b"first");
        write_atomic(&destination, b"second").expect("atomic replace");
        assert_eq!(std::fs::read(&destination).expect("read"), b"second");
        let remaining: Vec<_> = std::fs::read_dir(&root)
            .expect("readdir")
            .flatten()
            .collect();
        assert_eq!(remaining.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn staging_uses_unique_names_and_install_replaces_target() {
        let root = temp_dir("stage");
        let target = root.join("binary");
        std::fs::write(&target, b"old").expect("old");
        let first = write_staged(&target, "test", b"new").expect("staged 1");
        let second = write_staged(&target, "test", b"new2").expect("staged 2");
        assert_ne!(first, second);
        install(&first, &target).expect("install");
        assert_eq!(std::fs::read(&target).expect("read"), b"new");
        assert!(second.exists());
        let _ = std::fs::remove_file(&second);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_unchanged_accepts_identical_and_rejects_modified() {
        let root = temp_dir("unchanged");
        let target = root.join("binary");
        std::fs::write(&target, b"first").expect("write");
        verify_unchanged(&target, b"first").expect("identical");
        std::fs::write(&target, b"other").expect("rewrite");
        let error = verify_unchanged(&target, b"first").expect_err("changed");
        assert!(error.contains("изменился"), "{error}");
        std::fs::write(&target, b"firstX").expect("length changed");
        assert!(verify_unchanged(&target, b"first").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn busy_error_adds_actionable_hint() {
        let busy = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(replacement_error(Path::new("agy.exe"), &busy).contains("занят"));
        let missing = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        assert!(!replacement_error(Path::new("agy.exe"), &missing).contains("занят"));
    }

    #[cfg(unix)]
    #[test]
    fn staging_preserves_executable_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("mode");
        let target = root.join("binary");
        std::fs::write(&target, b"old").expect("old");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).expect("mode");
        let staged = write_staged(&target, "mode", b"new").expect("staged");
        let mode = std::fs::metadata(&staged)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        let _ = std::fs::remove_file(&staged);
        let _ = std::fs::remove_dir_all(&root);
    }
}
