//! Hold back key repeats from programs that fall behind.
//!
//! A program that draws after every key keeps moving long after a held key
//! is released if the repeats pile up. One that takes all waiting keys at
//! once needs a few of them to keep its speed.
use std::time::{Duration, Instant};

/// How long repeats may pile up unread. Below about 100 ms the program still
/// seems to stop with the key.
const BACKLOG: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct Repeats {
    /// When the program was first seen with something left to read.
    since: Option<Instant>,
    /// Bytes left unread after the last repeat.
    left: usize,
    /// The program was seen reading part of the waiting keys.
    one_by_one: bool,
}

impl Repeats {
    /// Whether to send another repeat to a program with `unread` bytes left.
    pub fn allow(&mut self, unread: usize, now: Instant) -> bool {
        self.one_by_one |= unread > 0 && unread < self.left;
        self.left = unread;
        if unread == 0 {
            self.since = None;
            return true;
        }
        !self.one_by_one && now.saturating_duration_since(*self.since.get_or_insert(now)) < BACKLOG
    }

    pub fn sent(&mut self, unread: usize, now: Instant) {
        self.since.get_or_insert(now);
        self.left = unread;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hold a key for `ticks` repeats of 30 ms against a program that is
    /// busy for `busy` ms after each read. Returns repeats sent and the
    /// time it went on after the release.
    fn hold(batches: bool, busy: u64, ticks: u64) -> (u32, u64) {
        let start = Instant::now();
        let (mut repeats, mut unread, mut sent, mut free) = (Repeats::default(), 0usize, 0, 0u64);
        for ms in 0.. {
            if ms >= free && unread > 0 {
                unread = if batches { 0 } else { unread - 1 };
                free = ms + busy;
            }
            let now = start + Duration::from_millis(ms);
            if ms % 30 == 0 && ms / 30 < ticks && repeats.allow(unread, now) {
                unread += 1;
                sent += 1;
                repeats.sent(unread, now);
            }
            if ms / 30 >= ticks && unread == 0 && ms >= free { return (sent, ms - ticks * 30); }
        }
        unreachable!()
    }

    #[test]
    fn programs_that_keep_up_or_read_everything_at_once_get_every_repeat() {
        assert_eq!(hold(false, 5, 50).0, 50);
        assert_eq!(hold(true, 80, 50).0, 50);
        assert_eq!(hold(true, 5, 50).0, 50);
        // Slower ones still get several for each time they read.
        assert!(hold(true, 300, 50).0 >= 20);
    }

    #[test]
    fn programs_that_draw_for_every_key_stop_soon_after_the_release() {
        for busy in [40, 80, 200] {
            let (sent, after) = hold(false, busy, 50);
            // Every key it had time for, and at most a few more.
            assert!(sent as u64 >= 1500 / busy.max(30) - 2, "{busy} {sent}");
            assert!(after <= busy * 3, "{busy} {after}");
        }
    }

    #[test]
    fn a_program_that_reads_nothing_collects_only_a_few() {
        let start = Instant::now();
        let mut repeats = Repeats::default();
        let sent = (0..50usize).fold(0, |unread, i| {
            let now = start + Duration::from_millis(30 * i as u64);
            let allowed = repeats.allow(unread, now);
            if allowed { repeats.sent(unread + 1, now); }
            unread + usize::from(allowed)
        });
        assert_eq!(sent, 4);
    }
}
