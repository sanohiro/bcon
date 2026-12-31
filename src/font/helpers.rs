//! Rasterize many new CJK glyphs on several cores.
//!
//! A screen of new kanji takes tens of milliseconds on one core. FreeType
//! faces cannot be shared, so each helper opens its own from the same bytes.

use super::freetype::{FaceSource, FtFont, FtGlyph, HintingMode, LcdFilterMode, LcdMode, SubpixelPhase};
use super::{fontconfig::FontData, lcd_atlas::base_glyph};
use std::sync::{atomic::{AtomicUsize, Ordering}, mpsc, Arc, OnceLock};
use std::time::Duration;

/// Cell width, ascent and height if the glyph is fitted to its cells
type Cell = Option<(f32, f32, f32)>;

#[derive(Clone)]
pub(super) struct Settings {
    pub face: FontData,
    pub size: u32,
    pub lcd_mode: LcdMode,
    pub lcd_filter: LcdFilterMode,
    pub lcd_weights: Option<[u8; 5]>,
    pub hinting: HintingMode,
}

impl Settings {
    /// Whether a face opened for `other` only needs its size changed.
    fn same_face(&self, other: &Self) -> bool {
        self.face.bytes.is_same(&other.face.bytes) && self.face.index == other.face.index
            && (self.lcd_mode, self.lcd_filter, self.lcd_weights, self.hinting)
                == (other.lcd_mode, other.lcd_filter, other.lcd_weights, other.hinting)
    }
}

#[derive(Clone)]
struct Job {
    settings: Arc<Settings>,
    cell: Cell,
    chars: Arc<[char]>,
    next: Arc<AtomicUsize>,
    done: mpsc::Sender<(usize, Option<FtGlyph>)>,
}

#[derive(Default)]
pub(super) struct Helpers(Vec<mpsc::Sender<Job>>);

fn glyph(font: &mut FtFont, ch: char, cell: Cell) -> Option<FtGlyph> {
    base_glyph(font, ch, SubpixelPhase::Phase0, cell)
}

fn work(jobs: mpsc::Receiver<Job>) {
    let mut open: Option<(Arc<Settings>, FtFont)> = None;
    // Release the face and the thread when no text needs them.
    while let Ok(job) = jobs.recv_timeout(Duration::from_secs(30)) {
        let s = &job.settings;
        let ready = open.as_ref().is_some_and(|(old, _)| s.same_face(old) && s.size == old.size);
        match &mut open {
            Some((old, font)) if s.same_face(old) => if !ready {
                if font.set_size(s.size).is_err() { return; }
                *old = s.clone();
            },
            _ => {
                let font = FtFont::load(FaceSource::Memory(s.face.clone()), s.size, s.lcd_mode,
                    s.lcd_filter, s.lcd_weights, s.hinting);
                open = font.ok().map(|font| (s.clone(), font));
            }
        }
        let Some((_, font)) = &mut open else { return };
        // The first glyph also measures the face for hinting.
        if !ready && job.chars.is_empty() { glyph(font, '一', job.cell); }
        while let Some((i, &ch)) = {
            let i = job.next.fetch_add(1, Ordering::Relaxed);
            job.chars.get(i).map(|ch| (i, ch))
        } {
            if job.done.send((i, glyph(font, ch, job.cell))).is_err() { break; }
        }
    }
}

impl Helpers {
    /// Let the helpers open the face and keep them ready while new
    /// characters appear.
    pub fn warm_up(&mut self, settings: Settings) {
        self.send(settings, None, Arc::new([]));
    }

    fn send(&mut self, settings: Settings, cell: Cell, chars: Arc<[char]>)
        -> (Arc<AtomicUsize>, mpsc::Receiver<(usize, Option<FtGlyph>)>) {
        static CORES: OnceLock<usize> = OnceLock::new();
        let cores = *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(4)));
        let (done, results) = mpsc::channel();
        let next = Arc::new(AtomicUsize::new(0));
        let job = Job { settings: Arc::new(settings), cell, chars, next: next.clone(), done };
        self.0.retain(|helper| helper.send(job.clone()).is_ok());
        while self.0.len() + 1 < cores {
            let (helper, jobs) = mpsc::channel();
            if std::thread::Builder::new().name("glyphs".into()).spawn(move || work(jobs)).is_err() { break; }
            let _ = helper.send(job.clone());
            self.0.push(helper);
        }
        (next, results)
    }

    /// Results in the order of `chars`, the same as from `font` alone.
    pub fn rasterize(&mut self, settings: Settings, cell: Cell, chars: Arc<[char]>, font: &mut FtFont) -> Vec<Option<FtGlyph>> {
        let (next, results) = self.send(settings, cell, chars.clone());
        let mut glyphs: Vec<Option<Option<FtGlyph>>> = Vec::new();
        glyphs.resize_with(chars.len(), || None);
        while let Some((slot, &ch)) = {
            let i = next.fetch_add(1, Ordering::Relaxed);
            glyphs.get_mut(i).zip(chars.get(i))
        } {
            *slot = Some(glyph(font, ch, cell));
        }
        for (i, glyph) in results.try_iter() { glyphs[i] = Some(glyph); }
        // Repeat the last glyphs of the helpers instead of waiting for them.
        // Under load they may not run again for several milliseconds.
        glyphs.into_iter().zip(chars.iter())
            .map(|(done, &ch)| done.unwrap_or_else(|| glyph(font, ch, cell)))
            .collect()
    }
}
