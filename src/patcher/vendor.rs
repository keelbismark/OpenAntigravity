//! Vendor origin verification before rewriting a stock executable.
//!
//! Only official Google builds (or Go ELF images inside Linux/WSL) should be
//! patched: macOS verifies `TeamIdentifier=EQHXZ8M8AV`, Windows verifies a
//! valid Authenticode signature with `CN=Google LLC`, and ELF binaries must
//! carry Go's `\xff Go buildinf:` marker. Unknown containers fail closed.

use std::path::Path;

#[cfg(any(target_os = "macos", test))]
const GOOGLE_TEAM_ID: &str = "TeamIdentifier=EQHXZ8M8AV";

/// Returns true when `data` starts with an ELF, PE, or Mach-O container header.
pub fn is_native_container(data: &[u8]) -> bool {
    if data.starts_with(b"\x7fELF") {
        return true;
    }
    if crate::patcher::pe::is_pe(data) {
        return true;
    }
    data.len() >= 4
        && matches!(
            &data[0..4],
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xca, 0xfe, 0xba, 0xbf]
        )
}

/// Verifies that `path`/`data` looks like an official stock build.
pub fn verify(path: &Path, data: &[u8]) -> Result<(), String> {
    if data.starts_with(b"\x7fELF") {
        return if is_verified_go_elf(data) {
            Ok(())
        } else {
            Err(format!(
                "{} не является Go ELF-бинарником; файл оставлен без изменений",
                path.display()
            ))
        };
    }
    verify_native(path)
}

fn verify_native(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        verify_macos(path)
    }
    #[cfg(target_os = "windows")]
    {
        verify_windows(path)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Err(format!(
            "{} не является ELF-бинарником; файл оставлен без изменений",
            path.display()
        ))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = path;
        Err("проверка подписи поставщика не поддерживается на этой платформе".to_owned())
    }
}

#[cfg(target_os = "macos")]
fn verify_macos(path: &Path) -> Result<(), String> {
    let verify = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--"])
        .arg(path)
        .output()
        .map_err(|error| format!("не удалось запустить codesign: {error}"))?;
    if !verify.status.success() {
        return Err(format!(
            "{} не имеет валидной подписи; файл оставлен без изменений",
            path.display()
        ));
    }
    let details = std::process::Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2", "--"])
        .arg(path)
        .output()
        .map_err(|error| format!("не удалось запустить codesign: {error}"))?;
    if !details.status.success() {
        return Err(format!(
            "не удалось прочитать детали подписи {}; файл оставлен без изменений",
            path.display()
        ));
    }
    let stderr = String::from_utf8_lossy(&details.stderr);
    let stdout = String::from_utf8_lossy(&details.stdout);
    if codesign_output_has_google_team_id(&stderr, &stdout) {
        Ok(())
    } else {
        Err(format!(
            "{} подписан не Google; файл оставлен без изменений",
            path.display()
        ))
    }
}

#[cfg(any(target_os = "macos", test))]
fn codesign_output_has_google_team_id(stderr: &str, stdout: &str) -> bool {
    stderr
        .lines()
        .chain(stdout.lines())
        .any(|line| line.trim() == GOOGLE_TEAM_ID)
}

#[cfg(target_os = "windows")]
fn verify_windows(path: &Path) -> Result<(), String> {
    let Some(path_str) = path.to_str() else {
        return Err("путь к бинарнику не является валидным UTF-8".to_owned());
    };
    if path_str.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')) {
        return Err("путь к бинарнику содержит недопустимый символ".to_owned());
    }
    let escaped = path_str.replace('\'', "''");
    let script = format!(
        "$sig = Get-AuthenticodeSignature -LiteralPath '{escaped}'; \
         if ($sig -and $sig.Status -eq 'Valid' -and $sig.SignerCertificate) {{ \
             Write-Output $sig.SignerCertificate.Subject \
         }}"
    );
    let output = crate::utils::powershell_within(&script, std::time::Duration::from_secs(15))
        .ok_or_else(|| {
            format!(
                "таймаут или ошибка запуска PowerShell при проверке подписи {}",
                path.display()
            )
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(format!(
            "не удалось проверить Authenticode-подпись {}: {}",
            path.display(),
            if stderr.is_empty() {
                "ошибка powershell".to_owned()
            } else {
                stderr
            }
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout
        .lines()
        .any(|line| subject_has_google_llc_cn(line.trim()))
    {
        Ok(())
    } else {
        Err(format!(
            "{} не имеет валидной Authenticode-подписи Google LLC; файл оставлен без изменений",
            path.display()
        ))
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn subject_has_google_llc_cn(subject: &str) -> bool {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in subject.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => parts.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts.into_iter().any(|rdn| {
        rdn.trim().split_once('=').is_some_and(|(key, value)| {
            key.trim().eq_ignore_ascii_case("CN") && value.trim() == "Google LLC"
        })
    })
}

pub(crate) fn is_verified_go_elf(data: &[u8]) -> bool {
    const MARKER: &[u8] = b"\xff Go buildinf:";
    data.starts_with(b"\x7fELF") && memchr::memmem::find(data, MARKER).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_google_signer_subjects_with_quotes_and_commas() {
        assert!(subject_has_google_llc_cn(
            "CN=Google LLC, O=Google LLC, L=Mountain View, S=California, C=US"
        ));
        assert!(subject_has_google_llc_cn(
            "O=\"Example, Inc.\", CN=\"Google LLC\""
        ));
        assert!(!subject_has_google_llc_cn("CN=Not Google LLC, O=Example"));
        assert!(!subject_has_google_llc_cn(""));
    }

    #[test]
    fn recognizes_google_team_id_as_whole_line() {
        assert!(codesign_output_has_google_team_id(
            "TeamIdentifier=EQHXZ8M8AV\n",
            ""
        ));
        assert!(!codesign_output_has_google_team_id(
            "TeamIdentifier=OTHER\n",
            "TeamIdentifier=EQHXZ8M8AV-x"
        ));
    }

    #[test]
    fn elf_requires_go_build_info_marker() {
        let mut data = b"\x7fELF".to_vec();
        data.extend_from_slice(b"\xff Go buildinf:");
        assert!(is_verified_go_elf(&data));
        assert!(!is_verified_go_elf(b"\x7fELFplain"));
        assert!(!is_verified_go_elf(b"MZ\xff Go buildinf:"));
    }

    #[test]
    fn detects_native_containers() {
        assert!(is_native_container(b"\x7fELF\x02\x01"));
        assert!(is_native_container(&[0xcf, 0xfa, 0xed, 0xfe]));
        assert!(is_native_container(&[0xca, 0xfe, 0xba, 0xbe]));
        assert!(!is_native_container(b"..ineligible.."));
    }
}
