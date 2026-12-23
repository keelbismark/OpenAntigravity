//! TLS ClientHello stall ladder and connection slot limiting for the local proxy.
//!
//! A relay that finishes TCP connect and then silently drops the ClientHello
//! otherwise stalls the client for its full handshake timeout. When the client
//! sends a complete TLS handshake record first and multiple candidate addresses
//! exist, this module replays the exact ciphertext ClientHello against staggered
//! backup candidates (preserving end-to-end TLS) and hands the first answering
//! socket to `splice`.

use std::io::{Error, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Upper bound on concurrent client connections accepted by the local proxy.
pub const MAX_CONNECTIONS: usize = 256;

const FIRST_PAYLOAD_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(not(test))]
const STALL_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(test)]
const STALL_TIMEOUT: Duration = Duration::from_millis(200);
#[cfg(not(test))]
const RACE_DELAY: Duration = Duration::from_millis(600);
#[cfg(test)]
const RACE_DELAY: Duration = Duration::from_millis(40);
#[cfg(not(test))]
const BACKUP_STAGGER: Duration = Duration::from_millis(15);
#[cfg(test)]
const BACKUP_STAGGER: Duration = Duration::from_millis(5);
const MAX_BACKUPS: usize = 4;

const RESP_OVERLOADED: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\n\
    Retry-After: 1\r\nContent-Type: text/plain\r\n\
    Content-Length: 42\r\nConnection: close\r\n\r\n\
    OpenAntigravity: too many tunnels; retry\n";

/// Tracks active proxy connections against [`MAX_CONNECTIONS`].
pub struct SlotGuard {
    counter: &'static AtomicUsize,
}

impl SlotGuard {
    pub fn try_acquire(counter: &'static AtomicUsize) -> Option<Self> {
        let mut current = counter.load(Ordering::Relaxed);
        loop {
            if current >= MAX_CONNECTIONS {
                return None;
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self { counter }),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Sends an immediate 503 response when all connection slots are occupied.
pub fn reject_overloaded(mut stream: TcpStream) {
    let _ = stream.write_all(RESP_OVERLOADED);
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Returns true when `payload` holds a complete TLS handshake record so it can
/// be replayed byte-for-byte on backup relay connections without terminating TLS.
pub fn is_complete_tls(payload: &[u8]) -> bool {
    payload.len() >= 5
        && payload[0] == 0x16
        && payload[1] == 0x03
        && usize::from(u16::from_be_bytes([payload[3], payload[4]])) + 5 <= payload.len()
}

/// Outcome of reading the client's first bytes after `200 Connection Established`.
pub enum FirstPayload {
    Payload(Vec<u8>),
    Slow,
    Closed,
}

pub fn read_first_payload(client: &mut TcpStream) -> std::io::Result<FirstPayload> {
    client.set_read_timeout(Some(FIRST_PAYLOAD_TIMEOUT))?;
    let mut chunk = [0u8; 8192];
    match client.read(&mut chunk) {
        Ok(0) => Ok(FirstPayload::Closed),
        Ok(read) => Ok(FirstPayload::Payload(chunk[..read].to_vec())),
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            Ok(FirstPayload::Slow)
        }
        Err(error) => Err(error),
    }
}

type HelloOutcome = Result<(TcpStream, Vec<u8>), String>;

/// Replays `hello` over `primary` and, if it stays silent past `RACE_DELAY`,
/// races staggered backup connections from `addrs`. Returns the first socket
/// that answered together with the initial server bytes read from it.
pub fn race_hello(
    primary: TcpStream,
    addrs: &[SocketAddr],
    pin: u32,
    hello: &[u8],
) -> Option<(TcpStream, Vec<u8>)> {
    let primary_peer = primary.peer_addr().ok();
    let backups: Vec<SocketAddr> = addrs
        .iter()
        .copied()
        .filter(|addr| Some(*addr) != primary_peer)
        .take(MAX_BACKUPS)
        .collect();
    let (tx, rx) = mpsc::channel::<HelloOutcome>();
    let mut started = 1usize;
    let mut finished = 0usize;
    let mut spawned_backups = 0usize;
    let mut next_at = Some(Instant::now() + RACE_DELAY);

    spawn_hello(tx.clone(), Some(primary), None, pin, hello);
    let mut next_idx = 0usize;

    while next_idx < backups.len() || started > finished {
        let should_spawn = next_idx < backups.len()
            && (started == finished || next_at.is_some_and(|at| Instant::now() >= at));
        if should_spawn {
            let addr = backups[next_idx];
            next_idx += 1;
            started += 1;
            spawned_backups += 1;
            spawn_hello(tx.clone(), None, Some(addr), pin, hello);
            next_at = (spawned_backups < MAX_BACKUPS && next_idx < backups.len())
                .then(|| Instant::now() + BACKUP_STAGGER);
            continue;
        }
        let message = match next_at {
            Some(at) if next_idx < backups.len() => rx
                .recv_timeout(at.saturating_duration_since(Instant::now()))
                .ok(),
            _ => rx.recv().ok(),
        };
        let Some(result) = message else {
            continue;
        };
        finished += 1;
        if let Ok((stream, answered)) = result {
            let winner_peer = stream.peer_addr().ok();
            let stalled = primary_peer.filter(|_| spawned_backups > 0);
            if let Some(stalled) = stalled.filter(|addr| winner_peer != Some(*addr)) {
                super::quarantine::block(
                    stalled.ip(),
                    "tls-hello-stall",
                    super::quarantine::STALL_QUARANTINE_SECS,
                );
            }
            return Some((stream, answered));
        }
    }
    None
}

fn spawn_hello(
    tx: mpsc::Sender<HelloOutcome>,
    initial: Option<TcpStream>,
    addr: Option<SocketAddr>,
    pin: u32,
    hello: &[u8],
) {
    let hello = hello.to_vec();
    let _ = thread::Builder::new()
        .name("oag-tls-race".to_owned())
        .spawn(move || {
            let outcome = (|| -> std::io::Result<(TcpStream, Vec<u8>)> {
                let mut stream = match (initial, addr) {
                    (Some(s), _) => s,
                    (None, Some(target)) => crate::net::connect(target, STALL_TIMEOUT, pin)?,
                    (None, None) => return Err(Error::other("missing relay address")),
                };
                stream.set_nodelay(true).ok();
                stream.set_write_timeout(Some(STALL_TIMEOUT)).ok();
                stream.write_all(&hello)?;
                let answered = read_first_server_chunk(&mut stream)?;
                Ok((stream, answered))
            })()
            .map_err(|e| e.to_string());
            let _ = tx.send(outcome);
        });
}

fn read_first_server_chunk(upstream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    upstream.set_read_timeout(Some(STALL_TIMEOUT))?;
    let mut chunk = [0u8; 8192];
    let read = upstream.read(&mut chunk);
    let _ = upstream.set_read_timeout(None);
    let _ = upstream.set_write_timeout(None);
    match read {
        Ok(0) => Err(Error::new(
            ErrorKind::UnexpectedEof,
            "relay closed tunnel before answering TLS hello",
        )),
        Ok(n) => Ok(chunk[..n].to_vec()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn recognizes_complete_and_partial_tls_client_hello() {
        let mut hello = vec![0x16, 0x03, 0x01, 0x00, 0x04];
        hello.extend_from_slice(&[1, 2, 3, 4]);
        assert!(is_complete_tls(&hello));
        assert!(!is_complete_tls(&hello[..hello.len() - 1]));
        assert!(!is_complete_tls(b"GET / HTTP/1.1\r\n"));
        assert!(!is_complete_tls(&[]));
    }

    #[test]
    fn race_hello_falls_over_from_stalled_primary_to_answering_backup() {
        let stalled_listener = TcpListener::bind("127.0.0.1:0").expect("stalled bind");
        let stalled_addr = stalled_listener.local_addr().expect("stalled addr");
        let _stalled_thread = thread::spawn(move || {
            if let Ok((_sock, _)) = stalled_listener.accept() {
                thread::sleep(Duration::from_millis(500));
            }
        });

        let backup_listener = TcpListener::bind("127.0.0.1:0").expect("backup bind");
        let backup_addr = backup_listener.local_addr().expect("backup addr");
        let _backup_thread = thread::spawn(move || {
            if let Ok((mut sock, _)) = backup_listener.accept() {
                let mut buf = [0u8; 64];
                let n = sock.read(&mut buf).unwrap_or(0);
                if n > 0 {
                    let _ = sock.write_all(b"SERVER_HELLO_OK");
                }
            }
        });

        let primary = TcpStream::connect(stalled_addr).expect("connect stalled");
        let mut hello = vec![0x16, 0x03, 0x01, 0x00, 0x04];
        hello.extend_from_slice(b"TEST");
        let (_winner, first_bytes) =
            race_hello(primary, &[stalled_addr, backup_addr], 0, &hello).expect("backup wins");
        assert_eq!(first_bytes, b"SERVER_HELLO_OK");
    }

    #[test]
    fn slot_guard_enforces_max_connections_and_releases_on_drop() {
        static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);
        TEST_COUNTER.store(0, Ordering::SeqCst);
        let mut guards = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            guards.push(SlotGuard::try_acquire(&TEST_COUNTER).expect("slot"));
        }
        assert!(SlotGuard::try_acquire(&TEST_COUNTER).is_none());
        guards.pop();
        assert!(SlotGuard::try_acquire(&TEST_COUNTER).is_some());
    }
}
