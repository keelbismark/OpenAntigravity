//! Optional user-configured egress rotation hook triggered on Antigravity
//! `400 User location` refusals observed in `ls_log`.
//!
//! Protected by a cooldown (`20s`) and hard execution timeout (`25s`) so a
//! broken hook can never loop or stall the relay.

use std::sync::Mutex;
use std::time::{Duration, Instant};

const COOLDOWN: Duration = Duration::from_secs(20);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(25);

static LAST_RUN: Mutex<Option<Instant>> = Mutex::new(None);

fn cooldown_ready(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|prev| now.duration_since(prev) >= COOLDOWN)
}

/// Runs `settings.relay_rotate_cmd` when configured and outside cooldown.
/// Returns `Some(true)` on success, `Some(false)` on failure, or `None` if disabled/throttled.
pub(super) fn trigger_on_refusal(reason: &str) -> Option<bool> {
    let command = crate::settings::Settings::load().relay_rotate_cmd;
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let now = Instant::now();
    {
        let mut guard = LAST_RUN.lock().unwrap_or_else(|e| e.into_inner());
        if !cooldown_ready(*guard, now) {
            return None;
        }
        *guard = Some(now);
    }
    let mut cmd = shell_command(trimmed);
    cmd.env("OAG_ROTATE_REASON", reason);
    let ok = crate::utils::bounded_output(crate::utils::no_window(&mut cmd), COMMAND_TIMEOUT)
        .is_some_and(|out| out.status.success());
    if ok {
        super::log_proxy(&format!("rotation hook выполнен ({reason})"));
    } else {
        super::log_proxy(&format!("rotation hook завершился с ошибкой ({reason})"));
    }
    Some(ok)
}

fn shell_command(command: &str) -> std::process::Command {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/D", "/C", command]);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_gates_back_to_back_triggers() {
        let t0 = Instant::now();
        assert!(cooldown_ready(None, t0));
        assert!(!cooldown_ready(Some(t0), t0 + Duration::from_secs(5)));
        assert!(!cooldown_ready(Some(t0), t0 + Duration::from_secs(19)));
        assert!(cooldown_ready(Some(t0), t0 + COOLDOWN));
    }
}
