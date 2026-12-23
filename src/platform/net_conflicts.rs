//! Detection of network and environment conflicts affecting Antigravity traffic:
//! active TUN/VPN default routes, `fake-ip` pools (198.18.0.0/15), GPO NRPT
//! shadows, stale persistent proxy variables, and foreign `AG_LS_PROXY` owners.

use std::net::{IpAddr, Ipv4Addr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Returns `true` if `ip` sits inside the benchmark/fake-ip block `198.18.0.0/15`.
pub fn is_fake_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 198 && (b == 18 || b == 19)
        }
        IpAddr::V6(_) => false,
    }
}

/// Checks whether `daily-cloudcode-pa.googleapis.com` currently resolves to a
/// `198.18.0.0/15` fake-ip address injected by a TUN proxy client.
pub fn detect_fake_ip_resolution() -> Vec<Ipv4Addr> {
    let Ok(addrs) = ("daily-cloudcode-pa.googleapis.com", 443).to_socket_addrs() else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for addr in addrs {
        if let IpAddr::V4(v4) = addr.ip() {
            if is_fake_ip(IpAddr::V4(v4)) && !hits.contains(&v4) {
                hits.push(v4);
            }
        }
    }
    hits
}

/// Detects an active TUN or virtual default-route interface, returning a short label.
pub fn detect_tun_interface() -> Option<String> {
    detect_tun_platform()
}

#[cfg(target_os = "linux")]
fn detect_tun_platform() -> Option<String> {
    let route = std::fs::read_to_string("/proc/net/route").ok()?;
    let iface = parse_linux_default_interface(&route)?;
    let base = format!("/sys/class/net/{iface}");
    let tun = std::path::Path::new(&base).join("tun_flags").exists();
    let physical = std::path::Path::new(&base).join("device").exists();
    (tun || !physical).then_some(iface)
}

#[cfg(target_os = "macos")]
fn detect_tun_platform() -> Option<String> {
    let mut cmd = std::process::Command::new("route");
    cmd.args(["-n", "get", "default"]);
    let out = crate::utils::bounded_output(&mut cmd, Duration::from_secs(3))?;
    if !out.status.success() {
        return None;
    }
    parse_macos_interface(&String::from_utf8_lossy(&out.stdout))
        .filter(|label| is_tunnel_label(label))
}

#[cfg(target_os = "windows")]
fn detect_tun_platform() -> Option<String> {
    let script = "$r=Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue \
        | Sort-Object RouteMetric,InterfaceMetric | Select-Object -First 1; \
        if($r){$a=Get-NetAdapter -InterfaceIndex $r.InterfaceIndex -ErrorAction SilentlyContinue; \
        if($a -and $a.Status -eq 'Up' -and ($a.Virtual -eq $true -or $a.HardwareInterface -eq $false))\
        {Write-Output ($a.Name + '|' + $a.InterfaceDescription)}}";
    let out = crate::utils::powershell_within(script, Duration::from_secs(6))?;
    if !out.status.success() {
        return None;
    }
    parse_windows_adapter(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn detect_tun_platform() -> Option<String> {
    None
}

/// Checks Windows Group Policy NRPT keys (`DnsPolicyConfig`) that can shadow
/// local rules set by Open Antigravity.
#[cfg(target_os = "windows")]
pub fn gpo_nrpt_rules() -> Vec<String> {
    let mut cmd = std::process::Command::new("reg");
    cmd.args([
        "query",
        r"HKLM\SOFTWARE\Policies\Microsoft\Windows NT\DNSClient\DnsPolicyConfig",
        "/s",
    ]);
    let Some(out) = crate::utils::bounded_output(
        crate::utils::no_window(&mut cmd),
        Duration::from_secs(4),
    ) else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_gpo_nrpt_names(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "windows"))]
pub fn gpo_nrpt_rules() -> Vec<String> {
    Vec::new()
}

/// Returns foreign `AG_LS_PROXY` value if another tool set it to a non-ours endpoint.
pub fn foreign_ag_ls_proxy() -> Option<String> {
    let val = std::env::var("AG_LS_PROXY").ok()?;
    let trimmed = val.trim();
    let ours = crate::proxy::proxy_url();
    if trimmed.is_empty() || crate::endpoint::is_ours_on_any_port(trimmed, &ours) {
        return None;
    }
    Some(crate::diag::mask_proxy_line(trimmed))
}

/// Returns persistent/environment proxy variables pointing at an unreachable local port.
pub fn stale_proxy_vars() -> Vec<(String, String)> {
    let mut vars = read_env_proxy_vars();
    #[cfg(target_os = "windows")]
    for entry in read_windows_user_proxy_vars() {
        if !vars.iter().any(|(k, _)| k.eq_ignore_ascii_case(&entry.0)) {
            vars.push(entry);
        }
    }
    let mut stale = Vec::new();
    let ours = crate::proxy::proxy_url();
    for (name, value) in vars {
        if crate::endpoint::is_ours_on_any_port(&value, &ours) {
            continue;
        }
        if let Some(addr) = parse_loopback_socket(&value) {
            if TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_err() {
                stale.push((name, crate::diag::mask_proxy_line(&value)));
            }
        }
    }
    stale
}

fn read_env_proxy_vars() -> Vec<(String, String)> {
    const KEYS: [&str; 6] = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];
    let mut out = Vec::new();
    for key in KEYS {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !out.iter().any(|(k, _): &(String, String)| k == key) {
                out.push((key.to_owned(), trimmed.to_owned()));
            }
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn read_windows_user_proxy_vars() -> Vec<(String, String)> {
    let mut cmd = std::process::Command::new("reg");
    cmd.args(["query", r"HKCU\Environment"]);
    let Some(out) = crate::utils::bounded_output(
        crate::utils::no_window(&mut cmd),
        Duration::from_secs(3),
    ) else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_reg_proxy_vars(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_default_interface(text: &str) -> Option<String> {
    for line in text.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let iface = fields.next()?;
        let destination = fields.next()?;
        if destination == "00000000" {
            return Some(iface.to_owned());
        }
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn is_tunnel_label(label: &str) -> bool {
    let name = label.trim().to_ascii_lowercase();
    ["utun", "tun", "tap", "wg", "ppp", "ipsec"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_interface(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case("interface")
            .then(|| value.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_adapter(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| l.contains('|'))?;
    let (name, desc) = line.split_once('|')?;
    let name = name.trim();
    let desc = desc.trim();
    if name.is_empty() && desc.is_empty() {
        return None;
    }
    Some(if desc.is_empty() {
        name.to_owned()
    } else if name.is_empty() {
        desc.to_owned()
    } else {
        format!("{name} ({desc})")
    })
}

#[cfg(any(target_os = "windows", test))]
fn parse_gpo_nrpt_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("Name") else {
            continue;
        };
        if let Some((_, val)) = rest.split_once("REG_MULTI_SZ").or_else(|| rest.split_once("REG_SZ")) {
            let item = val.trim().replace("\\0", ", ");
            if !item.is_empty() && !names.contains(&item) {
                names.push(item);
            }
        }
    }
    names
}

#[cfg(any(target_os = "windows", test))]
fn parse_reg_proxy_vars(text: &str) -> Vec<(String, String)> {
    const NAMES: [&str; 3] = ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"];
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let Some(kind) = parts.next() else { continue };
        if !kind.starts_with("REG_") {
            continue;
        }
        if !NAMES.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            continue;
        }
        let value = parts.collect::<Vec<_>>().join(" ");
        if !value.trim().is_empty() {
            out.push((name.to_owned(), value.trim().to_owned()));
        }
    }
    out
}

fn parse_loopback_socket(raw: &str) -> Option<std::net::SocketAddr> {
    let stripped = raw
        .trim()
        .split_once("://")
        .map_or(raw.trim(), |(_, rest)| rest);
    let authority = stripped.split('/').next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let addr: std::net::SocketAddr = host_port.parse().ok()?;
    addr.ip().is_loopback().then_some(addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_fake_ip_block_only() {
        assert!(is_fake_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));
        assert!(is_fake_ip(IpAddr::V4(Ipv4Addr::new(198, 19, 255, 254))));
        assert!(!is_fake_ip(IpAddr::V4(Ipv4Addr::new(198, 17, 0, 1))));
        assert!(!is_fake_ip(IpAddr::V4(Ipv4Addr::new(198, 20, 0, 1))));
        assert!(!is_fake_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 53))));
    }

    #[test]
    fn parses_platform_tun_outputs() {
        let linux_route = "Iface\tDestination\tGateway\nwg0\t00000000\t00000000\neth0\t0000A8C0\t00000000\n";
        assert_eq!(parse_linux_default_interface(linux_route).as_deref(), Some("wg0"));
        assert_eq!(parse_macos_interface("   interface: utun4\n"), Some("utun4".into()));
        assert!(is_tunnel_label("utun4"));
        assert!(!is_tunnel_label("en0"));
        assert_eq!(
            parse_windows_adapter("Meta|Meta Tunnel\n"),
            Some("Meta (Meta Tunnel)".into())
        );
    }

    #[test]
    fn parses_gpo_nrpt_and_registry_proxy_vars() {
        let gpo = "HKEY_LOCAL_MACHINE\\...\\{1}\n    Name    REG_MULTI_SZ    .googleapis.com\\0.google.com\n";
        assert_eq!(parse_gpo_nrpt_names(gpo), vec![".googleapis.com, .google.com"]);
        let reg = "    HTTPS_PROXY    REG_SZ    http://127.0.0.1:7890\n    PATH    REG_EXPAND_SZ    C:\\bin\n";
        assert_eq!(
            parse_reg_proxy_vars(reg),
            vec![("HTTPS_PROXY".into(), "http://127.0.0.1:7890".into())]
        );
    }

    #[test]
    fn parses_only_loopback_proxy_sockets() {
        assert_eq!(
            parse_loopback_socket("http://user:pass@127.0.0.1:7890/"),
            Some("127.0.0.1:7890".parse().expect("addr"))
        );
        assert!(parse_loopback_socket("http://203.0.113.10:8080").is_none());
    }
}
