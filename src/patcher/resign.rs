//! macOS `.app` bundle signature inspection and re-signing after patching.
//!
//! Replacing a sealed binary or `app.asar` inside a `.app` bundle breaks
//! `Contents/_CodeSignature/CodeResources`. On macOS this module checks whether
//! Library Validation requires explicit opt-in (`OAG_MACOS_DISABLE_LIBRARY_VALIDATION=1`),
//! preserves existing signing flags and entitlements, and verifies the resulting
//! seal with `codesign --verify --deep --strict`. Non-macOS targets are no-ops.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[path = "resign_profile.rs"]
mod profile;

static ALLOW_DISABLE_LIBRARY_VALIDATION: AtomicBool = AtomicBool::new(false);

/// Enables or disables injecting the Library Validation exception on macOS.
#[allow(dead_code)]
pub fn set_allow_disable_library_validation(allow: bool) {
    ALLOW_DISABLE_LIBRARY_VALIDATION.store(allow, Ordering::Relaxed);
}

#[cfg(target_os = "macos")]
fn allow_disable_library_validation() -> bool {
    ALLOW_DISABLE_LIBRARY_VALIDATION.load(Ordering::Relaxed)
        || std::env::var("OAG_MACOS_DISABLE_LIBRARY_VALIDATION").is_ok_and(|v| v == "1")
}

/// Returns the enclosing `.app` bundle directory when `path` lies inside one.
pub fn bundle_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with(".app"))
        })
        .map(Path::to_path_buf)
}

/// Verifies the enclosing bundle before modifying any bytes inside it.
pub fn preflight(target: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let Some(bundle) = bundle_root(target) else {
            return Ok(());
        };
        let needs_exception = profile::requires_opt_in(&bundle)
            .map_err(|error| format!("{error}; патч не применён"))?;
        if needs_exception && !allow_disable_library_validation() {
            return Err(format!(
                "{} требует Library Validation; установите OAG_MACOS_DISABLE_LIBRARY_VALIDATION=1 для явного разрешения",
                bundle.display()
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target;
        Ok(())
    }
}

/// Ad-hoc signs and verifies a staged binary before renaming it into place.
pub fn sign_staged(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        clear_quarantine(path);
        if !sign_binary(path) {
            return Err("codesign не смог подписать временный файл; оригинал не изменён".to_owned());
        }
        if !verify_strict(path) {
            return Err(
                "codesign --verify --strict не прошёл на временном файле; оригинал не изменён"
                    .to_owned(),
            );
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Ok(())
    }
}

/// Re-signs and verifies the enclosing `.app` bundle, rolling back on failure.
pub fn after_patch(target: &Path, original: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let Some(bundle) = bundle_root(target) else {
            return Ok(());
        };
        if sign_bundle(&bundle).is_ok() && verified(&bundle) {
            return Ok(());
        }
        let _ = crate::patcher::atomic::write_atomic(target, original);
        let _ = sign_bundle(&bundle);
        Err(format!(
            "не удалось переподписать или проверить {}; оригинал восстановлен",
            bundle.display()
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (target, original);
        Ok(())
    }
}

/// Re-signs a restored binary (and its enclosing bundle if any).
pub fn after_restore(binary: &Path) {
    #[cfg(target_os = "macos")]
    {
        if let Some(bundle) = bundle_root(binary) {
            if verified(&bundle) {
                return;
            }
            let _ = sign_binary(binary);
            let _ = sign_bundle(&bundle);
            return;
        }
        let _ = sign_binary(binary);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = binary;
}

/// Re-signs the enclosing `.app` bundle after restoring a resource file.
pub fn after_resource_restore(resource: &Path) {
    #[cfg(target_os = "macos")]
    if let Some(bundle) = bundle_root(resource) {
        if !verified(&bundle) {
            let _ = sign_bundle(&bundle);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = resource;
}

#[cfg(target_os = "macos")]
const CODESIGN: &str = "/usr/bin/codesign";
#[cfg(target_os = "macos")]
const XATTR: &str = "/usr/bin/xattr";

#[cfg(target_os = "macos")]
fn verified(path: &Path) -> bool {
    std::process::Command::new(CODESIGN)
        .args(["--verify", "--deep", "--strict"])
        .arg(path)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(target_os = "macos")]
fn verify_strict(path: &Path) -> bool {
    std::process::Command::new(CODESIGN)
        .args(["--verify", "--strict"])
        .arg(path)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(target_os = "macos")]
fn clear_quarantine(path: &Path) {
    let _ = std::process::Command::new(XATTR)
        .args(["-dr", "com.apple.quarantine"])
        .arg(path)
        .output();
}

#[cfg(target_os = "macos")]
fn sign_binary(path: &Path) -> bool {
    clear_quarantine(path);
    std::process::Command::new(CODESIGN)
        .args(["--force", "--sign", "-"])
        .arg(path)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(target_os = "macos")]
fn sign_bundle(bundle: &Path) -> Result<(), String> {
    clear_quarantine(bundle);
    let info = profile::read(bundle)?;
    let inject = profile::needs_exception(&info);
    if inject && !allow_disable_library_validation() {
        return Err(format!(
            "{} требует Library Validation; установите OAG_MACOS_DISABLE_LIBRARY_VALIDATION=1",
            bundle.display()
        ));
    }
    profile::sign_bundle(bundle, &info, inject)?;
    if inject {
        let after = profile::read(bundle)?;
        if !profile::has_disable_library_validation(&after.entitlements) {
            return Err(format!(
                "codesign не сохранил исключение library-validation в {}",
                bundle.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_enclosing_app_bundle() {
        let path =
            Path::new("/Applications/Antigravity.app/Contents/Resources/bin/language_server");
        assert_eq!(
            bundle_root(path).as_deref(),
            Some(Path::new("/Applications/Antigravity.app"))
        );
        assert_eq!(
            bundle_root(Path::new("/opt/antigravity/language_server")),
            None
        );
    }
}
