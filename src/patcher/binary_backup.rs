//! Verified pristine stock backups for patched native binaries.
//!
//! Storing the original bytes with a SHA-256 sidecar lets `unpatch_binary`
//! restore Google's exact Authenticode signature (which `pe::fixup_if_pe` drops
//! on patched Windows images) and guarantees patch -> unpatch -> patch cycles
//! stay verifiable.

use std::fs;
use std::path::{Path, PathBuf};

use crate::patcher::{atomic, resign, vendor};

pub(super) fn backup_path(bin_path: &Path) -> PathBuf {
    let mut s = bin_path.as_os_str().to_os_string();
    s.push(".oag_backup");
    PathBuf::from(s)
}

pub(super) fn hash_path(bin_path: &Path) -> PathBuf {
    let mut s = bin_path.as_os_str().to_os_string();
    s.push(".oag_backup.sha256");
    PathBuf::from(s)
}

/// Saves `data` as the pristine backup unless a verified backup already exists.
pub(super) fn remember(bin_path: &Path, data: &[u8]) -> Result<(), String> {
    let bak = backup_path(bin_path);
    let digest_file = hash_path(bin_path);
    if bak.exists() && digest_file.exists() {
        if let (Ok(expected), Ok(actual)) = (
            fs::read_to_string(&digest_file),
            atomic::sha256_file_hex(&bak),
        ) {
            if actual.eq_ignore_ascii_case(expected.trim()) {
                return Ok(());
            }
        }
    }
    let digest = atomic::sha256_hex(data);
    atomic::write_atomic(&bak, data)?;
    atomic::write_atomic(&digest_file, digest.as_bytes())?;
    Ok(())
}

/// Restores `bin_path` from its verified stock backup and removes the backup.
/// Returns `Ok(false)` when no backup exists.
pub(super) fn restore_verified(
    bin_path: &Path,
    write_signed: impl Fn(&Path, &[u8], bool) -> Result<(), String>,
) -> Result<bool, String> {
    let bak = backup_path(bin_path);
    let digest_file = hash_path(bin_path);
    if !bak.exists() || !digest_file.exists() {
        return Ok(false);
    }
    let expected = fs::read_to_string(&digest_file)
        .map_err(|e| format!("не удалось прочитать контрольную сумму бэкапа: {e}"))?;
    let actual = atomic::sha256_file_hex(&bak)
        .map_err(|e| format!("не удалось проверить бэкап: {e}"))?;
    if !actual.eq_ignore_ascii_case(expected.trim()) {
        return Err("контрольная сумма бэкапа не совпадает; восстановление отменено".to_owned());
    }
    let original = fs::read(&bak)
        .map_err(|e| format!("не удалось прочитать бэкап {}: {e}", bak.display()))?;
    let is_native = vendor::is_native_container(&original);
    write_signed(bin_path, &original, is_native)?;
    if is_native {
        resign::after_restore(bin_path);
    }
    let _ = fs::remove_file(&bak);
    let _ = fs::remove_file(&digest_file);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_verifies_and_restores_stock_backup() {
        let dir = std::env::temp_dir().join(format!("oag-bin-bak-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let target = dir.join("app.bin");
        fs::write(&target, b"original-bytes").expect("stock");
        remember(&target, b"original-bytes").expect("remember");
        fs::write(&target, b"patched-bytes!").expect("patched");

        let restored = restore_verified(&target, |path, data, _| atomic::write_atomic(path, data))
            .expect("restore");
        assert!(restored);
        assert_eq!(fs::read(&target).expect("read"), b"original-bytes");
        assert!(!backup_path(&target).exists());
        assert!(!hash_path(&target).exists());

        // Corrupted backup must be rejected.
        remember(&target, b"original-bytes").expect("remember 2");
        fs::write(backup_path(&target), b"tampered-bytes").expect("tamper");
        assert!(
            restore_verified(&target, |path, data, _| atomic::write_atomic(path, data)).is_err()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
