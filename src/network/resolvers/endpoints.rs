//! Live address list for the DNS-AI DoH resolver.
//!
//! The names this tool talks to move between nodes without notice. A hardcoded
//! list is a measurement with an expiry date: the one this build shipped with
//! was retired by the service, leaving the DoH provider unable to connect even
//! though its certificate and path were still valid. The service publishes the
//! current list as JSON; this module reads it on a slow clock and validates it
//! before use. The built-in list stays as the bootstrap and as the fallback —
//! a feed that is stale, malformed, or unreachable never takes the resolver
//! down.

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;

/// The published feed. Only these hosts are allowed, on every redirect hop.
const FEED_URL: &str = "https://raw.githubusercontent.com/confeden/DNS-AI/main/endpoints.json";
const ALLOWED_HOSTS: &[&str] = &["raw.githubusercontent.com", "github.com"];

/// Serial of the built-in addresses (feed `v`: 1). A feed older than this is
/// stale by definition and must not replace the list we shipped.
pub(crate) const BUILTIN_SERIAL: u64 = 10;
const BUILTIN_V4: &[&str] = &["45.15.184.29", "46.29.165.153"];
const BUILTIN_V6: &[&str] = &["2a12:5940:d4ef::2", "2a00:b700:3::1:96"];

pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_COOLDOWN: Duration = Duration::from_secs(10 * 60);
const MAX_BODY: usize = 64 * 1024;
const MAX_ADDRS: usize = 16;

#[derive(Debug, Deserialize)]
struct Feed {
    v: u32,
    serial: u64,
    #[serde(default)]
    v4: Vec<String>,
    #[serde(default)]
    v6: Vec<String>,
}

struct State {
    addrs: Vec<IpAddr>,
    serial: u64,
    fetched_at: Option<Instant>,
    next_attempt_at: Option<Instant>,
}

impl State {
    fn new() -> Self {
        Self {
            addrs: Vec::new(),
            serial: BUILTIN_SERIAL,
            fetched_at: None,
            next_attempt_at: None,
        }
    }
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct InFlightGuard;

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::Release);
    }
}

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::new()))
}

fn lock_state() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Parses one address, accepting only a public unicast one. A private, loopback,
/// documentation or otherwise unusable address in a feed is either a typo or an
/// attempt to point this tool at somebody's local service — both are ignored.
fn public_ip(raw: &str) -> Option<IpAddr> {
    let ip: IpAddr = raw.trim().parse().ok()?;
    let usable = match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let cgnat = o[0] == 100 && (o[1] & 0xc0) == 64;
            !v4.is_unspecified()
                && !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_broadcast()
                && !v4.is_documentation()
                && !v4.is_multicast()
                && !cgnat
                && o[0] != 0
                && o[0] < 240
        }
        IpAddr::V6(v6) => {
            let s0 = v6.segments()[0];
            let s1 = v6.segments()[1];
            let unique_local = (s0 & 0xfe00) == 0xfc00;
            let link_local = (s0 & 0xffc0) == 0xfe80;
            let documentation = s0 == 0x2001 && s1 == 0x0db8;
            !v6.is_unspecified()
                && !v6.is_loopback()
                && !v6.is_multicast()
                && !unique_local
                && !link_local
                && !documentation
                && v6.to_ipv4_mapped().is_none()
        }
    };
    usable.then_some(ip)
}

fn push_unique(out: &mut Vec<IpAddr>, ip: IpAddr) {
    if out.len() < MAX_ADDRS && !out.contains(&ip) {
        out.push(ip);
    }
}

pub(crate) fn builtin_addrs() -> Vec<IpAddr> {
    let mut out = Vec::new();
    for raw in BUILTIN_V4.iter().chain(BUILTIN_V6) {
        if let Some(ip) = public_ip(raw) {
            push_unique(&mut out, ip);
        }
    }
    out
}

/// Pure parsing of a feed document. Returns its serial and the usable addresses,
/// IPv4 first so the resolver keeps dialling the nodes it has measured.
pub(crate) fn parse_endpoints(raw: &[u8]) -> Result<(u64, Vec<IpAddr>), String> {
    let feed: Feed = serde_json::from_slice(raw).map_err(|e| format!("feed JSON: {e}"))?;
    if feed.v != 1 {
        return Err(format!("unsupported feed schema v={}", feed.v));
    }
    if feed.serial < BUILTIN_SERIAL {
        return Err(format!(
            "stale feed serial {} < builtin {BUILTIN_SERIAL}",
            feed.serial
        ));
    }

    let mut out = Vec::new();
    for raw in &feed.v4 {
        if let Some(ip @ IpAddr::V4(_)) = public_ip(raw) {
            push_unique(&mut out, ip);
        }
    }
    if !out.iter().any(IpAddr::is_ipv4) {
        return Err("feed has no public IPv4 address".to_string());
    }
    for raw in &feed.v6 {
        if let Some(ip @ IpAddr::V6(_)) = public_ip(raw) {
            push_unique(&mut out, ip);
        }
    }
    Ok((feed.serial, out))
}

/// The addresses a DoH query should walk, newest accepted feed first.
pub(crate) fn addrs() -> Vec<IpAddr> {
    let guard = lock_state();
    if guard
        .fetched_at
        .is_some_and(|at| at.elapsed() <= REFRESH_INTERVAL)
    {
        guard.addrs.clone()
    } else {
        builtin_addrs()
    }
}

/// Function pointer handed to `doh::Endpoint`: no captured state, no allocation
/// beyond the clone of at most `MAX_ADDRS` addresses per query.
pub(crate) fn doh_addrs() -> Vec<IpAddr> {
    addrs()
}

/// Installs a parsed feed at a given time. Kept separate from `refresh` so the
/// TTL can be tested without a network call or a sleeping test.
pub(crate) fn apply(raw: &[u8], at: Instant) {
    let (serial, addrs) = match parse_endpoints(raw) {
        Ok(parsed) => parsed,
        Err(_) => return,
    };
    let mut guard = lock_state();
    if serial < guard.serial {
        return;
    }
    guard.serial = serial;
    guard.addrs = addrs;
    guard.fetched_at = Some(at);
    guard.next_attempt_at = None;
}

/// Refreshes from the published feed, at most once a day and never twice at the
/// same time. Failures are silent here; the caller decides whether to log them,
/// and the built-in list keeps working either way.
pub fn refresh_dns_ai_endpoints() -> Result<(), String> {
    let due = {
        let guard = lock_state();
        let waiting = guard.next_attempt_at.is_some_and(|at| at > Instant::now());
        let fresh = guard
            .fetched_at
            .is_some_and(|at| at.elapsed() <= REFRESH_INTERVAL);
        !waiting && !fresh
    };
    if !due
        || IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        return Ok(());
    }
    let _in_flight = InFlightGuard;

    let outcome = (|| {
        let body = crate::update::fetch_document(FEED_URL, ALLOWED_HOSTS)?;
        if body.len() > MAX_BODY {
            return Err(format!("feed body exceeds {MAX_BODY} bytes"));
        }
        // Validate before replacing the working list, then install the same
        // bytes that were parsed — never a second request to a moving target.
        parse_endpoints(&body)?;
        Ok(body)
    })();

    match outcome {
        Ok(body) => apply(&body, Instant::now()),
        Err(err) => {
            let mut guard = lock_state();
            guard.next_attempt_at = Some(Instant::now() + RETRY_COOLDOWN);
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn reset() {
    let mut guard = lock_state();
    *guard = State::new();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_address_outside_the_public_range_is_ignored() {
        assert!(public_ip("10.0.0.1").is_none());
        assert!(public_ip("::1").is_none());
        assert!(public_ip("192.144.59.14").is_some()); // a public address, retired != private
        assert!(public_ip("203.0.113.4").is_none()); // IPv4 documentation range
        assert!(public_ip("2001:db8::1").is_none()); // IPv6 documentation range
        assert!(public_ip("45.15.184.29").is_some());
    }

    #[test]
    fn at_most_max_addrs_are_kept() {
        let ips = (1..=32)
            .map(|i| format!("45.15.184.{i}"))
            .collect::<Vec<_>>()
            .join("\", \"");
        let raw = format!(r#"{{"v":1,"serial":10,"v4":["{ips}"]}}"#);
        let (_, addrs) = parse_endpoints(raw.as_bytes()).unwrap();
        assert_eq!(addrs.len(), MAX_ADDRS);
    }
}
