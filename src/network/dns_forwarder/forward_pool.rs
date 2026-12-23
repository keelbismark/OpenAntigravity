//! Bounded worker pool for UDP DNS queries handled by `dns_forwarder`.
//!
//! Spawning one thread per datagram lets a burst or DNS loop exhaust process
//! threads. A fixed worker pool with a bounded queue drops excess queries
//! cleanly while keeping latency low for normal traffic.

use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;

pub const WORKERS: usize = 8;
pub const QUEUE_CAPACITY: usize = 64;

pub struct DnsJob {
    pub socket: UdpSocket,
    pub peer: SocketAddr,
    pub query: Vec<u8>,
}

/// Fixed-size worker pool executing DNS relay jobs without unbounded thread growth.
pub struct ForwardPool {
    tx: SyncSender<DnsJob>,
}

impl ForwardPool {
    pub fn start<F>(handler: F) -> Self
    where
        F: Fn(DnsJob) + Send + Sync + 'static,
    {
        Self::start_with(WORKERS, QUEUE_CAPACITY, handler)
    }

    pub fn start_with<F>(workers: usize, capacity: usize, handler: F) -> Self
    where
        F: Fn(DnsJob) + Send + Sync + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<DnsJob>(capacity.max(1));
        let rx = Arc::new(Mutex::new(rx));
        let handler = Arc::new(handler);
        for index in 0..workers.max(1) {
            let rx = Arc::clone(&rx);
            let handler = Arc::clone(&handler);
            let _ = thread::Builder::new()
                .name(format!("oag-dns-worker-{index}"))
                .spawn(move || worker_loop(&rx, handler.as_ref()));
        }
        Self { tx }
    }

    /// Enqueues a query; returns `false` if the bounded queue is full or closed.
    pub fn try_submit(&self, job: DnsJob) -> bool {
        match self.tx.try_send(job) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }
}

fn worker_loop<F>(rx: &Mutex<Receiver<DnsJob>>, handler: &F)
where
    F: Fn(DnsJob),
{
    loop {
        let next = {
            let guard = match rx.lock() {
                Ok(g) => g,
                Err(poison) => poison.into_inner(),
            };
            guard.recv()
        };
        let Ok(job) = next else {
            break;
        };
        handler(job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn executes_submitted_jobs_and_drops_when_queue_is_full() {
        let sock = UdpSocket::bind("127.0.0.1:0").expect("bind");
        let peer = sock.local_addr().expect("addr");
        let done = Arc::new(AtomicUsize::new(0));
        let done_worker = Arc::clone(&done);
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = Arc::new(Mutex::new(gate_rx));
        let gate_worker = Arc::clone(&gate_rx);

        let pool = ForwardPool::start_with(1, 2, move |_job| {
            if let Ok(guard) = gate_worker.lock() {
                let _ = guard.recv_timeout(Duration::from_secs(2));
            }
            done_worker.fetch_add(1, Ordering::SeqCst);
        });

        let make_job = || DnsJob {
            socket: sock.try_clone().expect("clone"),
            peer,
            query: vec![0u8; 16],
        };

        // First job occupies the single worker, next two fill the queue, rest drop cleanly.
        let mut accepted = 0usize;
        let mut dropped = 0usize;
        for _ in 0..10 {
            if pool.try_submit(make_job()) {
                accepted += 1;
            } else {
                dropped += 1;
            }
        }
        assert!(accepted <= 3, "accepted={accepted}");
        assert!(dropped >= 7, "dropped={dropped}");

        for _ in 0..accepted {
            let _ = gate_tx.send(());
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while done.load(Ordering::SeqCst) < accepted && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(done.load(Ordering::SeqCst), accepted);
    }
}
