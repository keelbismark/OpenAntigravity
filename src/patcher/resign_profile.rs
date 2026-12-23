//! macOS signature flag and entitlement preservation helpers.

#![cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]

#[cfg(target_os = "macos")]
use std::path::Path;

const DISABLE_KEY: &str = "<key>com.apple.security.cs.disable-library-validation</key>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Info {
    pub(super) flags: Vec<String>,
    pub(super) entitlements: String,
}

pub(super) fn parse_flags(output: &str) -> Vec<String> {
    for line in output.lines() {
        let Some(position) = line.find("flags=") else {
            continue;
        };
        let rest = &line[position + "flags=".len()..];
        let Some(start) = rest.find('(') else {
            continue;
        };
        let Some(end) = rest[start + 1..].find(')') else {
            continue;
        };
        return rest[start + 1..start + 1 + end]
            .split(',')
            .map(|flag| flag.trim().to_owned())
            .filter(|flag| !flag.is_empty())
            .collect();
    }
    Vec::new()
}

pub(super) fn has_disable_library_validation(xml: &str) -> bool {
    let Some(position) = xml.find(DISABLE_KEY) else {
        return false;
    };
    let tail = &xml[position + DISABLE_KEY.len()..];
    let value_end = tail.find("<key>").unwrap_or(tail.len());
    tail[..value_end].contains("<true")
}

pub(super) fn with_disable_library_validation(xml: &str) -> Result<String, String> {
    if has_disable_library_validation(xml) {
        return Ok(xml.to_owned());
    }
    let entry = format!("{DISABLE_KEY}<true/>");
    if xml.trim().is_empty() {
        return Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>{entry}</dict></plist>"
        ));
    }
    if let Some(position) = xml.find("<dict>") {
        let insert = position + "<dict>".len();
        return Ok(format!("{}{entry}{}", &xml[..insert], &xml[insert..]));
    }
    if let Some(position) = xml.find("<dict/>") {
        return Ok(format!(
            "{}<dict>{entry}</dict>{}",
            &xml[..position],
            &xml[position + "<dict/>".len()..]
        ));
    }
    Err("entitlements не являются словарём plist".to_owned())
}

pub(super) fn options(flags: &[String]) -> Vec<String> {
    ["kill", "hard", "restrict", "library-validation", "runtime"]
        .iter()
        .filter(|name| flags.iter().any(|flag| flag == *name))
        .map(|name| (*name).to_owned())
        .collect()
}

pub(super) fn needs_exception(info: &Info) -> bool {
    info.flags.iter().any(|flag| flag == "library-validation")
        && !has_disable_library_validation(&info.entitlements)
}

#[cfg(target_os = "macos")]
pub(super) fn requires_opt_in(path: &Path) -> Result<bool, String> {
    let info = read(path)?;
    Ok(needs_exception(&info))
}

#[cfg(target_os = "macos")]
const CODESIGN: &str = "/usr/bin/codesign";

#[cfg(target_os = "macos")]
pub(super) fn read(path: &Path) -> Result<Info, String> {
    let display = std::process::Command::new(CODESIGN)
        .args(["-dv", "--verbose=4"])
        .arg(path)
        .output()
        .map_err(|error| format!("не удалось запустить codesign: {error}"))?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&display.stdout),
        String::from_utf8_lossy(&display.stderr)
    );
    if !display.status.success() {
        return Err(format!(
            "не удалось прочитать подпись {}: {}",
            path.display(),
            first_line(&combined, "codesign -dv failed")
        ));
    }
    let flags = parse_flags(&combined);
    let entitlements = std::process::Command::new(CODESIGN)
        .args(["-d", "--entitlements", ":-"])
        .arg(path)
        .output()
        .map_err(|error| format!("не удалось запустить codesign: {error}"))?;
    if !entitlements.status.success() {
        let stderr = String::from_utf8_lossy(&entitlements.stderr);
        return Err(format!(
            "не удалось прочитать entitlements {}: {}",
            path.display(),
            first_line(&stderr, "codesign -d --entitlements failed")
        ));
    }
    let raw = String::from_utf8_lossy(&entitlements.stdout)
        .trim()
        .to_owned();
    let entitlements = if raw.contains("<plist") {
        raw
    } else {
        String::new()
    };
    Ok(Info {
        flags,
        entitlements,
    })
}

#[cfg(target_os = "macos")]
pub(super) fn sign_bundle(
    bundle: &Path,
    info: &Info,
    inject_exception: bool,
) -> Result<(), String> {
    let entitlements = if inject_exception {
        Some(with_disable_library_validation(&info.entitlements)?)
    } else if info.entitlements.trim().is_empty() {
        None
    } else {
        Some(info.entitlements.clone())
    };
    let temporary = entitlements
        .as_deref()
        .map(write_temp_entitlements)
        .transpose()?;
    let mut command = std::process::Command::new(CODESIGN);
    command.args(["--force", "--sign", "-"]);
    let flags = options(&info.flags);
    if !flags.is_empty() {
        command.arg("--options").arg(flags.join(","));
    }
    if let Some(path) = &temporary {
        command.arg("--entitlements").arg(path);
    }
    command.arg(bundle);
    let output = command
        .output()
        .map_err(|error| format!("не удалось запустить codesign: {error}"));
    if let Some(path) = &temporary {
        let _ = std::fs::remove_file(path);
    }
    let output = output?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "codesign завершился с ошибкой на {}: {}",
            bundle.display(),
            first_line(&stderr, "codesign failed")
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn first_line<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(fallback)
}

#[cfg(target_os = "macos")]
fn write_temp_entitlements(xml: &str) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "oag-entitlements-{}-{sequence}.plist",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| format!("не удалось создать {}: {error}", path.display()))?;
    if let Err(error) = file.write_all(xml.as_bytes()) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("не удалось записать {}: {error}", path.display()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flags_and_preserves_entitlements() {
        let output = "flags=0x12a00(kill,restrict,library-validation,runtime) hashes=3+7\n";
        assert_eq!(
            parse_flags(output),
            vec!["kill", "restrict", "library-validation", "runtime"]
        );
        assert_eq!(
            options(&["adhoc".to_owned(), "runtime".to_owned()]),
            vec!["runtime"]
        );
        let xml = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>a</key><true/></dict></plist>";
        let patched = with_disable_library_validation(xml).expect("insert");
        assert!(has_disable_library_validation(&patched));
        assert!(patched.contains("<key>a</key><true/>"));
        assert_eq!(
            with_disable_library_validation(&patched).expect("idempotent"),
            patched
        );
        assert!(with_disable_library_validation("<not-a-dict/>").is_err());
    }

    #[test]
    fn exception_only_needed_with_library_validation() {
        let mut info = Info {
            flags: vec!["library-validation".to_owned(), "runtime".to_owned()],
            entitlements: String::new(),
        };
        assert!(needs_exception(&info));
        info.entitlements = with_disable_library_validation("").expect("xml");
        assert!(!needs_exception(&info));
    }
}
