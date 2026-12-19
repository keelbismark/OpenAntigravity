//! Warm-loop heartbeat and step tracker for stall detection and diagnostics.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::time::Duration;

static HEARTBEAT: AtomicU64 = AtomicU64::new(0);

/// How long the warm loop may be silent before the relay is considered stalled.
pub const HEARTBEAT_STALE_AFTER: Duration = Duration::from_secs(5 * 60);

pub fn heartbeat() {
    HEARTBEAT.store(crate::gate::now_unix(), Ordering::Relaxed);
}

pub fn heartbeat_age() -> Duration {
    let last = HEARTBEAT.load(Ordering::Relaxed);
    if last == 0 {
        return Duration::ZERO;
    }
    Duration::from_secs(crate::gate::now_unix().saturating_sub(last))
}

pub fn heartbeat_stalled() -> bool {
    heartbeat_stalled_after(HEARTBEAT_STALE_AFTER)
}

pub(super) fn heartbeat_stalled_after(stale_after: Duration) -> bool {
    heartbeat_is_stale(
        HEARTBEAT.load(Ordering::Relaxed),
        crate::gate::now_unix(),
        stale_after,
    )
}

pub(super) fn heartbeat_is_stale(last: u64, now: u64, stale_after: Duration) -> bool {
    last != 0 && Duration::from_secs(now.saturating_sub(last)) > stale_after
}

pub(super) static WARM_STEP: AtomicU8 = AtomicU8::new(0);

pub(super) const WARM_STEPS: [&str; 10] = [
    "старт",
    "VPN и запись состояния",
    "выбор интерфейса",
    "резолверы",
    "проба релея",
    "проба своего прокси",
    "пробы выходов",
    "прямой маршрут и VPN",
    "обновление лидера",
    "ожидание следующего прохода",
];

pub(super) fn warm_step(id: u8) {
    WARM_STEP.store(id, Ordering::Relaxed);
}

pub fn warm_step_name() -> &'static str {
    let i = WARM_STEP.load(Ordering::Relaxed) as usize;
    WARM_STEPS.get(i).copied().unwrap_or("неизвестно")
}
