//! Persistent bounded quarantine for relay IPs that stalled or rejected region.
//!
//! A relay IP that accepts TCP and stalls on TLS ClientHello (or returns a
//! region refusal) is deprioritized for subsequent connections while keeping the
//! rest of the pool in order. Expired entries prune automatically, and the list
//! is capped at [`MAX_ENTRIES`] so state stays bounded.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_ENTRIES: usize = 16;
pub const STALL_QUARANTINE_SECS: u64 = 120;
#[allow(dead_code)]
pub const REGION_QUARANTINE_SECS: u64 = 1800;

#[derive(Debug, Clone)]
struct Entry {
    until_epoch_secs: u64,
    reason: String,
}

static STATE: Mutex<Option<BTreeMap<IpAddr, Entry>>> = Mutex::new(None);

fn state_path() -> PathBuf {
    crate::dns_forwarder::log_dir().join("relay_quarantine.tsv")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Records an IP address in the bounded quarantine with the specified TTL.
pub fn block(ip: IpAddr, reason: &str, ttl_secs: u64) {
    let now = now_secs();
    let mut guard = match STATE.lock() {
        Ok(g) => g,
        Err(poison) => poison.into_inner(),
    };
    let map = guard.get_or_insert_with(|| load_from(&state_path()));
    block_in(map, ip, reason, ttl_secs, now);
    save_to(&state_path(), map);
}

fn block_in(map: &mut BTreeMap<IpAddr, Entry>, ip: IpAddr, reason: &str, ttl_secs: u64, now: u64) {
    prune(map, now);
    map.insert(
        ip,
        Entry {
            until_epoch_secs: now.saturating_add(ttl_secs),
            reason: reason.replace(['\t', '\r', '\n'], " "),
        },
    );
    while map.len() > MAX_ENTRIES {
        let oldest = map
            .iter()
            .min_by_key(|(_, entry)| entry.until_epoch_secs)
            .map(|(k, _)| *k);
        let Some(key) = oldest else { break };
        map.remove(&key);
    }
}

fn prune(map: &mut BTreeMap<IpAddr, Entry>, now: u64) {
    map.retain(|_, entry| entry.until_epoch_secs > now);
}

/// Moves currently quarantined addresses to the back of `addrs` while keeping
/// healthy candidates in their original order. Never drops the last address.
pub fn deprioritize(addrs: &mut [SocketAddr]) {
    if addrs.len() <= 1 {
        return;
    }
    let now = now_secs();
    let mut guard = match STATE.lock() {
        Ok(g) => g,
        Err(poison) => poison.into_inner(),
    };
    let map = guard.get_or_insert_with(|| load_from(&state_path()));
    deprioritize_with(map, addrs, now);
}

fn deprioritize_with(map: &mut BTreeMap<IpAddr, Entry>, addrs: &mut [SocketAddr], now: u64) {
    prune(map, now);
    addrs.sort_by_key(|addr| map.contains_key(&addr.ip()));
}

fn load_from(path: &Path) -> BTreeMap<IpAddr, Entry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let mut entries = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let (Some(ip_raw), Some(until_raw), Some(reason)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if let (Ok(ip), Ok(until_epoch_secs)) = (ip_raw.parse::<IpAddr>(), until_raw.parse::<u64>())
        {
            entries.insert(
                ip,
                Entry {
                    until_epoch_secs,
                    reason: reason.to_owned(),
                },
            );
        }
    }
    entries
}

fn save_to(path: &Path, entries: &BTreeMap<IpAddr, Entry>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut body = String::new();
    for (ip, entry) in entries {
        body.push_str(&format!(
            "{}\t{}\t{}\n",
            ip, entry.until_epoch_secs, entry.reason
        ));
    }
    let _ = crate::patcher::atomic::write_atomic(path, body.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn deprioritizes_quarantined_addresses_and_expires_entries() {
        let mut map = BTreeMap::new();
        let bad = IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4));
        let good = IpAddr::V4(Ipv4Addr::new(5, 6, 7, 8));
        block_in(&mut map, bad, "tls stall", 60, 100);

        let mut addrs = vec![SocketAddr::new(bad, 443), SocketAddr::new(good, 443)];
        deprioritize_with(&mut map, &mut addrs, 120);
        assert_eq!(addrs[0].ip(), good);
        assert_eq!(addrs[1].ip(), bad);

        // After expiry, original order is preserved.
        let mut addrs_after = vec![SocketAddr::new(bad, 443), SocketAddr::new(good, 443)];
        deprioritize_with(&mut map, &mut addrs_after, 200);
        assert_eq!(addrs_after[0].ip(), bad);
        assert!(map.is_empty());
    }

    #[test]
    fn bounds_quarantine_entries_and_persists_tsv() {
        let mut map = BTreeMap::new();
        for octet in 0..25u8 {
            let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, octet));
            block_in(&mut map, ip, "region\t400", 60 + u64::from(octet), 100);
        }
        assert_eq!(map.len(), MAX_ENTRIES);

        let dir = std::env::temp_dir().join(format!("oag-quarantine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("relay_quarantine.tsv");
        save_to(&path, &map);
        let loaded = load_from(&path);
        assert_eq!(loaded.len(), MAX_ENTRIES);
        assert!(loaded.values().all(|e| !e.reason.contains('\t')));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
