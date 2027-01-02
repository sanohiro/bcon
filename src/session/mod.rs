//! Session management abstraction
//!
//! Provides two backends:
//! - Direct VT control (requires root, current default)
//! - libseat (requires seatd/logind, no root needed)

#[cfg(all(target_os = "linux", feature = "seatd"))]
mod seatd;

#[cfg(all(target_os = "linux", feature = "seatd"))]
#[allow(unused_imports)]
pub use seatd::{SeatSession, SessionEvent};

/// A VT or libseat notification is not guaranteed when the same VT stays
/// active across sleep. BOOTTIME includes suspend, MONOTONIC excludes it.
/// Sampling between monotonic reads keeps ordinary scheduling delays from
/// looking like a resume. No system bus or wakeup timer is required.
#[derive(Default)]
pub struct ResumeDetector {
    offset: Option<u64>,
    next_check: u64,
    counters: Option<[u64; 2]>,
    /// When the clocks last showed a suspend that the kernel had not counted.
    uncounted: Option<u64>,
}

// Some virtual clocks advance through s2idle. Also check the kernel's
// counters, including failed suspends that may already have reset devices.
fn suspend_counts() -> Option<[u64; 2]> {
    let read = |path| std::fs::read_to_string(path).ok()?.trim().parse().ok();
    Some([
        read("/sys/power/suspend_stats/success")?,
        read("/sys/power/suspend_stats/fail")?,
    ])
}

impl ResumeDetector {
    pub fn resumed(&mut self) -> bool {
        let Some(before) = crate::latency::monotonic_usec() else {
            return false;
        };
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime writes to the local timespec only.
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
            return false;
        }
        let Some(after) = crate::latency::monotonic_usec() else {
            return false;
        };
        let boot = ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000;
        let elapsed = self.observe(before, boot, after);
        if !elapsed && after < self.next_check {
            return false;
        }
        self.next_check = after + 500_000;
        self.report(after, elapsed, suspend_counts())
    }

    fn report(&mut self, now: u64, elapsed: bool, counts: Option<[u64; 2]>) -> bool {
        let changed = self.update_counts(counts);
        // The kernel counts a suspend only after it has thawed programs, and
        // may not count hibernation at all.
        let counted = changed && self.uncounted.take().is_some_and(|at| now - at < 5_000_000);
        if elapsed && !changed { self.uncounted = Some(now); }
        elapsed || changed && !counted
    }

    fn update_counts(&mut self, current: Option<[u64; 2]>) -> bool {
        let Some(current) = current else { return false };
        self.counters
            .replace(current)
            .is_some_and(|old| old != current)
    }

    fn observe(&mut self, before: u64, boot: u64, after: u64) -> bool {
        if after.saturating_sub(before) > 5_000 {
            return false;
        }
        let offset = boot.saturating_sub(after);
        self.offset
            .replace(offset)
            .is_some_and(|old| offset > old + 50_000)
    }
}

#[test]
fn detects_suspend_once_but_not_preemption_or_existing_uptime() {
    let mut detector = ResumeDetector::default();
    assert!(!detector.observe(100, 900_100, 101));
    assert!(!detector.observe(200, 900_200, 200_200));
    assert!(!detector.observe(300_000, 1_200_000, 300_001));
    assert!(detector.observe(400_000, 2_300_000, 400_001));
    assert!(!detector.observe(401_000, 2_301_000, 401_002));
}

#[test]
fn detects_s2idle_without_a_clock_gap() {
    let mut detector = ResumeDetector::default();
    assert!(!detector.update_counts(Some([4, 1])));
    assert!(!detector.update_counts(None));
    assert!(detector.update_counts(Some([5, 1])));
    assert!(!detector.update_counts(Some([5, 1])));
    assert!(detector.update_counts(Some([5, 2])));
}

#[test]
fn one_suspend_is_reported_once() {
    let mut detector = ResumeDetector::default();
    assert!(!detector.report(0, false, Some([4, 0])));
    // Programs run again before the kernel counts the suspend.
    assert!(detector.report(1_000_000, true, Some([4, 0])));
    assert!(!detector.report(1_500_000, false, Some([5, 0])));
    assert!(detector.report(2_000_000, false, Some([6, 0])));
    // A suspend that is never counted must not hide a later one.
    assert!(detector.report(3_000_000, true, Some([6, 0])));
    assert!(detector.report(9_000_000, false, Some([6, 1])));
}
