//! Startup work that runs beside the main thread.
//!
//! Opening a USB mouse takes the kernel over 50 ms each. Fonts, the GPU
//! driver and input devices therefore start as soon as what they need is
//! known, and the first frame waits only for the ones it is drawn with.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{Builder, JoinHandle};
use std::time::Instant;
#[cfg(all(target_os = "linux", feature = "seatd"))]
use std::{cell::RefCell, rc::Rc};

use anyhow::{anyhow, Context, Result};
use log::{info, warn};
use nix::sys::signal::{SigSet, SigmaskHow, Signal};

use crate::config::{Config, FontConfig, KeyboardInputConfig, MouseConfig, TouchpadConfig};
use crate::font::{self, fontconfig::{self, FontData, FontMatch}, freetype::LcdMode};
use crate::gpu::GbmDevice;
use crate::input::{layout, EvdevKeyboard};
use crate::latency::{self, startup_mark, Marks, Startup};
#[cfg(all(target_os = "linux", feature = "seatd"))]
use crate::{session::SeatSession, utils::background::Background};

/// A thread that is joined even when startup fails. A driver must not still
/// be loading while the process exits.
struct Worker<T>(Option<JoinHandle<(T, Marks)>>);

impl<T: Send + 'static> Worker<T> {
    fn spawn(name: &str, clock: Option<Instant>, marks: [&'static str; 2],
             work: impl FnOnce() -> T + Send + 'static) -> Result<Self> {
        // VT switch signals belong to the signalfd that the main thread may
        // create later. New threads inherit the mask of their creator.
        let mut vt = SigSet::empty();
        vt.extend([Signal::SIGUSR1, Signal::SIGUSR2]);
        let mask = vt.thread_swap_mask(SigmaskHow::SIG_BLOCK)?;
        let thread = Builder::new().name(name.into()).spawn(move || latency::timed(clock, marks[0], marks[1], work));
        mask.thread_set_mask()?;
        Ok(Self(Some(thread?)))
    }

    fn join(mut self, startup: &Startup) -> Result<T> {
        let (value, marks) = self.0.take().expect("joined once").join()
            .map_err(|_| anyhow!("Startup thread panicked"))?;
        startup.merge(marks);
        Ok(value)
    }
}

impl<T> Drop for Worker<T> {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() { let _ = thread.join(); }
    }
}

/// Font files for the characters missing from the main font. Only paths and
/// face indices are looked up here. FreeType stays on the main thread.
pub struct Fallbacks {
    pub cjk: Option<FontMatch>,
    pub emoji: Option<(String, u32)>,
    pub symbols: Option<FontMatch>,
}

pub struct Fonts {
    main: mpsc::Receiver<Result<FontData>>,
    worker: Worker<Fallbacks>,
}

impl Fonts {
    pub fn spawn(cfg: &FontConfig, clock: Option<Instant>) -> Result<Self> {
        let cfg = cfg.clone();
        let (tx, main) = mpsc::sync_channel(1);
        let worker = Worker::spawn("font-lookup", clock, ["lookup_start", "fallback_fonts"], move || {
            let _ = tx.send(main_font(&cfg));
            startup_mark("fonts_start");
            fallbacks(&cfg)
        })?;
        Ok(Self { main, worker })
    }

    pub fn main(&self) -> Result<FontData> {
        self.main.recv().context("Font lookup stopped")?
    }

    pub fn fallbacks(self, startup: &Startup) -> Result<Fallbacks> {
        self.worker.join(startup)
    }
}

/// Load the configured font (a file path or family name) or the system
/// monospace font if it cannot be resolved.
fn main_font(cfg: &FontConfig) -> Result<FontData> {
    if cfg.main.is_empty() { return font::atlas::load_system_font(); }
    fontconfig::resolve_font(&cfg.main).or_else(|e| {
        warn!("Cannot load configured font {}: {e}", cfg.main);
        font::atlas::load_system_font()
    })
}

fn fallbacks(cfg: &FontConfig) -> Fallbacks {
    let named = |name: &str, kind: &str| fontconfig::resolve_face(name)
        .map_err(|e| warn!("{kind} font \"{name}\" not found ({e}), disabled")).ok();
    let cjk = if cfg.cjk.is_empty() { font::atlas::find_cjk_font() } else { named(&cfg.cjk, "CJK") };
    startup_mark("cjk_lookup");

    let emoji = (!cfg.emoji.is_empty()).then(|| {
        if std::path::Path::new(&cfg.emoji).is_file() { return Some((cfg.emoji.clone(), 0)); }
        let found = fontconfig::FontFinder::new().ok().and_then(|f| f.find_font(&cfg.emoji))
            .map(|m| (m.path.to_string_lossy().into_owned(), m.index));
        if found.is_none() { warn!("Emoji font not found: {}", cfg.emoji); }
        found
    }).flatten().or_else(|| {
        fontconfig::FontFinder::new().ok()?.find_emoji()
            .map(|m| (m.path.to_string_lossy().into_owned(), m.index))
    });
    startup_mark("emoji_lookup");

    let symbols = if cfg.symbols.is_empty() { fontconfig::find_nerd_font_fc() } else { named(&cfg.symbols, "Symbols") };
    Fallbacks { cjk, emoji, symbols }
}

/// The driver, the EGL context and, as long as the main thread is busy, the
/// shaders.
pub struct Gpu {
    busy: Arc<AtomicBool>,
    worker: Worker<Result<GbmDevice>>,
}

impl Gpu {
    pub fn spawn(drm: std::fs::File, mode: LcdMode, clock: Option<Instant>) -> Result<Self> {
        let busy = Arc::new(AtomicBool::new(true));
        let main_busy = busy.clone();
        let worker = Worker::spawn("gbm-init", clock, ["gbm_start", "gpu_ready"],
            move || GbmDevice::prepare(drm, &main_busy, mode))?;
        Ok(Self { busy, worker })
    }

    pub fn finish(self, startup: &Startup) -> Result<GbmDevice> {
        self.busy.store(false, Ordering::Relaxed);
        self.worker.join(startup)?
    }
}

/// What opening the input devices needs besides the seat.
pub struct InputConfig {
    keyboard: KeyboardInputConfig,
    mouse: MouseConfig,
    touchpad: TouchpadConfig,
}

impl InputConfig {
    pub fn new(cfg: &Config) -> Self {
        Self { keyboard: cfg.keyboard.clone(), mouse: cfg.mouse.clone(), touchpad: cfg.touchpad.clone() }
    }

    /// Open all devices of the seat. The pointer starts on a 1x1 screen until
    /// `EvdevKeyboard::resize_display` knows the real one.
    pub fn open(
        &self,
        #[cfg(all(target_os = "linux", feature = "seatd"))]
        session: Option<Rc<RefCell<SeatSession>>>,
    ) -> Result<EvdevKeyboard> {
        info!("Initializing keyboard and evdev...");
        let (compile, keymap) = layout::prepare(&self.keyboard);
        std::thread::scope(|scope| {
            // Dropping an unspawned closure makes keymap() compile here.
            let _ = Builder::new().name("keymap".into()).spawn_scoped(scope, compile);
            EvdevKeyboard::new(
                1, 1, &self.keyboard, &self.mouse, &self.touchpad,
                #[cfg(all(target_os = "linux", feature = "seatd"))]
                session,
                keymap,
            )
        })
    }
}

/// Input devices being opened through the seat while the main thread draws.
/// The thread owns the seat until it hands both back.
#[cfg(all(target_os = "linux", feature = "seatd"))]
pub struct SeatInput(Background<(Exclusive<Seated>, Marks)>);

#[cfg(all(target_os = "linux", feature = "seatd"))]
pub type Seat = Rc<RefCell<SeatSession>>;
#[cfg(all(target_os = "linux", feature = "seatd"))]
pub type Seated = (Seat, Result<EvdevKeyboard>);

#[cfg(all(target_os = "linux", feature = "seatd"))]
struct Exclusive<T>(T);

// SAFETY: SeatInput moves every Rc of the seat together with the devices
// opened through it, so one thread at a time holds the libseat, libinput and
// xkb handles. None of these libraries ties a handle to the thread that made it.
#[cfg(all(target_os = "linux", feature = "seatd"))]
unsafe impl<T> Send for Exclusive<T> {}

#[cfg(all(target_os = "linux", feature = "seatd"))]
impl SeatInput {
    /// Open the devices for the first time.
    pub fn open(config: InputConfig, seat: Seat, clock: Option<Instant>) -> Result<Self> {
        anyhow::ensure!(Rc::strong_count(&seat) == 1, "The seat is already in use");
        Ok(Self::spawn(seat, clock, move |seat| config.open(Some(seat.clone()))))
    }

    /// Open the devices again after the session was inactive.
    pub fn resume(seat: Seat, input: EvdevKeyboard) -> Self {
        // The other reference belongs to the callbacks of these devices.
        assert_eq!(Rc::strong_count(&seat), 2, "the seat is shared");
        let input = Exclusive(input);
        Self::spawn(seat, None, move |_| {
            let mut input = input;
            input.0.resume();
            Ok(input.0)
        })
    }

    fn spawn(seat: Seat, clock: Option<Instant>,
             work: impl FnOnce(&Seat) -> Result<EvdevKeyboard> + Send + 'static) -> Self {
        let seat = Exclusive(seat);
        Self(Background::spawn_or_run("input-init", move || {
            // Capture the wrapper, not the Rc inside.
            let seat = seat;
            latency::timed(clock, "input_start", "input", || {
                let input = work(&seat.0);
                Exclusive((seat.0, input))
            })
        }))
    }

    /// Wakes a poll when the devices are ready, as `Background::register`.
    pub fn register(&self, fds: &mut Vec<libc::pollfd>) -> bool {
        self.0.register(fds)
    }

    /// Take back the seat with its devices. Without `wait`, None means that
    /// they are still being opened.
    pub fn take(pending: &mut Option<Self>, wait: bool, startup: &Startup) -> Result<Option<Seated>> {
        let Some(job) = pending else { return Ok(None) };
        let (Exclusive(seated), marks) = if wait {
            job.0.result.recv().context("Input setup stopped")?
        } else {
            match job.0.completion() {
                Some(done) => done.context("Input setup stopped")?,
                None => return Ok(None),
            }
        };
        *pending = None;
        startup.merge(marks);
        Ok(Some(seated))
    }
}

#[cfg(all(target_os = "linux", feature = "seatd"))]
impl Drop for SeatInput {
    fn drop(&mut self) {
        // Close the devices and the seat before the process exits.
        let _ = self.0.result.recv();
    }
}

#[test]
fn workers_leave_vt_signals_to_the_main_thread_and_are_joined() {
    let blocked = |mask: SigSet| [Signal::SIGUSR1, Signal::SIGUSR2].map(|s| mask.contains(s));
    let before = blocked(SigSet::thread_get_mask().unwrap());
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn("test", None, ["", ""], move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        tx.send(SigSet::thread_get_mask().unwrap()).unwrap();
    }).unwrap();
    assert_eq!(blocked(SigSet::thread_get_mask().unwrap()), before);
    drop(worker);
    assert_eq!(blocked(rx.try_recv().expect("joined on drop")), [true; 2]);
}

#[test]
fn a_missing_configured_font_falls_back() {
    let mut cfg = FontConfig::default();
    cfg.main = "No such font family".into();
    cfg.cjk = cfg.main.clone();
    cfg.symbols = cfg.main.clone();
    let fonts = Fonts::spawn(&cfg, None).unwrap();
    let system = font::atlas::load_system_font().map(|f| f.bytes.len());
    assert_eq!(fonts.main().map(|f| f.bytes.len()).ok(), system.ok());
    let rest = fonts.fallbacks(&Startup::new()).unwrap();
    assert!(rest.cjk.is_none() && rest.symbols.is_none());
}
