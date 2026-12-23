//! Antigravity-only WSL2 proxy configuration (`OAG_GATEWAY`).
//!
//! Writes only the private `OAG_GATEWAY` variable into
//! `~/.config/environment.d/open-antigravity.conf` with idempotent sourcing
//! blocks in `~/.profile` and `~/.bashrc`, leaving `HTTPS_PROXY`/`HTTP_PROXY`
//! untouched for every non-Antigravity tool inside WSL2.

const BEGIN: &str = "# >>> oag-gateway >>>";
const END: &str = "# <<< oag-gateway <<<";
const CONF_REL: &str = ".config/environment.d/open-antigravity.conf";

pub const DEFAULT_WSL_PROXY_URL: &str = "http://127.0.0.1:53129";

const INSTALL_SCRIPT: &str = r##"
import os, sys
home = os.path.expanduser("~")
url = sys.argv[1]
conf_dir = os.path.join(home, ".config", "environment.d")
conf = os.path.join(conf_dir, "open-antigravity.conf")
body = "OAG_GATEWAY=" + url + "\n"
os.makedirs(conf_dir, exist_ok=True)
with open(conf, "w") as f:
    f.write(body)
BEGIN, END = "# >>> oag-gateway >>>", "# <<< oag-gateway <<<"
block = BEGIN + "\n[ -r '" + conf + "' ] && { set -a; . '" + conf + "'; set +a; }\n" + END + "\n"
for name, create in ((".profile", True), (".bashrc", False)):
    fp = os.path.join(home, name)
    try:
        text = open(fp).read()
    except OSError:
        if not create or os.path.exists(fp):
            continue
        text = ""
    b, e = text.find(BEGIN), text.find(END)
    if b >= 0 and e > b:
        stop = e + len(END)
        if text[stop:stop + 1] == "\n":
            stop += 1
        new = text[:b] + block + text[stop:]
    else:
        sep = "" if (not text or text.endswith("\n")) else "\n"
        new = text + sep + block
    if new != text:
        with open(fp, "w") as f:
            f.write(new)
print("ok")
"##;

const REMOVE_SCRIPT: &str = r##"
import os
home = os.path.expanduser("~")
conf = os.path.join(home, ".config", "environment.d", "open-antigravity.conf")
if os.path.exists(conf):
    os.remove(conf)
BEGIN, END = "# >>> oag-gateway >>>", "# <<< oag-gateway <<<"
for name in (".profile", ".bashrc"):
    fp = os.path.join(home, name)
    try:
        text = open(fp).read()
    except OSError:
        continue
    b, e = text.find(BEGIN), text.find(END)
    if b >= 0 and e > b:
        stop = e + len(END)
        if text[stop:stop + 1] == "\n":
            stop += 1
        new = text[:b] + text[stop:]
        with open(fp, "w") as f:
            f.write(new)
print("ok")
"##;

pub fn render_env_conf(proxy_url: &str) -> String {
    format!("OAG_GATEWAY={}\n", proxy_url.trim())
}

pub fn render_shell_block(conf_path: &str) -> String {
    format!("{BEGIN}\n[ -r '{conf_path}' ] && {{ set -a; . '{conf_path}'; set +a; }}\n{END}\n")
}

pub fn is_valid_action(action: &str) -> bool {
    matches!(action, "install" | "remove" | "status")
}

pub type DistroOutcome = (String, String);

#[cfg(target_os = "windows")]
pub fn run_action(action: &str, proxy_url: &str) -> Result<Vec<DistroOutcome>, String> {
    let Some(distros) = crate::platform::wsl_patch::list_distros() else {
        return Err("WSL не обнаружен или недоступен.".to_owned());
    };
    if distros.is_empty() {
        return Err("Не найдено установленных дистрибутивов WSL.".to_owned());
    }
    let mut results = Vec::new();
    for distro in distros {
        let outcome = match action {
            "install" => run_python_in_distro(&distro, INSTALL_SCRIPT, &[proxy_url]),
            "remove" => run_python_in_distro(&distro, REMOVE_SCRIPT, &[]),
            "status" => status_in_distro(&distro),
            other => return Err(format!("неизвестное действие WSL proxy: {other}")),
        };
        match outcome {
            Ok(msg) => results.push((distro, msg)),
            Err(err) => results.push((distro, format!("ошибка: {err}"))),
        }
    }
    Ok(results)
}

#[cfg(not(target_os = "windows"))]
pub fn run_action(_action: &str, _proxy_url: &str) -> Result<Vec<DistroOutcome>, String> {
    Err("интеграция WSL2 доступна только на Windows.".to_owned())
}

#[cfg(target_os = "windows")]
fn run_python_in_distro(distro: &str, script: &str, args: &[&str]) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["-d", distro, "--", "python3", "-"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = crate::utils::no_window(&mut cmd)
        .spawn()
        .map_err(|e| format!("не удалось запустить wsl.exe: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("ошибка ожидания wsl.exe: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

#[cfg(target_os = "windows")]
fn status_in_distro(distro: &str) -> Result<String, String> {
    let check = format!(
        "import os\np = os.path.expanduser('~/{CONF_REL}')\nprint(open(p).read().strip() if os.path.exists(p) else 'not-configured')"
    );
    run_python_in_distro(distro, &check, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_block_targets_only_oag_gateway() {
        let conf = render_env_conf(DEFAULT_WSL_PROXY_URL);
        assert_eq!(conf, "OAG_GATEWAY=http://127.0.0.1:53129\n");
        assert!(!conf.contains("HTTPS_PROXY"));
        assert!(!conf.contains("HTTP_PROXY"));
        let block = render_shell_block("/home/u/.config/environment.d/open-antigravity.conf");
        assert!(block.contains(BEGIN) && block.contains(END));
        assert!(INSTALL_SCRIPT.contains("OAG_GATEWAY") && !INSTALL_SCRIPT.contains("HTTPS_PROXY"));
        assert!(REMOVE_SCRIPT.contains(BEGIN) && REMOVE_SCRIPT.contains(END));
        assert!(is_valid_action("install") && is_valid_action("remove") && is_valid_action("status"));
        assert!(!is_valid_action("exec"));
    }
}
