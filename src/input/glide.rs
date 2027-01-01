//! History motion between input events: following fingers on the touchpad,
//! coasting after they have left, and half-page steps.
//!
//! Distances are in rows and positive values move towards the live screen.
//! Positions follow elapsed time, so late frames do not change where a
//! motion ends. Motion without fingers ends on a whole row.
use crate::pane::PaneId;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Recent positions along one axis, with times in microseconds.
#[derive(Default)]
pub struct Trail {
    recent: VecDeque<(u64, f64)>,
    position: f64,
    /// Distance covered in both directions.
    travel: f64,
}

impl Trail {
    pub fn push(&mut self, time: u64, delta: f64) {
        self.position += delta;
        self.travel += delta.abs();
        self.recent.push_back((time, self.position));
        self.forget(time);
    }

    fn forget(&mut self, now: u64) {
        while self.recent.front().is_some_and(|(at, _)| now.saturating_sub(*at) > 150_000) {
            self.recent.pop_front();
        }
    }

    /// Average speed per second over the last 150 ms. A pause counts.
    pub fn average(&mut self, now: u64) -> f64 {
        self.forget(now);
        self.since(self.recent.front().copied(), now)
    }

    /// Speed per second when the fingers left, and the time since they last
    /// moved. Resting before lifting them means the motion should not go on.
    pub fn release(&self, now: u64) -> Option<(f64, Duration)> {
        let &(last, _) = self.recent.back()?;
        let rest = now.saturating_sub(last);
        if rest > 50_000 || self.travel < 10.0 { return None; }
        let from = self.recent.iter().find(|(at, _)| last.saturating_sub(*at) <= 80_000).copied();
        Some((self.since(from, last), Duration::from_micros(rest)))
    }

    fn since(&self, from: Option<(u64, f64)>, now: u64) -> f64 {
        match from {
            Some((at, position)) if now > at => (self.position - position) / (now - at) as f64 * 1e6,
            _ => 0.0,
        }
    }
}

/// Chromium's touchpad fling (ui/events/gestures/fling_curve.cc), in libinput
/// units and seconds. The constant part ends it within a second or so, where
/// a pure exponential would creep through the last row.
mod curve {
    const ALPHA: f64 = 5707.62;
    const BETA: f64 = 172.0;
    const GAMMA: f64 = 3.7;

    pub fn position(t: f64) -> f64 {
        ALPHA - ALPHA * (-GAMMA * t).exp() - BETA * t
    }

    pub fn speed(t: f64) -> f64 {
        ALPHA * GAMMA * (-GAMMA * t).exp() - BETA
    }

    pub fn time_at(speed: f64) -> f64 {
        -((speed.min(ALPHA * GAMMA - BETA) + BETA) / (ALPHA * GAMMA)).ln() / GAMMA
    }
}

/// libinput reports 15 units for what a wheel notch covers. bcon scrolls
/// one row per 15 units of finger motion.
const UNITS_PER_ROW: f64 = 15.0;

enum Shape {
    /// Enter the curve at `from` seconds and stretch both axes by `scale`,
    /// which keeps the speed at the start and moves the end to a row.
    Fling { from: f64, scale: f64 },
    /// Close a gap quickly, slowing towards the end.
    Settle,
    /// Let the eye follow a jump asked for by a key.
    Page,
    /// The last two reports of moving fingers, with the rows covered.
    Follow { from: Option<(Instant, f64)>, to: (Instant, f64) },
}

/// Fingers that report less often are followed report by report.
const REPORT_GAP: Duration = Duration::from_millis(24);

pub struct Glide {
    pub pane: PaneId,
    /// The scroll that started it.
    pub stream: u64,
    /// Where the pointer was. Moving it away ends the motion.
    pub pointer: (f64, f64),
    start: Instant,
    duration: Duration,
    distance: f64,
    moved: f64,
    shape: Shape,
    /// Time of the last frame, and how far the frames are from a refresh.
    last: Option<Instant>,
    phase: Option<Duration>,
}

impl Glide {
    /// Continue at `speed` rows per second. `clipped` is the hidden part of
    /// the top row. Slow motion only settles on the nearest row.
    pub fn new(pane: PaneId, stream: u64, pointer: (f64, f64), speed: f64, clipped: f64, start: Instant) -> Option<Self> {
        let from = curve::time_at(speed.abs() * UNITS_PER_ROW);
        let end = curve::time_at(0.0);
        let natural = (curve::position(end) - curve::position(from)) / UNITS_PER_ROW * speed.signum();
        let fling = natural.is_finite() && natural.abs() >= 0.5;
        let distance = (clipped + if fling { natural } else { 0.0 }).round() - clipped;
        if distance.abs() < 1e-9 { return None; }
        let (shape, seconds) = if fling {
            let scale = distance / natural;
            (Shape::Fling { from, scale }, (end - from) * scale)
        } else {
            (Shape::Settle, 0.1)
        };
        Some(Self { pane, stream, pointer, start, duration: Duration::from_secs_f64(seconds), distance, moved: 0.0, shape, last: None, phase: None })
    }

    /// Complete the clipped row in the direction of the last motion. A wheel
    /// does not report when it stops, so `start` lies after a short wait.
    pub fn align(pane: PaneId, stream: u64, pointer: (f64, f64), direction: f64, clipped: f64, start: Instant) -> Self {
        Self { pane, stream, pointer, start, duration: Duration::from_millis(100),
            distance: if direction > 0.0 { 1.0 - clipped } else { -clipped }, moved: 0.0, shape: Shape::Settle, last: None, phase: None }
    }

    /// Move by whole rows, plus what is `left` of an earlier step. Holding
    /// the key then runs smoothly and stops at the last row asked for.
    pub fn page(pane: PaneId, pointer: (f64, f64), rows: f64, left: f64, start: Instant) -> Self {
        Self { pane, stream: 0, pointer, start, duration: Duration::from_millis(150),
            distance: rows + left, moved: 0.0, shape: Shape::Page, last: None, phase: None }
    }

    /// Follow fingers that moved by `rows`.
    pub fn follow(pane: PaneId, stream: u64, pointer: (f64, f64), rows: f64, at: Instant) -> Self {
        Self { pane, stream, pointer, start: at, duration: Duration::ZERO, distance: rows, moved: 0.0,
            shape: Shape::Follow { from: None, to: (at, rows) }, last: None, phase: None }
    }

    /// Add a report to a motion that follows fingers.
    pub fn report(&mut self, rows: f64, at: Instant) -> bool {
        let Shape::Follow { from, to } = &mut self.shape else { return false };
        // Some pads split a movement into events with the same time.
        if at > to.0 { *from = Some(*to); }
        self.distance += rows;
        *to = (at.max(to.0), self.distance);
        true
    }

    /// Rows that fingers covered before they left, but no frame has shown.
    pub fn unshown(&self) -> f64 {
        match self.shape {
            Shape::Follow { .. } => self.forward(self.distance - self.moved),
            _ => 0.0,
        }
    }

    /// Reports come every 7 to 11 ms, so some frames get one more than
    /// others. Show where the fingers were half a report before the frame.
    /// The latest report is that old on average, so this adds no delay.
    fn finger_position(&self, now: Instant) -> Option<f64> {
        let Shape::Follow { from: Some(from), to } = self.shape else { return None };
        let gap = (to.0 - from.0).as_secs_f64();
        let age = now.saturating_duration_since(from.0).as_secs_f64() / gap;
        (gap < REPORT_GAP.as_secs_f64() && age < 2.5)
            .then(|| from.1 + (to.1 - from.1) * (age - 0.5).clamp(0.0, 1.5))
    }

    /// Fingers that stop may already be passed. Do not go back for that.
    fn forward(&self, step: f64) -> f64 {
        match self.shape {
            Shape::Follow { from: Some(from), to } if step * (to.1 - from.1) < 0.0 => 0.0,
            _ => step,
        }
    }

    /// Rows still ahead of a half-page step.
    pub fn left(&self) -> Option<f64> {
        matches!(self.shape, Shape::Page).then_some(self.distance - self.moved)
    }

    /// A hand on the pad stops this motion.
    pub fn coasts(&self) -> bool { matches!(self.shape, Shape::Fling { .. } | Shape::Settle) }

    fn elapsed(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.start).min(self.duration).as_secs_f64()
    }

    pub fn finished(&self, now: Instant) -> bool {
        // Keep the speed for the next report.
        if let Shape::Follow { to, .. } = self.shape { return now.saturating_duration_since(to.0) >= REPORT_GAP * 2; }
        now.saturating_duration_since(self.start) >= self.duration
    }

    /// The time a frame drawn at `now` should show. Frames start a varying
    /// time after a refresh but are seen at even intervals, so keep the
    /// distance to the `refresh` that the first one had.
    pub fn frame_time(&mut self, now: Instant, refresh: Option<Instant>) -> Instant {
        let at = match refresh {
            Some(refresh) if matches!(self.shape, Shape::Follow { .. }) => refresh,
            Some(refresh) => refresh + *self.phase.get_or_insert(now.saturating_duration_since(refresh)),
            None => now,
        };
        *self.last.insert(self.last.map_or(at, |last| last.max(at)))
    }

    /// Rows to move for a frame that shows the time `now`.
    pub fn advance(&mut self, now: Instant) -> f64 {
        let position = if self.finished(now) { self.distance } else {
            let elapsed = self.elapsed(now);
            match self.shape {
                Shape::Fling { from, scale } => {
                    let units = curve::position(from + elapsed / scale) - curve::position(from);
                    units / UNITS_PER_ROW * scale * self.distance.signum()
                }
                Shape::Settle | Shape::Page => {
                    let left = 1.0 - elapsed / self.duration.as_secs_f64();
                    self.distance * (1.0 - left.powi(3))
                }
                Shape::Follow { .. } => self.finger_position(now).unwrap_or(self.distance),
            }
        };
        let step = self.forward(position - self.moved);
        self.moved += step;
        step
    }

    /// The speed and time to remember when fingers stop this motion.
    pub fn caught(&self, now: Instant) -> Option<(f64, Instant)> {
        Some(self.speed(now)).filter(|speed| *speed != 0.0).map(|speed| (speed, now))
    }

    /// Current speed in rows per second. Zero while settling.
    fn speed(&self, now: Instant) -> f64 {
        match self.shape {
            Shape::Fling { from, scale } if !self.finished(now) =>
                curve::speed(from + self.elapsed(now) / scale) / UNITS_PER_ROW * self.distance.signum(),
            _ => 0.0,
        }
    }
}

/// A flick shortly after catching a motion adds to it, as in GTK and
/// Chromium. Long histories would otherwise need many equal flicks.
pub fn boost(speed: f64, caught: Option<(f64, Instant)>, now: Instant) -> f64 {
    match caught {
        Some((old, at)) if old * speed > 0.0 && speed.abs() * 3.0 >= old.abs()
            && now.saturating_duration_since(at) < Duration::from_millis(400) => speed + old,
        _ => speed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps of 60 Hz frames while reports of one row come every 8 ms.
    fn follow(lift: usize, frames: u32) -> (Glide, Vec<f64>) {
        let (start, ms) = (Instant::now(), |ms: f64| Duration::from_secs_f64(ms / 1000.0));
        let mut glide = Glide::follow(PANE, 1, (0., 0.), 1.0, start);
        let (mut reports, mut steps) = (1, vec![]);
        for frame in 0..frames {
            let now = start + ms(5.0) + Duration::from_micros(16_667) * frame;
            while reports < lift && start + ms(8.0) * reports as u32 <= now {
                assert!(glide.report(1.0, start + ms(8.0) * reports as u32));
                reports += 1;
            }
            steps.push(glide.advance(now));
        }
        (glide, steps)
    }

    #[test]
    fn fingers_move_the_view_evenly_between_reports() {
        let (_, steps) = follow(usize::MAX, 60);
        // The first report is shown at once.
        assert_eq!(steps[0], 1.0);
        assert!(steps[2..].iter().all(|step| (step - 16.667 / 8.0).abs() < 0.01), "{steps:?}");
        // No further behind than the latest report is on average.
        let shown: f64 = steps.iter().sum();
        assert!((shown - (1.0 + (5.0 + 16.667 * 59.0) / 8.0 - 0.5)).abs() < 0.01, "{shown}");
    }

    #[test]
    fn fingers_that_stop_do_not_bounce_the_view() {
        for lift in 20..40 {
            let (glide, steps) = follow(lift, 40);
            assert!(steps.iter().all(|step| *step >= 0.0), "{steps:?}");
            let shown: f64 = steps.iter().sum();
            assert!((0.0..=0.5 + 1e-9).contains(&(shown - lift as f64)), "{lift} reports, {shown} rows");
            assert_eq!(glide.unshown(), 0.0);
        }
        // Lifting right after a report leaves rows for the coasting to show.
        let (mut glide, steps) = follow(15, 10);
        assert!(glide.report(1.0, Instant::now() + Duration::from_secs(1)));
        assert!((glide.unshown() - (16.0 - steps.iter().sum::<f64>())).abs() < 1e-9);
    }

    #[test]
    fn slow_reports_and_sudden_turns_are_followed() {
        let (start, gap) = (Instant::now(), Duration::from_millis(40));
        let mut glide = Glide::follow(PANE, 1, (0., 0.), 1.0, start);
        assert_eq!(glide.advance(start), 1.0);
        assert!(glide.report(1.0, start + gap));
        assert_eq!(glide.advance(start + gap), 1.0);
        for i in 1..9 { assert!(glide.report(-1.0, start + gap + Duration::from_millis(8) * i)); }
        let end = start + gap + Duration::from_millis(8 * 8 + 30);
        assert_eq!(glide.advance(end), -8.0);
        assert!(!glide.finished(end) && glide.finished(end + Duration::from_millis(20)));
    }

    #[test]
    fn coasting_ignores_when_in_a_refresh_a_frame_starts() {
        let (start, period) = (Instant::now(), Duration::from_micros(16_667));
        let mut glide = Glide::new(PANE, 1, (0., 0.), 60.0, 0.0, start).unwrap();
        let times: Vec<_> = (0..20).map(|i| {
            let refresh = start + period * i;
            glide.frame_time(refresh + Duration::from_micros(300 + 700 * u64::from(i % 4)), Some(refresh))
        }).collect();
        assert!(times.windows(2).all(|t| t[1] - t[0] == period));
        // Losing the refresh must not turn time back.
        assert!(glide.frame_time(times[19] - period / 2, None) == times[19]);
    }

    const PANE: PaneId = PaneId(1);

    fn run(speed: f64, clipped: f64, frame_ms: u64) -> (Vec<f64>, Duration) {
        let start = Instant::now();
        let mut glide = Glide::new(PANE, 1, (0., 0.), speed, clipped, start).unwrap();
        let (mut steps, mut now) = (Vec::new(), start);
        while !glide.finished(now) {
            now += Duration::from_millis(frame_ms);
            steps.push(glide.advance(now));
        }
        (steps, glide.duration)
    }

    #[test]
    fn flings_keep_their_speed_slow_down_steadily_and_end_on_a_row() {
        for speed in [8.0, 20.0, 60.0, 150.0, 2000.0] {
            for clipped in [0.0, 0.3, 0.9] {
                for sign in [1.0, -1.0] {
                    let (steps, duration) = run(speed * sign, clipped, 8);
                    let moved: f64 = steps.iter().sum();
                    assert!((clipped + moved - (clipped + moved).round()).abs() < 1e-9);
                    // No reversal, no acceleration and no jump at the end.
                    // The last frame can cover less than a full interval.
                    assert!(steps.iter().all(|s| s * sign >= 0.0));
                    assert!(steps.windows(2).all(|s| s[1].abs() <= s[0].abs() + 1e-9), "{speed} {clipped} {steps:?}");
                    let first = steps[0] / 0.008;
                    assert!((first / (speed.min(1384.0) * sign) - 1.0).abs() < 0.2, "{speed} {first}");
                    assert!(duration < Duration::from_millis(1700), "{speed} {duration:?}");
                    // Frame times do not change where it ends.
                    let slow: f64 = run(speed * sign, clipped, 45).0.iter().sum();
                    assert!((slow - moved).abs() < 1e-9);
                }
            }
        }
        // A brisk flick covers about a screen in well under a second.
        let (steps, duration) = run(150.0, 0.0, 8);
        assert_eq!(steps.iter().sum::<f64>().round(), 32.0);
        assert!(duration < Duration::from_millis(720));
    }

    #[test]
    fn slow_releases_settle_on_the_nearest_row() {
        for (speed, clipped, distance) in [(0.0, 0.2, -0.2), (0.0, 0.7, 0.3), (-2.0, 0.7, 0.3)] {
            let (steps, duration) = run(speed, clipped, 8);
            assert!((steps.iter().sum::<f64>() - distance).abs() < 1e-9);
            assert_eq!(duration, Duration::from_millis(100));
        }
        assert!(Glide::new(PANE, 1, (0., 0.), 0.0, 0.0, Instant::now()).is_none());
        assert!(Glide::new(PANE, 1, (0., 0.), f64::NAN, 0.0, Instant::now()).is_none());
    }

    #[test]
    fn a_resting_wheel_waits_and_never_turns_back() {
        let start = Instant::now();
        let rest = start + Duration::from_millis(300);
        for (direction, distance) in [(0.375, 0.625), (-0.375, -0.375)] {
            let mut glide = Glide::align(PANE, 1, (0., 0.), direction, 0.375, rest);
            assert_eq!(glide.advance(start + Duration::from_millis(299)), 0.0);
            assert!(!glide.finished(rest));
            assert_eq!(glide.advance(rest + Duration::from_millis(100)), distance);
            assert!(glide.finished(rest + Duration::from_millis(100)));
        }
    }

    #[test]
    fn repeated_page_steps_reach_the_sum_without_reversing() {
        let start = Instant::now();
        let mut glide = Glide::page(PANE, (0., 0.), 20.0, 0.0, start);
        let mut total = glide.advance(start + Duration::from_millis(16));
        // The first frame already covers a visible part of the way.
        assert!((4.0..10.0).contains(&total));
        for i in 1..6 {
            let now = start + Duration::from_millis(30 * i);
            total += glide.advance(now);
            glide = Glide::page(PANE, (0., 0.), 20.0, glide.left().unwrap(), now);
            let step = glide.advance(now + Duration::from_millis(16));
            assert!(step > 0.0);
            total += step;
        }
        total += glide.advance(start + Duration::from_secs(1));
        assert!((total - 120.0).abs() < 1e-9);
        assert!(Glide::new(PANE, 1, (0., 0.), 60.0, 0.0, start).unwrap().left().is_none());
    }

    #[test]
    fn a_quick_second_flick_adds_the_remaining_speed() {
        let now = Instant::now();
        let caught = |old| Some((old, now));
        let soon = now + Duration::from_millis(200);
        assert_eq!(boost(40.0, caught(60.0), soon), 100.0);
        assert_eq!(boost(-40.0, caught(60.0), soon), -40.0);
        assert_eq!(boost(10.0, caught(60.0), soon), 10.0);
        assert_eq!(boost(40.0, caught(60.0), now + Duration::from_secs(1)), 40.0);
        assert_eq!(boost(40.0, None, now), 40.0);
        let glide = Glide::new(PANE, 1, (0., 0.), 60.0, 0.0, now).unwrap();
        assert!((glide.speed(now) - 60.0).abs() < 1e-6);
        assert!(glide.speed(soon) < 40.0 && glide.speed(soon) > 10.0);
        assert_eq!(glide.speed(now + Duration::from_secs(5)), 0.0);
    }

    #[test]
    fn release_speed_ignores_rests_and_short_touches() {
        let mut trail = Trail::default();
        for i in 0..20 { trail.push(1_000_000 + i * 8_000, 6.0); }
        let last = 1_000_000 + 19 * 8_000;
        let (speed, rest) = trail.release(last + 8_000).unwrap();
        assert!((speed - 750.0).abs() < 1.0 && rest == Duration::from_millis(8));
        assert_eq!(trail.release(last + 60_000), None);
        let mut touch = Trail::default();
        for i in 0..3 { touch.push(1_000_000 + i * 8_000, 3.0); }
        assert_eq!(touch.release(1_020_000), None);
        // Flicking back past the start of the scroll still counts.
        let mut back = Trail::default();
        for i in 0..40 { back.push(1_000_000 + i * 8_000, if i < 20 { 5.0 } else { -5.0 }); }
        assert!((back.release(1_000_000 + 40 * 8_000).unwrap().0 + 625.0).abs() < 1.0);
        assert_eq!(Trail::default().release(0), None);
    }
}
