//! The gate hosts, answered with a loopback address and carried from there.
//!
//! Until 2.14.0_1 the only way the route table ever saw a gate connection was
//! the private proxy variable (`OAG_GATEWAY`, S42) - and an environment
//! variable reaches a process only when it starts. A user who switched the
//! bypass on while Antigravity was open (the ordinary order: patch, launch,
//! then the 400, then this window) had a language server that never asked our
//! proxy for anything, so none of the adaptive part touched their traffic: it
//! dialled Google itself, from wherever the routing table sent it, and the
//! window described a proxy nobody used (G50).
//!
//! DNS reaches a running process on its very next lookup. So while this is up,
//! the relay answers each gate host with an address of its own here, and a
//! connection to it is carried by exactly the route table a `CONNECT` through
//! the proxy variable is: the client's connection never leaves the machine,
//! which also means no VPN can catch it (N25 from the client's side).
//!
//! No TLS is terminated (I27). Each host gets its own loopback address, so the
//! host is known from the address the client dialled and not one byte of its
//! handshake has to be read: the listener hands the socket to the local proxy
//! as a `CONNECT` and splices. The client's TLS goes to Google untouched, and its
//! certificate check is against Google's own certificate.
//!
//! If the listeners cannot be bound - something else holds one of the
//! addresses - the relay simply keeps answering with the substituted addresses
//! it always did.

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Both gate hosts are answered with `127.0.0.1`, the one loopback address WSL
/// shares with Windows in `networkingMode=mirrored`. The old `127.65.71.x`
/// addresses were invisible to a Language Server running inside WSL, so its
/// `loadCodeAssist` dial got `connection refused` while the Windows side worked.
/// A single listener serves both hosts: the client's TLS ClientHello carries the
/// real SNI end-to-end (the door never terminates TLS), so the upstream proxy
/// reaches the correct Google endpoint regardless of which name we CONNECT with.
pub const HOSTS: [(&str, Ipv4Addr); 3] = [
    ("cloudcode-pa.googleapis.com", Ipv4Addr::LOCALHOST),
    ("daily-cloudcode-pa.googleapis.com", Ipv4Addr::LOCALHOST),
    // AICode config at sign-in/voice, gated with 403 from a blocked region.
    ("aicode.googleapis.com", Ipv4Addr::LOCALHOST),
];

const PORT: u16 = 443;

/// How long to wait before retrying the bind while another live process owns
/// the door. Short enough that a client still holding a cached answer (see
/// `ANSWER_TTL`) does not hit `connection refused` across a relay restart:
/// the moment the old owner dies, `door_fresh()` goes false and the next try
/// takes the port.
const DOOR_TAKEOVER_POLL: Duration = Duration::from_millis(200);

/// How long a client's loopback answer may live in its cache. Short, because it
/// is also how long a client keeps dialling a dead listener if the relay stops:
/// after that Windows asks the rule's next nameserver and gets the substituted
/// address the old way.
pub const ANSWER_TTL: u32 = 30;

static BOUND: AtomicBool = AtomicBool::new(false);

/// Connections accepted here that have not had their `200` yet. A cap, not a
/// tuning knob: any loop that runs back through this door - a proxy or VPN
/// client resolving a gate host through the system resolver and dialling what
/// it got - shows up as this number climbing without bound, and the cap is what
/// breaks it. Ordinary use is a handful; the CLI opens about ten at once.
static OPENING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const MAX_OPENING: usize = 64;

/// The address a client should be given for `host`, when the listeners are up
/// and the local proxy is wanted. `None` means "answer the old way".
pub fn answer_for(host: &str) -> Option<Ipv4Addr> {
    if !active() {
        return None;
    }
    let host = host.trim_end_matches('.');
    HOSTS
        .iter()
        .find(|(h, _)| h.eq_ignore_ascii_case(host))
        .map(|(_, ip)| *ip)
}

/// Whether gate connections are being taken here right now.
///
/// Tied to the «Локальный прокси» switch: a user who turned the local proxy off
/// asked for Antigravity not to go through it, and this is the same proxy by a
/// different door.
pub fn active() -> bool {
    // v1.5.9 rule, restored: the door is active only while THIS relay holds the
    // listeners (BOUND). v1.6.0 added `|| door_fresh()` so a separate watchdog
    // could own it, but a fresh claim is not proof a listener answers — DNS then
    // handed out 127.65.71.x for a dead door and the client got `connection
    // refused` on sign-in. The watchdog still takes the bind across a restart;
    // it is just no longer trusted as proof the door is open.
    BOUND.load(Ordering::Relaxed)
        && crate::proxy::bound()
        && crate::settings::local_proxy_wanted()
}

/// Where the process holding the door publishes its liveness. The watchdog
/// task is a separate process that outlives the relay; the relay has to know
/// the door stayed open when the listeners belong to that process.
const DOOR_FILE: &str = "door.json";
/// A record older than this is not a live door.
const DOOR_FRESH: u64 = 15;

fn door_path() -> PathBuf {
    crate::portable::system_data_dir().join(DOOR_FILE)
}

/// Publishes this process as the door's owner.
fn note_door() {
    let path = door_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let body = format!(
        "{{\"pid\":{},\"at\":{}}}",
        std::process::id(),
        crate::gate::now_unix()
    );
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, body).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Whether the process named in a door claim is still alive. A claim outlives
/// its writer, so freshness alone is not enough: the watchdog may have died
/// while its `door.json` was still inside the freshness window, leaving DNS
/// handing out an address nothing listens on (`connection refused`). Checking
/// the PID makes a dead owner's claim invalid immediately, on every platform.
fn owner_alive(pid: u64) -> bool {
    if pid == 0 || pid > u32::MAX as u64 {
        return false;
    }
    let pid = pid as u32;
    #[cfg(target_os = "windows")]
    {
        crate::platform::fast_win::pid_alive(pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
}

/// Whether some process has a live, fresh claim on the door.
pub fn door_fresh() -> bool {
    let raw = fs::read_to_string(door_path()).unwrap_or_default();
    door_claim_is_live(&raw, crate::gate::now_unix(), DOOR_FRESH, owner_alive)
}

/// Pure check: a claim counts only while fresh AND its owner is alive.
/// `alive` is passed in as a function so the decision can be tested without a
/// real process or filesystem (Q.E.D.: reproduction test before the fix).
fn door_claim_is_live(
    json: &str,
    now: u64,
    window: u64,
    alive: impl Fn(u64) -> bool,
) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return false;
    };
    let (Some(pid), Some(at)) = (
        value.get("pid").and_then(|v| v.as_u64()),
        value.get("at").and_then(|v| v.as_u64()),
    ) else {
        return false;
    };
    pid != 0 && now >= at && now - at < window && alive(pid)
}

/// Binds every listener, then serves them until the process ends. While they
/// cannot be bound it says why (`gate::set_blocker`, the window turns it into
/// what to do - P53) and tries again every `proxy::REBIND_EVERY`, so the door
/// opens by itself once the user has closed the program on `:443` or added the
/// antivirus exception. Returns only if the listeners stop.
pub fn run() -> Result<(), String> {
    let mut said: Option<crate::gate::Blocker> = None;
    let listeners = loop {
        match bind_all() {
            Ok(listeners) => {
                if said.is_some() {
                    crate::dns_forwarder::log_proxy("локальные адреса гейт-хостов заняты");
                    crate::gate::set_blocker("door", None);
                }
                break listeners;
            }
            Err(blocker) => {
                // Another process owns the door - the watchdog task, or the
                // previous relay that has not let go of the port yet. That is
                // not a blocker, so no false "occupied" card. But it is not
                // "done" either: the caller sleeps 5 s between runs, and if
                // the owner dies in that window nothing listens on :443 while
                // clients still hold the DNS answer we handed them. Wait
                // briefly and retry instead - the instant the owner is gone,
                // `door_fresh()` goes false and this bind succeeds. This is
                // the gap that produced `connection refused` on v1.6.1/1.6.2
                // right after a `start: 127.0.0.53:53` line in the log.
                if door_fresh() {
                    if said.take().is_some() {
                        crate::dns_forwarder::log_proxy("локальные адреса гейт-хостов заняты");
                        crate::gate::set_blocker("door", None);
                    }
                    // Diagnostic (throttled to once per 10 s): showing that we
                    // yielded to a live owner and who it is pinpoints a takeover
                    // race against the client's refused timestamp.
                    {
                        static LAST_YIELD: std::sync::atomic::AtomicU64 =
                            std::sync::atomic::AtomicU64::new(0);
                        let now = crate::gate::now_unix();
                        let last = LAST_YIELD.load(Ordering::Relaxed);
                        if now.saturating_sub(last) >= 10 {
                            LAST_YIELD.store(now, Ordering::Relaxed);
                            let owner = fs::read_to_string(door_path()).unwrap_or_default();
                            crate::dns_forwarder::log_proxy(&format!(
                                "ДВЕРЬ: уступаю bind живой записи pid={} (я={}), claim={owner}",
                                std::process::id(),
                                std::process::id()
                            ));
                        }
                    }
                    thread::sleep(DOOR_TAKEOVER_POLL);
                    continue;
                }
                if said.as_ref() != Some(&blocker) {
                    crate::dns_forwarder::log_proxy(&format!(
                        "локальные адреса гейт-хостов не заняты: не занять {}: {} ({}{})",
                        blocker.addr,
                        blocker.error,
                        blocker.cause,
                        if blocker.by.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", blocker.by)
                        }
                    ));
                    said = Some(blocker.clone());
                }
                // Every try, so the record never goes stale under the card.
                crate::gate::set_blocker("door", Some(blocker));
                thread::sleep(crate::proxy::REBIND_EVERY);
            }
        }
    };
    BOUND.store(true, Ordering::Relaxed);
    note_door();
    // Refresh the claim while this process serves, so the relay can keep
    // answering gate hosts with these addresses.
    {
        let every = Duration::from_secs(DOOR_FRESH / 3);
        thread::spawn(move || loop {
            thread::sleep(every);
            // Stop the moment the listeners go down. A claim kept warm after
            // the door closed is worse than none: DNS keeps handing clients an
            // address nothing listens on (`connection refused`) for as long as
            // this thread runs, which with the old unbounded loop was forever.
            if !BOUND.load(Ordering::Relaxed) {
                break;
            }
            note_door();
        });
    }
    // Diagnostic: a refused connect means the client dialled while no listener
    // was bound. Stamp every bind/unbind so the window in the relay log can be
    // matched against the client's error timestamp.
    crate::dns_forwarder::log_proxy(&format!(
        "ДВЕРЬ: слушатели подняты pid={} at={}",
        std::process::id(),
        crate::gate::now_unix()
    ));
    let mut handles = Vec::new();
    for (host, listener) in listeners {
        handles.push(thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    crate::dns_forwarder::log_proxy("ДВЕРЬ: accept завершился ошибкой");
                    continue;
                };
                let peer = stream
                    .peer_addr()
                    .map(|a| a.to_string())
                    .unwrap_or_else(|_| "?".into());
                crate::dns_forwarder::log_proxy(&format!(
                    "ДВЕРЬ: accept {host} от {peer} pid={}",
                    std::process::id()
                ));
                thread::spawn(move || hop(stream, host));
            }
        }));
    }
    for h in handles {
        h.join().ok();
    }
    BOUND.store(false, Ordering::Relaxed);
    crate::dns_forwarder::log_proxy(&format!(
        "ДВЕРЬ: слушатели ОСТАНОВИЛИСЬ pid={} at={}",
        std::process::id(),
        crate::gate::now_unix()
    ));
    Err("слушатели остановились".to_string())
}

/// One listener on the shared loopback address serves both gate hosts. They
/// now share `127.0.0.1`, so binding each entry of HOSTS would try the same
/// address twice; bind the distinct addresses only.
#[allow(clippy::result_large_err)]
fn bind_all() -> Result<Vec<(&'static str, TcpListener)>, crate::gate::Blocker> {
    let mut listeners = Vec::new();
    let mut bound: Vec<Ipv4Addr> = Vec::new();
    for (host, ip) in HOSTS {
        if bound.contains(&ip) {
            continue;
        }
        bound.push(ip);
        listeners.push((host, bind(ip)?));
    }
    Ok(listeners)
}

/// A few tries, because a port held for a moment at logon frees itself.
#[allow(clippy::result_large_err)]
fn bind(ip: Ipv4Addr) -> Result<TcpListener, crate::gate::Blocker> {
    let addr = SocketAddr::from((ip, PORT));
    let mut last = None;
    for attempt in 0..3 {
        match TcpListener::bind(addr) {
            Ok(l) => return Ok(l),
            Err(e) => {
                last = Some(e);
                if attempt < 2 {
                    thread::sleep(Duration::from_secs(2));
                }
            }
        }
    }
    let err = last.expect("three attempts were made");
    crate::dns_forwarder::log_proxy(&format!(
        "ДВЕРЬ: BIND НЕ УДАЛСЯ {addr} pid={}: {err}",
        std::process::id()
    ));
    Err(crate::portcheck::diagnose(addr, &err).blocker("door", addr, &err))
}

/// Longest the local proxy may take to pick a route and say `200`. Its routes
/// fail inside budgets of their own (4 s direct, 8 s relay), and walking all of
/// them in the worst case is what this has to cover.
const ROUTE_BUDGET: Duration = Duration::from_secs(30);

/// How long a door keeps trying to reach the proxy while the relay restarts.
/// Bounded: a relay that is never coming back must not hold clients forever.
const HOP_RETRY_FOR: Duration = Duration::from_secs(30);

/// Carries one client connection: asks the local proxy for a tunnel to `host`,
/// then moves bytes. The client's first bytes - its TLS ClientHello - wait in
/// the socket buffer meanwhile and go through with everything else.
fn hop(client: TcpStream, host: &'static str) {
    if OPENING.fetch_add(1, Ordering::SeqCst) >= MAX_OPENING {
        OPENING.fetch_sub(1, Ordering::SeqCst);
        crate::dns_forwarder::log_proxy(&format!(
            "ДВЕРЬ: ОТКАЗ {host} — лимит открытых соединений"
        ));
        return;
    }
    // The door can be held by the watchdog across a relay restart. Keeping
    // the accepted client here while the proxy comes back is what makes the
    // restart invisible: its TLS ClientHello waits in the socket buffer and
    // goes out on the first tunnel rather than getting an RST.
    let started = Instant::now();
    let deadline = started + HOP_RETRY_FOR;
    let mut up;
    loop {
        up = open_hop(host);
        if up.is_some() || Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }
    OPENING.fetch_sub(1, Ordering::SeqCst);
    match up {
        Some(up) => {
            crate::dns_forwarder::log_proxy(&format!(
                "ДВЕРЬ: туннель {host} УСПЕШНО за {} мс",
                started.elapsed().as_millis()
            ));
            crate::proxy::splice(client, up);
        }
        None => crate::dns_forwarder::log_proxy(&format!(
            "ДВЕРЬ: туннель {host} НЕ ОТКРЫЛСЯ за {} мс — клиент закрыт",
            started.elapsed().as_millis()
        )),
    }
}

/// Asks the local proxy for a tunnel to `host`; `None` when it refused.
fn open_hop(host: &'static str) -> Option<TcpStream> {
    let mut up =
        TcpStream::connect_timeout(&crate::proxy::listen_addr(), Duration::from_secs(3)).ok()?;
    up.set_read_timeout(Some(ROUTE_BUDGET)).ok();
    up.write_all(
        format!("CONNECT {host}:{PORT} HTTP/1.1\r\nHost: {host}:{PORT}\r\n\r\n").as_bytes(),
    )
    .ok()?;
    let mut head = Vec::with_capacity(64);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 4096 {
            return None;
        }
        match up.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return None,
        }
    }
    // Every route refused: closing the client's connection is the answer. It
    // retries, and its next connection is offered to the table again.
    status_is_200(&head).then_some(up)
}

fn status_is_200(head: &[u8]) -> bool {
    let line = head.split(|b| *b == b'\n').next().unwrap_or_default();
    let text = String::from_utf8_lossy(line);
    text.split_whitespace().nth(1) == Some("200")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh claim alone is not enough to call the door open: the process
    /// that wrote it may have died, leaving the record fresh for up to 15 s
    /// while nothing listens on :443. That window is exactly when the client
    /// gets `connection refused` on the address DNS just handed it (G: v1.6.0
    /// door race). The liveness check must reject a claim whose owner is gone.
    #[test]
    fn a_fresh_claim_without_a_live_owner_does_not_count_as_open() {
        let fresh = r#"{"pid":4242,"at":1000}"#;
        assert!(
            door_claim_is_live(fresh, 1005, 15, |_| true),
            "the record is fresh and its owner is alive"
        );
        // The owner is gone; freshness must not be read as an open door.
        assert!(
            !door_claim_is_live(fresh, 1005, 15, |_| false),
            "a dead owner must close the door even while the record is fresh"
        );
        // A live owner with a fresh record is the real cross-process case.
        assert!(door_claim_is_live(fresh, 1005, 15, |_| true));
        // A stale claim is closed whatever the owner's state.
        assert!(!door_claim_is_live(fresh, 1020, 15, |_| true));
        // A timestamp from the future (clock corrected backwards) is not a
        // live door either - it must not make the claim immune to expiry.
        assert!(!door_claim_is_live(fresh, 999, 15, |_| true));
        // The live check must be called with the pid from the record.
        assert!(!door_claim_is_live(fresh, 1005, 15, |pid| pid != 4242));
    }

    /// The watchdog owns the door across a relay restart; the relay has to
    /// trust a fresh claim and distrust a stale or broken one.
    #[test]
    fn a_fresh_door_claim_from_another_process_counts_as_open() {
        let fresh = r#"{"pid":4242,"at":1000}"#;
        assert!(door_claim_is_live(fresh, 1005, 15, |_| true));
        // The claim is about another process, not this one - that is the point.
        assert_ne!(std::process::id(), 4242);
        assert!(!door_claim_is_live(fresh, 1020, 15, |_| true), "15 s is the window");
        assert!(!door_claim_is_live("{}", 1005, 15, |_| true));
        assert!(!door_claim_is_live("not json", 1005, 15, |_| true));
        assert!(!door_claim_is_live("{\"pid\":0,\"at\":1005}", 1005, 15, |_| true));
        assert!(!door_claim_is_live("{\"pid\":42,\"at\":2000}", 1005, 15, |_| true));
    }

    /// The takeover poll must be far shorter than a cached DNS answer lives.
    /// Otherwise a client keeps dialing 127.65.71.x while the relay sleeps
    /// between bind attempts after its owner died — the `connection refused`
    /// window seen live right after a relay restart on v1.6.2.
    #[test]
    fn takeover_is_faster_than_a_cached_answer_expires() {
        assert!(
            DOOR_TAKEOVER_POLL < Duration::from_secs(ANSWER_TTL as u64),
            "the door must be retaken before a client's cached answer expires"
        );
        assert!(
            DOOR_TAKEOVER_POLL < crate::proxy::REBIND_EVERY,
            "a live owner must not be left waiting on the slow blocker clock"
        );
    }

    /// Simulates 20 sequential relay/watchdog restarts with PID handoffs,
    /// abrupt owner deaths, stale claims, and corrupt mid-write snapshots.
    /// Zero sleep calls: clock ticks and liveness are deterministic.
    #[test]
    fn twenty_restart_door_handoffs_keep_ownership_clean() {
        let mut now: u64 = 10_000;
        for cycle in 0u64..20 {
            let old_pid = 1000 + cycle * 2;
            let new_pid = old_pid + 1;
            let claim_old = format!("{{\"pid\":{old_pid},\"at\":{now}}}");

            // While the outgoing owner is alive and inside DOOR_FRESH, the
            // incoming process yields instead of fighting for the bind.
            assert!(
                door_claim_is_live(&claim_old, now + 3, DOOR_FRESH, |p| p == old_pid),
                "cycle {cycle}: live old owner should hold the door"
            );

            // Halfway through the restarts, simulate abrupt death (dead PID);
            // the other half simulates a clock expiry or truncated JSON file.
            match cycle % 3 {
                0 => assert!(
                    !door_claim_is_live(&claim_old, now + 3, DOOR_FRESH, |_| false),
                    "cycle {cycle}: dead old owner must yield immediately"
                ),
                1 => assert!(
                    !door_claim_is_live(&claim_old, now + DOOR_FRESH, DOOR_FRESH, |p| p == old_pid),
                    "cycle {cycle}: expired claim must yield"
                ),
                _ => assert!(
                    !door_claim_is_live("{\"pid\":", now + 1, DOOR_FRESH, |_| true),
                    "cycle {cycle}: truncated door.json must not block takeover"
                ),
            }

            // New owner writes its fresh claim and takes ownership cleanly.
            now += 5;
            let claim_new = format!("{{\"pid\":{new_pid},\"at\":{now}}}");
            assert!(
                door_claim_is_live(&claim_new, now, DOOR_FRESH, |p| p == new_pid),
                "cycle {cycle}: new owner claim must be live immediately"
            );
            assert!(
                !door_claim_is_live(&claim_new, now, DOOR_FRESH, |p| p == old_pid),
                "cycle {cycle}: stale old PID must not validate new owner's claim"
            );
            now += 5;
        }
    }

    #[test]
    fn both_gate_hosts_use_the_shared_loopback_address() {
        for (host, ip) in HOSTS {
            assert!(ip.is_loopback(), "{host}");
            assert!(
                crate::proxy::is_gate_host(host),
                "{host} is not a gate host"
            );
            // WSL mirrored mode shares only 127.0.0.1, so that is the address
            // both gate hosts must be answered with.
            assert_eq!(ip, Ipv4Addr::LOCALHOST);
            assert_ne!(ip, Ipv4Addr::new(127, 0, 0, 53), "the relay's own");
        }
        assert_eq!(HOSTS[0].1, HOSTS[1].1);
    }

    /// bind_all must bind the shared address once, not try it twice.
    #[test]
    fn gate_hosts_share_one_bind_address() {
        let mut distinct = std::collections::HashSet::new();
        for (_, ip) in HOSTS {
            distinct.insert(ip);
        }
        assert_eq!(distinct.len(), 1, "one listener serves both gate hosts");
    }

    #[test]
    fn only_a_200_opens_the_tunnel() {
        assert!(status_is_200(
            b"HTTP/1.1 200 Connection Established\r\n\r\n"
        ));
        assert!(!status_is_200(b"HTTP/1.1 502 Bad Gateway\r\n\r\n"));
        assert!(!status_is_200(b""));
        assert!(!status_is_200(b"garbage"));
    }

    /// Nothing is answered with a loopback address while the listeners are down,
    /// whatever the name: the relay must fall back to the old answer.
    #[test]
    fn no_listener_no_loopback_answer() {
        if !BOUND.load(Ordering::Relaxed) {
            assert_eq!(answer_for("daily-cloudcode-pa.googleapis.com"), None);
        }
        assert_eq!(answer_for("example.com"), None);
    }
}
