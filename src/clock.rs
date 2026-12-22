//! The time that the computer was suspended.

use std::time::Duration;

/// Total time since the boot during which the computer was suspended and `Instant`
/// stood still.
///
/// Linux: `CLOCK_BOOTTIME` minus `CLOCK_MONOTONIC` (the clock of `Instant`). A change
/// of the wall clock has no effect on it. Other systems: zero. On Windows, `Instant`
/// includes the time of a suspend, so the run time is already correct there.
#[cfg(target_os = "linux")]
pub fn suspended_total() -> Duration {
    // Monotonic first: a delay between the two calls then never gives a negative value.
    let monotonic = read(libc::CLOCK_MONOTONIC);
    read(libc::CLOCK_BOOTTIME).saturating_sub(monotonic)
}

#[cfg(target_os = "linux")]
fn read(clock: libc::clockid_t) -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid, writable timespec for the duration of the call.
    let result = unsafe { libc::clock_gettime(clock, &mut time) };
    if result != 0 {
        return Duration::ZERO;
    }
    Duration::new(
        u64::try_from(time.tv_sec).unwrap_or(0),
        u32::try_from(time.tv_nsec).unwrap_or(0),
    )
}

#[cfg(not(target_os = "linux"))]
pub fn suspended_total() -> Duration {
    Duration::ZERO
}
