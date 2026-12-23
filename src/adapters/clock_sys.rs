//! The [`Clock`] port over the system clock.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::ports::Clock;

/// The system clock.
pub struct SystemClock;

/// Awake time: a clock that stops while the machine sleeps
/// (`CLOCK_UPTIME_RAW` on macOS, `CLOCK_MONOTONIC` on Linux).
pub fn awake_now() -> Duration {
    #[cfg(target_os = "macos")]
    let id = libc::CLOCK_UPTIME_RAW;
    #[cfg(not(target_os = "macos"))]
    let id = libc::CLOCK_MONOTONIC;
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime(2) writes only into the timespec we pass.
    unsafe {
        libc::clock_gettime(id, &raw mut ts);
    }
    Duration::new(
        u64::try_from(ts.tv_sec).unwrap_or(0),
        u32::try_from(ts.tv_nsec).unwrap_or(0),
    )
}

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn awake(&self) -> Duration {
        awake_now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awake_time_moves_forward() {
        let a = awake_now();
        std::thread::sleep(Duration::from_millis(20));
        assert!(awake_now() > a);
        assert!(SystemClock.now() > 1_700_000_000);
    }
}
