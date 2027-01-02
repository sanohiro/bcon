//! Opt-in timing of input latency and frame stages (`BCON_LATENCY=1`).
//!
//! Follows the first key of a burst through each stage until the frame that
//! shows the next visible change completes its page flip:
//!
//! - queue:  libinput event timestamp -> bcon handles the key
//! - send:   handled -> bytes written to the PTY (includes the IME round trip)
//! - echo:   written -> first visible output (can include background images)
//! - wait:   echo arrived -> frame rendering starts
//! - render: CPU work for the frame, up to eglSwapBuffers
//! - swap:   eglSwapBuffers + buffer lock + page flip submission
//! - flip:   submission -> page flip completion event
//!
//! Every 5 seconds the render/swap/flip times of all frames are summarized.
//! Disabled, every call is a thread-local flag check.

use std::cell::RefCell;
use std::time::{Duration, Instant};

const SUMMARY_INTERVAL: Duration = Duration::from_secs(5);
/// A key whose echo has not arrived by then is dropped (consumed key, no echo).
const ECHO_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Stat {
    count: u32,
    sum: Duration,
    max: Duration,
}

impl Stat {
    fn add(&mut self, d: Duration) {
        self.count += 1;
        self.sum += d;
        self.max = self.max.max(d);
    }

    fn take(&mut self) -> String {
        let s = std::mem::take(self);
        if s.count == 0 {
            return "-".into();
        }
        format!("avg {:.2} max {:.2}", ms(s.sum / s.count), ms(s.max))
    }
}

#[derive(Default)]
struct Key {
    /// Kernel-to-handling delay, when the event carried a timestamp.
    queue: Option<Duration>,
    handled: Option<Instant>,
    sent: Option<Instant>,
    echo: Option<Instant>,
    pty_bytes: usize,
}

#[derive(Default)]
struct Tracker {
    key: Key,
    video: [Duration; 5],
    submitted_video: [Duration; 5],
    frame_start: Option<Instant>,
    rendered: Option<Instant>,
    presented: Option<Instant>,
    /// The frame being drawn shows the echo of the tracked key.
    frame_has_echo: bool,
    render: Stat,
    swap: Stat,
    flip: Stat,
    total: Stat,
    last_summary: Option<Instant>,
}

thread_local! {
    static VIDEO: bool = std::env::var_os("BCON_VIDEO_TIMING").is_some_and(|v| v != "0");
    static TRACKER: Option<RefCell<Tracker>> = std::env::var_os("BCON_LATENCY")
        .is_some_and(|v| v != "0")
        .then(RefCell::default)
        .or_else(|| VIDEO.with(|v| v.then(RefCell::default)));
}

fn with(f: impl FnOnce(&mut Tracker, Instant)) {
    TRACKER.with(|t| {
        if let Some(t) = t {
            f(&mut t.borrow_mut(), Instant::now());
        }
    });
}

#[derive(Clone, Copy)]
pub enum VideoStage { Read, Decode, Convert, Upload, Preupload }

/// Measure CPU-side call durations only. GL submission may defer GPU work.
#[inline]
pub fn video<T>(stage: VideoStage, f: impl FnOnce() -> T) -> T {
    if !VIDEO.with(|v| *v) {
        return f();
    }
    let start = Instant::now();
    let result = f();
    with(|t, now| t.video[stage as usize] += now - start);
    result
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// CLOCK_MONOTONIC in microseconds, the clock libinput timestamps use.
pub(crate) fn monotonic_usec() -> Option<u64> {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid, writable timespec for the duration of the call.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0;
    ok.then(|| ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000)
}

/// A key press is about to be dispatched to the focused pane.
/// `time_usec` is the libinput event time, 0 for synthesized repeats.
pub fn key(time_usec: u64) {
    with(|t, now| {
        let stale = t.key.handled.is_some_and(|at| now - at > ECHO_TIMEOUT);
        if t.key.handled.is_some() && !stale {
            return; // keep following the first key of a burst
        }
        let queue = (time_usec > 0)
            .then(monotonic_usec)
            .flatten()
            .map(|now| Duration::from_micros(now.saturating_sub(time_usec)));
        t.key = Key { queue, handled: Some(now), ..Key::default() };
        t.frame_has_echo = false;
    });
}

/// Key bytes were written to a PTY.
pub fn sent() {
    with(|t, now| {
        if t.key.handled.is_some() && t.key.sent.is_none() {
            t.key.sent = Some(now);
        }
    });
}

/// Count parsed bytes, including the batch that first changes the grid.
pub fn focused_bytes(bytes: usize) {
    TRACKER.with(|tracker| {
        if let Some(tracker) = tracker {
            let key = &mut tracker.borrow_mut().key;
            if key.sent.is_some() && key.echo.is_none() {
                key.pty_bytes += bytes;
            }
        }
    });
}

/// Output arrived from the focused pane.
pub fn output() {
    with(|t, now| {
        if t.key.sent.is_some() && t.key.echo.is_none() {
            t.key.echo = Some(now);
        }
    });
}

pub fn frame_start() {
    with(|t, now| {
        t.frame_start = Some(now);
        t.rendered = None;
        t.presented = None;
        t.frame_has_echo = t.key.echo.is_some();
    });
}

/// CPU rendering is done; eglSwapBuffers is next.
pub fn rendered() {
    with(|t, now| t.rendered = Some(now));
}

/// The frame was submitted. `completed` when no flip event will follow
/// (synchronous modeset).
pub fn presented(completed: bool) {
    with(|t, now| {
        t.presented = Some(now);
        // PTY reads while the page flip is pending belong to the next frame.
        t.submitted_video = std::mem::take(&mut t.video);
    });
    if completed {
        flip_done();
    }
}

thread_local! {
    static TRACE: bool = std::env::var_os("BCON_FRAME_TIMING").as_deref() == Some("1".as_ref());
}

/// Keep the raw KMS timestamp separate from monotonic dispatch time.
/// Some virtual drivers report zero for every sequence number.
pub fn drm_flip(sequence: u32, timestamp: Duration) {
    startup_mark("flip_event");
    if TRACE.with(|enabled| *enabled) {
        if let Some(now) = monotonic_usec() {
            eprintln!("BCON_DRM_FLIP {sequence} {} {now}", timestamp.as_micros());
        }
    }
}

/// The submitted frame is on screen.
pub fn flip_done() {
    if TRACE.with(|enabled| *enabled) {
        if let Some(ts) = monotonic_usec() { eprintln!("BCON_FRAME_US {ts}"); }
    }
    with(|t, now| {
        let (Some(start), Some(rendered), Some(presented)) = (t.frame_start, t.rendered, t.presented) else {
            return;
        };
        t.frame_start = None;
        t.render.add(rendered - start);
        t.swap.add(presented - rendered);
        t.flip.add(now - presented);
        let [read, decode, convert, upload, preupload] = t.submitted_video;
        if !upload.is_zero() {
            log::info!(
                "video timing us: read={} decode={} convert={} upload={} preupload={} render={} swap={} flip={}",
                read.as_micros(), decode.as_micros(), convert.as_micros(), upload.as_micros(),
                preupload.as_micros(),
                (rendered - start).as_micros(), (presented - rendered).as_micros(),
                (now - presented).as_micros(),
            );
        }

        if t.frame_has_echo {
            let key = std::mem::take(&mut t.key);
            t.frame_has_echo = false;
            if let (Some(handled), Some(sent), Some(echo)) = (key.handled, key.sent, key.echo) {
                let total = now - handled + key.queue.unwrap_or_default();
                t.total.add(total);
                log::info!("latency: focused PTY bytes {}", key.pty_bytes);
                log::info!(
                    "latency: total {:.2} ms = queue {} + send {:.2} + echo {:.2} + wait {:.2} + render {:.2} + swap {:.2} + flip {:.2}",
                    ms(total),
                    key.queue.map_or("?".into(), |q| format!("{:.2}", ms(q))),
                    ms(sent - handled),
                    ms(echo - sent),
                    ms(start - echo),
                    ms(rendered - start),
                    ms(presented - rendered),
                    ms(now - presented),
                );
            }
        }

        let since = *t.last_summary.get_or_insert(now);
        if now - since >= SUMMARY_INTERVAL {
            t.last_summary = Some(now);
            let frames = t.render.count;
            log::info!(
                "latency summary: {frames} frames, render {} | swap {} | flip {} | key total {}",
                t.render.take(),
                t.swap.take(),
                t.flip.take(),
                t.total.take(),
            );
        }
    });
}

// Keep nested initialization markers local to their thread. Workers transfer
// their buffers at join. No clock reads or allocation with tracing disabled.
pub type Marks = Vec<(std::borrow::Cow<'static, str>, u128)>;
thread_local! {
    static STAGES: RefCell<Option<(Instant, Marks)>> = const { RefCell::new(None) };
}

pub fn startup_mark(stage: &'static str) {
    STAGES.with(|slot| {
        if let Some((start, marks)) = slot.borrow_mut().as_mut() {
            // Repeated attempts (e.g. mode fallback) keep the first timestamp.
            if !marks.iter().any(|(key, _)| key == &stage) {
                marks.push((stage.into(), start.elapsed().as_micros()));
            }
        }
    });
}

/// Time the first open of each evdev node, including any libseat round trip.
/// Store only the event number. Device names can vary across boots.
pub fn input_open<T>(path: &std::path::Path, open: impl FnOnce() -> T) -> T {
    let clock = STAGES.with(|slot| slot.borrow().as_ref().map(|t| t.0));
    let Some(clock) = clock else { return open() };
    let begin = clock.elapsed().as_micros();
    let result = open();
    let end = clock.elapsed().as_micros();
    if let Some(event) = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("event"))
        .and_then(|s| s.parse::<u32>().ok())
    {
        STAGES.with(|slot| {
            let mut trace = slot.borrow_mut();
            let Some((_, marks)) = trace.as_mut() else {
                return;
            };
            let key = format!("event{event}_start");
            if !marks.iter().any(|(name, _)| name == &key) {
                marks.push((key.into(), begin));
                marks.push((format!("event{event}_open").into(), end));
            }
        });
    }
    result
}

fn collect(start: Instant) {
    STAGES.with(|slot| *slot.borrow_mut() = Some((start, Vec::with_capacity(96))));
}

fn take_marks() -> Marks {
    STAGES.with(|slot| slot.take().unwrap().1)
}

fn print_marks(mut marks: Marks) {
    marks.sort_by_key(|&(_, us)| us);
    for (stage, elapsed) in marks {
        eprintln!("BCON_STARTUP_US {stage} {elapsed}");
    }
}

pub struct Startup {
    trace: Option<(Instant, u64)>,
    traced: bool,
}

pub fn timed<T>(
    clock: Option<Instant>,
    begin: &'static str,
    end: &'static str,
    f: impl FnOnce() -> T,
) -> (T, Marks) {
    let Some(start) = clock else {
        return (f(), Vec::new());
    };
    collect(start);
    startup_mark(begin);
    let value = f();
    startup_mark(end);
    (value, take_marks())
}

impl Startup {
    pub fn clock(&self) -> Option<Instant> {
        self.trace.map(|(start, _)| start)
    }

    pub fn merge(&self, worker: Marks) {
        if self.trace.is_none() {
            // The input devices may be ready only after the first frame.
            if self.traced { print_marks(worker); }
        } else {
            STAGES.with(|slot| {
                let mut trace = slot.borrow_mut();
                let marks = &mut trace.as_mut().unwrap().1;
                // The main font may have already initialized Fontconfig.
                for (stage, us) in worker {
                    if !marks.iter().any(|(key, _)| key == &stage) {
                        marks.push((stage, us));
                    }
                }
            });
        }
    }

    pub fn new() -> Self {
        let traced = std::env::var_os("BCON_STARTUP_TIMING").as_deref() == Some("1".as_ref());
        let trace = traced.then(|| {
            let start = Instant::now();
            let epoch = monotonic_usec().unwrap_or_default();
            collect(start);
            (start, epoch)
        });
        Self { trace, traced }
    }

    pub fn mark(&self, stage: &'static str) {
        if self.trace.is_some() {
            startup_mark(stage);
        }
    }

    pub fn finish(&mut self) {
        if let Some((start, epoch)) = self.trace.take() {
            let end = start.elapsed().as_micros();
            eprintln!("BCON_MAIN_MONOTONIC_US {epoch}");
            print_marks(take_marks());
            eprintln!("BCON_STARTUP_US retired {end}");
        }
    }
}

#[test]
fn startup_workers_share_epoch_and_keep_first_marker() {
    let start = Instant::now();
    collect(start);
    let mut trace = Startup { trace: Some((start, 0)), traced: true };
    trace.mark("main");
    let (_, marks) = std::thread::spawn(move || {
        timed(Some(start), "begin", "end", || {
            startup_mark("nested");
            startup_mark("nested");
        })
    })
    .join()
    .unwrap();
    trace.merge(marks);
    trace.mark("nested");
    STAGES.with(|slot| {
        let data = slot.borrow();
        let marks = &data.as_ref().unwrap().1;
        assert_eq!(
            marks.iter().map(|m| m.0.as_ref()).collect::<Vec<_>>(),
            ["main", "begin", "nested", "end"]
        );
        assert!(marks.windows(2).all(|pair| pair[0].1 <= pair[1].1));
    });
    trace.finish();
    trace.mark("later");
    STAGES.with(|slot| assert!(slot.borrow().is_none()));
    let (value, marks) = timed(None, "start", "end", || 42);
    assert_eq!(value, 42);
    assert!(marks.is_empty());
}

#[test]
fn startup_input_open_preserves_result_and_records_each_node_once() {
    use std::path::Path;
    collect(Instant::now());
    let node = Path::new("/dev/input/event23");
    assert_eq!(input_open(node, || Err::<(), _>(42)), Err(42));
    assert_eq!(input_open(node, || 7), 7);
    input_open(Path::new("/dev/dri/card0"), || ());
    let marks = take_marks();
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[0].0, "event23_start");
    assert_eq!(marks[1].0, "event23_open");
    assert!(marks[0].1 <= marks[1].1);
    assert_eq!(input_open(node, || 5), 5);
}
