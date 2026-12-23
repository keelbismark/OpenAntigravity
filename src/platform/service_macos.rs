//! macOS `launchd` service descriptor and async unload waiter.

use std::path::PathBuf;
#[cfg(any(target_os = "macos", test))]
use std::time::Duration;

pub const LABEL: &str = "io.openantigravity.relay";
#[cfg(any(target_os = "macos", test))]
pub const UNLOAD_BUDGET: Duration = Duration::from_secs(15);
#[cfg(any(target_os = "macos", test))]
pub const UNLOAD_POLL: Duration = Duration::from_millis(250);

pub fn plist_path() -> PathBuf {
    PathBuf::from(format!("/Library/LaunchDaemons/{LABEL}.plist"))
}

pub fn render_plist(exe_path: &str, args: &[&str]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>",
    );
    xml.push_str(&escape_xml(LABEL));
    xml.push_str("</string>\n  <key>ProgramArguments</key>\n  <array>\n    <string>");
    xml.push_str(&escape_xml(exe_path));
    xml.push_str("</string>\n");
    for arg in args {
        xml.push_str("    <string>");
        xml.push_str(&escape_xml(arg));
        xml.push_str("</string>\n");
    }
    xml.push_str(
        "  </array>\n  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <true/>\n</dict>\n</plist>\n",
    );
    xml
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Polls until `launchctl bootout` finishes unloading the job or `budget` elapses.
#[cfg(any(target_os = "macos", test))]
pub fn wait_for_launchd_unload<Q, S>(
    mut loaded: Q,
    mut sleep: S,
    budget: Duration,
    poll: Duration,
) -> bool
where
    Q: FnMut() -> bool,
    S: FnMut(Duration),
{
    let mut waited = Duration::ZERO;
    loop {
        if !loaded() {
            return true;
        }
        if waited >= budget {
            return false;
        }
        sleep(poll);
        waited += poll;
    }
}

#[cfg(target_os = "macos")]
fn mac_job_loaded() -> bool {
    use std::process::{Command, Stdio};
    Command::new("launchctl")
        .args(["print", &format!("system/{LABEL}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "macos")]
pub fn install_and_start(exe_path: &str, args: &[&str]) -> Result<(), String> {
    let path = plist_path();
    let content = render_plist(exe_path, args);
    crate::patcher::atomic::write_atomic(&path, content.as_bytes())
        .map_err(|e| format!("не удалось записать plist {path:?}: {e}"))?;
    let plist_str = path
        .to_str()
        .ok_or_else(|| "путь launchd plist не является валидным UTF-8".to_owned())?;
    let target = format!("system/{LABEL}");
    if mac_job_loaded() {
        let _ = std::process::Command::new("launchctl")
            .args(["bootout", &target])
            .status();
        let _ = wait_for_launchd_unload(mac_job_loaded, std::thread::sleep, UNLOAD_BUDGET, UNLOAD_POLL);
    }
    for attempt in 0..12 {
        let boot = std::process::Command::new("launchctl")
            .args(["bootstrap", "system", plist_str])
            .status()
            .is_ok_and(|s| s.success());
        let kick = std::process::Command::new("launchctl")
            .args(["kickstart", "-k", &target])
            .status()
            .is_ok_and(|s| s.success());
        if boot || kick {
            return Ok(());
        }
        if attempt < 11 {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Err("launchctl не смог запустить сервис Open Antigravity".to_owned())
}

#[cfg(target_os = "macos")]
pub fn stop_and_remove() -> Result<(), String> {
    let target = format!("system/{LABEL}");
    let _ = std::process::Command::new("launchctl")
        .args(["bootout", &target])
        .status();
    let _ = wait_for_launchd_unload(mac_job_loaded, std::thread::sleep, UNLOAD_BUDGET, UNLOAD_POLL);
    let path = plist_path();
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("не удалось удалить plist: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_escaped_launchd_plist() {
        let xml = render_plist("/Applications/Open & AG", &["--forwarder"]);
        assert!(xml.contains(LABEL));
        assert!(xml.contains("Open &amp; AG"));
        assert!(xml.contains("<string>--forwarder</string>"));
        assert!(xml.contains("<key>KeepAlive</key>"));
    }

    #[test]
    fn unload_waiter_stops_on_unload_or_budget() {
        let mut checks = 0;
        let ok = wait_for_launchd_unload(
            || {
                checks += 1;
                checks < 3
            },
            |_| {},
            Duration::from_secs(5),
            Duration::from_millis(250),
        );
        assert!(ok && checks == 3);

        let timed_out = wait_for_launchd_unload(
            || true,
            |_| {},
            Duration::from_millis(500),
            Duration::from_millis(250),
        );
        assert!(!timed_out);
    }
}
