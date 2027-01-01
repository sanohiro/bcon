//! Start consecutive frames late, so that they include fresh input.
//!
//! A frame drawn as soon as the previous one is on screen is finished early
//! and then waits for the next refresh. Input arriving meanwhile has to wait
//! for the frame after it. Drawing shortly before the refresh shortens that.
//! The first change after a pause is still drawn at once, as in Mutter.
//! Scrolling and changing images are left out: a changing distance between
//! drawing and refresh would make motion uneven, and uploads need the whole
//! period.
use std::time::{Duration, Instant};

const MIN_SLACK: Duration = Duration::from_micros(1500);

pub struct Pacing {
    flipped: Option<Instant>,
    /// Frames in a row that each took one refresh period.
    steady: u32,
    /// Recent flips in a row that were whole refresh periods apart.
    regular: u32,
    /// Time from starting a frame to handing it to the display.
    cost: Duration,
    slack: Duration,
    /// Frames to draw at once after missing a refresh.
    pause: u32,
    started: Option<Instant>,
    aim: Option<Instant>,
}

impl Default for Pacing {
    fn default() -> Self {
        Self { flipped: None, steady: 0, regular: 0, cost: Duration::ZERO, slack: MIN_SLACK, pause: 0, started: None, aim: None }
    }
}

impl Pacing {
    /// The latest start for the coming refresh, which may have passed already.
    pub fn start(&self, now: Instant, period: Duration) -> Option<Instant> {
        let budget = self.cost + self.slack;
        if self.steady < 3 || self.pause > 0 || budget > period / 2 { return None; }
        let next = self.flipped? + period;
        (now < next).then(|| next - budget)
    }

    /// The last refresh of a display that has shown regular ones lately.
    /// Motion measured from it advances evenly, whenever a frame is drawn.
    pub fn refresh(&self, now: Instant, period: Duration) -> Option<Instant> {
        let last = self.flipped.filter(|_| self.regular >= 2)?;
        let passed = now.saturating_duration_since(last).as_nanos() / period.as_nanos();
        // The mode's rate is rounded, so do not count far ahead.
        (passed < 4).then(|| last + period * passed as u32)
    }

    pub fn started(&mut self, now: Instant, period: Duration) {
        self.started = Some(now);
        // Output that came too late for this refresh says nothing about the slack.
        self.aim = self.flipped.map(|at| at + period).filter(|at| now + self.cost + self.slack / 2 < *at);
    }

    pub fn submitted(&mut self, now: Instant, period: Duration) {
        let Some(started) = self.started.take() else { return };
        // Frames this slow are drawn at once anyway. Counting all of a rare
        // stall would keep that up for seconds.
        let cost = (now - started).min(period / 2);
        // Follow a slow frame at once and forget it over about a second.
        // Lost refreshes are easier to see than a little more delay.
        self.cost = cost.max((self.cost * 63 + cost) / 64);
    }

    pub fn flipped(&mut self, at: Instant, period: Duration) {
        let interval = self.flipped.replace(at).map(|last| at.saturating_duration_since(last));
        // Virtual displays may finish flips without waiting for a refresh.
        let one = interval.is_some_and(|i| i > period * 9 / 10 && i < period * 11 / 10);
        self.pause = self.pause.saturating_sub(1);
        // An aim belongs to one frame, even while misses are not counted.
        let aim = self.aim.take();
        if self.steady >= 3 && self.pause == 0 && aim.is_some_and(|aim| at > aim + period / 2) {
            self.slack = (self.slack * 2).min(period);
            self.pause = 30;
        } else {
            // Give the time back slowly. A GPU that finishes late would
            // otherwise miss a refresh every few seconds.
            self.slack = self.slack.saturating_sub(Duration::from_micros(1)).max(MIN_SLACK);
        }
        self.steady = if one { self.steady + 1 } else { 0 };
        if let Some(interval) = interval.filter(|i| *i < period * 4) {
            let periods = interval.as_secs_f64() / period.as_secs_f64();
            let whole = periods > 0.5 && (periods - periods.round()).abs() < 0.1;
            self.regular = if whole { self.regular + 1 } else { 0 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Pacing {
        fn wait(&self, now: Instant, period: Duration) -> Option<Instant> {
            self.start(now, period).filter(|at| now < *at)
        }
    }

    const PERIOD: Duration = Duration::from_micros(16_667);

    fn ms(ms: f64) -> Duration { Duration::from_secs_f64(ms / 1000.0) }

    /// Draw frames back to back. Each takes `cost` and lands on a refresh.
    fn run(pacing: &mut Pacing, start: Instant, frames: u32, cost: Duration) -> Instant {
        run_with_gpu(pacing, start, frames, cost, Duration::ZERO)
    }

    /// The same with a GPU that finishes `gpu` after the frame was submitted.
    fn run_with_gpu(pacing: &mut Pacing, start: Instant, frames: u32, cost: Duration, gpu: Duration) -> Instant {
        let mut now = start;
        for _ in 0..frames {
            if let Some(at) = pacing.wait(now, PERIOD) { now = at; }
            pacing.started(now, PERIOD);
            now += cost;
            pacing.submitted(now, PERIOD);
            now += gpu;
            let refresh = PERIOD.as_nanos();
            let passed = (now - start).as_nanos();
            now = start + Duration::from_nanos((passed.div_ceil(refresh) * refresh) as u64);
            pacing.flipped(now, PERIOD);
        }
        now
    }

    #[test]
    fn a_flip_without_a_drawn_frame_is_not_measured_against_an_old_aim() {
        let mut pacing = Pacing::default();
        let now = run(&mut pacing, Instant::now(), 4, ms(2.0));
        pacing.flipped(now + PERIOD, PERIOD);
        assert_eq!((pacing.pause, pacing.slack), (0, MIN_SLACK));
    }

    #[test]
    fn only_continuous_frames_wait_for_the_refresh() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        assert!(pacing.wait(start, PERIOD).is_none());
        let now = run(&mut pacing, start, 8, ms(2.0));
        assert_eq!(now, start + PERIOD * 8);
        let at = pacing.wait(now + ms(0.1), PERIOD).unwrap();
        assert!(at > now + ms(12.0) && at < now + PERIOD - ms(3.0));
        // A change after a pause is drawn at once.
        assert!(pacing.wait(now + PERIOD + ms(0.1), PERIOD).is_none());
    }

    #[test]
    fn slow_frames_and_displays_without_a_refresh_do_not_wait() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        let now = run(&mut pacing, start, 8, ms(8.0));
        assert!(pacing.wait(now, PERIOD).is_none());
        let mut pacing = Pacing::default();
        for i in 1..10 {
            let now = start + ms(3.0 * i as f64);
            pacing.started(now - ms(2.0), PERIOD);
            pacing.submitted(now - ms(1.0), PERIOD);
            pacing.flipped(now, PERIOD);
            assert!(pacing.wait(now, PERIOD).is_none());
        }
    }

    #[test]
    fn a_missed_refresh_stops_waiting_for_a_while() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        let now = run(&mut pacing, start, 8, ms(2.0));
        let at = pacing.wait(now, PERIOD).unwrap();
        pacing.started(at, PERIOD);
        pacing.submitted(at + ms(2.0), PERIOD);
        // The GPU finished after the refresh this frame was meant for.
        pacing.flipped(now + PERIOD * 2, PERIOD);
        let now = run(&mut pacing, now + PERIOD * 2, 20, ms(2.0));
        assert!(pacing.wait(now, PERIOD).is_none());
        let now = run(&mut pacing, now, 20, ms(2.0));
        assert!(pacing.wait(now, PERIOD).unwrap() < now + PERIOD - ms(4.0));
    }

    #[test]
    fn varying_costs_do_not_lose_refreshes() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        let mut now = start;
        // Every tenth frame takes twice as long as the others.
        for i in 0..600 { now = run(&mut pacing, now, 1, ms(if i % 10 == 9 { 7.0 } else { 3.5 })); }
        assert!(now - start <= PERIOD * 602, "{:?}", (now - start).as_secs_f64() / PERIOD.as_secs_f64());
    }

    #[test]
    fn output_just_before_a_refresh_is_not_a_miss() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        let mut now = run(&mut pacing, start, 8, ms(2.0));
        for _ in 0..5 {
            now += PERIOD - ms(1.0);
            pacing.started(now, PERIOD);
            pacing.submitted(now + ms(2.0), PERIOD);
            now += PERIOD + ms(1.0);
            pacing.flipped(now, PERIOD);
            now = run(&mut pacing, now, 4, ms(2.0));
        }
        assert!(pacing.wait(now, PERIOD).unwrap() > now + ms(12.0));
    }

    #[test]
    fn a_rare_stall_is_forgotten_soon() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        let now = run(&mut pacing, start, 60, ms(2.0));
        let now = run(&mut pacing, now, 1, ms(400.0));
        let now = run(&mut pacing, now, 60, ms(2.0));
        assert!(pacing.wait(now, PERIOD).unwrap() > now + ms(8.0));
    }

    #[test]
    fn a_gpu_that_finishes_late_rarely_misses_a_refresh() {
        for gpu in [1.0, 3.0, 6.0, 9.0, 13.0] {
            let start = Instant::now();
            let now = run_with_gpu(&mut Pacing::default(), start, 6000, ms(1.0), ms(gpu));
            let missed = ((now - start).as_secs_f64() / PERIOD.as_secs_f64()).round() as u32 - 6000;
            assert!(missed <= 6, "{gpu} ms: {missed}");
        }
    }

    #[test]
    fn refreshes_are_known_only_on_a_regular_display() {
        let (mut pacing, start) = (Pacing::default(), Instant::now());
        for i in [1, 2, 4] { pacing.flipped(start + PERIOD * i, PERIOD); }
        let last = start + PERIOD * 4;
        assert_eq!(pacing.refresh(last + ms(2.0), PERIOD), Some(last));
        assert_eq!(pacing.refresh(last + PERIOD * 2 + ms(2.0), PERIOD), Some(last + PERIOD * 2));
        // The event can arrive before the time it reports.
        assert_eq!(pacing.refresh(last - ms(1.0), PERIOD), Some(last));
        assert_eq!(pacing.refresh(last + PERIOD * 5, PERIOD), None);
        // A pause says nothing. A virtual display that flips at once does.
        pacing.flipped(last + ms(500.0), PERIOD);
        assert!(pacing.refresh(last + ms(501.0), PERIOD).is_some());
        pacing.flipped(last + ms(507.0), PERIOD);
        assert!(pacing.refresh(last + ms(508.0), PERIOD).is_none());
    }
}
