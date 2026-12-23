use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::time::Duration;

use crate::utils::powershell;

#[cfg(target_os = "windows")]
#[path = "egress_win.rs"]
mod win_native;

// Finding the ISP-facing interface, and why that is the whole job here.
//
// With a full-tunnel VPN up, the NRPT rules resolve to nothing useful: xbox-dns
// substitutes addresses only for clients it geolocates to a blocked region, and
// through the tunnel it sees a foreign address and forwards the genuine Google
// one. The region gate then answers 400 as if Open Antigravity were not installed.
//
// Routing the resolver addresses back onto the ISP link does not work either,
// and this is worth remembering rather than rediscovering: AmneziaVPN already
// holds its own /32 for exactly those addresses. Equal prefix length hands the
// decision to RouteMetric + InterfaceMetric, where the tunnel's 5 beats
// Ethernet's 26; no legal RouteMetric closes that gap, the only other lever -
// the interface metric - would drag every other route off the VPN with it, and
// the WireGuard tunnel service restores its route as fast as it is deleted.
//
// What does work is not touching the routing table at all: `dns_client` names
// the outgoing interface on the socket via IP_UNICAST_IF, which skips the route
// lookup entirely. Verified against a live tunnel - the same resolver answers
// 172.217.119.4 (genuine Google) through the tunnel and 87.228.47.204 (proxy)
// through the ISP link, and a query to an address nothing holds a route for
// still leaves through the named interface. So this module only has to say
// which interface that is; `hosts_pin` does the rest.

// The resolver addresses used to live here as a single xbox-dns.ru pair. They
// now live in `resolvers`, which holds several providers and picks between them
// per query - a hardcoded pair cannot notice that a provider stopped
// substituting a name, which is exactly how the tool broke. This module is back
// to its one job: naming the interface those queries must leave through.

/// Prefixes an earlier build pinned to the physical adapter. They are harmless
/// but pointless, and the persistent ones outlive the tool, so cleanup drops
/// them. Remove this once no installed build can still have written them.
const LEGACY_PINNED_PREFIXES: &[&str] = &[
    "111.88.96.50/32",
    "111.88.96.51/32",
    "2a00:ab00:1233:26::50/128",
    "2a00:ab00:1233:26::51/128",
];

const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
const IF_TYPE_PPP: u32 = 23;
const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;

const VPN_SUBSTRINGS: &[&str] = &[
    "wintun",
    "wireguard",
    "amnezia",
    "openvpn",
    "tap-windows",
    "tailscale",
    "zerotier",
    "proton",
    "nordlynx",
    "mullvad",
    "surfshark",
    "expressvpn",
    "windscribe",
    "tun2proxy",
    "sing-box",
];
const VPN_WORDS: &[&str] = &["vpn", "happ", "warp"];
const HOST_BRIDGE_SUBSTRINGS: &[&str] = &[
    "hyper-v virtual ethernet",
    "network adapter multiplexor",
    "mac bridge",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdapterKind {
    Isp,
    Vpn,
    Loopback,
    OtherVirtual,
}

#[derive(Debug, Clone)]
pub(super) struct AdapterInfo {
    pub if_index: u32,
    pub if_type: u32,
    pub hardware: bool,
    pub up: bool,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct RouteRow {
    pub if_index: u32,
    pub dst_ip: Ipv4Addr,
    pub prefix_len: u8,
    pub next_hop: Ipv4Addr,
    pub metric: u32,
}

fn contains_word(haystack_lower: &str, word: &str) -> bool {
    haystack_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == word)
}

pub(super) fn classify_adapter(adapter: &AdapterInfo) -> AdapterKind {
    if adapter.if_type == IF_TYPE_SOFTWARE_LOOPBACK {
        return AdapterKind::Loopback;
    }
    let combined = format!("{} {}", adapter.name, adapter.description).to_ascii_lowercase();
    let is_vpn_type = matches!(adapter.if_type, IF_TYPE_PPP | IF_TYPE_TUNNEL);
    let is_vpn_name = VPN_SUBSTRINGS.iter().any(|tag| combined.contains(tag))
        || VPN_WORDS.iter().any(|word| contains_word(&combined, word));
    if is_vpn_type || is_vpn_name {
        return AdapterKind::Vpn;
    }
    if adapter.hardware {
        return AdapterKind::Isp;
    }
    if adapter.if_type == IF_TYPE_ETHERNET_CSMACD
        && HOST_BRIDGE_SUBSTRINGS.iter().any(|tag| combined.contains(tag))
    {
        return AdapterKind::Isp;
    }
    AdapterKind::OtherVirtual
}

pub(super) fn pick_default_egress(
    adapters: &[AdapterInfo],
    routes: &[RouteRow],
    if_metrics: &HashMap<u32, u32>,
) -> Option<Egress> {
    let mut isp_ids = HashSet::new();
    let mut up_non_loopback = HashSet::new();
    for a in adapters {
        if !a.up {
            continue;
        }
        match classify_adapter(a) {
            AdapterKind::Loopback => {}
            AdapterKind::Isp => {
                isp_ids.insert(a.if_index);
                up_non_loopback.insert(a.if_index);
            }
            AdapterKind::Vpn | AdapterKind::OtherVirtual => {
                up_non_loopback.insert(a.if_index);
            }
        }
    }

    let mut best: Option<(u64, u32)> = None;
    let mut vpn_active = false;
    for r in routes {
        let is_default = r.prefix_len == 0 && r.dst_ip == Ipv4Addr::UNSPECIFIED;
        let is_split_default = r.prefix_len == 1
            && (r.dst_ip == Ipv4Addr::UNSPECIFIED || r.dst_ip == Ipv4Addr::new(128, 0, 0, 0));
        if isp_ids.contains(&r.if_index) {
            if is_default && r.next_hop != Ipv4Addr::UNSPECIFIED {
                let total_metric =
                    r.metric as u64 + if_metrics.get(&r.if_index).copied().unwrap_or(0) as u64;
                if best.is_none_or(|(m, _)| total_metric < m) {
                    best = Some((total_metric, r.if_index));
                }
            }
        } else if (is_default || is_split_default) && up_non_loopback.contains(&r.if_index) {
            vpn_active = true;
        }
    }

    best.map(|(_, if_index)| Egress {
        if_index,
        vpn_active,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Egress {
    pub if_index: u32,
    /// True when some non-ISP adapter also holds a default (or split `/1`) route -
    /// i.e. a tunnel is up and the NRPT path alone cannot work.
    pub vpn_active: bool,
}

/// `ifIndex|gateway|vpn`. Kept for parser compatibility and tests.
#[cfg(test)]
fn parse_egress(line: &str) -> Option<Egress> {
    let mut parts = line.trim().split('|');
    let if_index = parts.next()?.trim().parse::<u32>().ok()?;
    let gateway = parts.next()?.trim();
    let vpn = parts.next()?.trim();

    if gateway.is_empty() || gateway == "-" {
        return None;
    }
    Some(Egress {
        if_index,
        vpn_active: vpn.eq_ignore_ascii_case("true"),
    })
}

/// The default route belonging to the ISP-facing host interface: physical NICs
/// plus external virtual switches / host bridges (Hyper-V `vEthernet`, Windows
/// Network Bridge, NIC Teaming), excluding VPN/tunnel adapters.
///
/// Uses native Win32 `iphlpapi` tables on Windows (no PowerShell spawn).
#[cfg(target_os = "windows")]
pub fn detect() -> Option<Egress> {
    let adapters = win_native::list_adapters()?;
    let routes = win_native::list_routes_v4()?;
    let if_metrics = win_native::list_interface_metrics_v4();
    pick_default_egress(&adapters, &routes, &if_metrics)
}

#[cfg(not(target_os = "windows"))]
pub fn detect() -> Option<Egress> {
    None
}

// Which way the *client* leaves, which is not the question `vpn_active` answers.
//
// `vpn_active` reads the routing table, and the routing table only knows that
// some tunnel holds `0.0.0.0/0`. Windows VPN clients route per application - an
// exclusion list, or an "only these apps" list - and that decision is invisible
// there: the tunnel holds the same default route either way, because the
// filtering happens in WFP, keyed on the executable image. So a machine can show
// a full tunnel while `language_server.exe` talks to Google straight off the ISP
// link.
//
// That combination is the worst state this tool can produce, and it produced it:
// the client sat in the blocked region *and* the DNS layer had stood down for a
// tunnel the client was not using, so nothing lifted the gate and every request
// came back `User location is not supported for the API use` (G29). The routing
// table cannot tell them apart. The client's own sockets can, and that is all
// this does: read where its established connections are sourced from.

/// Where the client's own traffic leaves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientEgress {
    /// Measured: at least one of its connections is sourced from a physical
    /// adapter. A tunnel may well be up - this client is not inside it.
    Physical,
    /// Measured: its connections are sourced from a tunnel adapter.
    Tunnel,
    /// Measured: some of each, which is a state of its own and not a rounding
    /// error.
    ///
    /// Seen live the moment the owner took our service out of his VPN's
    /// exclusions: six sockets still on the physical link, two new ones already
    /// sourced from `10.8.1.2`. For the DNS layer this counts as "outside" — the
    /// rules are needed by the half that is out, exactly as for `Physical`. For
    /// anything that asks "will a provider serving only Russian addresses accept
    /// us", it counts as "inside": the connections that leave through the tunnel
    /// will be refused whatever the others do.
    Mixed,
    /// Measured, and it settles nothing by itself: the client's traffic leaves
    /// through **our own** local proxy, so where it goes after that is a
    /// question about the relay's socket, not the client's.
    ///
    /// This is the ordinary state for a patched client with the proxy route on
    /// (S40/S42), and it used to read as `Unknown` - "Antigravity has not asked
    /// for anything yet" - about a client that was asking constantly. Measured
    /// on the owner's machine: the IDE's language server held ten connections to
    /// `127.0.0.1:53129` and not one to anything on 443.
    ViaLocalProxy,
    /// Nothing to read. The client is not running, or has not opened an outbound
    /// connection yet.
    Unknown,
}

/// Where the two processes that can carry a gate connection leave the machine.
///
/// Both halves in one reading because they come from one query, and because the
/// interesting answer is the *pair*: a client that talks only to our proxy
/// (`ViaLocalProxy`) plus a relay in the tunnel is the state where a provider
/// that serves only Russian clients refuses us, and the user sees a 400 with
/// every switch in the window green.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub client: ClientEgress,
    /// Our own service. `Unknown` when it is not running or holds nothing open.
    pub relay: ClientEgress,
}

/// The language server under both names it ships as: `language_server.exe` in the
/// Desktop app and `language_server_windows_x64.exe` in the IDE. The Electron
/// shell is deliberately not matched - it never carries a gated call, so its
/// sockets would only add noise to the count.
#[allow(dead_code)]
const CLIENT_PROCESS_GLOB: &str = "language_server*";

/// Bound kept for documentation; native Win32 reads complete in milliseconds.
#[allow(dead_code)]
const CLIENT_PROBE_LIMIT: Duration = Duration::from_secs(15);

type TcpEstablishedRow = (Ipv4Addr, Ipv4Addr, u16, u32);

fn tally_established_connections(
    rows: &[TcpEstablishedRow],
    client_pids: &HashSet<u32>,
    relay_pids: &HashSet<u32>,
    isp_ids: &HashSet<u32>,
    ip_to_if: &HashMap<Ipv4Addr, u32>,
    proxy_port: u16,
    proxy_listen: Ipv4Addr,
) -> Reading {
    let mut phys = 0u32;
    let mut tunnel = 0u32;
    let mut ours = 0u32;
    let mut relay_phys = 0u32;
    let mut relay_tunnel = 0u32;

    for &(local_ip, remote_ip, remote_port, pid) in rows {
        let is_client = client_pids.contains(&pid);
        let is_relay = relay_pids.contains(&pid);
        if !is_client && !is_relay {
            continue;
        }
        if is_client && remote_port == proxy_port && remote_ip == proxy_listen {
            ours += 1;
            continue;
        }
        if remote_port != 443 {
            continue;
        }
        if remote_ip.is_loopback() {
            if is_client {
                ours += 1;
            }
            continue;
        }
        let Some(&if_index) = ip_to_if.get(&local_ip) else {
            continue;
        };
        let on_isp = isp_ids.contains(&if_index);
        if is_client {
            if on_isp {
                phys += 1;
            } else {
                tunnel += 1;
            }
        }
        if is_relay {
            if on_isp {
                relay_phys += 1;
            } else {
                relay_tunnel += 1;
            }
        }
    }

    Reading {
        client: classify_client(phys, tunnel, ours),
        relay: classify_client(relay_phys, relay_tunnel, 0),
    }
}

/// Reads where the client's and relay's live port-443 connections leave from.
/// Uses native Win32 `GetIfTable2`, `GetUnicastIpAddressTable`, Toolhelp32, and
/// `GetExtendedTcpTable` on Windows (zero PowerShell spawns).
#[cfg(target_os = "windows")]
pub fn read() -> Reading {
    let unknown = Reading {
        client: ClientEgress::Unknown,
        relay: ClientEgress::Unknown,
    };
    let relay_exe = format!("{}.exe", relay_process_name());
    let client_pids: HashSet<u32> = crate::platform::fast_win::find_pids_matching(|name| {
        name.to_ascii_lowercase().starts_with("language_server")
    })
    .into_iter()
    .collect();
    let relay_pids: HashSet<u32> =
        crate::platform::fast_win::find_pids_by_name(&relay_exe)
            .into_iter()
            .collect();
    if client_pids.is_empty() && relay_pids.is_empty() {
        return unknown;
    }

    let Some(adapters) = win_native::list_adapters() else {
        return unknown;
    };
    let isp_ids: HashSet<u32> = adapters
        .iter()
        .filter(|a| a.up && classify_adapter(a) == AdapterKind::Isp)
        .map(|a| a.if_index)
        .collect();
    let ip_to_if = win_native::list_ipv4_interface_map();
    let rows = crate::platform::portcheck::tcp_established_rows_v4();
    let proxy_listen = crate::proxy::LISTEN_IP
        .parse::<Ipv4Addr>()
        .unwrap_or(Ipv4Addr::LOCALHOST);
    tally_established_connections(
        &rows,
        &client_pids,
        &relay_pids,
        &isp_ids,
        &ip_to_if,
        crate::proxy::port(),
        proxy_listen,
    )
}

#[cfg(not(target_os = "windows"))]
pub fn read() -> Reading {
    Reading {
        client: ClientEgress::Unknown,
        relay: ClientEgress::Unknown,
    }
}

/// `Get-Process` wants the image name without its extension. Taken from the
/// installed path rather than spelled out again, so the two cannot drift.
fn relay_process_name() -> String {
    crate::background::installed_exe()
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            crate::platform::service::RELAY_IMAGE
                .trim_end_matches(".exe")
                .to_string()
        })
}

#[cfg(test)]
fn parse_reading(line: &str) -> Reading {
    let mut fields = line.trim().split('|').map(|f| f.trim().parse::<u32>().ok());
    let counts = (
        fields.next().flatten(),
        fields.next().flatten(),
        fields.next().flatten(),
        fields.next().flatten(),
        fields.next().flatten(),
    );
    let (Some(p), Some(t), Some(l), Some(rp), Some(rt)) = counts else {
        return Reading {
            client: ClientEgress::Unknown,
            relay: ClientEgress::Unknown,
        };
    };
    Reading {
        client: classify_client(p, t, l),
        // No `ViaLocalProxy` for our own service: it *is* the local proxy, and
        // the only question about it is which adapter its sockets sit on.
        relay: classify_client(rp, rt, 0),
    }
}

fn classify_client(phys: u32, tunnel: u32, ours: u32) -> ClientEgress {
    match (phys, tunnel, ours) {
        // Both sides at once — two language servers on different sides of a
        // split tunnel, or a process whose old sockets outlive a rule change.
        // Named rather than rounded to one of them: `vpn_verdict` treats it as
        // "not in the tunnel" (the rules are needed by the half that is out,
        // which is the same reason `Physical` does), while the window must not
        // tell anyone "трафик идёт мимо VPN" about traffic that is half in it.
        (p, t, _) if p > 0 && t > 0 => ClientEgress::Mixed,
        // One socket off the tunnel is enough. That traffic faces the gate
        // whatever the rest of it does, so the rules are needed either way, and
        // reading a split as "in the tunnel" would restore exactly the failure
        // this probe exists to catch.
        (p, _, _) if p > 0 => ClientEgress::Physical,
        (_, t, _) if t > 0 => ClientEgress::Tunnel,
        // Nothing of its own, everything through us: the honest answer is that
        // this process no longer decides, not that it is idle.
        (_, _, l) if l > 0 => ClientEgress::ViaLocalProxy,
        // Running, but nothing outbound yet. Not evidence of anything.
        _ => ClientEgress::Unknown,
    }
}

/// Kept for the one caller that only asks about the client: the stand-down
/// decision, which is about the client and must not start answering a different
/// question because a second one became measurable (D13, P34).
pub fn client_egress() -> ClientEgress {
    read().client
}

/// Whether the DNS layer must stand down for a tunnel (D13).
///
/// The single place that decision is made, because it is made in three: menu 1
/// when it writes the rules, `refresh_pinned_hosts` when a later tunnel makes
/// them wrong, and the relay's warm loop when it chooses between substituting and
/// passing through. Three copies of a two-term condition is three chances for one
/// of them to keep the old meaning.
///
/// It takes evidence to stand down, not the absence of evidence. `Unknown` -
/// which is the ordinary case, since menu 1 normally runs before Antigravity is
/// started - installs the rules: an unnecessary rule costs one hop (G26), a
/// missing one costs every request (G29). Owner's call, revising D13.
///
/// Returns the measurement alongside the verdict so a caller that reports it does
/// not have to repeat the condition or spawn the probe twice. With no tunnel up
/// the probe does not run at all - the answer cannot change the verdict, and the
/// warm loop would be paying for it every four minutes.
///
/// **Since D25 (2.14.0_1) only the relay asks this, and only while its loopback
/// door is down** (`loopback::active` false: the local proxy switched off, a
/// proxy of the user's own, `:443` taken). With the door up the client's gate
/// connections come to us on loopback and a tunnel cannot carry them past us, so
/// there is nothing to stand down for; without it the client dials Google itself,
/// and a client inside a working tunnel must keep reaching genuine Google through
/// it - the RU-only providers refuse the tunnel's foreign exit (N25). The rules
/// are always installed now (`dns::setup_dns_nrpt`): the relay decides what they
/// answer, at runtime.
pub fn vpn_verdict(egress: Option<&Egress>) -> (bool, ClientEgress) {
    if !egress.is_some_and(|e| e.vpn_active) {
        return (false, ClientEgress::Unknown);
    }
    let client = client_egress();
    (client == ClientEgress::Tunnel, client)
}

/// Drops the host routes an earlier build pinned. Deleted per interface rather
/// than by prefix alone, so a route stranded on an adapter the machine no longer
/// uses goes too; netsh cleans up whatever the cmdlet could not.
pub fn remove_legacy_routes() {
    let list = LEGACY_PINNED_PREFIXES
        .iter()
        .map(|p| format!("'{}'", p))
        .collect::<Vec<_>>()
        .join(",");
    let cmd = format!(
        "foreach ($d in @({})) {{ \
           $fam=$(if ($d -like '*:*') {{'ipv6'}} else {{'ipv4'}}); \
           foreach ($s in @('ActiveStore','PersistentStore')) {{ \
             $st=$(if ($s -eq 'ActiveStore') {{'active'}} else {{'persistent'}}); \
             foreach ($r in @(Get-NetRoute -DestinationPrefix $d -PolicyStore $s \
                 -ErrorAction SilentlyContinue)) {{ \
               Remove-NetRoute -DestinationPrefix $d -InterfaceIndex $r.ifIndex \
                 -PolicyStore $s -Confirm:$false -ErrorAction SilentlyContinue; \
               if (@(Get-NetRoute -DestinationPrefix $d -PolicyStore $s -ErrorAction SilentlyContinue | \
                   Where-Object {{$_.ifIndex -eq $r.ifIndex}}).Count -gt 0) {{ \
                 netsh interface $fam delete route prefix=$d interface=$($r.ifIndex) store=$st | Out-Null }} }} }} }}",
        list
    );
    powershell(&cmd);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns_client;
    use std::net::Ipv4Addr;

    #[test]
    fn egress_line_is_parsed() {
        let eg = parse_egress("17|192.168.0.1|True").expect("parses");
        assert_eq!(eg.if_index, 17);
        assert!(eg.vpn_active);

        let plain = parse_egress(" 12|10.0.0.1|False ").expect("parses");
        assert!(!plain.vpn_active);
    }

    /// The counts a split-tunnelled machine produces, and what each has to mean.
    /// `(0,0)` is the one that decides the default for most users: the client is
    /// running but has not dialled out yet, and reading that as "in the tunnel"
    /// would stand the layer down on no evidence at all.
    #[test]
    fn client_socket_counts_are_read_as_evidence() {
        let client = |line| parse_reading(line).client;
        assert_eq!(client("2|0|0|0|0"), ClientEgress::Physical);
        assert_eq!(client("0|3|0|0|0"), ClientEgress::Tunnel);
        assert_eq!(client("0|0|0|0|0"), ClientEgress::Unknown);
        // Half in, half out: its own answer, and still not a stand-down (below).
        assert_eq!(client("1|4|0|0|0"), ClientEgress::Mixed);
        // The state a patched client with the proxy route on is normally in:
        // every connection it holds is to our own listener. Measured on the
        // owner's machine, where this used to read as `Unknown` and the window
        // said «Antigravity ещё ничего не запрашивал» about a client that was
        // being refused by the gate at that very moment.
        assert_eq!(client("0|0|10|0|0"), ClientEgress::ViaLocalProxy);
        // Its own traffic still outranks that: those sockets do face the gate.
        assert_eq!(client("1|0|10|0|0"), ClientEgress::Physical);
        assert_eq!(client("0|1|10|0|0"), ClientEgress::Tunnel);
        assert_eq!(client("1|1|10|0|0"), ClientEgress::Mixed);
        // Nothing running at all.
        assert_eq!(client("none"), ClientEgress::Unknown);
        assert_eq!(client(""), ClientEgress::Unknown);
        assert_eq!(client("2|x|0|0|0"), ClientEgress::Unknown);
        assert_eq!(client("2|0|0"), ClientEgress::Unknown);
    }

    /// The half the client can no longer answer (G46): with everything of its
    /// own going to `127.0.0.1`, the socket that faces the gate is ours, and
    /// which adapter *it* sits on is what a provider serving only Russian
    /// clients will judge us by.
    #[test]
    fn the_relays_own_egress_is_read_beside_the_clients() {
        let relay = |line| parse_reading(line).relay;
        assert_eq!(relay("0|0|10|3|0"), ClientEgress::Physical);
        assert_eq!(relay("0|0|10|0|3"), ClientEgress::Tunnel);
        assert_eq!(relay("0|0|10|0|0"), ClientEgress::Unknown);
        // A relay holding both: the connections that do leave through the
        // tunnel will be refused by a provider that serves Russian addresses
        // only, so this is not "outside" — measured live when the owner took
        // `OpenAntigravityRelay.exe` out of his VPN's exclusions.
        assert_eq!(relay("0|0|10|1|4"), ClientEgress::Mixed);
        // The pair the owner's machine was in when the gate refused him: the
        // client talks only to us, and we were the ones inside the tunnel.
        let bad = parse_reading("0|0|10|0|4");
        assert_eq!(bad.client, ClientEgress::ViaLocalProxy);
        assert_eq!(bad.relay, ClientEgress::Tunnel);
    }

    /// The regression G29 is: a tunnel holding a default route was enough to
    /// stand the whole DNS layer down, so a client excluded from that tunnel sat
    /// in the blocked region with no assistance. Standing down now needs the
    /// client to be measured *inside* the tunnel — and deliberately still only
    /// the **client**, never the relay's own reading (P34).
    /// `Mixed` must not stand the layer down: the half that is outside the
    /// tunnel is the half the rules exist for (S37, G29).
    #[test]
    fn a_split_client_still_gets_the_rules() {
        assert_eq!(
            parse_reading("1|4|0|0|0").client,
            ClientEgress::Mixed,
            "the shape this test is about"
        );
        // `vpn_verdict`'s bool is `client == Tunnel`, and nothing else - and since
        // D25 only the relay asks it, and only with its loopback door down.
        for (line, in_tunnel) in [
            ("0|4|0|0|0", true),
            ("1|4|0|0|0", false),
            ("4|0|0|0|0", false),
            ("0|0|4|0|0", false),
            ("0|0|0|0|0", false),
        ] {
            assert_eq!(
                parse_reading(line).client == ClientEgress::Tunnel,
                in_tunnel,
                "{line}"
            );
        }
    }

    #[test]
    fn standing_down_needs_the_client_to_be_in_the_tunnel() {
        let no_vpn = Egress {
            if_index: 29,
            vpn_active: false,
        };
        // No tunnel: nothing to stand down for, and the probe never runs.
        assert_eq!(vpn_verdict(Some(&no_vpn)), (false, ClientEgress::Unknown));
        assert_eq!(vpn_verdict(None), (false, ClientEgress::Unknown));
    }

#[cfg(test)]
    #[test]
    fn egress_line_rejects_garbage() {
        assert!(parse_egress("none").is_none());
        assert!(parse_egress("").is_none());
        assert!(parse_egress("17|-|False").is_none());
        assert!(parse_egress("17|192.168.0.1").is_none());
    }

    #[test]
    fn classify_adapter_supports_host_bridges_and_rejects_vpn_false_positives() {
        let mk = |if_index, if_type, hardware, name: &str, desc: &str| AdapterInfo {
            if_index,
            if_type,
            hardware,
            up: true,
            name: name.into(),
            description: desc.into(),
        };
        assert_eq!(
            classify_adapter(&mk(1, 24, false, "Loopback", "Software Loopback")),
            AdapterKind::Loopback
        );
        assert_eq!(
            classify_adapter(&mk(2, 6, true, "Ethernet", "Intel I225-V")),
            AdapterKind::Isp
        );
        assert_eq!(
            classify_adapter(&mk(
                3,
                6,
                false,
                "vEthernet (External)",
                "Hyper-V Virtual Ethernet Adapter"
            )),
            AdapterKind::Isp
        );
        assert_eq!(
            classify_adapter(&mk(
                4,
                6,
                false,
                "Network Bridge",
                "MAC Bridge Miniport"
            )),
            AdapterKind::Isp
        );
        assert_eq!(
            classify_adapter(&mk(
                5,
                6,
                false,
                "vEthernet (External) VPN",
                "Hyper-V Virtual Ethernet Adapter"
            )),
            AdapterKind::Vpn
        );
        assert_eq!(
            classify_adapter(&mk(6, 53, false, "Proton0", "ProtonVPN WireGuard Tunnel")),
            AdapterKind::Vpn
        );
        assert_eq!(
            classify_adapter(&mk(7, 53, false, "Unhappy", "Unhappy virtual adapter")),
            AdapterKind::OtherVirtual
        );
    }

    #[test]
    fn pick_default_egress_handles_bridge_split_tunnel_and_down_adapters() {
        let adapters = vec![
            AdapterInfo {
                if_index: 10,
                if_type: 6,
                hardware: false,
                up: true,
                name: "vEthernet (External)".into(),
                description: "Hyper-V Virtual Ethernet Adapter".into(),
            },
            AdapterInfo {
                if_index: 20,
                if_type: 53,
                hardware: false,
                up: true,
                name: "AmneziaWG".into(),
                description: "WireGuard Tunnel".into(),
            },
            AdapterInfo {
                if_index: 30,
                if_type: 53,
                hardware: false,
                up: false,
                name: "StaleVPN".into(),
                description: "OpenVPN".into(),
            },
        ];
        let mut metrics = HashMap::new();
        metrics.insert(10, 25);

        let no_vpn_routes = vec![
            RouteRow {
                if_index: 10,
                dst_ip: Ipv4Addr::UNSPECIFIED,
                prefix_len: 0,
                next_hop: Ipv4Addr::new(192, 168, 1, 1),
                metric: 10,
            },
            // Down adapter must not trigger vpn_active.
            RouteRow {
                if_index: 30,
                dst_ip: Ipv4Addr::UNSPECIFIED,
                prefix_len: 0,
                next_hop: Ipv4Addr::UNSPECIFIED,
                metric: 1,
            },
        ];
        assert_eq!(
            pick_default_egress(&adapters, &no_vpn_routes, &metrics),
            Some(Egress {
                if_index: 10,
                vpn_active: false
            })
        );

        let split_routes = vec![
            no_vpn_routes[0],
            RouteRow {
                if_index: 20,
                dst_ip: Ipv4Addr::new(128, 0, 0, 0),
                prefix_len: 1,
                next_hop: Ipv4Addr::UNSPECIFIED,
                metric: 5,
            },
        ];
        assert_eq!(
            pick_default_egress(&adapters, &split_routes, &metrics),
            Some(Egress {
                if_index: 10,
                vpn_active: true
            })
        );
    }

    #[test]
    fn tally_established_connections_separates_proxy_loopback_isp_and_tunnel() {
        let mut clients = HashSet::new();
        clients.insert(100);
        let mut relays = HashSet::new();
        relays.insert(200);
        let mut isp = HashSet::new();
        isp.insert(10);
        let mut ip_to_if = HashMap::new();
        ip_to_if.insert(Ipv4Addr::new(192, 168, 1, 5), 10);
        ip_to_if.insert(Ipv4Addr::new(10, 8, 0, 2), 20);

        let rows = vec![
            (Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST, 53129, 100),
            (Ipv4Addr::LOCALHOST, Ipv4Addr::new(127, 65, 71, 1), 443, 100),
            (Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(8, 8, 8, 8), 443, 200),
            (Ipv4Addr::new(10, 8, 0, 2), Ipv4Addr::new(1, 1, 1, 1), 443, 200),
        ];
        let reading = tally_established_connections(
            &rows,
            &clients,
            &relays,
            &isp,
            &ip_to_if,
            53129,
            Ipv4Addr::LOCALHOST,
        );
        assert_eq!(reading.client, ClientEgress::ViaLocalProxy);
        assert_eq!(reading.relay, ClientEgress::Mixed);
    }

    /// The one thing unit tests cannot cover: that the socket really leaves
    /// through the interface we named. Needs a live network, and only says
    /// something with a VPN up - that is when the two answers must differ.
    #[test]
    #[ignore = "needs a live network; run with --ignored"]
    fn resolves_past_the_tunnel() {
        let eg = detect().expect("physical egress");
        let server: Ipv4Addr = crate::resolvers::PROVIDERS[0].v4[0].parse().unwrap();
        let host = "cloudcode-pa.googleapis.com";
        let isp = dns_client::resolve_a_via(host, server, eg.if_index);
        let tunnelled = dns_client::resolve_a_via(host, server, 0);
        println!("egress if{} (vpn: {})", eg.if_index, eg.vpn_active);
        println!("  via ISP:     {:?}", isp);
        println!("  via default: {:?}", tunnelled);
        assert!(
            isp.as_ref().is_ok_and(|a| !a.is_empty()),
            "no answer over the ISP link"
        );
        if eg.vpn_active {
            assert_ne!(
                isp.unwrap(),
                tunnelled.unwrap(),
                "the tunnel was not bypassed"
            );
        }
    }

    /// What the machine says right now. The only test that can tell a working
    /// probe from one that always answers `Unknown`, because the whole question
    /// is about live sockets.
    ///
    /// Reads, never asserts a particular answer: all three are legitimate
    /// depending on what is running. Run it with Antigravity open, and with the
    /// client in and out of the VPN's exclusion list - the printed verdict must
    /// follow.
    ///
    ///     cargo test reads_where_the_client_actually_leaves -- --ignored --nocapture
    #[test]
    #[ignore = "reads live processes and sockets; run with --ignored"]
    fn reads_where_the_client_actually_leaves() {
        let eg = detect();
        let reading = read();
        let (stand_down, _) = vpn_verdict(eg.as_ref());
        #[cfg(target_os = "windows")]
        {
            if let Some(adapters) = win_native::list_adapters() {
                println!("adapters ({}):", adapters.len());
                for a in adapters
                    .iter()
                    .filter(|a| a.up && a.if_type != IF_TYPE_SOFTWARE_LOOPBACK)
                {
                    println!(
                        "  if{} type={} hw={} kind={:?} name={:?} desc={:?}",
                        a.if_index,
                        a.if_type,
                        a.hardware,
                        classify_adapter(a),
                        a.name,
                        a.description
                    );
                }
            }
            if let Some(routes) = win_native::list_routes_v4() {
                for r in routes.iter().filter(|r| r.prefix_len <= 1) {
                    println!(
                        "  route if{} {}/{} via {} metric={}",
                        r.if_index, r.dst_ip, r.prefix_len, r.next_hop, r.metric
                    );
                }
            }
            let metrics = win_native::list_interface_metrics_v4();
            for idx in [1u32, 2, 9, 34] {
                if let Some(m) = metrics.get(&idx) {
                    println!("  metric if{idx}={m}");
                }
            }
            let ip_map = win_native::list_ipv4_interface_map();
            println!("ip_map ({}): {:?}", ip_map.len(), ip_map);
        }
        println!(
            "egress:     {:?}\nvpn_active: {}\nclient:     {:?}\nслужба:     {:?}\nstand down: {}  (правила DNS {})",
            eg,
            eg.as_ref().is_some_and(|e| e.vpn_active),
            reading.client,
            reading.relay,
            stand_down,
            if stand_down {
                "НЕ ставятся"
            } else {
                "ставятся"
            }
        );
    }

    /// Forcing the interface must work for a destination nothing holds a route
    /// for - that is what makes the host-route pinning unnecessary.
    #[test]
    #[ignore = "needs a live network; run with --ignored"]
    fn unicast_if_needs_no_host_route() {
        let eg = detect().expect("physical egress");
        let unrouted: Ipv4Addr = "1.1.1.1".parse().unwrap();
        let answer = dns_client::resolve_a_via("github.com", unrouted, eg.if_index);
        println!("via if{} to 1.1.1.1: {:?}", eg.if_index, answer);
        assert!(
            answer.as_ref().is_ok_and(|a| !a.is_empty()),
            "IP_UNICAST_IF needs a host route after all"
        );
    }
}
