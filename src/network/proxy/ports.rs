//! Loopback proxy port selection, persistence, and listener ownership probing.

use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::bound;

pub const LISTEN_IP: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 53129;
pub(super) const FALLBACK_PORTS: [u16; 6] = [43129, 44129, 45129, 46129, 47129, 48129];

pub(super) static PORT: AtomicU16 = AtomicU16::new(0);

pub(super) const SCAN_BUDGET: Duration = Duration::from_millis(400);
pub(super) const POLL_FOR_LISTENER: Duration = Duration::from_millis(250);

fn port_file() -> PathBuf {
    crate::dns_forwarder::log_dir().join("proxy_port")
}

pub fn port() -> u16 {
    match PORT.load(Ordering::Relaxed) {
        0 => recorded_port().unwrap_or(DEFAULT_PORT),
        p => p,
    }
}

pub(super) fn recorded_port() -> Option<u16> {
    fs::read_to_string(port_file())
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p != 0)
}

pub fn candidate_ports_from(recorded: Option<u16>) -> Vec<u16> {
    let mut ports = vec![DEFAULT_PORT];
    for p in FALLBACK_PORTS {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }
    if let Some(p) = recorded {
        if p != 0 && !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports
}

pub fn candidate_ports() -> Vec<u16> {
    candidate_ports_from(recorded_port())
}

pub(super) fn adopt(port: u16) {
    PORT.store(port, Ordering::Relaxed);
    if cfg!(test) {
        return;
    }
    if port == DEFAULT_PORT {
        fs::remove_file(port_file()).ok();
    } else {
        let path = port_file();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).ok();
        }
        fs::write(path, port.to_string()).ok();
    }
}

pub fn url_at(port: u16) -> String {
    format!("http://{}:{}", LISTEN_IP, port)
}

pub fn wait_for_our_listener(budget: Duration) -> Option<u16> {
    let deadline = Instant::now() + budget;
    loop {
        let p = port();
        if ours_answers(p) {
            return Some(p);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(POLL_FOR_LISTENER);
    }
}

fn ours_answers(port: u16) -> bool {
    ours_answers_within(port, Duration::from_secs(1))
}

fn ours_answers_within(port: u16, budget: Duration) -> bool {
    if bound() {
        return PORT.load(Ordering::Relaxed) == port;
    }
    if !answers_at_within(addr_at(port), budget) {
        return false;
    }
    #[cfg(windows)]
    {
        let relay = crate::background::installed_exe();
        let mine = std::env::current_exe().ok();
        let names: Vec<String> = [Some(relay), mine]
            .into_iter()
            .flatten()
            .filter_map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
            })
            .collect();
        crate::portcheck::listener_image(addr_at(port))
            .is_none_or(|n| names.contains(&n.to_ascii_lowercase()))
    }
    #[cfg(not(windows))]
    true
}

pub fn our_listener_port_in(ports: &[u16]) -> Option<u16> {
    ports.iter().copied().find(|p| ours_answers_within(*p, SCAN_BUDGET))
}

pub fn our_listener_port() -> Option<u16> {
    our_listener_port_in(&candidate_ports())
}

pub(crate) fn listen_addr() -> SocketAddr {
    addr_at(port())
}

pub(super) fn addr_at(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

pub fn listener_answers() -> bool {
    answers_at(listen_addr())
}

pub(super) fn answers_at(addr: SocketAddr) -> bool {
    answers_at_within(addr, Duration::from_secs(1))
}

fn answers_at_within(addr: SocketAddr, budget: Duration) -> bool {
    TcpStream::connect_timeout(&addr, budget).is_ok()
}

#[cfg(test)]
pub(super) fn wait_at(addr: SocketAddr, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        if answers_at(addr) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL_FOR_LISTENER);
    }
}
