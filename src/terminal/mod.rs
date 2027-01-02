//! Terminal emulation
//!
//! Core module integrating PTY, VT parser, and character grid
//! to form the terminal emulator.

mod clipboard;
mod search_matches;
mod file_job;
#[cfg(test)]
mod image_transfer_tests;
#[cfg(test)]
mod random_tests;
use clipboard::Clipboard;
pub mod grid;
pub mod kitty;
pub mod parser;
pub mod pointer_shape;
pub mod pty;
pub mod sixel;
pub mod session_image;

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::Result;
use log::{info, trace};

use grid::{Cell, Grid};
use kitty::KittyDecoder;
use parser::Performer;
use pty::Pty;
use sixel::SixelDecoder;

/// Read buffer size
pub(crate) const READ_BUF_SIZE: usize = 64 * 1024;

/// Maximum notification history entries
const MAX_NOTIFICATIONS: usize = 100;

/// Notification from OSC 9 / OSC 99
#[derive(Debug, Clone)]
pub struct Notification {
    /// A toast holds only a weak reference. Closing or replacing this ID
    /// invalidates the visible toast without losing the history entry.
    pub live: Option<std::sync::Arc<()>>,
    /// OSC 99 identifier (i= parameter)
    pub id: Option<String>,
    /// Title (OSC 99 p=title / OSC 9 message)
    pub title: String,
    /// Body text (OSC 99 p=body)
    pub body: String,
    /// Urgency: 0=low, 1=normal, 2=critical
    pub urgency: u8,
    /// When the notification was received
    pub timestamp: std::time::Instant,
}

/// Shared OSC 9;4 and VTE progress properties.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NotificationProgress {
    /// 0=stop, 1=normal, 2=error, 3=indeterminate, 4=paused
    pub state: u8,
    pub percent: Option<u8>,
}

impl NotificationProgress {
    pub fn visible(self) -> Option<(u8, u8)> {
        match self.state {
            0 => None,
            3 => Some((3, 0)),
            state => self.percent.map(|percent| (state, percent)),
        }
    }
}

/// Maximum APC buffer size (4MB - for Kitty graphics images)
/// Prevents memory exhaustion from malicious/corrupt input
const MAX_APC_BUFFER_SIZE: usize = 4 * 1024 * 1024;

/// Copy mode state
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CopyModeState {
    /// Copy mode cursor row (display coordinates)
    pub cursor_row: usize,
    /// Copy mode cursor column
    pub cursor_col: usize,
    /// Selection active flag
    pub selecting: bool,
    /// Select a rectangle instead of running text
    pub block: bool,
    /// Select whole lines
    pub lines: bool,
    /// f, F, t or T (forward, till) waits for its character
    pub pending_find: Option<(bool, bool)>,
    last_find: Option<CopyFind>,
    /// Selection start (when selecting=true). The row is absolute
    /// (`scrollback_total - scroll_offset + display row`), so it stays on
    /// its line while copy mode scrolls.
    pub anchor_row: u64,
    pub anchor_col: usize,
}

/// A character to look for in copy mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyFind {
    pub ch: char,
    pub forward: bool,
    /// Stop next to the character
    pub till: bool,
}

impl CopyModeState {
    pub fn new(cursor_row: usize, cursor_col: usize) -> Self {
        Self {
            cursor_row,
            cursor_col,
            selecting: false,
            block: false,
            lines: false,
            pending_find: None,
            last_find: None,
            anchor_row: 0,
            anchor_col: 0,
        }
    }

    /// Start or end a selection, or change its kind. `view_top` is the
    /// absolute row shown on display row 0.
    pub fn toggle_selection(&mut self, view_top: u64, block: bool) {
        self.toggle_kind(view_top, block, false);
    }

    fn toggle_kind(&mut self, view_top: u64, block: bool, lines: bool) {
        let change = self.selecting && (self.block, self.lines) != (block, lines);
        (self.block, self.lines) = (block, lines);
        if change { return; }
        if self.selecting {
            self.selecting = false;
        } else {
            self.selecting = true;
            self.anchor_row = view_top + self.cursor_row as u64;
            self.anchor_col = self.cursor_col;
        }
    }

    /// Both ends of the selected text, with absolute rows. Whole lines
    /// include the rows they wrap onto.
    fn ends(&self, grid: &Grid, scroll_offset: usize) -> [(u64, usize); 2] {
        let cursor = (copy_view_top(grid, scroll_offset) + self.cursor_row as u64, self.cursor_col);
        let anchor = (self.anchor_row, self.anchor_col);
        if !self.lines { return [anchor, cursor]; }
        let oldest = grid.scrollback_total() - grid.scrollback_len() as u64;
        let last = grid.scrollback_len() + grid.rows() - 1;
        let line = |row: u64| (row.saturating_sub(oldest) as usize).min(last);
        let (mut first, mut end) = (line(anchor.0.min(cursor.0)), line(anchor.0.max(cursor.0)));
        while first > 0 && grid.line_wrapped(first - 1) { first -= 1; }
        while end < last && grid.line_wrapped(end) { end += 1; }
        [(oldest + first as u64, 0), (oldest + end as u64, grid.cols() - 1)]
    }

    /// Return current selection range in display coordinates. An end
    /// scrolled out of view is clamped to the nearest visible corner. A
    /// rectangle keeps its columns.
    pub fn get_selection(&self, grid: &Grid, scroll_offset: usize) -> Option<Selection> {
        if !self.selecting {
            return None;
        }
        let (view_top, rows, cols) = (copy_view_top(grid, scroll_offset), grid.rows(), grid.cols());
        let [(anchor_row, anchor_col), (end_row, end_col)] = self.ends(grid, scroll_offset).map(|(row, col)| {
            if row < view_top {
                (0, if self.block { col } else { 0 })
            } else if row - view_top >= rows as u64 {
                (rows.saturating_sub(1), if self.block { col } else { cols.saturating_sub(1) })
            } else {
                ((row - view_top) as usize, col)
            }
        });
        Some(Selection { anchor_row, anchor_col, end_row, end_col, block: self.block })
    }
}

/// Absolute row shown on display row 0 (see `CopyModeState::anchor_row`)
fn copy_view_top(grid: &Grid, scroll_offset: usize) -> u64 {
    grid.scrollback_total().saturating_sub(scroll_offset as u64)
}

#[derive(Default, PartialEq)]
struct SearchEntry {
    query: String,
    ignore_case: bool,
    regex: bool,
    whole_word: bool,
}

#[derive(Default)]
enum SearchAction {
    #[default]
    Submit,
    Navigate { resume: Option<(u64, usize)>, previous: bool },
    Reflow { target: Option<(usize, usize)> },
}

#[derive(Default)]
struct SearchWork {
    pattern: Option<regex::Regex>,
    action: SearchAction,
    moves: isize,
    next: usize,
    line: String,
    columns: Vec<(u16, u16)>,
    rows: Vec<(usize, usize)>,
}

/// Search state
pub struct SearchState {
    work: Option<Box<SearchWork>>,
    pub generation: u64,
    /// The bar takes a name for the tab instead of a query
    pub naming: bool,
    /// Search query
    pub query: String,
    pub ignore_case: bool,
    pub regex: bool,
    pub whole_word: bool,
    pub error: Option<&'static str>,
    history_index: Option<usize>,
    draft: SearchEntry,
    /// Ordered (start_row, start_col, end_row, exclusive_end_col) ranges.
    /// row is absolute row including scrollback (0 = start of scrollback
    /// when the search ran; see `first_line`)
    pub matches: search_matches::SearchMatches,
    /// Row highlights retain their original indices as old matches expire.
    removed_matches: usize,
    /// Keep n/N in navigation mode even if edits invalidate every hit.
    pub submitted: bool,
    stale: bool,
    resume: Option<(u64, usize)>,
    /// `scrollback_total - scrollback_len` when the search ran. Rows evicted
    /// from history since then shift every line index down.
    first_line: u64,
    /// Current match index
    pub current_match: usize,
}

impl SearchState {
    pub fn new() -> Self {
        Self {
            work: None,
            generation: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
            naming: false,
            query: String::new(),
            ignore_case: false,
            regex: false,
            whole_word: false,
            error: None,
            history_index: None,
            draft: SearchEntry::default(),
            matches: Default::default(),
            removed_matches: 0,
            submitted: false,
            stale: false,
            resume: None,
            current_match: 0,
            first_line: 0,
        }
    }

    fn entry(&self) -> SearchEntry {
        SearchEntry { query: self.query.clone(), ignore_case: self.ignore_case,
            regex: self.regex, whole_word: self.whole_word }
    }

    pub fn pending(&self) -> bool { self.work.is_some() }

    /// Forget both partial and complete results when the query changes.
    pub fn clear_matches(&mut self) {
        self.work = None;
        self.error = None;
        self.matches.clear();
        self.removed_matches = 0;
        self.submitted = false;
        self.stale = false;
        self.resume = None;
        self.current_match = 0;
    }

    fn expire_before(&mut self, oldest: u64) {
        let evicted = oldest.saturating_sub(self.first_line);
        let removed = self.matches.expire_before(evicted);
        self.removed_matches += removed;
        self.current_match = self.current_match.saturating_sub(removed);
    }

    /// Move to next match
    pub fn next_match(&mut self) {
        if !self.matches.is_empty() {
            self.current_match = (self.current_match + 1) % self.matches.len();
        }
    }

    /// Move to previous match
    pub fn prev_match(&mut self) {
        if !self.matches.is_empty() {
            self.current_match = if self.current_match == 0 {
                self.matches.len() - 1
            } else {
                self.current_match - 1
            };
        }
    }
}

/// Text selection range (display coordinates)
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Selection start point (anchor)
    pub anchor_row: usize,
    pub anchor_col: usize,
    /// Selection end point (current position)
    pub end_row: usize,
    pub end_col: usize,
    /// The two cells are opposite corners of a rectangle
    pub block: bool,
}

impl Selection {
    /// Return normalized range (guarantees start <= end)
    /// Both anchor_col and end_col are stored as inclusive cell positions.
    /// This method returns (sr, sc, er, ec) where sc is inclusive and ec is EXCLUSIVE.
    pub fn normalized(&self) -> (usize, usize, usize, usize) {
        if self.block {
            (
                self.anchor_row.min(self.end_row),
                self.anchor_col.min(self.end_col),
                self.anchor_row.max(self.end_row),
                self.anchor_col.max(self.end_col) + 1,
            )
        } else if (self.anchor_row, self.anchor_col) <= (self.end_row, self.end_col) {
            (
                self.anchor_row,
                self.anchor_col,
                self.end_row,
                self.end_col + 1,
            )
        } else {
            (
                self.end_row,
                self.end_col,
                self.anchor_row,
                self.anchor_col + 1,
            )
        }
    }

    /// Get column range for a specific row (returns None if row not in selection)
    /// This is more efficient than calling contains() for every column.
    /// Returns (start_col, end_col) where end_col is exclusive.
    #[inline]
    pub fn cols_for_row(&self, row: usize, max_cols: usize) -> Option<(usize, usize)> {
        let (sr, sc, er, ec) = self.normalized();
        if row < sr || row > er {
            return None;
        }
        let start = if self.block || row == sr { sc } else { 0 };
        let end = if self.block || row == er {
            ec.min(max_cols)
        } else {
            max_cols
        };
        if start >= end {
            return None;
        }
        Some((start, end))
    }

    /// Check if specified cell is within selection range
    #[cfg(test)]
    pub fn contains(&self, row: usize, col: usize) -> bool {
        self.cols_for_row(row, usize::MAX).is_some_and(|(start, end)| (start..end).contains(&col))
    }

}

/// DCS sequence handler
pub enum DcsHandler {
    /// Sixel graphics
    Sixel(SixelDecoder),
    /// XTGETTCAP (terminal capability query)
    XtGetTcap(Vec<u8>),
    /// DECRQSS (request selection or setting)
    Decrqss(Vec<u8>),
}

/// Animation state for animated images
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AnimationState {
    #[default]
    Stopped,
    Loading,
    Running,
}

/// Single animation frame
#[derive(Debug, Clone)]
pub struct ImageFrame {
    /// Frame number (1-based)
    pub number: u32,
    /// Gap to next frame (milliseconds)
    pub gap: u32,
    /// The whole image as RGBA
    pub data: Vec<u8>,
}

#[derive(Debug)]
struct ImagePatch {
    before: (u64, u32),
    after: (u64, u32),
    rect: [u32; 4],
}

/// Generic image data (shared by Sixel, Kitty)
#[derive(Debug)]
pub struct TerminalImage {
    transient: bool,
    // A client can replace an image under the same Kitty ID.
    revision: u64,
    // Edits to other frames must not invalidate the displayed frame until
    // the animation advances, but a retired buffer can still hold old pixels.
    hidden_frame_edited: bool,
    // Previous GPU contents required for an incremental upload.
    patch: Option<ImagePatch>,
    // The retired KMS buffer typically trails the next frame by two edits.
    previous_patch: Option<ImagePatch>,
    /// Virtual placements are visible only through rendered Unicode tiles.
    pub(crate) placeholder_visible: std::cell::Cell<bool>,
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>, // RGBA - root frame (frame 1)
    /// Additional frames for animation (frame 2+)
    pub frames: Vec<ImageFrame>,
    /// Animation state
    pub animation_state: AnimationState,
    /// Current frame index (0 = root frame)
    pub current_frame: u32,
    /// Loop count (0 or 1 = infinite, n>1 = play n-1 times)
    pub loop_count: u32,
    /// Current loop iteration
    pub current_loop: u32,
    /// Root frame gap (ms), default 0
    pub root_gap: u32,
    /// Timestamp of last frame switch (for animation timer)
    pub last_frame_time: std::time::Instant,
    /// Kitty image number (I=), 0 = none
    pub number: u32,
    /// Insertion order, to find the newest image with a number
    seq: u64,
    /// Palette indices of an f=8/16 image; `data` is recolored from these
    /// whenever the terminal palette changes.
    pub indexed: Option<IndexedPixels>,
}

/// Source pixels of an indexed color image (Kitty f=8/16)
#[derive(Debug)]
pub struct IndexedPixels {
    used: [u64; 4],
    /// One index byte per pixel, or index + alpha byte pairs
    pub data: Vec<u8>,
    pub has_alpha: bool,
    /// Palette the RGBA data was last colored with
    colored_with: Option<Box<IndexedPalette>>,
}

/// RGB of the 256 palette slots an indexed image can name
pub type IndexedPalette = [[u8; 3]; 256];

impl IndexedPixels {
    pub fn new(data: Vec<u8>, has_alpha: bool) -> Self {
        Self { data, has_alpha, colored_with: None, used: [0; 4] }
    }

    /// Color the indices with `palette` into RGBA.
    fn colorize(&mut self, palette: &IndexedPalette) -> Vec<u8> {
        let step = 1 + usize::from(self.has_alpha);
        let mut rgba = Vec::with_capacity(self.data.len() / step * 4);
        for px in self.data.chunks_exact(step) {
            let i = px[0] as usize;
            self.used[i / 64] |= 1 << (i % 64);
            let [r, g, b] = palette[i];
            rgba.extend_from_slice(&[r, g, b, if self.has_alpha { px[1] } else { 255 }]);
        }
        self.colored_with = Some(Box::new(*palette));
        rgba
    }

    fn refresh(&mut self, palette: &IndexedPalette, rgba: &mut [u8]) -> bool {
        let Some(old) = self.colored_with.as_mut() else { return false };
        if !old.iter().zip(palette).enumerate().any(|(i, (a, b))|
            a != b && self.used[i / 64] & (1 << (i % 64)) != 0
        ) { return false; }
        for (src, dst) in self.data.chunks_exact(1 + usize::from(self.has_alpha))
            .zip(rgba.chunks_exact_mut(4))
        {
            dst[..3].copy_from_slice(&palette[src[0] as usize]);
        }
        **old = *palette;
        true
    }
}

fn next_image_revision() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) type UploadPatches = ([u32; 4], Option<[u32; 4]>);

impl TerminalImage {
    #[cfg(test)]
    fn patch_since(&self, uploaded: Option<(u64, u32)>) -> Option<[u32; 4]> {
        self.upload_patches(uploaded, false).map(|(rect, _)| rect)
    }

    pub(crate) fn upload_patches(
        &self,
        uploaded: Option<(u64, u32)>,
        split: bool,
    ) -> Option<UploadPatches> {
        let patch = self.patch.as_ref()?;
        if patch.after != self.scanout_key() { return None; }
        if Some(patch.before) == uploaded { return Some((patch.rect, None)); }

        let previous = self.previous_patch.as_ref()?;
        if previous.after != patch.before || Some(previous.before) != uploaded {
            return None;
        }
        // Both rectangles were clipped to the same image.
        let [x, y, w, h] = patch.rect;
        let [a, b, c, d] = previous.rect;
        let left = x.min(a);
        let top = y.min(b);
        let width = (x + w).max(a + c) - left;
        let height = (y + h).max(b + d) - top;
        let area = |w: u32, h: u32| u64::from(w) * u64::from(h);
        // Share the conservative GLES split threshold with scanout uploads.
        const MIN_SAVED_PIXELS: u64 = 512 * 1024 / 4;
        if split && area(width, height) >= area(w, h) + area(c, d) + MIN_SAVED_PIXELS {
            return Some((previous.rect, Some(patch.rect)));
        }
        (width < self.width || height < self.height).then_some(([left, top, width, height], None))
    }

    pub(crate) fn scanout_key(&self) -> (u64, u32) {
        (self.revision, self.current_frame)
    }

    /// A still image with RGBA `data`
    pub fn new(id: u32, width: u32, height: u32, data: Vec<u8>) -> Self {
        Self {
            id,
            width,
            height,
            data,
            transient: false,
            revision: next_image_revision(),
            hidden_frame_edited: false,
            patch: None,
            previous_patch: None,
            placeholder_visible: std::cell::Cell::new(false),
            frames: Vec::new(),
            animation_state: AnimationState::Stopped,
            current_frame: 0,
            loop_count: 0,
            current_loop: 0,
            root_gap: 0,
            last_frame_time: std::time::Instant::now(),
            number: 0,
            seq: 0,
            indexed: None,
        }
    }

    /// Total number of frames (1 = root only, 2+ = animated)
    pub fn total_frames(&self) -> u32 {
        1 + self.frames.len() as u32
    }

    /// Get the gap (ms) for the current frame
    fn current_gap(&self) -> u32 {
        if self.current_frame == 0 {
            self.root_gap
        } else {
            let idx = self.current_frame.saturating_sub(1) as usize;
            self.frames.get(idx).map(|f| f.gap).unwrap_or(0)
        }
    }

    /// Get RGBA data for the current frame
    pub fn current_frame_data(&self) -> &[u8] {
        if self.current_frame == 0 {
            &self.data
        } else {
            let idx = self.current_frame.saturating_sub(1) as usize;
            self.frames.get(idx).map(|f| f.data.as_slice()).unwrap_or(&self.data)
        }
    }

    /// Gap (ms) of the frame at 0-based `index`; 0 = gapless (skipped)
    fn frame_gap(&self, index: u32) -> u32 {
        match index {
            0 => self.root_gap,
            n => self.frames.get(n as usize - 1).map_or(0, |f| f.gap),
        }
    }

    /// Whether the animation timer should run for this image. Mirrors kitty:
    /// a finished finite loop and a loading animation waiting on its last
    /// frame both stay in their state but stop advancing.
    fn is_animating(&self) -> bool {
        self.animation_state != AnimationState::Stopped
            && !self.frames.is_empty()
            && (self.loop_count <= 1 || self.current_loop < self.loop_count - 1)
            && !(self.animation_state == AnimationState::Loading
                && self.current_frame + 1 >= self.total_frames())
            && self.has_timed_destination()
    }

    fn has_timed_destination(&self) -> bool {
        // An endless loop with one timed frame can only return to that
        // frame. Finite and loading sequences still need to reach their end.
        let endless = self.animation_state == AnimationState::Running && self.loop_count <= 1;
        (self.root_gap > 0 && (!endless || self.current_frame != 0))
            || self.frames.iter().enumerate().any(|(i, frame)| {
                frame.gap > 0 && (!endless || self.current_frame != i as u32 + 1)
            })
    }

    #[cfg(test)]
    fn animation_deadline_for_test(&self) -> Option<std::time::Instant> {
        self.is_animating().then_some(self.last_frame_time)
    }

    /// Advance animation by one tick. Returns true if frame changed.
    pub fn advance_animation(&mut self, now: std::time::Instant) -> bool {
        if !self.is_animating() {
            return false;
        }
        let gap = std::time::Duration::from_millis(u64::from(self.current_gap()));
        let due = self.last_frame_time + gap;
        if now < due {
            return false;
        }

        // Step to the next frame, skipping gapless ones as kitty does. Kitty
        // spec: v=0 is ignored, v=1 loops forever, v=n (n>1) plays n-1
        // times; kitty itself uses max_loops = v - 1.
        let total = self.total_frames();
        let previous = self.current_frame;
        for _ in 0..total {
            let next = (self.current_frame + 1) % total;
            if next == 0 {
                // Loading mode waits on the last frame for more frames.
                if self.animation_state == AnimationState::Loading {
                    break;
                }
                if self.loop_count > 1 {
                    self.current_loop += 1;
                    if self.current_loop >= self.loop_count - 1 {
                        break;
                    }
                }
            }
            self.current_frame = next;
            if self.frame_gap(next) > 0 {
                break;
            }
        }
        let changed = previous != self.current_frame;
        if changed && std::mem::take(&mut self.hidden_frame_edited) {
            self.revision = next_image_revision();
        }
        // Preserve the planned cadence across small wakeup delays. After a
        // stall or a hidden tab, avoid racing through the remaining frames.
        let next_gap = std::time::Duration::from_millis(u64::from(self.current_gap()));
        self.last_frame_time = if !gap.is_zero() && now - due < next_gap / 2 {
            due
        } else {
            now
        };
        changed
    }
}

/// Maximum total image memory (512MB)
const MAX_TOTAL_IMAGE_BYTES: usize = 512 * 1024 * 1024;

/// Unnamed images take IDs from here up, apart from the IDs clients pick.
const UNNAMED_IDS_START: u32 = 0xF000_0000;

/// Maximum number of images in registry
const MAX_IMAGE_COUNT: usize = 256;

/// Image registry (manages Sixel, Kitty, etc. images)
pub struct ImageRegistry {
    /// Image map (ID -> TerminalImage)
    images: HashMap<u32, TerminalImage>,
    /// Next ID to assign to an image created with only a number (I=)
    pub next_id: u32,
    /// Next ID for an unnamed image, counting down from the top of the ID
    /// space so that clients choosing their own small IDs never hit one.
    next_unnamed: u32,
    /// Total tracked image memory in bytes
    total_bytes: usize,
    /// Images no client can name again (Sixel, Kitty without i=/I=).
    /// They are freed once their last placement is gone.
    unnamed: std::collections::HashSet<u32>,
    /// One superseded anonymous RGB frame, bounded to 8 MiB.
    video_spare: Vec<u8>,
    /// Insertion counter, to find the newest image with a given number
    seq: u64,
    /// The grid needs to forget placements before an evicted ID can be reused.
    evicted: bool,
    /// Images that had a placement at the end of the last output batch.
    /// Eviction prefers the others, as the spec asks.
    placed: std::collections::HashSet<u32>,
}

fn image_byte_size(image: &TerminalImage) -> usize {
    image.data.capacity()
        + image.frames.iter().map(|f| f.data.capacity()).sum::<usize>()
        + image.indexed.as_ref().map_or(0, |p| p.data.capacity())
}

impl ImageRegistry {
    /// Create a new registry
    pub fn new() -> Self {
        Self {
            images: HashMap::new(),
            next_id: 1,
            next_unnamed: u32::MAX,
            total_bytes: 0,
            unnamed: Default::default(),
            video_spare: Vec::new(),
            seq: 0,
            evicted: false,
            placed: Default::default(),
        }
    }

    /// The newest image created with Kitty image number `number` (I=)
    pub fn newest_with_number(&self, number: u32) -> Option<u32> {
        self.images
            .values()
            .filter(|i| number != 0 && i.number == number)
            .max_by_key(|i| i.seq)
            .map(|i| i.id)
    }

    /// Register image and return its ID.
    /// Evicts oldest images (by lowest ID) if count or memory limits are exceeded.
    pub fn insert(&mut self, mut image: TerminalImage) -> u32 {
        let id = image.id;
        self.seq += 1;
        image.seq = self.seq;
        let new_size = image_byte_size(&image);
        self.unnamed.remove(&id);

        // If replacing existing image, subtract old size first
        if let Some(old) = self.images.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(image_byte_size(&old));
        }

        // Evict while over limits
        while self.images.len() >= MAX_IMAGE_COUNT
            || self.total_bytes + new_size > MAX_TOTAL_IMAGE_BYTES
        {
            if !self.evict_one(None) {
                break;
            }
        }

        self.total_bytes += new_size;
        self.images.insert(id, image);
        // Numbered images take IDs below the unnamed range, wrapping to 1.
        let step = |id: u32| if id.saturating_add(1) >= UNNAMED_IDS_START { 1 } else { id + 1 };
        if id >= self.next_id && id < UNNAMED_IDS_START {
            self.next_id = step(id);
            while self.images.contains_key(&self.next_id) {
                self.next_id = step(self.next_id);
            }
        }
        id
    }

    /// A free ID for an image no client names (Sixel, Kitty without i=/I=).
    pub fn unnamed_id(&mut self) -> u32 {
        loop {
            let id = self.next_unnamed;
            self.next_unnamed = if id <= UNNAMED_IDS_START { u32::MAX } else { id - 1 };
            if !self.images.contains_key(&id) {
                return id;
            }
        }
    }

    /// Kitty clients can claim any nonzero u32, even a previously internal ID.
    /// Move the existing entry in place so byte accounting and eviction age stay intact.
    fn relocate_unnamed(&mut self, id: u32) -> Option<u32> {
        if id < UNNAMED_IDS_START || !self.unnamed.remove(&id) { return None; }
        let new = self.unnamed_id();
        let mut image = self.images.remove(&id)?;
        image.id = new;
        self.images.insert(new, image);
        self.unnamed.insert(new);
        if self.placed.remove(&id) { self.placed.insert(new); }
        Some(new)
    }

    /// Erases and replacements can change visibility within one PTY read.
    /// Refresh the eviction order only when a new image may need space.
    fn insert_for_grid(&mut self, grid: &Grid, image: TerminalImage, named: bool) -> u32 {
        if self.images.len() >= MAX_IMAGE_COUNT || self.total_bytes + image_byte_size(&image) > MAX_TOTAL_IMAGE_BYTES {
            self.sync_placements(grid.placed_image_ids());
        }
        let id = self.insert(image);
        if !named { self.unnamed.insert(id); }
        id
    }

    /// Record which images are placed, and free unnamed images that no
    /// longer have a placement.
    pub fn sync_placements(&mut self, placed: std::collections::HashSet<u32>) {
        let unplaced: Vec<u32> = self.unnamed.iter().copied().filter(|id| !placed.contains(id)).collect();
        for id in unplaced {
            self.remove(id);
        }
        if placed.is_empty() {
            self.video_spare = Vec::new();
        }
        self.placed = placed;
    }

    /// Get image by ID
    pub fn get(&self, id: u32) -> Option<&TerminalImage> {
        self.images.get(&id)
    }

    /// Get mutable image by ID.
    /// After mutating the image (e.g. adding frames), call `enforce_limits()`
    /// to keep total_bytes accurate.
    #[cfg(test)]
    pub fn get_mut(&mut self, id: u32) -> Option<&mut TerminalImage> {
        let image = self.images.get_mut(&id)?;
        image.revision = next_image_revision();
        Some(image)
    }

    /// Recalculate total_bytes and evict oldest images if over limits.
    /// Call after mutating images via get_mut() (e.g. frame add/replace).
    pub fn enforce_limits(&mut self) {
        self.total_bytes = self.images.values().map(image_byte_size).sum();
        while self.images.len() > MAX_IMAGE_COUNT || self.total_bytes > MAX_TOTAL_IMAGE_BYTES {
            if !self.evict_one(None) {
                break;
            }
        }
    }

    /// Prefer unplaced transient images. Keep insertion order for I= lookup
    /// and do not demote a visible image based on a usage hint.
    fn evict_one(&mut self, keep: Option<u32>) -> bool {
        let victim = self
            .images
            .values()
            .filter(|i| Some(i.id) != keep)
            .min_by_key(|i| {
                let placed = self.placed.contains(&i.id);
                (placed, placed || !i.transient, i.seq)
            })
            .map(|i| i.id);
        let Some(id) = victim else {
            return false;
        };
        if let Some(removed) = self.remove(id) {
            self.evicted = true;
            log::trace!(
                "ImageRegistry: evicted image {} ({} bytes) to stay within limits",
                id,
                image_byte_size(&removed)
            );
        }
        true
    }

    fn prune_evicted(&mut self, grid: &mut Grid) {
        if std::mem::take(&mut self.evicted) && grid.retain_image_placements(|id| self.contains(id)) {
            grid.output_changed = true;
            grid.mark_images_dirty();
        }
    }

    fn store_frame(&mut self, grid: &Grid, frame: kitty::KittyFrameData) -> Result<(bool, u32), &'static str> {
        let image = self.images.get(&frame.image_id).ok_or("ENOENT:image not found")?;
        if image.indexed.is_some() {
            return Err("EINVAL:indexed color images cannot be animated");
        }
        let total = image.total_frames();
        // As in kitty, a number past the end also adds a frame.
        let number = if (1..=total).contains(&frame.frame_number) { frame.frame_number } else { total + 1 };
        let append = number == total + 1;
        if number > 4096 {
            return Err("EINVAL:invalid animation frame number");
        }
        let width = frame.width.min(image.width.saturating_sub(frame.x)) as usize;
        let height = frame.height.min(image.height.saturating_sub(frame.y)) as usize;
        if width == 0 || height == 0 {
            return Err("EINVAL:frame outside image");
        }
        if append {
            if frame.base_frame > total {
                return Err("ENOENT:base frame not found");
            }
            let added = image.data.len();
            if image_byte_size(image) + added > MAX_TOTAL_IMAGE_BYTES {
                return Err("ENOMEM:animation exceeds memory budget");
            }
            // Older images make room for a frame as they do for a new image.
            if self.total_bytes + added > MAX_TOTAL_IMAGE_BYTES {
                self.sync_placements(grid.placed_image_ids());
                while self.total_bytes + added > MAX_TOTAL_IMAGE_BYTES && self.evict_one(Some(frame.image_id)) {}
            }
        }
        let image = self.images.get_mut(&frame.image_id).ok_or("ENOENT:image not found")?;
        // All validation precedes taking an existing canvas. Only appended
        // frames need an independent copy of the base.
        let mut canvas = if !append {
            let data = if number == 1 { &mut image.data } else { &mut image.frames[number as usize - 2].data };
            std::mem::take(data)
        } else {
            match frame.base_frame {
                0 => frame.bgcolor.to_be_bytes().repeat(image.data.len() / 4),
                1 => image.data.clone(),
                n => image.frames.get(n as usize - 2)
                    .ok_or("ENOENT:base frame not found")?.data.clone(),
            }
        };
        let mut changed = append;
        for row in 0..height {
            let dst = ((frame.y as usize + row) * image.width as usize + frame.x as usize) * 4;
            let src = row * frame.width as usize * 4;
            let dest = &mut canvas[dst..dst + width * 4];
            let source = &frame.data[src..src + width * 4];
            if !changed && unchanged_image_row(source, dest, frame.compose_mode) { continue; }
            changed = true;
            compose_row(source, dest, frame.compose_mode);
        }
        // z=0 (or none) keeps an edited frame's gap and gives a new frame
        // the default 40ms; a negative z makes the frame gapless.
        let old_gap = match number {
            1 => Some(image.root_gap),
            n => image.frames.get(n as usize - 2).map(|f| f.gap),
        };
        let gap = match frame.gap {
            0 => old_gap.unwrap_or(40),
            g => g.max(0) as u32,
        };
        if number == 1 {
            image.data = canvas;
            image.root_gap = gap;
        } else {
            let updated = ImageFrame {
                number,
                gap,
                data: canvas,
            };
            if append {
                image.frames.push(updated);
            } else {
                image.frames[number as usize - 2] = updated;
            }
        }
        // Eviction operates on whole animations, including composited frames.
        image.transient |= frame.transient;
        let current = number == image.current_frame + 1;
        image.hidden_frame_edited |= changed && !current && !append;
        self.enforce_limits();
        Ok((current && changed, number))
    }

    /// Remove image by ID
    pub fn remove(&mut self, id: u32) -> Option<TerminalImage> {
        self.unnamed.remove(&id);
        let removed = self.images.remove(&id);
        if let Some(ref img) = removed {
            self.total_bytes = self.total_bytes.saturating_sub(image_byte_size(img));
        }
        removed
    }

    /// Remove all images
    pub fn clear(&mut self) {
        self.images.clear();
        self.video_spare = Vec::new();
        self.unnamed.clear();
        self.placed.clear();
        self.evicted = false;
        self.total_bytes = 0;
    }

    /// Check if image exists by ID
    pub fn contains(&self, id: u32) -> bool {
        self.images.contains_key(&id)
    }
}

impl Default for ImageRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Buffered control strings commit only after a complete terminator.
#[derive(Clone, Copy)]
enum StringCommand {
    Osc,
    Status,
    Termcap,
    Cursor,
    Tabs,
    Sync(bool),
}

/// APC parse state
enum ApcState {
    /// Normal state
    Normal,
    /// ESC detected
    Escape,
    Osc,
    DiscardOsc,
    LinuxPalette { value: u32, digits: u8 },
    /// ESC _ detected, collecting APC data
    InApc,
    /// Waiting for APC termination (ESC detected)
    ApcEscape,
    /// ESC P detected, collecting DCS params until final char (0x40-0x7E)
    DcsParams,
    BufferedDcs(StringCommand),
    StringEscape(StringCommand),
    DiscardDcs,
    /// Inside DCS sixel data (final char was 'q'). Bytes go directly to
    /// the SixelDecoder without touching vte, avoiding vte state bugs that
    /// cause sixel data to leak as printed text under streaming load.
    DcsData,
    /// ESC detected inside DCS data (potential ST = ESC \)
    DcsEscape,
}

/// Fractional wheel motion belongs to the target pane and reporting mode.
#[derive(Default)]
pub struct WheelRemainder {
    finger_started: bool,
    tracking: bool,
    vertical: f64,
    horizontal: f64,
}

impl WheelRemainder {
    /// Advance only the first vertical finger report. Carry the borrowed
    /// fraction into subsequent samples, including direction changes.
    pub fn finger_steps(&mut self, amount: f64) -> i32 {
        let steps = self.steps(crate::input::ScrollAxis::Vertical, amount, true);
        if amount == 0.0 {
            self.finger_started = false;
        } else if steps != 0 {
            self.finger_started = true;
        } else if !self.finger_started && self.vertical.abs() >= 0.5 {
            self.finger_started = true;
            let first = self.vertical.signum();
            self.vertical -= first;
            return first as i32;
        }
        steps
    }

    /// A partial step in the old direction must not eat a complete step
    /// back in a discrete list. PTY and scrollback deltas stay additive.
    pub fn menu_steps(&mut self, amount: f64) -> i32 {
        if self.vertical.is_sign_negative() != amount.is_sign_negative() {
            self.vertical = 0.0;
        }
        self.steps(crate::input::ScrollAxis::Vertical, amount, true)
    }

    pub fn steps(&mut self, axis: crate::input::ScrollAxis, amount: f64, tracking: bool) -> i32 {
        use crate::input::ScrollAxis;
        if self.tracking != tracking {
            *self = Self { tracking, ..Self::default() };
        }
        let remainder = match axis {
            ScrollAxis::Vertical => &mut self.vertical,
            ScrollAxis::Horizontal if tracking => &mut self.horizontal,
            ScrollAxis::Horizontal => return 0, // Local scrollback has only rows.
        };
        // A zero finger or continuous axis event ends this scroll sequence.
        if amount == 0.0 { *remainder = 0.0; return 0; }
        let total = *remainder + amount;
        // Six v120 deltas of 20 can sum to 0.9999999999999999.
        // Snap only floating-point noise, including after a direction change.
        let nearest = total.round();
        let total = if (total - nearest).abs() < 1e-12 { nearest } else { total };
        *remainder = total.fract();
        total.trunc().clamp(-1024.0, 1024.0) as i32
    }
}

type PreviewKey = (grid::ImagePlacement, (u64, u32), usize);

/// Terminal emulator
pub struct Terminal {
    /// Character grid
    pub grid: Grid,
    /// VT parser
    vt_parser: vte::Parser,
    /// PTY
    pty: Pty,
    /// Process group that last turned on input modes, and the modes before
    mode_owner: Option<(libc::pid_t, grid::InputModes)>,
    /// Read buffer
    read_buf: Vec<u8>,
    pending_output: std::ops::Range<usize>,
    /// Scroll offset (0=live, >0=viewing history)
    pub scroll_offset: usize,
    /// Text selection range
    pub selection: Option<Selection>,
    // Both endpoints can be outside the viewport while the middle is visible.
    drag_bounds: Option<[(u64, usize); 2]>,
    rendered_selection: Option<Selection>,
    rendered_match: Option<usize>,
    /// Internal clipboard
    pub clipboard: Clipboard,
    repeats: crate::input::repeat::Repeats,
    /// Image registry (Sixel, Kitty, etc.)
    pub images: ImageRegistry,
    /// DCS sequence handler (during Sixel parsing)
    pub dcs_handler: Option<DcsHandler>,
    /// Kitty graphics decoder (during APC parsing)
    pub kitty_decoder: Option<KittyDecoder>,
    /// APC parse state
    apc_state: ApcState,
    /// APC data buffer
    apc_buffer: Vec<u8>,
    /// Cell width (pixels, for image placement calculation)
    cell_width: u32,
    /// Cell height (pixels, for image placement calculation)
    cell_height: u32,
    /// Search state (None = search mode OFF)
    pub search: Option<SearchState>,
    /// Name entered for the tab, until the tab manager takes it
    pub tab_name: Option<String>,
    search_history: VecDeque<SearchEntry>,
    /// Copy mode state (None = normal mode)
    pub copy_mode: Option<CopyModeState>,
    /// Allow OSC 52 queries from applications in this pane.
    pub allow_clipboard_read: bool,
    /// Current directory (OSC 7)
    pub current_directory: Option<String>,
    #[cfg(test)]
    replies: std::cell::RefCell<Vec<u8>>,
    /// PTY response buffer (reused across parser calls)
    pty_response: Vec<u8>,
    /// Image IDs whose GPU textures need re-upload (image data changed for existing ID)
    pub dirty_image_ids: std::collections::HashSet<u32>,
    placement_order: std::cell::OnceCell<Vec<usize>>,
    /// Notification history (oldest first, max MAX_NOTIFICATIONS)
    pub notifications: VecDeque<Notification>,
    /// Monotonically increasing counter for notification toast detection
    pub notification_seq: u64,
    pub last_notification_seq: u64,
    /// Whether notifications are enabled (config: notifications.enabled)
    notifications_enabled: bool,
    /// Current progress bar properties
    pub progress: NotificationProgress,
    /// Pending OSC 99 notifications (incomplete, keyed by id)
    pending_notifications: HashMap<String, parser::PendingNotification>,
    /// Allow Kitty graphics remote file/shm transfers (from config)
    pub allow_kitty_remote: bool,
    file_job: Option<file_job::Job>,
    image_opener: Option<session_image::SessionImageOpener>,
    /// Kitty replies sent, for tests (the PTY's other end is the shell)
    #[cfg(test)]
    kitty_replies: std::cell::RefCell<Vec<String>>,
}

pub enum PaneUser {
    Local(u32, Option<std::fs::File>),
    Shared(std::sync::Arc<pty::session::Session>),
}

pub struct PendingPaste {
    text: String,
    bracketed: bool,
    group: Option<libc::pid_t>,
}

impl PendingPaste {
    fn matches(&self, text: &str, group: Option<libc::pid_t>, bracketed: bool) -> bool {
        self.text == text && self.group == group && self.bracketed == bracketed
    }
}

/// Split only the header. Text after it may contain any number of semicolons.
fn osc_text_fields(data: &[u8]) -> Option<([&[u8]; 3], usize)> {
    let end = memchr::memchr(b';', data)?;
    let cmd = &data[..end];
    let rest = &data[end + 1..];
    match cmd {
        b"0" | b"1" | b"2" | b"7" | b"1337" => Some(([cmd, rest, b""], 2)),
        b"8" | b"66" | b"99" | b"9" => {
            let split = memchr::memchr(b';', rest)?;
            let meta = &rest[..split];
            if cmd == b"9" && meta == b"4" { return None; } // Progress has numeric fields.
            Some(([cmd, meta, &rest[split + 1..]], 3))
        }
        _ => None,
    }
}

fn single_line_paste(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut separator = false;
    for ch in text.chars() {
        if matches!(ch, '\r' | '\n' | '\t' | '\u{2028}' | '\u{2029}') {
            separator = true;
        } else if !ch.is_control() {
            if separator && !result.is_empty() { result.push(' '); }
            result.push(ch);
            separator = false;
        }
    }
    result
}

/// Skip full blocks of terminal padding before the caller trims the remainder.
fn skip_padding_blocks(mut text: &str) -> &str {
    while let Some(prefix) = text.strip_suffix("        ") { text = prefix; }
    text
}

fn paste_payload(text: &str, bracketed: bool) -> std::borrow::Cow<'_, str> {
    // Preserve word boundaries without forwarding terminal controls to the PTY.
    let replace = |ch: char| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t');
    if !bracketed && !text.contains(|ch| ch == '\n' || replace(ch)) {
        return text.into();
    }
    let mut paste = String::with_capacity(text.len() + if bracketed { 12 } else { 0 });
    if bracketed { paste.push_str("\x1b[200~"); }
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' if !bracketed => {
                chars.next_if_eq(&'\n');
                paste.push('\r');
            }
            '\n' if !bracketed => paste.push('\r'),
            _ if replace(ch) => paste.push(' '),
            _ => paste.push(ch),
        }
    }
    if bracketed { paste.push_str("\x1b[201~"); }
    paste.into()
}

#[cfg(test)]
thread_local! {
    /// Bytes that went through the VT parser one by one
    static VTE_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// vte reports a truncated UTF-8 character but swallows the byte that ended
/// it. Parse that byte again unless it was a continuation byte.
fn advance_vte(parser: &mut vte::Parser, performer: &mut Performer, byte: u8) {
    #[cfg(test)]
    VTE_BYTES.with(|n| n.set(n.get() + 1));
    // vte drops bytes that cannot start a character. Show them as xterm does.
    if performer.grid.vt_ground && matches!(byte, 0x80..=0xc1 | 0xf5..) {
        vte::Perform::print(performer, '\u{fffd}');
        return;
    }
    match byte {
        0x1b | 0xc2..=0xf4 => performer.grid.vt_ground = false,
        0x18 | 0x1a => performer.grid.vt_ground = true,
        _ => {}
    }
    performer.printed = false;
    parser.advance(performer, byte);
    // ESC also ends a string, but its terminator still has to arrive.
    if byte == 0x1b { performer.grid.vt_ground = false; }
    // Printing DEL leaves the last character alone, so it must not replay.
    if performer.printed && byte & 0xc0 != 0x80 && byte != 0x7f && performer.grid.last_printed() == '\u{fffd}' {
        // The replay may leave the ground state.
        advance_vte(parser, performer, byte);
    }
}

/// Borrow the fields a command handler needs. The parsers stay free.
macro_rules! performer {
    ($terminal:ident) => {
        Performer::new(
            &mut $terminal.grid,
            &mut $terminal.clipboard,
            &$terminal.pty,
            &mut $terminal.dcs_handler,
            &mut $terminal.images,
            &mut $terminal.dirty_image_ids,
            $terminal.cell_width,
            $terminal.cell_height,
            &mut $terminal.current_directory,
            $terminal.allow_clipboard_read,
            &mut $terminal.pty_response,
            &mut $terminal.notifications,
            &mut $terminal.notification_seq,
            &mut $terminal.progress,
            &mut $terminal.pending_notifications,
            &$terminal.notifications_enabled,
        )
    };
}

/// Last cell that two UTF-8 bytes can express in mouse mode 1005
const MAX_UTF8_MOUSE_CELL: usize = 2014;

impl Terminal {
    /// Initialize terminal and spawn shell
    #[cfg(test)]
    pub fn new(cols: usize, rows: usize) -> Result<Self> {
        Self::with_scrollback(cols, rows, 10000, "xterm-256color")
    }

    /// Initialize terminal with custom scrollback size and TERM setting
    #[cfg(test)]
    pub fn with_scrollback(
        cols: usize,
        rows: usize,
        max_scrollback: usize,
        term_env: &str,
    ) -> Result<Self> {
        Self::spawn((cols, rows), (0, 0), max_scrollback, term_env, &[], None)
    }

    /// Set the final geometry before exec. Shell startup can race the renderer.
    pub fn spawn(
        (cols, rows): (usize, usize), (cell_width, cell_height): (u32, u32),
        max_scrollback: usize, term_env: &str, extra_env: &[(&str, &str)], user: Option<PaneUser>,
    ) -> Result<Self> {
        let cols = cols.max(grid::MIN_COLUMNS);
        let mut grid = Grid::with_scrollback(cols, rows, max_scrollback);
        if cell_width > 0 && cell_height > 0 {
            grid.image_cell_size = Some((cell_width, cell_height));
        }
        let size = Self::window_size(cols, rows, cell_width, cell_height);
        let pty = if let Some(PaneUser::Shared(session)) = user {
            session.spawn(size).inspect_err(|e| log::warn!("Cannot open session pane: {e}"))?
        } else if let Some(PaneUser::Local(uid, directory)) = user {
            Pty::spawn_as_user(size, term_env, extra_env, uid, directory)
                .inspect_err(|err| log::warn!("Failed to create a PTY for UID {uid}: {err:#}"))?
        } else {
            Pty::spawn_with_pixels(size.ws_col, size.ws_row, size.ws_xpixel, size.ws_ypixel, term_env, extra_env)?
        };

        Ok(Self::from_grid(grid, cell_width, cell_height, pty))
    }

    #[cfg(test)]
    pub(crate) fn for_test(cols: usize, rows: usize) -> Self {
        Self::test_with_scrollback(cols, rows, 10000)
    }

    #[cfg(test)]
    pub(crate) fn test_with_scrollback(cols: usize, rows: usize, history: usize) -> Self {
        let grid = Grid::with_scrollback(cols.max(grid::MIN_COLUMNS), rows, history);
        Self::from_grid(grid, 0, 0, Pty::detached())
    }

    /// Also returns a file with the input that the application would get
    #[cfg(test)]
    pub(crate) fn test_with_sink(cols: usize, rows: usize) -> (Self, std::fs::File) {
        let sink = tempfile::tempfile().unwrap();
        let pty = Pty::with_sink(sink.try_clone().unwrap());
        (Self::from_grid(Grid::with_scrollback(cols, rows, 1000), 0, 0, pty), sink)
    }

    fn from_grid(grid: Grid, cell_width: u32, cell_height: u32, pty: Pty) -> Self {
        Self {
            grid,
            vt_parser: vte::Parser::new(),
            pty,
            mode_owner: None,
            read_buf: vec![0u8; READ_BUF_SIZE],
            pending_output: 0..0,
            scroll_offset: 0,
            selection: None,
            drag_bounds: None,
            rendered_selection: None,
            rendered_match: None,
            clipboard: Clipboard::default(),
            repeats: Default::default(),
            images: ImageRegistry::new(),
            dcs_handler: None,
            kitty_decoder: None,
            apc_state: ApcState::Normal,
            apc_buffer: Vec::new(),
            cell_width,
            cell_height,
            search: None,
            tab_name: None,
            search_history: VecDeque::new(),
            copy_mode: None,
            allow_clipboard_read: crate::config::SecurityConfig::default().allow_clipboard_read,
            current_directory: None,
            #[cfg(test)]
            replies: Default::default(),
            pty_response: Vec::with_capacity(256),
            dirty_image_ids: Default::default(),
            placement_order: Default::default(),
            notifications: VecDeque::new(),
            notification_seq: 0,
            last_notification_seq: 0,
            notifications_enabled: true,
            progress: Default::default(),
            pending_notifications: HashMap::new(),
            allow_kitty_remote: crate::config::SecurityConfig::default().allow_kitty_remote,
            file_job: None,
            image_opener: None,
            #[cfg(test)]
            kitty_replies: Default::default(),
        }
    }

    fn window_size(cols: usize, rows: usize, width: u32, height: u32) -> nix::pty::Winsize {
        let clamp = |n: usize| n.min(u16::MAX as usize) as u16;
        nix::pty::Winsize {
            ws_col: clamp(cols), ws_row: clamp(rows),
            ws_xpixel: clamp(cols.saturating_mul(width as usize)),
            ws_ypixel: clamp(rows.saturating_mul(height as usize)),
        }
    }

    /// Set cell size (for image placement calculation)
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        self.resize_with_cells(self.grid.cols(), self.grid.rows(), width, height);
    }

    /// Reflow once using the final grid and pixel dimensions, then notify the PTY.
    pub fn resize_with_cells(&mut self, cols: usize, rows: usize, width: u32, height: u32) {
        let cols = cols.max(grid::MIN_COLUMNS);
        if (cols, rows, width, height) == (self.grid.cols(), self.grid.rows(), self.cell_width, self.cell_height) {
            return;
        }
        self.grid.set_image_cell_size((self.cell_width, self.cell_height), (width, height));
        self.cell_width = width;
        self.cell_height = height;
        self.apply_resize(cols, rows);
        self.grid.mark_all_dirty();
    }

    pub fn note_paste_key(&mut self) {
        self.clipboard.note_paste_key(self.pty.foreground_group());
    }

    /// Set clipboard file path
    pub fn set_clipboard_path(&mut self, path: &str) {
        self.clipboard.set_path(path);
    }

    /// Add a notification about the command that has just finished.
    pub fn notify_command(&mut self, done: grid::FinishedCommand) {
        if !self.notifications_enabled { return; }
        let grid::FinishedCommand { command, time, exit_code } = done;
        let title = match exit_code {
            Some(code) if code != 0 => format!("Command failed ({code})"),
            _ => "Command finished".to_string(),
        };
        let time = match time.as_secs() {
            s @ 0..60 => format!("{s} s"),
            s @ 60..3600 => format!("{} min {} s", s / 60, s % 60),
            s => format!("{} h {} min", s / 3600, s / 60 % 60),
        };
        let body = if command.is_empty() { time } else { format!("{command} ({time})") };
        self.notifications.push_back(Notification {
            live: None, id: None, title, body, urgency: 1, timestamp: std::time::Instant::now(),
        });
        self.notification_seq += 1;
        if self.notifications.len() > MAX_NOTIFICATIONS { self.notifications.pop_front(); }
    }

    pub fn set_notifications_enabled(&mut self, enabled: bool) {
        self.notifications_enabled = enabled;
        if !enabled {
            self.pending_notifications.clear();
        }
    }

    /// Get the UID of the logged-in user (walks process tree past login)
    pub fn logged_in_uid(&self) -> Option<u32> {
        self.pty.logged_in_uid()
    }

    pub fn pane_user(&mut self, inherit: bool) -> Option<PaneUser> {
        let uid = self.logged_in_uid()?;
        if let Some(session) = self.pty.session() { return Some(PaneUser::Shared(session.clone())); }
        self.pty.disable_handoff();
        Some(PaneUser::Local(uid, if inherit { self.pty.shell_directory(true) } else { None }))
    }

    pub fn session_poll(&self) -> Option<libc::pollfd> { self.pty.session_poll() }

    pub fn start_session(&mut self) -> Result<Option<Pty>> { self.pty.start_session() }

    pub fn note_session_input(&self) {
        if let Some(session) = self.pty.session() { session.activity(); }
    }

    pub fn ime_group(&self) -> Option<i32> {
        self.pty.ime_group()
    }

    pub fn ime_foreground_allowed(&self, owner: u32) -> bool {
        self.pty.ime_foreground_allowed(owner)
    }

    // ========== Dirty tracking ==========

    /// Check if any row needs redraw
    #[inline]
    #[cfg(test)]
    pub fn has_dirty_rows(&self) -> bool {
        self.grid.has_dirty_rows()
    }

    /// Clear all dirty flags (call after rendering)
    #[inline]
    pub fn clear_dirty(&mut self) {
        self.grid.clear_dirty();
    }

    /// Mark all rows as dirty (for full screen redraw)
    #[inline]
    pub fn mark_all_dirty(&mut self) {
        self.grid.mark_all_dirty();
    }

    /// Resize terminal (when font size changes)
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.max(grid::MIN_COLUMNS);
        if (new_cols, new_rows) != (self.grid.cols(), self.grid.rows()) {
            self.apply_resize(new_cols, new_rows);
        }
    }

    fn apply_resize(&mut self, new_cols: usize, new_rows: usize) {
        info!(
            "Terminal resize: {}x{} -> {}x{}",
            self.grid.cols(),
            self.grid.rows(),
            new_cols,
            new_rows
        );

        // Release the old viewport before a height change makes its bottom
        // rows unreachable to compact_history.
        if new_rows < self.grid.rows() {
            self.grid.compact_history(self.scroll_offset, 0);
        }
        // Static image producers may have exited. Keep the decoded pixels
        // and let the grid move their placements along with the text.
        let top = self.grid.scrollback_len().saturating_sub(self.scroll_offset);
        // Rewrapped text no longer lines up in a rectangle.
        if new_cols != self.grid.cols() && self.selection.is_some_and(|s| s.block) { self.clear_selection(); }
        let block = self.selection.is_some_and(|s| s.block);
        let bounds = self.selection_bounds();
        // Follow the place where a line selection began, not its first row.
        let anchor = self.copy_mode.filter(|cm| cm.selecting).map(|cm| (cm.anchor_row, cm.anchor_col))
            .or(bounds.map(|b| b[0]));
        let oldest = self.oldest_history_line();
        let position = |(row, col): (u64, usize)| {
            row.checked_sub(oldest).map_or((0, 0), |r| (r as usize, col))
        };
        // A rectangle keeps its columns when a corner left the history.
        let corner = |point: (u64, usize)| if block { (position(point).0, point.1) } else { position(point) };
        // A partial scan's first hit isn't the user's navigation target.
        let target = self.search.as_ref().and_then(|s| match s.work.as_deref().map(|w| &w.action) {
            Some(SearchAction::Navigate { resume, .. }) => resume.map(position),
            Some(SearchAction::Reflow { target }) =>
                target.map(|(row, col)| position((s.first_line + row as u64, col))),
            Some(SearchAction::Submit) => None,
            None => self.current_match_line(),
        });
        let mut points = [
            (self.scroll_offset > 0).then_some((top, 0)),
            anchor.map(corner),
            bounds.map(|b| corner(b[1])),
            target,
            // Before selection starts the copy cursor is independent of
            // both ends of an existing mouse selection.
            self.copy_mode.map(|cm| (top + cm.cursor_row, cm.cursor_col)),
        ];
        let searched = self.search.as_ref().is_some_and(|s| s.submitted);
        self.grid.line_editor |= self.pty.reads_keys();
        self.grid.resize_tracking(new_cols, new_rows, &mut points);
        self.grid.line_editor = false;
        self.placement_order.take();
        self.images.sync_placements(self.grid.placed_image_ids());

        let history = self.grid.scrollback_len();
        if self.scroll_offset > 0 {
            self.scroll_offset = history.saturating_sub(points[0].map_or(0, |p| p.0));
        }
        let top = history - self.scroll_offset;
        let visible = |(r, c): (usize, usize)| {
            let row = r.checked_sub(top)?;
            (row < new_rows).then_some((row, c))
        };
        let oldest = self.oldest_history_line();
        let selecting = self.copy_mode.is_some_and(|cm| cm.selecting);
        if let Some(cm) = &mut self.copy_mode {
            if let Some((r, c)) = points[4].and_then(visible) {
                cm.cursor_row = r;
                cm.cursor_col = c;
            } else {
                cm.selecting = false;
                cm.cursor_row = cm.cursor_row.min(new_rows.saturating_sub(1));
                cm.cursor_col = cm.cursor_col.min(new_cols.saturating_sub(1));
            }
            if selecting {
                if let Some((r, c)) = points[1] {
                    cm.anchor_row = oldest + r as u64;
                    cm.anchor_col = c;
                } else {
                    cm.selecting = false;
                }
                self.selection = cm.get_selection(&self.grid, self.scroll_offset);
                self.drag_bounds = None;
            }
        }
        if !selecting {
            let absolute = |(r, c): (usize, usize)| (oldest + r as u64, c);
            self.project_selection(points[1].zip(points[2]).map(|(a, b)| [absolute(a), absolute(b)]), block);
        }
        if let Some(s) = self.search.as_mut().filter(|s| s.pending()) {
            // Restart on the new rows, preserving the compiled pattern and
            // queued moves. Let advance_search finish the jump as usual.
            let work = s.work.as_mut().unwrap();
            match &mut work.action {
                SearchAction::Submit => {}
                SearchAction::Navigate { resume, .. } => *resume = points[3].map(|(r, c)| (oldest + r as u64, c)),
                SearchAction::Reflow { target } => *target = points[3],
            }
            work.next = 0;
            work.line.clear();
            work.columns.clear();
            work.rows.clear();
            s.matches.clear();
            s.removed_matches = 0;
            s.current_match = 0;
            s.first_line = oldest;
        } else if searched {
            self.begin_search(SearchAction::Reflow { target: points[3] });
            self.search_slice();
        }

        // Resize PTY last — sends SIGWINCH to child, which may
        // immediately send a new Kitty image at the new dimensions
        let size = Self::window_size(new_cols, new_rows, self.cell_width, self.cell_height);
        if let Err(e) = self.pty.resize_with_pixels(size.ws_col, size.ws_row, size.ws_xpixel, size.ws_ypixel) {
            log::warn!("PTY resize failed: {}", e);
        }
        if self.grid.modes.size_updates {
            self.write_response(self.grid.size_report(self.cell_width, self.cell_height).as_bytes());
        }
    }

    // Append after any unparsed suffix. Never compact during a frame or
    // replace bytes left over at the parser budget or a sync boundary.
    fn read_more(&mut self, limit: usize) -> Result<()> {
        if self.pending_output.is_empty() {
            self.pending_output = 0..0;
        }
        let start = self.pending_output.end;
        let end = self.read_buf.len().min(start.saturating_add(limit));
        if start < end {
            let count = crate::latency::video(crate::latency::VideoStage::Read, || {
                self.pty.read(&mut self.read_buf[start..end])
            })?;
            self.pending_output.end += count;
        }
        Ok(())
    }

    /// A single nonblocking read. Only the event loop may parse these
    /// bytes, so the grid stays consistent throughout frame submission.
    pub fn prefetch_pty(&mut self) {
        if let Err(e) = self.read_more(READ_BUF_SIZE) {
            log::warn!("PTY prefetch failed: {e}");
        }
    }

    /// Process PTY output and update Grid
    ///
    /// Return the number of bytes consumed by the parser.
    pub fn process_pty_output(&mut self, budget: usize) -> Result<usize> {
        if budget == 0 { return Ok(0); }
        self.grid.frame_complete = false;
        let colors = self.grid.colors;
        if self.file_pending() {
            let initial_cursor = (self.grid.cursor_row, self.grid.cursor_col);
            let previous_total = self.grid.scrollback_total();
            self.grid.edited_from = u64::MAX;
            self.grid.follow_output_pending = false;
            self.poll_file();
            if !self.file_pending() {
                self.finish_output_batch(initial_cursor, previous_total, colors);
            }
            if self.grid.output_changed { self.grid.defer_sync_redraw(); }
            return Ok(0);
        }
        if self.pending_output.is_empty() {
            // Drain queued writes in one syscall, but keep the smaller parser
            // quantum for input fairness. Retain the suffix across sync frames.
            const READ_AHEAD: usize = 24 * 1024;
            self.read_more(budget.max(READ_AHEAD))?;
        }
        let start = self.pending_output.start;
        let end = self.pending_output.end.min(start.saturating_add(budget));
        if start == end { return Ok(0); }
        let range = start..end;
        let initial_cursor = (self.grid.cursor_row, self.grid.cursor_col);
        let previous_total = self.grid.scrollback_total();
        let placements = self.grid.image_placements.len();
        let alternate = self.grid.is_alternate_screen();
        let image_seq = self.images.seq;
        let image_count = self.images.images.len();
        self.grid.edited_from = u64::MAX;
        self.grid.follow_output_pending = false;
        // A program that was killed, or a lost SSH connection, leaves mouse
        // and key reports on, which then end up as text at the prompt.
        if let Some((_, before)) = self.mode_owner.take_if(|(group, _)| self.pty.group_ended(*group)) {
            self.grid.restore_input_modes(before);
        }
        let consumed = self.process_output_range(range);
        self.note_mode_owner();
        self.pending_output.start = consumed;
        self.finish_reset();
        self.finish_output_batch(initial_cursor, previous_total, colors);
        self.refresh_indexed_images();
        // Text edits and scrolling can remove placements. A put can also
        // replace one without changing the count, including at the cap.
        if self.grid.placement_added || self.grid.image_placements.len() != placements
            || self.grid.is_alternate_screen() != alternate
            || self.images.seq != image_seq || self.images.images.len() != image_count
        {
            self.sync_image_placements();
        }
        if self.grid.output_changed { self.grid.defer_sync_redraw(); }
        Ok(consumed - start)
    }

    fn note_mode_owner(&mut self) {
        let Some(before) = self.grid.modes_before.take() else { return };
        let Some(group) = self.pty.foreground_group() else { return };
        if self.mode_owner.as_ref().is_none_or(|(owner, _)| *owner != group) {
            self.mode_owner = Some((group, before));
        }
    }

    fn finish_output_batch(
        &mut self,
        initial_cursor: (usize, usize),
        previous_total: u64,
        colors: grid::DynamicColors,
    ) {
        // Only the cursor at the end of this PTY batch is presented.
        self.grid.output_changed |= self.grid.cursor_visible()
            && initial_cursor != (self.grid.cursor_row, self.grid.cursor_col);
        let added = self.grid.scrollback_total().saturating_sub(previous_total) as usize;
        if self.scroll_offset > 0 {
            let anchored = self.scroll_offset.saturating_add(added);
            let follow = self.grid.follow_output_pending && self.search.is_none()
                && self.copy_mode.is_none() && self.selection.is_none();
            // Offsets count backwards from the new end of history, even
            // when we immediately follow output or switch screens.
            self.scroll_offset = anchored.min(self.grid.scrollback_len());
            if self.grid.is_alternate_screen() || follow {
                self.scroll_to_bottom();
            } else {
                if self.scroll_offset < anchored {
                    // The oldest row on screen was evicted.
                    self.clear_selection();
                    self.grid.mark_all_dirty();
                } else if self.scroll_offset < self.grid.rows() && self.grid.has_dirty_rows() {
                    // Live rows at the bottom of a history view have different display indices.
                    self.grid.mark_all_dirty();
                }
            }
        } else if added > 0 {
            self.drag_bounds = None;
        }
        self.update_search_after_output();
        if self.selection.is_some() && (colors.selection_fg != self.grid.colors.selection_fg
            || colors.selection_bg != self.grid.colors.selection_bg)
        {
            self.grid.output_changed = true;
            self.grid.mark_all_dirty();
        }
    }

    /// Stable order for both image passes. Already ordered placements
    /// need no allocation. Invalidate on placement sync and resize.
    pub fn placements_by_z(&self) -> impl Iterator<Item = &grid::ImagePlacement> + Clone {
        let placements = &self.grid.image_placements;
        let order = self.placement_order.get_or_init(|| {
            // Equal z uses ascending Kitty IDs. Internally assigned video
            // IDs count down, so keep anonymous frames in submission order.
            let key = |p: &grid::ImagePlacement| (p.z, if p.named { p.id } else { u32::MAX });
            if placements.windows(2).all(|pair| key(&pair[0]) <= key(&pair[1])) {
                return Vec::new();
            }
            let mut order: Vec<_> = (0..placements.len()).collect();
            order.sort_by_key(|&i| key(&placements[i]));
            order
        });
        (0..placements.len()).map(move |i| &placements[order.get(i).copied().unwrap_or(i)])
    }

    fn sync_image_placements(&mut self) {
        self.grid.placement_added = false;
        if self.grid.remove_orphaned_placements() {
            self.grid.mark_images_dirty();
            self.grid.output_changed = true;
        }
        self.placement_order.take();
        self.images.sync_placements(self.grid.placed_image_ids());
        self.dirty_image_ids.retain(|id| self.images.contains(*id));
    }

    pub fn has_buffered_output(&self) -> bool {
        self.file_pending() || !self.pending_output.is_empty()
    }

    pub fn flush_input(&self) {
        if let Err(e) = self.pty.flush_input() {
            log::debug!("PTY input: {e}");
        }
    }
    pub fn wants_write(&self) -> bool {
        self.pty.wants_write()
    }
    /// Whether the program can take another repeat of a held key.
    pub fn allows_repeat(&mut self) -> bool {
        self.repeats.allow(self.pty.input_unread(), std::time::Instant::now())
    }
    pub fn note_key(&mut self, repeat: bool) {
        if repeat { self.repeats.sent(self.pty.input_unread(), std::time::Instant::now()) } else { self.repeats = Default::default() }
    }
    pub fn child_failed(&self) -> bool {
        self.pty.failed()
    }

    pub fn finished(&self) -> bool {
        !self.pty.is_alive() && !self.has_buffered_output() && !self.pty.unread_output()
    }

    pub fn start_scroll_reader(&mut self) {
        self.pty.start_scroll_reader();
    }

    pub fn output_fd(&self) -> i32 {
        self.pty.output_fd()
    }

    pub fn pty_fd(&self) -> i32 {
        self.pty.master_fd()
    }

    /// Process text and CSI until a frame ends or a string command starts.
    /// Return the position of its ESC, or of an ESC that ends the range.
    fn process_vte_range(&mut self, range: std::ops::Range<usize>) -> usize {
        self.pty_response.clear();

        let mut performer = performer!(self);

        let mut next = range.start;
        while next < range.end {
            // Work on whole runs while VTE is in ground. Line ends and the
            // charset in the attribute reset of ncurses stay in ground.
            // Keep all other controls on the parser path. Before the first
            // visible change every character must reach print, which skips
            // identical text.
            if performer.grid.vt_ground && performer.grid.output_changed {
                while next < range.end {
                    let bytes = &self.read_buf[next..range.end];
                    let len = match bytes[0] {
                        b'\r' if bytes.get(1) == Some(&b'\n') => {
                            performer.line_feed(true);
                            2
                        }
                        0x1b => match performer.grid.simple_sgr(bytes) {
                            0 => match performer.short_csi(bytes) {
                                0 if bytes.starts_with(b"\x1b(B") => {
                                    performer.grid.set_charset_g0(grid::Charset::Ascii);
                                    3
                                }
                                len => len,
                            },
                            len => len,
                        },
                        b' '..=b'~' => performer.grid.put_ascii_prefix(bytes),
                        0xc2..=0xf4 => performer.grid.put_mixed_prefix(bytes),
                        b'\r' => {
                            performer.grid.carriage_return();
                            1
                        }
                        b'\n' => {
                            performer.line_feed(false);
                            1
                        }
                        // Programs reach nearby columns with these.
                        b'\t' | 0x08 => {
                            vte::Perform::execute(&mut performer, bytes[0]);
                            1
                        }
                        _ => break,
                    };
                    if len == 0 { break; }
                    next += len;
                }
            }
            if next == range.end { break; }
            let byte = self.read_buf[next];
            if byte == 0x1b {
                let bytes = &self.read_buf[next..range.end];
                if matches!(bytes.get(1), None | Some(b']' | b'_' | b'P')) {
                    let len = if performer.grid.vt_ground { performer.grid.simple_link(bytes) } else { 0 };
                    if len == 0 { break; }
                    next += len;
                    continue;
                }
                // Only ST completes a DCS.
                if bytes[1] != b'\\' { *performer.dcs_handler = None; }
            }
            // vte calls unhook before executing CAN/SUB.
            if matches!(byte, 0x18 | 0x1a) { *performer.dcs_handler = None; }
            advance_vte(&mut self.vt_parser, &mut performer, byte);
            next += 1;
            if performer.grid.frame_complete { break; }
        }

        drop(performer);

        self.flush_pty_response();

        next
    }

    fn finish_reset(&mut self) {
        if std::mem::take(&mut self.grid.just_reset) {
            self.kitty_decoder = None;
            self.scroll_offset = 0;
            self.clear_selection();
            self.search = None;
            self.search_history.clear();
            self.copy_mode = None;
        }
    }

    /// Dispatch text and CSI in bulk, and APC, DCS and OSC through a state
    /// machine that also accepts them split across reads.
    ///
    /// When in DcsData state (sixel streaming), uses a tight inner loop
    /// that scans for ESC/0x9C and feeds everything else to the decoder
    /// in bulk — avoiding per-byte match + Option check overhead.
    fn process_output_range(&mut self, range: std::ops::Range<usize>) -> usize {
        let n = range.end;
        self.pty_response.clear();
        let mut i = range.start;
        while i < n && !self.grid.frame_complete && !self.file_pending() {
            if matches!(self.apc_state, ApcState::Normal) {
                // Leave string commands and a final lone ESC to the state
                // machine, and every ESC while a DCS can still be cancelled.
                let end = if self.dcs_handler.is_none() { n } else {
                    memchr::memchr(0x1b, &self.read_buf[i..n]).map_or(n, |pos| i + pos)
                };
                let next = self.process_vte_range(i..end);
                if next != i {
                    i = next;
                    continue;
                }
            }
            // Copy the printable portion of an APC in one pass. Leave
            // ESC, CAN, SUB and C1 ST to the state machine below, including
            // when a terminator straddles two PTY reads.
            if matches!(self.apc_state, ApcState::InApc) {
                let data = &self.read_buf[i..n];
                if self.apc_buffer.is_empty() && !self.grid.just_reset {
                    if let Some(len) = self.kitty_decoder.as_mut().and_then(|d| d.try_continuation(data)) {
                        self.apc_state = ApcState::Normal;
                        i += len;
                        continue;
                    }
                }
                let end = memchr::memchr3(0x1b, 0x18, 0x1a, data).unwrap_or(data.len());
                let end = memchr::memchr(0x9c, &data[..end]).unwrap_or(end);
                let room = MAX_APC_BUFFER_SIZE.saturating_sub(self.apc_buffer.len());
                self.apc_buffer.extend_from_slice(&data[..end.min(room)]);
                i += end;
                if i == n { break; }
            }
            // Fast inner loop for sixel data: skip the outer match entirely
            // and scan for ESC (DCS terminator) in bulk.
            if matches!(self.apc_state, ApcState::DcsData) {
                if let Some(DcsHandler::Sixel(ref mut dec)) = self.dcs_handler {
                    while i < n {
                        let byte = self.read_buf[i];
                        if matches!(byte, 0x18 | 0x1a) {
                            i += 1;
                            self.dcs_handler = None;
                            self.apc_state = ApcState::Normal;
                            break;
                        }
                        if byte == 0x1B {
                            self.apc_state = ApcState::DcsEscape;
                            i += 1;
                            break;
                        } else if byte == 0x9C {
                            i += 1;
                            // Need to drop the mutable borrow before calling finish
                            break;
                        }
                        let used = dec.push_run(&self.read_buf[i..n]);
                        if used != 0 {
                            i += used;
                            continue;
                        }
                        dec.push(byte);
                        i += 1;
                    }
                    // Handle 0x9C (C1 ST) that broke out of the inner loop
                    if i > 0 && self.read_buf[i - 1] == 0x9C
                        && matches!(self.apc_state, ApcState::DcsData)
                    {
                        self.finish_dcs_sixel();
                        self.apc_state = ApcState::Normal;
                    }
                } else {
                    i += 1;
                }
                continue;
            }

            let byte = self.read_buf[i];
            i += 1;

            if matches!(byte, 0x18 | 0x1a) && !matches!(self.apc_state, ApcState::Normal) {
                if matches!(self.apc_state, ApcState::InApc | ApcState::ApcEscape) {
                    self.abort_kitty_chunk();
                }
                if matches!(self.apc_state, ApcState::Escape) {
                    // A cancelled query has no reply.
                    self.dcs_handler = None;
                    // Flush a partial UTF-8 character before dropping the pending ESC.
                    self.process_byte_with_vte(byte);
                }
                self.clear_control_buffer();
                self.vt_parser = vte::Parser::new();
                self.grid.vt_ground = true;
                self.dcs_handler = None;
                self.apc_state = ApcState::Normal;
                continue;
            }
            match self.apc_state {
                ApcState::Normal => {
                    if byte == 0x1B {
                        self.apc_state = ApcState::Escape;
                    } else {
                        self.process_byte_with_vte(byte);
                    }
                }
                ApcState::Escape => {
                    // These introducers bypass vte. Cancel any partial CSI,
                    // UTF-8 or DCS it was parsing before the intercepted ESC.
                    if matches!(byte, b']' | b'_' | b'P') {
                        self.dcs_handler = None;
                        // CAN flushes a truncated character and returns vte
                        // to ground. The next ESC clears its parameters.
                        self.process_byte_with_vte(0x18);
                    }
                    if byte == b']' {
                        self.apc_buffer.clear();
                        self.apc_state = ApcState::Osc;
                    } else if byte == b'_' {
                        self.apc_state = ApcState::InApc;
                        self.apc_buffer.clear();
                    } else if byte == b'P' {
                        self.apc_state = ApcState::DcsParams;
                        self.apc_buffer.clear();
                    } else if byte == 0x1B {
                        // A second ESC restarts the escape sequence. Keep it
                        // here so `ESC ESC ]` reaches the OSC handling below
                        // instead of vte, which truncates OSC at 1 KiB. The
                        // first one cancels a DCS and ends a partial character.
                        self.dcs_handler = None;
                        self.process_byte_with_vte(0x1B);
                    } else {
                        self.apc_state = ApcState::Normal;
                        // Only ST completes a DCS.
                        if byte != b'\\' { self.dcs_handler = None; }
                        self.process_byte_with_vte(0x1B);
                        self.process_byte_with_vte(byte);
                    }
                }
                // Linux console palette commands have no BEL or ST. Consume
                // precisely the index and six RGB digits, even across reads.
                ApcState::Osc if self.apc_buffer.is_empty() && byte == b'R' => {
                    self.grid.reset_palette_color(None);
                    self.apc_state = ApcState::Normal;
                }
                ApcState::Osc if self.apc_buffer.is_empty() && byte == b'P' => {
                    self.apc_state = ApcState::LinuxPalette { value: 0, digits: 0 };
                }
                ApcState::LinuxPalette { value, digits } => {
                    if let Some(nibble) = (byte as char).to_digit(16) {
                        let value = (value << 4) | nibble;
                        if digits == 6 {
                            let [index, r, g, b] = value.to_be_bytes();
                            self.grid.set_palette_color(index, r, g, b);
                            self.apc_state = ApcState::Normal;
                        } else {
                            self.apc_state = ApcState::LinuxPalette { value, digits: digits + 1 };
                        }
                    } else {
                        // The invalid byte may start text or a new escape.
                        self.apc_state = ApcState::Normal;
                        i -= 1;
                    }
                }
                ApcState::Osc | ApcState::DiscardOsc => {
                    if byte == 7 || byte == 0x1b {
                        self.apc_state = match (&self.apc_state, byte) {
                            (ApcState::Osc, 7) => {
                                self.finish_string(StringCommand::Osc, true);
                                ApcState::Normal
                            }
                            (ApcState::Osc, _) => ApcState::StringEscape(StringCommand::Osc),
                            (_, 7) => ApcState::Normal,
                            _ => ApcState::Escape,
                        };
                    } else if byte >= 0x20 {
                        // Keep controls and UTF-8 bytes on the original state
                        // machine. ASCII payloads can be appended in bulk.
                        let start = i - 1;
                        i += grid::printable_prefix(&self.read_buf[i..n]);
                        if matches!(self.apc_state, ApcState::DiscardOsc) { continue; }
                        let chunk = &self.read_buf[start..i];
                        let len = self.apc_buffer.len() + chunk.len();
                        if len <= 65536 || (len <= 10 * 1024 * 1024 + 128
                            && self.apc_buffer.iter().chain(chunk).take(3).copied().eq(*b"52;"))
                        {
                            self.apc_buffer.extend_from_slice(chunk);
                        } else {
                            self.apc_buffer = Vec::new();
                            self.apc_state = ApcState::DiscardOsc;
                        }
                    }
                }
                ApcState::InApc => {
                    if byte == 0x1B {
                        self.apc_state = ApcState::ApcEscape;
                    } else if byte == 0x9C {
                        self.process_apc();
                        self.apc_state = ApcState::Normal;
                    } else if self.apc_buffer.len() < MAX_APC_BUFFER_SIZE {
                        self.apc_buffer.push(byte);
                    }
                }
                ApcState::ApcEscape => {
                    if byte == b'\\' {
                        self.process_apc();
                        self.apc_state = ApcState::Normal;
                    } else {
                        // ESC starts a new sequence. Reprocess its final or introducer.
                        self.abort_kitty_chunk();
                        self.clear_control_buffer();
                        self.apc_state = ApcState::Escape;
                        i -= 1;
                    }
                }
                ApcState::DcsParams => {
                    if byte == 0x1b {
                        self.clear_control_buffer();
                        self.apc_state = ApcState::Escape;
                    } else if (0x40..=0x7E).contains(&byte) {
                        let command = match (self.apc_buffer.as_slice(), byte) {
                            (b"1$", b't') => Some(StringCommand::Cursor),
                            (b"2$", b't') => Some(StringCommand::Tabs),
                            (b"=1", b's') => Some(StringCommand::Sync(true)),
                            (b"=2", b's') => Some(StringCommand::Sync(false)),
                            (b"$", b'q') => Some(StringCommand::Status),
                            (b"+", b'q') => Some(StringCommand::Termcap),
                            _ => None,
                        };
                        if let Some(command) = command {
                            self.apc_buffer.clear();
                            self.apc_state = ApcState::BufferedDcs(command);
                        } else if byte == b'q' && self.apc_buffer.iter().all(|b| b.is_ascii_digit() || *b == b';') {
                            trace!("Sixel DCS started (direct)");
                            let params = SixelDecoder::params_from_text(&self.apc_buffer);
                            self.dcs_handler = Some(DcsHandler::Sixel(
                                SixelDecoder::with_registers(&params, self.grid.sixel_registers.as_ref()),
                            ));
                            self.apc_state = ApcState::DcsData;
                        } else {
                            self.process_byte_with_vte(0x1B);
                            self.process_byte_with_vte(b'P');
                            for &b in &self.apc_buffer.clone() {
                                self.process_byte_with_vte(b);
                            }
                            self.process_byte_with_vte(byte);
                            self.apc_state = ApcState::Normal;
                        }
                    } else if self.apc_buffer.len() < 4096 {
                        self.apc_buffer.push(byte);
                    } else {
                        self.clear_control_buffer();
                        self.apc_state = ApcState::DiscardDcs;
                    }
                }
                ApcState::BufferedDcs(command) => {
                    let limit = match command {
                        StringCommand::Sync(_) => 0,
                        StringCommand::Cursor => 128,
                        StringCommand::Status => 256,
                        _ => 65536,
                    };
                    if byte == 0x9c {
                        self.finish_string(command, false);
                        self.apc_state = ApcState::Normal;
                    } else if byte == 0x1b {
                        self.apc_state = ApcState::StringEscape(command);
                    } else if (0x20..=0x7e).contains(&byte) && self.apc_buffer.len() < limit {
                        self.apc_buffer.push(byte);
                    } else {
                        self.clear_control_buffer();
                        self.apc_state = ApcState::DiscardDcs;
                    }
                }
                ApcState::StringEscape(command) => {
                    if byte == b'\\' {
                        self.finish_string(command, false);
                        self.apc_state = ApcState::Normal;
                    } else {
                        // A new escape sequence cancels this string. Replay its first byte.
                        self.clear_control_buffer();
                        self.apc_state = ApcState::Escape;
                        i -= 1;
                    }
                }
                ApcState::DiscardDcs => {
                    if byte == 0x1b {
                        self.apc_state = ApcState::Escape;
                    } else if byte == 0x9c {
                        self.apc_state = ApcState::Normal;
                    }
                }
                ApcState::DcsData => {
                    // Fallback (shouldn't reach here due to fast path above)
                    unreachable!("DcsData handled by fast inner loop");
                }
                ApcState::DcsEscape => {
                    if byte == b'\\' {
                        self.finish_dcs_sixel();
                        self.apc_state = ApcState::Normal;
                    } else {
                        // ESC starts a new sequence. Reprocess its final or introducer.
                        self.dcs_handler = None;
                        self.clear_control_buffer();
                        self.apc_state = ApcState::Escape;
                        i -= 1;
                    }
                }
            }
        }
        i
    }

    /// Process single byte with vte parser (used in slow path)
    fn process_byte_with_vte(&mut self, byte: u8) {
        self.pty_response.clear();

        let mut performer = performer!(self);
        advance_vte(&mut self.vt_parser, &mut performer, byte);

        self.flush_pty_response();
    }

    fn finish_string(&mut self, command: StringCommand, bell: bool) {
        self.pty_response.clear();
        let mut performer = performer!(self);
        match command {
            StringCommand::Osc => performer.dispatch_osc_bytes(&self.apc_buffer, bell),
            StringCommand::Status => performer.handle_decrqss(&self.apc_buffer),
            StringCommand::Termcap => performer.handle_xtgettcap(&self.apc_buffer),
            StringCommand::Cursor => self.grid.restore_cursor_report(&self.apc_buffer),
            StringCommand::Tabs => self.grid.restore_tab_stops(&self.apc_buffer),
            StringCommand::Sync(enable) => self.grid.set_synchronized_update(enable),
        }
        self.flush_pty_response();
        self.clear_control_buffer();
    }

    // Reuse the common small buffer without pinning megabytes after a
    // large clipboard copy, image command or cancelled control string.
    fn clear_control_buffer(&mut self) {
        self.apc_buffer.clear();
        if self.apc_buffer.capacity() > 65536 { self.apc_buffer = Vec::new(); }
    }

    /// Finish a DCS sixel sequence that was handled directly (bypassing vte).
    /// Mirrors the unhook logic in parser.rs but operates on Terminal fields.
    fn finish_dcs_sixel(&mut self) {
        self.grid.output_changed = true;
        if let Some(DcsHandler::Sixel(decoder)) = self.dcs_handler.take() {
            performer!(self).finish_sixel(decoder);
        }
    }

    fn abort_kitty_chunk(&mut self) {
        // A cancelled standalone command does not interrupt another transfer.
        let Some(payload) = self.apc_buffer.strip_prefix(b"G") else { return };
        if self.kitty_decoder.is_some() && kitty::standalone_action(payload).is_none() {
            self.kitty_decoder = None;
        }
    }

    fn process_apc(&mut self) {
        self.process_kitty_apc();
        self.images.prune_evicted(&mut self.grid);
        self.clear_control_buffer();
    }

    fn process_kitty_apc(&mut self) {
        self.finish_reset();
        // Kitty graphics: ESC _ G ... ST
        if self.apc_buffer.is_empty() || self.apc_buffer[0] != b'G' {
            return;
        }
        // Bytes past the cap were dropped; a cut payload would decode as a
        // padded image or a damaged command.
        if self.apc_buffer.len() >= MAX_APC_BUFFER_SIZE {
            // A discarded continuation leaves a hole in the transfer.
            // Do not consume the next image as another chunk of this one.
            self.abort_kitty_chunk();
            log::warn!("Kitty APC exceeds {} bytes, ignoring", MAX_APC_BUFFER_SIZE);
            return;
        }

        let payload = &self.apc_buffer[1..];
        log::trace!("Kitty APC received: {} bytes payload", payload.len());

        // A delete, put, animation, compose or feature query that arrives
        // during a chunked transfer is a command of its own, not the next
        // chunk. A delete aborts the transfer (spec); the others run on
        // their own and the transfer resumes afterwards.
        let suspended = match self.kitty_decoder.as_ref().and_then(|_| kitty::standalone_action(payload)) {
            Some('d') => {
                self.kitty_decoder = None;
                None
            }
            Some(_) => self.kitty_decoder.take(),
            None => None,
        };
        // A feature probe may name a different medium without transmitting
        // anything. Check for a replacement only after suspending its owner.
        if self.kitty_decoder.as_ref().is_some_and(|d| d.interrupted_by(payload)) {
            self.kitty_decoder = None;
        }

        let decoder = self.kitty_decoder.get_or_insert_with(KittyDecoder::new);
        let (done, response) = decoder.process_with_spare(payload, &mut self.images.video_spare);
        if let Some(resp) = response {
            self.write_response(&resp);
        }
        if done {
            // Partially transferred images have no visible state. Preserve
            // any redraw already requested by text or other commands.
            self.finish_kitty_decode();
        }
        if suspended.is_some() {
            // These commands carry no payload worth chunking; drop any rest.
            self.kitty_decoder = suspended;
        }
    }

    /// Finish Kitty decode processing
    fn finish_kitty_decode(&mut self) {
        use kitty::{KittyAction, ReplyKeys};

        let Some(decoder) = self.kitty_decoder.take() else {
            return;
        };
        let params = decoder.params();
        let action = params.action;
        let quiet = params.quiet;
        let number = params.number;
        let spec = KittyPlacement::from_params(params);
        // Per Kitty graphics spec: terminals must not emit responses
        // unless the client identified the command with i= or I=.
        let client_requested_response = params.id != 0 || number != 0;
        let mut reply = ReplyKeys {
            id: params.id,
            number,
            placement: params.placement_id,
            frame: if matches!(action, KittyAction::Frame | KittyAction::Animation) {
                params.frame_number
            } else {
                0
            },
        };

        if action == KittyAction::Unsupported {
            self.maybe_send_kitty_response(client_requested_response, quiet, reply, Err("EINVAL:unsupported action"));
            return;
        }
        if params.id != 0 && number != 0 {
            self.maybe_send_kitty_response(
                true,
                quiet,
                reply,
                Err("EINVAL:image id and image number are mutually exclusive"),
            );
            return;
        }

        // A feature query reports what bcon understands and changes nothing.
        if action == KittyAction::Query && params.feature.is_some() {
            let reply = ReplyKeys { id: params.id, ..Default::default() };
            self.maybe_send_kitty_response(params.id != 0, quiet, reply, Ok(&params.feature_keys));
            return;
        }

        // The image the command acts on. A transmission given only a number
        // creates a new image; any other command acts on the newest image
        // with that number.
        let creates = matches!(
            action,
            KittyAction::Transmit | KittyAction::TransmitAndDisplay | KittyAction::Query
        );
        let id = if params.id != 0 {
            params.id
        } else if number != 0 && !creates {
            match self.images.newest_with_number(number) {
                Some(id) => id,
                None => {
                    if action != KittyAction::Delete {
                        self.maybe_send_kitty_response(
                            true,
                            quiet,
                            reply,
                            Err("ENOENT:no image with this number"),
                        );
                    }
                    return;
                }
            }
        } else if number != 0 {
            self.images.next_id
        } else {
            self.images.unnamed_id()
        };
        if number != 0 && action != KittyAction::Query {
            reply.id = id;
        }

        log::trace!(
            "Kitty finish_decode: action={:?}, id={}, I={}, quiet={}, size={}x{}, placements={}",
            action,
            id,
            number,
            quiet,
            params.width,
            params.height,
            self.grid.image_placements.len()
        );

        // A Sixel or an anonymous Kitty frame has no client-visible ID.
        // An explicit transmission may claim that number, other operations
        // must behave as if the ID were absent.
        if !creates && action != KittyAction::Delete && self.images.unnamed.contains(&id) {
            self.maybe_send_kitty_response(client_requested_response, quiet, reply, Err("ENOENT:image not found"));
            return;
        }

        match action {
            KittyAction::Unsupported => unreachable!("validated above"),
            KittyAction::Delete => {
                let before = self.grid.image_placements.len();
                self.images.video_spare = Vec::new();
                // Default delete target is 'a' (all) per Kitty Graphics spec
                let target = params.delete_target.unwrap_or('a');
                let free_data = target.is_uppercase();
                let mut candidates: HashSet<u32> = HashSet::new();
                if target == 'A' {
                    candidates.extend(self.images.images.keys().copied());
                } else if matches!(target, 'C' | 'P' | 'X' | 'Y' | 'Z' | 'Q') {
                    candidates.extend(self.grid.image_placements.iter().map(|p| p.id));
                }
                match target {
                    'a' | 'A' => {
                        // Only what is on screen: images in scrollback stay.
                        let top = self.grid.scrollback_total();
                        self.grid.image_placements.retain(|p| {
                            p.is_sixel || p.is_virtual
                                || (!p.screen_fixed && p.row + p.covered_rows() as u64 <= top)
                        });
                    }
                    'i' | 'I' | 'n' | 'N' => {
                        self.grid.image_placements.retain(|p| {
                            !p.named || p.id != id || (params.placement_id != 0 && p.placement_id != params.placement_id)
                        });
                        if free_data {
                            candidates.insert(id);
                        }
                    }
                    'c' | 'C' => {
                        // Delete at cursor position (convert to absolute)
                        let screen_row = self.grid.cursor_row as u64;
                        let sb = self.grid.scrollback_total();
                        let col = self.grid.cursor_col;
                        self.grid.image_placements.retain(|p| {
                            let abs_row = screen_row + sb;
                            p.is_sixel || p.is_virtual || !(abs_row >= p.row && abs_row < p.row + p.height_cells as u64
                              && col >= p.col && col < p.col + p.width_cells)
                        });
                    }
                    'p' | 'P' => {
                        // Delete at specific cell (x=col, y=row, 1-based, convert to absolute)
                        let col = params.x.saturating_sub(1) as usize;
                        let screen_row = params.y.saturating_sub(1) as u64;
                        let sb = self.grid.scrollback_total();
                        self.grid.image_placements.retain(|p| {
                            let abs_row = screen_row + sb;
                            p.is_sixel || p.is_virtual || !(abs_row >= p.row && abs_row < p.row + p.height_cells as u64
                              && col >= p.col && col < p.col + p.width_cells)
                        });
                    }
                    'x' | 'X' => {
                        // Delete at column (no row conversion needed)
                        let col = params.x.saturating_sub(1) as usize;
                        self.grid.image_placements.retain(|p| {
                            p.is_sixel || p.is_virtual || !(col >= p.col && col < p.col + p.width_cells)
                        });
                    }
                    'y' | 'Y' => {
                        // Delete at row (1-based, convert to absolute)
                        let screen_row = params.y.saturating_sub(1) as u64;
                        let sb = self.grid.scrollback_total();
                        self.grid.image_placements.retain(|p| {
                            let abs_row = screen_row + sb;
                            p.is_sixel || p.is_virtual || !(abs_row >= p.row && abs_row < p.row + p.height_cells as u64)
                        });
                    }
                    'z' | 'Z' => {
                        // Delete by z-index
                        let z = params.z_index;
                        self.grid.image_placements.retain(|p| p.is_sixel || p.is_virtual || p.z != z);
                    }
                    'q' | 'Q' => {
                        // Delete at specific cell + z-index
                        let col = params.x.saturating_sub(1) as usize;
                        let screen_row = params.y.saturating_sub(1) as u64;
                        let sb = self.grid.scrollback_total();
                        let z = params.z_index;
                        self.grid.image_placements.retain(|p| {
                            let abs_row = screen_row + sb;
                            p.is_sixel || p.is_virtual || !(abs_row >= p.row && abs_row < p.row + p.height_cells as u64
                              && col >= p.col && col < p.col + p.width_cells
                              && p.z == z)
                        });
                    }
                    'r' | 'R' => {
                        // Delete by ID range (x <= id <= y)
                        let min_id = params.x;
                        let max_id = params.y;
                        self.grid.image_placements.retain(|p| {
                            !p.named || !(min_id..=max_id).contains(&p.id)
                        });
                        if free_data {
                            candidates.extend(self.images.images.keys().copied()
                                .filter(|id| (min_id..=max_id).contains(id)));
                        }
                    }
                    'f' | 'F' => {
                        if (params.id != 0 || number != 0) && !self.images.unnamed.contains(&id) {
                            self.delete_kitty_frame(id, params.frame_number, free_data);
                        }
                    }
                    _ => {}
                }
                if self.grid.image_placements.len() != before {
                    // Finish the delete before the next command can reuse a parent ID
                    // or evict a visible image based on stale placement information.
                    self.grid.remove_orphaned_placements();
                    self.images.placed = self.grid.placed_image_ids();
                    candidates.retain(|id| !self.images.placed.contains(id));
                    self.grid.output_changed = true;
                    self.grid.mark_images_dirty();
                } else {
                    // Uppercase deletes can also release transmit-only images.
                    candidates.retain(|&id| !self.grid.references_image(id));
                }
                for id in candidates {
                    self.images.remove(id);
                }
            }
            KittyAction::Display => {
                // Re-display of an existing image (a=p). Don't drop
                // superseded ids here — the image may still be owned by
                // another client that places it again later; let registry
                // LRU handle reclamation.
                let result = self.place_kitty_image(id, &spec).map(|_| "");
                self.maybe_send_kitty_response(client_requested_response, quiet, reply, result);
            }
            KittyAction::Query
            | KittyAction::Transmit
            | KittyAction::TransmitAndDisplay
            | KittyAction::Frame
            | KittyAction::Compose
            | KittyAction::Animation => {
                let recycle = (!client_requested_response && params.format == kitty::KittyFormat::Rgb
                    && (params.transmission == kitty::KittyTransmission::SharedMemory
                        || decoder.streaming_rgb())).then_some(params.transmission);
                let spare = std::mem::take(&mut self.images.video_spare);
                let command = file_job::Command {
                    action, quiet, client_requested_response, reply, number, recycle, spec,
                };
                let file = matches!(params.transmission,
                    kitty::KittyTransmission::File | kitty::KittyTransmission::TempFile);
                let heavy = decoder.slow_to_decode();
                let uid = if params.transmission != kitty::KittyTransmission::Direct
                    && nix::unistd::Uid::effective().is_root() {
                    self.pty.logged_in_uid()
                } else { None };
                let allow = self.allow_kitty_remote;
                let decode = move |slot: &mut Option<session_image::SessionImageOpener>| {
                    decoder.finish(id, allow, spare, |source, path, params, spare| {
                        session_image::SessionImageOpener::read(slot, uid, source, path, params, spare)
                            .map_err(|e| e.to_string())
                    })
                };
                // A large PNG or zlib payload can take 100 ms to decode.
                if file || (heavy && file_job::available()) {
                    let mut slot = self.image_opener.take();
                    self.start_file(command, if file { 5 } else { 60 }, move || {
                        let result = decode(&mut slot);
                        (slot, result)
                    });
                } else {
                    let result = decode(&mut self.image_opener);
                    self.complete_decode(command, result);
                }
            }
        }
    }

    fn complete_decode(&mut self, command: file_job::Command, decoded: Result<kitty::KittyDecodeResult, String>) {
        use kitty::{KittyAction, ReplyKeys};
        let file_job::Command { action, quiet, client_requested_response, reply, number, recycle, spec } = command;
        match decoded {
            // A query needs i= (kitty ignores one without it) and
            // stores nothing.
            Ok(_) if action == KittyAction::Query => {
                self.maybe_send_kitty_response(reply.id != 0, quiet, reply, Ok(""));
            }
            Ok(result) => {
                self.handle_kitty_result(
                    result,
                    action,
                    quiet,
                    client_requested_response,
                    reply,
                    number,
                    recycle,
                    &spec,
                );
            }
            Err(e) => {
                log::warn!("Kitty decode error: {}", e);
                // Decode errors with a code are passed on; file and
                // shared memory reads already carry one fixed reply.
                let has_code = e.starts_with("EINVAL:") || e == kitty::FILE_READ_ERROR;
                let message = if has_code { e.as_str() } else { "EINVAL:image transfer failed" };
                let reply = if action == KittyAction::Query {
                    ReplyKeys { number: 0, ..reply }
                } else {
                    reply
                };
                let requested = if action == KittyAction::Query { reply.id != 0 } else { client_requested_response };
                self.maybe_send_kitty_response(requested, quiet, reply, Err(message));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn test_output(&mut self, bytes: &[u8]) {
        for bytes in bytes.chunks(self.read_buf.len()) {
            self.read_buf[..bytes.len()].copy_from_slice(bytes);
            self.pending_output = 0..bytes.len();
            while self.has_buffered_output() { self.process_pty_output(bytes.len()).unwrap(); }
        }
    }

    #[cfg(test)]
    pub(crate) fn bench_edit(&mut self, id: u32, rect: [u32; 4], color: [u8; 4], damage: Option<[u32; 4]>) {
        let image = self.images.images.get_mut(&id).unwrap();
        let [x, y, w, h] = rect;
        for row in y..y + h {
            let start = ((row * image.width + x) * 4) as usize;
            for pixel in image.data[start..start + (w * 4) as usize].chunks_exact_mut(4) {
                pixel.copy_from_slice(&color);
            }
        }
        if let Some(damage) = damage { self.current_frame_changed(id, Some(damage)); }
    }

    fn current_frame_changed(&mut self, id: u32, rect: Option<[u32; 4]>) {
        let Some(image) = self.images.images.get_mut(&id) else { return };
        let before = image.scanout_key();
        image.revision = next_image_revision();
        image.previous_patch = image.patch.take();
        image.patch = rect.and_then(|[x, y, w, h]| {
            let width = w.min(image.width.saturating_sub(x));
            let height = h.min(image.height.saturating_sub(y));
            (width > 0 && height > 0 && (width < image.width || height < image.height))
                .then(|| ImagePatch { before, after: image.scanout_key(), rect: [x, y, width, height] })
        });
        self.dirty_image_ids.insert(id);
        if Self::image_visible(&self.grid, self.scroll_offset, image, image.patch.as_ref()) {
            self.grid.output_changed = true;
            self.grid.mark_images_dirty();
        }
    }

    fn delete_kitty_frame(&mut self, id: u32, number: u32, free: bool) {
        let Some(image) = self.images.images.get_mut(&id) else { return };
        if image.frames.is_empty() {
            if free {
                self.grid.retain_image_placements(|other| other != id);
                self.images.remove(id);
            }
            return;
        }

        // Each stored frame is already a complete canvas. Promote the next
        // one without compositing it again when deleting the root.
        let index = number.clamp(1, image.total_frames()) - 1;
        let removed = image.frames.remove(index.saturating_sub(1) as usize);
        let released = if index == 0 {
            image.root_gap = removed.gap;
            std::mem::replace(&mut image.data, removed.data)
        } else {
            removed.data
        };
        self.images.total_bytes = self.images.total_bytes.saturating_sub(released.capacity());
        for (i, frame) in image.frames.iter_mut().enumerate().skip(index.saturating_sub(1) as usize) {
            frame.number = i as u32 + 2;
        }
        // Deletion renumbers frames, including previously cached ones.
        if image.current_frame != index {
            image.revision = next_image_revision();
        }
        if image.current_frame > index {
            image.current_frame -= 1;
        } else if image.current_frame == index {
            image.current_frame = index.min(image.total_frames() - 1);
            self.current_frame_changed(id, None);
        }
    }

    /// Show image `id` as `spec` describes (a=p, and the display half of
    /// a=T). Returns the ids of placements it superseded.
    fn place_kitty_image(&mut self, id: u32, spec: &KittyPlacement) -> Result<Vec<u32>, &'static str> {
        let Some(image) = self.images.get(id) else {
            return Err("ENOENT:image not found");
        };
        let (width, height) = (image.width, image.height);
        // The next image in this batch must not evict this one.
        self.images.placed.insert(id);
        if spec.unicode_placement {
            // Spec: a virtual placement cannot also be relative.
            if spec.parent_id != 0 {
                return Err("EINVAL:a virtual placement cannot be relative");
            }
            self.place_virtual_image(id, spec.placement_id, spec.cols, spec.rows, spec.z);
            return Ok(Vec::new());
        }
        if spec.parent_id == 0 {
            let old = self.grid.placement_origin(id, spec.placement_id);
            let superseded = self.grid.place_image(
                id,
                spec.placement_id,
                width,
                height,
                self.cell_width,
                self.cell_height,
                grid::ImageMode::Kitty { no_cursor_move: spec.no_cursor_move, named: !self.images.unnamed.contains(&id) },
                spec.cols,
                spec.rows,
                spec.z,
                spec.cell_x,
                spec.cell_y,
                spec.src_x,
                spec.src_y,
                spec.src_w,
                spec.src_h,
            );
            // Relative placements follow their parent when it moves.
            if let (Some(old), Some(new)) = (old, self.grid.placement_origin(id, spec.placement_id)) {
                self.grid.move_relative_children(id, spec.placement_id, old, new);
            }
            return Ok(superseded);
        }

        // Relative placement: position relative to the parent placement
        let parent = self
            .grid
            .find_parent(spec.parent_id, spec.parent_placement_id)
            .ok_or("ENOPARENT:parent placement not found")?;
        let (parent_row, parent_col) = (parent.row, parent.col);
        self.grid.check_relative_chain(id, spec.placement_id, parent)?;
        if self.cell_width == 0 || self.cell_height == 0 {
            return Ok(Vec::new());
        }
        let old = self.grid.placement_origin(id, spec.placement_id);
        let mut placement = grid::ImagePlacement {
            is_sixel: false, named: true, clipped_top: 0, clipped_bottom: 0,
            id,
            row: (parent_row as i64 + spec.rel_v as i64).max(0) as u64,
            col: (parent_col as i64 + spec.rel_h as i64).max(0) as usize,
            width_cells: 0,
            height_cells: 0,
            pixel_width: width,
            pixel_height: height,
            screen_fixed: false,
            z: spec.z,
            offset_x: spec.cell_x.min(self.cell_width - 1),
            offset_y: spec.cell_y.min(self.cell_height - 1),
            src_x: spec.src_x,
            src_y: spec.src_y,
            src_w: spec.src_w,
            src_h: spec.src_h,
            req_cols: spec.cols,
            req_rows: spec.rows,
            is_virtual: false,
            placement_id: spec.placement_id,
            parent_id: spec.parent_id,
            parent_placement_id: spec.parent_placement_id,
            rel_h: spec.rel_h,
            rel_v: spec.rel_v,
        };
        (placement.width_cells, placement.height_cells) =
            placement.cells(self.cell_width, self.cell_height);
        let new = (placement.row, placement.col);
        self.grid.remove_placement(id, spec.placement_id);
        self.grid.push_placement(placement);
        if let Some(old) = old {
            self.grid.move_relative_children(id, spec.placement_id, old, new);
        }
        self.grid.mark_images_dirty();
        Ok(Vec::new())
    }

    /// Virtual placements describe how placeholder cells sample an image.
    /// They have no screen position and never advance the cursor.
    fn place_virtual_image(&mut self, id: u32, placement_id: u32, cols: u32, rows: u32, z: i32) {
        let Some(image) = self.images.get(id) else { return };
        self.grid.image_placements.retain(|p| {
            !p.is_virtual || (self.images.contains(p.id) && (p.id != id || p.placement_id != placement_id))
        });
        let mut placement = grid::ImagePlacement {
            is_sixel: false, named: true, clipped_top: 0, clipped_bottom: 0,
            id,
            row: 0,
            col: 0,
            width_cells: 0,
            height_cells: 0,
            pixel_width: image.width,
            pixel_height: image.height,
            screen_fixed: false,
            z,
            offset_x: 0,
            offset_y: 0,
            src_x: 0,
            src_y: 0,
            src_w: 0,
            src_h: 0,
            req_cols: cols,
            req_rows: rows,
            is_virtual: true,
            placement_id,
            parent_id: 0,
            parent_placement_id: 0,
            rel_h: 0,
            rel_v: 0,
        };
        // A virtual placement can omit either or both cell dimensions.
        // Use the same pixel-to-cell sizing as an ordinary placement.
        (placement.width_cells, placement.height_cells) =
            placement.cells(self.cell_width, self.cell_height);
        self.grid.push_placement(placement);
        self.grid.mark_images_dirty();
    }

    /// The colors palette indices of an indexed (f=8/16) image stand for.
    /// Kitty spec: 0-247 are the 256-color table, 248/249 the default
    /// background/foreground, 250-253 the selection and cursor colors and
    /// 254 the URL hover color. bcon blends selections into the cell and
    /// draws cursor text in the cell's colors, so those slots fall back to
    /// the default colors as the spec prescribes; 254 and 255 use the
    /// default foreground.
    fn indexed_palette(&self) -> IndexedPalette {
        let g = &self.grid;
        let rgb = |(r, g, b): (u8, u8, u8)| [r, g, b];
        let fg = rgb(g.osc_fg_color().unwrap_or(g.default_colors.fg));
        let bg = rgb(g.osc_bg_color().unwrap_or(g.default_colors.bg));
        let cursor = rgb(g.osc_cursor_color().unwrap_or(g.default_colors.cursor));
        let mut palette = [fg; 256];
        for (index, slot) in palette.iter_mut().enumerate().take(248) {
            *slot = rgb(g.get_palette_color(index as u8));
        }
        palette[248] = bg;
        palette[250] = fg;
        palette[251] = bg;
        palette[252] = cursor;
        palette[253] = bg;
        palette
    }

    /// Recolor indexed (f=8/16) images whose palette changed, so they follow
    /// OSC 4/10/11/12 color changes as the spec requires.
    pub(crate) fn refresh_indexed_images(&mut self) {
        if !std::mem::take(&mut self.grid.palette_changed) { return; }
        if !self.images.images.values().any(|i| i.indexed.is_some()) {
            return;
        }
        let palette = self.indexed_palette();
        let mut changed = false;
        for image in self.images.images.values_mut() {
            let Some(pixels) = image.indexed.as_mut() else { continue };
            if !pixels.refresh(&palette, &mut image.data) { continue; }
            image.revision = next_image_revision();
            self.dirty_image_ids.insert(image.id);
            changed = true;
        }
        if changed {
            self.grid.mark_images_dirty();
        }
    }

    /// Handle Kitty decode result.
    ///
    /// `client_requested_response` reflects whether the client identified the
    /// image with `i=` or `I=`. Per the Kitty graphics protocol, terminals
    /// must not emit responses for commands without one of those keys —
    /// chafa's transmissions omit both, so honoring this is what stops the
    /// "OK" reply from leaking into the shell's input as visible text.
    #[allow(clippy::too_many_arguments)]
    fn handle_kitty_result(
        &mut self,
        result: kitty::KittyDecodeResult,
        action: kitty::KittyAction,
        quiet: u8,
        client_requested_response: bool,
        reply: kitty::ReplyKeys,
        number: u32,
        recycle: Option<kitty::KittyTransmission>,
        spec: &KittyPlacement,
    ) {
        use kitty::{KittyAction, KittyDecodeResult};

        match result {
            KittyDecodeResult::Image(kitty_img) => {
                info!(
                    "Kitty image decode complete: {}x{} (id={}, I={}, indexed={:?})",
                    kitty_img.width, kitty_img.height, kitty_img.id, number, kitty_img.indexed,
                );
                let mut term_img =
                    TerminalImage::new(kitty_img.id, kitty_img.width, kitty_img.height, kitty_img.data);
                term_img.number = number;
                term_img.transient = kitty_img.transient;
                if let Some(has_alpha) = kitty_img.indexed {
                    let mut pixels = IndexedPixels::new(std::mem::take(&mut term_img.data), has_alpha);
                    let palette = self.indexed_palette();
                    term_img.data = pixels.colorize(&palette);
                    term_img.indexed = Some(pixels);
                }
                let img_id = term_img.id;

                // The GPU may still cache an older texture with this ID.
                self.dirty_image_ids.insert(img_id);
                if let Some(new) = self.images.relocate_unnamed(img_id) {
                    self.grid.rename_image(img_id, new);
                    self.dirty_image_ids.insert(new);
                } else if self.images.get(img_id).is_some() {
                    // Remove old placements for this ID (will be replaced)
                    if self.grid.retain_image_placements(|id| id != img_id) {
                        // Transmit-only places nothing in their stead.
                        self.grid.output_changed = true;
                        self.grid.mark_images_dirty();
                    }
                }
                self.images.insert_for_grid(&self.grid, term_img, client_requested_response);

                let mut result = Ok("");
                if action == KittyAction::TransmitAndDisplay {
                    match self.place_kitty_image(img_id, spec) {
                        // Reclaim covered anonymous video frames immediately.
                        // A client can still place a named image again.
                        Ok(superseded) => {
                            self.grid.output_changed = true;
                            for old_id in superseded {
                                if !self.images.unnamed.contains(&old_id) { continue; }
                                if let Some(old) = self.images.remove(old_id) {
                                    if recycle.is_some() && old.data.capacity() <= 8 * 1024 * 1024 {
                                        self.images.video_spare = old.data;
                                        // Preserve one complete shared-memory video frame
                                        // while waiting for the preceding page flip. A
                                        // synchronized update owns its own boundary.
                                        if recycle == Some(kitty::KittyTransmission::SharedMemory)
                                            && !self.grid.synchronized_update()
                                        {
                                            self.grid.frame_complete = true;
                                        }
                                    }
                                }
                                self.dirty_image_ids.insert(old_id);
                            }
                        }
                        Err(e) => result = Err(e),
                    }
                }
                self.maybe_send_kitty_response(client_requested_response, quiet, reply, result);
            }
            KittyDecodeResult::Frame(frame_data) => {
                info!(
                    "Kitty frame decode: image_id={}, frame={}, size={}x{}",
                    frame_data.image_id,
                    frame_data.frame_number,
                    frame_data.width,
                    frame_data.height
                );

                let id = frame_data.image_id;
                let rect = [frame_data.x, frame_data.y, frame_data.width, frame_data.height];
                let result = self.images.store_frame(&self.grid, frame_data);
                if matches!(result, Ok((true, _))) {
                    self.current_frame_changed(id, Some(rect));
                }
                let reply = kitty::ReplyKeys { frame: result.map_or(reply.frame, |(_, number)| number), ..reply };
                self.maybe_send_kitty_response(
                    client_requested_response,
                    quiet,
                    reply,
                    result.map(|_| ""),
                );
            }
            KittyDecodeResult::Compose(cmd) => {
                info!(
                    "Kitty compose: image_id={}, src_frame={} -> dst_frame={}",
                    cmd.image_id, cmd.src_frame, cmd.dst_frame
                );

                let result = match self.images.images.get_mut(&cmd.image_id) {
                    Some(image) => compose_frames(
                        image,
                        cmd.src_frame,
                        cmd.dst_frame,
                        cmd.src_x,
                        cmd.src_y,
                        cmd.dst_x,
                        cmd.dst_y,
                        cmd.width,
                        cmd.height,
                        cmd.compose_mode,
                    ),
                    None => Err("ENOENT:image not found".to_string()),
                };
                if matches!(result, Ok(true)) {
                    if let Some(image) = self.images.images.get_mut(&cmd.image_id) {
                        if image.current_frame + 1 == cmd.dst_frame {
                            self.current_frame_changed(cmd.image_id, Some([cmd.dst_x, cmd.dst_y, cmd.width, cmd.height]));
                        } else {
                            image.hidden_frame_edited = true;
                        }
                    }
                }
                let result = result.as_ref().map(|_| "").map_err(String::as_str);
                self.maybe_send_kitty_response(client_requested_response, quiet, reply, result);
            }
            KittyDecodeResult::Animation(cmd) => {
                info!(
                    "Kitty animation: image_id={}, state={}, frame={}, current={}, loops={}",
                    cmd.image_id, cmd.state, cmd.frame_number, cmd.current_frame, cmd.loop_count
                );

                let result = match self.images.images.get_mut(&cmd.image_id) {
                    None => Err("ENOENT:image not found"),
                    Some(image) if image.indexed.is_some() => {
                        Err("EINVAL:indexed color images cannot be animated")
                    }
                    Some(image) => {
                        let now = std::time::Instant::now();
                        // Gap for a specific frame: z=0 is ignored, a
                        // negative z makes the frame gapless.
                        if cmd.frame_number > 0 && cmd.gap != 0 {
                            let gap = cmd.gap.max(0) as u32;
                            if cmd.frame_number == 1 {
                                image.root_gap = gap;
                            } else if let Some(frame) =
                                image.frames.get_mut(cmd.frame_number as usize - 2)
                            {
                                frame.gap = gap;
                            }
                        }
                        // Current frame (c, 1-based); out of range is ignored
                        let mut changed = false;
                        if (1..=image.total_frames()).contains(&cmd.current_frame)
                            && cmd.current_frame - 1 != image.current_frame
                        {
                            image.current_frame = cmd.current_frame - 1;
                            image.last_frame_time = now;
                            changed = true;
                        }
                        if cmd.state > 0 {
                            let old = image.animation_state;
                            image.animation_state = match cmd.state {
                                1 => AnimationState::Stopped,
                                2 => AnimationState::Loading,
                                3 => AnimationState::Running,
                                _ => old,
                            };
                            if old == AnimationState::Stopped
                                && image.animation_state != AnimationState::Stopped
                            {
                                image.last_frame_time = now;
                            }
                            // Setting the state, stopping included, restarts
                            // the loop count (as kitty does).
                            image.current_loop = 0;
                        }
                        if cmd.loop_count > 0 {
                            image.loop_count = cmd.loop_count;
                        }
                        if changed {
                            self.current_frame_changed(cmd.image_id, None);
                        }
                        // kitty acknowledges only failures.
                        return;
                    }
                };
                self.maybe_send_kitty_response(client_requested_response, quiet, reply, result);
            }
        }
    }
}

/// Where and how a Kitty command displays an image (a=p, a=T)
#[derive(Debug, Clone, Copy)]
struct KittyPlacement {
    placement_id: u32,
    cols: u32,
    rows: u32,
    z: i32,
    cell_x: u32,
    cell_y: u32,
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
    no_cursor_move: bool,
    unicode_placement: bool,
    parent_id: u32,
    parent_placement_id: u32,
    rel_h: i32,
    rel_v: i32,
}

impl KittyPlacement {
    fn from_params(p: &kitty::KittyParams) -> Self {
        Self {
            placement_id: p.placement_id,
            cols: p.cols,
            rows: p.rows,
            z: p.z_index,
            cell_x: p.frame_x,
            cell_y: p.frame_y,
            src_x: p.x,
            src_y: p.y,
            src_w: p.src_w,
            src_h: p.src_h,
            no_cursor_move: p.do_not_move_cursor,
            unicode_placement: p.unicode_placement,
            parent_id: p.parent_id,
            parent_placement_id: p.parent_placement_id,
            rel_h: p.rel_h,
            rel_v: p.rel_v,
        }
    }
}

/// Check only until the first changed row. Equal translucent pixels can
/// still change coverage when blended, so leave them to the compositor.
fn unchanged_image_row(source: &[u8], target: &[u8], mode: u8) -> bool {
    if mode == 1 { return source == target; }
    source.chunks_exact(4).zip(target.chunks_exact(4))
        .all(|(s, d)| s[3] == 0 || (s[3] == 255 && s == d))
}

/// Frame uploads and frame-to-frame copies use the same straight-alpha
/// arithmetic, including rounding at each 8-bit compositing step.
fn compose_row(source: &[u8], target: &mut [u8], compose_mode: u8) {
    if compose_mode == 1 {
        target.copy_from_slice(source);
        return;
    }
    for (src, dst) in source.chunks_exact(4).zip(target.chunks_exact_mut(4)) {
        let alpha = src[3] as u32;
        if alpha == 255 {
            dst.copy_from_slice(src);
        } else if alpha > 0 {
            let dst_alpha = dst[3] as u32;
            // Keep full precision until the straight RGB channels are normalized.
            let src_weight = alpha * 255;
            let dst_weight = dst_alpha * (255 - alpha);
            let out = src_weight + dst_weight;
            for c in 0..3 {
                dst[c] = ((src[c] as u32 * src_weight
                    + dst[c] as u32 * dst_weight + out / 2) / out) as u8;
            }
            dst[3] = ((out + 127) / 255) as u8;
        }
    }
}

/// Compose (copy) rectangle from one frame to another
fn compose_frames(
    image: &mut TerminalImage,
    src_frame: u32,
    dst_frame: u32,
    src_x: u32,
    src_y: u32,
    dst_x: u32,
    dst_y: u32,
    width: u32,
    height: u32,
    compose_mode: u8,
) -> Result<bool, String> {
    if image.indexed.is_some() {
        return Err("EINVAL:indexed color images cannot be animated".into());
    }
    let frames = 1..=image.total_frames();
    if !frames.contains(&src_frame) || !frames.contains(&dst_frame) {
        return Err("ENOENT:frame not found".into());
    }
    let width = if width == 0 { image.width } else { width };
    let height = if height == 0 { image.height } else { height };
    if width > image.width
        || src_x.max(dst_x) > image.width - width
        || height > image.height
        || src_y.max(dst_y) > image.height - height
    {
        return Err("EINVAL:rectangle outside image".into());
    }
    if src_frame == dst_frame && src_x.abs_diff(dst_x) < width && src_y.abs_diff(dst_y) < height {
        return Err("EINVAL:overlapping rectangles".into());
    }
    // The protocol forbids overlap, including across rows of one frame.
    let stride = image.width as usize * 4;
    let bytes = width as usize * 4;
    let mut changed = false;
    for row in 0..height {
        let src = (src_y + row) as usize * stride + src_x as usize * 4;
        let dst = (dst_y + row) as usize * stride + dst_x as usize * 4;
        let from = src..src + bytes;
        let to = dst..dst + bytes;
        let [source, target] = match (src_frame, dst_frame) {
            (a, b) if a == b => {
                let data = if a == 1 { &mut image.data } else { &mut image.frames[a as usize - 2].data };
                data.get_disjoint_mut([from, to]).expect("validated disjoint rectangles")
            }
            (1, b) => [&mut image.data[from], &mut image.frames[b as usize - 2].data[to]],
            (a, 1) => [&mut image.frames[a as usize - 2].data[from], &mut image.data[to]],
            (a, b) => {
                let [first, second] = image.frames.get_disjoint_mut([a as usize - 2, b as usize - 2])
                    .expect("validated distinct frames");
                [&mut first.data[from], &mut second.data[to]]
            }
        };
        if !changed && unchanged_image_row(source, target, compose_mode) { continue; }
        changed = true;
        compose_row(source, target, compose_mode);
    }
    Ok(changed)
}

impl Terminal {
    pub fn set_visible(&mut self, visible: bool) {
        if self.grid.visible != visible {
            self.grid.visible = visible;
            if self.grid.modes.visibility_updates {
                self.write_response(self.grid.visibility_report());
            }
        }
    }

    fn flush_pty_response(&mut self) {
        if self.pty_response.is_empty() { return; }
        log::trace!("PTY response: {} bytes", self.pty_response.len());
        self.write_response(&self.pty_response);
        if self.pty_response.capacity() > 4096 { self.pty_response = Vec::new(); }
    }

    /// Write terminal response to PTY (DSR, device attributes, etc.)
    /// Uses write_all to ensure complete delivery
    fn write_response(&self, data: &[u8]) {
        #[cfg(test)]
        self.replies.borrow_mut().extend_from_slice(data);
        if let Err(e) = self.pty.write_all(data) {
            log::warn!("PTY response write failed: {}", e);
        }
    }

    /// Send a Kitty graphics response only when the spec permits it:
    /// the client must have identified the command with `i=` or `I=`
    /// (`client_requested_response`), and `q=2` always suppresses output.
    /// `result` is `Ok(extra keys)` for OK, `Err(message)` for a failure.
    fn maybe_send_kitty_response(
        &self,
        client_requested_response: bool,
        quiet: u8,
        keys: kitty::ReplyKeys,
        result: Result<&str, &str>,
    ) {
        if !client_requested_response || quiet >= 2 || (quiet == 1 && result.is_ok()) {
            return;
        }
        let resp = match result {
            Ok(extra) => kitty::make_response(keys, extra, "OK"),
            Err(message) => kitty::make_response(keys, "", message),
        };
        #[cfg(test)]
        self.kitty_replies.borrow_mut().push(String::from_utf8_lossy(&resp).into_owned());
        self.write_response(&resp);
    }

    /// Write data to PTY (for keyboard input forwarding)
    pub fn write_to_pty(&self, data: &[u8]) -> Result<usize> {
        self.pty.write(data)
    }

    /// Send SIGHUP to the child process (for graceful shutdown)
    pub fn send_sighup(&self) {
        self.pty.send_sighup();
    }

    /// Reset enhanced input modes (called by user via Ctrl+Shift+Escape)
    pub fn reset_enhanced_modes(&mut self) {
        self.grid.reset_enhanced_modes();
    }

    // ========== Scrollback control ==========

    fn selection_bounds(&self) -> Option<[(u64, usize); 2]> {
        let s = self.selection?;
        let top = copy_view_top(&self.grid, self.scroll_offset);
        // Copy mode clamps only the highlight, never the text to copy.
        if let Some(cm) = self.copy_mode.filter(|cm| cm.selecting) {
            return Some(cm.ends(&self.grid, self.scroll_offset));
        }
        Some(self.drag_bounds.unwrap_or([
            (top + s.anchor_row as u64, s.anchor_col),
            (top + s.end_row as u64, s.end_col),
        ]))
    }

    /// Clip only the highlight. Copying and reflow need both original ends.
    fn project_selection(&mut self, bounds: Option<[(u64, usize); 2]>, block: bool) {
        self.clear_selection();
        let Some([a, b]) = bounds else { return };
        let top = copy_view_top(&self.grid, self.scroll_offset);
        let bottom = top + self.grid.rows() as u64 - 1;
        if a.0.max(b.0) < top || a.0.min(b.0) > bottom { return; }
        let clip = |(row, col): (u64, usize)| {
            if row < top { (0, if block { col } else { 0 }) }
            else if row > bottom { (self.grid.rows() - 1, if block { col } else { self.grid.cols() - 1 }) }
            else { ((row - top) as usize, col) }
        };
        let (anchor_row, anchor_col) = clip(a);
        let (end_row, end_col) = clip(b);
        self.selection = Some(Selection { anchor_row, anchor_col, end_row, end_col, block });
        if a.0.min(b.0) < top || a.0.max(b.0) > bottom {
            self.drag_bounds = bounds;
        }
    }

    /// Report whether a new viewport needs painting, including for
    /// repeated shortcuts at either end of the scrollback.
    fn set_scroll_offset(&mut self, offset: usize) -> bool {
        if offset == self.scroll_offset { return false; }
        let bounds = self.selection_bounds();
        let block = self.selection.is_some_and(|s| s.block);
        self.move_view(offset);
        if let Some(cm) = self.copy_mode.as_ref().filter(|cm| cm.selecting) {
            self.selection = cm.get_selection(&self.grid, offset);
            self.drag_bounds = None;
        } else {
            self.project_selection(bounds, block);
        }
        true
    }

    /// Show the history row at `offset` first. The caller updates the
    /// selection, whose coordinates are display rows.
    pub fn move_view(&mut self, offset: usize) {
        let old = std::mem::replace(&mut self.scroll_offset, offset);
        self.grid.compact_history(old, offset);
        self.grid.mark_view_moved();
    }

    pub fn scroll_back(&mut self, n: usize) -> bool {
        self.set_scroll_offset(self.scroll_offset.saturating_add(n).min(self.grid.scrollback_len()))
    }

    pub fn scroll_forward(&mut self, n: usize) -> bool {
        self.set_scroll_offset(self.scroll_offset.saturating_sub(n))
    }

    /// User input may follow the live viewport independently of explicit navigation.
    pub fn follow_input(&mut self) {
        if self.grid.scroll_on_input && !self.grid.modes.inhibit_input_follow { self.scroll_to_bottom(); }
    }

    /// Erase the scrollback. The screen stays. Returns whether there was any.
    pub fn clear_history(&mut self) -> bool {
        if self.grid.is_alternate_screen() || self.grid.scrollback_len() == 0 { return false; }
        self.scroll_to_bottom();
        self.clear_selection();
        self.grid.erase_in_display(3);
        self.update_search_after_output();
        self.sync_image_placements();
        self.mark_all_dirty();
        true
    }

    /// Top and height of the visible part, as fractions of the whole
    /// history, while the view is scrolled back.
    pub fn scroll_position(&self) -> Option<(f32, f32)> {
        if self.scroll_offset == 0 { return None; }
        let history = self.grid.scrollback_len();
        let total = (history + self.grid.rows()) as f32;
        Some((history.saturating_sub(self.scroll_offset) as f32 / total, self.grid.rows() as f32 / total))
    }

    pub fn scroll_to_bottom(&mut self) {
        self.set_scroll_offset(0);
    }

    // ========== Text selection & clipboard ==========

    /// The visible selection and the off-screen copy anchor have one lifetime.
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.drag_bounds = None;
        if let Some(cm) = &mut self.copy_mode {
            cm.selecting = false;
        }
    }

    /// Follow a keyboard move of the visible end. An anchor outside the
    /// view stays where the selection started.
    pub fn selection_end_moved(&mut self) {
        let top = copy_view_top(&self.grid, self.scroll_offset);
        if let (Some(s), Some(bounds)) = (self.selection, &mut self.drag_bounds) {
            bounds[1] = (top + s.end_row as u64, s.end_col);
        }
    }

    pub fn selection_cols(&self, row: usize) -> Option<(usize, usize)> {
        let (start, end) = self.selection.as_ref()?.cols_for_row(row, self.grid.cols())?;
        let line = self.grid.scrollback_len() - self.scroll_offset + row;
        Some(self.expand_wide_selection(line, start, end))
    }

    // Keep the original drag endpoints so reversing direction still works.
    // Both highlighting and copying must include the entire touched glyph.
    fn expand_wide_selection(&self, line: usize, mut start: usize, mut end: usize) -> (usize, usize) {
        if start < end {
            if start > 0 && self.line_cell(line, start).width == 0 {
                start -= 1;
            }
            if end < self.grid.cols() && self.line_cell(line, end).width == 0 {
                end += 1;
            }
        }
        (start, end)
    }

    pub fn start_selection(&mut self, row: usize, col: usize, block: bool) {
        self.drag_bounds = None;
        self.selection = Some(Selection {
            anchor_row: row,
            anchor_col: col,
            end_row: row,
            end_col: col,
            block,
        });
    }

    pub fn project_drag(&mut self, drag: &CopyModeState) {
        let top = copy_view_top(&self.grid, self.scroll_offset);
        self.project_selection(drag.selecting.then_some([
            (drag.anchor_row, drag.anchor_col),
            (top + drag.cursor_row as u64, drag.cursor_col),
        ]), drag.block);
    }

    /// Get text in selection range
    pub fn get_selection_text(&self) -> String {
        let Some(bounds) = self.selection_bounds() else { return String::new() };
        let oldest = self.oldest_history_line();
        let block = self.selection.is_some_and(|s| s.block);
        let [(anchor_row, anchor_col), (end_row, end_col)] = bounds.map(|(row, col)| {
            row.checked_sub(oldest).map_or((0, if block { col } else { 0 }), |r| (r as usize, col))
        });
        self.selection_text(&Selection { anchor_row, anchor_col, end_row, end_col, block }, 0)
    }

    /// Cell on `line`, counted from the oldest history row through the
    /// live screen.
    fn line_cell(&self, line: usize, col: usize) -> &Cell {
        let history = self.grid.scrollback_len();
        if line < history {
            self.grid.history_cell(line, col).unwrap_or_else(|| Cell::empty_ref())
        } else if line - history < self.grid.rows() {
            self.grid.cell(line - history, col)
        } else {
            Cell::empty_ref()
        }
    }

    /// Text of `sel`, whose rows count from line `first_line`.
    fn selection_text(&self, sel: &Selection, first_line: usize) -> String {
        let (sr, sc, er, ec) = sel.normalized();
        self.range_text(first_line, sr, sc, er, ec, sel.block)
    }

    pub fn last_output_text(&self) -> Option<String> {
        if self.grid.is_alternate_screen() { return None; }
        let [start, end] = if self.scroll_offset > 0 {
            self.grid.command_at_prompt(self.scroll_offset)?
        } else {
            let [Some(start), Some(end)] = self.grid.shell.output else { return None };
            [start, end]
        };
        let oldest = self.oldest_history_line();
        if start >= end || start.0 < oldest || end.0 >= self.grid.scrollback_total() + self.grid.rows() as u64 {
            return None;
        }
        let text = self.range_text(0, (start.0 - oldest) as usize, start.1,
            (end.0 - oldest) as usize, end.1, false);
        (!text.is_empty()).then_some(text)
    }

    /// The scrollback and the screen, without the blank rows at the end.
    pub fn history_text(&self) -> String {
        let last = self.grid.scrollback_len() + self.grid.rows() - 1;
        let mut text = self.range_text(0, 0, 0, last, self.grid.cols(), false);
        text.truncate(text.trim_end().len());
        text.push('\n');
        text
    }

    fn range_text(&self, first_line: usize, sr: usize, sc: usize, er: usize, ec: usize, block: bool) -> String {
        let mut result = String::new();
        let cols = self.grid.cols();

        let mut text = String::new();
        let mut columns = Vec::new();
        for row in sr..=er {
            let col_start = if block || row == sr { sc } else { 0 };
            let col_end = if block || row == er { ec.min(cols) } else { cols };
            let line_start = result.len();
            let index = first_line + row;
            if let Some(line) = self.grid.display_row(index, self.grid.scrollback_len())
                .filter(|_| col_start < col_end)
            {
                if let Some(bytes) = line.search_ascii() {
                    // History keeps its old width while the alternate screen is resized.
                    let end = col_end.min(bytes.len());
                    result.push_str(std::str::from_utf8(&bytes[col_start.min(end)..end]).unwrap());
                } else {
                    // Select every grapheme intersecting the range, even when
                    // only its continuation was selected. Never expand history.
                    text.clear();
                    columns.clear();
                    self.grid.search_line(index, &mut text, &mut columns);
                    let start = columns.partition_point(|&(_, end)| usize::from(end) <= col_start);
                    let end = columns.partition_point(|&(start, _)| usize::from(start) < col_end);
                    result.push_str(&text[start..end]);
                }
            }
            if block || row == er || !self.grid.line_wrapped(first_line + row) {
                result.truncate(line_start + skip_padding_blocks(&result[line_start..]).trim_end().len());
                if row < er { result.push('\n'); }
            }
        }
        result
    }

    /// Set clipboard (internal buffer + write to file)
    pub fn set_clipboard(&mut self, text: impl Into<String>) {
        if let Err(e) = self.clipboard.set(text.into()) {
            log::warn!("Failed to write clipboard file: {}", e);
        }
    }

    /// Copy selection to clipboard
    pub fn copy_selection(&mut self) {
        let text = self.get_selection_text();
        if !text.is_empty() {
            let bytes = text.len();
            self.set_clipboard(text);
            info!("Clipboard: {bytes} bytes copied");
        }
    }

    /// Double click: word selection
    pub fn select_word(&mut self, row: usize, col: usize, delimiters: &str, quoted: bool) {
        let cols = self.grid.cols();

        // Get cell at click position
        let mut click_col = col;
        let cell = self.display_cell(row, col);

        // If clicked on continuation cell (width=0), find the original cell
        if cell.width == 0 {
            while click_col > 0 {
                click_col -= 1;
                let prev = self.display_cell(row, click_col);
                if prev.width != 0 {
                    break;
                }
            }
        }

        let base_cell = self.display_cell(row, click_col);

        let first = self.grid.scrollback_len() - self.scroll_offset;
        if quoted {
            let mut start = row;
            while start > 0 && self.grid.line_wrapped(first + start - 1) { start -= 1; }
            let mut end = row;
            while end + 1 < self.grid.rows() && self.grid.line_wrapped(first + end) { end += 1; }
            let mut open = None;
            let mut escaped = false;
            for pos in start * cols..(end + 1) * cols {
                let cell = self.display_cell(pos / cols, pos % cols);
                if cell.width == 0 || cell.attrs.contains(grid::CellAttrs::WIDE_SPACER) { continue; }
                let ch = cell.ch();
                if escaped { escaped = false; continue; }
                if ch == '\\' { escaped = true; continue; }
                if !matches!(ch, '"' | '\'') { continue; }
                match open {
                    None => open = Some((ch, pos)),
                    Some((quote, left)) if ch == quote => {
                        if left + 1 < pos && (left..=pos).contains(&(row * cols + click_col)) {
                            self.drag_bounds = None;
                            self.selection = Some(Selection {
                                anchor_row: (left + 1) / cols, anchor_col: (left + 1) % cols,
                                end_row: (pos - 1) / cols, end_col: (pos - 1) % cols, block: false,
                            });
                            self.copy_selection();
                            return;
                        }
                        open = None;
                    }
                    _ => {}
                }
            }
        }
        let is_word_boundary = |g: &str| g.is_empty() || g == " " || g == "\u{3000}"
            || g.chars().next().is_some_and(|ch| delimiters.contains(ch));
        if is_word_boundary(&base_cell.grapheme) {
            self.clear_selection();
            return;
        }

        let in_word = |r, c| {
            // The second half of a wide character follows the first.
            let head = c - usize::from(c > 0 && self.display_cell(r, c).width == 0);
            let cell = self.display_cell(r, head);
            cell.attrs.contains(grid::CellAttrs::WIDE_SPACER) || !is_word_boundary(&cell.grapheme)
        };
        let (mut start, mut end) = (row * cols + click_col, row * cols + click_col);
        while start > 0 && (start % cols != 0 || self.grid.line_wrapped(first + start / cols - 1))
            && in_word((start - 1) / cols, (start - 1) % cols)
        {
            start -= 1;
        }
        while end + 1 < self.grid.rows() * cols
            && ((end + 1) % cols != 0 || self.grid.line_wrapped(first + end / cols))
            && in_word((end + 1) / cols, (end + 1) % cols)
        {
            end += 1;
        }
        self.drag_bounds = None;
        self.selection = Some(Selection {
            anchor_row: start / cols,
            anchor_col: start % cols,
            end_row: end / cols,
            end_col: end % cols,
            block: false,
        });
        self.copy_selection();
    }

    /// Triple click: line selection
    pub fn select_line(&mut self, row: usize) {
        let cols = self.grid.cols();
        // Follow soft wraps like word selection, within the visible rows.
        let first = self.grid.scrollback_len() - self.scroll_offset;
        let (mut start, mut end) = (row, row);
        while start > 0 && self.grid.line_wrapped(first + start - 1) { start -= 1; }
        while end + 1 < self.grid.rows() && self.grid.line_wrapped(first + end) { end += 1; }
        self.drag_bounds = None;
        self.selection = Some(Selection {
            anchor_row: start,
            anchor_col: 0,
            end_row: end,
            end_col: cols - 1,
            block: false,
        });
        self.copy_selection();
    }

    pub fn copy_path(&mut self) -> bool {
        use std::os::fd::AsRawFd;
        let local = self.pty.shell_directory(false).and_then(|dir| {
            std::fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd())).ok()?
                .into_os_string().into_string().ok()
        });
        self.copy_directory(local.as_deref())
    }

    fn copy_directory(&mut self, local: Option<&str>) -> bool {
        let Some(path) = local.or(self.current_directory.as_deref())
            .filter(|p| !p.chars().any(char::is_control)) else { return false };
        self.clipboard.set(path.to_owned()).is_ok()
    }

    /// Send clipboard contents to PTY (paste)
    /// Reads from clipboard file to share clipboard across split panes.
    /// If bracketed_paste is enabled, wrap with \e[200~ and \e[201~
    pub fn paste_clipboard(&mut self, single_line: bool, confirm: bool, previous: Option<&PendingPaste>)
        -> Result<Option<PendingPaste>>
    {
        let text = self.clipboard.read()?;
        if self.search.is_some() {
            self.append_search_text(&text);
            return Ok(None);
        }
        let text = if single_line { single_line_paste(&text) } else { text };
        if text.is_empty() { return Ok(None); }
        let bracketed = self.grid.modes.bracketed_paste;
        // An existing confirmation must be checked even when the new
        // clipboard or terminal mode would normally bypass the prompt.
        if confirm && (previous.is_some() || (!bracketed && text.contains(['\r', '\n']))) {
            let group = self.pty.foreground_group();
            if !previous.is_some_and(|p| p.matches(&text, group, bracketed)) {
                return Ok(Some(PendingPaste { text, group, bracketed }));
            }
        }
        self.follow_input();
        self.pty.write_all(paste_payload(&text, bracketed).as_bytes())?;
        Ok(None)
    }

    /// Move the cursor of the shell to a click in its command line.
    pub fn click_prompt(&mut self, row: usize, col: usize) -> bool {
        let Some(keys) = self.prompt_click_keys(row, col) else { return false };
        self.pty.reads_keys() && self.pty.write_all(keys.as_bytes()).is_ok()
    }

    fn prompt_click_keys(&self, row: usize, col: usize) -> Option<String> {
        let click = self.grid.shell.click.filter(|_| !self.grid.is_alternate_screen())?;
        let row = row.checked_sub(self.scroll_offset)?;
        if let grid::PromptClick::Event { relative } = click {
            let prompt = self.grid.shell.pending_prompt?.0;
            let below = (self.grid.scrollback_total() + row as u64).checked_sub(prompt)?;
            let y = if relative { below } else { row as u64 };
            return Some(format!("\x1b[<0;{};{}M", col + 1, y + 1));
        }
        let (row_of_input, input_col) = self.grid.shell.input?;
        let input = (row_of_input.checked_sub(self.oldest_history_line())? as usize, input_col);
        let history = self.grid.scrollback_len();
        let mut target = (history + row, col.min(self.grid.cols() - 1));
        if target.0 < input.0 { return None; }
        let mut read = self.copy_reader();
        while target.1 > 0 && read(target.0, target.1).is_none() { target.1 -= 1; }
        target = target.max(input);
        let mut pos = (history + self.grid.cursor_row, self.grid.cursor_col.min(self.grid.cols() - 1));
        let forward = target > pos;
        // One key per glyph, and none past the end of the text, where a
        // shell would ring the bell. Text set apart at the right edge is a
        // second prompt.
        let (mut steps, mut text_end, mut blanks) = (0, 0, 0);
        while pos != target {
            if forward {
                if read(pos.0, pos.1).is_none_or(char::is_whitespace) {
                    blanks += 1;
                    let edge = self.grid.cols().saturating_sub(2);
                    if blanks == 3 && !self.grid.line_wrapped(pos.0) && (edge..self.grid.cols()).any(|c| read(pos.0, c).is_some_and(|ch| !ch.is_whitespace())) {
                        break;
                    }
                } else {
                    (text_end, blanks) = (steps + 1, 0);
                }
            }
            pos = self.copy_step(pos, forward, false, &mut read)?;
            steps += 1;
        }
        let count = if forward && read(pos.0, pos.1).is_none_or(char::is_whitespace) {
            text_end
        } else {
            steps
        };
        let key = match (self.grid.application_cursor_keys(), forward) {
            (false, true) => "\x1b[C",
            (false, false) => "\x1b[D",
            (true, true) => "\x1bOC",
            (true, false) => "\x1bOD",
        };
        (count > 0).then(|| key.repeat(count))
    }

    /// Insert text at the prompt, as a paste would.
    pub fn insert_text(&mut self, text: &str) -> Result<()> {
        self.follow_input();
        self.pty.write_all(paste_payload(text, self.grid.modes.bracketed_paste).as_bytes())
    }

    /// Check if mouse mode is enabled
    pub fn mouse_mode_enabled(&self) -> bool {
        self.grid.modes.mouse_mode != grid::MouseMode::None
    }

    /// Translate a viewport point into the live screen. History belongs
    /// to the terminal, even if the application just enabled tracking.
    pub fn live_mouse_position(&self, col: usize, row: usize, pixels: Option<(u32, u32)>)
        -> Option<(usize, usize, Option<(u32, u32)>)>
    {
        let Some(row) = row.checked_sub(self.scroll_offset) else {
            self.grid.last_motion_report.set(None);
            return None;
        };
        let pixels = pixels.map(|(x, y)| {
            let offset = (self.scroll_offset as u32).saturating_mul(self.cell_height);
            (x, y.saturating_sub(offset))
        });
        Some((col, row, pixels))
    }

    /// Check if SGR-Pixels mouse mode (1016) is enabled
    pub fn mouse_sgr_pixels(&self) -> bool {
        self.grid.modes.mouse_sgr_pixels
    }

    // Two decimal usize coordinates and a button code fit in 64 bytes.
    fn write_mouse_report(&self, report: std::fmt::Arguments<'_>) -> Result<()> {
        use std::io::Write;
        let mut buf = [0u8; 64];
        let mut out = &mut buf[..];
        out.write_fmt(report)?;
        let used = 64 - out.len();
        self.pty.write(&buf[..used])?;
        Ok(())
    }

    /// Encode and send mouse event to PTY
    /// cb: button code
    /// col, row: 0-indexed cell coordinates
    /// pixel_coords: optional (px, py) pixel coordinates for SGR-Pixels mode (1016)
    /// press: true for press (M), false for release (m) in SGR mode
    /// Returns whether the format can express the position
    fn send_mouse_event(
        &self,
        cb: u8,
        col: usize,
        row: usize,
        pixel_coords: Option<(u32, u32)>,
        press: bool,
    ) -> Result<bool> {
        if self.grid.modes.mouse_sgr_pixels {
            // SGR-Pixels mode (1016): use pixel coordinates with SGR format
            let (px, py) = pixel_coords.unwrap_or_else(|| {
                let x = col.saturating_mul(self.cell_width as usize).min(u32::MAX as usize);
                let y = row.saturating_mul(self.cell_height as usize).min(u32::MAX as usize);
                (x as u32, y as u32)
            });
            let (px, py) = (px.saturating_add(1), py.saturating_add(1));
            let suffix = if press { 'M' } else { 'm' };
            trace!(
                "Mouse event → PTY (SGR-Pixels): cb={} px={} py={} {}",
                cb,
                px,
                py,
                suffix
            );
            self.write_mouse_report(format_args!("\x1b[<{cb};{px};{py}{suffix}"))?;
        } else if self.grid.modes.mouse_sgr {
            let cx = col.saturating_add(1);
            let cy = row.saturating_add(1);
            let suffix = if press { 'M' } else { 'm' };
            trace!(
                "Mouse event → PTY (SGR): cb={} col={} row={} {}",
                cb,
                cx,
                cy,
                suffix
            );
            self.write_mouse_report(format_args!("\x1b[<{cb};{cx};{cy}{suffix}"))?;
        } else if self.grid.modes.mouse_urxvt {
            // URXVT (1015): decimal coordinates, button offset by 32 as in
            // the legacy encoding (releases report button 3)
            self.write_mouse_report(format_args!(
                "\x1b[{};{};{}M", u32::from(cb) + 32, col.saturating_add(1), row.saturating_add(1)
            ))?;
        } else if self.grid.modes.mouse_utf8 {
            // Mode 1005 uses one or two UTF-8 bytes per field, including Cb.
            if col.max(row) > MAX_UTF8_MOUSE_CELL { return Ok(false); }
            let coord = |v: usize| char::from_u32(v as u32 + 33).unwrap();
            let button = char::from_u32(u32::from(cb) + 32).unwrap();
            self.write_mouse_report(format_args!("\x1b[M{button}{}{}", coord(col), coord(row)))?;
        } else {
            // One byte per coordinate. Cells it cannot express are not
            // reported: a click must not act on another cell.
            let (Ok(cx), Ok(cy)) = (u8::try_from(col.saturating_add(33)), u8::try_from(row.saturating_add(33))) else { return Ok(false) };
            let bytes = [0x1b, b'[', b'M', cb + 32, cx, cy];
            trace!("Mouse event → PTY (X10): cb={} col={} row={}", cb, col, row);
            self.pty.write(&bytes)?;
        }
        Ok(true)
    }

    /// Send mouse button press event to PTY
    /// button: xterm button code, including wheel pulses and side buttons
    /// col, row: 0-indexed cell coordinates
    /// pixel_coords: optional (px, py) for SGR-Pixels mode (1016)
    /// Returns whether the program now expects a release
    pub fn send_mouse_press(
        &self,
        button: u8,
        col: usize,
        row: usize,
        pixel_coords: Option<(u32, u32)>,
    ) -> Result<bool> {
        if self.grid.modes.mouse_mode == grid::MouseMode::None {
            return Ok(false);
        }
        let button = if self.grid.modes.mouse_mode == grid::MouseMode::X10 {
            // X10 has neither modifier bits nor wheel/extended buttons.
            let code = button & !0x1c;
            if code > 2 { return Ok(false); }
            code
        } else { button };
        self.grid.last_motion_report.set(None);
        let sent = self.send_mouse_event(button, col, row, pixel_coords, true)?;
        // X10 never reports the release.
        Ok(sent && self.grid.modes.mouse_mode != grid::MouseMode::X10)
    }

    /// Send mouse button release event to PTY
    /// pixel_coords: optional (px, py) for SGR-Pixels mode (1016)
    pub fn send_mouse_release(
        &self,
        button: u8,
        col: usize,
        row: usize,
        pixel_coords: Option<(u32, u32)>,
    ) -> Result<()> {
        if self.grid.modes.mouse_mode == grid::MouseMode::None {
            return Ok(());
        }
        if self.grid.modes.mouse_mode == grid::MouseMode::X10 { return Ok(()); }
        self.grid.last_motion_report.set(None);

        if self.grid.modes.mouse_sgr || self.grid.modes.mouse_sgr_pixels {
            // SGR/SGR-Pixels format uses original button with lowercase 'm'
            self.send_mouse_event(button, col, row, pixel_coords, false)?;
        } else {
            // Normal format: button 3 means release. End a drag even where
            // the format cannot express the position.
            let last = if self.grid.modes.mouse_urxvt { usize::MAX }
                else if self.grid.modes.mouse_utf8 { MAX_UTF8_MOUSE_CELL } else { 222 };
            self.send_mouse_event(3 | (button & 0x1c), col.min(last), row.min(last), None, true)?;
        }
        Ok(())
    }

    /// Send mouse move event to PTY (in ButtonEvent/AnyEvent mode)
    /// pixel_coords: optional (px, py) for SGR-Pixels mode (1016)
    pub fn send_mouse_move(
        &self,
        col: usize,
        row: usize,
        button_held: Option<u8>,
        modifiers: u8,
        pixel_coords: Option<(u32, u32)>,
    ) -> Result<()> {
        // AnyEvent (1003) or ButtonEvent (1002) + button held only
        match self.grid.modes.mouse_mode {
            grid::MouseMode::AnyEvent => {}
            grid::MouseMode::ButtonEvent if button_held.is_some() => {}
            _ => return Ok(()),
        }

        // button code: 32+button if held, 35 if not
        let cb = modifiers | match button_held {
            Some(b) => 32 + b, // motion + button
            None => 35,        // motion only
        };

        // Compare positions in the units the application receives. Pixel
        // motion within a cell matters, subpixel jitter at one pixel does not.
        let (x, y) = pixel_coords.map_or((col, row), |(x, y)| (x as usize, y as usize));
        if !self.motion_report_changed((x, y, cb)) {
            return Ok(());
        }
        self.send_mouse_event(cb, col, row, pixel_coords, true)?;
        Ok(())
    }

    fn motion_report_changed(&self, report: (usize, usize, u8)) -> bool {
        self.grid.last_motion_report.replace(Some(report)) != Some(report)
    }

    /// Get cell for display row (considering scroll_offset)
    ///
    /// display_row: row on screen (0 = top of screen)
    /// scroll_offset = 0: return grid row as-is
    /// scroll_offset > 0: compose from scrollback + grid
    pub fn display_cell(&self, display_row: usize, col: usize) -> &Cell {
        if self.scroll_offset == 0 {
            return self.grid.cell(display_row, col);
        }

        let total_scrollback = self.grid.scrollback_len();
        let grid_rows = self.grid.rows();

        // A clipped viewport may also request the first row below the grid.
        if display_row < self.scroll_offset {
            // Fetch from scrollback
            let sb_idx = total_scrollback - self.scroll_offset + display_row;
            return self.grid.history_cell(sb_idx, col).unwrap_or_else(|| Cell::empty_ref());
        }

        // Fetch from grid row
        let grid_row = display_row - self.scroll_offset;
        if grid_row < grid_rows {
            self.grid.cell(grid_row, col)
        } else {
            Cell::empty_ref()
        }
    }

    fn temporary_history_cells(&self, line: usize) -> Option<Vec<Cell>> {
        let history = self.grid.scrollback_len();
        let first = history - self.scroll_offset;
        if line >= history || (first..first + self.grid.rows()).contains(&line) { return None; }
        self.grid.display_row(line, history)?.temporary_cells()
    }

    /// Detect URL at specified position and return it
    /// Prioritize OSC 8 hyperlinks, otherwise detect from text pattern
    pub fn detect_url_at(&self, row: usize, col: usize) -> Option<String> {
        // First check OSC 8 hyperlink
        let cell = self.display_cell(row, col);
        if let Some(ref link) = cell.hyperlink {
            return Some(link.url.clone());
        }

        let col = if cell.width == 0 { col.saturating_sub(1) } else { col };
        // Text of the whole logical line: a URL can wrap across rows.
        const MAX_ROWS: usize = 32;
        let cols = self.grid.cols();
        let clicked = (self.grid.scrollback_len() - self.scroll_offset) + row;
        let mut first = clicked;
        while first > 0 && clicked - first < MAX_ROWS && self.grid.line_wrapped(first - 1) {
            first -= 1;
        }
        let mut last = clicked;
        while last - clicked < MAX_ROWS && self.grid.line_wrapped(last) {
            last += 1;
        }
        let mut line_text = String::new();
        let mut click_byte = 0;
        for line in first..=last {
            let temporary = self.temporary_history_cells(line);
            for c in 0..cols {
                if line == clicked && c == col {
                    click_byte = line_text.len();
                }
                let cell = temporary.as_ref().map_or_else(|| self.line_cell(line, c), |cells| cells.get(c).unwrap_or_else(|| Cell::empty_ref()));
                if cell.width == 0 || cell.attrs.contains(grid::CellAttrs::WIDE_SPACER) {
                    continue;
                }
                if !cell.grapheme.is_empty() {
                    line_text.push_str(&cell.grapheme);
                } else {
                    line_text.push(' ');
                }
            }
        }

        Self::url_ranges(&line_text).into_iter()
            .find(|range| range.contains(&click_byte)).map(|range| line_text[range].to_owned())
    }

    /// The links among the targets, each once
    #[cfg(test)]
    fn visible_urls(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.visible_targets().into_iter().map(|target| target.text)
            .filter(|text| text.contains(":/") && seen.insert(text.clone())).collect()
    }

    /// Links, paths, hashes and numbers on screen in display order
    pub fn visible_targets(&self) -> Vec<crate::hints::Target> {
        let mut found = Vec::new();
        let mut text = String::new();
        // Byte offset, line and columns of each visible cell in `text`
        let mut cells: Vec<(usize, usize, usize, usize)> = Vec::new();
        let first = self.grid.scrollback_len() - self.scroll_offset;
        let end = first + self.grid.rows();
        // Include the rest of a wrapped URL crossing the viewport. Bound the
        // extra work just as for a mouse click on a very long logical line.
        let mut start = first;
        while start > 0 && first - start < 32 && self.grid.line_wrapped(start - 1) {
            start -= 1;
        }
        let mut limit = end;
        while limit < self.grid.scrollback_len() + self.grid.rows() && limit - end < 32
            && self.grid.line_wrapped(limit - 1)
        {
            limit += 1;
        }
        let (mut left, mut right) = (0, 0);
        let mut targets: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
        for line in start..limit {
            let visible = (first..end).contains(&line);
            if line == first { left = text.len(); }
            let temporary = self.temporary_history_cells(line);
            for col in 0..self.grid.cols() {
                let cell = temporary.as_ref().map_or_else(|| self.line_cell(line, col), |cells| cells.get(col).unwrap_or_else(|| Cell::empty_ref()));
                if cell.width == 0 || cell.attrs.contains(grid::CellAttrs::WIDE_SPACER) { continue; }
                if visible { cells.push((text.len(), line - first, col, col + usize::from(cell.width))); }
                if cell.hyperlink.is_some() {
                    // Only visible links become targets. Borrow their URLs from the grid.
                    if let Some(link) = visible.then(|| self.line_cell(line, col).hyperlink.as_ref()).flatten() {
                        let at = text.len();
                        match targets.last_mut() {
                            Some((range, url)) if *url == link.url.as_str() && range.end == at => range.end += 1,
                            _ => targets.push((at..at + 1, link.url.as_str())),
                        }
                    }
                    text.push(' ');
                } else if cell.grapheme.is_empty() {
                    text.push(' ');
                } else {
                    text.push_str(&cell.grapheme);
                }
            }
            if visible { right = text.len(); }
            if line + 1 < limit && self.grid.line_wrapped(line) { continue; }
            let mut links = std::mem::take(&mut targets);
            for range in crate::hints::ranges(&text, Self::url_ranges(&text)) {
                if range.start < right && range.end > left {
                    links.push((range.clone(), &text[range]));
                }
            }
            links.sort_by_key(|(range, _)| range.start);
            for (range, target) in links {
                let mut spans: Vec<(usize, usize, usize)> = Vec::new();
                let from = cells.partition_point(|cell| cell.0 < range.start);
                for &(_, row, start, end) in cells[from..].iter().take_while(|cell| cell.0 < range.end) {
                    match spans.last_mut() {
                        Some(span) if span.0 == row => span.2 = end,
                        _ => spans.push((row, start, end)),
                    }
                }
                found.push(crate::hints::Target { text: target.to_owned(), spans });
            }
            left = 0;
            text.clear();
            cells.clear();
        }
        found
    }

    fn url_ranges(line_text: &str) -> Vec<std::ops::Range<usize>> {
        let mut ranges = Vec::new();
        let mut scanned = 0;
        // Walk in display order. An embedded URL in a query is part of the
        // outer target, and the text copied must retain its original case.
        for (colon, _) in line_text.match_indices(":/") {
            if colon < scanned { continue; }
            let Some(scheme) = ["https", "http", "file", "sftp", "ftps", "ftp"].into_iter().find(|s| {
                let prefix = &line_text.as_bytes()[scanned..colon];
                prefix.len() >= s.len() && prefix[prefix.len() - s.len()..].eq_ignore_ascii_case(s.as_bytes())
            }) else { continue };
            let start = colon - scheme.len();
            let double = line_text[colon..].starts_with("://");
            if !double {
                if scheme != "file" { continue; }
                if start > 0 && line_text.as_bytes()[start - 1].is_ascii_alphanumeric() {
                    continue;
                }
            }
            let body = colon + if double { 3 } else { 2 };
            let mut balanced = body;
            let mut stack = Vec::new();
            scanned = body;
            for c in line_text[body..].chars() {
                match c {
                    '(' => stack.push(')'),
                    '[' => stack.push(']'),
                    ')' | ']' if stack.pop() != Some(c) => break,
                    _ if !c.is_alphanumeric() && !"-._~:/?#[]@!$&'()*+,;=%".contains(c) => break,
                    _ => {}
                }
                scanned += c.len_utf8();
                if stack.is_empty() { balanced = scanned; }
            }
            let tail = line_text[body..balanced].trim_end_matches(['.', ',', ':', ';', '?', '!', '\'']);
            if !tail.is_empty() { ranges.push(start..body + tail.len()); }
        }
        ranges
    }

    /// Copy URL to clipboard
    ///
    /// On DRM console we cannot directly open a browser,
    /// so copy URL to clipboard and notify.
    pub fn copy_url_to_clipboard(&mut self, url: &str) {
        trace!("URL copied to clipboard");
        self.set_clipboard(url);
    }

    // ========== Search functionality ==========

    /// Start search mode
    pub fn start_search(&mut self) {
        self.search = Some(SearchState::new());
    }

    /// Edit the name of the tab in the search bar.
    pub fn start_naming(&mut self, name: &str) {
        self.search = Some(SearchState { naming: true, query: name.to_string(), ..SearchState::new() });
    }

    pub fn recall_search(&mut self, older: bool) {
        let Some(search) = &mut self.search else { return };
        let end = self.search_history.len();
        let current = search.history_index.unwrap_or(end);
        if (older && current == 0) || (!older && current == end) { return; }
        if current == end { search.draft = search.entry(); }
        let index = if older { current - 1 } else { current + 1 };
        search.history_index = (index < end).then_some(index);
        let entry = self.search_history.get(index).unwrap_or(&search.draft);
        search.query.clone_from(&entry.query);
        search.regex = entry.regex;
        search.whole_word = entry.whole_word;
        search.ignore_case = entry.ignore_case;
        search.clear_matches();
    }

    /// Only explicit, valid submissions enter this pane's in-memory history.
    pub fn submit_search(&mut self) -> bool {
        self.begin_search(SearchAction::Submit);
        self.search_slice();
        let Some(search) = &mut self.search else { return false };
        if search.error.is_some() { return false; }
        search.history_index = None;
        let entry = search.entry();
        if !entry.query.is_empty() && self.search_history.back() != Some(&entry) {
            if self.search_history.len() >= 50 { self.search_history.pop_front(); }
            self.search_history.push_back(entry);
        }
        if search.pending() { return false; }
        if search.matches.is_empty() && !search.query.is_empty() {
            search.error = Some("No matches");
        }
        self.finish_search_jump();
        true
    }

    fn finish_search_jump(&mut self) {
        self.scroll_to_current_match();
        if self.copy_mode.is_some() && self.current_search_match().is_some() {
            self.copy_mode_goto_current_match();
            self.end_search();
        }
    }

    pub fn search_generation(&self) -> Option<u64> {
        self.search.as_ref().map(|s| s.generation)
    }

    pub fn append_search_text(&mut self, text: &str) {
        if let Some(search) = &mut self.search {
            // A commit or paste is text, never a sequence of search commands or PTY input.
            if search.query.len().saturating_add(text.len()) > 16 * 1024 {
                self.grid.bell_triggered = true;
                return;
            }
            let mut cr = false;
            for c in text.chars() {
                match c {
                    '\n' if cr => (),
                    '\n' | '\r' | '\t' => search.query.push(' '),
                    c if !c.is_control() => search.query.push(c),
                    _ => (),
                }
                cr = c == '\r';
            }
            search.clear_matches();
        }
    }

    /// End search mode
    pub fn end_search(&mut self) {
        self.search = None;
    }

    pub fn invalidate_highlights(&mut self, active: bool) {
        if self.selection != self.rendered_selection {
            // Only rows whose highlighted columns changed need redrawing; a
            // drag usually moves just the end row.
            let cols = self.grid.cols();
            let span = |s: &Option<Selection>, row| s.as_ref().and_then(|s| s.cols_for_row(row, cols));
            let rows = [self.rendered_selection, self.selection].into_iter().flatten()
                .map(|s| s.normalized())
                .fold(None, |acc: Option<(usize, usize)>, (first, _, last, _)| {
                    Some(acc.map_or((first, last), |(a, b)| (a.min(first), b.max(last))))
                });
            if let Some((first, last)) = rows {
                for row in first..=last.min(self.grid.rows().saturating_sub(1)) {
                    if span(&self.rendered_selection, row) != span(&self.selection, row) {
                        self.grid.mark_dirty(row);
                    }
                }
            }
            self.rendered_selection = self.selection;
        }
        // The search bar is a separate overlay. Editing its text only
        // invalidates the pane when it removes a painted highlight.
        let current = if active { self.current_search_match() } else { None };
        if current != self.rendered_match {
            self.grid.mark_all_dirty();
            self.rendered_match = current;
        }
    }

    /// Whether a placement shows in the current view. Virtual placements are
    /// drawn through placeholder cells, so they count as visible.
    pub fn placement_in_view(&self, p: &grid::ImagePlacement) -> bool {
        Self::in_view(&self.grid, self.scroll_offset, p)
    }

    /// A retained history image does not compete for a display plane.
    /// Stop at a second visible placement, including a possible placeholder.
    pub fn single_visible_placement(&self) -> Option<&grid::ImagePlacement> {
        let mut visible = self.grid.image_placements.iter().filter(|p| self.placement_in_view(p));
        let first = visible.next()?;
        visible.next().is_none().then_some(first)
    }

    fn in_view(grid: &Grid, scroll_offset: usize, p: &grid::ImagePlacement) -> bool {
        if p.is_virtual {
            return true;
        }
        // Relative placements can start beyond the right edge. Keep column
        // cols itself: a pane may have a partial cell after its last column.
        if p.col > grid.cols() { return false; }
        let top = if p.screen_fixed {
            p.row as i64
        } else {
            p.row as i64 - grid.scrollback_total() as i64 + scroll_offset as i64
        };
        top + p.covered_rows() as i64 > 0 && top < grid.rows() as i64
    }

    fn image_visible(grid: &Grid, offset: usize, image: &TerminalImage, patch: Option<&ImagePatch>) -> bool {
        grid.image_placements.iter().any(|p| {
            if p.id != image.id { return false; }
            if p.is_virtual { return image.placeholder_visible.get(); }
            if !Self::in_view(grid, offset, p) { return false; }
            // Filtering is clamped to this placement's source. Keep the texture
            // dirty for a later reveal even if no current crop samples the edit.
            let Some(patch) = patch else { return true };
            let [x, y, w, h] = patch.rect;
            let (a, b, width, height) = p.source_rect();
            // An out-of-bounds origin can still sample a clamped edge texel.
            if a >= image.width || b >= image.height { return true; }
            x < a + width && a < x + w && y < b + height && b < y + h
        })
    }

    // A hidden animation keeps its current frame. Once visible, advance
    // at most one frame instead of replaying every missed timer tick.
    fn visible_animation(grid: &Grid, offset: usize, image: &TerminalImage) -> bool {
        image.is_animating() && Self::image_visible(grid, offset, image, None)
    }

    pub fn animation_deadline(&self) -> Option<std::time::Instant> {
        if !self.grid.visible { return None; }
        self.images.images.values()
            .filter(|image| Self::visible_animation(&self.grid, self.scroll_offset, image))
            .map(|image| image.last_frame_time
                + std::time::Duration::from_millis(u64::from(image.current_gap().max(1))))
            .min()
    }

    pub fn advance_animations(&mut self, now: std::time::Instant) -> bool {
        if !self.grid.visible { return false; }
        let mut changed = false;
        for image in self.images.images.values_mut() {
            if Self::visible_animation(&self.grid, self.scroll_offset, image)
                && image.advance_animation(now)
            {
                self.dirty_image_ids.insert(image.id);
                changed = true;
            }
        }
        if changed { self.grid.mark_images_dirty(); }
        changed
    }

    /// Keep static previews across edits outside their rows. Include every
    /// placement in draw order, even if images overlap each other.
    pub fn isolated_images(&self, cell_w: f32, cell_h: f32) -> Option<(PreviewKey, Vec<PreviewKey>)> {
        // Bound work on image-heavy grids. Keep the common single preview
        // inline and fall back to a full repaint for larger sets.
        let (first, rest) = self.grid.image_placements.split_first()?;
        if rest.len() >= 16 {
            return None;
        }
        let first = self.isolated_image(first, cell_w, cell_h)?;
        let rest = rest.iter()
            .map(|p| self.isolated_image(p, cell_w, cell_h))
            .collect::<Option<Vec<_>>>()?;
        Some((first, rest))
    }

    fn isolated_image(&self, p: &grid::ImagePlacement, cell_w: f32, cell_h: f32) -> Option<PreviewKey> {
        if p.is_virtual || self.scroll_offset != 0 || self.grid.is_all_dirty()
            || self.dirty_image_ids.contains(&p.id) || !self.placement_in_view(p)
        {
            return None;
        }
        let image = self.images.get(p.id)?;
        let top = if p.screen_fixed { p.row } else { p.row.checked_sub(self.grid.scrollback_total())? };
        let top = usize::try_from(top).ok()?;
        let (offset, _, pixels, _) = p.visible_region(cell_w, cell_h);
        let height = (offset + pixels) / cell_h;
        let end = top.saturating_add(height.ceil() as usize).saturating_add(1);
        if (top.saturating_sub(1)..end.min(self.grid.rows())).any(|row| self.grid.is_row_dirty(row)) {
            return None;
        }
        Some((p.clone(), image.scanout_key(), top))
    }

    /// A timer tick and a key resetting the blink phase affect the same cursor.
    pub fn cursor_blinks_in_view(&self) -> bool {
        self.grid.cursor.blink && self.grid.cursor_visible()
            && self.scroll_offset == 0 && self.copy_mode.is_none()
    }

    /// Only the focused pane gets a cursor deadline. Until the first scan
    /// after a content or viewport change, assume text may need to blink.
    pub fn blink_deadline(
        &self,
        cursor: Option<std::time::Instant>,
        text: std::time::Instant,
    ) -> Option<std::time::Instant> {
        let cursor = cursor.filter(|_| self.cursor_blinks_in_view());
        if self.grid.no_blink_at == Some(self.scroll_offset) {
            cursor
        } else {
            Some(cursor.map_or(text, |at| at.min(text)))
        }
    }

    pub fn mark_visible_blinking_rows(&mut self) -> bool {
        if self.grid.no_blink_at == Some(self.scroll_offset) {
            return false;
        }
        let found = if self.scroll_offset == 0 {
            self.grid.mark_blinking_rows()
        } else {
            self.mark_blinking_history_rows()
        };
        if !found {
            self.grid.no_blink_at = Some(self.scroll_offset);
        }
        found
    }

    fn mark_blinking_history_rows(&mut self) -> bool {
        let mut dirty = false;
        let last = self.grid.rows() - 1;
        // Between whole rows, a part of one more row is in view.
        for row in 0..=last + 1 {
            if self.grid.display_row(row, self.scroll_offset).is_some_and(|line| line.blinking()) {
                self.grid.mark_dirty(row.min(last));
                dirty = true;
            }
        }
        dirty
    }

    fn update_search_after_output(&mut self) {
        let oldest = self.oldest_history_line();
        let Some(s) = &mut self.search else { return };
        s.expire_before(oldest);
        let changed = self.grid.edited_from;
        if !s.submitted || changed == u64::MAX { return; }
        if let Some(work) = &mut s.work {
            // Edits ahead of the scan will be read normally. Revisit a
            // changed logical line if any part of it has already been read.
            if changed >= s.first_line + work.next as u64 { return; }
            let mut row = (changed.saturating_sub(oldest) as usize)
                .min(self.grid.scrollback_len() + self.grid.rows());
            while row > 0 && self.grid.line_wrapped(row - 1) { row -= 1; }
            work.next = (oldest + row as u64).saturating_sub(s.first_line) as usize;
            work.line.clear();
            work.columns.clear();
            work.rows.clear();
            let keep = s.matches.partition_point(|&(_, _, last, _)| last < work.next);
            s.matches.truncate(keep);
            return;
        }
        if !s.stale {
            s.resume = s.matches.get(s.current_match).map(|(r, c, ..)| (s.first_line + r as u64, c));
            s.stale = true;
            s.error = None;
        }
        // Keep the unaffected prefix. A match may start before the edited
        // row, including an anchored regex on a soft-wrapped logical line.
        let mut row = (changed.saturating_sub(oldest) as usize)
            .min(self.grid.scrollback_len() + self.grid.rows());
        if s.matches.is_empty() { return; }
        while row > 0 && self.grid.line_wrapped(row - 1) { row -= 1; }
        let limit = oldest + row as u64;
        let keep = s.matches.partition_point(|&(_, _, last, _)| s.first_line + (last as u64) < limit);
        if keep < s.matches.len() {
            s.matches.truncate(keep);
            s.current_match = s.current_match.min(keep.saturating_sub(1));
            self.grid.mark_all_dirty();
        }
    }

    pub fn navigate_search(&mut self, previous: bool) {
        let Some(s) = self.search.as_mut() else { return };
        if let Some(work) = &mut s.work {
            work.moves = work.moves.saturating_add(if previous { -1 } else { 1 });
            return;
        }
        if s.stale {
            let resume = s.resume;
            self.begin_search(SearchAction::Navigate { resume, previous });
            self.advance_search();
            return;
        } else if previous {
            s.prev_match();
        } else {
            s.next_match();
        }
        self.scroll_to_current_match();
    }

    /// Synchronous reference for tests and throughput measurements.
    #[cfg(test)]
    pub fn execute_search(&mut self) {
        self.begin_search(SearchAction::Submit);
        self.scan_search(None);
    }

    pub fn search_pending(&self) -> bool {
        self.search.as_ref().is_some_and(SearchState::pending)
    }

    /// Run between input dispatches. Only request a frame on completion.
    pub fn advance_search(&mut self) -> bool {
        let Some(work) = self.search.as_ref().and_then(|s| s.work.as_ref()) else { return false };
        let keep_view = matches!(work.action, SearchAction::Reflow { .. }) && work.moves == 0;
        self.search_slice();
        if self.search_pending() { return false; }
        self.grid.mark_all_dirty();
        let s = self.search.as_mut().unwrap();
        if s.error.is_none() && !keep_view {
            if s.matches.is_empty() { s.error = Some("No matches"); }
            self.finish_search_jump();
        }
        // A hidden pane keeps the completed results for its next reveal.
        self.grid.visible
    }

    fn begin_search(&mut self, action: SearchAction) {
        self.grid.mark_all_dirty();
        let first_line = self.oldest_history_line();
        let Some(s) = &mut self.search else { return };
        s.clear_matches();
        s.first_line = first_line;
        let query = s.query.as_str();
        if query.is_empty() { return; }
        let pattern = if s.regex || s.ignore_case || s.whole_word {
            let source = if s.regex { query.to_owned() } else { regex::escape(query) };
            // Test boundaries on the joined logical line. Half boundaries
            // also work for punctuation at either end of a query.
            let source = if s.whole_word {
                format!(r"\b{{start-half}}(?:{source})\b{{end-half}}")
            } else { source };
            match regex::RegexBuilder::new(&source).case_insensitive(s.ignore_case)
                .size_limit(2 * 1024 * 1024).build()
            {
                Ok(re) => Some(re),
                Err(_) => {
                    s.error = Some("Invalid or oversized pattern");
                    return;
                }
            }
        } else { None };
        s.submitted = true;
        s.work = Some(Box::new(SearchWork { pattern, action, ..Default::default() }));
    }

    fn search_slice(&mut self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2);
        self.scan_search(Some(deadline));
    }

    fn scan_search(&mut self, deadline: Option<std::time::Instant>) {
        let oldest = self.oldest_history_line();
        let Some(s) = &mut self.search else { return };
        let Some(mut work) = s.work.take() else { return };
        let query = s.query.as_str();
        let evicted = oldest.saturating_sub(s.first_line) as usize;
        let total = self.grid.scrollback_len() + self.grid.rows() + evicted;
        let step = query.chars().next().unwrap().len_utf8();
        // Reuse the literal search plan across all rows in this slice.
        let literal = work.pattern.is_none().then(|| memchr::memmem::Finder::new(query.as_bytes()));
        if work.rows.first().is_some_and(|&(_, row)| row < evicted) {
            work.line.clear();
            work.rows.clear();
            work.columns.clear();
            work.next = evicted;
        }
        let start = work.next.max(evicted);
        let SearchWork { pattern, line, columns, rows, .. } = &mut *work;
        for row in start..total {
            if row > start && (row - start) % 32 == 0
                && deadline.is_some_and(|at| std::time::Instant::now() >= at)
            {
                work.next = row;
                s.work = Some(work);
                return;
            }
            let index = row - evicted;
            // A complete ASCII row needs no byte-to-cell map. Only a
            // single byte is safe to match independently across soft wraps.
            let continues = row + 1 < total && self.grid.line_wrapped(index);
            if pattern.is_none() && line.is_empty() && (query.len() == 1 || !continues) {
                if let Some(bytes) = self.grid.display_row(index, self.grid.scrollback_len())
                    .and_then(|r| r.search_ascii())
                {
                    if query.len() == 1 {
                        s.matches.ascii_hits(row, bytes, query.as_bytes()[0]);
                    } else if let Some(finder) = &literal {
                        let mut offset = 0;
                        while let Some(i) = finder.find(&bytes[offset..]) {
                            let col = offset + i;
                            s.matches.push_back((row, col, row, col + query.len()));
                            offset = col + 1;
                        }
                    }
                    continue;
                }
            }
            rows.push((line.len(), row));
            self.grid.search_line(index, line, columns);
            // Anchors and variable-length patterns need a complete logical line.
            if pattern.is_some() && line.len() > 1024 * 1024 {
                s.clear_matches();
                s.error = Some("Line too long for pattern search");
                return;
            }
            if continues && (pattern.is_some() || line.len() < 8192 + query.len()) { continue; }
            let mut record = |start: usize, last: usize| {
                let first = rows.partition_point(|&(pos, _)| pos <= start) - 1;
                let end = rows.partition_point(|&(pos, _)| pos <= last) - 1;
                s.matches.push_back((rows[first].1, columns[start].0.into(), rows[end].1, columns[last].1.into()));
            };
            if let Some(re) = pattern.as_ref() {
                // A regex end anchor refers to visible text, not right-side padding.
                let text = if s.regex { skip_padding_blocks(line).trim_end_matches(' ') } else { line.as_str() };
                for m in re.find_iter(text).filter(|m| !m.is_empty()) {
                    record(m.start(), m.end() - 1);
                }
            } else if let Some(finder) = &literal {
                let mut offset = 0;
                while let Some(index) = finder.find(&line.as_bytes()[offset..]) {
                    let start = offset + index;
                    record(start, start + query.len() - 1);
                    offset = start + step;
                }
            }
            if continues {
                // Only incomplete matches can cross the next boundary.
                let mut cut = line.len() + 1 - query.len();
                while !line.is_char_boundary(cut) { cut += 1; }
                line.drain(..cut);
                columns.drain(..cut);
                let discard = rows.partition_point(|&(pos, _)| pos <= cut) - 1;
                rows.drain(..discard);
                for (pos, _) in rows.iter_mut() { *pos = pos.saturating_sub(cut); }
                // Rows without pending text must not pull a later slice
                // back over plain rows that were already searched.
                if line.is_empty() { rows.clear(); }
            } else {
                line.clear();
                columns.clear();
                rows.clear();
            }
        }
        if s.matches.is_empty() { return; }
        if let SearchAction::Reflow { target: Some(target) } = work.action {
            let index = s.matches.partition_point(|&(r, c, ..)| (r, c) < target);
            if s.matches.get(index).is_some_and(|(r, c, ..)| (r, c) == target) {
                s.current_match = index;
            }
        }
        if let SearchAction::Navigate { resume, previous } = work.action {
            let pos = |&(r, c, ..): &(usize, usize, usize, usize)| (s.first_line + r as u64, c);
            s.current_match = match (resume, previous) {
                (Some(at), true) => s.matches.partition_point(|m| pos(m) < at)
                    .checked_sub(1).unwrap_or(s.matches.len() - 1),
                (Some(at), false) => s.matches.partition_point(|m| pos(m) <= at) % s.matches.len(),
                (None, true) => s.matches.len() - 1,
                (None, false) => 0,
            };
        }
        let len = s.matches.len();
        s.current_match = (s.current_match + work.moves.rem_euclid(len as isize) as usize) % len;
    }

    /// Absolute row of the oldest history line
    fn oldest_history_line(&self) -> u64 {
        self.grid.scrollback_total().saturating_sub(self.grid.scrollback_len() as u64)
    }

    /// Current match as (line from the oldest history row, start col),
    /// or None when its row has left history since the search.
    fn current_match_line(&self) -> Option<(usize, usize)> {
        let s = self.search.as_ref()?;
        let (row, col, ..) = s.matches.get(s.current_match)?;
        let evicted = self.oldest_history_line().saturating_sub(s.first_line) as usize;
        Some((row.checked_sub(evicted)?, col))
    }

    /// First and last row of the view that the current match covers
    pub fn current_match_rows(&self) -> Option<(usize, usize)> {
        let s = self.search.as_ref()?;
        let (first, _, last, _) = s.matches.get(s.current_match)?;
        let evicted = self.oldest_history_line().saturating_sub(s.first_line) as usize;
        let top = evicted + self.grid.scrollback_len() - self.scroll_offset;
        let last = last.checked_sub(top)?;
        (first < top + self.grid.rows()).then(|| (first.saturating_sub(top), last.min(self.grid.rows() - 1)))
    }

    /// Scroll to current match position
    pub fn scroll_to_current_match(&mut self) {
        let Some((match_row, _)) = self.current_match_line() else { return };
        let (scrollback_len, grid_rows) = (self.grid.scrollback_len(), self.grid.rows());

        // Calculate scroll_offset to display match_row
        if match_row < scrollback_len {
            // In scrollback
            self.set_scroll_offset(scrollback_len - match_row);
            self.grid.mark_all_dirty();
        } else {
            // In grid
            let grid_row = match_row - scrollback_len;
            if grid_row < grid_rows {
                self.set_scroll_offset(0); // Visible in live view
            }
        }
    }

    /// Visible, disjoint (start, exclusive end, original match ID) spans.
    /// Equal-length substrings have ordered starts and ordered ends. Keep
    /// just the two endpoints per hit, even for thousands of overlapping
    /// matches spanning many rows. Give the current hit priority in overlaps.
    pub fn get_search_matches_for_display_row(&self, display_row: usize) -> Vec<(usize, usize, usize)> {
        let mut spans = Vec::new();
        let Some(s) = &self.search else { return spans };
        let line = self.grid.scrollback_len() - self.scroll_offset + display_row;
        let row = line + self.oldest_history_line().saturating_sub(s.first_line) as usize;
        let first = s.matches.partition_point(|&(_, _, r, _)| r < row);
        let past = s.matches.partition_point(|&(r, ..)| r <= row);
        if first == past { return spans; }
        let cols = self.grid.cols();
        let right = cols - usize::from(cols > 0 && self.line_cell(line, cols - 1)
            .attrs.contains(grid::CellAttrs::WIDE_SPACER));
        let mut covered = 0;
        for (i, (r, a, last, b)) in (first..past).zip(s.matches.range(first..past)) {
            let a = if r == row { a } else { 0 };
            let b = if last == row { b } else { right };
            if i == s.current_match {
                while spans.last().is_some_and(|&(start, _, _)| start >= a) { spans.pop(); }
                if let Some((_, end, _)) = spans.last_mut() { *end = a.min(*end); }
                covered = a;
            }
            if b > covered {
                spans.push((a.max(covered), b, s.removed_matches + i));
                covered = b;
            }
            if covered >= right && (i >= s.current_match || s.current_match >= past) { break; }
        }
        spans
    }

    /// Original index used by row highlights, independent of the live count.
    pub fn current_search_match(&self) -> Option<usize> {
        self.search.as_ref().filter(|s| !s.matches.is_empty()).map(|s| s.removed_matches + s.current_match)
    }

    // ========== Copy mode ==========

    /// Enter copy mode
    pub fn enter_copy_mode(&mut self) {
        // Start copy mode from current cursor position
        let cursor_row = self.grid.cursor_row;
        let mut cursor_col = self.grid.cursor_col.min(self.grid.cols() - 1);
        while cursor_col > 0 && self.display_cell(cursor_row, cursor_col).width == 0 {
            cursor_col -= 1;
        }
        self.copy_mode = Some(CopyModeState::new(cursor_row, cursor_col));
        info!("Copy mode started: row={}, col={}", cursor_row, cursor_col);
    }

    /// Exit copy mode
    pub fn exit_copy_mode(&mut self) {
        self.copy_mode = None;
        self.clear_selection();
        info!("Copy mode ended");
    }

    /// Copy mode: move cursor
    pub fn copy_mode_move(&mut self, delta_row: isize, delta_col: isize) {
        if let Some(ref mut cm) = self.copy_mode {
            let rows = self.grid.rows();
            let cols = self.grid.cols();
            // Consume the visible part of a page movement first. Scroll
            // only the excess and project the selection once at the end.
            let row = cm.cursor_row;
            cm.cursor_row = row.saturating_add_signed(delta_row).min(rows - 1);
            let excess = delta_row.unsigned_abs().saturating_sub(row.abs_diff(cm.cursor_row));
            cm.cursor_col = cm.cursor_col.saturating_add_signed(delta_col).min(cols - 1);
            let offset = if delta_row < 0 {
                self.scroll_offset.saturating_add(excess).min(self.grid.scrollback_len())
            } else {
                self.scroll_offset.saturating_sub(excess)
            };
            self.copy_mode_view(offset);
        }
    }

    /// Show `offset` after the copy cursor moved. A selection made before
    /// copy mode stays on its text.
    fn copy_mode_view(&mut self, offset: usize) {
        if self.set_scroll_offset(offset) { return; }
        if let Some(cm) = self.copy_mode.as_ref().filter(|cm| cm.selecting) {
            self.selection = cm.get_selection(&self.grid, offset);
        }
    }

    /// Copy mode: put the cursor on the current search match, which
    /// `scroll_to_current_match` has scrolled into view.
    pub fn copy_mode_goto_current_match(&mut self) {
        let Some((line, col)) = self.current_match_line() else { return };
        let view_top = self.grid.scrollback_len() - self.scroll_offset;
        let Some(row) = line.checked_sub(view_top).filter(|&row| row < self.grid.rows()) else { return };
        if let Some(cm) = &mut self.copy_mode {
            cm.cursor_row = row;
            cm.cursor_col = col.min(self.grid.cols() - 1);
            if cm.selecting {
                self.selection = cm.get_selection(&self.grid, self.scroll_offset);
            }
        }
    }

    /// Copy mode: go to beginning
    pub fn copy_mode_goto_top(&mut self) {
        if let Some(cm) = &mut self.copy_mode {
            cm.cursor_row = 0;
            cm.cursor_col = 0;
            self.copy_mode_view(self.grid.scrollback_len());
        }
    }

    /// Copy mode: go to end
    pub fn copy_mode_goto_bottom(&mut self) {
        if let Some(cm) = &mut self.copy_mode {
            cm.cursor_row = self.grid.rows() - 1;
            cm.cursor_col = 0;
            self.copy_mode_view(0);
        }
    }

    /// Copy mode: move half page up
    pub fn copy_mode_page_up(&mut self) {
        self.copy_mode_move(-((self.grid.rows() / 2).max(1) as isize), 0);
    }

    /// Copy mode: move half page down
    pub fn copy_mode_page_down(&mut self) {
        self.copy_mode_move((self.grid.rows() / 2).max(1) as isize, 0);
    }

    /// Copy mode: toggle selection of running text or a rectangle
    pub fn copy_mode_toggle_selection(&mut self, block: bool) {
        self.copy_mode_toggle(block, false);
    }

    /// Copy mode: toggle selection of whole lines
    pub fn copy_mode_toggle_lines(&mut self) {
        self.copy_mode_toggle(false, true);
    }

    fn copy_mode_toggle(&mut self, block: bool, lines: bool) {
        if let Some(ref mut cm) = self.copy_mode {
            cm.toggle_kind(copy_view_top(&self.grid, self.scroll_offset), block, lines);
            self.drag_bounds = None;
            if cm.selecting {
                self.selection = cm.get_selection(&self.grid, self.scroll_offset);
            } else {
                self.selection = None;
            }
        }
    }

    /// Copy mode: go to line start
    pub fn copy_mode_goto_line_start(&mut self) {
        if let Some(ref mut cm) = self.copy_mode {
            cm.cursor_col = 0;
            if cm.selecting {
                self.selection = cm.get_selection(&self.grid, self.scroll_offset);
            }
        }
    }

    /// Copy mode: go to line end
    pub fn copy_mode_goto_line_end(&mut self) {
        if let Some(ref mut cm) = self.copy_mode {
            cm.cursor_col = self.grid.cols() - 1;
            if cm.selecting {
                self.selection = cm.get_selection(&self.grid, self.scroll_offset);
            }
        }
    }

    pub fn copy_mode_glyph(&mut self, forward: bool) {
        self.copy_mode_horizontal(forward, false);
    }

    pub fn copy_mode_word(&mut self, forward: bool) {
        self.copy_mode_horizontal(forward, true);
    }

    /// Step over continuation cells and wrap padding. Only word motions
    /// may cross a hard line break. Positions include scrollback.
    fn copy_step<T>(&self, (mut line, mut col): (usize, usize), forward: bool, words: bool,
        read: &mut impl FnMut(usize, usize) -> Option<T>)
        -> Option<(usize, usize)>
    {
        let cols = self.grid.cols();
        loop {
            if forward {
                col += 1;
                if col >= cols {
                    if !words && !self.grid.line_wrapped(line) { return None; }
                    line += 1;
                    if line >= self.grid.scrollback_len() + self.grid.rows() { return None; }
                    col = 0;
                }
            } else if col == 0 {
                line = line.checked_sub(1)?;
                if !words && !self.grid.line_wrapped(line) { return None; }
                col = cols - 1;
            } else {
                col -= 1;
            }
            if read(line, col).is_some() {
                return Some((line, col));
            }
        }
    }

    /// Reads the character of a cell, or nothing for the rest of a wide one.
    fn copy_reader(&self) -> impl FnMut(usize, usize) -> Option<char> + '_ {
        let mut cached = (usize::MAX, None);
        move |line, col| {
            if line != cached.0 { cached = (line, self.temporary_history_cells(line)); }
            let cell = cached.1.as_ref().map_or_else(|| self.line_cell(line, col), |cells| cells.get(col).unwrap_or_else(|| Cell::empty_ref()));
            (cell.width != 0 && !cell.attrs.contains(grid::CellAttrs::WIDE_SPACER)).then(|| cell.ch())
        }
    }

    /// Move to the next `find.ch` in the line, or next to it. A repeated
    /// search passes the character it stopped at before.
    pub fn copy_mode_find(&mut self, find: CopyFind, repeat: bool) {
        let Some(cm) = &mut self.copy_mode else { return };
        cm.pending_find = None;
        if !repeat { cm.last_find = Some(find); }
        let cm = *cm;
        let first = self.grid.scrollback_len() - self.scroll_offset + cm.cursor_row;
        let start = (first, cm.cursor_col);
        let mut pos = start;
        let mut read = self.copy_reader();
        let target = loop {
            let Some(next) = self.copy_step(pos, find.forward, false, &mut read) else { break None };
            if read(next.0, next.1) == Some(find.ch) && !(find.till && repeat && pos == start) {
                break Some(if find.till { pos } else { next });
            }
            pos = next;
        };
        drop(read);
        if let Some((line, col)) = target {
            self.copy_mode_move(line as isize - first as isize, col as isize - cm.cursor_col as isize);
        }
    }

    /// Repeat the last f, F, t or T, optionally the other way.
    pub fn copy_mode_find_again(&mut self, reverse: bool) {
        if let Some(find) = self.copy_mode.and_then(|cm| cm.last_find) {
            self.copy_mode_find(CopyFind { forward: find.forward != reverse, ..find }, true);
        }
    }

    /// h/l move one glyph. w/b seek the start of a whitespace-delimited word.
    fn copy_mode_horizontal(&mut self, forward: bool, words: bool) {
        let Some(cm) = self.copy_mode else { return };
        let first = self.grid.scrollback_len() - self.scroll_offset + cm.cursor_row;
        let mut pos = (first, cm.cursor_col);
        let mut reader = self.copy_reader();
        let mut read = |line, col| reader(line, col).map(char::is_whitespace);
        let mut skipping_space = !forward || read(pos.0, pos.1).unwrap_or(true);
        while let Some(next) = self.copy_step(pos, forward, words, &mut read) {
            if !words {
                pos = next;
                break;
            }
            if pos.0 != next.0 && !self.grid.line_wrapped(pos.0.min(next.0)) {
                if !forward && !skipping_space { break; }
                skipping_space = true;
            }
            let space = read(next.0, next.1).unwrap_or(true);
            if forward {
                pos = next;
                if skipping_space && !space { break; }
                skipping_space |= space;
            } else {
                if !skipping_space && space { break; }
                skipping_space = space;
                pos = next;
            }
        }
        if words && read(pos.0, pos.1).unwrap_or(true) { return; }
        drop(reader);
        self.copy_mode_move(pos.0 as isize - first as isize, pos.1 as isize - cm.cursor_col as isize);
    }

    /// Jump from a delimiter to its mate, counting nested pairs of the same kind.
    pub fn copy_mode_matching_bracket(&mut self) {
        let Some(cm) = self.copy_mode else { return };
        let history = self.grid.scrollback_len();
        let first = history - self.scroll_offset + cm.cursor_row;
        if cm.cursor_col >= self.grid.cols() || cm.cursor_row >= self.grid.rows() { return; }
        let start = self.display_cell(cm.cursor_row, cm.cursor_col).ch();
        let pairs = [
            ('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'),
            ('（', '）'), ('［', '］'), ('｛', '｝'), ('「', '」'), ('『', '』'),
            ('【', '】'), ('〈', '〉'), ('《', '》'),
        ];
        let Some((open, close)) = pairs.into_iter().find(|&(a, b)| a == start || b == start) else { return };
        let forward = start == open;
        let target = if forward { close } else { open };
        let mut depth = 0;
        let mut line = first;
        let mut text = String::new();
        let mut columns = Vec::new();
        while let Some(row) = self.grid.display_row(line, history) {
            // Keep compact history compact, even when a delimiter is unmatched.
            columns.clear();
            let content = if let Some(ascii) = row.search_ascii() {
                std::str::from_utf8(ascii).unwrap_or_default()
            } else {
                text.clear();
                self.grid.search_line(line, &mut text, &mut columns);
                &text
            };
            let column = |i: usize| columns.get(i).map_or(i, |c| c.0.into());
            let mut matches = |&(i, ch): &(usize, char)| {
                if ch != start && ch != target { return false; }
                if line == first {
                    let col = column(i);
                    if col == cm.cursor_col || (col > cm.cursor_col) != forward { return false; }
                }
                if ch == start { depth += 1; }
                else if depth == 0 { return true; }
                else { depth -= 1; }
                false
            };
            let found = if start.is_ascii() && target.is_ascii() {
                // ASCII delimiters cannot occur inside a multibyte UTF-8 character.
                let bytes = content.as_bytes();
                let mut hits = memchr::memchr2_iter(start as u8, target as u8, bytes)
                    .map(|i| (i, bytes[i] as char));
                if forward { hits.find(&mut matches) } else { hits.rfind(&mut matches) }
            } else {
                let mut chars = content.char_indices();
                if forward { chars.find(&mut matches) } else { chars.rfind(&mut matches) }
            };
            if let Some((byte, _)) = found {
                self.copy_mode_move(line as isize - first as isize, column(byte) as isize - cm.cursor_col as isize);
                return;
            }
            if forward { line += 1; } else if line > 0 { line -= 1; } else { break; }
        }
    }

    pub fn copy_mode_yank(&mut self) {
        if self.copy_mode.is_some_and(|cm| cm.selecting) {
            self.copy_selection();
        }
        self.exit_copy_mode();
    }

    // ========== Focus events ==========

    /// Send focus event (CSI I / CSI O)
    pub fn send_focus_event(&self, focused: bool) -> Result<()> {
        if self.grid.modes.send_focus_events {
            let seq = if focused { b"\x1b[I" } else { b"\x1b[O" };
            self.pty.write(seq)?;
        }
        Ok(())
    }

    // ========== Synchronized Update ==========

    /// Check if Synchronized Update mode is enabled
    pub fn is_synchronized_update(&self) -> bool {
        self.grid.modes.synchronized_update
    }

    pub fn show_issue(&mut self, issue: &str) {
        self.process_output(issue.as_bytes());
        // The expanded banner can end mid-command at its byte limit.
        // Never let an unfinished control string consume the login prompt.
        self.vt_parser = vte::Parser::new();
        self.grid.vt_ground = true;
        self.dcs_handler = None;
        self.process_output(b"\r\n");
    }

    /// Process arbitrary output data (e.g., /etc/issue before login)
    ///
    /// This is similar to process_pty_output but takes external data.
    pub fn process_output(&mut self, data: &[u8]) {
        // Use fast path (single Performer) for external data
        let initial_cursor = (self.grid.cursor_row, self.grid.cursor_col);
        self.placement_order.take();
        self.grid.edited_from = u64::MAX;
        // APC sequences are not expected in /etc/issue
        self.pty_response.clear();

        let mut performer = performer!(self);

        for &byte in data {
            // vte calls unhook before executing CAN/SUB.
            if matches!(byte, 0x18 | 0x1a) { *performer.dcs_handler = None; }
            advance_vte(&mut self.vt_parser, &mut performer, byte);
        }
        self.grid.output_changed |= self.grid.cursor_visible()
            && initial_cursor != (self.grid.cursor_row, self.grid.cursor_col);
        self.update_search_after_output();
    }
}

#[cfg(test)]
mod wheel_tests {
    use super::WheelRemainder;

    #[test]
    fn finger_first_report_borrows_only_once() {
        for sign in [-1., 1.] {
            let mut w = WheelRemainder::default();
            let steps: Vec<_> = [0.4, 0.1, 0.5, 0.5, 0.5, 0., -0.5, 0.5, 0.]
                .map(|n| w.finger_steps(sign * n) * sign as i32).into();
            assert_eq!(steps, [0, 1, 0, 0, 1, 0, -1, 1, 0]);
        }
    }
    use crate::input::ScrollAxis::{Horizontal, Vertical};

    #[test]
    fn exact_notch_is_not_delayed_by_fractional_roundoff() {
        for n in [6, 10, 15, 24, 30, 120] {
            let mut wheel = WheelRemainder::default();
            for direction in [1, -1] {
                let delta = f64::from(direction) / f64::from(n);
                for _ in 1..n {
                    assert_eq!(wheel.steps(Vertical, delta, true), 0);
                }
                assert_eq!(wheel.steps(Vertical, delta, true), direction);
            }
        }
    }

    #[test]
    fn reversing_menu_scroll_starts_a_fresh_step_without_changing_pty_motion() {
        for sign in [-1., 1.] {
            let mut wheel = WheelRemainder::default();
            assert_eq!(wheel.menu_steps(sign * 0.75), 0);
            assert_eq!(wheel.menu_steps(-sign * 0.5), 0);
            assert_eq!(wheel.menu_steps(-sign * 0.5), -sign as i32);
            assert_eq!(wheel.menu_steps(sign * 0.75), 0);
            assert_eq!(wheel.menu_steps(0.), 0);
            assert_eq!(wheel.menu_steps(sign * 0.25), 0);
            let mut app = WheelRemainder::default();
            assert_eq!(app.steps(Vertical, sign * 0.75, true), 0);
            assert_eq!(app.steps(Vertical, -sign, true), 0);
            assert_eq!(app.steps(Vertical, -sign * 0.75, true), -sign as i32);
        }
    }

    #[test]
    fn fractional_motion_is_independent_on_each_axis() {
        let mut wheel = WheelRemainder::default();
        assert_eq!(wheel.steps(Horizontal, -0.75, true), 0);
        assert_eq!(wheel.steps(Vertical, 0.5, true), 0);
        assert_eq!(wheel.steps(Horizontal, -0.5, true), -1);
        assert_eq!(wheel.steps(Vertical, 1.5, true), 2);
        assert_eq!(wheel.steps(Horizontal, 1.25, true), 1);
    }

    #[test]
    fn local_history_accepts_only_vertical_motion_and_resets_app_fractions() {
        let mut wheel = WheelRemainder::default();
        assert_eq!(wheel.steps(Horizontal, 0.75, true), 0);
        assert_eq!(wheel.steps(Vertical, -0.75, true), 0);
        assert_eq!(wheel.steps(Horizontal, 3.0, false), 0);
        assert_eq!(wheel.steps(Vertical, 3.0, false), 3);
        assert_eq!(wheel.steps(Horizontal, 0.5, true), 0);
        assert_eq!(wheel.steps(Vertical, -0.5, true), 0);
    }
}

#[cfg(test)]
mod animation_tests {
    use super::*;

    fn animated(gaps: &[u32], loops: u32, state: AnimationState) -> TerminalImage {
        let mut image = TerminalImage::new(1, 1, 1, vec![0; 4]);
        image.root_gap = gaps[0];
        for (i, &gap) in gaps[1..].iter().enumerate() {
            image.frames.push(ImageFrame { number: i as u32 + 2, gap, data: vec![0; 4] });
        }
        image.loop_count = loops;
        image.animation_state = state;
        image
    }

    /// Frames shown over `ticks` steps of 10ms.
    fn run(image: &mut TerminalImage, ticks: usize) -> Vec<u32> {
        let mut now = image.last_frame_time;
        let mut shown = Vec::new();
        for _ in 0..ticks {
            now += std::time::Duration::from_millis(10);
            if image.advance_animation(now) {
                shown.push(image.current_frame);
            }
        }
        shown
    }

    #[test]
    fn small_wakeup_delays_do_not_accumulate_across_frames() {
        use std::time::Duration;
        let mut image = animated(&[20, 0, 30], 0, AnimationState::Running);
        let start = image.last_frame_time;
        for cycle in 0..100 {
            for (offset, frame) in [(20, 2), (50, 0)] {
                let due = start + Duration::from_millis(cycle * 50 + offset);
                assert!(!image.advance_animation(due - Duration::from_millis(1)));
                assert!(image.advance_animation(due + Duration::from_millis(2)));
                assert_eq!(image.current_frame, frame);
                assert_eq!(image.last_frame_time, due);
            }
        }
    }

    #[test]
    fn late_resume_gives_the_next_frame_its_full_gap() {
        use std::time::Duration;
        let mut image = animated(&[100, 10], 3, AnimationState::Running);
        let now = image.last_frame_time + Duration::from_secs(30);
        assert!(image.advance_animation(now));
        assert_eq!(image.current_frame, 1);
        assert!(!image.advance_animation(now + Duration::from_millis(9)));
        assert!(image.advance_animation(now + Duration::from_millis(10)));
        assert_eq!(image.current_loop, 1);
    }

    #[test]
    fn loop_count_plays_n_minus_one_times() {
        // v=3: two plays of frames 0,1, then it rests on the last frame.
        let mut image = animated(&[10, 10], 3, AnimationState::Running);
        assert_eq!(run(&mut image, 10), [1, 0, 1]);
        assert!(!image.is_animating());
        assert!(image.animation_deadline_for_test().is_none());
        // Setting the state again (a=a,s=3) restarts the count.
        image.current_loop = 0;
        assert_eq!(run(&mut image, 10), [0, 1]);
        // v=1 loops forever, v=2 plays once.
        assert_eq!(run(&mut animated(&[10, 10], 1, AnimationState::Running), 6).len(), 6);
        assert_eq!(run(&mut animated(&[10, 10], 2, AnimationState::Running), 6), [1]);
    }

    #[test]
    fn loading_waits_on_the_last_frame() {
        let mut image = animated(&[10, 10], 0, AnimationState::Loading);
        assert_eq!(run(&mut image, 5), [1]);
        assert!(!image.is_animating());
        image.frames.push(ImageFrame { number: 3, gap: 10, data: vec![0; 4] });
        assert!(image.is_animating());
        assert_eq!(run(&mut image, 5), [2]);
    }

    #[test]
    fn gapless_frames_are_skipped() {
        let mut image = animated(&[10, 0, 10], 0, AnimationState::Running);
        assert_eq!(run(&mut image, 2), [2, 0]);
        // A gapless root (the default) is skipped too.
        let mut image = animated(&[0, 10, 10], 0, AnimationState::Running);
        assert_eq!(run(&mut image, 3), [1, 2, 1]);
        // All gapless: nothing to animate, so no timer and no redraws.
        let mut image = animated(&[0, 0], 0, AnimationState::Running);
        assert!(run(&mut image, 3).is_empty());
        assert!(!image.is_animating());
    }

    #[test]
    fn stationary_loops_sleep_until_another_frame_can_be_shown() {
        let mut image = animated(&[0, 10], 0, AnimationState::Running);
        assert_eq!(run(&mut image, 5), [1]);
        assert!(!image.is_animating());
        image.root_gap = 10;
        assert_eq!(run(&mut image, 2), [0, 1]);
        let mut image = animated(&[10, 0], 1, AnimationState::Running);
        assert!(!image.is_animating());
        image.loop_count = 3;
        assert_eq!(run(&mut image, 5), [1]);
        assert_eq!(image.current_loop, 2);
        assert!(!image.is_animating());
        assert_eq!(run(&mut animated(&[10, 0], 1, AnimationState::Loading), 3), [1]);
    }

    #[test]
    fn virtual_animation_needs_a_rendered_tile() {
        let mut t = Terminal::for_test(8, 2);
        t.set_cell_size(8, 16);
        t.images.insert(animated(&[10, 10], 0, AnimationState::Running));
        feed_output(&mut t, b"\x1b_Ga=p,i=1,U=1,c=1,r=1,q=2\x1b\\");
        assert!(t.animation_deadline().is_none());
        t.images.get(1).unwrap().placeholder_visible.set(true);
        assert!(t.animation_deadline().is_some());
        t.images.get(1).unwrap().placeholder_visible.set(false);
        assert!(t.animation_deadline().is_none());
    }

    #[test]
    fn relative_animation_beyond_the_right_edge_waits_for_its_parent() {
        let mut t = Terminal::for_test(8, 2);
        t.set_cell_size(8, 16);
        t.images.insert(animated(&[10, 10], 0, AnimationState::Running));
        feed_output(&mut t, b"\x1b_Ga=t,i=2,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed_output(&mut t, b"\x1b[1;7H\x1b_Ga=p,i=2,p=1,C=1,q=2\x1b\\");
        feed_output(&mut t, b"\x1b_Ga=p,i=1,p=2,P=2,Q=1,H=5,q=2\x1b\\");
        let child_col = |t: &Terminal| t.grid.image_placements.iter().find(|p| p.id == 1).unwrap().col;
        assert_eq!(child_col(&t), 11);
        let due = t.images.get(1).unwrap().last_frame_time + std::time::Duration::from_secs(1);
        assert!(t.animation_deadline().is_none());
        assert!(!t.advance_animations(due));
        feed_output(&mut t, b"\x1b[H\x1b_Ga=p,i=2,p=1,C=1,q=2\x1b\\");
        assert_eq!(child_col(&t), 5);
        assert!(t.animation_deadline().is_some());
        assert!(t.advance_animations(due));
        assert_eq!(t.images.get(1).unwrap().current_frame, 1);
    }

    #[test]
    fn hidden_animations_wait_for_a_visible_placement() {
        let mut t = Terminal::for_test(8, 2);
        t.set_cell_size(8, 16);
        t.images.insert(animated(&[10, 10], 0, AnimationState::Running));
        assert!(t.animation_deadline().is_none());
        feed_output(&mut t, b"\x1b_Ga=p,i=1,q=2\x1b\\");
        let due = t.animation_deadline().unwrap();
        t.set_visible(false);
        assert!(t.animation_deadline().is_none());
        assert!(!t.advance_animations(due));
        t.set_visible(true);
        assert_eq!(t.animation_deadline(), Some(due));
        feed_output(&mut t, b"\r\nA\r\nB");
        assert!(t.animation_deadline().is_none());
        assert!(!t.advance_animations(due));
        assert_eq!(t.images.get(1).unwrap().current_frame, 0);
        t.scroll_back(1);
        assert_eq!(t.animation_deadline(), Some(due));
        assert!(t.advance_animations(due));
        assert_eq!(t.images.get(1).unwrap().current_frame, 1);
    }

    fn feed_output(term: &mut Terminal, bytes: &[u8]) {
        term.read_buf[..bytes.len()].copy_from_slice(bytes);
        term.pending_output = 0..bytes.len();
        while term.has_buffered_output() {
            term.process_pty_output(bytes.len()).unwrap();
        }
    }

    #[test]
    fn all_split_points_preserve_state_and_replies() {
        for s in [
            "日本語e\u{301}👩‍💻🇯🇵❤️ABC",
            "ab\x1b[4:3;38:2::10:20:30m赤\x1b[mZ",
            "A\x1b]8;id=x;https://example.org\x1b\\link\x1b]8;;\x07B",
            "\x1b]2;日本語\x1b\\A\x1b]7;file:///tmp\x07B",
            "A\x1bP$qm\x1b\\B\x1bP+q544e\x1b\\C",
            "\x1b[?2026h日\x1b[?2026l\x1b[?2026h本\x1b[?2026l",
            "\x1b[>1uA\x1b[?1049h\x1b[>3uB\x1b[?1049lC",
            "\x1b[2;3rabc\r\nXYZ\r\n123\r\n日本語\x1b[r",
            "\x1b(0lqqk\x1b(B\x1b[2b\x1b[6n.",
            "A\x1b[?25l\x1b[?25$p\x1b[?25hB\x1b[18t",
            "A\x1b_Ga=q,i=1,s=1,v=1,f=24;AAAA\x1b\\B",
            "A\x1bPq#1;2;100;0;0~\x1b\\B",
            // A control inside an escape hands the string to vte itself.
            "A\x1b\x07]0;x\x1b[1mB\x1b[2;3HC\x1b[K",
            "A\x1b\x1b]2;t\x07B\x1b[3\x1b]8;;http://a\x07C\x1b[1;\x1b]2;u\x1b\\D",
            "\x1b[?2026hA\x1b[?2026l\x1b]8;;http://b\x1b\\B\x1b7\x1b]8;;\x07\x1b8C\x1b",
            "A\x1b\\B\x1bc\x1b]2;v\x07\x1b[1mC\x1b_x\x1b\\D\x1b\x18E",
            "A\x1b[2;4H日本\x1b[1;2f\x1b[;3HB\x1b[3G\x1b[X\x1b[0;0HC\x1b[2d\x1b[9CD\x1b[1K",
            "\x1b[2;3r\x1b[?6hA\x1b[9;9HB\x1b[2A\x1b[3DC\x1b[B\x1b[12345HD\x1b[1;2;3HE\x1b[?2KF\x1b[2K",
        ] {
            let run = |parts: &[&[u8]]| {
                let mut t = Terminal::for_test(10, 4);
                for part in parts { feed_output(&mut t, part); }
                let g = &t.grid;
                ((0..4).map(|r| format!("{:?}", g.screen_row(r))).collect::<Vec<_>>(),
                 g.cursor_row, g.cursor_col, g.pen_sgr(), g.keyboard.kitty_flags,
                 g.synchronized_update(), g.scrollback_len(), g.image_placements.len(),
                 t.replies.into_inner(), g.window_title.clone(), t.current_directory)
            };
            let bytes = s.as_bytes();
            // Single bytes never reach the shortcuts for whole sequences.
            let expected = run(&bytes.chunks(1).collect::<Vec<_>>());
            for i in 1..=bytes.len() {
                let (a, b) = bytes.split_at(i);
                assert_eq!(if b.is_empty() { run(&[a]) } else { run(&[a, b]) }, expected, "{s:?} at {i}");
            }
        }
    }

    #[test]
    fn sgr_colors_match_bytewise_parsing_at_every_split() {
        for params in [
            "1", "2", "3", "4", "5", "7", "8", "9", "21", "22", "23", "24", "25", "27", "28", "29",
            "90", "97", "100", "107", "98", "108",
            "40", "47", "39", "49", "44;1", "48",
            "38;2;0;32;255", "48;2;255;004;1", "38;5;0", "48;5;255",
            "38;2;256;3;4", "48;5;999", "38;2;;1;2", "38;5;0001",
            "48;2;1;2;3;1", "38;5;4;48;5;3", "38:2::1:2:3", "38;2;1;2",
            "", ";", "01;34", "0;1;4;97;104", "22;39", "3;58;5;9;4", "2;53;9;7;5", "21;27;", "1;4:3;32", "0001",
            "38;5", "38;5;300;1", "1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;3", "1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;3",
        ] {
            let data = format!("\x1b[1;31;42mAB\x1b[{params}mXY日Z");
            let run = |parts: &[&[u8]]| {
                let mut term = Terminal::for_test(8, 2);
                for part in parts { feed_output(&mut term, part); }
                (term.grid.screen_row(0).to_vec(), term.grid.pen_sgr(), term.grid.cursor_col)
            };
            let bytes = data.as_bytes();
            let expected = run(&bytes.chunks(1).collect::<Vec<_>>());
            for i in 1..=bytes.len() {
                let (a, b) = bytes.split_at(i);
                assert_eq!(run(&[a, b]), expected, "{params} split at {i}");
            }
        }
    }

    #[test]
    fn mixed_pty_reads_match_single_byte_delivery() {
        // Exercise both the bulk paths and transitions between protocols.
        let data = concat!(
            // Keep a protected hyperlink across SGR changes over a background
            // fill. Repeat the last printable byte across the right margin.
            "\x1b[44m\x1b[K\x1b[1\"q\x1b]8;;https://example.org\x07",
            "ab\x1b[91mCD\x1b[4mEF\x1b[24mgh\x1b[0m\x1b[4b\x1b]8;;\x07\x1b[0\"q\r\n",
            "\x1b[?9h\x1b[?9$p\x1b[?1000h\x1b[?9$p\x1b[?1000$p",
            "\x1b]7;kitty-shell-cwd:///日本;%20?#\x1b\\",
            "\x1b]8;;https://example.org\x07\x1b[32mlink\x1b[39m\x1b]8;;\x1b\\",
            "A\x1b[38;2;88;5;100mB\x1b[m\x1b[6n\x1b]2;demo\x07\x1b[48;5;4mZ\x1b[m",
            "\x1b]777;notify;test;one;二;\x07\x1b]9;4;1;73\x1b\\",
            "\x1bP+q6B444335;6B555039\x1b\\",
            "\x1b[?7l123456789❤\u{fe0f}\r\n\x1b[?7h123456789❤\u{fe0f}",
            "日本語👩‍💻e\u{301}\x1b[44m\x1b[K\x1b[m\r\n",
            "\x1b[?2026h\x1bPq#0;2;100;0;0~~\x1b\\",
            "\x1b_Ga=t,i=4294967295,f=24,s=1,v=1,q=2;AAD/\x1b\\",
            "\x1b_Ga=d,d=A;\x1b\\\x1b[?2026l\x1b[6n",
        ).as_bytes();
        let run = |mut seed: u32| {
            let mut t = Terminal::for_test(10, 4);
            let mut rest = data;
            while !rest.is_empty() {
                let len = match seed {
                    0 => 1,
                    u32::MAX => rest.len(),
                    _ => {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        1 + (seed as usize >> 16) % 43
                    }
                };
                let (part, tail) = rest.split_at(len.min(rest.len()));
                feed_output(&mut t, part);
                rest = tail;
            }
            let g = &t.grid;
            let rows = (0..g.scrollback_len() + g.rows()).map(|i| {
                (g.display_row(i, g.scrollback_len()).unwrap().cells().to_vec(), g.line_wrapped(i))
            }).collect::<Vec<_>>();
            let notices = t.notifications.into_iter().map(|n| (n.title, n.body)).collect::<Vec<_>>();
            (rows, g.cursor_row, g.cursor_col, t.replies.into_inner(), t.current_directory,
             notices, t.progress, g.image_placements.clone())
        };
        let reference = run(0);
        for seed in (1..=32).chain([u32::MAX]) {
            assert_eq!(run(seed), reference, "seed {seed}");
        }
    }

    #[test]
    fn xterm_sgr_stack_restores_selected_and_nested_attributes() {
        let mut t = Terminal::for_test(20, 4);
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[1;3;4:3;31;42;58;5;45m\x1b[#{\x1b[0;94m\x1b[1;30#p\x1b[1;9;32;44m\x1b[#q");
        assert_eq!(t.grid.pen_sgr(), "0;9;94;44");
        feed_output(&mut t, b"\x1b[#}\x1b[#}");
        assert_eq!(t.grid.pen_sgr(), "0;1;3;4:3;31;42;58;5;45");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        for _ in 0..11 { feed_output(&mut t, b"\x1b[#{"); }
        feed_output(&mut t, b"\x1b[0m\x1b[#}");
        assert_eq!(t.grid.pen_sgr(), "0");
        feed_output(&mut t, b"\x1b[#}");
        assert_eq!(t.grid.pen_sgr(), "0;1;3;4:3;31;42;58;5;45");
        feed_output(&mut t, b"\x1b[!p\x1b[#}");
        assert_eq!(t.grid.pen_sgr(), "0");
    }

    #[test]
    fn xterm_tab_reports_are_atomic_across_reads() {
        let seq = b"\x1b[2$w\x1bP2$t1/4/18\x1b\\\x1b[2$w\x1bP2$t7/8\x18\x1bP2$t9/x\x1b\\\x1b[2$w\x1bP2$t\x1b\\\x1b[2$w";
        for i in 1..seq.len() {
            let mut t = Terminal::for_test(18, 3);
            t.clear_dirty();
            t.grid.output_changed = false;
            feed_output(&mut t, &seq[..i]);
            feed_output(&mut t, &seq[i..]);
            assert_eq!(&*t.replies.borrow(), b"\x1bP2$u9/17\x1b\\\x1bP2$u1/4/18\x1b\\\x1bP2$u1/4/18\x1b\\\x1bP2$u\x1b\\");
            assert!(!t.grid.output_changed && !t.has_dirty_rows());
            feed_output(&mut t, b"\x1bP2$t4/7\x1b\\\t");
            assert_eq!(t.grid.cursor_col, 3);
        }
    }

    #[test]
    fn xterm_sgr_pop_does_not_restore_erase_protection() {
        let mut t = Terminal::for_test(10, 4);
        feed_output(&mut t, b"\x1b[1\"q\x1b[#{\x1b[2\"q\x1b[#}");
        assert!(!t.grid.protected());
        feed_output(&mut t, b"\x1b[#{\x1b[1\"q\x1b[#}");
        assert!(t.grid.protected());
    }

    #[test]
    fn xterm_rectangle_reports_only_common_attributes_without_damage() {
        let mut t = Terminal::for_test(10, 4);
        feed_output(&mut t, b"\x1b[3;31;42mAA\x1b[32mBB\x1b[2;4r\x1b[?6h\x1b[0;4:3;38;2;8;9;10m");
        feed_output(&mut t, "漢字".as_bytes());
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[1;2;1;3#|\x1b[2;1;1;4#|\x1b[#|");
        assert_eq!(t.replies.take(), b"\x1b[0;4:3;38;2;8;9;10m\x1b[0m");
        feed_output(&mut t, b"\x1b[?6l");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[1;1;1;4#|\x1b[1;1;1;2#|\x1b[1;1;1;99#|");
        assert_eq!(t.replies.take(), b"\x1b[0;3;42m\x1b[0;3;31;42m\x1b[0m");
        assert_eq!(t.grid.pen_sgr(), "0;4:3;38;2;8;9;10");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn xterm_cursor_report_roundtrips_pending_wrap_and_charset() {
        let mut t = Terminal::for_test(18, 5);
        feed_output(&mut t, b"\x1b[1$w");
        assert_eq!(t.replies.take(), b"\x1bP1$u1;1;1;@;@;@;0;2;L;BBAA\x1b\\");
        feed_output(&mut t, b"\x1b[2;4r\x1b[?6h\x1b[1;18H\x1b[1;4;5;7m\x1b[1\"q\x1b)0\x0eX");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[1$w");
        let mut restore = t.replies.take();
        assert_eq!(restore, b"\x1bP1$u2;18;1;O;A;I;1;2;L;B0AA\x1b\\");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        restore[4] = b't';
        feed_output(&mut t, b"\x1b[?6l\x1b[0;31m\x1b[2\"q\x0f\x1b)B");
        for byte in restore { feed_output(&mut t, &[byte]); }
        assert_eq!(t.grid.pen_sgr(), "0;1;5;7;4;31");
        assert!(t.grid.protected() && t.grid.origin_mode());
        feed_output(&mut t, b"q");
        assert_eq!(t.grid.cell(2, 0).grapheme, "─");
        assert_eq!(t.grid.cursor_col, 1);
    }

    #[test]
    fn xterm_invalid_or_cancelled_cursor_restore_is_atomic() {
        let mut t = Terminal::for_test(18, 5);
        let valid = b"\x1bP1$t2;3;1;A;@;@;0;2;L;BBAA";
        feed_output(&mut t, valid);
        feed_output(&mut t, b"\x18\x1bP1$t3;4;1;O;A;A;1;2;L;B0AX\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 0));
        assert_eq!(t.grid.pen_sgr(), "0");
        feed_output(&mut t, valid);
        feed_output(&mut t, b"\x9c");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 2));
        assert_eq!(t.grid.pen_sgr(), "0;1");
    }

    #[test]
    fn xterm_palette_and_title_stacks_are_independent() {
        let mut t = Terminal::for_test(12, 3);
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[#R\x1b[22t\x1b[#S\x1b[23t\x1b[#S\x1b[#P\x1b[#R\x1b[#Q\x1b[#R");
        assert_eq!(t.replies.take(), b"\x1b[?0;0#Q\x1b[1;10#S\x1b[0;10#S\x1b[?1;1#Q\x1b[?0;1#Q");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed_output(&mut t, b"\x1b[?2031h\x1b]30001\x07\x1b]21;background=#ffffff;1=#123456\x07\x1b[3#P\x1b]30101\x07");
        assert_eq!(t.replies.take(), b"\x1b[?997;2n\x1b[?997;1n");
        feed_output(&mut t, b"\x1b[3#Q\x1b[#R");
        assert_eq!(t.replies.take(), b"\x1b[?997;2n\x1b[?0;3#Q");
        assert_eq!(t.grid.get_palette_color(1), (18, 52, 86));
        assert!(t.grid.output_changed && t.has_dirty_rows());
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[3#Q\x1b[11#P\x1b[11#Q\x1b[#R");
        assert_eq!(t.replies.take(), b"\x1b[?0;3#Q");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn xterm_other_keys_query_replays_the_active_level() {
        let mut t = Terminal::for_test(12, 3);
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[>4;2m\x1b[?4m\x1b[>4n");
        let reply = t.replies.take();
        assert_eq!(reply, b"\x1b[>4;2m");
        assert_eq!(t.grid.modify_other_keys(), 0);
        feed_output(&mut t, &reply);
        assert_eq!(t.grid.modify_other_keys(), 2);
        feed_output(&mut t, b"\x1b[>m\x1b[>4;65535m\x1b[?4m");
        assert_eq!(t.replies.take(), b"\x1b[>4;0m");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn xterm_private_modes_save_independently_and_report_status() {
        let mut t = Terminal::for_test(12, 3);
        t.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[?1;67;1004;2004h\x1b[?1;7;67;1004;2004s\x1b[?1;7;67;1004;2004l\x1b[?1;7;67;2004r");
        for mode in [1, 7, 67, 2004] { assert_eq!(t.grid.is_mode_set(mode), Some(true)); }
        assert_eq!(t.grid.is_mode_set(1004), Some(false));
        feed_output(&mut t, b"\x1b[?1004r\x1b[?67$p\x1b[?15n\x1b[?55n\x1b[?56n");
        assert_eq!(t.grid.is_mode_set(1004), Some(true));
        assert_eq!(&*t.replies.borrow(), b"\x1b[?67;1$y\x1b[?13n\x1b[?53n\x1b[?57;0n");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed_output(&mut t, b"\x1b[!p\x1b[?67r");
        assert_eq!(t.grid.is_mode_set(67), Some(false));
    }

    #[test]
    fn split_queries_return_once_in_order_without_damage() {
        let seq = b"\x1b[6n\x1b[18t\x1b[?25$p\x1bP$qr\x1b\\\x1b]11;?\x07\x1b[5n";
        for i in 1..seq.len() {
            let mut t = Terminal::for_test(10, 4);
            feed_output(&mut t, b"\x1b]11;#0000ff\x07");
            t.clear_dirty();
            t.grid.output_changed = false;
            for bytes in [&seq[..i], &seq[i..]] {
                feed_output(&mut t, bytes);
                assert!(!t.grid.output_changed && !t.grid.frame_complete && !t.has_dirty_rows());
            }
            assert_eq!(&*t.replies.borrow(),
                b"\x1b[1;1R\x1b[8;4;10t\x1b[?25;1$y\x1bP1$r1;4r\x1b\\\x1b]11;rgb:0000/0000/ffff\x07\x1b[0n");
        }
    }

    #[test]
    fn navigate_rechecks_overwritten_and_appended_matches() {
        let mut t = Terminal::for_test(10, 4);
        feed_output(&mut t, b"hit hit");
        t.start_search();
        t.search.as_mut().unwrap().query = "hit".into();
        t.submit_search();
        feed_output(&mut t, b"\x1b[6n\x1b[1G");
        assert!(!t.search.as_ref().unwrap().stale);
        feed_output(&mut t, b"---");
        assert!(t.get_search_matches_for_display_row(0).is_empty());
        t.navigate_search(false);
        assert_eq!(t.current_match_line(), Some((0, 4)));
        feed_output(&mut t, b"\r\nhit");
        t.navigate_search(false);
        assert_eq!(t.current_match_line(), Some((1, 0)));
        feed_output(&mut t, b"\r---");
        t.navigate_search(true);
        assert_eq!(t.current_match_line(), Some((0, 4)));
        feed_output(&mut t, b"\x1b[2J");
        t.navigate_search(false);
        assert_eq!(t.current_match_line(), None);
    }

    #[test]
    fn breaking_a_wrap_invalidates_a_cross_row_match() {
        let mut t = Terminal::for_test(4, 3);
        feed_output(&mut t, b"abcdef");
        t.start_search();
        t.search.as_mut().unwrap().query = "def".into();
        assert!(t.submit_search());
        assert_eq!(t.current_match_line(), Some((0, 3)));
        feed_output(&mut t, b"\x1b[H\x1b[K");
        t.navigate_search(false);
        assert_eq!(t.current_match_line(), None);
    }

    #[test]
    fn output_marks_do_not_follow_replacement_rows() {
        let mut t = Terminal::for_test(10, 4);
        for edit in [b"\x1b[H\x1b[L".as_slice(), b"\x1b[2J"] {
            feed_output(&mut t, b"\x1b[H\x1b]133;C\x07value\x1b]133;D\x07");
            assert_eq!(t.last_output_text().as_deref(), Some("value"));
            feed_output(&mut t, edit);
            feed_output(&mut t, b"\x1b[Hother");
            assert!(t.last_output_text().is_none());
        }
    }

    #[test]
    fn output_range_survives_wrap_resize_and_expires_with_history() {
        let mut t = Terminal::test_with_scrollback(10, 3, 5);
        feed_output(&mut t, "cmd\x1b]133;C\x07日本語abcde\x1b]133;D;0\x07next".as_bytes());
        assert_eq!(t.last_output_text().as_deref(), Some("日本語abcde"));
        t.resize(6, 4);
        assert_eq!(t.last_output_text().as_deref(), Some("日本語abcde"));
        feed_output(&mut t, b"\r\n\x1b]133;C\x07line1\r\nline2\r\n");
        assert_eq!(t.last_output_text(), None);
        feed_output(&mut t, b"\x1b]133;D\x07\x1b]133;A\x07$ ");
        assert_eq!(t.last_output_text().as_deref(), Some("line1\nline2\n"));
        feed_output(&mut t, b"\x1b[?1049h");
        assert_eq!(t.last_output_text(), None);
        feed_output(&mut t, b"\x1b[?1049l\x1b[12S\x1b[12S\x1b[12S");
        assert_eq!(t.last_output_text(), None);
    }

    #[test]
    fn printable_runs_match_bytewise_vte() {
        let data = concat!(
            "\x1b[20hzero\r\n\r\none\r\n\x1b[20ltwo\r\nthree\r\nplain row\r\n",
            "日本語の表示。カナ漢字\x1b[2b\r\n全角か\u{3099}字\r\n",
            "漢字🇯🇵👩‍💻❤️\r\n\x1b[32m色付き文字\x1b[m\r\n",
            "あいうえお\r\x1b[2G追記\r\n漢字\u{fe0f}文字\r\n",
            "a ✅ b 👩‍💻 c 🇯🇵 d ❤️ \x1b[2b\r\n",
            "a 🇯🇵🇩🇪🇨 🇺 🏽 👍🏽 🧑‍🧑‍🧒 👨‍⚕️\r\n",
            "abc\x1b[32mPASS\x1b[0m\x1b[1;34mtest\x1b[m\r\n",
            "a日A本B語C!\x1b[2b\r\n日a✅b字c\x1b[2b\r\n",
            "\x1b(0日q本xl\x1b(B\r\n",
            "\x1b]8;;https://example.org\x07a日b✅c\x1b]8;;\x07\r\n",
            "abc日本語\rABCDEFGHIJK\x1b[2b\r\n",
            "\x1b[1;31;4:3;58;5;9mstyled text\x1b[m\r\n",
            "\x1b]8;;https://example.org\x1b\\link text\x1b]8;;\x07",
            "\x1b(0lqqqqk\x1b(B\r\n\x1b[4hinsert\x1b[4l",
            "👩‍💻1234e\u{301}plain\x1b[?7lmore-than-one-row\x1b[?7h",
            "\x1b]2;not printed\x07\x1bP$qm\x1b\\end\r\n",
            "one long line of text over several rows, then\rover\n\nbelow\r\n",
            "0123456789\u{301}x0123456789日本語の長い文章をここに書いて折り返す\u{3099}。x長い行をさらに続ける\r\n",
            "\x1b[1;7mbold\x1b(B\x1b[m \x1b(0qq\x1b(Bqq\x1b)0\x0eqq\x1b(Bqq\x0f\x1b)Bqq\r\n",
            "0123456789\x1b(0qqqqqqqqqqqq\x1b(B\x1b[2;3r\x1b[3;1Hinside the region\x1b[4;1Hbelow the region\x1b[r",
            "\x1b[20h\x1b[4;1Hnew\nline\r\n\x1b[20l",
        );
        let mut reference = Terminal::for_test(10, 4);
        for byte in data.as_bytes() {
            // Force the reference row into full cells before each write.
            let _ = reference.grid.screen_row(reference.grid.cursor_row);
            feed_output(&mut reference, std::slice::from_ref(byte));
        }
        for size in [2, 3, 7, 10, 33, data.len()] {
            let mut actual = Terminal::for_test(10, 4);
            for chunk in data.as_bytes().chunks(size) {
                feed_output(&mut actual, chunk);
            }
            let snapshot = |grid: &Grid| {
                let mut rows = Vec::new();
                for row in 0..grid.scrollback_len() {
                    rows.push(format!("{:?}", grid.scrollback_row(row).unwrap()));
                }
                for row in 0..grid.rows() {
                    rows.push(format!("{:?}", grid.screen_row(row)));
                }
                let wrapped = (0..grid.rows()).map(|row| grid.is_line_wrapped(row)).collect::<Vec<_>>();
                (grid.cursor_row, grid.cursor_col, wrapped, rows)
            };
            assert_eq!(snapshot(&actual.grid), snapshot(&reference.grid), "chunk {size}");
        }
    }

    #[test]
    #[ignore = "local throughput measurement, run with --release --ignored --nocapture"]
    fn bench_terminal_scroll() {
        for (kind, line) in [
            ("ansi", "\x1b[32mPASS\x1b[0m  \x1b[1;34msrc/terminal/grid.rs\x1b[0m  ".to_owned() + &"sample ".repeat(5)),
            ("blank", String::new()),
            ("ascii", "x".repeat(70)),
            ("cjk", "日本語の表示と入力を確認する。コンソールで開発中です。 Rust".into()),
            ("emoji", "build ✅  開発 👩‍💻  🇯🇵  ❤️  ".to_owned() + &"output ".repeat(4)),
        ] {
            let mut term = Terminal::for_test(100, 37);
            let data = format!("{}\r\n", line).repeat(10000);
            for iteration in 1..=3 {
                let start = std::time::Instant::now();
                for chunk in data.as_bytes().chunks(4096) {
                    feed_output(&mut term, chunk);
                }
                eprintln!("{kind}, batch {iteration}: {:?}", start.elapsed());
            }
            assert_eq!(term.grid.scrollback_total(), 30000 - 36);
        }
    }

    /// Full-screen applications repaint rows in place instead of scrolling.
    #[test]
    #[ignore = "local throughput measurement, run with --release --ignored --nocapture"]
    fn bench_screen_redraw() {
        let page = |line: &dyn Fn(usize) -> String| {
            (0..50).map(|row| format!("\x1b[{};1H{}", row + 1, line(row))).collect::<String>()
        };
        let cases: [(&str, [String; 2]); 5] = [
            ("editor", std::array::from_fn(|i| page(&|row| format!(
                "\x1b[33m{:4} \x1b[m    \x1b[1;34mlet\x1b[m value = \x1b[32m\"text {}\"\x1b[m;\x1b[K", row + i, row * 7 + i)))),
            ("japanese", std::array::from_fn(|i| page(&|row| format!(
                "{:4} 日本語の文章を画面いっぱいに表示する。{}\x1b[K", row + i, if (row + i) % 2 == 0 { "確認" } else { "入力した" })))),
            ("panel", std::array::from_fn(|i| page(&|row| if row % 10 == 0 {
                format!("\x1b[38;2;80;80;80m╭{}╮\x1b[m", "─".repeat(118))
            } else {
                format!("\x1b[38;2;80;80;80m│\x1b[m {:<116} \x1b[38;2;80;80;80m│\x1b[m", format!("item {}", row + i))
            }))),
            ("graph", std::array::from_fn(|i| page(&|row| (0..12).map(|n| format!(
                "\x1b[38;2;{};200;90m⣿⣷⣄⡀{}\x1b[m", (row * n) % 256, ["▁▂▃▄", "▅▆▇█"][(row + n + i) % 2])).collect()))),
            ("status", std::array::from_fn(|i| page(&|row| format!(
                "\x1b[{}G\x1b[7m {:3}% \x1b[27m\x1b[0;38;5;{}mrunning\x1b[0m", 20 + row % 3, (row + i) % 100, 100 + row)))),
        ];
        for (name, frames) in cases {
            let mut report = format!("{name:10}");
            for drawn in [false, true] {
                let mut t = Terminal::test_with_scrollback(120, 50, 100);
                feed_output(&mut t, b"\x1b[?1049h");
                let mut times = [std::time::Duration::ZERO; 401];
                for (i, time) in times.iter_mut().enumerate() {
                    let start = std::time::Instant::now();
                    for chunk in frames[i % 2].as_bytes().chunks(4096) { feed_output(&mut t, chunk); }
                    // Include the cells the renderer reads, so deferred work counts.
                    if drawn { for row in 0..50 { std::hint::black_box(t.grid.display_row(row, 0).unwrap().cells()); } }
                    *time = start.elapsed();
                }
                times.sort();
                report += &format!("  {} {:?}", if drawn { "drawn" } else { "unread" }, times[200]);
            }
            eprintln!("{report}  ({} bytes)", frames[0].len());
        }
    }

    /// Parser speed for the colors and cursor jumps of common programs. Like
    /// the renderer, read all cells after every 64 KiB.
    #[test]
    #[ignore = "local parser measurement, run with --release --ignored --nocapture"]
    fn bench_styled_output() {
        let mut seed = 2u32;
        let mut rand = |n: u32| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 8) % n };
        let mut text = |line: &dyn Fn(usize, &mut dyn FnMut(u32) -> u32, &str) -> String| (0..6000).map(|i| {
            let word: String = (0..2 + rand(8)).map(|_| char::from(b'a' + rand(26) as u8)).collect();
            line(i, &mut rand, &word)
        }).collect::<String>();
        let cases = [
            ("normal colors", text(&|i, _, w| format!("\x1b[32m{i:4}\x1b[m \x1b[35mlet\x1b[m \x1b[34m{w}\x1b[m = \x1b[33m{w}\x1b[m(\x1b[32m\"{w}\"\x1b[m);\r\n"))),
            ("bright colors", text(&|i, _, w| format!("\x1b[90m{i:4}\x1b[0m \x1b[95mlet\x1b[0m \x1b[94m{w}\x1b[0m = \x1b[93m{w}\x1b[0m(\x1b[92m\"{w}\"\x1b[0m);\r\n"))),
            ("bold and dim", text(&|i, _, w| format!("\x1b[2m{i:4}\x1b[22m \x1b[1mlet\x1b[22m \x1b[1;36m{w}\x1b[0m = \x1b[7m{w}\x1b[27m(\x1b[3m\"{w}\"\x1b[23m);\r\n"))),
            ("256 colors", text(&|i, r, w| format!("\x1b[38;5;{}m{i:4}\x1b[39m \x1b[38;5;{}mlet {w}\x1b[39m = \x1b[38;5;{}m{w}\x1b[39m;\r\n", r(256), r(256), r(256)))),
            ("jumps", text(&|_, r, w| format!("\x1b[{};{}H\x1b[{}m{w}\x1b[m", r(54) + 1, r(180) + 1, [1, 7, 31, 44][r(4) as usize]))),
            ("jumps, erase", text(&|_, r, w| format!("\x1b[{};{}H\x1b[{}m{w}\x1b[m\x1b[K", r(54) + 1, r(180) + 1, [1, 7, 31, 44][r(4) as usize]))),
            ("editor page", text(&|i, _, w| format!("\x1b[{};1H\x1b[33m{:4} \x1b[m  \x1b[1;34mlet\x1b[m {w} = \x1b[32m\"{w}\"\x1b[m;\x1b[90m // {w}\x1b[m\x1b[K", i % 54 + 1, i % 400))),
        ];
        let only = std::env::var("BCON_BENCH_ONLY").ok();
        for (name, text) in cases.into_iter().filter(|case| only.as_deref().is_none_or(|only| only == case.0)) {
            let mut t = Terminal::test_with_scrollback(192, 54, 1000);
            let mut best = f64::MAX;
            for _ in 0..40 {
                let start = std::time::Instant::now();
                for chunk in text.as_bytes().chunks(65536) {
                    for part in chunk.chunks(4096) { feed_output(&mut t, part); }
                    for row in 0..54 { std::hint::black_box(t.grid.display_row(row, 0).unwrap().cells()); }
                }
                best = best.min(start.elapsed().as_secs_f64());
            }
            eprintln!("{name:15} {:7.1} MB/s", text.len() as f64 / best / 1e6);
        }
    }

    /// Replay recorded output of real programs: every *.raw file in the
    /// directory BCON_BENCH_RECORDINGS, on a screen of 160x48.
    #[test]
    #[ignore = "needs recordings, run with --release --ignored --nocapture"]
    fn bench_recordings() {
        let Ok(dir) = std::env::var("BCON_BENCH_RECORDINGS") else { return };
        let only = std::env::var("BCON_BENCH_ONLY").ok();
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|file| file.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "raw")).collect();
        files.sort();
        for path in files {
            let name = path.file_stem().unwrap().to_string_lossy();
            if only.as_deref().is_some_and(|only| only != name) { continue; }
            let data = std::fs::read(&path).unwrap();
            let mut best = [f64::MAX; 2];
            for _ in 0..60 {
                for (drawn, best) in best.iter_mut().enumerate() {
                    let mut t = Terminal::test_with_scrollback(160, 48, 1000);
                    let start = std::time::Instant::now();
                    for chunk in data.chunks(4096) {
                        feed_output(&mut t, chunk);
                        if drawn == 1 { for row in 0..48 { std::hint::black_box(t.grid.display_row(row, 0).unwrap().cells()); } }
                    }
                    *best = best.min(start.elapsed().as_secs_f64());
                }
            }
            let mut t = Terminal::test_with_scrollback(160, 48, 1000);
            VTE_BYTES.with(|n| n.set(0));
            for chunk in data.chunks(4096) { feed_output(&mut t, chunk); }
            let [unread, drawn] = best.map(|time| data.len() as f64 / time / 1e6);
            eprintln!("{name:8} {:7} bytes  unread {unread:6.1} MB/s  drawn {drawn:6.1} MB/s  {:5.2}% byte by byte",
                data.len(), VTE_BYTES.with(|n| n.get()) as f64 * 100. / data.len() as f64);
        }
    }

    #[test]
    #[ignore = "local image bookkeeping measurement, run with --release --ignored --nocapture"]
    fn bench_unchanged_placements() {
        let mut t = Terminal::for_test(100, 37);
        t.set_cell_size(8, 16);
        for id in 800..928 {
            feed_output(&mut t, format!(
                "\x1b_Ga=T,i={id},U=1,c=1,r=1,q=2,f=24,s=1,v=1;AQID\x1b\\"
            ).as_bytes());
        }
        assert_eq!(t.images.placed.len(), 128);
        t.dirty_image_ids.clear();
        let mut samples = [Vec::new(), Vec::new()];
        for i in 0..22 {
            let force = (i + 1) / 2 % 2;
            let start = std::time::Instant::now();
            for _ in 0..10_000 {
                // Force both checks to measure the cost of rebuilding
                // on every batch in the same optimized binary.
                t.grid.palette_changed = force != 0;
                t.grid.placement_added = force != 0;
                feed_output(&mut t, std::hint::black_box(b"\x1b[31m\x1b[0m"));
            }
            samples[force].push(start.elapsed());
            assert_eq!(t.images.placed, t.grid.placed_image_ids());
        }
        for (label, mut times) in ["unchanged", "forced"].into_iter().zip(samples) {
            times.sort_unstable();
            eprintln!("{label}, 10,000 batches: {:?}", times[5]);
        }
    }

    #[test]
    fn blank_erases_leave_clean_rows_and_respect_background() {
        let mut t = Terminal::for_test(20, 4);
        for seq in ["\x1b[2K", "\x1b[K", "\x1b[1K", "\x1b[8X", "\x1b[2J"] {
            t.grid.output_changed = false;
            t.grid.clear_dirty();
            feed_output(&mut t, seq.as_bytes());
            assert!(!t.grid.output_changed && !t.grid.has_dirty_rows(), "{seq:?}");
        }
        feed_output(&mut t, b"\x1b[41m\x1b[2K");
        assert!(t.grid.output_changed);
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[2K");
        assert!(!t.grid.output_changed);
        feed_output(&mut t, b"\x1b[m\x1b[2K");
        assert!(t.grid.output_changed);
    }

    #[test]
    fn repeated_text_preserves_cursor_style_and_real_damage() {
        let mut t = Terminal::for_test(20, 4);
        for seq in ["status: ready\r", "\x1b[31mred\x1b[m\r", "日本語\r"] {
            feed_output(&mut t, seq.as_bytes());
            t.grid.output_changed = false;
            t.grid.clear_dirty();
            feed_output(&mut t, seq.as_bytes());
            assert!(!t.grid.output_changed && !t.grid.has_dirty_rows(), "{seq:?}");
        }
        feed_output(&mut t, "日本語".as_bytes());
        assert!(t.grid.output_changed);
        feed_output(&mut t, b"\rabc\r");
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[1mabc\r");
        assert!(t.grid.output_changed && t.grid.cell(0, 1).attrs.contains(grid::CellAttrs::BOLD));
        t.grid.output_changed = false;
        feed_output(&mut t, b"abc\r\n");
        assert!(t.grid.output_changed);
    }

    #[test]
    fn failed_kitty_actions_do_not_paint() {
        let mut t = Terminal::for_test(12, 4);
        for command in ["a=p,i=23", "a=a,i=23,s=3", "a=c,i=23,r=1,c=2", "a=T,i=23,I=5,f=24,s=1,v=1;AQID"] {
            t.grid.output_changed = false;
            feed_output(&mut t, format!("\x1b_G{command}\x1b\\").as_bytes());
            assert!(!t.grid.output_changed, "{command}");
            let reply = t.kitty_replies.borrow_mut().pop().unwrap();
            assert!(reply.contains(";E"), "{reply:?}");
        }
    }

    #[test]
    fn split_upload_requires_large_savings_and_contiguous_edits() {
        let mut t = Terminal::for_test(12, 4);
        t.images.insert(TerminalImage::new(23, 1024, 768, vec![0; 1024 * 768 * 4]));
        let first = Some(t.images.get(23).unwrap().scanout_key());
        let a = [0, 0, 64, 40];
        let b = [960, 728, 64, 40];
        t.current_frame_changed(23, Some(a));
        let second = Some(t.images.get(23).unwrap().scanout_key());
        t.current_frame_changed(23, Some(b));
        let image = t.images.get(23).unwrap();
        assert_eq!(image.upload_patches(first, true), Some((a, Some(b))));
        assert_eq!(image.patch_since(first), None);
        assert_eq!(image.upload_patches(second, true), Some((b, None)));
        t.current_frame_changed(23, Some([800, 728, 64, 40]));
        let image = t.images.get(23).unwrap();
        assert_eq!(image.upload_patches(first, true), None);
        assert_eq!(image.upload_patches(second, true), Some(([800, 728, 224, 40], None)));
    }

    #[test]
    fn only_fully_hidden_history_placements_leave_the_video_path_available() {
        let mut t = Terminal::for_test(12, 4);
        t.set_cell_size(8, 16);
        feed_output(&mut t, b"\x1b_Ga=T,i=1,r=2,c=1,q=2,f=24,s=1,v=1;AQID\x1b\\\x1b[S");
        feed_output(&mut t, b"\x1b_Ga=T,i=2,C=1,q=2,f=24,s=1,v=1;BAUG\x1b\\");
        assert!(t.single_visible_placement().is_none()); // one row of image 1 remains
        feed_output(&mut t, b"\x1b[S");
        assert_eq!(t.grid.image_placements.len(), 2);
        assert_eq!(t.single_visible_placement().unwrap().id, 2);
        t.scroll_back(1);
        assert!(t.single_visible_placement().is_none());
        t.scroll_to_bottom();
        feed_output(&mut t, b"\x1b_Ga=p,i=1,U=1,c=1,r=1,q=2;\x1b\\");
        assert!(t.single_visible_placement().is_none());
    }

    #[test]
    fn identical_overlay_put_preserves_order_and_still_replies() {
        let mut t = Terminal::for_test(12, 4);
        t.set_cell_size(8, 16);
        feed_output(&mut t, b"\x1b_Ga=T,q=2,i=23,p=1,C=1,f=24,s=1,v=1;AQID\x1b\\");
        let put = b"\x1b_Ga=p,i=23,p=1,C=1;\x1b\\";
        t.grid.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, put);
        assert!(!t.grid.output_changed && !t.grid.has_dirty_rows());
        assert_eq!(t.replies.take(), b"\x1b_Gi=23,p=1;OK\x1b\\");
        // Replacing an earlier placement can change stacking order.
        feed_output(&mut t, b"\x1b_Ga=p,q=2,i=23,p=2,C=1;\x1b\\");
        t.grid.output_changed = false;
        feed_output(&mut t, put);
        assert!(t.grid.output_changed);
        assert_eq!(t.grid.image_placements.last().unwrap().placement_id, 1);
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[2;2H\x1b_Ga=p,q=2,i=23,p=1,C=1;\x1b\\");
        let moved = t.grid.image_placements.last().unwrap();
        assert_eq!((moved.row, moved.col), (1, 1));
        let unnamed = b"\x1b_Ga=p,q=2,i=23,C=1;\x1b\\";
        feed_output(&mut t, unnamed);
        feed_output(&mut t, unnamed);
        assert_eq!(t.grid.image_placements.len(), 4);
    }

    #[test]
    fn frame_edits_outside_all_source_crops_wait_for_reveal() {
        let mut t = Terminal::for_test(12, 4);
        t.set_cell_size(8, 16);
        feed_output(&mut t, b"\x1b_Ga=T,q=2,i=23,p=1,f=24,s=2,v=2,w=1,h=1;AAAAAAAAAAAAAAAA\x1b\\");
        assert_eq!(t.grid.image_placements[0].source_rect(), (0, 0, 1, 1));
        t.grid.clear_dirty();
        t.grid.output_changed = false;
        t.dirty_image_ids.clear();
        let before = t.images.get(23).unwrap().scanout_key();
        feed_output(&mut t, b"\x1b_Ga=f,q=2,i=23,r=1,x=1,y=0,f=24,s=1,v=1;AQID\x1b\\");
        assert!(!t.grid.output_changed && !t.grid.has_dirty_rows());
        assert!(t.dirty_image_ids.contains(&23));
        let image = t.images.get(23).unwrap();
        assert_eq!(image.patch_since(Some(before)), Some([1, 0, 1, 1]));
        assert_eq!(&image.data[4..8], &[1, 2, 3, 255]);

        feed_output(&mut t, b"\x1b_Ga=p,q=2,i=23,p=2,x=1,w=1,h=1\x1b\\");
        assert!(t.grid.output_changed);
        assert_eq!(t.grid.image_placements.len(), 2);
        t.grid.clear_dirty();
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b_Ga=f,q=2,i=23,r=1,x=1,y=1,f=24,s=1,v=1;BAUG\x1b\\");
        assert!(!t.grid.output_changed && !t.grid.has_dirty_rows());
        feed_output(&mut t, b"\x1b_Ga=f,q=2,i=23,r=1,x=1,y=0,f=24,s=1,v=1;BwgJ\x1b\\");
        assert!(t.grid.output_changed && t.grid.has_dirty_rows());
    }

    #[test]
    fn partial_upload_requires_contiguous_edits() {
        let mut t = Terminal::for_test(12, 4);
        t.cell_width = 8;
        t.cell_height = 16;
        feed_output(&mut t, b"\x1b_Ga=T,q=2,i=23,f=24,s=2,v=2;AAAAAAAAAAAAAAAA\x1b\\");
        let first = t.images.get(23).unwrap().scanout_key();
        let pixels = t.images.get(23).unwrap().data.as_ptr();
        feed_output(&mut t, b"\x1b_Ga=f,q=2,i=23,r=1,x=1,y=1,f=24,s=1,v=1;AQID\x1b\\");
        let image = t.images.get(23).unwrap();
        assert_eq!(image.data.as_ptr(), pixels);
        assert_eq!(image.patch_since(Some(first)), Some([1, 1, 1, 1]));
        assert_eq!(image.patch_since(None), None);
        let second = image.scanout_key();
        feed_output(&mut t, b"\x1b_Ga=f,q=2,i=23,r=1,f=24,s=1,v=1;BAUG\x1b\\");
        let image = t.images.get(23).unwrap();
        assert_eq!(image.patch_since(Some(first)), None);
        assert_eq!(image.patch_since(Some(second)), Some([0, 0, 1, 1]));
        assert_eq!(&image.data[12..], &[1, 2, 3, 255]);
        feed_output(&mut t, b"\x1b_Ga=f,q=2,i=23,r=1,x=1,f=24,s=1,v=1;AQID\x1b\\");
        let image = t.images.get(23).unwrap();
        assert_eq!(image.patch_since(Some(second)), Some([0, 0, 2, 1]));
        assert_eq!(image.patch_since(Some(first)), None);
        t.current_frame_changed(23, None);
        t.current_frame_changed(23, Some([0, 0, 1, 1]));
        assert_eq!(t.images.get(23).unwrap().patch_since(Some(second)), None);
    }

    #[test]
    fn placement_order_is_stable_and_refreshes_after_deletion() {
        let mut t = Terminal::for_test(12, 4);
        t.cell_width = 8;
        t.cell_height = 16;
        for (id, z) in [(1, 2), (2, -1), (3, 2)] {
            feed_output(&mut t, format!("\x1b_Ga=T,q=2,i={id},z={z},f=24,s=1,v=1;AQID\x1b\\").as_bytes());
        }
        let ids = |t: &Terminal| t.placements_by_z().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(&t), [2, 1, 3]);
        feed_output(&mut t, b"\x1b_Ga=d,d=I,i=1,q=2;\x1b\\");
        assert_eq!(ids(&t), [2, 3]);
    }

    #[test]
    fn edited_hidden_frames_cannot_reuse_old_scanout_pixels() {
        let mut t = Terminal::for_test(12, 4);
        t.cell_width = 8;
        t.cell_height = 16;
        feed_output(&mut t, b"\x1b_Ga=T,i=23,q=2,f=24,s=1,v=1;AQID\x1b\\\x1b_Ga=f,i=23,q=2,f=24,s=1,v=1;BAUG\x1b\\");
        let tick = |t: &mut Terminal| {
            let image = t.images.images.get_mut(&23).unwrap();
            image.root_gap = 10;
            image.animation_state = AnimationState::Running;
            assert!(image.advance_animation(image.last_frame_time + std::time::Duration::from_secs(1)));
            image.scanout_key()
        };
        let old = tick(&mut t);
        tick(&mut t);
        assert_eq!(tick(&mut t), old);
        tick(&mut t);
        feed_output(&mut t, b"\x1b_Ga=f,i=23,r=2,q=2,f=24,s=1,v=1;BwgJ\x1b\\");
        let edited = tick(&mut t);
        assert_ne!(edited, old);
        tick(&mut t);
        feed_output(&mut t, b"\x1b_Ga=c,i=23,r=1,c=2,C=1,q=2;\x1b\\");
        assert_ne!(tick(&mut t), edited);
    }

    #[test]
    fn transparent_blends_and_identical_frame_writes_preserve_the_texture() {
        let mut t = Terminal::for_test(12, 4);
        t.set_cell_size(8, 16);
        feed_output(&mut t, b"\x1b_Ga=T,i=23,q=2,f=24,s=1,v=1;AQID\x1b\\");
        let key = t.images.get(23).unwrap().scanout_key();
        t.grid.clear_dirty();
        t.grid.output_changed = false;
        t.dirty_image_ids.clear();
        for command in [
            "a=f,r=1,f=32,z=77;AAAAAA==",
            "a=f,r=1,f=24;AQID",
            "a=f,r=1,f=24,C=1;AQID",
            "a=f,f=32;AAAAAA==",
            "a=c,r=2,c=1",
        ] {
            feed_output(&mut t, format!("\x1b_Gi=23,q=2,s=1,v=1,{command}\x1b\\").as_bytes());
            assert_eq!(t.images.get(23).unwrap().scanout_key(), key, "{command}");
            assert!(!t.grid.output_changed && !t.grid.has_dirty_rows(), "{command}");
            assert!(t.dirty_image_ids.is_empty());
        }
        let image = t.images.get(23).unwrap();
        assert_eq!(image.root_gap, 77);
        assert_eq!(image.total_frames(), 2);
        // Overwriting with zero alpha must still erase the previous pixel.
        feed_output(&mut t, b"\x1b_Ga=c,i=23,q=2,r=2,c=1,C=1;\x1b\\");
        assert!(t.grid.output_changed);
        assert_eq!(t.images.get(23).unwrap().data, [0; 4]);
    }

    #[test]
    fn only_displayed_animation_frames_paint() {
        let mut t = Terminal::for_test(12, 4);
        t.cell_width = 8;
        t.cell_height = 16;
        for (command, paint) in [
            ("a=T,i=23,f=24,s=1,v=1;AQID", true),
            ("a=f,i=23,f=24,s=1,v=1;BAUG", false),
            ("a=c,i=23,r=1,c=2,C=1", false),
            ("a=a,i=23,c=2", true),
            ("a=a,i=23,c=2", false),
            ("a=f,i=23,r=2,f=24,s=1,v=1;BwgJ", true),
            ("a=c,i=23,r=2,c=1,C=1", false),
            ("a=c,i=23,r=1,c=2,C=1", false), // identical pixels
            ("a=f,i=23,r=1,f=24,s=1,v=1;AQID", false),
            ("a=c,i=23,r=1,c=2,C=1", true),
        ] {
            let before = t.images.get(23).map(TerminalImage::scanout_key);
            t.grid.output_changed = false;
            feed_output(&mut t, format!("\x1b_Gq=2,{command}\x1b\\").as_bytes());
            assert_eq!(t.grid.output_changed, paint, "{command}");
            assert_eq!(before != t.images.get(23).map(TerminalImage::scanout_key), paint, "{command}");
        }
        let image = t.images.get(23).unwrap();
        assert_eq!(image.data, [1, 2, 3, 255]);
        assert_eq!(image.current_frame, 1);
    }

    #[test]
    fn idle_blink_deadlines_follow_visible_content_and_focus() {
        let mut t = Terminal::for_test(8, 2);
        let text = std::time::Instant::now();
        let cursor = text + std::time::Duration::from_millis(200);
        t.grid.cursor.blink = true;
        assert!(!t.mark_visible_blinking_rows());
        assert_eq!(t.blink_deadline(None, text), None);
        assert_eq!(t.blink_deadline(Some(cursor), text), Some(cursor));
        feed_output(&mut t, b"\x1b[?25l");
        assert!(!t.mark_visible_blinking_rows());
        assert_eq!(t.blink_deadline(Some(cursor), text), None);
        feed_output(&mut t, b"\x1b[5mX\x1b[m");
        assert_eq!(t.blink_deadline(None, text), Some(text));
        assert!(t.mark_visible_blinking_rows());
        assert_eq!(t.blink_deadline(Some(cursor), text), Some(text));
    }

    #[test]
    fn a_partly_visible_row_below_the_view_blinks() {
        let mut t = Terminal::for_test(8, 3);
        feed_output(&mut t, b"1\r\n2\r\n3\r\n\x1b[5m4\x1b[m\r\n5\r\n6");
        for (offset, blinks) in [(3, true), (2, true)] {
            t.move_view(offset);
            t.grid.clear_dirty();
            assert_eq!(t.mark_visible_blinking_rows(), blinks);
            assert!(t.grid.is_row_dirty(2) && !t.grid.is_row_dirty(0) && !t.grid.only_view_moved());
        }
    }

    #[test]
    fn only_moves_over_unchanged_history_can_reuse_pixels() {
        let mut t = Terminal::for_test(8, 3);
        feed_output(&mut t, b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        let moved = |t: &mut Terminal, output: &[u8]| {
            t.grid.clear_dirty();
            t.move_view(2);
            feed_output(t, output);
            t.move_view(3);
            t.grid.only_view_moved()
        };
        assert!(moved(&mut t, b""));
        // Changed cells, a scrolled region and new lines all need a redraw.
        assert!(!moved(&mut t, b"x"));
        assert!(!moved(&mut t, b"\x1b[1;2r\x1b[2;1H\n"));
        assert!(!moved(&mut t, b"\x1b[r\x1b[3;1H\n"));
        assert!(!moved(&mut t, b"\x1b[?5h"));
        t.grid.clear_dirty();
        t.grid.mark_all_dirty();
        t.move_view(1);
        assert!(!t.grid.only_view_moved());
        t.grid.clear_dirty();
        assert!(!t.grid.has_dirty_rows() && !t.grid.only_view_moved());
    }

    #[test]
    fn idle_blink_scan_tracks_content_and_viewport() {
        let mut t = Terminal::for_test(8, 2);
        assert!(!t.mark_visible_blinking_rows());
        assert_eq!(t.grid.no_blink_at, Some(0));
        feed_output(&mut t, b"\x1b[5mX\x1b[m");
        t.grid.clear_dirty();
        assert!(t.mark_visible_blinking_rows());
        assert!(t.grid.is_row_dirty(0));
        feed_output(&mut t, b"\r\nA\r\nB");
        assert!(!t.mark_visible_blinking_rows());
        assert!(!t.mark_visible_blinking_rows());
        t.scroll_back(1);
        assert!(t.mark_visible_blinking_rows());
        t.scroll_to_bottom();
        assert!(!t.mark_visible_blinking_rows());
        feed_output(&mut t, b"\x1b[5mY");
        assert!(t.mark_visible_blinking_rows());
    }

    #[test]
    fn deferred_ui_redraw_survives_an_empty_sync() {
        let mut t = Terminal::for_test(8, 4);
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[?2026h");
        t.grid.defer_sync_redraw();
        feed_output(&mut t, b"\x1b[?2026l");
        assert!(t.grid.output_changed && t.grid.frame_complete);
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[?2026h\x1b[?2026l");
        assert!(!t.grid.output_changed && !t.grid.frame_complete);
    }

    #[test]
    fn legacy_sync_commits_at_st_and_obeys_cancellation() {
        let mut t = Terminal::for_test(8, 4);
        t.grid.output_changed = false;
        for invalid in [b"\x1bP=1s\x18".as_slice(), b"\x1bP=1s\x1b\x1a",
                        b"\x1bP=1sx\x1b\\", b"\x1bP=1s\x1b[0m"] {
            feed_output(&mut t, invalid);
            assert!(!t.is_synchronized_update());
        }
        for &byte in b"\x1bP=1s\x1b" {
            feed_output(&mut t, &[byte]);
            assert!(!t.is_synchronized_update());
        }
        feed_output(&mut t, b"\\");
        assert!(t.is_synchronized_update());
        assert!(t.grid.sync_deadline.is_some());
        feed_output(&mut t, b"\x1bP=2s\x9c");
        assert!(!t.is_synchronized_update() && !t.grid.frame_complete && !t.grid.output_changed);
        feed_output(&mut t, b"\x1b[?2026hX");
        t.grid.output_changed = false;
        for &byte in b"\x1bP=2s\x1b\\" { feed_output(&mut t, &[byte]); }
        assert!(t.grid.frame_complete && t.grid.output_changed);
        assert!(!t.is_synchronized_update());
    }

    #[test]
    fn unfinished_sync_keeps_the_cursor_of_the_displayed_frame() {
        let mut t = Terminal::for_test(20, 8);
        feed_output(&mut t, b"\x1b[6;5H\x1b[?2026h\x1b[2;9Habc\x1b[?25l");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 11));
        assert_eq!(t.grid.shown_cursor(), (5, 4, true));
        feed_output(&mut t, b"\x1b[?2026h\x1b[3;3H");
        assert_eq!(t.grid.shown_cursor(), (5, 4, true));
        feed_output(&mut t, b"\x1b[4;4H\x1b[?25h\x1b[?2026l");
        assert_eq!(t.grid.shown_cursor(), (3, 3, true));
        feed_output(&mut t, b"\x1b[?2026h\x1b[1;1H");
        t.grid.sync_deadline = Some(std::time::Instant::now());
        t.grid.expire_synchronized_update();
        assert_eq!(t.grid.shown_cursor(), (0, 0, true));
    }

    #[test]
    fn empty_sync_skips_frames_but_keeps_prior_writes() {
        let mut t = Terminal::for_test(8, 4);
        for bytes in [b"\x1b[?2026h".as_slice(), b"\x1b[31m", b"\x1b[?2026l"] {
            t.grid.output_changed = false;
            feed_output(&mut t, bytes);
            assert!(!t.grid.output_changed && !t.grid.frame_complete);
        }
        for (content, expected) in [("", false), ("X", true)] {
            t.grid.output_changed = false;
            feed_output(&mut t, format!("\x1b[?2026h{content}").as_bytes());
            t.grid.output_changed = false;
            t.grid.sync_deadline = Some(std::time::Instant::now());
            assert_eq!(t.grid.expire_synchronized_update(), expected);
            assert!(!t.is_synchronized_update());
            assert_eq!(t.grid.frame_complete, expected);
        }
    }

    #[test]
    fn unplaced_kitty_transfers_and_missing_deletes_skip_frames() {
        let mut t = Terminal::for_test(8, 4);
        t.cell_width = 8;
        t.cell_height = 16;
        let send = "\x1b_Ga=t,i=731,q=2,f=24,s=1,v=1;AQID\x1b\\";
        let show = "\x1b_Ga=p,i=731,q=2;\x1b\\";
        let delete = "\x1b_Ga=d,d=I,i=731,q=2;\x1b\\";
        for (seq, changed) in [
            (send, false), (send, false), (show, true),
            ("\x1b_Ga=d,d=I,i=732,q=2;\x1b\\", false),
            (send, true), (show, true), (delete, true), (delete, false),
            (send, false), (delete, false),
        ] {
            t.grid.output_changed = false;
            feed_output(&mut t, seq.as_bytes());
            if seq == show { assert!(t.grid.references_image(731)); }
            assert_eq!(t.grid.output_changed, changed, "{seq:?}");
        }
        assert!(t.images.get(731).is_none());
        assert!(t.grid.image_placements.is_empty());
    }

    #[test]
    fn read_only_pty_output_does_not_request_a_frame() {
        let mut term = Terminal::for_test(8, 4);
        term.grid.output_changed = false;
        // The main loop handles the tab bar and visual bell independently.
        feed_output(&mut term, b"\x1b]2;title\x07\x07");
        assert_eq!(term.grid.window_title.as_deref(), Some("title"));
        assert!(term.grid.bell_triggered && !term.grid.output_changed);
        // Split the query throughout the escape introducer and parameters.
        for byte in b"\0\x1b[5n\x1b[6n\x1b[c" {
            feed_output(&mut term, std::slice::from_ref(byte));
            assert!(!term.grid.output_changed);
        }
        for bytes in [b"A".as_slice(), b"\x1b[2;2H", b"\x1b[?25l"] {
            term.grid.output_changed = false;
            feed_output(&mut term, bytes);
            assert!(term.grid.output_changed, "{bytes:?}");
        }
    }

    #[test]
    fn queries_and_deferred_attributes_leave_the_display_unchanged() {
        let mut term = Terminal::for_test(8, 4);
        term.grid.output_changed = false;
        for bytes in [
            b"\x1b[?996n".as_slice(), b"\x1b[?2031;2048h", b"\x1b[?2031;2048l",
            b"\x1b[1\"q", b"\x1b[0\"q", b"\x1bP$q\"q\x1b\\",
            b"\x1b[18t", b"\x1b[16t", b"\x1b[?u", b"\x1b[?25$p", b"\x1b[4$p",
            b"\x1b[>q", b"\x1b[=c", b"\x1b[?1;1S", b"\x1b[s", b"\x1b7",
            b"\x1bP$qm\x1b\\", b"\x1bP+q544e\x1b\\", b"\x1b_Ga=q,i=9,f=24,s=1,v=1;AQID\x1b\\",
            b"\x1b]10;?;?;?\x07", b"\x1b]4;1;?;2;?\x1b\\", b"\x1b[1;31m",
        ] {
            for byte in bytes {
                feed_output(&mut term, std::slice::from_ref(byte));
                assert!(!term.grid.output_changed, "{bytes:?}");
            }
        }
        feed_output(&mut term, b"X\x1b[0m\x1b[18t");
        assert!(term.grid.output_changed);
        assert_eq!(term.grid.cell(0, 0).ch(), 'X');
        assert!(term.grid.cell(0, 0).attrs.contains(grid::CellAttrs::BOLD));
    }

    #[test]
    fn hidden_cursor_motion_only_paints_when_it_scrolls() {
        let mut t = Terminal::for_test(12, 4);
        feed_output(&mut t, b"\x1b[?25l");
        for (seq, row, col) in [
            ("\x1b[2;3H", 1, 2), ("\r", 1, 0), ("\n", 2, 0),
            ("\x1bM", 1, 0), ("\x1bD", 2, 0), ("\x1bE", 3, 0),
            ("\x1b[?2026h\x1b[H\t\x1bD\x1b[?2026l", 1, 8),
        ] {
            t.grid.output_changed = false;
            for byte in seq.as_bytes() {
                feed_output(&mut t, std::slice::from_ref(byte));
                assert!(!t.grid.output_changed && !t.grid.frame_complete, "{seq:?}");
            }
            assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (row, col));
        }
        for seq in ["\x1b[4H\n", "\x1b[H\x1bM", "\x1b[?25h", "\n", "\x1bM"] {
            t.grid.output_changed = false;
            feed_output(&mut t, seq.as_bytes());
            assert!(t.grid.output_changed, "{seq:?}");
        }
    }

    #[test]
    fn invisible_controls_take_effect_without_requesting_a_frame() {
        let mut term = Terminal::for_test(8, 4);
        term.grid.output_changed = false;
        for seq in [
            "\r\x08\x1b[A\x1b[D\x1b[1G\x1b[1d\x1b[r",
            "\x1b[?25h\x1b[?5l\x1b[?1049l\x1b[?2026l",
            "\x1b[?1000;1006;2004h\x1b[?1h\x1b[4h\x1b[>1u",
            "\x1bH\x1b[3g\x1b(0\x1b]8;;https://example.org\x07",
            "\x1b]133;A\x07\x1b]9;4;0\x07\x1b]99;i=test:p=?;\x07",
            "\x1b]104\x07\x1b]110\x07\x1b]111\x07",
        ] {
            feed_output(&mut term, seq.as_bytes());
            assert!(!term.grid.output_changed, "{seq:?}");
        }
        assert!(term.grid.modes.bracketed_paste);
        assert!(term.grid.modes.mouse_sgr);
        assert!(term.grid.modes.application_cursor_keys);
        assert!(term.grid.modes.insert_mode);
        assert_eq!(term.grid.keyboard.kitty_flags, 1);
        assert!(term.grid.shell.pending_prompt.is_some());
        feed_output(&mut term, b"q");
        assert!(term.grid.output_changed);
        assert_eq!(term.grid.cell(0, 0).ch(), '─');
    }

    #[test]
    fn only_changes_to_visible_state_request_new_frames() {
        let mut term = Terminal::for_test(8, 4);
        for seq in [
            "\x1b[?25;1000l", "\x1b[?25h", "\x1b[4 q", "\x1b[?5h",
            "\x1b[2G", "\x1b[3d",
            "\x1b]9;4;1;42\x07", "\x1b]9;4;0\x07",
            "\x1b]4;3;#123456\x07", "\x1b]104;3\x07",
            "\x1b[?1049h", "\x1b[?1049l",
        ] {
            for changed in [true, false] {
                term.grid.output_changed = false;
                feed_output(&mut term, seq.as_bytes());
                assert_eq!(term.grid.output_changed, changed, "{seq:?}");
            }
        }
        feed_output(&mut term, b"\x1b[?2026hX");
        term.grid.output_changed = false;
        feed_output(&mut term, b"\x1b[?2026l");
        assert!(term.grid.output_changed && term.grid.frame_complete);
    }

    #[test]
    fn color_queries_mixed_with_changes_still_request_a_frame() {
        let mut term = Terminal::for_test(8, 4);
        for bytes in [b"\x1b]10;?;#abcdef;?\x07".as_slice(), b"\x1b]4;1;#112233;2;?\x1b\\"] {
            term.grid.output_changed = false;
            feed_output(&mut term, bytes);
            assert!(term.grid.output_changed);
        }
        assert_eq!(term.grid.colors.bg, Some((0xab, 0xcd, 0xef)));
        assert_eq!(term.grid.get_palette_color(1), (0x11, 0x22, 0x33));
    }

    #[test]
    fn read_ahead_respects_parser_budget_and_sync_boundary() {
        let mut term = Terminal::for_test(80, 4);
        let prefix = b"\x1b[?2026h";
        let mut data = prefix.to_vec();
        data.resize(4095, 0);
        data.extend_from_slice("日\x1b[?2026l本".as_bytes());
        term.read_buf[..data.len()].copy_from_slice(&data);
        term.pending_output = 0..data.len();
        assert_eq!(term.process_pty_output(4096).unwrap(), 4096);
        assert!(term.is_synchronized_update());
        assert_eq!(term.grid.cursor_col, 0);
        assert_eq!(term.process_pty_output(4096).unwrap(), data.len() - 4096 - 3);
        assert!(term.grid.frame_complete);
        assert_eq!(term.grid.cell(0, 0).ch(), '日');
        assert_eq!(term.grid.cursor_col, 2);
        assert_eq!(term.process_pty_output(0).unwrap(), 0);
        assert!(term.grid.frame_complete);
        assert_eq!(term.process_pty_output(4096).unwrap(), 3);
        assert_eq!(term.grid.cell(0, 2).ch(), '本');
        assert!(!term.has_buffered_output());
    }

    #[test]
    fn queued_presentation_keeps_a_synchronized_frame_intact() {
        use crate::pane::{tab::TabManager, PaneRect};
        let mut term = Terminal::for_test(8, 4);
        let frames = b"\x1b[?2026hA\x1b[?2026l\x1b[?2026hB\x1b[?2026l";
        term.read_buf[..frames.len()].copy_from_slice(frames);
        term.pending_output = 0..frames.len();
        let mut tabs = TabManager::new(term, PaneRect::new(0., 0., 80., 80.));
        for _ in 0..2 {
            assert!(tabs.process_all_pty(true, 12).1);
            assert_eq!(tabs.active_terminal().grid.cursor_col, 1);
            assert!(tabs.active_terminal().has_buffered_output());
        }
        tabs.active_terminal_mut().grid.frame_complete = false;
        assert!(tabs.process_all_pty(true, 12).1);
        assert_eq!(tabs.active_terminal().grid.cursor_col, 2);
        assert!(!tabs.active_terminal().has_buffered_output());
    }

    #[test]
    fn clearing_placements_releases_recycled_pixels() {
        let mut term = Terminal::for_test(10, 4);
        term.images.video_spare = vec![0xaa; 1024];
        term.images.sync_placements(Default::default());
        assert_eq!(term.images.video_spare.capacity(), 0);
    }

    #[test]
    fn kitty_whole_continuations_match_split_chunks() {
        let mut stream = b"\x1b_Ga=T,s=1026,v=1,f=24,C=1,q=2,m=1;/w==\x1b\\".to_vec();
        stream.extend_from_slice(b"\x1b_Gm=1;");
        stream.extend_from_slice(&b"AQID".repeat(1024));
        stream.extend_from_slice(b"\x1b\\\x1b_Gm=0;AQIDBAU=\x1b\\Z");
        let decode = |size| {
            let mut term = Terminal::for_test(120, 4);
            term.set_cell_size(10, 20);
            for chunk in stream.chunks(size) {
                feed_output(&mut term, chunk);
            }
            assert_eq!(term.grid.cell(0, 0).ch(), 'Z');
            assert!(term.kitty_decoder.is_none());
            term.images.images.into_values().next().unwrap().data
        };
        let pixels = decode(stream.len());
        assert_eq!(&pixels[..4], &[255, 1, 2, 255]);
        assert_eq!(&pixels[pixels.len() - 4..], &[3, 4, 5, 255]);
        for size in [1, 4095, 4105] {
            assert_eq!(pixels, decode(size));
        }
    }

    #[test]
    #[ignore = "local direct RGBA transfer benchmark"]
    fn bench_direct_rgba() {
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            let mut t = Terminal::for_test(100, 37);
            t.set_cell_size(10, 20);
            let first = format!("\x1b_Ga=T,s={w},v={h},f=32,C=1,q=2,m=1;\x1b\\");
            let chunk = format!("\x1b_Gm=1;{}\x1b\\", "/".repeat(4096));
            let mut times = Vec::new();
            let len = w * h * 4;
            assert_eq!(len % 3072, 0);
            for n in 0..23 {
                let start = std::time::Instant::now();
                feed_output(&mut t, first.as_bytes());
                for _ in 0..len / 3072 { feed_output(&mut t, chunk.as_bytes()); }
                feed_output(&mut t, b"\x1b_Gm=0;\x1b\\");
                if n >= 3 { times.push(start.elapsed()); }
                assert_eq!(t.images.images.len(), 1);
                let image = t.images.images.values().next().unwrap();
                assert_eq!(image.data.len(), len);
                assert_eq!(image.data[len-1], 255);
            }
            times.sort_unstable();
            let cap = t.images.images.values().next().unwrap().data.capacity();
            eprintln!("rgba {w} {} {cap} {}", times[9].as_micros(), t.images.video_spare.capacity());
        }
    }

    #[test]
    fn truncated_rgb_replacement_does_not_expose_the_old_tail() {
        let mut term = Terminal::for_test(10, 4);
        term.set_cell_size(10, 20);
        let first = b"\x1b_Ga=T,s=2,v=1,f=24,C=1,q=2,m=1;/wAA\x1b\\";
        let last = b"\x1b_Gm=0;AAD/\x1b\\";
        for _ in 0..2 {
            feed_output(&mut term, first);
            feed_output(&mut term, last);
        }
        assert_eq!(term.images.video_spare.len(), 8);
        let storage = term.images.video_spare.as_ptr();
        feed_output(&mut term, first);
        feed_output(&mut term, b"\x1b_Gm=0;\x1b\\");
        assert_eq!(term.images.images.len(), 1);
        let image = term.images.images.values().next().unwrap();
        assert_eq!(image.data.as_ptr(), storage);
        assert!(!term.grid.frame_complete);
        assert_eq!(image.data, [255, 0, 0, 255, 0, 0, 0, 0]);
        feed_output(&mut term, b"\x1b_Ga=d,d=A;\x1b\\");
        assert!(term.images.images.is_empty());
        assert_eq!(term.images.video_spare.capacity(), 0);
    }

    #[test]
    fn redraw_only_after_final_kitty_chunk() {
        let mut term = Terminal::for_test(10, 4);
        term.set_cell_size(10, 20);
        feed_output(&mut term, b"\x1b[?25l\x1b[3;1H");
        term.grid.output_changed = false;
        // mpv repeats an absolute cursor position before each frame.
        feed_output(&mut term, b"\x1b[3;0f");
        feed_output(&mut term, b"\x1b_Ga=T,i=42,s=2,v=1,f=24,m=1,q=2;/wAA\x1b");
        feed_output(&mut term, b"\\");
        assert!(!term.grid.output_changed);
        assert!(term.grid.image_placements.is_empty());
        feed_output(&mut term, b"\x1b_Gm=0;AAD/\x9c");
        assert!(term.grid.output_changed);
        assert_eq!(term.grid.image_placements.len(), 1);
        feed_output(&mut term, b"text\x1b_Gm=1;AAAA\x1b\\");
        assert!(term.grid.output_changed);
    }

    #[test]
    fn apc_bulk_copy_stops_at_cancel_and_substitute() {
        for cancel in [0x18, 0x1a] {
            let mut term = Terminal::for_test(10, 4);
            let mut data = b"\x1b_Ga=T,f=24,s=1,v=1;/wAA".to_vec();
            data.extend([cancel, b'Z']);
            feed_output(&mut term, &data);
            assert!(term.grid.image_placements.is_empty());
            assert_eq!(term.grid.cell(0, 0).ch(), 'Z');
        }
    }

    #[test]
    fn implicit_transmit_waits_for_the_placement() {
        // textual-image omits a=, then places the image using Unicode cells.
        let mut t = Terminal::for_test(8, 4);
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b_Gi=31,s=1,v=1,f=24,q=2;/wAA\x1b\\");
        assert!(!t.grid.output_changed);
        assert!(t.images.contains(31));
        assert!(t.grid.image_placements.is_empty());
        feed_output(&mut t, b"\x1b_Ga=p,i=31,U=1,c=1,r=1,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
        assert!(t.grid.output_changed);
        assert!(t.grid.image_placements[0].is_virtual);
        assert_eq!((t.grid.cursor_col, t.grid.cursor_row), (0, 0));
    }

    #[test]
    fn virtual_placements_infer_missing_cell_dimensions() {
        let mut term = Terminal::for_test(20, 10);
        term.set_cell_size(10, 20);
        // Yazi transmits a virtual image without c or r, then prints tiles.
        let rgb = "AAAA".repeat(31 * 21);
        let command = format!("\x1b_Ga=T,U=1,i=42,f=24,s=31,v=21,q=2;{rgb}\x1b\\");
        feed_output(&mut term, command.as_bytes());
        let size = |term: &Terminal| {
            let p = &term.grid.image_placements[0];
            (p.width_cells, p.height_cells)
        };
        assert_eq!(size(&term), (4, 2));
        term.set_cell_size(8, 10);
        assert_eq!(size(&term), (4, 3));
        feed_output(&mut term, b"\x1b_Ga=p,U=1,i=42,c=8,q=2;\x1b\\");
        assert_eq!(size(&term), (8, 5));
        feed_output(&mut term, b"\x1b_Ga=p,U=1,i=42,r=2,q=2;\x1b\\");
        assert_eq!(size(&term), (4, 2));
        assert_eq!((term.grid.cursor_col, term.grid.cursor_row), (0, 0));
    }

    #[test]
    fn virtual_placements_survive_screen_updates_until_deleted_by_id() {
        for commands in [
            "\x1b_Ga=T,U=1,i=42,p=7,c=4,r=2,f=24,s=1,v=1,q=2;/wAA\x1b\\",
            "\x1b_Ga=t,i=42,f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b_Ga=p,U=1,i=42,p=7,c=4,r=2,q=2;\x1b\\",
        ] {
            let mut term = Terminal::for_test(8, 4);
            term.cell_width = 8;
            term.cell_height = 16;
            term.clear_dirty();
            feed_output(&mut term, commands.as_bytes());
            assert_eq!((term.grid.cursor_col, term.grid.cursor_row), (0, 0));
            assert!(term.grid.is_all_dirty());
            let placement = &term.grid.image_placements[0];
            assert!(placement.is_virtual);
            assert_eq!((placement.placement_id, placement.width_cells, placement.height_cells), (7, 4, 2));

            feed_output(&mut term, b"\x1b_Ga=p,i=42,p=9,C=1,q=2;\x1b\\");
            assert!(term.grid.image_placements.iter().any(|p| !p.is_virtual && p.placement_id == 9));
            feed_output(&mut term, b"\x1b_Ga=d,d=I,i=42,p=9,q=2;\x1b\\");
            assert_eq!(term.grid.image_placements.len(), 1);
            assert!(term.grid.image_placements[0].is_virtual && term.images.contains(42));

            feed_output(&mut term, "X\x1b[2J\x1b[2S\x1b[1T".as_bytes());
            feed_output(&mut term, b"\x1b_Ga=d,d=A,q=2;\x1b\\");
            assert_eq!(term.grid.image_placements.len(), 1);
            assert!(term.images.contains(42));

            feed_output(&mut term, b"\x1b_Ga=d,d=I,i=42,p=7,q=2;\x1b\\");
            assert!(term.grid.image_placements.is_empty());
            assert!(!term.images.contains(42));
        }
    }

    #[test]
    fn clipped_history_fetches_one_more_row_across_the_live_boundary() {
        let mut term = Terminal::test_with_scrollback(8, 3, 6);
        feed_output(&mut term, "A\r\nB\r\nC\r\n日\r\nE\r\nF\r\nG".as_bytes());
        for (offset, expected) in [(4, '日'), (3, 'E'), (2, 'F'), (1, 'G')] {
            term.scroll_offset = offset;
            assert_eq!(term.display_cell(term.grid.rows(), 0).ch(), expected);
        }
    }

    #[test]
    fn history_view_follows_its_text_when_full_and_releases_evicted_selections() {
        let mut term = Terminal::test_with_scrollback(8, 3, 4);
        feed_output(&mut term, b"A\r\nB\r\nC\r\nD\r\nE\r\nF\r\nG");
        term.scroll_back(2);
        let anchor = term.display_cell(0, 0).ch();
        term.selection = Some(Selection { anchor_row: 0, anchor_col: 0, end_row: 0, end_col: 0, block: false });
        for _ in 0..2 {
            feed_output(&mut term, b"\r\nZ");
            assert_eq!(term.display_cell(0, 0).ch(), anchor);
            assert!(term.selection.is_some());
        }
        feed_output(&mut term, b"\r\nY");
        assert_ne!(term.display_cell(0, 0).ch(), anchor);
        assert!(term.selection.is_none());
        feed_output(&mut term, b"\x1b[?1049h");
        assert_eq!(term.scroll_offset, 0);
    }

    #[test]
    fn consecutive_synchronized_frames_can_be_presented_separately() {
        let mut term = Terminal::for_test(16, 3);
        for intro in [b"".as_slice(), b"\x1b]2;demo\x07"] {
            term.grid.reset();
            let bytes = [intro, b"\x1b[?2026hA\x1b[?2026l\x1b[?2026hB\x1b[?2026l"].concat();
            term.read_buf[..bytes.len()].copy_from_slice(&bytes);
            term.pending_output = 0..bytes.len();
            term.process_pty_output(bytes.len()).unwrap();
            assert!(term.grid.frame_complete && term.has_buffered_output());
            assert_eq!(term.grid.cell(0, 0).ch(), 'A');
            assert_eq!(term.grid.cell(0, 1).ch(), ' ');
            term.process_pty_output(bytes.len()).unwrap();
            assert_eq!(term.grid.cell(0, 1).ch(), 'B');
            assert!(!term.has_buffered_output());
        }
    }

    #[test]
    fn osc_bulk_preserves_controls_limits_and_split_headers() {
        let mut term = Terminal::for_test(12, 3);
        fn feed(term: &mut Terminal, data: &[u8]) {
            for chunk in data.chunks(4093) {
                term.read_buf[..chunk.len()].copy_from_slice(chunk);
                term.process_output_range(0..chunk.len());
            }
        }
        for prefix in [b"\x1b]5".as_slice(), b"2", b";c;"] { feed(&mut term, prefix); }
        feed(&mut term, &b"QUJD".repeat(18000));
        feed(&mut term, b"\x1b");
        feed(&mut term, b"\\");
        assert_eq!(term.clipboard.read().unwrap(), "ABC".repeat(18000));
        assert!(term.apc_buffer.capacity() <= 65536);
        for cancel in [0x18, 0x1a] {
            feed(&mut term, b"\x1b]52;c;QUJDQUJDQUJDQUJDQUJDQUJD");
            feed(&mut term, &[cancel, 7]);
            assert_eq!(term.clipboard.read().unwrap().len(), 54000);
        }
        feed(&mut term, b"\x1b]2;");
        feed(&mut term, &vec![b'x'; 65535]);
        assert!(matches!(term.apc_state, ApcState::DiscardOsc));
        feed(&mut term, b"\x07\x1b]52;c;Q\0U J\rD;ignored\x07");
        assert_eq!(term.clipboard.read().unwrap(), "ABC");
    }

    #[test]
    fn osc_clipboard_survives_multiple_reads() {
        let mut term = Terminal::for_test(12, 3);
        let data = format!("\x1b]52;c;{}\x1b\\", "QUJD".repeat(1500));
        for chunk in data.as_bytes().chunks(317) {
            term.read_buf[..chunk.len()].copy_from_slice(chunk);
            term.process_output_range(0..chunk.len());
        }
        assert_eq!(term.clipboard.read().unwrap(), "ABC".repeat(1500));
    }

    #[test]
    fn pane_color_changes_invalidate_cached_rows_only_when_needed() {
        let mut term = Terminal::for_test(12, 3);
        let fg = (0.8, 0.8, 0.8);
        let bg = (0.0, 0.0, 1.0);
        term.grid.default_colors = grid::DefaultColors::new(fg, bg, (1.0, 0.0, 1.0));
        term.clear_dirty();
        term.process_output(b"\x1b]11;#ff0000\x07");
        assert!(term.grid.is_all_dirty());
        assert_eq!(term.grid.display_colors(), (fg, (1.0, 0.0, 0.0)));
        term.clear_dirty();
        term.process_output(b"\x1b]11;#ff0000\x07");
        assert!(!term.grid.has_dirty_rows());
        term.process_output(b"\x1b]10;#00ff00\x07");
        assert!(term.grid.is_all_dirty());
        term.process_output(b"\x1b[?5h");
        assert_eq!(
            term.grid.display_colors(),
            ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0))
        );
        term.process_output(b"\x1bc\x1b]11;?\x07");
        assert_eq!(term.pty_response, b"\x1b]11;rgb:0000/0000/ffff\x07");
        assert_eq!(term.grid.display_colors(), (fg, bg));

    }

    #[test]
    fn vte_tab_controls_are_passive_and_restore_standard_stops() {
        let mut t = Terminal::for_test(24, 3);
        t.grid.output_changed = false;
        feed_output(&mut t, b"\x1b[5W");
        assert!(!t.grid.output_changed);
        feed_output(&mut t, b"\t");
        assert_eq!(t.grid.cursor_col, 23);
        feed_output(&mut t, b"\r\x1b[4G\x1b[W\r\t");
        assert_eq!(t.grid.cursor_col, 3);
        feed_output(&mut t, b"\x1b[2W\r\t");
        assert_eq!(t.grid.cursor_col, 23);
        feed_output(&mut t, b"\r\x1b[?4W\t");
        assert_eq!(t.grid.cursor_col, 23);
        t.grid.output_changed = false;
        for b in b"\x1b[?5W" { feed_output(&mut t, &[*b]); }
        assert!(!t.grid.output_changed);
        feed_output(&mut t, b"\r\x1b[2I");
        assert_eq!(t.grid.cursor_col, 16);
        feed_output(&mut t, b"\x1b[65535Z");
        assert_eq!(t.grid.cursor_col, 0);
        feed_output(&mut t, b"\x1b[65535I");
        assert_eq!(t.grid.cursor_col, 23);
    }

    #[test]
    fn rep_after_reset_has_no_character_to_repeat() {
        let mut t = Terminal::for_test(12, 3);
        for init in [b"".as_slice(), b"A\x1bc"] {
            feed_output(&mut t, init);
            t.grid.output_changed = false;
            feed_output(&mut t, b"\x1b[3b");
            assert_eq!(t.grid.cursor_col, 0);
            assert!(!t.grid.output_changed);
            feed_output(&mut t, b" \x1b[3b");
            assert_eq!(t.grid.cursor_col, 4);
            feed_output(&mut t, b"A\x1b[2b");
            assert_eq!(t.grid.cell(0, 6).ch(), 'A');
        }
    }

    #[test]
    fn iterm_marks_navigate_without_starting_a_shell_command() {
        let mut t = Terminal::test_with_scrollback(8, 3, 12);
        t.grid.output_changed = false;
        for byte in b"\x1b]1337;SetMark\x1b\\" { feed_output(&mut t, &[*byte]); }
        assert!(!t.grid.output_changed);
        assert!(t.grid.shell.pending_prompt.is_none());
        feed_output(&mut t, b"first\r\nsecond\r\n\x1b]1337;SetMark=saveCursorLine\x07third\r\nx\r\ny\r\nz");
        assert_eq!(t.grid.prompt_offset(0, true), 1);
        assert_eq!(t.grid.prompt_offset(1, true), 3);
        assert_eq!(t.grid.prompt_offset(3, false), 1);
        assert!(t.grid.command_at_prompt(1).is_none());
        t.grid.resize(4, 3);
        assert_eq!(t.grid.prompt_offset(0, true), 2);
        t.grid.erase_in_display(3);
        assert_eq!(t.grid.prompt_offset(0, true), 0);
    }

    #[test]
    fn iterm_bookmark_tracks_wrapped_rows_but_not_alternate_screens() {
        let mut t = Terminal::test_with_scrollback(4, 3, 20);
        feed_output(&mut t, b"abcde\x1b]1337;SetMark\x07fg\r\nx\r\ny\r\nz");
        assert_eq!(t.grid.prompt_offset(0, true), 1);
        t.grid.resize(2, 3);
        assert_eq!(t.grid.prompt_offset(0, true), 2);
        feed_output(&mut t, b"\x1b[?1049h\x1b]1337;SetMark\x07\x1b[?1049l");
        feed_output(&mut t, b"\x1b]1337;SetMark=invalid\x07\r\na\r\nb\r\nc");
        assert_eq!(t.grid.prompt_offset(0, true), 5);
    }

    #[test]
    fn prompt_marks_follow_reflow_eviction_and_clear() {
        let mut term = Terminal::test_with_scrollback(12, 3, 6);
        feed_output(&mut term, b"\x1b]133;A\x07first\r\nline\r\n\x1b]133;A\x07second\r\nx\r\ny\r\nz");
        let grid = &mut term.grid;
        assert_eq!(grid.prompt_offset(0, true), 1);
        assert_eq!(grid.prompt_offset(1, true), 3);
        assert_eq!(grid.prompt_offset(3, false), 1);
        assert_eq!(grid.prompt_offset(1, false), 0);
        grid.resize(4, 3);
        assert_eq!(grid.prompt_offset(0, true), 2);
        assert_eq!(grid.prompt_offset(2, true), 5);
        grid.scroll_up(12);
        grid.scroll_up(12);
        assert_eq!(grid.prompt_offset(0, true), 0);
        grid.mark_prompt();
        grid.scroll_up(3);
        grid.erase_in_display(3);
        assert_eq!(grid.prompt_offset(0, true), 0);
        grid.mark_prompt();
        grid.erase_in_display(2);
        grid.scroll_up(3);
        assert_eq!(grid.prompt_offset(0, true), 0);
    }

    #[test]
    fn tall_history_roundtrips_styled_mixed_text() {
        let mut term = Terminal::test_with_scrollback(90, 160, 600);
        for i in 0..900 {
            let line = format!("\x1b[1;34mrow{i:04}\x1b[0m 日本a語b✅c\r\n");
            for chunk in line.as_bytes().chunks(i % 31 + 1) { feed_output(&mut term, chunk); }
        }
        term.scroll_back(600);
        assert_eq!(term.grid.scrollback_len(), 600);
        let cell = term.display_cell(0, 0);
        assert_eq!(cell.fg, grid::Color::Indexed(4));
        assert!(cell.attrs.contains(grid::CellAttrs::BOLD));
        term.selection = Some(Selection { anchor_row: 0, anchor_col: 0, end_row: 0, end_col: 89, block: false });
        assert_eq!(term.get_selection_text().trim_end(), "row0141 日本a語b✅c");
        term.start_search();
        term.search.as_mut().unwrap().query = "本a語".to_string();
        term.execute_search();
        assert_eq!(term.search.as_ref().unwrap().matches.len(), 759);
        term.end_search();
        term.resize(64, 150);
        term.start_search();
        term.search.as_mut().unwrap().query = "row0800".to_string();
        term.execute_search();
        assert_eq!(term.search.as_ref().unwrap().matches.len(), 1);
        feed_output(&mut term, b"\x1b[3J");
        assert_eq!(term.grid.scrollback_len(), 0);
    }

    /// Heap per history row and output speed for common kinds of lines.
    /// `drawn` expands the visible rows between reads as the renderer does.
    #[test]
    #[ignore = "local history memory and throughput benchmark"]
    fn bench_history_rows() {
        #[cfg(target_env = "gnu")]
        fn heap() -> usize {
            // SAFETY: mallinfo2 only reads allocator statistics.
            let info = unsafe { libc::mallinfo2() };
            info.uordblks + info.hblkhd
        }
        #[cfg(not(target_env = "gnu"))]
        fn heap() -> usize { 0 }
        let cases = [
            ("ascii", "the quick brown fox jumps over the lazy dog 0123456789".to_string()),
            ("color ascii", "\x1b[32mfn\x1b[m main() { \x1b[1;34mlet\x1b[m x = \x1b[33m42\x1b[m; } // comment".into()),
            ("japanese", "日本語の文章をたくさん出力して速度を測ります。abc 漢字かな交じり".into()),
            ("color japanese", "\x1b[32m✔ 成功\x1b[m 日本語の出力 \x1b[1;31mエラー\x1b[m: ファイルが見つかりません".into()),
            ("rgb text", "\x1b[38;2;9;128;255mfunction\x1b[m \x1b[48;2;36;44;51mtest()\x1b[m".into()),
            ("palette text", "\x1b[38;5;214mfunction\x1b[m \x1b[48;5;8mtest()\x1b[m".into()),
            ("color box", format!("\x1b[38;2;80;80;80m│\x1b[m {:<60} \x1b[38;2;80;80;80m│ {} │\x1b[m", "table cell", "─".repeat(40))),
            ("color link", "\x1b]8;;file:///home/user/src/main.rs\x1b\\\x1b[38;2;91;142;229mmain.rs\x1b[m\x1b]8;;\x1b\\  \x1b[32mPASS\x1b[m".into()),
            ("prompt log", "\x1b]133;A\x07\x1b[32mPASS\x1b[m \x1b[38;5;124merror\x1b[m \x1b[38;2;125;91;255msrc/main.rs\x1b[m".into()),
            ("varying links", (0..8).map(|i| format!(
                "\x1b]8;id={i};file:///home/user/src/{i}.rs\x1b\\{i}.rs\x1b]8;;\x1b\\"
            )).collect::<Vec<_>>().join("\r\n")),
            ("links", "\x1b]8;;file:///home/user/src/main.rs\x1b\\\x1b[34mmain.rs\x1b[m\x1b]8;;\x1b\\  12 KiB".into()),
            ("background", "\x1b[48;5;22m+    let 名前 = value;\x1b[K\x1b[m".into()),
            ("open background", "\x1b[44mstatus: 28 columns of text ok".into()),
            ("emoji", "✅ done ❤️ 👩‍💻 🇯🇵 finished 🎉".into()),
            ("french", "Le système a été redémarré après la mise à jour, prêt à être utilisé".into()),
            ("russian", "Система была перезагружена после обновления и готова к работе".into()),
            // File names from macOS arrive decomposed.
            ("nfd japanese", "画像テ\u{3099}ータ  フ\u{309a}ロシ\u{3099}ェクト企画書.pdf  か\u{3099}そ\u{3099}う一覧.txt".into()),
            ("nfd latin", "He\u{323}\u{302} tho\u{302}\u{301}ng đa\u{303} kho\u{31b}\u{309}i đo\u{323}\u{302}ng la\u{323}i sau khi ca\u{323}\u{302}p nha\u{323}\u{302}t".into()),
            ("thai", "ระบบได้เริ่มต้นใหม่หลังจากการอัปเดตและพร้อมใช้งาน".into()),
            ("hindi", "सिस्टम अपडेट के बाद फिर से शुरू हो गया है और उपयोग के लिए तैयार है".into()),
            ("icons", "\x1b[33m\u{f024b} src\x1b[m  \x1b[34m\u{f0a6f} main.rs\x1b[m  \u{f0219} notes.txt".into()),
            ("ncurses", "\x1b[1m  PID\x1b(B\x1b[m \x1b[32mroot\x1b(B\x1b[m  0.3 \x1b[7mS\x1b(B\x1b[m bash".into()),
            ("long ascii", "0123456789 the quick brown fox ".repeat(20)),
            ("long japanese", "折り返しの多い長い日本語の文章です。".repeat(20)),
            ("graph", "cpu \x1b[32m⣀⣄⣤⣦⣶⣷⣿⣿⣷⣦⣤⣄⣀⡀\x1b[m mem \x1b[33m▁▂▃▄▅▆▇█▇▆▅▄▃▂▁\x1b[m".into()),
            ("tree", "│   ├── src → lib • “ok” ✓".into()),
            ("ls", "\x1b[0m\x1b[01;34msrc\x1b[0m  \x1b[01;32mrun.sh\x1b[0m  README.md  \x1b[01;36mlink\x1b[0m".into()),
            ("grep", "\x1b[35m\x1b[Ksrc/main.rs\x1b[m\x1b[K\x1b[36m\x1b[K:\x1b[m\x1b[Kfn \x1b[01;31m\x1b[Kmain\x1b[m\x1b[K() {".into()),
            ("bright", "\x1b[2m12:00\x1b[22m \x1b[1;92mINFO\x1b[0m \x1b[3mmodule\x1b[23m \x1b[0;4;38;5;45mready\x1b[0m".into()),
        ];
        for (name, line) in cases {
            let line = line + "\r\n";
            let mut report = format!("{name:15}");
            for drawn in [false, true] {
                let before = heap();
                let mut t = Terminal::test_with_scrollback(200, 50, 10000);
                let chunk = line.repeat((4096 / line.len()).max(1));
                let mut feed = |rows: usize| {
                    for _ in 0..rows / 50 + 1 {
                        feed_output(&mut t, line.repeat(50).as_bytes());
                        if drawn { for row in 0..50 { let _ = t.grid.screen_row(row); } }
                    }
                };
                feed(10000);
                let used = heap() - before;
                // Steady state with full history.
                let mut best = f64::MAX;
                for _ in 0..7 {
                    let start = std::time::Instant::now();
                    for _ in 0..200 { feed_output(&mut t, chunk.as_bytes()); }
                    best = best.min(start.elapsed().as_secs_f64());
                }
                report += &format!("  {}: {:5} B/row {:6.1} MB/s", if drawn { "drawn" } else { "flood" },
                    used / 10050, (chunk.len() * 200) as f64 / best / 1e6);
            }
            println!("{report}");
        }
    }

    #[test]
    #[ignore = "local copy mode benchmark"]
    fn bench_copy_rows() {
        for (name, row) in [
            ("plain", "sample output"),
            ("styled", "\x1b[32msample\x1b[m output"),
            ("mixed", "日本語 sample output"),
            ("nested", "(sample) output"),
        ] {
            let mut t = Terminal::test_with_scrollback(100, 37, 20000);
            let chunk = format!("{row}\r\n").repeat(100);
            for _ in 0..210 { feed_output(&mut t, chunk.as_bytes()); }
            feed_output(&mut t, b")\r");
            t.enter_copy_mode();
            let mut copy = [std::time::Duration::ZERO; 31];
            let mut jump = copy;
            for i in 0..copy.len() {
                let start = std::time::Instant::now();
                let text = t.range_text(0, 0, 0, 19999, 100, false);
                copy[i] = start.elapsed();
                assert_eq!(text.lines().count(), 20000);
                let start = std::time::Instant::now();
                t.copy_mode_matching_bracket();
                jump[i] = start.elapsed();
                assert_eq!(t.scroll_offset, 0);
            }
            copy.sort();
            jump.sort();
            eprintln!("{name} copy {:?}", copy[15]);
            eprintln!("{name} jump {:?}", jump[15]);
        }
    }

    #[test]
    #[ignore = "local search throughput benchmark"]
    fn bench_search_rows() {
        for (name, text) in [
            ("plain", "PASS sample output"),
            ("styled", "\x1b[32mPASS\x1b[m sample output"),
            ("mixed", "\x1b[32mPASS\x1b[m 開発中 ✅ sample output"),
            ("wrapped", &"PASS sample output ".repeat(7)),
        ] {
            let mut t = Terminal::test_with_scrollback(100, 37, 20000);
            let chunk = format!("{text}\r\n").repeat(100);
            for _ in 0..210 { feed_output(&mut t, chunk.as_bytes()); }
            t.start_search();
            for (query, regex) in [("missing", false), ("PASS", false), ("^PASS", true)] {
                let s = t.search.as_mut().unwrap();
                s.query = query.into();
                s.regex = regex;
                let mut times = [std::time::Duration::ZERO; 31];
                for time in &mut times {
                    let start = std::time::Instant::now();
                    t.execute_search();
                    *time = start.elapsed();
                }
                times.sort();
                let count = t.search.as_ref().unwrap().matches.len();
                eprintln!("{name} {query} {count} {:?}", times[15]);
            }
        }
    }

    #[test]
    #[ignore = "local history allocation and search benchmark"]
    fn bench_history_memory() {
        fn rss() -> usize {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            status.lines().find_map(|l| l.strip_prefix("VmRSS:")).unwrap()
                .split_whitespace().next().unwrap().parse().unwrap()
        }
        let mut term = Terminal::test_with_scrollback(100, 37, 20000);
        let row = "\x1b[32mPASS\x1b[m  開発中 ✅  sample output\r\n";
        for _ in 0..22000 { feed_output(&mut term, row.as_bytes()); }
        let before = rss();
        term.start_search();
        term.search.as_mut().unwrap().query = "開発中".into();
        let start = std::time::Instant::now();
        term.execute_search();
        let search = start.elapsed();
        assert_eq!(term.search.as_ref().unwrap().matches.len(), 20036);
        let after = rss();
        term.end_search();
        let start = std::time::Instant::now();
        // Force reflow, not just a change to the trailing padding.
        term.resize(20, 37);
        let resize = start.elapsed();
        let resized = rss();
        feed_output(&mut term, b"\x1b[3J");
        eprintln!("history search {search:?}, resize {resize:?}, RSS KiB {before} {after} {resized} {}", rss());
    }

    #[test]
    fn pattern_search_tracks_wide_cells_wraps_and_invalid_queries() {
        let mut t = Terminal::for_test(6, 4);
        t.process_output("A.日本語12".as_bytes());
        t.start_search();
        t.append_search_text("a.");
        t.execute_search();
        assert!(t.search.as_ref().unwrap().matches.is_empty());
        t.search.as_mut().unwrap().ignore_case = true;
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 0, 0, 2)]);
        let search = t.search.as_mut().unwrap();
        search.regex = true;
        search.query = r"^a\.日本語\d+$".into();
        assert!(t.submit_search());
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 0, 1, 4)]);
        t.search.as_mut().unwrap().query = "(".into();
        assert!(!t.submit_search());
        assert!(t.search.as_ref().unwrap().error.is_some());
        assert_eq!(t.search_history.len(), 1);
        t.end_search();
        t.start_search();
        t.recall_search(true);
        let search = t.search.as_mut().unwrap();
        assert!(search.regex && search.ignore_case);
        search.query = "^".into();
        assert!(t.submit_search());
        assert!(t.search.as_ref().unwrap().matches.is_empty());
    }

    #[test]
    fn search_history_restores_draft_and_stays_in_one_pane() {
        let mut t = Terminal::for_test(12, 2);
        t.start_search();
        for i in 0..55 {
            t.search.as_mut().unwrap().query = format!("ログ{i}");
            assert!(t.submit_search());
        }
        assert!(t.submit_search());
        assert_eq!(t.search_history.len(), 50);
        assert_eq!(t.search_history[0].query, "ログ5");
        t.end_search();
        t.start_search();
        t.append_search_text("draft");
        t.recall_search(true);
        assert_eq!(t.search.as_ref().unwrap().query, "ログ54");
        t.recall_search(false);
        assert_eq!(t.search.as_ref().unwrap().query, "draft");
        let mut other = Terminal::for_test(12, 2);
        other.start_search();
        other.recall_search(true);
        assert!(other.search.as_ref().unwrap().query.is_empty());
    }

    #[test]
    fn plain_search_keeps_overlaps_and_wraps_but_stops_at_newlines() {
        let mut t = Terminal::for_test(4, 4);
        t.process_output(b"aaaa\r\naaaabbbb\r\naaaa");
        t.start_search();
        t.append_search_text("aaa");
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [
            (0, 0, 0, 3), (0, 1, 0, 4), (1, 0, 1, 3),
            (1, 1, 1, 4), (3, 0, 3, 3), (3, 1, 3, 4),
        ]);
        t.search.as_mut().unwrap().query = "aab".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(1, 2, 2, 1)]);
    }

    #[test]
    fn search_crosses_chunk_boundaries_and_prioritizes_the_active_match() {
        let mut t = Terminal::for_test(80, 5);
        t.process_output("界".repeat(4000).as_bytes());
        t.start_search();
        t.append_search_text("界界界");
        t.execute_search();
        let search = t.search.as_mut().unwrap();
        assert_eq!(search.matches.len(), 3998);
        search.current_match = 39;
        t.scroll_back(t.grid.scrollback_len());
        assert_eq!(t.get_search_matches_for_display_row(0).last(), Some(&(78, 80, 39)));
        assert_eq!(t.get_search_matches_for_display_row(1)[0], (0, 4, 39));
    }

    #[test]
    fn copying_styled_history_keeps_wrap_spaces_and_trims_unicode_at_line_end() {
        let mut t = Terminal::test_with_scrollback(16, 2, 8);
        feed_output(&mut t, "\x1b[32mabc             def\x1b[m　\r\n2\r\n3".as_bytes());
        assert_eq!(t.range_text(0, 0, 1, 1, 16, false), "bc             def");
        assert_eq!(t.range_text(0, 0, 1, 0, 16, false), "bc");
        assert_eq!(t.range_text(0, 0, 4, 0, 15, false), "");
        t.start_search();
        let s = t.search.as_mut().unwrap();
        s.regex = true;
        s.query = "def　$".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(1, 0, 1, 5)]);
    }

    #[test]
    fn ascii_pattern_search_distinguishes_padding_and_soft_wraps() {
        let mut t = Terminal::test_with_scrollback(6, 2, 10);
        feed_output(&mut t, b"\x1b[32mPASS\x1b[m\r\nxxPASSmore\r\n2\r\n3");
        t.start_search();
        let s = t.search.as_mut().unwrap();
        s.regex = true;
        s.query = "PASS$|$".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 0, 0, 4)]);
        let s = t.search.as_mut().unwrap();
        s.regex = false;
        s.ignore_case = true;
        s.query = "pass ".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 0, 0, 5)]);
        t.search.as_mut().unwrap().query = "passmore".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(1, 2, 2, 4)]);
    }

    #[test]
    fn styled_ascii_search_preserves_overlaps_and_link_text() {
        let mut t = Terminal::test_with_scrollback(8, 2, 8);
        feed_output(&mut t, b"\x1b[32maa\x1b[ma\x1b]8;;https://example.org\x1b\\b\x1b]8;;\x1b\\\r\n2\r\n3");
        let row = t.grid.display_row(0, t.grid.scrollback_len()).unwrap();
        assert_eq!(row.ascii(), None);
        assert_eq!(row.search_ascii(), Some(b"aaab    ".as_slice()));
        t.start_search();
        t.append_search_text("aa");
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 0, 0, 2), (0, 1, 0, 3)]);
        t.search.as_mut().unwrap().query = "ab".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 2, 0, 4)]);
    }

    #[test]
    fn search_across_recompressed_wide_padding() {
        let mut t = Terminal::for_test(8, 3);
        t.process_output("abc界d\r\n2\r\n3\r\n4".as_bytes());
        t.resize(4, 3);
        t.start_search();
        t.append_search_text("c界");
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches, [(0, 2, 1, 2)]);
        t.scroll_back(t.grid.scrollback_len());
        t.select_word(1, 1, "", false);
        assert_eq!(t.get_selection_text(), "abc界d");
    }

    #[test]
    fn wide_selection_includes_either_half_on_screen_and_in_history() {
        for glyph in ["日", "😀", "あ\u{3099}"] {
            let mut t = Terminal::for_test(8, 2);
            t.process_output(format!("a{glyph}Z").as_bytes());
            for history in [false, true] {
                if history {
                    t.process_output(b"\r\n2\r\n3");
                    t.scroll_back(1);
                }
                for (anchor_col, end_col, expected, range) in [
                    (2, 2, glyph.to_owned(), (1, 3)),
                    (1, 1, glyph.to_owned(), (1, 3)),
                    (2, 3, format!("{glyph}Z"), (1, 4)),
                    (3, 2, format!("{glyph}Z"), (1, 4)),
                    (3, 3, "Z".to_owned(), (3, 4)),
                ] {
                    t.selection = Some(Selection { anchor_row: 0, anchor_col, end_row: 0, end_col, block: false });
                    assert_eq!(t.get_selection_text(), expected);
                    assert_eq!(t.selection_cols(0), Some(range));
                }
            }
        }
    }

    #[test]
    fn logical_copy_and_search() {
        for (input, expected, query, count) in [
            ("abc界d", "abc界d", "c界", 1),
            ("abc 界d", "abc 界d", "c 界", 1),
            ("x\r\n\r\ny", "x\n\ny", "xy", 0),
            ("界界界", "界界界", "界界", 2),
        ] {
            let mut t = Terminal::for_test(4, 3);
            t.process_output(input.as_bytes());
            t.selection = Some(Selection { anchor_row: t.grid.cursor_row, anchor_col: 3, end_row: 0, end_col: 0, block: false });
            assert_eq!(t.get_selection_text(), expected);
            t.start_search();
            t.search.as_mut().unwrap().query = query.into();
            t.execute_search();
            assert_eq!(t.search.as_ref().unwrap().matches.len(), count);
            if count > 0 {
                assert_eq!(t.get_search_matches_for_display_row(1)[0].2, count - 1);
            }
        }
    }

    #[test]
    fn wide_search_matches_overlap_at_cell_boundaries() {
        let mut term = Terminal::for_test(12, 3);
        term.process_output("a界界界".as_bytes());
        term.start_search();
        term.search.as_mut().unwrap().query = "界界".to_string();
        term.execute_search();
        assert_eq!(term.search.as_ref().unwrap().matches, [(0, 1, 0, 5), (0, 3, 0, 7)]);
        term.search.as_mut().unwrap().query.clear();
        term.execute_search();
        assert!(term.search.as_ref().unwrap().matches.is_empty());
    }

    #[test]
    fn registry_counts_allocated_capacity() {
        let mut images = ImageRegistry::new();
        let mut bytes = Vec::with_capacity(4096);
        bytes.resize(4, 0);
        let allocated = bytes.capacity();
        images.insert(TerminalImage::new(1, 1, 1, bytes));
        assert_eq!(images.total_bytes, allocated);
        images.remove(1);
        assert_eq!(images.total_bytes, 0);
    }

    #[test]
    fn compose_blends_distinct_non_root_frames() {
        let mut image = TerminalImage::new(7, 1, 1, vec![0; 4]);
        for (number, data) in [(2, vec![255, 0, 0, 128]), (3, vec![0, 0, 255, 255])] {
            image.frames.push(ImageFrame { number, data, gap: 40 });
        }
        compose_frames(&mut image, 2, 3, 0, 0, 0, 0, 1, 1, 0).unwrap();
        assert_eq!(image.frames[1].data, [128, 0, 127, 255]);
        assert_eq!(image.frames[0].data, [255, 0, 0, 128]);
        for frame in &mut image.frames { frame.data = vec![255, 255, 255, 128]; }
        compose_frames(&mut image, 2, 3, 0, 0, 0, 0, 1, 1, 0).unwrap();
        assert_eq!(image.frames[1].data, [255, 255, 255, 192]);
    }

    // Paint the left pixel via a frame upload and the right one via a copy
    // from the middle pixel. Both paths should round each layer identically.
    fn compare_frame_blends(background: [u8; 4], layer: [u8; 4], count: usize, expected: [u8; 4]) {
        let mut images = ImageRegistry::new();
        images.insert(TerminalImage::new(7, 3, 1, [background, layer, background].concat()));
        for _ in 0..count {
            images.store_frame(&Grid::new(3, 1), kitty::KittyFrameData {
                transient: false, image_id: 7, frame_number: 1, width: 1, height: 1,
                x: 0, y: 0, gap: 40, data: layer.to_vec(), base_frame: 0, compose_mode: 0, bgcolor: 0,
            }).unwrap();
            let image = images.get_mut(7).unwrap();
            compose_frames(image, 1, 1, 1, 0, 2, 0, 1, 1, 0).unwrap();
            assert_eq!(image.data[..4], image.data[8..]);
        }
        assert_eq!(images.get(7).unwrap().data[..4], expected);
    }

    #[test]
    fn uploaded_and_composed_frames_round_alpha_identically() {
        compare_frame_blends([255, 255, 255, 128], [255, 255, 255, 128], 1, [255, 255, 255, 192]);
        compare_frame_blends([0, 0, 255, 255], [255, 0, 0, 128], 1, [128, 0, 127, 255]);
    }

    #[test]
    fn repeated_faint_layers_accumulate_coverage() {
        compare_frame_blends([0; 4], [255, 255, 255, 1], 100, [255, 255, 255, 100]);
    }

    #[test]
    fn compose_overwrites_only_the_requested_columns_in_each_row() {
        let pixels: Vec<u8> = (0..60).collect();
        let mut image = TerminalImage::new(7, 5, 3, pixels.clone());
        compose_frames(&mut image, 1, 1, 0, 0, 3, 1, 2, 2, 1).unwrap();
        let mut expected = pixels.clone();
        expected[32..40].copy_from_slice(&pixels[..8]);
        expected[52..60].copy_from_slice(&pixels[20..28]);
        assert_eq!(image.data, expected);
    }

    #[test]
    fn partial_frame_preserves_base_and_compose_updates_root() {
        let root = TerminalImage::new(42, 2, 2, [10, 20, 30, 255].repeat(4));
        let mut images = ImageRegistry::new();
        images.insert(root);
        let color = [200, 100, 50, 255];
        images
            .store_frame(&Grid::new(3, 1), kitty::KittyFrameData {
                transient: false,
                image_id: 42,
                frame_number: 0,
                width: 1,
                height: 1,
                x: 1,
                y: 0,
                gap: 40,
                data: color.to_vec(),
                base_frame: 1,
                compose_mode: 1,
                bgcolor: 0,
            })
            .unwrap();
        let image = images.get_mut(42).unwrap();
        assert_eq!(image.total_frames(), 2);
        assert_eq!(&image.frames[0].data[4..8], &color);
        assert_eq!(&image.frames[0].data[8..], &image.data[8..]);
        compose_frames(image, 2, 1, 1, 0, 0, 1, 1, 1, 1).unwrap();
        assert_eq!(&image.data[8..12], &color);
        assert_eq!(images.total_bytes, 32);
    }
}

#[cfg(test)]
mod review_regression_tests {
    use super::*;

    fn feed(term: &mut Terminal, bytes: &[u8]) {
        term.read_buf[..bytes.len()].copy_from_slice(bytes);
        term.pending_output = 0..bytes.len();
        while term.has_buffered_output() {
            term.process_pty_output(bytes.len()).unwrap();
        }
    }

    fn lines(cols: usize, rows: usize, data: &str) -> String {
        let mut t = Terminal::test_with_scrollback(cols, rows, 100);
        feed(&mut t, data.as_bytes());
        t.history_text()
    }

    /// bash and fish move down inside a wrapped command with a line feed.
    #[test]
    fn moving_through_a_wrapped_command_keeps_it_one_line() {
        let moves = "\x1b[A\r\x1b[C\x1b[C\r\n\r\x1b[7C";
        assert_eq!(lines(10, 5, &format!("$ echo abcdefghij{moves}")), "$ echo abcdefghij\n");
        let mut t = Terminal::test_with_scrollback(10, 5, 100);
        feed(&mut t, format!("\x1b]133;A\x07$ \x1b]133;B\x07echo abcdefghij{moves}").as_bytes());
        assert!(t.prompt_click_keys(0, 4).is_some());
        // Rows filled again up to the margin are lines of their own.
        assert_eq!(lines(10, 5, "aaaaaaaaaabb\r\x1b[Abbbbbbbbbb\r\ncc"), "bbbbbbbbbb\ncc\n");
    }

    #[test]
    fn row_edits_do_not_join_unrelated_lines() {
        for (rows, data, want) in [
            (5, "aaaaaaaaaabb\r\nnext\x1b[2;1H\x1b[M", "aaaaaaaaaa\nnext\n"),
            (5, "aaaaaaaaaabb\x1b[2;1H\x1b[Lnew", "aaaaaaaaaa\nnew\nbb\n"),
            (5, "aaaaaaaaaabb\r\nx\r\ny\x1b[2;4r\x1b[4;1H\nnew", "aaaaaaaaaa\nx\ny\nnew\n"),
            (2, "aaaaaaaaaabbbbbbbbbbcc\x1b[2;1H\x1b[1J\x1b[Hnew", "aaaaaaaaaa\nnew\n c\n"),
            (3, "\r\naaaaaaaaaabb\x1b[H\x1b[L\x1b[3;1H\nnew", "\n\naaaaaaaaaa\nnew\n"),
            (3, "\r\naaaaaaaaaabb\x1b[T\x1b[3;1H\nnew", "\n\naaaaaaaaaa\nnew\n"),
            // Text that wraps at the bottom of a region stays together.
            (4, "\x1b[1;3r\x1b[3;1Haaaaaaaaaabb", "\n\naaaaaaaaaabb\n"),
        ] {
            assert_eq!(lines(10, rows, data), want, "{data:?}");
        }
    }

    #[test]
    fn narrowing_keeps_the_end_of_output_inside_trailing_spaces() {
        let mut t = Terminal::test_with_scrollback(16, 3, 100);
        feed(&mut t, b"\x1b]133;A\x07$ \x1b]133;B\x07x\r\n\x1b]133;C\x07abc \x1b]133;D\x07");
        t.resize_with_cells(3, 3, 8, 16);
        assert!(t.last_output_text().is_some());
    }

    #[test]
    fn erasing_to_the_left_keeps_a_pending_wrap_and_off_page_rectangles_are_empty() {
        for erase in ["\x1b[1K", "\x1b[1J"] { assert_eq!(lines(5, 3, &format!("abcde{erase}Q")), "     Q\n"); }
        for erase in ["\x1b[9;1;9;5$z", "\x1b[1;9;2;9$z", "\x1b[120;9;9;9;9$x"] {
            assert_eq!(lines(5, 2, &format!("abcde\r\nfghij{erase}")), "abcde\nfghij\n");
        }
    }

    /// Like xterm, kitty and libvterm.
    #[test]
    fn scosc_shares_the_saved_cursor_and_vpr_ignores_the_scroll_region() {
        let at = |data: &str| {
            let mut t = Terminal::test_with_scrollback(20, 6, 0);
            feed(&mut t, data.as_bytes());
            feed(&mut t, b"X");
            let (row, col) = (t.grid.cursor_row, t.grid.cursor_col - 1);
            (row, col, t.grid.row_cells(row)[col].fg)
        };
        let red = grid::Color::Indexed(1);
        assert_eq!(at("abc\x1b[31m\x1b[u"), (0, 0, grid::Color::Default));
        assert_eq!(at("abc\x1b[31m\x1b[s\x1b[m\x1b[5;5H\x1b[u"), (0, 3, red));
        assert_eq!(at("abc\x1b[31m\x1b7\x1b[m\x1b[5;5H\x1b[u"), (0, 3, red));
        assert_eq!(at("\x1b[2;3r\x1b[9e").0, 5);
        assert_eq!(at("\x1b[2;3r\x1b[9B").0, 2);
        assert_eq!(at("\x1b[2;3r\x1b[?6h\x1b[9e").0, 2);
    }

    #[test]
    fn truncated_utf8_keeps_the_following_control_and_text() {
        for (bytes, rows, sgr) in [
            (&b"a\xe6\x97\r\nb"[..], ["a\u{fffd}", "b", ""], "0"),
            (b"a\xe6\x97\nb", ["a\u{fffd}", "  b", ""], "0"),
            (b"a\xe6\x97\x1b[31mb", ["a\u{fffd}b", "", ""], "0;31"),
            (b"a\xe6\x1b\x18b", ["a\u{fffd}b", "", ""], "0"),
            (b"a\xe6\x1b\x1ab", ["a\u{fffd}b", "", ""], "0"),
            (b"a\xe6\x1b\x1b[31mb", ["a\u{fffd}b", "", ""], "0;31"),
            (b"a\xe6b", ["a\u{fffd}b", "", ""], "0"),
            (b"a\xe6\x97\xe6\x97\xa5b", ["a\u{fffd}\u{65e5} b", "", ""], "0"),
            (b"a\xf0\x9f\x98\x1b]2;t\x07b", ["a\u{fffd}b", "", ""], "0"),
            (b"a\xef\xbf\xbdb", ["a\u{fffd}b", "", ""], "0"),
        ] {
            for step in [1, 2, 3, bytes.len()] {
                let mut t = Terminal::for_test(10, 3);
                for part in bytes.chunks(step) { feed(&mut t, part); }
                let text = [0, 1, 2].map(|r| (0..10).map(|c| t.grid.cell(r, c).ch())
                    .collect::<String>().trim_end().to_owned());
                assert_eq!((text, t.grid.pen_sgr().as_str()), (rows.map(str::to_owned), sgr),
                    "{bytes:?} step {step}");
            }
        }
    }

    #[test]
    fn output_during_search_rechecks_only_the_affected_suffix() {
        let mut t = term(4, 80, b"hit\r\nhit");
        t.start_search();
        t.append_search_text("hit");
        t.begin_search(SearchAction::Submit);
        t.scan_search(Some(std::time::Instant::now()));
        feed(&mut t, b"\x1b[2;1H---\x1b[50;1Hhit");
        assert!(t.search_pending());
        while t.search_pending() { t.advance_search(); }
        let hits = &t.search.as_ref().unwrap().matches;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits.get(1), Some((49, 0, 49, 3)));
    }

    #[test]
    fn hidden_search_finishes_without_repainting_the_active_tab() {
        let mut t = term(8, 4, b"hit");
        t.start_search();
        t.append_search_text("hit");
        t.begin_search(SearchAction::Submit);
        t.set_visible(false);
        while t.search_pending() { assert!(!t.advance_search()); }
        t.set_visible(true);
        assert_eq!(t.search.as_ref().unwrap().matches.len(), 1);
        assert!(t.grid.has_dirty_rows());
    }

    #[test]
    fn search_yields_resumes_and_discards_edited_queries() {
        let mut t = term(4, 80, "abcd".repeat(70).as_bytes());
        t.start_search();
        t.append_search_text("da");
        t.begin_search(SearchAction::Submit);
        t.scan_search(Some(std::time::Instant::now()));
        assert!(t.search_pending());
        t.navigate_search(true);
        while t.search_pending() { t.advance_search(); }
        assert_eq!(t.search.as_ref().unwrap().matches.len(), 69);
        assert_eq!(t.search.as_ref().unwrap().current_match, 68);
        t.begin_search(SearchAction::Submit);
        t.scan_search(Some(std::time::Instant::now()));
        t.append_search_text("z");
        assert!(!t.advance_search());
        assert!(t.search.as_ref().unwrap().matches.is_empty());
    }

    #[test]
    fn cursor_modes_preserve_pending_wrap_and_soft_boundaries() {
        for op in ["\t", "\x1b[s\x1b[H\x1b[u"] {
            let t = term(4, 3, format!("abcd{op}x").as_bytes());
            assert_eq!(t.grid.cell(1, 0).ch(), 'x');
        }
        let mut t = term(4, 3, b"\x1b[2;3H\x1b[?1047h");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 2));
        feed(&mut t, b"\x1b[H\x1b[?45habcdx\x08\x08");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 3));
        feed(&mut t, b"\x1b[3;1H\x08");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (2, 0));
        feed(&mut t, b"\x1b[?45l\x1b[2;1H\x08");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 0));
    }

    #[test]
    fn right_edge_presentation_changes_survive_split_reads() {
        for (text, width) in [("❤️", 2), ("1️⃣", 2), ("⌚︎", 1)] {
            let mut t = term(4, 2, b"abc");
            for &b in text.as_bytes() { feed(&mut t, &[b]); }
            feed(&mut t, b"x");
            assert_eq!(t.grid.cell(1, width).ch(), 'x');
            assert_eq!(t.range_text(0, 0, 0, 1, width+1, false), format!("abc{text}x"));
            t.start_search();
            t.append_search_text(text);
            t.execute_search();
            assert_eq!(t.search.as_ref().unwrap().matches.get(0), Some((1, 0, 1, width)));
        }
        let t = term(4, 2, "\x1b[2;4H❤️".as_bytes());
        assert_eq!(t.grid.cell(1, 0).width, 2);
        let t = term(4, 2, "\x1b[?7labc❤️".as_bytes());
        assert_eq!(t.grid.cell(0, 3).width, 1);
    }

    #[test]
    fn theme_and_size_subscriptions_are_independent() {
        let mut t = term(8, 3, b"\x1b[?996n\x1b[?2031h\x1b[?2048h\x1b[?2048h");
        assert_eq!(t.replies.take(), b"\x1b[?997;1n\x1b[48;3;8;48;64t");
        feed(&mut t, b"\x1b]11;#ffffff\x07\x1b]11;#eeeeee\x07\x1b]111\x07");
        assert_eq!(t.replies.take(), b"\x1b[?997;2n\x1b[?997;1n");
        t.resize_with_cells(9, 4, 10, 20);
        t.resize_with_cells(9, 4, 10, 20);
        assert_eq!(t.replies.take(), b"\x1b[48;4;9;80;90t");
        feed(&mut t, b"\x1b[?2031l\x1b[?2048l\x1b]11;#ffffff\x07");
        t.resize(8, 4);
        assert!(t.replies.take().is_empty());
    }

    #[test]
    fn copy_intersects_wide_cells_without_expanding_history() {
        let t = term(10, 2, "\x1b[31mABC\x1b[m日😀\r\nb\r\nc".as_bytes());
        assert_eq!(t.grid.scrollback_len(), 1);
        assert_eq!(t.range_text(0, 0, 4, 0, 6, false), "日😀");
        assert_eq!(t.range_text(0, 0, 0, 1, 1, false), "ABC日😀\nb");
        assert!(t.grid.history_is_compact(0));
    }

    #[test]
    fn protected_text_survives_only_selective_erases() {
        let mut t = term(8, 3, "a\x1b[1\"q\x1b[0m日b\x1b[2\"qc\r\nxyz".as_bytes());
        feed(&mut t, b"\x1b[1;3H\x1b[?K");
        assert_eq!(t.range_text(0, 0, 0, 0, 8, false), "a日b");
        feed(&mut t, b"\x1b[?2J");
        assert_eq!(t.range_text(0, 0, 0, 1, 8, false), " 日b\n");
        t.resize(6, 3);
        feed(&mut t, b"\x1b[?2J");
        assert_eq!(t.range_text(0, 0, 0, 0, 6, false), " 日b");
        feed(&mut t, b"\x1b[2J");
        assert_eq!(t.range_text(0, 0, 0, 0, 6, false), "");
    }

    #[test]
    fn interrupted_graphics_resume_in_escape_state() {
        for start in [b"\x1bPq~~".as_slice(), b"\x1b_Ga=T,s=1,v=1;AA"] {
            let mut t = term(10, 5, start);
            feed(&mut t, b"\x1b");
            feed(&mut t, b"cOK");
            assert_eq!(t.grid.cell(0, 0).ch(), 'O');
            assert!(t.images.images.is_empty());
        }
        for cancel in [0x18, 0x1a] {
            let mut t = term(10, 5, b"\x1bP+q544e");
            feed(&mut t, &[cancel]);
            assert!(replies(&t).is_empty());
        }
    }

    #[test]
    fn long_dcs_headers_are_never_dispatched_as_truncated_sixel() {
        for n in [80, 4097] {
            let mut t = term(10, 5, b"");
            let bytes = format!("\x1bP{}+q544e\x1b\\OK", "0".repeat(n));
            feed(&mut t, bytes.as_bytes());
            assert!(t.images.images.is_empty());
            assert_eq!(t.grid.cell(0, 0).ch(), 'O');
        }
    }

    #[test]
    fn image_replacement_and_deletion_balance_quota() {
        let mut t = term(10, 5, b"");
        for size in [1, 64, 1] {
            feed(&mut t, format!("\x1b_Ga=t,i=7,f=32,s={size},v=1,q=2;/wAAAA==\x1b\\").as_bytes());
            assert_eq!(t.images.total_bytes, image_byte_size(t.images.get(7).unwrap()));
        }
        feed(&mut t, b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
        assert_eq!(t.images.total_bytes, 0);
        assert!(!t.images.contains(7));
    }

    #[test]
    fn equal_z_layers_survive_cover_and_delete() {
        for order in [[1, 2], [2, 1]] {
            let mut t = term(10, 5, b"");
            for id in order {
                feed(&mut t, format!("\x1b_Ga=T,i={id},C=1,f=32,s=1,v=1,q=2;AAD/gA==\x1b\\").as_bytes());
            }
            let ids = |t: &Terminal| t.placements_by_z().map(|p| p.id).collect::<Vec<_>>();
            assert_eq!(ids(&t), [1, 2]);
            feed(&mut t, b"\x1b_Ga=d,d=I,i=2,q=2;\x1b\\");
            assert_eq!(ids(&t), [1]);
        }
    }

    #[test]
    fn covered_named_image_can_be_placed_again() {
        let mut t = term(10, 5, b"");
        for id in [1, 2] {
            feed(&mut t, format!("\x1b_Ga=T,i={id},C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\").as_bytes());
        }
        assert!(t.images.images.contains_key(&1));
        feed(&mut t, b"\x1b[3;1H\x1b_Ga=p,i=1,C=1,q=2\x1b\\");
        assert!(t.grid.references_image(1));
    }

    #[test]
    fn intercepted_strings_leave_vte_ready_for_text_and_new_parameters() {
        for prefix in [b"\xe3\x81".as_slice(), b"\x1b[38;2;1;2", b"\x1bP1$qm"] {
            for control in [b"\x1b]2;title\x07".as_slice(), b"\x1b_X\x1b\\", b"\x1bP=s\x1b\\"] {
                let bytes = [prefix, control, b"x\x1b[3;4H\xe6\x97\xa5"].concat();
                for cut in 1..bytes.len() {
                    let mut t = term(10, 5, &bytes[..cut]);
                    feed(&mut t, &bytes[cut..]);
                    let truncated = prefix[0] == 0xe3;
                    if truncated { assert_eq!(t.grid.cell(0, 0).ch(), '\u{fffd}'); }
                    assert_eq!(t.grid.cell(0, usize::from(truncated)).ch(), 'x');
                    assert_eq!(t.grid.cell(2, 3).ch(), '日');
                    assert!(t.replies.borrow().is_empty());
                }
            }
        }
    }

    #[test]
    fn intercepted_controls_cancel_partial_csi() {
        for control in [b"\x1b]2;title\x07".as_slice(), b"\x1b_X\x1b\\", b"\x1b\x18"] {
            let mut t = term(10, 5, b"\x1b[31");
            for byte in control { feed(&mut t, &[*byte]); }
            feed(&mut t, b"m");
            assert_eq!(t.grid.cell(0, 0).ch(), 'm');
        }
    }

    #[test]
    fn xtgettcap_reports_modified_navigation_without_redrawing() {
        let mut t = term(10, 5, b"");
        t.grid.output_changed = false;
        // kLFT, kDC5, unknown kUP9
        t.process_output(b"\x1bP+q6b4c4654;6B444335;6B555039\x1b\\");
        assert_eq!(t.pty_response, b"\x1bP1+r6b4c4654=1B5B313B3244\x1b\\\x1bP1+r6B444335=1B5B333B357E\x1b\\\x1bP0+r6B555039\x1b\\");
        assert!(!t.grid.output_changed);
    }

    #[test]
    fn xtgettcap_rejects_malformed_names() {
        let mut t = term(10, 5, b"");
        for query in [b"54\r4e".as_slice(), b"544", b"GG", b"544e;XX"] {
            t.process_output(&[b"\x1bP+q".as_slice(), query, b"\x1b\\"].concat());
            assert!(t.pty_response.is_empty());
        }
        t.process_output(b"\x1bP+q544e;ffff\x1b\\");
        assert!(t.pty_response.ends_with(b"\x1bP0+rffff\x1b\\"));
    }

    fn term(cols: usize, rows: usize, bytes: &[u8]) -> Terminal {
        let mut term = Terminal::for_test(cols, rows);
        term.cell_width = 8;
        term.cell_height = 16;
        feed(&mut term, bytes);
        term
    }

    #[test]
    fn literal_directory_reports_do_not_notify_or_redraw() {
        let mut t = term(16, 4, b"");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]7;/tmp/a%20b;");
        feed(&mut t, "日本\x07".as_bytes());
        assert_eq!(t.current_directory.as_deref(), Some("/tmp/a%20b;日本"));
        feed(&mut t, b"\x1b]9;9;\"C:\\My Files;a%20b\"\x1b\\");
        assert_eq!(t.current_directory.as_deref(), Some("C:\\My Files;a%20b"));
        feed(&mut t, b"\x1b]9;9;relative\x07");
        assert_eq!(t.current_directory.as_deref(), Some("C:\\My Files;a%20b"));
        feed(&mut t, b"\x1b]9;9;\x07");
        assert!(t.current_directory.is_none());
        feed(&mut t, b"\x1b]7;file:///my%20dir\x07");
        assert_eq!(t.current_directory.as_deref(), Some("/my dir"));
        feed(&mut t, b"\x1b]7;\x07");
        assert!(t.current_directory.is_none());
        assert!(!t.grid.output_changed);
        assert!(t.notifications.is_empty());
        feed(&mut t, b"\x1b]9;9\x07");
        assert_eq!(t.notifications.back().unwrap().title, "9");
    }

    #[test]
    fn reported_directory_is_passive_and_never_injects_control_bytes() {
        let mut t = term(16, 4, b"");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]1337;CurrentDir=/my dir;a=");
        feed(&mut t, "日本\x1b\\".as_bytes());
        assert_eq!(t.current_directory.as_deref(), Some("/my dir;a=日本"));
        assert!(t.copy_directory(Some("/local")));
        assert_eq!(t.clipboard.read().unwrap(), "/local");
        assert!(t.copy_directory(None));
        assert_eq!(t.clipboard.read().unwrap(), "/my dir;a=日本");
        feed(&mut t, b"\x1b]7;file://example.org/test%0aecho\x07");
        assert!(t.current_directory.is_none());
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1b]7;file:///a%20b\x07\x1bc");
        assert!(t.current_directory.is_none());
        feed(&mut t, b"\x1bc\x1b]7;file:///new\x07");
        assert_eq!(t.current_directory.as_deref(), Some("/new"));
    }

    #[test]
    fn whole_word_search_keeps_logical_boundaries_and_history() {
        let mut t = term(5, 8, "mycat Cat cat2 cat_ écat cat 猫".as_bytes());
        t.start_search();
        t.append_search_text("cat");
        let search = t.search.as_mut().unwrap();
        search.ignore_case = true;
        search.whole_word = true;
        assert!(t.submit_search());
        assert_eq!(t.search.as_ref().unwrap().matches.len(), 2);
        t.end_search();
        t.start_search();
        t.recall_search(true);
        let search = t.search.as_mut().unwrap();
        assert!(search.whole_word && search.ignore_case);
        search.regex = true;
        search.query = "cat|猫".into();
        t.execute_search();
        assert_eq!(t.search.as_ref().unwrap().matches.len(), 3);
    }

    #[test]
    fn paste_confirmation_precedes_scrolling_and_checks_content_and_job() {
        let mut t = term(8, 2, b"a\r\nb\r\nc");
        t.scroll_back(1);
        t.set_clipboard("abc\r\n");
        let pending = t.paste_clipboard(false, true, None).unwrap().unwrap();
        assert_eq!(t.scroll_offset, 1);
        assert!(!pending.matches("abc\r\n", Some(1234567), false));
        t.set_clipboard("xyz\n");
        assert!(t.paste_clipboard(false, true, Some(&pending)).unwrap().is_some());
        assert_eq!(t.scroll_offset, 1);
        // Neither removing the line break nor switching to bracketed mode
        // may route a confirmation key to newly supplied clipboard text.
        t.grid.modes.bracketed_paste = true;
        assert!(t.paste_clipboard(false, true, Some(&pending)).unwrap().is_some());
        t.set_clipboard("changed");
        for bracketed in [false, true] {
            t.grid.modes.bracketed_paste = bracketed;
            let next = t.paste_clipboard(false, true, Some(&pending)).unwrap().unwrap();
            assert_eq!(next.text, "changed");
            assert_eq!(t.scroll_offset, 1);
        }
        t.grid.scroll_on_input = false;
        feed(&mut t, b"\x1b[?1011h");
        assert_eq!(t.grid.is_mode_set(1011), Some(false));
        t.follow_input();
        assert_eq!(t.scroll_offset, 1);
        t.grid.scroll_on_input = true;
        t.follow_input();
        assert_eq!(t.scroll_offset, 0);
        assert_eq!(single_line_paste("\nhello\r\n\n\t日本語\x03\u{2028}ok\r"), "hello 日本語 ok");
        assert_eq!(single_line_paste("  spaces  stay  "), "  spaces  stay  ");
    }

    #[test]
    fn keyboard_modes_are_passive_and_reset_with_the_terminal() {
        let mut t = term(10, 3, b"");
        t.grid.output_changed = false;
        let query = b"\x1b[?8$p\x1b[?1037$p";
        feed(&mut t, query);
        assert_eq!(t.replies.take(), b"\x1b[?8;1$y\x1b[?1037;2$y");
        feed(&mut t, b"\x1b[?8l\x1b[?1037h\x1b[?8;1037s\x1b[?8h\x1b[?1037l\x1b[?8;1037r");
        feed(&mut t, query);
        assert_eq!(t.replies.take(), b"\x1b[?8;2$y\x1b[?1037;1$y");
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1bc\x1b[?8;1037r");
        feed(&mut t, query);
        assert_eq!(t.replies.take(), b"\x1b[?8;1$y\x1b[?1037;2$y");
    }

    #[test]
    fn foot_visibility_and_scroll_modes_are_passive() {
        let mut t = term(10, 3, b"");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[?998n\x1b[?2033;1007h\x1b[?2033h");
        assert_eq!(t.replies.take(), b"\x1b[?999;1n\x1b[?999;1n");
        t.set_visible(false);
        t.set_visible(false);
        feed(&mut t, b"\x1b[?1007;2033s\x1b[?1007;2033l");
        assert!(!t.grid.modes.alternate_scroll);
        assert_eq!(t.replies.take(), b"\x1b[?999;2n");
        feed(&mut t, b"\x1b[?1007;2033r\x1b[?1007$p");
        assert!(t.grid.modes.alternate_scroll);
        assert_eq!(t.replies.take(), b"\x1b[?999;2n\x1b[?1007;1$y");
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1bc\x1b[?998n");
        assert_eq!(t.replies.take(), b"\x1b[?999;2n");
        assert!(!t.grid.modes.alternate_scroll);
    }

    #[test]
    fn foot_selection_colors_and_queries() {
        let mut t = term(10, 3, b"abc");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]17;#123456\x07\x1b]19;#abcdef\x07\x1b]17;?\x07\x1b]19;?\x1b\\");
        assert_eq!(t.replies.take(), b"\x1b]17;rgb:1212/3434/5656\x07\x1b]19;rgb:abab/cdcd/efef\x1b\\");
        assert!(!t.grid.output_changed);
        t.select_word(0, 1, "", false);
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]30001\x07\x1b]117\x07\x1b]119\x07");
        assert!(t.grid.output_changed);
        assert!(t.grid.colors.selection_fg.is_none() && t.grid.colors.selection_bg.is_none());
        feed(&mut t, b"\x1b]30101\x07");
        assert_eq!(t.grid.colors.selection_bg, Some((18, 52, 86)));
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]19;?\x07");
        assert!(!t.grid.output_changed);
    }

    #[test]
    fn foot_width_in_wrap_and_copy() {
        let mut t = term(6, 4, "12345\x1b]66;w=2;A\x07\x1b]66;w=1;日\x07\x1b]66;w=1;👩‍💻\x07".as_bytes());
        assert_eq!(t.grid.cell(1, 0).width, 2);
        assert_eq!(t.grid.cell(1, 2).width, 1);
        assert_eq!(t.grid.cell(1, 3).grapheme, "👩‍💻");
        t.select_word(1, 1, "", false);
        assert_eq!(t.get_selection_text(), "12345A日👩‍💻");
        t.grid.resize(12, 4);
        assert_eq!(t.grid.cell(0, 5).width, 2);
        feed(&mut t, b"\x1b]66;w=3;abc\x07\x1b]66;s=2;X\x07");
        assert_eq!(t.grid.cell(0, 11).ch(), 'c');
        assert_eq!(t.grid.cell(1, 0).ch(), 'X');
    }

    #[test]
    fn copy_mode_selects_whole_lines_with_their_wrapped_rows() {
        let mut t = term(6, 4, b"");
        feed(&mut t, b"first\r\nabcdefghij\r\nlast\r\nend");
        // The first line is in the scrollback; the cursor starts on "end".
        t.enter_copy_mode();
        t.copy_mode_move(-2, 0);
        t.copy_mode_toggle_lines();
        assert_eq!(t.get_selection_text(), "abcdefghij");
        let s = t.selection.unwrap();
        assert_eq!((s.anchor_row, s.anchor_col, s.end_row, s.end_col), (0, 0, 1, 5));
        t.copy_mode_move(1, 0);
        assert_eq!(t.get_selection_text(), "abcdefghij\nlast");
        // Upwards from the line where the selection started
        t.copy_mode_move(-3, 0);
        assert_eq!(t.get_selection_text(), "first\nabcdefghij");
        t.copy_mode_toggle_selection(false);
        assert!(t.copy_mode.unwrap().selecting && t.get_selection_text() != "first\nabcdefghij");
        t.copy_mode_toggle_lines();
        t.copy_mode_toggle_lines();
        assert!(t.selection.is_none());
        // Resizing keeps every line of a selection made upwards.
        t.copy_mode_goto_bottom();
        t.copy_mode_toggle_lines();
        t.copy_mode_move(-2, 0);
        for cols in [20, 6] {
            t.resize(cols, 4);
            assert_eq!(t.get_selection_text(), "abcdefghij\nlast\nend", "{cols} columns");
        }
        t.copy_mode_toggle_lines();
        // Ends outside the view: only the highlight is clipped.
        t.copy_mode_goto_top();
        t.copy_mode_toggle_lines();
        t.copy_mode_goto_bottom();
        assert_eq!(t.get_selection_text(), "first\nabcdefghij\nlast\nend");
        assert_eq!(t.selection.unwrap().anchor_row, 0);
    }

    #[test]
    fn copy_mode_finds_characters_in_the_line() {
        let mut t = term(8, 4, b"");
        feed(&mut t, "a.b.c日本x.y\r\n....".as_bytes());
        t.enter_copy_mode();
        t.copy_mode_goto_top();
        let at = |t: &Terminal| t.copy_mode.map(|cm| (cm.cursor_row, cm.cursor_col)).unwrap();
        let find = |ch, forward, till| CopyFind { ch, forward, till };
        t.copy_mode_find(find('.', true, false), false);
        assert_eq!(at(&t), (0, 1));
        t.copy_mode_find_again(false);
        assert_eq!(at(&t), (0, 3));
        // Across the wrap, but not into the next line
        t.copy_mode_find_again(false);
        let third = at(&t);
        assert_eq!(third.0, 1);
        t.copy_mode_find_again(false);
        assert_eq!(at(&t), third);
        t.copy_mode_find_again(true);
        assert_eq!(at(&t), (0, 3));
        t.copy_mode_find(find('本', true, true), false);
        assert_eq!(at(&t), (0, 5));
        // t stops before the character and its repetition passes it.
        t.copy_mode_goto_top();
        t.copy_mode_find(find('.', true, true), false);
        assert_eq!(at(&t), (0, 0));
        t.copy_mode_find_again(false);
        assert_eq!(at(&t), (0, 2));
        t.copy_mode_find(find('a', false, true), false);
        assert_eq!(at(&t), (0, 1));
        t.copy_mode_find(find('z', true, false), false);
        assert_eq!(at(&t), (0, 1));
    }

    #[test]
    fn a_click_in_the_command_line_becomes_cursor_keys() {
        let keys = |t: &Terminal, row, col| t.prompt_click_keys(row, col).map(|k| {
            let n = k.len() as i32 / 3;
            if k.starts_with("\x1b[C") || k.starts_with("\x1bOC") { n } else { -n }
        });
        let mut t = term(20, 5, b"");
        feed(&mut t, "above\r\n\x1b]133;A\x07日$ \x1b]133;B\x07ls 日本 ab".as_bytes());
        // The cursor is at column 14, after the text.
        for (col, expected) in [(14, None), (19, None), (13, Some(-1)), (12, Some(-2)), (9, Some(-4)), (10, Some(-4)),
            (7, Some(-5)), (4, Some(-8)), (0, Some(-8))]
        {
            assert_eq!(keys(&t, 1, col), expected, "column {col}");
        }
        assert_eq!(keys(&t, 0, 2), None, "above the prompt");
        assert_eq!(keys(&t, 2, 2), None, "below the command line");
        // To the right, stopping after the last character
        feed(&mut t, b"\x1b[2;5H");
        for (col, expected) in [(4, None), (5, Some(1)), (8, Some(3)), (14, Some(8)), (19, Some(8))] {
            assert_eq!(keys(&t, 1, col), expected, "column {col}");
        }
        feed(&mut t, b"\x1b[?1h");
        assert_eq!(t.prompt_click_keys(1, 5).unwrap(), "\x1bOC");
        // The command runs.
        feed(&mut t, b"\x1b]133;C\x07");
        assert_eq!(keys(&t, 1, 5), None);

        // Over a wrap, also after the width changed, and not into a right prompt
        let mut t = term(10, 5, b"");
        feed(&mut t, b"\x1b]133;A\x07$ \x1b]133;B\x07echo abcdefgh");
        assert_eq!(keys(&t, 0, 2), Some(-13));
        t.resize(8, 5);
        assert_eq!(keys(&t, 0, 2), Some(-13));
        let mut t = term(30, 5, b"");
        feed(&mut t, b"\x1b]133;A\x07$ \x1b]133;B\x07ls a b\x1b[27G~/x\x1b[3G");
        assert_eq!(keys(&t, 0, 28), Some(6));
        let mut t = term(10, 5, b"");
        feed(&mut t, b"\x1b]133;A\x07$ \x1b]133;B\x07a    bcdefgh\x1b[1;3H");
        assert_eq!(keys(&t, 1, 1), Some(9), "a gap in a wrapped line");
    }

    #[test]
    fn a_shell_that_asks_for_click_events_gets_the_position() {
        let mut t = term(20, 4, b"");
        feed(&mut t, b"one\r\ntwo\r\n\x1b]133;A;click_events=1\x07$ ls");
        assert_eq!(t.prompt_click_keys(2, 3).unwrap(), "\x1b[<0;4;3M");
        assert_eq!(t.prompt_click_keys(1, 3), None);
        feed(&mut t, b"\r\x1b]133;A;click_events=2\x07$ ls\r\n\x1b]133;A;k=s\x07> ");
        assert_eq!(t.prompt_click_keys(2, 3).unwrap(), "\x1b[<0;4;1M");
        assert_eq!(t.prompt_click_keys(3, 0).unwrap(), "\x1b[<0;1;2M");
        feed(&mut t, b"\x1b[?1049h");
        assert_eq!(t.prompt_click_keys(3, 0), None);
    }

    #[test]
    fn current_match_rows_follow_the_view() {
        let mut t = Terminal::test_with_scrollback(10, 4, 100);
        t.process_output(b"one\r\n2\r\n3\r\n4\r\n5\r\n6\r\nxxxxxxxxabcd");
        let mut rows = |query: &str| {
            t.start_search();
            t.append_search_text(query);
            t.execute_search();
            while t.search_pending() { t.advance_search(); }
            t.scroll_to_current_match();
            let found = t.current_match_rows();
            t.search = None;
            found
        };
        assert_eq!(rows("abcd"), Some((2, 3)), "a wrapped match");
        assert_eq!(rows("one"), Some((0, 0)));
        assert_eq!(rows("none"), None);
    }

    #[test]
    fn shortened_lines_do_not_run_on_into_the_next() {
        for (data, text) in [
            ("foobarbazqux\x1b[Hfoo\x1b[7X\r\n\x1b[Knext", "foo\nnext"),
            ("foobarbazqux\x1b[Hfoo\x1b[7P\r\n\x1b[Knext", "foo\nnext"),
            ("foobarbazqux\x1b[H\x1b[10@foo\r\n\x1b[Knext", "foo\nnext"),
            // Changes that leave text at the edge keep the line together.
            ("foobarbazqux\x1b[1;4H\x1b[2X", "foo  rbazqux"),
            ("foobarbazqux\x1b[1;4H\x1b[@_", "foo_barbazux"),
            ("abcdefgh ijklm\x1b[1;4H\x1b[@X\r\n\x1b[Kijklm", "abcXdefgh ijklm"),
            // Half of a wide character at the edge is padding, not a space.
            ("あいうえおかき\x1b[H\x1b[@X\r\n\x1b[Kおかき", "Xあいうえおかき"),
        ] {
            let mut term = Terminal::test_with_scrollback(10, 5, 100);
            term.process_output(data.as_bytes());
            assert_eq!(term.history_text().trim_end(), text, "{data:?}");
        }
    }

    #[test]
    fn history_text_has_every_line_without_soft_wraps() {
        let mut t = term(6, 3, b"");
        feed(&mut t, "一行目\r\n\r\nabcdefghij\r\n  x\r\n$ \r\n".as_bytes());
        assert!(t.grid.scrollback_len() > 0);
        t.scroll_back(1);
        assert_eq!(t.history_text(), "一行目\n\nabcdefghij\n  x\n$\n");
    }

    #[test]
    fn clearing_the_history_keeps_the_screen_and_resets_the_view() {
        let mut t = term(10, 4, b"");
        for i in 0..16 { feed(&mut t, format!("line {i}\r\n").as_bytes()); }
        let screen = |t: &Terminal| (0..4).map(|r| t.grid.cell(r, 5).grapheme.to_string()).collect::<Vec<_>>();
        let before = screen(&t);
        assert_eq!(t.scroll_position(), None);
        t.scroll_back(13);
        assert_eq!(t.scroll_position(), Some((0.0, 4.0 / 17.0)));
        assert!(t.clear_history());
        assert_eq!((t.scroll_offset, t.grid.scrollback_len(), t.scroll_position()), (0, 0, None));
        assert_eq!(screen(&t), before);
        assert!(!t.clear_history());
        // A full-screen application keeps the history of the shell below it.
        feed(&mut t, b"\n\n\n\n\x1b[?1049h");
        assert!(!t.clear_history());
        feed(&mut t, b"\x1b[?1049l");
        assert!(t.clear_history());
    }

    #[test]
    fn finished_commands_carry_their_text_time_and_result() {
        let run = |bytes: &str| {
            let mut t = term(30, 4, b"");
            t.grid.report_commands = Some(std::time::Duration::ZERO);
            feed(&mut t, bytes.as_bytes());
            let done = std::mem::take(&mut t.grid.shell.finished);
            (t, done)
        };
        let (mut t, done) = run("\x1b]133;A\x07日 $ \x1b]133;B\x07make 全部\r\n\x1b]133;C\x07out\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ ");
        assert_eq!((done[0].command.as_str(), done[0].exit_code), ("make 全部", Some(2)));
        for (seconds, body) in [(59, "make (59 s)"), (83, "make (1 min 23 s)"), (7500, "make (2 h 5 min)")] {
            t.notify_command(grid::FinishedCommand { command: "make".into(), time: std::time::Duration::from_secs(seconds), exit_code: Some(2) });
            let last = t.notifications.back().unwrap();
            assert_eq!((last.title.as_str(), last.body.as_str()), ("Command failed (2)", body));
        }
        // The shell can report the command itself.
        let (mut t, done) = run("$ \x1b]133;B\x07x\r\n\x1b]133;C;cmdline_url=sleep%2010%0Als\x07\x1b]133;D;0\x07");
        assert_eq!(done[0].command, "sleep 10");
        t.notify_command(grid::FinishedCommand { command: String::new(), time: std::time::Duration::from_secs(5), exit_code: Some(0) });
        let last = t.notifications.back().unwrap();
        assert_eq!((last.title.as_str(), last.body.as_str()), ("Command finished", "5 s"));
        // An empty prompt and a second D report nothing.
        assert!(run("\x1b]133;A\x07$ \x1b]133;B\x07\r\n\x1b]133;D\x07").1.is_empty());
        // Typed ahead, two commands finish at once.
        let one = |name: &str, code: i32| format!("\x1b]133;B\x07{name}\r\n\x1b]133;C\x07\x1b]133;D;{code}\x07");
        let done = run(&(one("make", 1) + &one("ls", 0))).1;
        assert_eq!(done.iter().map(|d| (d.command.as_str(), d.exit_code)).collect::<Vec<_>>(), [("make", Some(1)), ("ls", Some(0))]);
        // A prompt at the right edge is not part of the command.
        for (typed, command) in [("make  a", "make  a"), ("echo   a", "echo   a")] {
            assert_eq!(run(&one(&format!("{typed}\x1b[24G~/src\x1b[3G"), 0)).1[0].command, command);
            assert_eq!(run(&one(typed, 0)).1[0].command, command);
        }
        // Short commands are not kept, also after `reset`.
        let mut t = term(30, 4, b"");
        t.grid.report_commands = Some(std::time::Duration::from_secs(5));
        feed(&mut t, b"\x1bc");
        assert_eq!(t.grid.report_commands, Some(std::time::Duration::from_secs(5)));
        feed(&mut t, one("ls", 0).as_bytes());
        assert!(t.grid.shell.finished.is_empty());
    }

    #[test]
    fn hints_follow_wraps_wide_characters_and_links() {
        let mut t = term(12, 6, "日本 src/a/long.rs\r\n\x1b]8;;https://x.y/z\x1b\\link\x1b]8;;\x1b\\ 54321\r\n/a/b".as_bytes());
        let targets = t.visible_targets();
        let found: Vec<_> = targets.iter().map(|t| (t.text.as_str(), t.spans.as_slice())).collect();
        assert_eq!(found, [
            ("src/a/long.rs", &[(0, 5, 12), (1, 0, 6)][..]),
            ("https://x.y/z", &[(2, 0, 4)]), ("54321", &[(2, 5, 10)]), ("/a/b", &[(3, 0, 4)]),
        ]);
        assert_eq!(t.visible_urls(), ["https://x.y/z"]);
        // The part above the view has no cells to mark.
        t.resize(12, 3);
        let first = &t.visible_targets()[0];
        assert_eq!((first.text.as_str(), first.spans.as_slice()), ("src/a/long.rs", &[(0, 0, 6)][..]));
    }

    #[test]
    fn foot_urls_and_word_selection() {
        let t = term(11, 7, b"https://abc.def https://abc.def\r\n\x1b]8;;file:///tmp/a\x07https://text\x1b]8;;\x07");
        assert_eq!(t.visible_urls(), ["https://abc.def", "file:///tmp/a"]);
        let mut clipped = term(10, 2, b"https://example.com/abc");
        assert_eq!(clipped.visible_urls(), ["https://example.com/abc"]);
        clipped.scroll_back(1);
        assert_eq!(clipped.visible_urls(), ["https://example.com/abc"]);
        let mut t = term(8, 4, "\"/tmp/日本 語\"".as_bytes());
        t.select_word(0, 6, "/", false);
        assert_eq!(t.get_selection_text(), "日本");
        t.select_word(1, 2, "/", true);
        assert_eq!(t.get_selection_text(), "/tmp/日本 語");
    }

    #[test]
    fn dec_cursor_and_alternate_slots() {
        for data in [b"1234567890\x1b7\x1b[H\x1b8x".as_slice(), b"1234567890\x1b[?1049hx\x1b[?1049la"] {
            let t = term(10, 5, data);
            assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 1));
        }
        let t = term(10, 5, b"1234567890\x1b[?1049h\x1b7\x1b[?1049l\x1b[H\x1b[?1049h\x1b8x");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 1));
        let mut t = term(10, 5, b"\x1b[2;4H\x1b[?1049h");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 3));
        feed(&mut t, b"\x1b[3;4H\x1b7\x1b[?1049l\x1b[?1049h\x1b8");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (2, 3));
    }

    #[test]
    fn dec_slots_follow_width_changes_and_reset() {
        let mut t = term(10, 4, b"1234567890\x1b7\x1b[H");
        t.grid.resize(14, 4);
        feed(&mut t, b"\x1b8x");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 11));
        feed(&mut t, b"\x1b[?1047h\x1b[2;4H\x1b(0\x1b7\x1b[?1047l\x1b[?1047h\x1b8x");
        assert_eq!(t.grid.cell(1, 3).ch(), '│');
        feed(&mut t, b"\x1b[?1047l\x1b[?1049h\x1b[?1049h\x1b8");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 3));
        feed(&mut t, b"\x1bc\x1b[?1049h\x1b8x");
        assert_eq!(t.grid.cell(0, 0).ch(), 'x');
    }

    #[test]
    fn balanced_auto_links_and_explicit_links() {
        let t = term(12, 5, b"(https://example.org/a(b)).");
        assert_eq!(t.detect_url_at(1, 1).as_deref(), Some("https://example.org/a(b)"));
        assert_eq!(t.detect_url_at(2, 1), None);
        let t = term(50, 2, b"https://[::1]:80/a?q=2! \x1b]8;;https://a/).\x07X");
        assert_eq!(t.detect_url_at(0, 5).as_deref(), Some("https://[::1]:80/a?q=2"));
        assert_eq!(t.detect_url_at(0, 24).as_deref(), Some("https://a/)."));
        let t = term(22, 2, "https://a/日。".as_bytes());
        assert_eq!(t.detect_url_at(0, 11).as_deref(), Some("https://a/日"));
    }

    #[test]
    fn edge_drag_keeps_offscreen_anchor_and_stops() {
        use crate::input::pointer::Drag;
        use std::time::{Instant, Duration};
        let mut t = term(5, 3, b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let now = Instant::now();
        let mut d = Drag::new(&t, 2, 3, false);
        d.motion(0, 0, true, now);
        d.update(&mut t, now);
        assert_eq!(t.scroll_offset, 0);
        for n in 1..=3 {
            d.update(&mut t, now + Duration::from_secs(n));
        }
        assert!(d.deadline().is_none());
        assert_eq!(t.scroll_offset, 2);
        assert_eq!(t.get_selection_text(), "one\ntwo\nthree\nfour\nfive");
        d.motion(2, 1, true, now);
        d.update(&mut t, now + Duration::from_secs(1));
        assert_eq!(t.scroll_offset, 1);
        d.motion(1, 1, true, now);
        assert!(d.deadline().is_none());
        t.clear_selection();
        assert!(!d.valid(&t));
    }

    #[test]
    fn combining_space_survives_copy_search_and_reflow() {
        let mut t = term(10, 3, "ab \u{361}c".as_bytes());
        t.grid.resize(3, 4);
        assert_eq!(t.range_text(0, 0, 0, 1, 1, false), "ab \u{361}c");
        t.start_search();
        t.append_search_text(" \u{361}");
        t.execute_search();
        assert_eq!(t.search.unwrap().matches, [(0, 2, 0, 3)]);
    }

    #[test]
    fn paste_byte_sequences() {
        assert_eq!(paste_payload("a\r\nb\nc\rd", false), "a\rb\rc\rd");
        assert_eq!(paste_payload("a\r\nb\nc\x03\x1b\u{9b}", true), "\x1b[200~a\r\nb\nc   \x1b[201~");
        for ch in ('\0'..='\u{9f}').filter(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')) {
            let text = format!("日{ch}本\t語");
            assert_eq!(paste_payload(&text, false), "日 本\t語");
            assert_eq!(paste_payload(&text, true), "\x1b[200~日 本\t語\x1b[201~");
        }
        assert!(matches!(paste_payload("plain\t日本", false), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn search_paste_is_local_single_line_text() {
        let mut t = term(10, 2, b"hello");
        t.start_search();
        t.set_clipboard("日\r\n本\tnN\x1b");
        t.paste_clipboard(false, true, None).unwrap();
        assert_eq!(t.search.unwrap().query, "日 本 nN");
    }

    fn row_text(term: &Terminal, row: usize) -> String {
        (0..term.grid.cols()).map(|col| term.grid.cell(row, col).ch()).collect()
    }

    /// Every wide head must be followed by its continuation and vice versa.
    fn assert_wide_pairs(term: &Terminal, row: usize) {
        let cols = term.grid.cols();
        for col in 0..cols {
            match term.grid.cell(row, col).width {
                2 => assert!(col + 1 < cols && term.grid.cell(row, col + 1).width == 0,
                    "orphan head at {col}"),
                0 => assert!(col > 0 && term.grid.cell(row, col - 1).width == 2,
                    "orphan continuation at {col}"),
                _ => {}
            }
        }
    }

    #[test]
    fn pending_wrap_does_not_leak_into_cursor_motion_or_erase() {
        // Vertical motion and LF keep the column instead of wrapping on the next print.
        for motion in [&b"\x1b[B"[..], b"\n"] {
            let t = term(8, 4, &[b"ABCDEFGH", motion, b"X"].concat());
            assert_eq!(row_text(&t, 1), "       X", "{motion:?}");
            assert_eq!(row_text(&t, 2), "        ", "{motion:?}");
            assert!(!t.grid.is_line_wrapped(1));
        }
        let t = term(8, 4, b"ABCDEFGH\x1b[2B\x1b[AX");
        assert_eq!(row_text(&t, 1), "       X");
        // BS and CUB count from the last column, as in xterm.
        assert_eq!(row_text(&term(8, 4, b"ABCDEFGH\x08X"), 0), "ABCDEFXH");
        assert_eq!(row_text(&term(8, 4, b"ABCDEFGH\x1b[DX"), 0), "ABCDEFXH");
        // EL, ECH and DCH act on the last column.
        for erase in [&b"\x1b[K"[..], b"\x1b[X", b"\x1b[P"] {
            assert_eq!(row_text(&term(8, 4, &[b"ABCDEFGH", erase].concat()), 0), "ABCDEFG ",
                "{erase:?}");
        }
        // A plain print still wraps.
        let t = term(8, 4, b"ABCDEFGHX");
        assert_eq!(row_text(&t, 1), "X       ");
        assert!(t.grid.is_line_wrapped(0));
    }

    #[test]
    fn insert_and_delete_chars_keep_wide_pairs_intact() {
        let t = term(8, 2, "あい\x1b[1G\x1b[@".as_bytes());
        assert_wide_pairs(&t, 0);
        assert_eq!(t.grid.cell(0, 1).ch(), 'あ');
        assert_eq!(t.grid.cell(0, 3).ch(), 'い');

        // Inserting inside a wide character drops it without orphans.
        let t = term(8, 2, "あい\x1b[2G\x1b[@".as_bytes());
        assert_wide_pairs(&t, 0);
        assert_eq!(t.grid.cell(0, 3).ch(), 'い');
        let t = term(8, 2, "あい\x1b[2G\x1b[4hXY".as_bytes());
        assert_wide_pairs(&t, 0);
        assert_eq!(&row_text(&t, 0)[..3], " XY");

        // IRM inserts before a wide character the same way.
        let t = term(8, 2, "あい\x1b[1G\x1b[4hZ".as_bytes());
        assert_wide_pairs(&t, 0);
        assert_eq!(row_text(&t, 0).chars().next(), Some('Z'));

        let t = term(8, 2, "zあb\x1b[2G\x1b[P".as_bytes());
        assert_wide_pairs(&t, 0);
        assert_eq!(t.grid.cell(0, 0).ch(), 'z');
        assert_eq!(t.grid.cell(0, 2).ch(), 'b');
        let t = term(8, 2, "zあb\x1b[2G\x1b[PQ".as_bytes());
        assert_eq!(t.grid.cell(0, 0).ch(), 'z');
        assert_eq!(t.grid.cell(0, 1).ch(), 'Q');
    }

    #[test]
    fn ed3_clears_scrollback_but_not_the_screen() {
        let mut t = term(8, 3, b"1\r\n2\r\n3\r\n4\r\n5");
        assert_eq!(t.grid.scrollback_len(), 2);
        t.scroll_offset = 2;
        feed(&mut t, b"\x1b[3J");
        assert_eq!(t.grid.scrollback_len(), 0);
        assert_eq!(t.scroll_offset, 0);
        assert_eq!(t.grid.cell(0, 0).ch(), '3');
        assert_eq!(t.grid.cell(2, 0).ch(), '5');
    }

    #[test]
    fn x10_tracking_is_distinct_from_normal_and_drag_tracking() {
        let mut t = term(10, 4, b"\x1b[?1003;1006h");
        t.grid.output_changed = false;
        for mode in [9, 1000, 1002, 1003, 9] {
            feed(&mut t, format!("\x1b[?{mode}h").as_bytes());
            for m in [9, 1000, 1002, 1003] {
                assert_eq!(t.grid.is_mode_set(m), Some(m == mode));
            }
            assert_eq!(t.grid.is_mode_set(1006), Some(true));
        }
        feed(&mut t, b"\x1b[?9l");
        assert!(!t.mouse_mode_enabled());
        assert!(!t.grid.output_changed);
    }

    #[test]
    fn restarting_mouse_tracking_reports_the_first_position_again() {
        let mut t = term(10, 4, b"\x1b[?1003h");
        for sequence in [b"\x1b[?1003l\x1b[?1003h".as_slice(), b"\x1b[?1006h", b"\x1b[?1006l", b"\x1b[?1015h"] {
            assert!(t.motion_report_changed((2, 1, 35)));
            assert!(!t.motion_report_changed((2, 1, 35)));
            feed(&mut t, sequence);
        }
        assert!(t.motion_report_changed((2, 1, 35)));
    }

    #[test]
    fn mouse_positions_a_format_cannot_express_are_not_reported() {
        use std::io::{Read, Seek};
        let mut sink = tempfile::tempfile().unwrap();
        let mut t = term(10, 4, b"\x1b[?1000h");
        t.pty = Pty::with_sink(sink.try_clone().unwrap());
        for (mode, col, row, expected) in [
            (b"".as_slice(), 222, 2, b"\x1b[M \xff#".as_slice()),
            (b"", 223, 2, b""),
            (b"", 2, 223, b""),
            (b"\x1b[?1005h", 223, 2, "\x1b[M \u{100}#".as_bytes()),
            (b"", 2014, 2, "\x1b[M \u{7ff}#".as_bytes()),
            (b"", 2015, 2, b""),
            (b"\x1b[?1006h", 2015, 2, b"\x1b[<0;2016;3M"),
        ] {
            feed(&mut t, mode);
            sink.set_len(0).unwrap();
            sink.rewind().unwrap();
            assert_eq!(t.send_mouse_press(0, col, row, None).unwrap(), !expected.is_empty());
            let mut sent = Vec::new();
            sink.rewind().unwrap();
            sink.read_to_end(&mut sent).unwrap();
            assert_eq!(sent, expected, "{col},{row}");
        }
        // A drag that leaves the range still ends.
        for (mode, expected) in [(b"\x1b[?1006l".as_slice(), "\x1b[M#\u{7ff}#".as_bytes()), (b"\x1b[?1005l", b"\x1b[M#\xff#")] {
            feed(&mut t, mode);
            sink.set_len(0).unwrap();
            sink.rewind().unwrap();
            t.send_mouse_release(0, 3000, 2, None).unwrap();
            let mut sent = Vec::new();
            sink.rewind().unwrap();
            sink.read_to_end(&mut sent).unwrap();
            assert_eq!(sent, expected);
        }
    }

    #[test]
    fn motion_is_reported_once_per_cell() {
        let mut t = term(10, 4, b"\x1b[?1003h\x1b[?1006h");
        let reported: Vec<bool> = [(1, 1, 35), (1, 1, 35), (2, 1, 35), (2, 1, 35), (2, 1, 32)]
            .into_iter().map(|m| t.motion_report_changed(m)).collect();
        assert_eq!(reported, [true, false, true, false, true]);
        // A press or release starts a new motion sequence.
        t.send_mouse_press(0, 2, 1, None).unwrap();
        assert!(t.motion_report_changed((2, 1, 32)));
        t.send_mouse_release(0, 2, 1, None).unwrap();
        assert!(t.motion_report_changed((2, 1, 32)));
        // SGR-Pixels starts a new sequence even for numerically identical coordinates.
        feed(&mut t, b"\x1b[?1016h");
        assert!(t.motion_report_changed((2, 1, 32)));
        assert!(!t.motion_report_changed((2, 1, 32)));
        assert!(t.motion_report_changed((3, 1, 32)));
        assert!(t.motion_report_changed((3, 1, 36)));
    }

    #[test]
    fn selection_change_dirties_only_rows_whose_highlight_changed() {
        let mut t = term(10, 8, b"");
        let dirty_rows = |t: &Terminal| t.grid.dirty_row_indices().collect::<Vec<_>>();
        t.selection = Some(Selection { anchor_row: 1, anchor_col: 2, end_row: 5, end_col: 3, block: false });
        t.invalidate_highlights(true);
        t.clear_dirty();
        // Extending the end within its row redraws that row only.
        t.selection = Some(Selection { anchor_row: 1, anchor_col: 2, end_row: 5, end_col: 6, block: false });
        t.invalidate_highlights(true);
        assert_eq!(dirty_rows(&t), [5]);
        t.clear_dirty();
        // Moving the end up a row redraws both end rows.
        t.selection = Some(Selection { anchor_row: 1, anchor_col: 2, end_row: 4, end_col: 6, block: false });
        t.invalidate_highlights(true);
        assert_eq!(dirty_rows(&t), [4, 5]);
        t.clear_dirty();
        t.selection = None;
        t.invalidate_highlights(true);
        assert_eq!(dirty_rows(&t), [1, 2, 3, 4]);
    }

    #[test]
    fn placing_an_image_redraws_the_rows_it_covers() {
        let mut t = term(8, 4, b"\x1b[2;3H");
        t.clear_dirty();
        feed(&mut t, SIXEL);
        assert!(t.grid.is_row_dirty(1), "the image's row was not redrawn");
        assert!(!t.grid.is_row_dirty(3));
    }

    #[test]
    fn smaller_font_keeps_text_below_pixels() {
        let mut t = term(20, 6, b"\x1bP0;1q\"1;1;16;32#1~\x1b\\after");
        t.resize(40, 12);
        t.set_cell_size(4, 8);
        let p = &t.grid.image_placements[0];
        let bottom = p.row * 8 + p.draw_size(4., 8.).1 as u64;
        let text_y = t.grid.cursor_row as u64 * 8;
        assert!(bottom <= text_y, "bottom {bottom} text {text_y}");
        assert_eq!((p.width_cells, p.height_cells), (4, 4));
        assert!(row_text(&t, 4).starts_with("after"));
        t.resize_with_cells(20, 6, 8, 16);
        assert_eq!(t.grid.cursor_row, 2);
        assert!(row_text(&t, 2).starts_with("after"));
    }

    #[test]
    fn sixel_can_follow_kitty_on_the_same_row() {
        let mut t = term(20, 12, b"\x1b_Ga=T,i=4,f=24,s=1,v=1,r=2,c=2,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1bP0;1q\"1;1;16;32#1~\x1b\\after");
        for (w, h, text_row) in [(8, 16, 3), (4, 8, 5), (8, 16, 3)] {
            t.resize_with_cells(20, 12, w, h);
            let images = &t.grid.image_placements;
            assert_eq!((images[0].row, images[0].col), (0, 0));
            assert_eq!((images[1].row, images[1].col), (1, 2));
            assert!(row_text(&t, text_row).starts_with("after"));
        }
    }

    #[test]
    fn font_changes_reflow_both_image_formats_without_drift() {
        let mut t = term(20, 12, b"abcdefghij\r\n\x1b_Ga=T,i=4,f=24,s=1,v=1,r=2,c=2,q=2;/wAA\x1b\\");
        feed(&mut t, b"\r\n\x1bP0;1q\"1;1;16;32#1~\x1b\\after");
        for _ in 0..3 {
            t.resize_with_cells(8, 16, 4, 8);
            let images = &t.grid.image_placements;
            assert_eq!((images[0].row, images[0].height_cells), (2, 2));
            assert_eq!((images[1].row, images[1].height_cells), (4, 4));
            assert!(row_text(&t, 8).starts_with("after"));
            t.resize_with_cells(20, 12, 8, 16);
            assert_eq!(t.grid.cursor_row, 5);
            assert!(row_text(&t, 5).starts_with("after"));
        }
        feed(&mut t, b"\x1b[?1049h");
        t.resize_with_cells(20, 12, 4, 8);
        feed(&mut t, b"\x1b[?1049l");
        assert!(row_text(&t, 7).starts_with("after"));
    }

    #[test]
    fn partial_eviction_keeps_visible_pixels() {
        let mut t = term(12, 5, b"");
        t.grid = Grid::with_scrollback(12, 5, 0);
        feed(&mut t, b"\x1bP0;1q\"1;1;16;48#1~\x1b\\abcdefgh");
        assert_eq!(t.grid.image_placements[0].height_cells, 3);
        t.resize(4, 4);
        assert_eq!(t.grid.image_placements.len(), 1);
        assert_eq!(t.grid.scrollback_total() - t.grid.image_placements[0].row, 1);
        t.resize_with_cells(12, 10, 4, 8);
        assert_eq!(t.grid.image_placements[0].height_cells, 6);
        assert!(row_text(&t, 5).starts_with("abcdefgh"));
    }

    #[test]
    fn unfinished_banner_commands_do_not_consume_the_login_prompt() {
        for tail in ["\x1b]0;ti", "\x1bPq#1", "\x1b[3"] {
            let mut t = term(20, 4, b"");
            t.show_issue(&format!("Welcome{tail}"));
            feed(&mut t, b"\xffhost login: ");
            assert!(row_text(&t, 1).starts_with("�host login: "), "{tail:?}");
            assert!(t.dcs_handler.is_none());
        }
    }

    #[test]
    fn inline_images_resolve_pending_wrap_before_placement() {
        for image in [&b"\x1b_Ga=T,i=4,f=24,s=1,v=1,q=2;/wAA\x1b\\"[..], b"\x1bPq#1~\x1b\\"] {
            let mut t = term(4, 6, b"abcd");
            feed(&mut t, image);
            let p = &t.grid.image_placements[0];
            assert_eq!((p.row, p.col), (1, 0));
            assert!(t.grid.is_line_wrapped(0));
            let mut t = term(4, 6, b"abcd\x1b[?7l");
            feed(&mut t, image);
            let p = &t.grid.image_placements[0];
            assert_eq!((p.row, p.col), (0, 3));
        }
    }

    #[test]
    fn sixel_scroll_respects_the_status_row() {
        let mut t = term(10, 6, b"\x1b[6;1HSTATUS\x1b[2;5r\x1b[5;1H");
        feed(&mut t, b"\x1bPq#1~\x1b\\X");
        assert_eq!(t.grid.cursor_row, 4);
        assert_eq!(t.grid.image_placements[0].row, 3);
        assert!(row_text(&t, 5).starts_with("STATUS"));
        feed(&mut t, b"\x1b[6;8H\x1bPq#1~\x1b\\");
        assert_eq!(t.grid.cursor_row, 5);
        assert_eq!(t.grid.image_placements[0].row, 3);
    }

    #[test]
    fn inline_image_wraps_at_margin() {
        let mut t = term(12, 6, b"abcd\x1b_Ga=T,i=4,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        t.resize(4, 6);
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.col), (1, 0));
        t.resize(12, 6);
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.col), (0, 4));
    }

    #[test]
    fn resize_keeps_images_with_their_lines_and_relative_children() {
        let mut t = term(12, 8, b"abcdefghij\r\n\x1b_Ga=T,i=4,p=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=4,p=2,P=4,Q=1,H=2,V=1,q=2\x1b\\");
        feed(&mut t, b"\x1b[4;1H\x1bP0;1q#1~\x1b\\");
        let positions = |t: &Terminal| t.grid.image_placements.iter().map(|p| {
            assert!(t.images.contains(p.id));
            (p.row, p.col)
        }).collect::<Vec<_>>();
        assert_eq!(positions(&t), [(1, 0), (2, 2), (3, 0)]);
        t.resize(5, 8);
        assert_eq!(positions(&t), [(2, 0), (3, 2), (4, 0)]);
        t.resize(12, 8);
        assert_eq!(positions(&t), [(1, 0), (2, 2), (3, 0)]);
        t.resize(12, 3);
        assert_eq!(positions(&t), [(1, 0), (2, 2), (3, 0)]);
    }

    #[test]
    fn resize_drops_evicted_sixel_but_preserves_overlay_and_named_pixels() {
        let mut t = term(12, 4, b"");
        t.grid = Grid::with_scrollback(12, 4, 0);
        feed(&mut t, b"\x1bP0;1q#1~\x1b\\");
        let sixel = t.grid.image_placements[0].id;
        feed(&mut t, b"abcdefghij\r\n\x1b_Ga=T,i=4,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,i=5,f=24,s=1,v=1,q=2;AP8A\x1b\\");
        t.resize(4, 4);
        assert!(!t.images.contains(sixel));
        assert_eq!(t.grid.image_placements.len(), 1);
        let p = &t.grid.image_placements[0];
        // C=1 images are anchored to their line of text: the line below
        // "ij" after the reflow, which is absolute row 4 (screen row 3).
        assert_eq!((p.id, p.row, p.col), (4, 4, 0));
        assert_eq!(p.row - t.grid.scrollback_total(), 3);
        assert_eq!(row_text(&t, 2).trim_end(), "ij");
        feed(&mut t, b"\x1b_Ga=p,i=5,q=2\x1b\\");
        assert!(t.grid.references_image(5));
    }

    #[test]
    fn resize_preserves_main_screen_images_until_replaced() {
        let place = b"\x1b_Ga=T,i=4,f=24,s=1,v=1,q=2;/wAA\x1b\\";
        let mut t = term(20, 5, place);
        feed(&mut t, b"\x1b[?1049h\x1b_Ga=t,i=4,f=24,s=1,v=1,q=2;AP8A\x1b\\\x1b[?1049l");
        assert!(t.grid.image_placements.is_empty(), "replacing an image removes all its placements");
        feed(&mut t, place);
        feed(&mut t, b"\x1b[?1049h");
        t.resize(30, 6);
        feed(&mut t, b"\x1b[?1049l");
        assert_eq!(t.grid.image_placements.len(), 1);
        assert!(t.images.contains(4));
        feed(&mut t, b"\x1b[?1049h");
        feed(&mut t, b"\x1b_Ga=t,i=4,f=24,s=1,v=1,q=2;AP8A\x1b\\\x1b[?1049l");
        assert!(t.grid.image_placements.is_empty(), "replacement drops saved placements after resize");
    }

    #[test]
    fn cancelled_continuations_and_large_control_strings_release_storage() {
        for cancel in [0x18, 0x1a] {
            let mut t = term(8, 4, b"\x1b_Ga=t,i=4,f=24,s=2,v=1,q=2,m=1;/wAA\x1b\\");
            feed(&mut t, b"\x1b_Gm=0;AA");
            feed(&mut t, &[cancel]);
            assert!(t.kitty_decoder.is_none());
            feed(&mut t, b"\x1b]52;c;");
            for _ in 0..20 { feed(&mut t, &[b'A'; 4096]); }
            feed(&mut t, &[cancel]);
            assert!(t.apc_buffer.capacity() <= 65536);
        }
    }

    #[test]
    fn oversized_continuation_aborts_the_transfer() {
        let mut t = term(8, 4, b"\x1b_Ga=t,i=4,f=24,s=2,v=1,q=2,m=1;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Gm=0;");
        for _ in 0..=MAX_APC_BUFFER_SIZE / 4096 {
            feed(&mut t, &[b'A'; 4096]);
        }
        feed(&mut t, b"\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,i=7,f=24,s=1,v=1,q=2;AP8A\x1b\\");
        assert!(!t.images.contains(4));
        assert_eq!(t.images.get(7).unwrap().data, [0, 255, 0, 255]);
    }

    #[test]
    fn oversized_apc_is_dropped_not_truncated() {
        let mut t = term(20, 5, b"\x1b_Ga=T,i=3,f=32,s=1024,v=1024,q=2;");
        for _ in 0..(5 << 20) / 60000 {
            feed(&mut t, &[b'A'; 60000]);
        }
        feed(&mut t, b"\x1b\\");
        assert!(t.grid.image_placements.is_empty());
        assert!(t.images.get(3).is_none());
        assert!(t.apc_buffer.capacity() <= 65536);
    }

    #[test]
    fn evicted_images_cannot_reappear_when_their_id_is_reused() {
        let mut t = term(20, 5, b"");
        // A single batch can evict an image before placement sync runs.
        let mut batch = String::from("\x1b_Ga=T,i=1,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b[?1049h");
        for id in 2..=MAX_IMAGE_COUNT + 1 {
            batch.push_str(&format!("\x1b_Ga=t,i={id},f=24,s=1,v=1,q=2;/wAA\x1b\\"));
        }
        batch.push_str("\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;AP8A\x1b\\\x1b[?1049l");
        feed(&mut t, batch.as_bytes());
        assert!(t.images.contains(1));
        assert!(!t.grid.references_image(1));
    }

    #[test]
    fn image_placements_are_capped() {
        let mut t = term(20, 5, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=6000,C=1,q=2;\x1b\\\x1b[?1049h");
        for chunk in (1..=5000).collect::<Vec<_>>().chunks(1000) {
            let stream: String = chunk.iter().map(|p| format!("\x1b_Ga=p,i=1,p={p},U=1,q=2;\x1b\\")).collect();
            feed(&mut t, stream.as_bytes());
        }
        assert_eq!(t.grid.image_placements.len(), 4096);
        assert_eq!(t.grid.image_placements.last().unwrap().placement_id, 5000);
        feed(&mut t, b"\x1b[?1049l");
        assert_eq!(t.grid.image_placements.len(), 4096);
        assert!(t.grid.image_placements.iter().any(|p| p.placement_id == 5000));
    }

    #[test]
    fn double_click_selects_the_word_shown_in_history() {
        let mut t = term(10, 2, b"abc defgh\r\nx\r\nlongword");
        t.scroll_offset = 1;
        t.select_word(0, 5, "", false);
        let sel = t.selection.unwrap();
        assert_eq!((sel.anchor_col, sel.end_col), (4, 8));
    }

    #[test]
    fn scroll_edges_and_copy_pages_preserve_the_viewport() {
        let data = b"0\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9";
        let mut page = term(10, 5, data);
        let mut single = term(10, 5, data);
        page.grid.clear_dirty();
        assert!(!page.scroll_forward(2));
        assert!(!page.grid.has_dirty_rows());
        assert!(page.scroll_back(usize::MAX));
        page.grid.clear_dirty();
        assert!(!page.scroll_back(1));
        assert!(!page.grid.has_dirty_rows());
        assert!(page.scroll_forward(usize::MAX));
        for t in [&mut page, &mut single] {
            t.enter_copy_mode();
            t.copy_mode_move(-1, 0);
            t.copy_mode_toggle_selection(false);
        }
        for direction in [-1, 1] {
            for _ in 0..7 {
                if direction < 0 { page.copy_mode_page_up(); } else { page.copy_mode_page_down(); }
                for _ in 0..2 { single.copy_mode_move(direction, 0); }
                assert_eq!(page.scroll_offset, single.scroll_offset);
                assert!(page.selection == single.selection);
                assert!(page.copy_mode == single.copy_mode);
            }
        }
    }

    #[test]
    fn copy_motions_skip_continuations_and_cross_soft_wraps() {
        let mut t = term(5, 2, "日本語 xy\r\nnext".as_bytes());
        t.enter_copy_mode();
        t.copy_mode_goto_top();
        t.copy_mode_toggle_selection(false);
        t.copy_mode_glyph(true);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 2);
        t.copy_mode_glyph(true);
        assert_eq!(t.copy_mode.unwrap().cursor_row, 1);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 0);
        assert_eq!(t.get_selection_text(), "日本語");
        t.copy_mode_glyph(false);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 2);
        t.copy_mode_word(true);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 3);
        t.copy_mode_word(true);
        assert_eq!((t.scroll_offset, t.copy_mode.unwrap().cursor_col), (0, 0));
        t.copy_mode_word(false);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 3);
        t.copy_mode_word(false);
        assert_eq!((t.scroll_offset, t.copy_mode.unwrap().cursor_col), (1, 0));
        let mut t = term(4, 2, "ab日".as_bytes());
        t.enter_copy_mode();
        assert_eq!(t.copy_mode.unwrap().cursor_col, 2);
        t.copy_mode_glyph(true);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 2);
    }

    #[test]
    fn bracket_jump_skips_styled_pairs_and_maps_utf8_in_both_directions() {
        let mut t = term(12, 2, "(\r\n\x1b[32m(a)\x1b[m\r\n日(x)語)\r\nok".as_bytes());
        t.enter_copy_mode();
        t.copy_mode_goto_top();
        t.copy_mode_matching_bracket();
        assert_eq!(t.copy_mode.unwrap().cursor_col, 7);
        t.copy_mode_matching_bracket();
        assert_eq!((t.scroll_offset, t.copy_mode.unwrap().cursor_col), (2, 0));
    }

    #[test]
    fn matching_bracket_crosses_history_and_keeps_the_selection_anchor() {
        let mut t = term(10, 2, "(\r\n日(x)\r\nz)\r\nok".as_bytes());
        t.enter_copy_mode();
        t.copy_mode_goto_top();
        t.copy_mode_toggle_selection(false);
        t.copy_mode_matching_bracket();
        let cm = t.copy_mode.unwrap();
        assert_eq!((t.scroll_offset, cm.cursor_row, cm.cursor_col), (1, 1, 1));
        t.copy_mode_matching_bracket();
        assert_eq!((t.scroll_offset, t.copy_mode.unwrap().cursor_col), (2, 0));
        t.copy_mode_matching_bracket();
        t.copy_mode_yank();
        assert_eq!(t.clipboard.read().unwrap(), "(\n日(x)\nz)");
        let mut t = term(12, 2, "「日」(\r".as_bytes());
        t.enter_copy_mode();
        t.copy_mode_matching_bracket();
        assert_eq!(t.copy_mode.unwrap().cursor_col, 4);
        t.copy_mode_move(0, 2);
        t.copy_mode_matching_bracket();
        assert_eq!(t.copy_mode.unwrap().cursor_col, 6);
    }

    #[test]
    fn copy_mode_anchor_stays_on_its_line_while_scrolling() {
        let mut t = term(10, 4, b"0\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
        t.enter_copy_mode();
        t.copy_mode_move(-2, 0);
        t.copy_mode_toggle_selection(false);
        // One move reaches the top row, two more scroll the view.
        for _ in 0..3 {
            t.copy_mode_move(-1, 0);
        }
        assert_eq!(t.scroll_offset, 2);
        let sel = t.selection.unwrap();
        assert_eq!((sel.anchor_row, sel.end_row), (3, 0));
        assert_eq!(t.display_cell(sel.anchor_row, 0).ch(), '5');
        for _ in 0..4 {
            t.copy_mode_move(-1, 0);
        }
        assert_eq!(t.selection.unwrap().anchor_row, 3, "anchor clamps to the last visible row");
        t.copy_selection();
        assert_eq!(t.clipboard.read().unwrap(), "\n1\n2\n3\n4\n5");
        t.set_clipboard("reset");
        t.copy_mode_yank();
        // From column 1 of line "0" (the cursor) to the anchor on line "5".
        assert_eq!(t.clipboard.read().unwrap(), "\n1\n2\n3\n4\n5");
    }

    #[test]
    fn copy_search_keeps_a_failed_query_visible_for_correction() {
        for deferred in [false, true] {
            let mut t = term(10, 3, b"abc");
            t.enter_copy_mode();
            t.start_search();
            t.append_search_text("abcd");
            if deferred {
                t.begin_search(SearchAction::Submit);
                while t.search_pending() { t.advance_search(); }
            } else {
                crate::search_key(&mut t, xkbcommon::xkb::keysyms::KEY_Return, "", false, false);
            }
            assert_eq!(t.search.as_ref().and_then(|s| s.error), Some("No matches"));
            crate::search_key(&mut t, xkbcommon::xkb::keysyms::KEY_BackSpace, "", false, false);
            crate::search_key(&mut t, xkbcommon::xkb::keysyms::KEY_Return, "", false, false);
            while t.search_pending() { t.advance_search(); }
            assert!(t.search.is_none());
            assert_eq!(t.copy_mode.as_ref().unwrap().cursor_col, 0);
        }
    }

    #[test]
    fn copy_mode_search_moves_the_cursor_to_a_history_match() {
        let mut t = term(10, 3, b"abc\r\nfind me\r\nx\r\ny\r\nz");
        t.enter_copy_mode();
        t.start_search();
        t.search.as_mut().unwrap().query = "me".into();
        t.execute_search();
        t.scroll_to_current_match();
        t.copy_mode_goto_current_match();
        let cm = t.copy_mode.as_ref().unwrap();
        assert_eq!((cm.cursor_row, cm.cursor_col), (0, 5));
        assert_eq!(t.display_cell(0, 5).ch(), 'm');
    }

    #[test]
    fn cleared_copy_selection_cannot_yank_replacement_text() {
        let mut t = term(10, 3, b"OLD\r");
        t.set_clipboard("keep");
        t.enter_copy_mode();
        t.copy_mode_toggle_selection(false);
        t.copy_mode_move(0, 2);
        assert_eq!(t.get_selection_text(), "OLD");
        feed(&mut t, b"NEW");
        t.clear_selection();
        t.copy_mode_move(0, 1);
        assert!(t.selection.is_none());
        t.copy_mode_yank();
        assert_eq!(t.clipboard.read().unwrap(), "keep");
    }

    #[test]
    fn search_navigation_skips_expired_rows_and_keeps_highlight_indices() {
        let mut t = Terminal::test_with_scrollback(10, 2, 2);
        feed(&mut t, b"hit hit\r\nhit\r\nhit\r\nend");
        t.start_search();
        t.search.as_mut().unwrap().query = "hit".into();
        t.execute_search();
        t.search.as_mut().unwrap().prev_match();
        feed(&mut t, b"\r\nnext");
        let s = t.search.as_mut().unwrap();
        assert_eq!((s.matches.len(), s.current_match), (2, 1));
        s.next_match();
        t.scroll_to_current_match();
        assert_eq!(t.current_match_line(), Some((0, 0)));
        assert_eq!(t.current_search_match(), Some(t.get_search_matches_for_display_row(0)[0].2));
        t.search.as_mut().unwrap().prev_match();
        assert_eq!(t.current_match_line(), Some((1, 0)));
        feed(&mut t, b"\r\nlast\r\nmore");
        assert!(t.search.as_ref().unwrap().matches.is_empty());
        assert_eq!(t.current_search_match(), None);
    }

    #[test]
    fn search_matches_follow_lines_when_history_evicts() {
        let mut t = Terminal::test_with_scrollback(10, 2, 3);
        feed(&mut t, b"a\r\nneedle\r\nb\r\nc");
        t.start_search();
        t.search.as_mut().unwrap().query = "needle".into();
        t.execute_search();
        feed(&mut t, b"\r\nd\r\ne");
        t.scroll_to_current_match();
        assert_eq!(t.display_cell(0, 0).ch(), 'n');
        assert_eq!(t.get_search_matches_for_display_row(0).len(), 1);
        feed(&mut t, b"\r\nf\r\ng");
        t.scroll_offset = 0;
        t.scroll_to_current_match();
        assert_eq!(t.scroll_offset, 0, "an evicted match is not scrolled to");
    }

    #[test]
    fn rectangles_copy_the_same_columns_of_every_row() {
        let mut t = term(12, 4, "a1  one\r\nb2  日本\r\nc3\r\nd4  four wraps".as_bytes());
        // The bottom row wrapped, so the first row is in the history.
        assert_eq!(t.grid.scrollback_len(), 1);
        t.scroll_back(1);
        // Either pair of corners describes the same rectangle.
        for (anchor_row, anchor_col, end_row, end_col) in [(0, 4, 3, 6), (3, 6, 0, 4), (0, 6, 3, 4), (3, 4, 0, 6)] {
            t.selection = Some(Selection { anchor_row, anchor_col, end_row, end_col, block: true });
            // A wide character is taken whole and short rows stay as empty lines.
            assert_eq!(t.get_selection_text(), "one\n日本\n\nfou");
            assert_eq!([0, 1, 2, 3].map(|row| t.selection_cols(row)),
                [Some((4, 7)), Some((4, 8)), Some((4, 7)), Some((4, 7))]);
            let s = t.selection.unwrap();
            assert!(s.contains(1, 4) && !s.contains(1, 3) && !s.contains(1, 7) && !s.contains(4, 5));
        }
        // Rows outside the view keep their columns in both directions.
        t.scroll_forward(1);
        assert_eq!(t.selection_cols(0), Some((4, 8)));
        assert_eq!(t.get_selection_text(), "one\n日本\n\nfou");
        t.scroll_back(1);
        assert_eq!(t.get_selection_text(), "one\n日本\n\nfou");
        // A change of height keeps the rectangle, rewrapping the text drops it.
        t.resize(12, 5);
        assert_eq!(t.get_selection_text(), "one\n日本\n\nfou");
        t.resize(10, 5);
        assert!(t.selection.is_none());
    }

    #[test]
    fn rectangles_keep_their_columns_when_a_corner_leaves_the_history() {
        let mut t = Terminal::test_with_scrollback(12, 3, 4);
        for _ in 0..8 { feed(&mut t, b"abcdef\r\n"); }
        feed(&mut t, b"abcdef");
        t.enter_copy_mode();
        t.copy_mode_goto_top();
        t.copy_mode_move(0, 4);
        t.copy_mode_toggle_selection(true);
        t.copy_mode_goto_bottom();
        t.copy_mode_move(0, 5);
        assert_eq!(t.get_selection_text(), ["ef"; 7].join("\n"));
        for _ in 0..3 { feed(&mut t, b"\r\nabcdef"); }
        assert!(t.copy_mode.unwrap().anchor_row < t.oldest_history_line());
        for rows in [4, 5] {
            t.resize(12, rows);
            assert!(t.get_selection_text().lines().all(|line| line == "ef"), "{rows}: {}", t.get_selection_text());
            assert_eq!(t.selection_cols(0), Some((4, 6)));
        }
    }

    #[test]
    fn copy_mode_switches_between_text_and_a_rectangle() {
        let mut t = term(8, 3, b"abcdef\r\nghijkl\r\nmnopqr\r\nstuvwx\r\nyz0123");
        t.enter_copy_mode();
        t.copy_mode_goto_top();
        t.copy_mode_move(0, 3);
        t.copy_mode_toggle_selection(true);
        t.copy_mode_move(4, -2);
        assert_eq!(t.get_selection_text(), "bcd\nhij\nnop\ntuv\nz01");
        assert_eq!(t.selection_cols(0), Some((1, 4)));
        t.copy_mode_toggle_selection(false);
        assert_eq!(t.get_selection_text(), "def\nghijkl\nmnopqr\nstuvwx\nyz");
        t.copy_mode_toggle_selection(true);
        assert_eq!(t.get_selection_text(), "bcd\nhij\nnop\ntuv\nz01");
        t.copy_mode_toggle_selection(true);
        assert!(t.selection.is_none() && !t.copy_mode.unwrap().selecting);
    }

    #[test]
    fn entering_copy_mode_keeps_a_drag_beyond_the_viewport() {
        let mut t = term(10, 3, b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        t.selection = Some(Selection { anchor_row: 0, anchor_col: 0, end_row: 2, end_col: 3, block: false });
        t.scroll_back(1);
        assert_eq!(t.get_selection_text(), "three\nfour\nfive");
        t.enter_copy_mode();
        assert_eq!(t.get_selection_text(), "three\nfour\nfive");
    }

    #[test]
    fn resizing_in_copy_mode_preserves_both_the_cursor_and_an_older_selection() {
        let mut t = term(10, 3, b"first\r\nsecond\r\nthird");
        t.selection = Some(Selection { anchor_row: 0, anchor_col: 0, end_row: 1, end_col: 5, block: false });
        t.enter_copy_mode();
        t.copy_mode_move(0, -3);
        t.resize(4, 3);
        assert_eq!(t.get_selection_text(), "first\nsecond");
        let cm = t.copy_mode.unwrap();
        assert_eq!((cm.cursor_row, cm.cursor_col), (1, 2));
        assert!(!cm.selecting);
    }

    #[test]
    fn copy_mode_pages_in_a_single_row_pane() {
        let mut t = term(10, 1, b"one\r\ntwo");
        t.enter_copy_mode();
        t.copy_mode_page_up();
        assert_eq!(t.scroll_offset, 1);
        t.copy_mode_page_down();
        assert_eq!(t.scroll_offset, 0);
    }

    #[test]
    fn resize_preserves_a_retained_copy_mode_selection() {
        let mut t = term(10, 4, b"0\r\n1\r\n2\r\n3");
        t.enter_copy_mode();
        t.copy_mode_toggle_selection(false);
        t.resize(10, 2);
        let cm = t.copy_mode.as_ref().unwrap();
        assert!(cm.selecting);
        assert_eq!(cm.cursor_row, 1);
    }

    #[test]
    fn resize_keeps_queued_search_input_and_finishes_the_copy_jump() {
        let mut t = term(10, 3, b"hit hit");
        t.enter_copy_mode();
        t.start_search();
        t.append_search_text("hit");
        t.begin_search(SearchAction::Submit);
        t.navigate_search(false);
        t.resize(9, 3);
        while t.search_pending() { t.advance_search(); }
        assert!(t.search.is_none());
        assert_eq!(t.copy_mode.as_ref().unwrap().cursor_col, 4);
    }

    #[test]
    fn search_edits_redraw_content_only_when_removing_highlights() {
        let mut t = term(10, 3, b"hit");
        t.start_search();
        t.grid.clear_dirty();
        t.append_search_text("hit");
        t.invalidate_highlights(true);
        assert!(!t.grid.has_dirty_rows());
        t.execute_search();
        t.invalidate_highlights(true);
        t.grid.clear_dirty();
        crate::search_key(&mut t, xkbcommon::xkb::keysyms::KEY_BackSpace, "", false, false);
        t.invalidate_highlights(true);
        assert!(t.grid.has_dirty_rows());
        t.grid.clear_dirty();
        crate::search_key(&mut t, xkbcommon::xkb::keysyms::KEY_BackSpace, "", false, false);
        t.invalidate_highlights(true);
        assert!(!t.grid.has_dirty_rows());
    }

    #[test]
    fn reflow_keeps_view_and_search() {
        let mut t = term(8, 3, b"abcdef12\r\nsecond\r\nthird\r\nlast");
        t.scroll_back(1);
        t.start_search();
        t.search.as_mut().unwrap().query = "ef12".into();
        t.execute_search();
        t.resize(4, 3);
        assert_eq!(t.display_cell(0, 0).grapheme, "a");
        assert_eq!(t.current_match_line(), Some((1, 0)));
        t.resize(8, 3);
        assert_eq!(t.display_cell(0, 0).grapheme, "a");
        assert_eq!(t.current_match_line(), Some((0, 4)));
    }

    #[test]
    fn doubled_escape_osc_uses_bcon_osc_parser() {
        let mut t = term(20, 3, b"\x1b\x1b]2;");
        feed(&mut t, &[b'x'; 2000]);
        feed(&mut t, b"\x07ok");
        assert_eq!(t.grid.window_title.as_ref().map(String::len), Some(2000));
        assert_eq!(row_text(&t, 0).trim_end(), "ok");
    }

    #[test]
    fn kitty_stay_scrolls_but_sixel_display_stays_on_screen() {
        let mut t = term(8, 4, b"\x1b[?80h\x1bPq#1~\x1b\\\x1b[2;1Habcdefgh");
        feed(&mut t, b"\x1b_Ga=T,i=42,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 8));
        feed(&mut t, b"\x1b[1S");
        let placements = &t.grid.image_placements;
        assert!(placements[0].screen_fixed);
        assert_eq!((placements[1].row, placements[1].col), (1, 7));
        assert_eq!(t.grid.scrollback_total(), 1);
        // Delete at the new screen position. DECSDM is unaffected.
        feed(&mut t, b"\x1b_Ga=d,d=p,x=8,y=1;\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
        assert!(t.grid.image_placements[0].screen_fixed);
    }

    #[test]
    fn position_deletes_find_overlays_after_scrolling() {
        let mut t = term(40, 5, &b"\n".repeat(10));
        assert!(t.grid.scrollback_total() > 0);
        let place = b"\x1b[2;3H\x1b_Ga=T,i=5,C=1,c=4,r=2,f=24,s=1,v=1,q=2;/wAA\x1b\\";
        for delete in [&b"\x1b[3;4H\x1b_Ga=d,d=c;\x1b\\"[..], b"\x1b_Ga=d,d=p,x=4,y=3;\x1b\\",
                       b"\x1b_Ga=d,d=y,y=2;\x1b\\", b"\x1b_Ga=d,d=q,x=3,y=2,z=0;\x1b\\"] {
            feed(&mut t, place);
            assert_eq!(t.grid.image_placements.len(), 1);
            feed(&mut t, delete);
            assert!(t.grid.image_placements.is_empty(), "{}", String::from_utf8_lossy(delete));
        }
    }

    #[test]
    fn retained_previews_include_every_image_in_order() {
        let mut t = term(40, 24, b"\x1b[4;1H\x1b_Ga=T,i=5,C=1,c=6,r=4,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b[10;1H\x1b_Ga=T,i=6,C=1,c=6,r=4,f=24,s=1,v=1,q=2;AP8A\x1b\\");
        t.clear_dirty();
        t.dirty_image_ids.clear();
        t.grid.mark_dirty(20);
        let key = t.isolated_images(10., 20.).unwrap();
        assert_eq!(key.1.len(), 1);
        t.grid.image_placements.swap(0, 1);
        assert_ne!(t.isolated_images(10., 20.), Some(key));
        t.dirty_image_ids.insert(6);
        assert!(t.isolated_images(10., 20.).is_none());
        t.dirty_image_ids.clear();
        t.grid.mark_dirty(11);
        assert!(t.isolated_images(10., 20.).is_none());
    }

    #[test]
    fn pixel_offsets_stay_inside_the_requested_cells() {
        let area = |keys: &str| {
            let pixels = base64_simd::STANDARD.encode_to_string([9; 48]);
            let t = term(40, 10, format!("\x1b_Ga=T,i=1,f=24,s=4,v=4,q=2,{keys};{pixels}\x1b\\").as_bytes());
            let p = &t.grid.image_placements[0];
            let (y, width, height, _) = p.visible_region(10., 20.);
            (p.offset_x as f32, y, width, height)
        };
        assert_eq!(area("c=2,r=1,X=5,Y=6"), (5., 6., 15., 14.));
        assert_eq!(area("c=2,X=5,Y=6"), (5., 6., 15., 15.));
        assert_eq!(area("r=1,X=5,Y=6"), (5., 6., 14., 14.));
        assert_eq!(area("X=5,Y=6"), (5., 6., 4., 4.));
        // Offsets stay within a cell, also when the cells shrink.
        assert_eq!(area("c=4,r=2,X=50,Y=50"), (7., 15., 33., 25.));
        // Nothing of the image lies in this source rectangle.
        assert_eq!(area("x=4,c=5,r=3"), (0., 0., 0., 0.));
    }

    #[test]
    fn pixel_offsets_scale_with_the_font() {
        let pixels = base64_simd::STANDARD.encode_to_string([9; 48]);
        let mut t = term(40, 10, format!("\x1b_Ga=T,i=1,f=24,s=4,v=4,q=2,c=1,r=1,X=9,Y=10;{pixels}\x1b\\").as_bytes());
        t.process_output(b"\x1b[?1049h");
        t.set_cell_size(6, 12);
        t.process_output(b"\x1b[?1049l");
        let p = &t.grid.image_placements[0];
        assert_eq!((p.offset_x, p.offset_y), (5, 8));
    }

    #[test]
    fn animation_replies_match_kitty() {
        let mut t = term(8, 4, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;AAAA\x1b\\");
        let mut reply = |command: &str| {
            feed(&mut t, format!("\x1b_G{command}\x1b\\").as_bytes());
            std::mem::take(&mut *t.kitty_replies.borrow_mut()).concat()
        };
        assert_eq!(reply("a=f,i=1,r=5,f=24,s=1,v=1;/wAA"), "\x1b_Gi=1,r=2;OK\x1b\\", "past the end");
        assert_eq!(reply("a=f,i=1,f=24,s=1,v=1;/wAA"), "\x1b_Gi=1,r=3;OK\x1b\\");
        assert_eq!(reply("a=f,i=1,r=2,f=24,s=1,v=1;/wAA"), "\x1b_Gi=1,r=2;OK\x1b\\");
        assert_eq!(reply("a=a,i=1,s=3"), "", "only failures are reported");
        assert!(reply("a=a,i=2,s=3").contains("ENOENT"));
    }

    #[test]
    fn retained_preview_requires_clean_image_and_disjoint_rows() {
        let mut t = term(40, 24, b"\x1b[4;1H\x1b_Ga=T,i=5,C=1,c=6,r=4,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        let preview = |t: &Terminal| t.isolated_images(10., 20.);
        t.clear_dirty();
        t.dirty_image_ids.clear();
        t.grid.mark_dirty(20);
        let key = preview(&t).unwrap();
        t.grid.mark_dirty(7);
        assert!(preview(&t).is_none(), "guard row");
        t.clear_dirty();
        t.grid.mark_dirty(8);
        assert_eq!(preview(&t), Some(key.clone()));
        t.grid.image_placements[0].offset_y = 1;
        assert!(preview(&t).is_some_and(|moved| moved != key), "subcell offset");
        t.clear_dirty();
        t.dirty_image_ids.insert(5);
        assert!(preview(&t).is_none());
        t.dirty_image_ids.clear();
        t.grid.mark_dirty(4);
        assert!(preview(&t).is_none(), "overlapping edit");
        t.clear_dirty();
        t.grid.image_placements[0].is_virtual = true;
        assert!(preview(&t).is_none());
    }

    #[test]
    fn placements_in_view_follow_scrolling_and_scrollback_view() {
        let mut t = term(8, 4, SIXEL);
        let in_view = |t: &Terminal| t.placement_in_view(&t.grid.image_placements[0]);
        assert!(in_view(&t));
        feed(&mut t, b"\r\n\r\n\r\n\r\n\r\n");
        assert!(!in_view(&t));
        t.scroll_offset = t.grid.scrollback_len();
        assert!(in_view(&t));
    }

    #[test]
    fn a_pixel_offset_keeps_the_row_below_the_image_in_view() {
        let mut t = term(8, 4, SIXEL);
        let in_view = |t: &Terminal| t.placement_in_view(&t.grid.image_placements[0]);
        while in_view(&t) {
            feed(&mut t, b"\r\n");
        }
        t.grid.image_placements[0].offset_y = 1;
        assert!(in_view(&t), "the offset pushes the image into screen row 0");
    }

    #[test]
    fn cha_keeps_the_row_in_origin_mode() {
        let t = term(10, 8, b"\x1b[3;6r\x1b[?6h\x1b[2;1H\x1b[5G");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (3, 4));
    }

    #[test]
    fn cuu_and_cud_stop_at_the_scroll_margins() {
        let t = term(10, 8, b"\x1b[3;6r\x1b[5;1H\x1b[9A");
        assert_eq!(t.grid.cursor_row, 2);
        let t = term(10, 8, b"\x1b[3;6r\x1b[4;1H\x1b[9B");
        assert_eq!(t.grid.cursor_row, 5);
        // Outside the margins the screen edges still apply.
        let t = term(10, 8, b"\x1b[3;6r\x1b[2;1H\x1b[9A");
        assert_eq!(t.grid.cursor_row, 0);
        let t = term(10, 8, b"\x1b[3;6r\x1b[7;1H\x1b[9B");
        assert_eq!(t.grid.cursor_row, 7);
    }

    const SIXEL: &[u8] = b"\x1bPq#0;2;100;0;0~~\x1b\\";
    const KITTY_AUTO_ID: &[u8] = b"\x1b_Ga=T,f=24,s=1,v=1,q=2;/wAA\x1b\\";
    const KITTY_ID_5: &[u8] = b"\x1b_Ga=T,i=5,f=24,s=1,v=1,q=2;/wAA\x1b\\";

    #[test]
    fn scanout_identity_tracks_replacement_and_mutation() {
        let mut registry = ImageRegistry::new();
        let new_image = || TerminalImage::new(7, 1, 1, vec![255; 4]);
        registry.insert(new_image());
        let old = registry.get(7).unwrap().scanout_key();
        registry.insert(new_image());
        let replaced = registry.get(7).unwrap().scanout_key();
        assert_ne!(old, replaced);
        registry.get_mut(7).unwrap().data[0] = 0;
        assert_ne!(registry.get(7).unwrap().scanout_key(), replaced);
    }

    #[test]
    fn video_only_damage_never_hides_text_changes() {
        const FRAME: &[u8] = b"\x1b_Ga=T,i=5,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\";
        let mut t = term(20, 4, b"\x1b[?25lstatus\x1b[3;1H");
        feed(&mut t, FRAME);
        assert!(t.grid.text_dirty());
        t.clear_dirty();
        for _ in 0..3 {
            feed(&mut t, FRAME);
            assert!(t.grid.has_dirty_rows());
            assert!(!t.grid.text_dirty());
            t.clear_dirty();
        }
        for change in [
            b"\x1b[Hstatus".as_slice(), b"\x1b[H\x1b[K", b"\x1b[1S", b"\x1b[1T",
            b"\x1b]11;#112233\x07", b"\x1b[2J",
        ] {
            feed(&mut t, FRAME);
            feed(&mut t, change);
            feed(&mut t, FRAME);
            assert!(t.grid.text_dirty(), "lost terminal damage for {change:?}");
            t.clear_dirty();
        }
        feed(&mut t, b"\x1b[H\x1b[5mblink");
        t.clear_dirty();
        t.grid.mark_images_dirty();
        assert!(t.mark_visible_blinking_rows());
        assert!(t.grid.text_dirty());
    }

    #[test]
    fn unreferenceable_images_are_freed_with_their_last_placement() {
        for image in [SIXEL, KITTY_AUTO_ID] {
            for clear in [&b"\x1b[H\x1b[2J"[..], b"\x1b[HXX"] {
                let mut t = term(8, 4, image);
                let id = t.grid.image_placements[0].id;
                assert!(t.images.contains(id));
                feed(&mut t, clear);
                if image == KITTY_AUTO_ID && clear == b"\x1b[HXX" {
                    assert!(t.grid.references_image(id) && t.images.contains(id));
                    feed(&mut t, b"\x1b_Ga=d,d=A,q=2;\x1b\\");
                }
                assert!(t.grid.image_placements.is_empty());
                assert!(!t.images.contains(id), "{image:?} {clear:?}");
            }
        }
        // Placed on the alternate screen, which is left.
        for image in [SIXEL, KITTY_AUTO_ID] {
            let mut t = term(8, 4, b"\x1b[?1049h");
            feed(&mut t, image);
            let id = t.grid.image_placements[0].id;
            feed(&mut t, b"\x1b[?1049l");
            assert!(t.grid.image_placements.is_empty());
            assert!(!t.images.contains(id), "{image:?}");
        }
        // Scrolled out of the scrollback limit.
        let mut t = term(8, 2, SIXEL);
        t.grid.max_scrollback = 1;
        let id = t.grid.image_placements[0].id;
        feed(&mut t, b"\r\n\r\n\r\n\r\n");
        assert!(!t.images.contains(id));
    }

    #[test]
    fn images_the_client_can_reference_are_kept() {
        let mut t = term(8, 4, KITTY_ID_5);
        feed(&mut t, b"\x1b[H\x1b[2J");
        assert!(t.images.contains(5));
        // Transmit-only with an id, displayed later.
        let mut t = term(8, 4, b"\x1b_Ga=t,i=6,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        assert!(t.images.contains(6));
        feed(&mut t, b"\x1b_Ga=p,i=6,q=2;\x1b\\");
        assert!(t.grid.image_placements.iter().any(|p| p.id == 6));
        // A still-placed sixel stays.
        let t = term(8, 4, SIXEL);
        assert!(t.images.contains(t.grid.image_placements[0].id));
    }

    #[test]
    fn kitty_id_collision_preserves_anonymous_pixels_on_both_screens() {
        for data in [SIXEL, KITTY_AUTO_ID] {
            for alternate in [false, true] {
                let mut t = term(8, 4, data);
                let id = t.grid.image_placements[0].id;
                let pixels = t.images.get(id).unwrap().data.clone();
                if alternate { feed(&mut t, b"\x1b[?1049h"); }
                feed(&mut t, format!("\x1b_Ga=t,i={id},f=24,s=1,v=1,q=2;AAD/\x1b\\").as_bytes());
                if alternate { feed(&mut t, b"\x1b[?1049l"); }
                assert_eq!(t.grid.image_placements.len(), 1);
                let moved = t.grid.image_placements[0].id;
                assert_ne!(moved, id);
                assert_eq!(t.images.get(moved).unwrap().data, pixels);
                assert!(t.images.unnamed.contains(&moved));
                assert_eq!(&t.images.get(id).unwrap().data[..3], &[0, 0, 255]);
                feed(&mut t, format!("\x1b_Ga=d,d=I,i={id},q=2;\x1b\\").as_bytes());
                assert!(!t.images.contains(id));
                assert!(t.images.contains(moved));
            }
        }
    }

    #[test]
    fn kitty_commands_cannot_address_or_delete_sixel_pixels() {
        let mut t = term(8, 4, SIXEL);
        let id = t.grid.image_placements[0].id;
        feed(&mut t, b"\x1b[H");
        t.grid.output_changed = false;
        for target in ["a", "A", "C", "P,x=1,y=1", "X,x=1", "Y,y=1", "Z,z=0", "Q,x=1,y=1",
                       "R,x=1,y=4294967295", "I,i=4294967295", "F,i=4294967295"] {
            feed(&mut t, format!("\x1b_Ga=d,d={target};\x1b\\").as_bytes());
            assert_eq!(t.grid.image_placements.len(), 1, "{target}");
            assert!(t.images.contains(id));
            assert!(!t.grid.output_changed, "{target}");
        }
        feed(&mut t, format!("\x1b_Ga=p,i={id};\x1b\\").as_bytes());
        assert!(replies(&t)[0].contains("ENOENT"));
        assert_eq!(t.grid.image_placements.len(), 1);
        feed(&mut t, KITTY_ID_5);
        feed(&mut t, b"\x1b_Ga=d,d=A;\x1b\\");
        assert!(!t.images.contains(5));
        assert!(t.images.contains(id));
    }

    #[test]
    fn explicit_id_reusing_a_sixel_id_is_not_freed() {
        let mut t = term(8, 4, SIXEL);
        let id = t.grid.image_placements[0].id;
        let cmd = format!("\x1b_Ga=t,i={id},f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, cmd.as_bytes());
        feed(&mut t, b"\x1b[H\x1b[2J");
        assert!(t.images.contains(id));
    }

    fn replies(t: &Terminal) -> Vec<String> {
        std::mem::take(&mut *t.kitty_replies.borrow_mut())
    }

    #[test]
    fn local_transfers_honor_policy_changes_and_only_clean_up_valid_images() {
        if nix::unistd::Uid::effective().is_root() {
            // The QEMU service test authenticates the non-root user via login.
            return;
        }
        let mut t = term(8, 4, b"");
        let send = |t: &mut Terminal, path: &std::path::Path, medium: char, layout: &str| {
            let name = if medium == 's' {
                path.file_name().unwrap()
            } else {
                path.as_os_str()
            };
            let encoded = base64_simd::STANDARD.encode_to_string(name.as_encoded_bytes());
            let cmd = format!("\x1b_Ga=q,t={medium},i=7,{layout};{encoded}\x1b\\");
            feed(t, cmd.as_bytes());
            let reply = replies(t);
            assert_eq!(reply.len(), 1);
            reply[0] == "\x1b_Gi=7;OK\x1b\\"
        };
        let run = |t: &mut Terminal, medium: char, dir: &std::path::Path, removed: bool| {
            let image = tempfile::Builder::new()
                .prefix("tty-graphics-protocol-")
                .tempfile_in(dir)
                .unwrap();
            let path = image.path();
            std::fs::write(path, b"RGB").unwrap();
            let rgb = "f=24,s=1,v=1";
            t.allow_kitty_remote = false;
            assert!(!send(t, path, medium, rgb));
            t.allow_kitty_remote = true;
            for invalid in ["f=100", "f=24,s=1,v=1,o=z", "f=24,s=2,v=1"] {
                assert!(!send(t, path, medium, invalid));
                assert!(path.exists());
            }
            assert!(send(t, path, medium, rgb));
            assert_eq!(path.exists(), !removed);
        };
        // Probe the same protected parent policy as session_image::open_staged
        // The Nix build sandbox's /tmp belongs to no one so a t=t file placed directly in it is read and shown but must be left behind
        let tmp_protected = std::fs::metadata("/tmp")
            .map(|m| {
                use std::os::unix::fs::MetadataExt;
                let uid = m.uid();
                (uid == 0 || uid == nix::unistd::Uid::effective().as_raw())
                    && (m.mode() & 0o022 == 0 || m.mode() & libc::S_ISVTX != 0)
            })
            .unwrap_or(false);
        run(&mut t, 't', std::path::Path::new("/tmp"), tmp_protected);
        // A private staging dir is cleanable in every environment, including
        // the group-writable umask of Ubuntu logins.
        use std::os::unix::fs::PermissionsExt;
        let staging = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        run(&mut t, 't', staging.path(), true);
        run(&mut t, 'f', std::path::Path::new("/tmp"), false);
        run(&mut t, 's', std::path::Path::new("/dev/shm"), true);
    }

    #[test]
    fn main_screen_images_survive_the_alternate_screen() {
        for (enter, leave) in [(&b"\x1b[?1049h"[..], &b"\x1b[?1049l"[..]), (b"\x1b[?1047h", b"\x1b[?1047l")] {
            for image in [SIXEL, KITTY_AUTO_ID] {
                let mut t = term(8, 4, image);
                let main = t.grid.image_placements[0].clone();
                feed(&mut t, enter);
                assert!(t.grid.image_placements.is_empty(), "alternate screen starts clean");
                // Still referenced, so text and image cleanup there keep it.
                feed(&mut t, b"\x1b[H\x1b[2J");
                assert!(t.images.contains(main.id));
                feed(&mut t, leave);
                assert_eq!(t.grid.image_placements.len(), 1);
                assert_eq!((t.grid.image_placements[0].id, t.grid.image_placements[0].row), (main.id, main.row));
            }
        }
        // A delete-and-free on the alternate screen leaves the main image.
        let mut t = term(8, 4, KITTY_ID_5);
        feed(&mut t, b"\x1b[?1049h\x1b_Ga=d,d=A\x1b\\\x1b[?1049l");
        assert!(t.images.contains(5));
        assert_eq!(t.grid.image_placements.len(), 1);
    }

    #[test]
    fn put_replies_ok_or_enoent_with_the_placement_id() {
        let t = term(8, 4, b"\x1b_Ga=t,i=7,f=24,s=1,v=1;/wAA\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=7;OK\x1b\\"]);
        let mut t = t;
        feed(&mut t, b"\x1b_Ga=p,i=7,p=3\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=7,p=3;OK\x1b\\"]);
        feed(&mut t, b"\x1b_Ga=p,i=99\x1b\\");
        let r = replies(&t);
        assert!(r[0].starts_with("\x1b_Gi=99;ENOENT:"), "{r:?}");
        // q=1 hides OK, q=2 hides errors too.
        feed(&mut t, b"\x1b_Ga=p,i=7,q=1\x1b\\\x1b_Ga=p,i=98,q=2\x1b\\");
        assert!(replies(&t).is_empty());
        // Unknown parent
        feed(&mut t, b"\x1b_Ga=p,i=7,P=42\x1b\\");
        assert!(replies(&t)[0].starts_with("\x1b_Gi=7;ENOPARENT:"));
    }

    #[test]
    fn same_image_and_placement_id_moves_the_placement() {
        let mut t = term(10, 6, b"\x1b_Ga=t,i=7,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b[1;1H\x1b_Ga=p,i=7,p=3,q=2\x1b\\\x1b[4;5H\x1b_Ga=p,i=7,p=3,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
        assert_eq!((t.grid.image_placements[0].row, t.grid.image_placements[0].col), (3, 4));
        // Without a placement id each put adds a placement.
        feed(&mut t, b"\x1b_Ga=p,i=7,q=2\x1b\\\x1b_Ga=p,i=7,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 3);
    }

    #[test]
    fn image_numbers_name_the_newest_image() {
        let mut t = term(8, 8, b"\x1b_Ga=t,I=13,f=24,s=1,v=1;/wAA\x1b\\");
        let first = t.images.newest_with_number(13).unwrap();
        assert_eq!(replies(&t), [format!("\x1b_Gi={first},I=13;OK\x1b\\")]);
        feed(&mut t, b"\x1b_Ga=t,I=13,f=24,s=1,v=1;/wAA\x1b\\");
        let second = t.images.newest_with_number(13).unwrap();
        assert_ne!(first, second);
        assert_eq!(replies(&t), [format!("\x1b_Gi={second},I=13;OK\x1b\\")]);
        // Put by number acts on the newest image.
        feed(&mut t, b"\x1b_Ga=p,I=13,p=2\x1b\\");
        assert_eq!(replies(&t), [format!("\x1b_Gi={second},I=13,p=2;OK\x1b\\")]);
        assert_eq!(t.grid.image_placements[0].id, second);
        // Delete by number frees only the newest.
        feed(&mut t, b"\x1b_Ga=d,d=N,I=13\x1b\\");
        assert!(!t.images.contains(second) && t.images.contains(first));
        assert!(t.grid.image_placements.is_empty());
        assert_eq!(t.images.newest_with_number(13), Some(first));
        // Unknown number, and i with I.
        feed(&mut t, b"\x1b_Ga=p,I=99\x1b\\\x1b_Ga=t,i=3,I=4,f=24,s=1,v=1;/wAA\x1b\\");
        let r = replies(&t);
        assert!(r[0].starts_with("\x1b_GI=99;ENOENT:"), "{r:?}");
        assert!(r[1].starts_with("\x1b_Gi=3,I=4;EINVAL:"), "{r:?}");
        assert!(!t.images.contains(3));
    }

    #[test]
    fn commands_during_a_chunked_transfer() {
        // A delete aborts the transfer.
        let mut t = term(8, 4, b"\x1b_Ga=t,i=4,f=24,s=2,v=1,q=2,m=1;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=d,d=a\x1b\\\x1b_Gm=0;AP8A\x1b\\");
        assert!(!t.images.contains(4));
        // A put runs on its own and the transfer completes afterwards.
        let mut t = term(8, 4, b"\x1b_Ga=t,i=7,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,i=4,f=24,s=2,v=1,q=2,m=1;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=7,q=2\x1b\\\x1b_Ga=q,i=31,e=t\x1b\\");
        assert!(t.grid.image_placements.iter().any(|p| p.id == 7));
        assert_eq!(replies(&t), ["\x1b_Gi=31,e=t;OK\x1b\\"]);
        feed(&mut t, b"\x1b_Gm=0;AP8A\x1b\\");
        let image = t.images.get(4).expect("transfer completed");
        assert_eq!(image.data, [255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn kitty_probes_validate_the_medium_and_layout_without_replacing_images() {
        let mut t = term(8, 4, b"\x1b_Ga=t,i=31,s=1,v=1,f=24,q=2;/wAA\x1b\\");
        for params in ["t=x,f=24", "t=d,f=32", "t=d,f=24,o=x"] {
            feed(&mut t, format!("\x1b_Gi=31,s=1,v=1,a=q,{params};AAAA\x1b\\").as_bytes());
            let response = replies(&t);
            assert_eq!(response.len(), 1);
            assert!(response[0].starts_with("\x1b_Gi=31;EINVAL"), "{params}: {response:?}");
        }
        feed(&mut t, b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=31;OK\x1b\\"]);
        assert_eq!(t.images.get(31).unwrap().data, [255, 0, 0, 255]);
        assert!(t.grid.image_placements.is_empty());
    }

    #[test]
    fn feature_queries_echo_supported_keys() {
        let mut t = term(8, 4, b"\x1b_Ga=q,i=31,e=T,U=1,C=1,f=8,z=-5\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=31,e=T,U=1,C=1,f=8,z=-5;OK\x1b\\"]);
        feed(&mut t, b"\x1b_Ga=q,i=31,e=f,r=1,X=1,f=8\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=31,e=f,r=1,X=1;OK\x1b\\"]);
        feed(&mut t, b"\x1b_Ga=q,i=31,e=a,s=3,v=2,s=9\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=31,e=a,s=3,v=2;OK\x1b\\"]);
        // Unknown action: no e in the reply. Without i: no reply.
        feed(&mut t, b"\x1b_Ga=q,i=31,e=Z\x1b\\\x1b_Ga=q,e=T\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=31;OK\x1b\\"]);
        // It stores nothing.
        assert!(t.images.get(31).is_none());
    }

    #[test]
    fn reloading_colors_refreshes_indexed_images_without_pty_output() {
        let mut t = term(8, 4, b"\x1b_Ga=t,i=8,f=8,s=2,v=1,q=2;Afg=\x1b\\");
        t.dirty_image_ids.clear();
        let mut cfg = crate::config::Config::default();
        cfg.colors.red = "#00ff00".into();
        cfg.appearance.background = "#010203".into();
        crate::configure_terminal(&mut t, &cfg, 10., 20.);
        assert_eq!(t.images.get(8).unwrap().data, [0, 255, 0, 255, 1, 2, 3, 255]);
        assert!(t.dirty_image_ids.contains(&8));
    }

    #[test]
    fn indexed_images_follow_the_palette() {
        // 2x1 f=8: palette entry 1 and the default background (248).
        let mut t = term(8, 4, b"\x1b_Ga=t,i=8,f=8,s=2,v=1,q=2;Afg=\x1b\\");
        let c1 = t.grid.get_palette_color(1);
        let bg = t.grid.default_colors.bg;
        assert_eq!(t.images.get(8).unwrap().data, [c1.0, c1.1, c1.2, 255, bg.0, bg.1, bg.2, 255]);
        feed(&mut t, b"\x1b]4;1;rgb:00/ff/00\x1b\\");
        assert_eq!(&t.images.get(8).unwrap().data[..4], [0, 255, 0, 255]);
        assert!(t.dirty_image_ids.contains(&8));
        // f=16 carries alpha.
        feed(&mut t, b"\x1b_Ga=t,i=9,f=16,s=1,v=1,q=2;AYA=\x1b\\");
        assert_eq!(t.images.get(9).unwrap().data, [0, 255, 0, 128]);
        // Wrong size, unknown format, animation: refused.
        feed(&mut t, b"\x1b_Ga=t,i=10,f=8,s=2,v=2;Afg=\x1b\\\x1b_Ga=q,i=11,f=7,s=1,v=1;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=f,i=8,f=8,s=2,v=1;Afg=\x1b\\\x1b_Ga=a,i=8,s=3\x1b\\");
        let r = replies(&t);
        assert!(!t.images.contains(10));
        assert!(r[0].starts_with("\x1b_Gi=10;EINVAL"), "{r:?}");
        assert!(r[1].starts_with("\x1b_Gi=11;EINVAL:unsupported format"), "{r:?}");
        assert!(r[2].starts_with("\x1b_Gi=8;EINVAL:indexed"), "{r:?}");
        assert!(r[3].starts_with("\x1b_Gi=8;EINVAL:indexed"), "{r:?}");
        // A query for f=8 succeeds.
        feed(&mut t, b"\x1b_Ga=q,i=12,f=8,s=1,v=1;AQ==\x1b\\");
        assert_eq!(replies(&t), ["\x1b_Gi=12;OK\x1b\\"]);
    }

    #[test]
    fn kitty_delete_frame_preserves_other_canvases_and_only_repaints_visible_changes() {
        let mut t = term(8, 4, b"\x1b_Ga=T,i=9,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=f,i=9,f=24,s=1,v=1,z=55,q=2;AP8A\x1b\\");
        feed(&mut t, b"\x1b_Ga=f,i=9,f=24,s=1,v=1,z=66,q=2;AAD/\x1b\\");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b_Ga=d,d=f,i=9,r=2,q=2\x1b\\");
        let img = t.images.get(9).unwrap();
        assert_eq!(img.total_frames(), 2);
        assert_eq!(img.frames[0].number, 2);
        assert_eq!(img.frames[0].gap, 66);
        assert_eq!(t.images.total_bytes, image_byte_size(img));
        assert!(!t.grid.output_changed);
        let key = img.scanout_key();
        feed(&mut t, b"\x1b_Ga=d,d=F,i=9,r=1,q=2\x1b\\");
        let img = t.images.get(9).unwrap();
        assert_ne!(key, img.scanout_key());
        assert_eq!(img.current_frame_data(), [0, 0, 255, 255]);
        assert_eq!(img.root_gap, 66);
        assert!(t.grid.output_changed);
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b_Ga=d,d=f,i=9,q=2\x1b\\");
        assert!(t.images.get(9).is_some() && !t.grid.output_changed);
        feed(&mut t, b"\x1b_Ga=d,d=F,i=9,q=2\x1b\\");
        assert!(t.images.get(9).is_none() && t.grid.image_placements.is_empty());
        assert_eq!(t.images.total_bytes, 0);
    }

    #[test]
    fn kitty_delete_frame_renumbers_a_running_animation_by_image_number() {
        let mut t = term(8, 4, b"\x1b_Ga=t,I=7,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        for _ in 0..3 { feed(&mut t, b"\x1b_Ga=f,I=7,f=24,s=1,v=1,q=2;AP8A\x1b\\"); }
        feed(&mut t, b"\x1b_Ga=a,I=7,c=3,s=3,q=2\x1b\\");
        let id = t.images.newest_with_number(7).unwrap();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b_Ga=d,d=f,I=7,q=2\x1b\\");
        assert_eq!(t.images.get(id).unwrap().current_frame, 1);
        assert!(t.images.get(id).unwrap().is_animating());
        feed(&mut t, b"\x1b_Ga=d,d=f,I=7,r=99,q=2\x1b\\");
        assert_eq!(t.images.get(id).unwrap().total_frames(), 2);
        assert!(!t.grid.output_changed);
    }

    #[test]
    fn frame_gaps_follow_the_spec() {
        let mut t = term(8, 4, b"\x1b_Ga=t,i=9,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        // New frames: default 40ms, explicit, gapless.
        feed(&mut t, b"\x1b_Ga=f,i=9,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=f,i=9,f=24,s=1,v=1,z=70,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=f,i=9,f=24,s=1,v=1,z=-1,q=2;/wAA\x1b\\");
        let gaps = |t: &Terminal| t.images.get(9).unwrap().frames.iter().map(|f| f.gap).collect::<Vec<_>>();
        assert_eq!(gaps(&t), [40, 70, 0]);
        // Editing a frame without z keeps its gap.
        feed(&mut t, b"\x1b_Ga=f,i=9,r=3,f=24,s=1,v=1,q=2;AP8A\x1b\\");
        assert_eq!(gaps(&t), [40, 70, 0]);
        // a=a: z=0 or no z is ignored, negative makes the frame gapless.
        feed(&mut t, b"\x1b_Ga=a,i=9,r=2,q=2\x1b\\\x1b_Ga=a,i=9,r=3,z=0,q=2\x1b\\");
        assert_eq!(gaps(&t), [40, 70, 0]);
        feed(&mut t, b"\x1b_Ga=a,i=9,r=2,z=-1,q=2\x1b\\\x1b_Ga=a,i=9,r=1,z=25,q=2\x1b\\");
        assert_eq!(gaps(&t), [0, 70, 0]);
        assert_eq!(t.images.get(9).unwrap().root_gap, 25);
        // Current frame: in range is taken, out of range ignored.
        feed(&mut t, b"\x1b_Ga=a,i=9,c=3,q=2\x1b\\\x1b_Ga=a,i=9,c=9,q=2\x1b\\");
        assert_eq!(t.images.get(9).unwrap().current_frame, 2);
    }

    #[test]
    fn relative_placement_uses_the_source_rectangle() {
        let mut t = term(10, 6, b"\x1b_Ga=t,i=1,f=24,s=2,v=1,q=2;/wAAAP8A\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=1,q=2\x1b\\\x1b_Ga=p,i=1,p=2,P=1,Q=1,H=3,x=1,w=1,h=1,q=2\x1b\\");
        let child = t.grid.image_placements.iter().find(|p| p.placement_id == 2).unwrap();
        assert_eq!((child.src_x, child.src_w, child.src_h), (1, 1, 1));
        assert_eq!(child.col, 3);
    }

    #[test]
    fn placement_size_follows_kitty() {
        let mut p = grid::ImagePlacement {
            is_sixel: false, named: true, clipped_top: 0, clipped_bottom: 0,
            id: 1, row: 0, col: 0, width_cells: 0, height_cells: 0,
            pixel_width: 100, pixel_height: 50, screen_fixed: false, z: 0,
            offset_x: 0, offset_y: 0, src_x: 0, src_y: 0, src_w: 0, src_h: 0,
            req_cols: 0, req_rows: 0, is_virtual: false, placement_id: 0,
            parent_id: 0, parent_placement_id: 0, rel_h: 0, rel_v: 0,
        };
        // Native size: drawn at its pixels, cells rounded up.
        assert_eq!(p.draw_size(10.0, 20.0), (100.0, 50.0));
        assert_eq!(p.cells(10, 20), (10, 3));
        p.offset_x = 5;
        assert_eq!(p.cells(10, 20), (11, 3));
        p.offset_x = 0;
        // Only c: height from the aspect ratio.
        p.req_cols = 4;
        assert_eq!(p.draw_size(10.0, 20.0), (40.0, 20.0));
        assert_eq!(p.cells(10, 20), (4, 1));
        // Only r: width from the aspect ratio.
        (p.req_cols, p.req_rows) = (0, 2);
        assert_eq!(p.draw_size(10.0, 20.0), (80.0, 40.0));
        assert_eq!(p.cells(10, 20), (8, 2));
        // Both: stretched over the cells.
        p.req_cols = 3;
        assert_eq!(p.draw_size(10.0, 20.0), (30.0, 40.0));
        assert_eq!(p.cells(10, 20), (3, 2));
        // Source rectangle: aspect and UV follow it; w=0 runs to the edge.
        (p.req_cols, p.req_rows, p.src_x, p.src_w) = (0, 0, 60, 0);
        assert_eq!(p.draw_size(10.0, 20.0), (40.0, 50.0));
        assert_eq!(p.uv(), (0.6, 0.0, 1.0, 1.0));
    }

    fn relative_pair() -> Terminal {
        term(20, 10, b"\x1b_Ga=T,i=1,p=1,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\\
                       \x1b_Ga=p,i=1,p=2,P=1,Q=1,H=2,q=2\x1b\\")
    }

    #[test]
    fn deleting_the_last_parent_frees_image_bytes() {
        let mut t = relative_pair();
        assert_eq!(t.grid.image_placements.len(), 2);
        assert!(t.images.total_bytes > 0);
        feed(&mut t, b"\x1b_Ga=d,d=I,i=1,p=1\x1b\\");
        assert!(t.grid.image_placements.is_empty());
        assert!(!t.images.contains(1));
        assert_eq!(t.images.total_bytes, 0);
    }

    #[test]
    fn recreating_a_parent_in_the_same_read_does_not_revive_children() {
        let mut t = relative_pair();
        feed(&mut t, b"\x1b_Ga=d,d=i,i=1,p=1\x1b\\\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
        assert_eq!(t.grid.image_placements[0].placement_id, 1);
    }

    fn full_image_grid() -> Terminal {
        let mut t = term(20, 10, b"");
        for id in 1..=MAX_IMAGE_COUNT {
            feed(&mut t, format!("\x1b_Ga=T,i={id},C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\").as_bytes());
        }
        assert_eq!(t.grid.image_placements.len(), MAX_IMAGE_COUNT);
        t
    }

    #[test]
    fn eviction_sees_a_clear_and_redisplay_in_the_same_read() {
        let mut t = full_image_grid();
        feed(&mut t, format!("\x1b[2J\x1b_Ga=p,i=1,C=1,q=2\x1b\\\
                              \x1b_Ga=t,i={},f=24,s=1,v=1,q=2;/wAA\x1b\\", MAX_IMAGE_COUNT + 1).as_bytes());
        assert!(t.images.contains(1));
        assert!(!t.images.contains(2));
    }

    #[test]
    fn eviction_sees_a_replacement_in_the_same_read() {
        let mut t = full_image_grid();
        feed(&mut t, format!("\x1b_Ga=t,i={MAX_IMAGE_COUNT},f=24,s=1,v=1,q=2;/wAA\x1b\\\
                              \x1b_Ga=t,i={},f=24,s=1,v=1,q=2;/wAA\x1b\\", MAX_IMAGE_COUNT + 1).as_bytes());
        assert!(t.images.contains(1));
        assert!(!t.images.contains(MAX_IMAGE_COUNT as u32));
    }

    #[test]
    fn retransmitting_a_parent_does_not_restore_old_children() {
        let mut t = term(20, 10, b"\x1b_Ga=T,i=1,p=1,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=T,i=2,p=2,P=1,Q=1,H=2,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 2);
        feed(&mut t, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
        assert!(t.images.contains(2));
    }

    #[test]
    fn eviction_sees_a_placement_deleted_in_the_same_read() {
        let mut t = full_image_grid();
        feed(&mut t, format!("\x1b_Ga=d,d=i,i={MAX_IMAGE_COUNT}\x1b\\\
                              \x1b_Ga=t,i={},f=24,s=1,v=1,q=2;/wAA\x1b\\", MAX_IMAGE_COUNT + 1).as_bytes());
        assert!(t.images.contains(1));
        assert!(!t.images.contains(MAX_IMAGE_COUNT as u32));
    }

    #[test]
    fn moving_a_parent_restores_clamped_relative_offsets() {
        let mut t = relative_pair();
        feed(&mut t, b"\x1b_Ga=p,i=1,p=3,P=1,Q=2,H=-4,V=-1,q=2\x1b\\");
        let at = |t: &Terminal| {
            let p = t.grid.find_parent(1, 3).unwrap();
            (p.row, p.col)
        };
        assert_eq!(at(&t), (0, 0));
        feed(&mut t, b"\x1b[4;5H\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        assert_eq!(at(&t), (2, 2));
    }

    #[test]
    fn relative_placements_follow_and_die_with_their_parent() {
        let mut t = term(20, 10, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b[2;3H\x1b_Ga=p,i=1,p=1,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=2,P=1,Q=1,H=2,V=1,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=3,P=1,Q=2,H=1,q=2\x1b\\");
        let at = |t: &Terminal, pid| {
            let p = t.grid.image_placements.iter().find(|p| p.placement_id == pid).unwrap();
            (p.row, p.col)
        };
        assert_eq!((at(&t, 1), at(&t, 2), at(&t, 3)), ((1, 2), (2, 4), (2, 5)));
        // Moving the parent moves the chain.
        feed(&mut t, b"\x1b[5;6H\x1b_Ga=p,i=1,p=1,q=2\x1b\\");
        assert_eq!((at(&t, 1), at(&t, 2), at(&t, 3)), ((4, 5), (5, 7), (5, 8)));
        // A cycle is refused.
        feed(&mut t, b"\x1b_Ga=p,i=1,p=1,P=1,Q=3\x1b\\");
        assert!(replies(&t)[0].starts_with("\x1b_Gi=1,p=1;ECYCLE:"));
        // A virtual placement cannot be relative.
        feed(&mut t, b"\x1b_Ga=p,i=1,p=9,U=1,P=1,Q=1\x1b\\");
        assert!(replies(&t)[0].starts_with("\x1b_Gi=1,p=9;EINVAL:"));
        // Deleting the parent deletes the chain.
        feed(&mut t, b"\x1b_Ga=d,d=i,i=1,p=1\x1b\\");
        assert!(t.grid.image_placements.is_empty());
    }

    #[test]
    fn numbered_images_get_distinct_ids_near_the_unnamed_range() {
        let mut t = term(20, 10, b"\x1b_Ga=t,i=4026531839,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,I=5,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,I=6,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        let five = t.images.newest_with_number(5).unwrap();
        let six = t.images.newest_with_number(6).unwrap();
        assert_ne!(five, six);
        assert!(five < UNNAMED_IDS_START && six < UNNAMED_IDS_START);
        // Unnamed images do not move the counter back.
        let mut t = term(20, 10, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,i=2,f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b_Ga=d,d=I,i=1\x1b\\");
        feed(&mut t, b"\x1b_Ga=T,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,I=7,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        assert_eq!(t.images.newest_with_number(7), Some(3));
    }

    #[test]
    fn client_ids_do_not_reach_anonymous_images() {
        let mut t = term(20, 10, b"\x1b_Ga=T,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
        feed(&mut t, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=d,d=I,i=2,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 1);
    }

    #[test]
    fn implicit_parent_does_not_move_the_updated_placement_twice() {
        let mut t = term(20, 10, b"\x1b_Ga=T,i=1,p=1,C=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=T,i=2,p=2,P=1,H=3,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=3,P=2,H=3,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=2,p=2,P=1,H=4,q=2\x1b\\");
        assert_eq!(t.grid.find_parent(2, 2).unwrap().col, 4);
        assert_eq!(t.grid.find_parent(1, 3).unwrap().col, 7);
    }

    #[test]
    fn deleting_a_parent_preserves_the_other_screens_pixels() {
        let mut t = relative_pair();
        feed(&mut t, b"\x1b[?1049h\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\\
                       \x1b_Ga=p,i=1,p=2,P=1,Q=1,H=2,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=d,d=I,i=1,p=1\x1b\\");
        assert!(t.grid.image_placements.is_empty());
        assert!(t.images.contains(1));
        feed(&mut t, b"\x1b[?1049l");
        assert_eq!(t.grid.image_placements.len(), 2);
    }

    #[test]
    fn relative_placements_without_q_do_not_anchor_each_other() {
        let mut t = term(20, 10, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=t,i=2,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=2,P=1,H=3,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=2,P=2,H=3,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 3);
        // Without the root, i=2 would resolve its parent to i=1 p=2 and
        // that one back to i=2.
        feed(&mut t, b"\x1b_Ga=d,d=i,i=1,p=1\x1b\\");
        assert!(t.grid.image_placements.is_empty());
        // With the root still there, a loop through Q=0 does not orphan the
        // chain, whatever order the placements are stored in.
        feed(&mut t, b"\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=2,P=1,H=3,q=2\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=2,P=2,H=3,q=2\x1b\\");
        feed(&mut t, b"\x1b[3;3H\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        assert_eq!(t.grid.image_placements.len(), 3);
    }

    #[test]
    fn rootless_relative_graphs_are_removed_quickly() {
        let mut t = term(20, 10, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        feed(&mut t, b"\x1b_Ga=p,i=1,p=1,C=1,q=2\x1b\\");
        for image in 2..=17 {
            let mut seq = format!("\x1b_Ga=t,i={image},f=24,s=1,v=1,q=2;/wAA\x1b\\").into_bytes();
            for _ in 0..4 {
                seq.extend(format!("\x1b_Ga=p,i={image},P={},q=2\x1b\\", image - 1).bytes());
            }
            feed(&mut t, &seq);
        }
        assert_eq!(t.grid.image_placements.len(), 65);
        let started = std::time::Instant::now();
        feed(&mut t, b"\x1b_Ga=d,d=i,i=1,p=1\x1b\\");
        assert!(t.grid.image_placements.is_empty());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn long_relative_chains_stored_child_first_stay_anchored() {
        let n = 200;
        // Distinct cells, so no placement covers (and replaces) another.
        let mut t = term(250, 10, b"");
        let mut seq = Vec::new();
        for k in 1..=n {
            seq.extend(format!("\x1b[1;{k}H\x1b_Ga=t,i={k},f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b_Ga=p,i={k},p=1,C=1,q=2\x1b\\").bytes());
        }
        for k in (2..=n).rev() {
            seq.extend(format!("\x1b_Ga=p,i={k},p=2,P={},V=1,q=2\x1b\\", k - 1).bytes());
        }
        for k in 2..=n {
            seq.extend(format!("\x1b_Ga=d,d=i,i={k},p=1,q=2\x1b\\").bytes());
        }
        let started = std::time::Instant::now();
        for chunk in seq.chunks(32 * 1024) {
            feed(&mut t, chunk);
        }
        assert_eq!(t.grid.image_placements.len(), n);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn relative_chains_have_a_depth_limit() {
        let mut t = term(40, 10, b"\x1b_Ga=t,i=1,f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b_Ga=p,i=1,p=1,q=2\x1b\\");
        // 16 links are allowed, the 17th is refused.
        for pid in 2..=18 {
            let cmd = format!("\x1b_Ga=p,i=1,p={pid},P=1,Q={},H=1\x1b\\", pid - 1);
            feed(&mut t, cmd.as_bytes());
        }
        let r = replies(&t);
        assert!(r[..16].iter().all(|r| r.ends_with(";OK\x1b\\")), "{r:?}");
        assert!(r[16].contains(";ETOODEEP:"), "{r:?}");
    }

    #[test]
    fn placeholders_inherit_omitted_diacritics() {
        use grid::PlaceholderCell;
        let cell = |text: &str, fg: grid::Color| {
            let mut c = Cell::default();
            c.grapheme = text.into();
            c.fg = fg;
            c
        };
        let id42 = grid::Color::Indexed(42);
        // Row only on the first column, nothing after (spec example).
        let a = PlaceholderCell::decode(&cell("\u{10EEEE}\u{030D}", id42), None);
        let b = PlaceholderCell::decode(&cell("\u{10EEEE}", id42), Some(a));
        let c = PlaceholderCell::decode(&cell("\u{10EEEE}", id42), Some(b));
        assert_eq!([(a.row, a.col), (b.row, b.col), (c.row, c.col)], [(1, 0), (1, 1), (1, 2)]);
        // The third diacritic is the id's top byte, inherited along the row.
        let d = PlaceholderCell::decode(&cell("\u{10EEEE}\u{0305}\u{0305}\u{030E}", id42), None);
        let e = PlaceholderCell::decode(&cell("\u{10EEEE}\u{0305}\u{030D}", id42), Some(d));
        assert_eq!((d.image_id(), e.image_id()), (42 + (2 << 24), 42 + (2 << 24)));
        // A different color breaks inheritance.
        let f = PlaceholderCell::decode(&cell("\u{10EEEE}", grid::Color::Indexed(7)), Some(a));
        assert_eq!((f.row, f.col, f.image_id()), (0, 0, 7));
        // Diacritics past bcon's old 34-entry prefix (kitty's full table)
        let g = PlaceholderCell::decode(&cell("\u{10EEEE}\u{0487}\u{0592}", id42), None);
        assert_eq!((g.row, g.col), (34, 35));
    }

    #[test]
    fn placeholder_tiles_keep_the_aspect_ratio() {
        // A 200x100 image in a 4x4 box of 10x10 cells: 40x20, centered.
        let tile = |row, col| grid::placeholder_tile((200, 100), (4, 4), (row, col), (10.0, 10.0));
        assert_eq!(tile(0, 0), None);
        let ([x, y, w, h], [u0, v0, u1, v1]) = tile(1, 0).unwrap();
        assert_eq!((x, y, w, h), (0.0, 0.0, 10.0, 10.0));
        assert_eq!((u0, v0, u1, v1), (0.0, 0.0, 0.25, 0.5));
        assert_eq!(tile(3, 3), None);
    }

    #[test]
    fn kitty_cursor_ends_beside_the_last_row_unless_it_wraps() {
        let mut t = term(10, 6, b"\x1b[5;3H");
        feed(&mut t, b"\x1b_Ga=T,f=24,s=1,v=1,c=3,r=2,q=2;/wAA\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (5, 5));
        assert_eq!(t.grid.scrollback_total(), 0);
        feed(&mut t, b"x");
        assert_eq!(t.grid.image_placements.len(), 1);
        feed(&mut t, b"\x1b[5;8H\x1b_Ga=T,f=24,s=1,v=1,c=3,r=2,q=2;/wAA\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (5, 0));
        assert_eq!(t.grid.scrollback_total(), 1);
        feed(&mut t, b"\x1b_Ga=T,f=24,s=1,v=1,c=3,r=2,C=1,q=2;/wAA\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (5, 0));
        assert_eq!(t.grid.scrollback_total(), 1);
    }

    #[test]
    fn sixel_registers_commit_at_st_and_reset_to_private() {
        let mut t = term(10, 8, b"\x1b[?1070$p\x1b[?1070l\x1b[?1070$p");
        assert_eq!(t.pty_response, b"\x1b[?1070;1$y\x1b[?1070;2$y");
        for byte in b"\x1bPq#42;2;100;0;0\x1b\\" {
            feed(&mut t, &[*byte]);
        }
        feed(&mut t, b"\x1b[?1070l\x1bPq#42;2;0;100;0~\x18");
        let pixel = |t: &Terminal| {
            let id = t.grid.image_placements.last().unwrap().id;
            t.images.get(id).unwrap().data[..4].to_vec()
        };
        feed(&mut t, b"\x1bPq#42~\x1b\\");
        assert_eq!(pixel(&t), [255, 0, 0, 255]);
        feed(&mut t, b"\x1b[?1070h\x1bPq#42~\x1b\\");
        assert_eq!(pixel(&t), [0, 0, 0, 255]);
        feed(&mut t, b"\x1b[?1070l\x1bc");
        assert_eq!(t.grid.is_mode_set(1070), Some(true));
    }

    #[test]
    fn virtual_placement_without_cr_is_sized_from_the_image() {
        // 24x32 px RGB image, 8x16 cells: 3x2 cells; one of c/r keeps the aspect.
        let pixels = "A".repeat(24 * 32 * 3 * 4 / 3);
        for (extra, size) in [("", (3, 2)), (",c=2", (2, 2)), (",r=1", (2, 1)), (",c=5,r=4", (5, 4))] {
            let cmd = format!("\x1b_Ga=T,U=1,i=42,p=7{extra},f=24,s=24,v=32,q=2;{pixels}\x1b\\");
            let t = term(8, 4, cmd.as_bytes());
            let p = &t.grid.image_placements[0];
            assert!(p.is_virtual);
            assert_eq!((p.width_cells, p.height_cells), size, "{extra:?}");
        }
    }

    #[test]
    fn sixel_display_mode_and_cursor_right() {
        // DECSDM: top-left, cursor unchanged.
        let mut t = term(10, 6, b"\x1b[?80h\x1b[3;4H");
        feed(&mut t, b"\x1bP0;1q\"1;1;8;16#1~~~~~~~~-~~~~~~~~-~~~~\x1b\\");
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.col, p.screen_fixed), (0, 0, true));
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (2, 3));
        // ?8452: cursor right of the image on its last row.
        let mut t = term(10, 6, b"\x1b[?8452h\x1b[2;3H");
        feed(&mut t, b"\x1bP0;1q\"1;1;16;32#1~\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (2, 4));
        let mut bottom = term(10, 6, b"\x1b[?8452h\x1b[5;3H");
        feed(&mut bottom, b"\x1bP0;1q\"1;1;16;32#1~\x1b\\");
        assert_eq!((bottom.grid.cursor_row, bottom.grid.cursor_col), (5, 4));
        assert_eq!(bottom.grid.scrollback_total(), 0);
        // Default: below the image.
        let mut t = term(10, 6, b"\x1b[2;3H");
        feed(&mut t, b"\x1bP0;1q\"1;1;16;32#1~\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (3, 0));
        assert_eq!(t.grid.is_mode_set(80), Some(false));
    }

    #[test]
    fn xtsmgraphics_reports_registers_and_geometry() {
        let t = term(10, 6, b"\x1b[?1;1S");
        assert_eq!(t.pty_response, b"\x1b[?1;0;1024S");
        let t = term(10, 6, b"\x1b[?2;1S");
        assert_eq!(t.pty_response, b"\x1b[?2;0;80;96S");
        let t = term(10, 6, b"\x1b[?3;1S");
        assert_eq!(t.pty_response, b"\x1b[?3;1;0S");
    }

    #[test]
    fn eviction_prefers_images_without_placements() {
        let mut reg = ImageRegistry::new();
        let img = |id| TerminalImage::new(id, 1, 1, vec![0; 4]);
        for id in 1..=MAX_IMAGE_COUNT as u32 {
            reg.insert(img(id));
        }
        reg.sync_placements([1].into_iter().collect());
        reg.insert(img(9999));
        // Image 1 is the oldest but placed, so image 2 goes.
        assert!(reg.contains(1));
        assert!(!reg.contains(2));
    }

    #[test]
    fn osc_replies_use_the_request_terminator() {
        let t = term(10, 3, b"\x1b]10;?\x07");
        assert!(t.pty_response.ends_with(b"\x07"));
        let mut t = term(10, 3, b"\x1b]4;1;?\x1b");
        assert!(t.replies.take().is_empty());
        feed(&mut t, b"\\");
        let reply = t.replies.take();
        assert!(reply.starts_with(b"\x1b]4;1;rgb:"));
        assert!(reply.ends_with(b"\x1b\\"));
    }

    #[test]
    fn reopening_links_shares_only_live_matching_targets() {
        let mut t = term(12, 3, b"\x1b]8;id=1;https://a\x07a\x1b]8;;\x07 ");
        feed(&mut t, b"\x1b]8;id=1;https://a\x07b\x1b]8;;\x07 ");
        feed(&mut t, b"\x1b]8;id=2;https://a\x07c\x1b]8;;\x07 ");
        feed(&mut t, b"\x1b]8;id=2;https://b\x07d\x1b]8;;\x07 ");
        let link = |col| t.grid.cell(0, col).hyperlink.as_ref().unwrap();
        assert!(std::sync::Arc::ptr_eq(link(0), link(2)));
        assert!(t.grid.cell(0, 1).hyperlink.is_none());
        assert_eq!(link(4).id.as_deref(), Some("2"));
        assert_eq!(link(6).url, "https://b");
        let last = std::sync::Arc::downgrade(link(6));
        feed(&mut t, b"\x1b[2J");
        assert!(last.upgrade().is_none());
    }

    #[test]
    fn oversized_link_id_is_not_retained() {
        let link = format!("\x1b]8;id={};https://example.com\x07x", "y".repeat(8192));
        let t = term(10, 3, link.as_bytes());
        let link = t.grid.cell(0, 0).hyperlink.as_ref().unwrap();
        assert_eq!(link.url, "https://example.com");
        assert!(link.id.is_none());
    }

    #[test]
    fn osc_text_fields_stop_splitting_at_the_payload() {
        let mut t = term(10, 3, b"");
        let title = ";".repeat(4096);
        feed(&mut t, format!("\x1b]2;{title}\x07").as_bytes());
        assert_eq!(t.grid.window_title.as_deref(), Some(title.as_str()));
        feed(&mut t, b"\x1b]99;i=demo;a;;b;\x07");
        assert_eq!(t.notifications.back().unwrap().title, "a;;b;");
        feed(&mut t, b"\x1b]9;4;1;75\x07");
        assert_eq!(t.progress.visible().unwrap().1, 75);
        feed(&mut t, b"\x1b]9;hello;world;;\x07");
        assert_eq!(t.notifications.back().unwrap().title, "hello;world;;");
    }

    #[test]
    fn combining_marks_compose_at_every_split() {
        use unicode_normalization::UnicodeNormalization;
        let zalgo = format!("a{}b", "\u{316}\u{301}".repeat(40));
        for text in [
            "か\u{3099}フ\u{309a}漢\u{3099}x", "e\u{302}\u{323}e\u{323}\u{302} o\u{31b}\u{309}", "\u{212b}\u{301}\u{2126}\u{301}",
            "\u{1112}\u{1161}\u{11ab}한", "น้ำที่", "क्षि\u{200c}हिं", " \u{301}|\u{301}─\u{301}ж\u{301}⣿\u{301}", "✅\u{301}e\u{301}",
            "\u{f024b} src \u{f0a6f}𠮷\u{301}𝒳\u{10ffff}", &zalgo,
        ] {
            for style in ["", "\x1b[31m", "\x1b[44m\x1b[K", "\x1b]8;;http://a\x1b\\"] {
                for split in 0..=text.len() {
                    let mut t = term(40, 3, b".");
                    feed(&mut t, style.as_bytes());
                    feed(&mut t, &text.as_bytes()[..split]);
                    feed(&mut t, &text.as_bytes()[split..]);
                    feed(&mut t, b"!");
                    let mut expected = term(40, 3, b".");
                    feed(&mut expected, style.as_bytes());
                    for byte in text.bytes().chain(*b"!") { feed(&mut expected, &[byte]); }
                    for col in 0..40 { assert_eq!(t.grid.cell(0, col), expected.grid.cell(0, col), "{text:?} {style:?} at {split}"); }
                    if text != zalgo {
                        let row: String = t.grid.screen_row(0).iter().map(|c| c.grapheme.as_str()).collect();
                        assert_eq!(row.trim_end(), format!(".{text}!").nfc().collect::<String>());
                    }
                }
            }
        }
    }

    #[test]
    fn whole_links_match_bytewise_parsing() {
        let long = "x".repeat(2084);
        for link in [
            "\x1b]8;;file:a\x1b\\", "\x1b]8;;file:a\x07", "\x1b]8;id=1;file:a;b\x07", "\x1b]8;x=1:id=2;file:a\x07",
            "\x1b]8;;\x07", "\x1b]8;file:a\x07", "\x1b]8;\x07", "\x1b]8;;日本\x07", "\x1b]8;;a\x7fb\x07", "\x1b]8;;a\tb\x07",
            "\x1b]8;;file:a\x1b[31m", "\x1b]8;;file:a\x18", &format!("\x1b]8;;{long}\x07"), &format!("\x1b]8;;{}\x07", &long[1..]),
        ] {
            // A truncated character or CSI before the link must be dropped.
            for before in ["ab", "a\x1b[3", "a\x1b", "é"] {
                let mut data = format!("p\x1b]8;id=0;file:z\x07q{before}").into_bytes();
                if before == "é" { data.pop(); }
                data.extend_from_slice(link.as_bytes());
                data.extend_from_slice("c日\x1b[2bd\x1b]8;;\x1b\\e".as_bytes());
                let whole = term(30, 2, &data);
                let mut bytewise = term(30, 2, b"");
                for byte in &data { feed(&mut bytewise, &[*byte]); }
                for col in 0..30 {
                    let (a, b) = (whole.grid.cell(0, col), bytewise.grid.cell(0, col));
                    assert!(a == b, "{link:?} after {before:?} at {col}");
                    let url = |c: &grid::Cell| c.hyperlink.as_ref().map(|l| (l.id.clone(), l.url.clone()));
                    assert_eq!(url(a), url(b), "{link:?} after {before:?} at {col}");
                }
            }
        }
    }

    #[test]
    fn osc_values_may_contain_semicolons() {
        let t = term(10, 3, b"\x1b]2;vim; main.rs\x07");
        assert_eq!(t.grid.window_title.as_deref(), Some("vim; main.rs"));
        let t = term(10, 3, b"\x1b]2;a\x07\x1b]1;icon\x07");
        assert_eq!(t.grid.window_title.as_deref(), Some("a"));
        let t = term(10, 3, b"\x1b]8;id=x;http://h/?a=1;b=2\x1b\\");
        let link = t.grid.current_hyperlink.as_ref().unwrap();
        assert_eq!((link.url.as_str(), link.id.as_deref()), ("http://h/?a=1;b=2", Some("x")));
        let t = term(10, 3, b"\x1b]8;id=x;http://h\x1b\\\x1b]8;;\x1b\\");
        assert!(t.grid.current_hyperlink.is_none());
        // A URL wrapped across rows is detected whole from either row.
        let t = term(10, 3, b"see https://example.com/abc x");
        assert_eq!(t.detect_url_at(0, 6).as_deref(), Some("https://example.com/abc"));
        assert_eq!(t.detect_url_at(2, 1).as_deref(), Some("https://example.com/abc"));
        // Once the top row no longer continues history, a URL there ends.
        let wrapped = b"aaaaaaaaaahttps://x.y\r\nq\r\nr";
        let mut t = term(10, 3, wrapped);
        assert_eq!(t.detect_url_at(0, 0).as_deref(), Some("https://x.y"));
        feed(&mut t, b"\x1b[H\x1b[2Jzz");
        assert_eq!(t.detect_url_at(0, 0), None);
        let mut t = term(10, 3, wrapped);
        feed(&mut t, b"\x1b[?1049hzz");
        assert_eq!(t.detect_url_at(0, 0), None);
        let mut t = term(10, 3, wrapped);
        feed(&mut t, b"\x1b[H\x1bMzz");
        assert_eq!(t.detect_url_at(0, 0), None);
        let long = format!("\x1b]8;;http://h/{}\x1b\\", "a".repeat(3000));
        assert!(term(10, 3, long.as_bytes()).grid.current_hyperlink.is_none());
        let t = term(10, 3, b"\x1b]7;file://host/my%20dir;x\x07");
        assert_eq!(t.current_directory.as_deref(), Some("/my dir;x"));
    }

    #[test]
    fn dynamic_colors_chain_and_reset() {
        let mut t = term(10, 3, b"\x1b]10;#ff0000;#00ff00;#0000ff\x07");
        assert_eq!((t.grid.colors.fg, t.grid.colors.bg, t.grid.colors.cursor),
            (Some((255, 0, 0)), Some((0, 255, 0)), Some((0, 0, 255))));
        feed(&mut t, b"\x1b]11;?;?\x07");
        assert_eq!(t.pty_response, b"\x1b]11;rgb:0000/ffff/0000\x07\x1b]12;rgb:0000/0000/ffff\x07");
        feed(&mut t, b"\x1b]111\x07\x1b]112\x07");
        assert_eq!((t.grid.colors.bg, t.grid.colors.cursor), (None, None));
        // OSC 4 with many pairs, and OSC 104 with a list.
        let many: String = (0..10).map(|i| format!(";{i};?")).collect();
        feed(&mut t, format!("\x1b]4{many}\x07").as_bytes());
        assert_eq!(t.pty_response.iter().filter(|&&b| b == 0x07).count(), 10);
        feed(&mut t, b"\x1b]4;1;#010101;2;#020202;3;#030303\x07\x1b]104;1;2\x07");
        assert_ne!(t.grid.get_palette_color(1), (1, 1, 1));
        assert_ne!(t.grid.get_palette_color(2), (2, 2, 2));
        assert_eq!(t.grid.get_palette_color(3), (3, 3, 3));
    }

    #[test]
    fn notification_lifetimes_follow_pane_and_id() {
        let mut t = term(10, 3, b"\x1b]99;i=job;start\x07");
        let other = term(10, 3, b"\x1b]99;i=job;start\x07");
        let mut pending = term(10, 3, b"\x1b]99;i=_auto_0:d=0;start\x07");
        feed(&mut pending, b"\x1b]99;;anonymous\x07");
        assert_eq!(pending.notifications.back().unwrap().title, "anonymous");
        assert!(pending.pending_notifications.contains_key("_auto_0"));
        let token = |t: &Terminal| std::sync::Arc::downgrade(t.notifications.back().unwrap().live.as_ref().unwrap());
        let first = token(&t);
        feed(&mut t, b"\x1b]99;i=job;done\x07");
        assert!(first.upgrade().is_none());
        let second = token(&t);
        feed(&mut t, b"\x1b]99;;anonymous\x07\x1b]99;i=job:p=close;\x07");
        assert!(second.upgrade().is_none());
        assert!(token(&other).upgrade().is_some());
        assert_eq!(t.notifications.back().unwrap().title, "anonymous");
    }

    #[test]
    fn xterm_rectangles_respect_origin_clipping_and_pending_wrap() {
        let mut t = term(6, 4, b"\x1b[2;3r\x1b[?6h\x1b[6GZ\x1b[3;32m\x1b(0\x1b[113;1;2;99;4$x");
        assert_eq!(row_text(&t, 0), "      ");
        assert_eq!(row_text(&t, 1), " ─── Z");
        assert_eq!(row_text(&t, 2), " ───  ");
        assert_eq!(row_text(&t, 3), "      ");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 6));
        feed(&mut t, b"\x1b[1;2;2;4#|");
        assert_eq!(t.replies.take(), b"\x1b[0;3;32m");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[113;1;2;99;4$x\x1b[256$x\x1b[31$x\x1b[2;1;1;4$z");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b[1;2;1;3$z\x1b[1;2;1;3#|A");
        assert_eq!(t.replies.take(), b"\x1b[0m");
        assert_eq!(row_text(&t, 1), "   ─ Z");
        assert_eq!(row_text(&t, 2), "A───  ");
    }

    #[test]
    fn xterm_selective_rectangle_preserves_styles_and_protected_wide_text() {
        let mut t = term(8, 3, "\x1b[3;31m界\x1b[1\"q字\x1b[2\"q語Z".as_bytes());
        feed(&mut t, b"\x1b[1;2;1;5${");
        assert_wide_pairs(&t, 0);
        assert_eq!(t.grid.cell(0, 2).ch(), '字');
        for col in [0, 1, 4, 5] {
            assert_eq!(t.grid.cell(0, col).ch(), ' ');
            assert_eq!(t.grid.cell(0, col).width, 1);
        }
        feed(&mut t, b"\x1b[1;1;1;6#|");
        assert_eq!(t.replies.take(), b"\x1b[0;3;31m");
        feed(&mut t, b"\x1b[65;1;4;1;4$x");
        assert_wide_pairs(&t, 0);
        assert_eq!(row_text(&t, 0), "   A  Z ");
        feed(&mut t, b"\x1b[1;1;1;7$z");
        assert_eq!(row_text(&t, 0), "        ");
    }

    #[test]
    fn xterm_attribute_extent_and_reversal_are_cumulative() {
        let mut t = term(6, 3, b"\x1b[3;31m\x1b[65$x\x1b[1;2;2;4;1;4$r");
        feed(&mut t, b"\x1b[1;2;1;6#|\x1b[2;1;2;4#|\x1b[2;5;2;6#|");
        assert_eq!(t.replies.take(), b"\x1b[0;1;3;4;31m\x1b[0;1;3;4;31m\x1b[0;3;31m");
        feed(&mut t, b"\x1b[2*x\x1b[1;2;2;4;0;5;7$t\x1b[1;2;2;4#|\x1b[1;6;1;6#|\x1bP$q*x\x1b\\");
        assert_eq!(t.replies.take(), b"\x1b[0;3;31m\x1b[0;1;3;4;31m\x1bP1$r2*x\x1b\\");
        assert_eq!(t.grid.pen_sgr(), "0;3;31");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[1;2;2;4;7;7$t\x1b[1;2;2;4;1;22$r");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn xterm_rectangle_copy_handles_overlap_origin_and_clipped_wide_glyphs() {
        let mut t = term(6, 5, b"\x1b[2;4r\x1b[?6hABCDEF\r\nGHIJKL\r\nMNOPQR");
        feed(&mut t, b"\x1b[1;1;2;5;1;2;2;1$v");
        assert_eq!(row_text(&t, 2), "GABCDE");
        assert_eq!(row_text(&t, 3), "MGHIJK");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (3, 6));
        feed(&mut t, "\x1b[1;1H界語\x1b[1;2;1;4;1;3;5;1$v".as_bytes());
        assert_eq!(row_text(&t, 3), "MGHI  ");
        assert_wide_pairs(&t, 3);
        assert_eq!(row_text(&t, 4), "      ");
    }

    #[test]
    fn xterm_column_edits_stay_within_vertical_margins() {
        let mut t = term(6, 4, b"abcdef\r\n123456\r\nABCDEF\r\n987654\x1b[2;3r\x1b[2;2H\x1b[2'}");
        assert_eq!(row_text(&t, 1), "1  234");
        assert_eq!(row_text(&t, 2), "A  BCD");
        feed(&mut t, b"\x1b['~");
        assert_eq!(row_text(&t, 1), "1 234 ");
        assert_eq!(row_text(&t, 2), "A BCD ");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 1));
        feed(&mut t, b"\x1b[H\x1b[2'~");
        assert_eq!(row_text(&t, 0), "abcdef");
        assert_eq!(row_text(&t, 1), "1 234 ");
        assert_eq!(row_text(&t, 3), "987654");
    }

    #[test]
    fn xterm_cancelled_strings_do_not_reply_or_commit_partial_state() {
        let mut t = term(12, 5, b"\x1b]2;original\x07");
        for prefix in [b"\x1bP$qm".as_slice(), b"\x1bP+q544e", b"\x1b]4;1;?", b"\x1b]2;replacement"] {
            for cancel in [b"\x18".as_slice(), b"\x1a", b""] {
                feed(&mut t, prefix);
                feed(&mut t, cancel);
                feed(&mut t, b"\x1b");
                assert!(t.replies.take().is_empty());
                feed(&mut t, b"[5n");
                assert_eq!(t.replies.take(), b"\x1b[0n");
                assert_eq!(t.grid.window_title.as_deref(), Some("original"));
            }
        }
        feed(&mut t, b"\x1bP$q*|\x1b");
        assert!(t.replies.take().is_empty());
        feed(&mut t, b"\\\x1bP$q q\x9c");
        assert!(t.replies.take().starts_with(b"\x1bP1$r5*|\x1b\\\x1bP1$r"));
    }

    #[test]
    fn xterm_scroll_controls_do_not_confuse_mouse_tracking_and_scrolling() {
        let mut t = term(6, 4, b"abcdef\r\n123456\r\nABCDEF\r\n987654\x1b[2;3r\x1b[2;2H");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[1;2;3;4;5T\x1b[1;2;3M");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b[2 @\x1b[ A");
        assert_eq!(row_text(&t, 1), " 3456 ");
        assert_eq!(row_text(&t, 2), " CDEF ");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (1, 1));
        feed(&mut t, b"\x1b6\x1b6");
        assert_eq!(row_text(&t, 1), "  3456");
        feed(&mut t, b"\x1b[6G\x1b9");
        assert_eq!(row_text(&t, 2), " CDEF ");
        feed(&mut t, b"\x1b[^");
        assert_eq!(row_text(&t, 1), "      ");
        assert_eq!(row_text(&t, 2), " 3456 ");
        assert_eq!(row_text(&t, 0), "abcdef");
        assert_eq!(row_text(&t, 3), "987654");
    }

    #[test]
    fn xterm_hidden_attribute_has_its_own_rectangular_controls() {
        let mut t = term(5, 2, b"test\x1b[2*x\x1b[1;1;1;4;8;0$r\x1b[1;1;1;4#|");
        assert_eq!(t.replies.take(), b"\x1b[0;8m");
        feed(&mut t, b"\x1b[1;1;1;2;8$t\x1b[1;3;1;4;28$r\x1b[1;1;1;4#|");
        assert_eq!(t.replies.take(), b"\x1b[0m");
    }

    #[test]
    fn xterm_stream_attributes_skip_unoccupied_line_ends() {
        let mut t = term(6, 3, b"A B\x1b[1;1;3;6;7$r");
        feed(&mut t, b"\x1b[1;1;1;3#|\x1b[1;4;1;6#|\x1b[2;1;3;6#|");
        assert_eq!(t.replies.take(), b"\x1b[0;7m\x1b[0m\x1b[0m");
        feed(&mut t, b"\x1b[2*x\x1b[1;1;3;6;7$r\x1b[#|");
        assert_eq!(t.replies.take(), b"\x1b[0;7m");
    }

    #[test]
    fn xterm_dcs_modifier_and_extent_reports_follow_current_settings() {
        let mut t = term(8, 3, b"\x1b[>4;2m\x1b[2*x");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1bP$q>4m\x1b\\\x1bP$q*x\x1b\\\x1bP$q*|\x1b\\");
        assert_eq!(t.replies.take(), b"\x1bP1$r>4;2m\x1b\\\x1bP1$r2*x\x1b\\\x1bP1$r3*|\x1b\\");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b[!p\x1bP$q>4m\x1b\\\x1bP$q*x\x1b\\");
        assert_eq!(t.replies.take(), b"\x1bP1$r>4;0m\x1b\\\x1bP1$r0*x\x1b\\");
    }

    #[test]
    fn urxvt_position_and_parameter_queries() {
        let mut t = term(18, 5, b"\x1b[4;10H\x1b[3j\x1b[2k\x1b[6n\x1b[j\x1b[k\x1b[6n");
        assert_eq!(t.replies.take(), b"\x1b[2;7R\x1b[1;6R");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[x\x1b[1x\x1b[2x\x1b[1;2x\x1b[1:2x");
        assert_eq!(t.replies.take(), b"\x1b[2;1;1;128;128;1;0x\x1b[3;1;1;128;128;1;0x");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn urxvt_dynamic_colors_share_slots_and_preserve_query_numbers() {
        let mut t = term(8, 4, b"\x1b]39;#112233\x07\x1b]49;#223344\x1b\\");
        assert_eq!(t.grid.colors.fg, Some((17, 34, 51)));
        assert_eq!(t.grid.colors.bg, Some((34, 51, 68)));
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]39;?\x07\x1b]49;?\x1b\\\x1b]10;?;?\x07");
        assert_eq!(t.replies.take(), b"\x1b]39;rgb:1111/2222/3333\x07\x1b]49;rgb:2222/3333/4444\x1b\\\x1b]10;rgb:1111/2222/3333\x07\x1b]11;rgb:2222/3333/4444\x07");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b]110\x07\x1b]111\x07");
        assert!(t.grid.colors.fg.is_none() && t.grid.colors.bg.is_none());
    }

    #[test]
    fn urxvt_toggle_does_not_overwrite_saved_modes() {
        let mut t = term(8, 4, b"\x1b[?1;2004s\x1b[?1;2004;9999t");
        assert!(t.grid.application_cursor_keys() && t.grid.modes.bracketed_paste);
        feed(&mut t, b"\x1b[?1r\x1b[?2004t");
        assert!(!t.grid.application_cursor_keys() && !t.grid.modes.bracketed_paste);
        feed(&mut t, b"\x1b[?1049;2026t");
        assert!(!t.grid.is_alternate_screen() && !t.grid.synchronized_update());
    }

    #[test]
    fn urxvt_mouse_formats_are_independent_and_reset_motion() {
        let mut t = term(8, 4, b"\x1b[?1003h");
        t.clear_dirty();
        t.grid.output_changed = false;
        assert!(t.motion_report_changed((3, 1, 35)));
        feed(&mut t, b"\x1b[?1005;1015h\x1b[?1005s\x1b[?1005t\x1b[?1005$p\x1b[?1005r\x1b[?1005$p");
        assert_eq!(t.replies.take(), b"\x1b[?1005;2$y\x1b[?1005;1$y");
        assert!(t.motion_report_changed((3, 1, 35)));
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        t.reset_enhanced_modes();
        assert_eq!(t.grid.is_mode_set(1005), Some(false));
    }

    #[test]
    fn urxvt_keypad_selectors_share_one_mode() {
        let mut t = term(8, 4, b"\x1b=\x1b[?66$p\x1b[?66s\x1b>\x1b[?66$p\x1b[?66r\x1b[?66$p");
        assert_eq!(t.replies.take(), b"\x1b[?66;1$y\x1b[?66;2$y\x1b[?66;1$y");
        t.reset_enhanced_modes();
        assert_eq!(t.grid.is_mode_set(66), Some(false));
        feed(&mut t, b"\x1b[?66h\x1b[!p");
        assert_eq!(t.grid.is_mode_set(66), Some(false));
    }

    #[test]
    fn urxvt_follow_only_on_edits_while_enabled() {
        let mut t = term(8, 3, b"a\r\nb\r\nc\r\nd");
        assert!(t.scroll_back(1));
        feed(&mut t, b"X\x1b[?1010l\x1b[?1010$p\x1b]39;?\x07");
        assert!(t.replies.take().starts_with(b"\x1b[?1010;2$y"));
        assert_eq!(t.scroll_offset, 1);
        feed(&mut t, b"\x1b[6n\x1b[?1049l");
        assert_eq!(t.scroll_offset, 1);
        t.start_search();
        feed(&mut t, b"S");
        assert_eq!(t.scroll_offset, 1);
        t.end_search();
        feed(&mut t, b"Y\x1b[?1010h");
        assert_eq!(t.scroll_offset, 0);
        assert!(t.scroll_back(1));
        feed(&mut t, b"Z\x1b[?1011l");
        t.follow_input();
        assert_eq!(t.scroll_offset, 1);
        feed(&mut t, b"\x1b[?1011h");
        t.follow_input();
        assert_eq!(t.scroll_offset, 0);
    }

    #[test]
    fn urxvt_metrics_query_only() {
        let mut t = term(8, 3, b"");
        t.set_cell_size(8, 16);
        t.grid.cell_baseline = 12;
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]776;?\x07\x1b]776;123\x07\x1b]776;?\x1b\\");
        assert_eq!(t.replies.take(), b"\x1b]776;8;16;12\x07\x1b]776;8;16;12\x1b\\");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn vte_display_extent_and_status_queries_are_passive() {
        let mut t = term(80, 24, b"\x1b[3;10r\x1b[?6h");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[\"v\x1b[1$u\x1b[?25n\x1b[?26n\x1b[?62n\x1b[?63;42n\x1b[?75n\x1b[?85n");
        assert_eq!(t.replies.take(), b"\x1b[24;80;1;1;1\"w\x1bP0$s\x1b\\\x1b[?21n\x1b[?27;0;0;5n\x1b[0*{\x1bP42!~0000\x1b\\\x1b[?70n\x1b[?83n");
        feed(&mut t, b"\x1b[2\"v\x1b[0$u\x1b[1;2$u\x1b[?25:1n\x1b[?63;42;3n\x1b[?75;1n");
        assert!(t.replies.take().is_empty());
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        t.resize(43, 9);
        feed(&mut t, b"\x1b[\"v");
        assert_eq!(t.replies.take(), b"\x1b[9;43;1;1;1\"w");
    }

    #[test]
    fn vte_progress_updates_are_atomic_and_queries_are_passive() {
        let mut t = term(10, 3, b"");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]666;vte.progress.hint?;vte.progress.value?\x1b\\\x1b]666;vte.progress.hint=1\x07");
        assert_eq!(t.replies.take(), b"\x1b]666\x1b\\");
        feed(&mut t, b"\x1b]666;vte.progress.value=41\x1b\\");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b]666;vte.progress.hint=1\x1b");
        feed(&mut t, b"\\");
        assert_eq!(t.progress.visible().unwrap().1, 41);
        assert!(t.grid.output_changed);
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]666;vte.progress.value=10;vte.progress.value=41\x1b\\");
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1b]9;4;3;99\x07");
        assert_eq!(t.progress.visible().unwrap().1, 0);
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]666;vte.progress.value=56\x1b\\");
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1b]666;vte.progress.hint=4\x1b\\");
        assert_eq!(t.progress.visible().unwrap().1, 56);
        feed(&mut t, b"\x1b]666;vte.progress.value=101\x1b\\");
        assert!(t.progress.visible().is_none());
        feed(&mut t, b"\x1b]666;vte.progress.value=12;vte.progress.\x1b\\");
        assert!(t.progress.visible().is_none());
        feed(&mut t, b"\x1b]9;4;1;80\x07\x1bc");
        assert!(t.progress.visible().is_none());
    }

    #[test]
    fn gnome_link_ranges_preserve_case_and_balanced_paths() {
        let t = term(16, 10, b"HTTPS://x/a(b[c])! sftp://host/a(unfinished FTPS://[::1]/z file:/tmp/a https://x/?u=http://y");
        assert_eq!(t.visible_urls(), ["HTTPS://x/a(b[c])", "sftp://host/a", "FTPS://[::1]/z",
            "file:/tmp/a", "https://x/?u=http://y"]);
        assert_eq!(t.detect_url_at(1, 0).as_deref(), Some("HTTPS://x/a(b[c])"));
        assert_eq!(t.detect_url_at(1, 1), None);
        let t = term(50, 2, b"https://a/(x[y) https://a/b[c] 'https://a/z'");
        assert_eq!(t.visible_urls(), ["https://a/", "https://a/b[c]", "https://a/z"]);
        assert_eq!(t.detect_url_at(0, 12), None);
    }

    #[test]
    fn vte_mouse_tracking_excludes_history_and_offsets_pixels() {
        let mut t = term(10, 4, b"a\r\nb\r\nc\r\nd\r\ne\r\nf\x1b[?1003;1016h");
        t.set_cell_size(8, 16);
        assert!(t.scroll_back(2));
        assert!(t.motion_report_changed((9, 3, 35)));
        assert_eq!(t.live_mouse_position(1, 1, Some((9, 19))), None);
        assert!(t.motion_report_changed((9, 3, 35)));
        assert_eq!(t.live_mouse_position(1, 2, Some((9, 35))), Some((1, 0, Some((9, 3)))));
        assert_eq!(t.live_mouse_position(1, 3, None), Some((1, 1, None)));
        t.scroll_to_bottom();
        assert_eq!(t.live_mouse_position(1, 2, Some((9, 35))), Some((1, 2, Some((9, 35)))));
    }

    #[test]
    fn vte_fresh_line_starts_a_logical_line_once() {
        for text in [b"abc".as_slice(), b"abcd", b"abcde\r"] {
            let mut t = term(4, 4, text);
            let expected = t.grid.cursor_row + 1;
            feed(&mut t, b"\x1b]133;L\x1b\\\x1b]133;L\x07");
            assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (expected, 0));
            t.clear_dirty();
            t.grid.output_changed = false;
            feed(&mut t, b"\x1b]133;L\x07");
            assert!(!t.grid.output_changed && !t.has_dirty_rows());
        }
        let mut t = term(5, 2, b"old\r\nlast\x1b]133;L\x07\x1b]133;A\x07$ ");
        assert_eq!(t.grid.scrollback_len(), 1);
        assert_eq!(t.grid.cell(0, 0).ch(), 'l');
        assert_eq!(t.grid.cell(1, 0).ch(), '$');
        feed(&mut t, b"\x1b[?1049h\x1b[HA\x1b]133;L\x07");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 1));
    }

    #[test]
    fn fbterm_indexed_colors_share_the_osc_palette() {
        let mut t = term(10, 3, b"");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[1;196}\x1b[2;25}\x1b[1;256}\x1b[2;4;5}\x1b[1;4:5}\x1b[3;196;300;1;2}");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"X\x1b[3;196;17;34;51}\x1b]4;196;?\x07");
        let cell = t.grid.cell(0, 0);
        assert_eq!((cell.fg, cell.bg), (grid::Color::Indexed(196), grid::Color::Indexed(25)));
        assert_eq!(t.replies.take(), b"\x1b]4;196;rgb:1111/2222/3333\x07");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[3;196;17;34;51}");
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
    }

    #[test]
    fn fbterm_linux_palette_has_no_string_terminator() {
        let bytes = b"\x1b]Pa01Ff82X\x1b]4;10;?\x07\x1b]RY";
        for split in 0..=bytes.len() {
            let mut t = term(10, 3, &bytes[..split]);
            feed(&mut t, &bytes[split..]);
            assert_eq!(t.replies.take(), b"\x1b]4;10;rgb:0101/ffff/8282\x07");
            assert_eq!(t.grid.custom_palette[10], None);
            assert_eq!((t.grid.cell(0, 0).ch(), t.grid.cell(0, 1).ch()), ('X', 'Y'));
        }
        let t = term(10, 3, b"\x1b]P012\x18A\x1b]P012\x1b[31mB\x1b]P01Z");
        assert_eq!(t.grid.custom_palette[0], None);
        assert_eq!(t.grid.cell(0, 1).fg, grid::Color::Indexed(1));
        assert_eq!(t.grid.cell(0, 2).ch(), 'Z');
    }

    #[test]
    fn fbterm_compact_background_pass_checks_live_and_history_styles() {
        let mut t = term(20, 3, b"\x1b[1;31mold\r\n\x1b[0mlive\r\n\x1b[44mblue\r\n\x1b[0;4:3mwave");
        assert!(t.scroll_back(1));
        for (row, skip) in [true, true, false, false].into_iter().enumerate() {
            let line = t.grid.display_row(row, t.scroll_offset).unwrap();
            assert_eq!(line.foreground_only(), skip, "row {row}");
        }
        for bytes in [b"\x1b[7mreverse".as_slice(), b"\x1b]8;;https://example.org\x07link", b"\x1b[4mline"] {
            let t = term(20, 3, bytes);
            assert!(!t.grid.display_row(0, 0).unwrap().foreground_only());
        }
    }

    #[test]
    fn fbterm_equal_palette_colors_do_not_repaint_or_lose_overrides() {
        let mut t = term(10, 3, b"");
        t.clear_dirty();
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b[3;196;255;0;0}\x1b]104;196\x07\x1b]P9ff0000");
        assert_eq!(t.grid.custom_palette[9], Some((255, 0, 0)));
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b]R");
        assert_eq!(t.grid.custom_palette[9], None);
        assert!(!t.grid.output_changed && !t.has_dirty_rows());
        feed(&mut t, b"\x1b]P9ff0000");
        t.grid.set_ansi_palette([[0.0, 0.0, 0.0, 1.0]; 16]);
        assert_eq!(t.grid.get_palette_color(9), (255, 0, 0));
        feed(&mut t, b"\x1b]R");
        assert_eq!(t.grid.get_palette_color(9), (0, 0, 0));
        assert!(t.grid.output_changed && t.has_dirty_rows());
    }

    #[test]
    fn batch_colors_share_slots_and_do_not_repaint_queries() {
        let mut t = term(8, 3, b"\x1b[?2031h\x1b]10;#102030\x07\x1b]4;1;#aabbcc\x07");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]21;foreground=?;1=?;nonsense=?\x07");
        assert_eq!(t.replies.take(), b"\x1b]21;foreground=rgb:10/20/30;1=rgb:aa/bb/cc;unknown=bm9uc2Vuc2U\x07");
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1b]30001\x07\x1b]21;background=#ffffff;background=#000000;background=#ffffff;1=#123456;cursor=#121212\x07");
        assert_eq!(t.replies.take(), b"\x1b[?997;2n");
        assert_eq!(t.grid.get_palette_color(1), (18, 52, 86));
        feed(&mut t, b"\x1b]30001\x07\x1b]21;1;cursor\x07\x1b]30101\x07");
        assert_eq!(t.grid.colors.cursor, Some((18, 18, 18)));
        feed(&mut t, b"\x1b]30101\x07");
        assert_eq!(t.replies.take(), b"\x1b[?997;1n");
        assert_eq!(t.grid.get_palette_color(1), (170, 187, 204));
        assert_eq!(t.grid.colors.cursor, None);
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]30101\x07");
        assert!(!t.grid.output_changed);
        for _ in 0..20 { feed(&mut t, b"\x1b]30001\x07"); }
        assert_eq!(t.grid.color_stack.len(), 16);
        assert!(term(8, 3, b"").grid.color_stack.is_empty());
        t.grid.reset();
        assert!(t.grid.color_stack.is_empty());
    }

    #[test]
    fn pointer_queries_are_passive_and_screen_local() {
        let mut t = term(10, 3, b"\x1b]22;text\x07\x1b]22;>pointer,wait\x07\x1b]22;<\x07");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]22;?__current__,__default__,text,bogus\x1b\\");
        assert_eq!(t.replies.take(), b"\x1b]22;pointer,crosshair,1,0\x1b\\");
        assert!(!t.grid.output_changed);
        feed(&mut t, b"\x1b[?1049h\x1b]22;?__current__\x07\x1b]22;wait\x07\x1b[?1049l\x1b]22;<\x07");
        assert_eq!(t.replies.take(), b"\x1b]22;0\x07");
        assert_eq!(t.grid.pointer_shape().name(), "text");
        t.grid.reset();
        assert!(t.grid.pointers.iter().all(Vec::is_empty));
    }

    #[test]
    fn indexed_refresh_reuses_rgba_and_ignores_unused_colors() {
        let mut t = term(8, 3, b"\x1b_Ga=t,i=7,f=16,s=1,v=1,q=2;AX8=\x1b\\");
        let ptr = t.images.get(7).unwrap().data.as_ptr();
        t.dirty_image_ids.clear();
        feed(&mut t, b"\x1b]21;2=#112233\x07");
        assert!(t.dirty_image_ids.is_empty());
        feed(&mut t, b"\x1b]21;1=#123456\x07");
        assert!(t.dirty_image_ids.contains(&7));
        assert_eq!(t.images.get(7).unwrap().data.as_ptr(), ptr);
        assert_eq!(t.images.get(7).unwrap().data, [18, 52, 86, 127]);
    }

    #[test]
    fn unplaced_previews_are_evicted_first() {
        let mut t = term(8, 3, b"\x1b_Ga=t,i=1,f=24,s=1,v=1;AAAA\x1b\\");
        for id in 2..100 {
            feed(&mut t, format!("\x1b_Ga=t,i={id},N=1,f=24,s=1,v=1;AAAA\x1b\\").as_bytes());
        }
        t.images.placed.insert(2);
        for _ in 3..100 { assert!(t.images.evict_one(None)); }
        assert!(t.images.contains(1) && t.images.contains(2));
        assert!(t.images.evict_one(None));
        assert!(t.images.contains(2));
    }

    #[test]
    fn past_output_tracks_prompt_across_reflow() {
        let mut t = term(12, 3, b"\x1b]133;A\x07$ one\r\n\x1b]133;C\x07abcdefghi\r\n\x1b]133;D\x07\x1b]133;A\x07$ two\r\n\x1b]133;C\x07two\r\n\x1b]133;D\x07\x1b]133;A\x07$ ");
        assert_eq!(t.last_output_text().as_deref(), Some("two\n"));
        t.scroll_offset = t.grid.prompt_offset(0, true);
        assert_eq!(t.last_output_text().as_deref(), Some("abcdefghi\n"));
        t.resize(6, 3);
        t.scroll_offset = t.grid.scrollback_len();
        assert_eq!(t.last_output_text().as_deref(), Some("abcdefghi\n"));
        t.scroll_offset -= 1;
        assert_eq!(t.last_output_text(), None);
        feed(&mut t, b"\x1b[3J");
        assert_eq!(t.grid.command_at_prompt(1), None);
        assert!(t.grid.shell.commands.iter().all(|cmd| cmd[0].0 >= t.grid.scrollback_total()));
    }

    #[test]
    fn evicted_prompts_never_copy_the_newest_command() {
        let mut t = term(12, 2, b"");
        t.grid = grid::Grid::with_scrollback(12, 2, 4);
        for i in 0..260 {
            feed(&mut t, format!("\x1b]133;A\x07$ {i}\r\n\x1b]133;C\x07value{i}\r\n\x1b]133;D\x07").as_bytes());
        }
        assert!(t.grid.shell.commands.len() <= 256);
        t.scroll_offset = t.grid.prompt_offset(0, true);
        assert_eq!(t.last_output_text().as_deref(), Some("value259\n"));
        t.scroll_offset = t.grid.prompt_offset(t.scroll_offset, true);
        assert_eq!(t.last_output_text().as_deref(), Some("value258\n"));
        t.scroll_offset = t.grid.scrollback_len();
        assert_eq!(t.last_output_text(), None);
    }

    #[test]
    fn osc_99_follows_the_kitty_notification_spec() {
        // Chunks concatenate; base64 payloads decode.
        let t = term(10, 3, b"\x1b]99;i=1:d=0;Hello \x1b\\\x1b]99;i=1:d=0;world\x1b\\\x1b]99;i=1:p=body:e=1;Ym9keTsgMQ==\x1b\\");
        let n = t.notifications.back().unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("Hello world", "body; 1"));
        // p=close drops a pending notification instead of showing it.
        let t = term(10, 3, b"\x1b]99;i=2:d=0;x\x1b\\\x1b]99;i=2:p=close;\x1b\\");
        assert!(t.notifications.is_empty() && t.pending_notifications.is_empty());
        // Payload with ';'
        let t = term(10, 3, b"\x1b]99;;Build done; 3 warnings\x1b\\");
        assert_eq!(t.notifications.back().unwrap().title, "Build done; 3 warnings");
    }

    #[test]
    fn osc_99_discards_unfinished_messages_while_disabled() {
        let mut t = term(10, 3, b"\x1b]99;i=live;shown\x07\x1b]99;i=job:d=0;before\x07");
        t.set_notifications_enabled(false);
        assert!(t.pending_notifications.is_empty());
        feed(&mut t, b"\x1b]99;i=job:d=0;hidden\x07\x1b]99;i=live:p=close;\x07");
        assert!(t.pending_notifications.is_empty());
        assert!(t.notifications[0].live.is_none());
        feed(&mut t, b"\x1b]99;i=check:p=?;\x07");
        assert!(t.pty_response.starts_with(b"\x1b]99;i=check:p=?;"));
        t.set_notifications_enabled(true);
        feed(&mut t, b"\x1b]99;i=job;after\x07");
        assert_eq!(t.notifications.len(), 2);
        assert_eq!(t.notifications[1].title, "after");
    }

    #[test]
    fn osc_99_bounds_each_field_at_a_utf8_boundary() {
        let mut t = term(10, 3, b"");
        let chunk = "x".repeat(32 * 1024 - 1);
        for field in ["title", "body"] {
            for _ in 0..2 {
                feed(&mut t, format!("\x1b]99;i=job:p={field}:d=0;{chunk}\x07").as_bytes());
            }
        }
        feed(&mut t, "\x1b]99;i=job:d=0;A完了\x07\x1b]99;i=job:d=0;Z\x07\x1b]99;i=job:p=body;ok!\x07".as_bytes());
        let n = t.notifications.back().unwrap();
        assert_eq!(n.title.len(), 64 * 1024 - 1);
        assert!(n.title.ends_with('A'));
        assert_eq!(n.body.len(), 64 * 1024);
        assert!(n.body.ends_with("ok"));
    }

    #[test]
    fn osc_99_complete_messages_do_not_evict_pending_chunks() {
        let mut t = term(10, 3, b"");
        for id in 0..32 {
            feed(&mut t, format!("\x1b]99;i={id}:d=0;part\x07").as_bytes());
        }
        feed(&mut t, b"\x1b]99;;standalone\x07\x1b]99;i=other;done\x07");
        assert_eq!(t.pending_notifications.len(), 32);
        feed(&mut t, b"\x1b]99;i=new:d=0;part\x07");
        assert_eq!(t.pending_notifications.len(), 32);
        assert!(t.pending_notifications.contains_key("new"));
    }

    #[test]
    fn osc_notification_dialects_preserve_text_and_ignore_invalid_progress() {
        let mut t = term(10, 3, b"\x1b]9;4;1;42\x07");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]9;4;5;20\x07\x1b]9;4;bad\x07\x1b]9;3;title\x07");
        feed(&mut t, b"\x1b]777;notify;incomplete\x07\x1b]777;other;a;b\x07");
        assert!(t.notifications.is_empty() && !t.grid.output_changed);
        assert_eq!(t.progress.visible().unwrap().1, 42);
        feed(&mut t, b"\x1b]9;4\x07");
        assert_eq!(t.notifications.back().unwrap().title, "4");
        feed(&mut t, b"\x1b]777;notify;Job;");
        feed(&mut t, "完了;;ok;\x1b\\".as_bytes());
        let n = t.notifications.back().unwrap();
        assert_eq!((&*n.title, &*n.body), ("Job", "完了;;ok;"));
        t.set_notifications_enabled(false);
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]777;notify;Job;silent\x07");
        assert_eq!(t.notifications.len(), 2);
        assert!(!t.grid.output_changed);
    }

    #[test]
    fn osc_7_distinguishes_kitty_paths_from_file_urls() {
        let mut t = term(10, 3, b"");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]7;KITTY-SHELL-CWD://host/a%20;b?#\x07");
        assert_eq!(t.current_directory.as_deref(), Some("/a%20;b?#"));
        feed(&mut t, b"\x1b]7;File:///a%20b%23%3f?ignored#fragment\x07");
        assert_eq!(t.current_directory.as_deref(), Some("/a b#?"));
        feed(&mut t, b"\x1b]7;/a://literal?#\x07");
        assert_eq!(t.current_directory.as_deref(), Some("/a://literal?#"));
        assert!(!t.grid.output_changed);
    }

    #[test]
    fn osc_9_4_percent_is_optional() {
        let mut t = term(10, 3, b"\x1b]9;4;1;40\x07");
        assert_eq!(t.progress.visible(), Some((1, 40)));
        feed(&mut t, b"\x1b]9;4;3\x07");
        assert_eq!(t.progress.visible().map(|p| p.0), Some(3));
        feed(&mut t, b"\x1b]9;4;0\x07");
        assert!(t.progress.visible().is_none());
    }

    #[test]
    fn kana_mark_widths() {
        // Halfwidth marks take a cell each. Combining marks share the kana's cells.
        for text in ["ｶﾞ", "ﾊﾟ", "か\u{3099}", "は\u{309A}"] {
            let t = term(10, 3, format!("{text}x").as_bytes());
            assert_eq!(t.grid.cell(0, 2).ch(), 'x', "{text}");
            assert_eq!(t.grid.cursor_col, 3);
        }
    }

    #[test]
    fn unicode_18_cell_widths() {
        // Trigram, CJK stroke, Jurchen, Jurchen radical and lighthouse.
        for ch in ['\u{2630}', '\u{31E5}', '\u{18E00}', '\u{191A0}', '\u{1F6D9}'] {
            let t = term(10, 3, format!("{ch}x").as_bytes());
            assert_eq!(t.grid.cell(0, 0).width, 2, "{ch:?}");
            assert_eq!(t.grid.cell(0, 1).width, 0);
            assert_eq!(t.grid.cell(0, 2).ch(), 'x');
            assert_eq!(t.grid.cursor_col, 3);
        }
        let t = term(10, 3, "\u{1FAF9}\u{1F3FD}x".as_bytes());
        assert_eq!(t.grid.cell(0, 0).grapheme.as_str(), "\u{1FAF9}\u{1F3FD}");
        assert_eq!(t.grid.cell(0, 2).ch(), 'x');
    }

    #[test]
    fn emoji_widths_and_sequences() {
        let w = |t: &Terminal, col| t.grid.cell(0, col).width;
        // Text-default pictographs keep width 1 (UAX #11).
        let t = term(10, 3, "\u{1F5A5}x".as_bytes());
        assert_eq!((w(&t, 0), t.grid.cell(0, 1).ch()), (1, 'x'));
        let t = term(10, 3, "\u{1F600}x".as_bytes());
        assert_eq!((w(&t, 0), t.grid.cell(0, 2).ch()), (2, 'x'));
        // ZWJ sequences with text-default parts stay one cluster.
        let t = term(10, 3, "\u{1F468}\u{200D}\u{2695}\u{FE0F}x".as_bytes());
        assert_eq!(t.grid.cell(0, 0).grapheme.as_str(), "\u{1F468}\u{200D}\u{2695}\u{FE0F}");
        assert_eq!(t.grid.cell(0, 2).ch(), 'x');
        // A lone skin tone is shown, not dropped or glued to a letter.
        let t = term(10, 3, " \u{1F3FD}a\u{1F3FD}".as_bytes());
        assert_eq!(t.grid.cell(0, 1).ch(), '\u{1F3FD}');
        assert_eq!(t.grid.cell(0, 3).grapheme.as_str(), "a");
        assert_eq!(t.grid.cell(0, 4).ch(), '\u{1F3FD}');
        // A stray ZWJ does not join across a cursor move.
        let t = term(10, 3, "\u{1F468}\u{200D}\r\n\u{1F600}".as_bytes());
        assert_eq!(t.grid.cell(1, 0).ch(), '\u{1F600}');
        assert_eq!(t.grid.cell(0, 0).grapheme.as_str(), "\u{1F468}\u{200D}");
        // Nothing joins to the end of a row that did not wrap.
        let t = term(10, 3, "ab\r\n\u{0301}".as_bytes());
        assert_eq!(t.grid.cell(0, 1).grapheme.as_str(), "b");
        // Skin tones join text-default bases and widen them.
        let t = term(10, 3, "\u{270C}\u{1F3FD}x\u{1F590}\u{1F3FD}y".as_bytes());
        assert_eq!(t.grid.cell(0, 0).grapheme.as_str(), "\u{270C}\u{1F3FD}");
        assert_eq!((w(&t, 0), t.grid.cell(0, 2).ch()), (2, 'x'));
        assert_eq!(t.grid.cell(0, 3).grapheme.as_str(), "\u{1F590}\u{1F3FD}");
        assert_eq!((w(&t, 3), t.grid.cell(0, 5).ch()), (2, 'y'));
        // VS16 after bases from emoji-variation-sequences.txt
        for base in ['\u{00A9}', '\u{23EF}', '\u{1F170}', '1'] {
            let t = term(10, 3, format!("{base}\u{FE0F}x").as_bytes());
            assert_eq!((w(&t, 0), t.grid.cell(0, 2).ch()), (2, 'x'), "{base:?}");
        }
        // VS16 widens emoji bases only.
        let t = term(10, 3, "a\u{FE0F}x\u{2764}\u{FE0F}y".as_bytes());
        assert_eq!((w(&t, 0), t.grid.cell(0, 1).ch()), (1, 'x'));
        assert_eq!((w(&t, 2), t.grid.cell(0, 4).ch()), (2, 'y'));
    }

    #[test]
    fn csi_and_esc_gaps() {
        // CHT / CBT / HPA / HPR / VPR
        let t = term(40, 5, b"\x1b[2I");
        assert_eq!(t.grid.cursor_col, 16);
        let t = term(40, 5, b"\x1b[20G\x1b[2Z");
        assert_eq!(t.grid.cursor_col, 8);
        let t = term(40, 5, b"\x1b[5`\x1b[2a\x1b[3e");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (3, 6));
        // Tab stops survive a column resize.
        let mut t = term(40, 5, b"\x1b[3g\x1b[5G\x1bH\r");
        t.grid.resize(50, 5);
        feed(&mut t, b"\t");
        assert_eq!(t.grid.cursor_col, 4);
        // Invalid DECSTBM leaves the cursor alone.
        let t = term(10, 5, b"\x1b[3;4H\x1b[4;2r");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (2, 3));
        // Unknown SCS designators select ASCII.
        let t = term(10, 5, b"\x1b(0\x1b(Aq");
        assert_eq!(t.grid.cell(0, 0).ch(), 'q');
        // DECALN
        let t = term(4, 2, b"ab\x1b#8");
        assert_eq!(row_text(&t, 1), "EEEE");
        // LNM, multiple SM params
        let t = term(10, 5, b"\x1b[4;20hab\ncd");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col, t.grid.modes.insert_mode), (1, 2, true));
        // IL moves to the left margin.
        let t = term(10, 5, b"abc\x1b[L");
        assert_eq!(t.grid.cursor_col, 0);
        // DECRC without DECSC homes and resets the rendition.
        let t = term(10, 5, b"\x1b[3;3H\x1b[1m\x1b8");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 0));
        // Out-of-range SGR colors are ignored, and do not leak into SGR codes.
        let t = term(10, 5, b"\x1b[38;2;256;0;1mx");
        assert!(!t.grid.cell(0, 0).attrs.contains(grid::CellAttrs::BOLD));
        // XTWINOPS title stack and DECXCPR
        let mut t = term(10, 5, b"\x1b]2;one\x07\x1b[22;0t\x1b]2;two\x07\x1b[23;0t");
        assert_eq!(t.grid.window_title.as_deref(), Some("one"));
        feed(&mut t, b"\x1b[2;3H\x1b[?6n");
        assert_eq!(t.pty_response, b"\x1b[?2;3;1R");
        feed(&mut t, b"\x1b[c");
        assert_eq!(t.pty_response, b"\x1b[?62;4;22c");
        feed(&mut t, b"\x1b[1c");
        assert!(t.pty_response.is_empty());
    }

    #[test]
    fn kitty_keyboard_stacks_are_per_screen() {
        let mut t = term(10, 5, b"\x1b[>1u\x1b[?1049h");
        assert_eq!(t.grid.keyboard.kitty_flags, 0);
        feed(&mut t, b"\x1b[>5u\x1b[?1049l");
        assert_eq!((t.grid.keyboard.kitty_flags, t.grid.keyboard.kitty_stack.len()), (1, 1));
        // A full stack drops its oldest entry.
        let mut kb = grid::KeyboardState::default();
        for flags in 1..=300 {
            kb.kitty_push(flags);
        }
        kb.kitty_pop(1);
        assert_eq!(kb.kitty_flags, 299);
        assert_eq!(kb.kitty_stack.len(), 255);
    }

    #[test]
    fn decrqss_reports_the_current_sgr() {
        // The DECRQSS reply is written at ST, after which the captured
        // buffer is reused, so check the serialized state directly.
        let t = term(10, 5, b"\x1b[1;3;4:3;31;48;5;200;58;2;1;2;3m");
        assert_eq!(t.grid.pen_sgr(), "0;1;3;4:3;31;48;5;200;58;2;1;2;3");
        let t = term(10, 5, b"\x1b[94;101m");
        assert_eq!(t.grid.pen_sgr(), "0;94;101");
        let t = term(10, 5, b"\x1b[1m\x1b[0m");
        assert_eq!(t.grid.pen_sgr(), "0");
    }

    #[test]
    fn osc66_and_sixel_rect_erase_mark_output_changed() {
        let mut t = term(10, 5, b"");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]66;w=2;A\x1b\\");
        assert!(t.grid.output_changed);

        feed(&mut t, b"\x1b[2;1H");
        t.grid.place_image(1, 0, 20, 20, 10, 20, grid::ImageMode::SixelBelow, 0, 0, 0, 0, 0, 0, 0, 0, 0);
        t.grid.output_changed = false;
        // DECERA over already-blank cells still removes the Sixel and must trigger a redraw.
        feed(&mut t, b"\x1b[2;1;2;2$z");
        assert!(t.grid.image_placements.is_empty());
        assert!(t.grid.output_changed);
    }

    #[test]
    fn vte_indeterminate_progress_is_visible_without_value() {
        let mut t = term(10, 5, b"");
        t.grid.output_changed = false;
        feed(&mut t, b"\x1b]666;vte.progress.hint=3\x1b\\");
        assert_eq!(t.progress.visible(), Some((3, 0)));
        assert!(t.grid.output_changed);
    }

    #[test]
    fn inline_kitty_image_scrolls_inside_partial_scroll_region() {
        let mut t = term(10, 8, b"\x1b[3;6r\x1b[5;1H");
        t.grid.place_image(
            1, 1, 20, 60, 10, 20,
            grid::ImageMode::Kitty { no_cursor_move: false, named: true },
            0, 0, 0, 0, 0, 0, 0, 0, 0,
        );
        assert_eq!(t.grid.image_placements.len(), 1);
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.height_cells, p.clipped_top), (3, 3, 0));
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (5, 2));
    }

    #[test]
    fn url_ranges_reject_embedded_file_scheme_prefixes() {
        assert!(Terminal::url_ranges("profile:/etc/passwd").is_empty());
        assert!(Terminal::url_ranges("Makefile:/tmp/a").is_empty());
        assert_eq!(
            Terminal::url_ranges("(file:/etc/passwd) url=https://example.com"),
            vec![1..17, 23..42]
        );
    }

    #[test]
    fn select_word_and_line_clear_stale_drag_anchor() {
        let mut t = term(10, 3, b"one two\r\nthree four");
        let drag = CopyModeState {
            selecting: true, ..CopyModeState::new(0, 2)
        };
        t.project_drag(&drag);
        assert_eq!(t.get_selection_text(), "one");
        t.select_word(1, 0, " ", false);
        assert_eq!(t.get_selection_text(), "three");
        t.project_drag(&drag);
        t.select_line(1);
        assert_eq!(t.get_selection_text(), "three four");
        t.project_drag(&drag);
        t.start_selection(1, 0, false);
        assert_eq!(t.get_selection_text(), "t");
    }

    #[test]
    fn a_cancelled_status_query_sends_no_reply() {
        // This header is not in the front end's table, so vte parses it.
        let reply = |bytes: &[u8]| {
            let mut t = term(10, 3, b"");
            feed(&mut t, bytes);
            t.replies.take()
        };
        assert!(!reply(b"\x1bP1$qm\x1b\\").is_empty());
        for end in [&b"\x18"[..], b"\x1b\x18", b"\x1b\x1a", b"\x1b7"] {
            let reply = reply(&[b"\x1bP1$qm", end].concat());
            assert!(reply.is_empty(), "{end:?}: {reply:?}");
        }
    }

    #[test]
    fn eviction_between_search_slices_does_not_scan_rows_twice() {
        let mut t = Terminal::test_with_scrollback(10, 2, 1029);
        // One logical line leaves the plain-row path until it is cut into
        // chunks. The plain rows after it take the direct path.
        feed(&mut t, format!("界{}", "b".repeat(8300)).as_bytes());
        for _ in 0..200 { feed(&mut t, b"\r\na"); }
        t.start_search();
        t.append_search_text("a");
        t.begin_search(SearchAction::Submit);
        // An expired deadline yields every 32 rows, past the long line.
        for _ in 0..30 { t.scan_search(Some(std::time::Instant::now())); }
        assert!(t.search_pending());
        for _ in 0..900 { feed(&mut t, b"\r\nc"); }
        while t.search_pending() { t.advance_search(); }
        let kept = t.search.as_ref().unwrap().matches.len();
        t.execute_search();
        assert_eq!(kept, t.search.as_ref().unwrap().matches.len());
    }

    #[test]
    fn copy_mode_selection_replaces_an_older_drag() {
        for leave in [false, true] {
            let mut t = term(10, 3, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
            t.selection = Some(Selection { anchor_row: 1, anchor_col: 0, end_row: 2, end_col: 2, block: false });
            t.enter_copy_mode();
            // One end leaves the view, so the original ends are kept.
            t.scroll_back(1);
            assert_eq!(t.get_selection_text(), "five\nsix");
            if leave {
                t.exit_copy_mode();
                t.selection = Some(Selection { anchor_row: 2, anchor_col: 0, end_row: 2, end_col: 9, block: false });
            } else {
                t.copy_mode_toggle_selection(false);
                t.copy_mode_goto_line_start();
            }
            assert_eq!(t.get_selection_text(), "five");
        }
    }

    #[test]
    fn keyboard_selection_extends_one_that_starts_off_screen() {
        let mut t = term(10, 3, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
        t.scroll_back(3);
        t.selection = Some(Selection { anchor_row: 0, anchor_col: 0, end_row: 1, end_col: 9, block: false });
        t.scroll_forward(1);
        assert_eq!(t.get_selection_text(), "one\ntwo");
        t.selection.as_mut().unwrap().end_row += 1;
        t.selection_end_moved();
        assert_eq!(t.get_selection_text(), "one\ntwo\nthree");
    }

    #[test]
    fn copy_mode_scrolling_keeps_an_older_selection_on_its_text() {
        let scroll: [fn(&mut Terminal); 3] =
            [|t| t.copy_mode_move(-3, 0), Terminal::copy_mode_goto_top, Terminal::copy_mode_page_up];
        for scroll in scroll {
            let mut t = term(10, 3, b"two\r\nthree\r\nfour\r\nfive\r\nsix");
            t.selection = Some(Selection { anchor_row: 0, anchor_col: 0, end_row: 0, end_col: 9, block: false });
            t.enter_copy_mode();
            for _ in 0..4 { scroll(&mut t); }
            assert!(t.scroll_offset > 0);
            assert_eq!(t.get_selection_text(), "four");
            t.copy_mode_goto_bottom();
            assert_eq!(t.get_selection_text(), "four");
        }
    }

    #[test]
    fn reflow_preserves_wide_continuation_hyperlink_and_underline() {
        let mut t = term(8, 3, b"\x1b]8;;https://example.com\x1b\\\x1b[4:3;58:2::255:0:0m\xe6\x97\xa5\x1b[m\x1b]8;;\x1b\\");
        t.grid.resize(6, 3);
        let lead = t.grid.cell(0, 0);
        let cont = t.grid.cell(0, 1);
        assert_eq!(cont.width, 0);
        assert_eq!(cont.hyperlink, lead.hyperlink);
        assert_eq!(cont.underline_style, lead.underline_style);
        assert_eq!(cont.underline_color, lead.underline_color);
    }

    #[test]
    fn alt_screen_inline_kitty_image_clips_top_instead_of_vanishing() {
        let mut t = term(10, 4, b"\x1b[?1049h\x1b[3;1H");
        t.grid.place_image(
            1, 1, 20, 100, 10, 20,
            grid::ImageMode::Kitty { no_cursor_move: false, named: true },
            0, 0, 0, 0, 0, 0, 0, 0, 0,
        );
        assert_eq!(t.grid.image_placements.len(), 1);
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.height_cells, p.clipped_top), (0, 4, 1));
    }

    #[test]
    fn kitty_image_leaving_a_one_row_screen_requests_a_redraw() {
        let mut t = term(10, 1, b"\x1b[?1049habc\r\x1b_Ga=t,i=42,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        t.grid.output_changed = false;
        // The image scrolls out with the text and leaves no placement behind.
        feed(&mut t, b"\x1b_Ga=p,i=42,c=10,r=1,q=2\x1b\\");
        assert!(t.grid.image_placements.is_empty());
        assert_eq!(row_text(&t, 0).trim(), "");
        assert!(t.grid.output_changed);
    }

    #[test]
    fn kitty_stay_clips_both_edges_on_the_alternate_screen() {
        let mut t = term(10, 4, b"\x1b[?1049h\x1b[1;2H");
        feed(&mut t, b"\x1b_Ga=T,i=42,C=1,c=2,r=3,f=24,s=1,v=1,q=2;/wAA\x1b\\");
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 1));
        feed(&mut t, b"\x1b[S");
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.height_cells, p.clipped_top), (0, 2, 1));
        feed(&mut t, b"\x1b[3T");
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.height_cells, p.clipped_top, p.clipped_bottom), (3, 1, 1, 1));
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (0, 1));
    }

    #[test]
    fn full_screen_scroll_down_clips_kitty_image_bottom() {
        let mut t = term(10, 6, b"\x1b[4;1H");
        t.grid.place_image(
            1, 1, 20, 60, 10, 20,
            grid::ImageMode::Kitty { no_cursor_move: false, named: true },
            0, 0, 0, 0, 0, 0, 0, 0, 0,
        );
        feed(&mut t, b"\x1b[1T");
        assert_eq!(t.grid.image_placements.len(), 1);
        let p = &t.grid.image_placements[0];
        assert_eq!((p.row, p.height_cells, p.clipped_bottom), (4, 2, 1));
    }

}

#[test]
#[ignore = "requires a local font or BCON_FONT"]
fn shaping_follows_display_rows_through_history() {
    let data = crate::load_test_font().unwrap();
    let mut shaper = crate::font::shaper::TextShaper::new(&data, 0).unwrap();
    let mut grid = Grid::new(20, 3);
    grid.put_ascii_prefix(b"-> != == => <=");
    let expected = shaper.shape_line(&grid, 0).to_vec();
    grid.scroll_up(1);
    let source = grid.display_row(0, 1).unwrap();
    assert!(source.ascii().is_some());
    assert_eq!(shaper.shape_row(source, None, None, &[]), expected);
    assert!(source.ascii().is_some());
    assert_eq!(shaper.shape_row(grid.display_row(1, 1).unwrap(), None, None, &[]), vec![None; 20]);
}

#[cfg(test)]
mod view_model_tests {
    use super::*;
    use super::grid::{Cell, CellAttrs};

    struct Rng(u64);
    impl Rng {
        fn n(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }
    }
    fn feed(t: &mut Terminal, bytes: &[u8]) {
        t.read_buf[..bytes.len()].copy_from_slice(bytes);
        t.pending_output = 0..bytes.len();
        while t.has_buffered_output() { t.process_pty_output(bytes.len()).unwrap(); }
    }
    fn snap(t: &Terminal) -> Vec<Vec<Cell>> {
        // Reading through a clone of the text path keeps compact rows compact.
        (0..t.grid.rows()).map(|r| t.grid.test_row(r)).collect()
    }
    fn op(r: &mut Rng, cols: usize, rows: usize) -> String {
        let text = ["a", "ab a", "hello world", "漢字", "あ", "😀", "❤\u{fe0f}", "e\u{301}", "か\u{3099}",
            "👩\u{200d}💻", "🇯🇵", "1\u{fe0f}\u{20e3}", "\u{fe0f}", "\u{200d}", "\u{301}", "🇯", "é", "✌🏽",
            "aaaaaaaaaaaaaaaaaaaaaa", "漢字漢字漢字漢字漢字漢字漢", " ", "        ", "❤\u{fe0e}", "\u{20e3}"];
        let (a, b) = (r.n(rows + 2), r.n(cols + 2));
        let k = r.n(5);
        match r.n(44) {
            0..=11 => text[r.n(text.len())].into(),
            12 | 13 => "\r\n".into(),
            14 => "\n\n\n".into(),
            15 => "\r".into(),
            16 => "\x08".into(),
            17 => "\t".into(),
            18..=20 => format!("\x1b[{a};{b}H"),
            21 => format!("\x1b[{k}J"),
            22 => format!("\x1b[{k}K"),
            23 => format!("\x1b[{k}P"),
            24 => format!("\x1b[{k}@"),
            25 => format!("\x1b[{k}X"),
            26 => format!("\x1b[{k}L"),
            27 => format!("\x1b[{k}M"),
            28 => format!("\x1b[{k}S"),
            29 => format!("\x1b[{k}T"),
            30 => "\x1bM".into(),
            31 => format!("\x1b[{};{}r", a, a + 1 + r.n(4)),
            32 => "\x1b[r".into(),
            33 => ["\x1b[31m", "\x1b[44m", "\x1b[m", "\x1b[m", "\x1b[m", "\x1b[5m", "\x1b[7m", "\x1b[4:3m", "\x1b[1\"q", "\x1b[0\"q"][r.n(10)].into(),
            34 => ["\x1b[4h", "\x1b[4l", "\x1b[4l", "\x1b[?7l", "\x1b[?7h", "\x1b[?6h", "\x1b[?6l"][r.n(7)].into(),
            35 => ["\x1b[?1049h", "\x1b[?1049l", "\x1b[?1049l", "\x1b[?47h", "\x1b[?47l"][r.n(5)].into(),
            36 => format!("\x1b[{k}b"),
            37 => ["\x1b[?J", "\x1b[?K", "\x1b[?1K", "\x1b[?2J"][r.n(4)].into(),
            38 => format!("\x1b[{a};{b};{};{}$z", a + 2, b + 4),
            39 => format!("\x1b[42;{a};{b};{};{}$x", a + 2, b + 3),
            40 => format!("\x1b[{a};{b};{};{};1;{};{}$v", a + 2, b + 4, 1 + r.n(rows), 1 + r.n(cols)),
            41 => format!("\x1b[{a};{b};{};{};{}$t", a + 2, b + 4, [1, 4, 5, 7][r.n(4)]),
            42 => ["\x1b7", "\x1b8", "\x1b[s", "\x1b[u", "\x1b#8"][r.n(5)].into(),
            _ => ["\x1b]8;;http://x.y/z\x1b\\", "\x1b]8;;\x1b\\", "\x1b]8;;\x1b\\", "\x1b[' }", "\x1b[2'}", "\x1b[2'~"][r.n(6)].into(),
        }
    }
    fn check_wide(t: &Terminal, rows: &[Vec<Cell>], log: &[String]) {
        for (r, row) in rows.iter().enumerate() {
            assert_eq!(row.len(), t.grid.cols(), "row len {log:?}");
            for (c, cell) in row.iter().enumerate() {
                match cell.width {
                    2 => assert!(row.get(c + 1).is_some_and(|n| n.width == 0), "head {r},{c} {log:?}"),
                    0 => assert!(c > 0 && row[c - 1].width == 2, "orphan tail {r},{c} {log:?}"),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn random_edits_mark_every_changed_row() {
        let mut fails = std::collections::BTreeMap::<String, Vec<String>>::new();
        let mut copies = 0;
        let mut skipped = 0;
        for seed in 1..=12u64 {
            let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
            let mut t = Terminal::test_with_scrollback(6 + r.n(20), 3 + r.n(12), 20);
            for round in 0..1500 {
                if r.n(40) == 0 {
                    let (c, w) = (2 + r.n(28), 2 + r.n(14));
                    t.resize(c, w);
                    check_wide(&t, &snap(&t), &[format!("resize {c}x{w} seed {seed} round {round}")]);
                }
                let track = r.n(2) == 0;
                t.clear_dirty();
                if track { t.grid.track_scroll(); }
                let before = snap(&t);
                let blink = |rows: &[Vec<Cell>]| rows.iter().flatten().any(|c| c.attrs.contains(CellAttrs::BLINK));
                t.grid.no_blink_at = (!blink(&before)).then_some(0);
                t.grid.output_changed = false;
                let mut log = vec![format!("{}x{} cur {},{}", t.grid.cols(), t.grid.rows(), t.grid.cursor_row, t.grid.cursor_col)];
                for _ in 0..1 + r.n(4) {
                    // Often print a row again as it was before.
                    let s = match r.n(6) {
                        0 | 1 => { let row = 1 + r.n(t.grid.rows()); format!("\x1b[m\x1b[{row}H\x1b[2Krow {row}漢") }
                        2 => { let row = 1 + r.n(t.grid.rows()); format!("\x1b[m\x1b[{row}Hcell\x1b[31m{row}\x1b[m\x1b[K") }
                        _ => op(&mut r, t.grid.cols(), t.grid.rows()),
                    };
                    log.push(s.clone());
                    feed(&mut t, s.as_bytes());
                }
                let after = snap(&t);
                check_wide(&t, &after, &log);
                if before != after && !t.grid.output_changed {
                    fails.entry("output_changed".into()).or_default().push(format!("{log:?}"));
                }
                if blink(&after) && t.grid.no_blink_at.is_some() {
                    fails.entry("blink".into()).or_default().push(format!("{log:?}"));
                }
                let damage = |t: &Terminal| (0..t.grid.rows()).filter(|&row| t.grid.is_row_dirty(row)).count();
                let edited = damage(&t);
                t.grid.skip_unchanged_rows(r.n(8) != 0);
                skipped += edited - damage(&t);
                let shift = if track { t.grid.plan_scroll_copy() } else { 0 };
                if shift > 0 { copies += 1; t.grid.scroll_copied(shift); }
                for row in 0..t.grid.rows() {
                    if !t.grid.is_row_dirty(row) && before.get(row + shift) != Some(&after[row]) {
                        fails.entry("damage".into()).or_default().push(format!("row {row} shift {shift} {log:?}"));
                    }
                }
            }
        }
        for (k, v) in &fails {
            println!("{k}: {}", v.len());
            for line in v.iter().take(8) { println!("   {line}"); }
        }
        println!("copies {copies} skipped {skipped}");
        assert!(skipped > 1000);
        assert!(fails.is_empty());
    }

    /// Runs written in bulk must leave the state that vte leaves when it
    /// takes every byte, wherever a read ends and whichever rows were drawn.
    #[test]
    fn random_output_matches_vte_byte_by_byte() {
        let more = ["\x1b(B", "\x1b(0", "\x1b)0", "\x0e", "\x0f", "\x1b[38;5;200m", "\x1b[01;34m", "\x1b[58;5;3m", "\x1b[20h", "\x1b[20l",
            "ж", "мир и ", "\u{f024b} ", "𠮷", "──│┼", "⣿⣀ ", "→ ✓", "ก็", "\u{338}", "日本語の長い文章を折り返して次の行へ。", "\n", "\r", "\x18"];
        for seed in 1..=200u64 {
            let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
            let (cols, rows) = (2 + r.n(30), 2 + r.n(6));
            let [mut bulk, mut single] = [(); 2].map(|_| Terminal::test_with_scrollback(cols, rows, 12));
            let mut log = Vec::new();
            for _ in 0..60 {
                let mut bytes = Vec::new();
                for _ in 0..1 + r.n(6) {
                    let s = if r.n(3) == 0 { more[r.n(more.len())].into() } else { op(&mut r, cols, rows) };
                    // Strings are taken out before vte.
                    if !s.contains("\x1b]") { bytes.extend(s.bytes()); }
                }
                bytes.truncate(bytes.len() - usize::from(r.n(6) == 0).min(bytes.len()));
                feed(&mut bulk, &bytes);
                for &byte in &bytes {
                    // Expand the row, as a drawn one, before each byte.
                    let _ = single.grid.screen_row(single.grid.cursor_row);
                    single.process_byte_with_vte(byte);
                }
                if r.n(3) == 0 { let _ = bulk.grid.screen_row(r.n(rows)); }
                if r.n(4) == 0 { bulk.grid.output_changed = false; }
                log.push(bytes.escape_ascii().to_string());
                // The terminal keeps a final ESC until the next byte.
                if bytes.last() == Some(&0x1b) { continue; }
                let state = |t: &Terminal| {
                    let g = &t.grid;
                    let history: Vec<_> = (0..g.scrollback_len()).map(|i| g.scrollback_row(i).unwrap().to_vec()).collect();
                    let wrapped: Vec<_> = (0..rows).map(|row| g.is_line_wrapped(row)).collect();
                    ((g.cursor_row, g.cursor_col, g.last_printed()), wrapped, history, snap(t))
                };
                assert!(state(&bulk) == state(&single), "seed {seed} {cols}x{rows}: {log:?}");
            }
        }
    }

    #[test]
    fn kept_search_matches_equal_a_fresh_search() {
        let mut bad = Vec::new();
        for seed in 1..=12u64 {
            let mut r = Rng(seed.wrapping_mul(0xD1342543DE82EF95) | 1);
            let mut t = Terminal::test_with_scrollback(6 + r.n(20), 3 + r.n(12), 20);
            for _ in 0..400 {
                for _ in 0..6 { let s = op(&mut r, t.grid.cols(), t.grid.rows()); feed(&mut t, s.as_bytes()); }
                t.start_search();
                t.append_search_text(["a", "漢字", "aa"][r.n(3)]);
                t.execute_search();
                let mut log = vec![format!("{}x{} alt {}", t.grid.cols(), t.grid.rows(), t.grid.is_alternate_screen())];
                for _ in 0..1 + r.n(5) {
                    if r.n(8) == 0 {
                        let (c, w) = (2 + r.n(28), 2 + r.n(14));
                        log.push(format!("resize {c}x{w}"));
                        t.resize(c, w);
                        while t.advance_search() || t.search_pending() {}
                    } else {
                        let s = op(&mut r, t.grid.cols(), t.grid.rows());
                        log.push(s.clone());
                        feed(&mut t, s.as_bytes());
                    }
                }
                let oldest = t.oldest_history_line();
                let get = |t: &Terminal| {
                    let s = t.search.as_ref().unwrap();
                    s.matches.range(0..s.matches.len()).map(|(a, b, c, d)| (s.first_line + a as u64 - oldest, b, s.first_line + c as u64 - oldest, d)).collect::<Vec<_>>()
                };
                let kept = get(&t);
                t.execute_search();
                let fresh = get(&t);
                if !fresh.starts_with(&kept) { bad.push(format!("{log:?}\n      kept {kept:?}\n      fresh {fresh:?}")); }
                t.end_search();
            }
        }
        println!("search bad {}", bad.len());
        for line in bad.iter().take(8) { println!("   {line}"); }
        assert!(bad.is_empty());
    }

    #[test]
    fn view_operations_never_panic() {
        // Nothing the user can do to a view may panic, on either screen.
        for seed in 1..=12u64 {
            let mut r = Rng(seed.wrapping_mul(0xA24BAED4963EE407) | 1);
            let mut t = Terminal::test_with_scrollback(6 + r.n(20), 3 + r.n(12), 20);
            let mut log = Vec::new();
            for _ in 0..600 {
                let what = match r.n(9) {
                    0 => { let (c, w) = (2 + r.n(28), 2 + r.n(14)); t.resize(c, w); format!("resize {c}x{w}") }
                    1 => { let n = r.n(9); t.scroll_back(n); format!("back {n}") }
                    2 => { let n = r.n(9); t.scroll_forward(n); format!("fwd {n}") }
                    _ => { let s = op(&mut r, t.grid.cols(), t.grid.rows()); feed(&mut t, s.as_bytes()); s }
                };
                log.push(what);
                if log.len() > 12 { log.remove(0); }
                let (row, col) = (r.n(t.grid.rows()), r.n(t.grid.cols()));
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    t.select_line(row);
                    t.select_word(row, col, "\"", true);
                    t.detect_url_at(row, col);
                    t.visible_urls();
                    t.enter_copy_mode();
                    t.copy_mode_toggle_selection(false);
                    t.copy_mode_goto_top();
                    t.copy_mode_word(true);
                    t.copy_mode_matching_bracket();
                    t.copy_mode_yank();
                    t.clear_selection();
                    t.scroll_to_bottom();
                }));
                assert!(res.is_ok(), "panic seed {seed} {}x{} {log:?}", t.grid.cols(), t.grid.rows());
            }
        }
    }

    #[test]
    fn selecting_history_after_an_alternate_screen_grew_keeps_running() {
        let mut t = Terminal::test_with_scrollback(10, 3, 20);
        feed(&mut t, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\x1b[?1049h");
        t.resize(20, 3);
        assert!(t.scroll_back(2));
        t.select_line(0);
        assert_eq!(t.get_selection_text(), "one");
    }

    #[test]
    fn selection_follows_its_text_while_history_scrolls() {
        let mut t = Terminal::test_with_scrollback(10, 4, 20);
        feed(&mut t, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
        t.select_line(1);
        let text = t.get_selection_text();
        t.scroll_back(1);
        assert_eq!(t.get_selection_text(), text);
        t.scroll_forward(1);
        assert_eq!(t.get_selection_text(), text);
    }

    #[test]
    fn erasing_the_screen_from_home_breaks_history_continuation() {
        // Shells use EL to redraw a wrapped prompt, which keeps the line.
        for (erase, joined) in [("\x1b[2J", false), ("\x1b[J", false), ("\x1b[2K", true)] {
            let mut t = Terminal::test_with_scrollback(4, 3, 20);
            feed(&mut t, b"abcdefghijklmnop");
            assert!(t.grid.line_wrapped(t.grid.scrollback_len() - 1));
            feed(&mut t, format!("\x1b[H{erase}").as_bytes());
            assert_eq!(t.grid.line_wrapped(t.grid.scrollback_len() - 1), joined, "{erase:?}");
        }
    }

    #[test]
    fn pending_wrap_keeps_the_visible_cursor_inside_the_grid() {
        let mut t = Terminal::test_with_scrollback(4, 2, 10);
        feed(&mut t, b"abcd");
        assert_eq!(t.grid.cursor_col, 4);
        assert_eq!(t.grid.shown_cursor(), (0, 3, true));
        feed(&mut t, b"e");
        assert_eq!(t.grid.shown_cursor(), (1, 1, true));
    }

    #[test]
    fn inspecting_wrapped_history_does_not_cache_cells() {
        let mut t = Terminal::test_with_scrollback(12, 3, 100);
        feed(&mut t, format!("\x1b[32mhttps://example.org/{}", "a".repeat(300)).as_bytes());
        assert!(t.detect_url_at(0, 0).unwrap().starts_with("https://"));
        assert_eq!(t.grid.expanded_history(), 0);
        assert_eq!(t.visible_urls().len(), 1);
        assert_eq!(t.grid.expanded_history(), 0);
        t.enter_copy_mode();
        t.copy_mode_word(false);
        assert_eq!(t.copy_mode.unwrap().cursor_col, 0);
        t.scroll_to_bottom();
        assert_eq!(t.grid.expanded_history(), 0);
        t.scroll_back(4);
        assert!(!t.mark_blinking_history_rows());
        assert_eq!(t.grid.expanded_history(), 0);
    }

    fn expanded_view() -> Terminal {
        let mut t = Terminal::test_with_scrollback(20, 10, 100);
        for _ in 0..60 {
            feed(&mut t, "\x1b[32mcolor\x1b[m 日本語\r\n".as_bytes());
        }
        t.scroll_back(20);
        for row in 0..10 {
            std::hint::black_box(t.grid.display_row(row, t.scroll_offset).unwrap().cells());
        }
        assert_eq!(t.grid.expanded_history(), 10);
        t
    }

    #[test]
    fn follow_output_releases_history() {
        let mut t = expanded_view();
        feed(&mut t, b"\x1b[?1010lone\r\ntwo\r\nthree\r\n");
        assert_eq!(t.scroll_offset, 0);
        assert_eq!(t.grid.expanded_history(), 0);
    }

    #[test]
    fn height_change_releases_history() {
        let mut t = expanded_view();
        t.resize(20, 3);
        t.scroll_to_bottom();
        assert_eq!(t.grid.expanded_history(), 0);
    }

    #[test]
    fn selection_ending_at_margin_survives_growth() {
        let mut t = Terminal::test_with_scrollback(5, 3, 10);
        feed(&mut t, b"abcde");
        t.start_selection(0, 0, false);
        t.selection.as_mut().unwrap().end_col = 4;
        assert_eq!(t.get_selection_text(), "abcde");
        t.resize(7, 3);
        assert_eq!(t.get_selection_text(), "abcde");
    }

    #[test]
    fn history_glyphs_are_clipped_to_a_narrower_alternate_screen() {
        let mut t = Terminal::test_with_scrollback(20, 3, 100);
        feed(&mut t, b"abcdefghijklmnop\r\n1\r\n2\r\n3\x1b[?1049h");
        t.resize(5, 3);
        assert!(t.scroll_back(1));
        let source = t.grid.display_row(0, t.scroll_offset).unwrap();
        assert_eq!(source.clipped(t.grid.cols()).ascii().unwrap(), b"abcde");
        assert_eq!(source.clipped(t.grid.cols()).cells().len(), 5);
        assert_eq!(source.len(), 20);
    }

    #[test]
    fn repeated_output_follow_does_not_accumulate_expanded_rows() {
        let mut t = expanded_view();
        for _ in 0..8 {
            feed(
                &mut t,
                b"\x1b[?1010l1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n0\r\n",
            );
            t.scroll_back(20);
            for row in 0..10 {
                std::hint::black_box(t.grid.display_row(row, t.scroll_offset).unwrap().cells());
            }
        }
        t.scroll_to_bottom();
        assert_eq!(t.grid.expanded_history(), 0);
    }

    #[test]
    fn wide_pending_block_cursor() {
        let mut t = Terminal::test_with_scrollback(4, 3, 10);
        feed(&mut t, "ab漢".as_bytes());
        assert_eq!(t.grid.cursor_col, 4);
        let (r, c, _) = t.grid.shown_cursor();
        let c = t.grid.block_cursor_col(r, c);
        let cell = t.grid.cell(r, c);
        assert_eq!((c, cell.width, cell.ch()), (2, 2, '漢'));
        feed(&mut t, b"x");
        assert_eq!(t.grid.cell(1, 0).ch(), 'x');
    }

    fn long_drag() -> Terminal {
        let mut t = Terminal::test_with_scrollback(10, 4, 20);
        feed(
            &mut t,
            b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9",
        );
        t.start_selection(3, 1, false);
        let mut drag = CopyModeState::new(3, 1);
        drag.toggle_selection(t.grid.scrollback_total(), false);
        t.scroll_back(6);
        drag.cursor_row = 0;
        drag.cursor_col = 0;
        t.project_drag(&drag);
        assert_eq!(
            t.get_selection_text(),
            "l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9"
        );
        t
    }

    #[test]
    fn scrolling_through_the_middle_of_a_long_drag_keeps_both_ends() {
        let mut t = long_drag();
        let text = t.get_selection_text();
        t.scroll_forward(2);
        for row in 0..4 {
            assert_eq!(t.selection_cols(row), Some((0, 10)));
        }
        assert_eq!(t.get_selection_text(), text);
        t.scroll_to_bottom();
        assert_eq!(t.get_selection_text(), text);
        t.scroll_back(6);
        assert_eq!(t.get_selection_text(), text);
    }

    #[test]
    fn resizing_a_long_selection_keeps_the_offscreen_end() {
        let mut t = long_drag();
        let text = t.get_selection_text();
        t.resize(12, 4);
        assert_eq!(t.get_selection_text(), text);
        t.scroll_forward(2);
        t.resize(5, 3);
        assert_eq!(t.get_selection_text(), text);
        assert_eq!(t.selection_cols(2), Some((0, 5)));
    }

    #[test]
    fn paging_through_history_releases_expanded_rows() {
        let mut t = Terminal::test_with_scrollback(20, 4, 100);
        for _ in 0..50 { feed(&mut t, "\x1b[32mcolor\x1b[m 日本語\r\n".as_bytes()); }
        while t.scroll_back(2) {
            for row in 0..4 { std::hint::black_box(t.grid.display_row(row, t.scroll_offset).unwrap().cells()); }
            assert!(t.grid.expanded_history() <= 5);
        }
        t.scroll_to_bottom();
        assert_eq!(t.grid.expanded_history(), 0);
    }

    #[test]
    fn wrapped_wide_text_keeps_its_background_at_the_margin() {
        let mut t = Terminal::test_with_scrollback(5, 3, 20);
        feed(&mut t, "\x1b[44m漢字漢字".as_bytes());
        assert_eq!(t.grid.cell(0, 4).bg, grid::Color::Indexed(4));
    }

    #[test]
    fn leaving_a_history_view_releases_its_cells_without_changing_text() {
        for seed in 1..=10u64 {
            let mut r = Rng(seed.wrapping_mul(0x9FB21C651E98DF25) | 1);
            let mut t = Terminal::test_with_scrollback(6 + r.n(20), 3 + r.n(12), 40);
            for _ in 0..200 {
                for _ in 0..8 { let s = op(&mut r, t.grid.cols(), t.grid.rows()); feed(&mut t, s.as_bytes()); }
                let before = t.grid.test_history();
                for _ in 0..4 {
                    let n = r.n(30);
                    if r.n(2) == 0 { t.scroll_back(n); } else { t.scroll_forward(n); }
                    for row in 0..t.grid.rows() { for col in 0..t.grid.cols() { t.display_cell(row, col); } }
                }
                t.scroll_to_bottom();
                assert_eq!(t.grid.test_history(), before);
            }
        }
    }

    /// a=t then a=p is as common as a=T.
    #[test]
    fn transmit_then_put_batch_evicts_the_oldest() {
        let mut t = Terminal::for_test(40, 10);
        t.set_cell_size(8, 16);
        for id in 1..=MAX_IMAGE_COUNT {
            feed(&mut t, format!("\x1b_Ga=T,i={id},f=24,s=1,v=1,q=2;/wAA\x1b\\\r\n").as_bytes());
        }
        let batch: String = (1001..1004)
            .map(|id| format!("\x1b_Ga=t,i={id},f=24,s=1,v=1,q=2;/wAA\x1b\\\x1b_Ga=p,i={id},q=2\x1b\\\r\n")).collect();
        feed(&mut t, batch.as_bytes());
        let kept: Vec<u32> = (1001..1004).filter(|&id| t.images.contains(id) && t.grid.references_image(id)).collect();
        assert_eq!(kept, [1001, 1002, 1003]);
    }

    /// A match across a soft wrap that breaks while the scan is still running.
    #[test]
    fn running_search_drops_a_match_that_lost_its_second_row() {
        let mut t = Terminal::test_with_scrollback(4, 3, 20);
        feed(&mut t, b"abcdefghijklmnop");
        t.start_search();
        t.append_search_text("de");
        t.begin_search(SearchAction::Submit);
        t.scan_search(None);
        // Pretend the 2 ms slice ended just before the last row.
        assert_eq!(t.search.as_ref().unwrap().matches.len(), 1);
        let rows = t.grid.scrollback_len() + t.grid.rows();
        t.search.as_mut().unwrap().work = Some(Box::new(SearchWork { next: rows - 1, ..Default::default() }));
        feed(&mut t, b"\x1b[H\x1b[JZZZZ");
        t.scan_search(None);
        let s = t.search.as_ref().unwrap();
        assert_eq!(s.matches.len(), 0, "stale match kept");
    }

    /// Highlight and copy after releasing a drag whose anchor left the view.
    #[test]
    fn released_drag_keeps_its_text_after_scrolling() {
        let mut t = Terminal::test_with_scrollback(10, 4, 20);
        feed(&mut t, b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
        t.start_selection(3, 2, false);
        let mut drag = CopyModeState::new(3, 2);
        drag.toggle_selection(t.grid.scrollback_total(), false);
        t.scroll_back(3);
        drag.cursor_row = 1; drag.cursor_col = 0;
        t.project_drag(&drag);
        let text = t.get_selection_text();
        t.scroll_back(1);
        assert_eq!(t.get_selection_text(), text);
        for step in [1, -1, 1, -1, -1] {
            if step > 0 { t.scroll_back(1); } else { t.scroll_forward(-step as usize); }
            assert_eq!(t.get_selection_text(), text, "offset {}", t.scroll_offset);
        }
    }

    /// Search opened with a live selection: does the highlight stay on its text?
    #[test]
    fn search_jump_keeps_selection_on_its_text() {
        let mut t = Terminal::test_with_scrollback(10, 4, 20);
        feed(&mut t, b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
        t.select_line(1);
        let text = t.get_selection_text();
        t.start_search();
        t.append_search_text("l2");
        t.execute_search();
        t.scroll_to_current_match();
        assert!(t.selection.is_none() || t.get_selection_text() == text);
    }

    // `cat` of a binary file: a truncated character, or U+FFFD itself, before DEL.
    #[test]
    fn delete_after_a_replacement_character_is_ignored() {
        for s in [&b"\xc3\x7fz"[..], b"\xe3\x81\x7fz", b"\xf0\x9f\x7fz", b"\xef\xbf\xbd\x7fz", b"\xff\x7fz"] {
            for step in [1, 2, s.len()] {
                let mut t = Terminal::for_test(20, 3);
                for part in s.chunks(step) { feed(&mut t, part); }
                assert_eq!(t.grid.cell(0, 0).grapheme.as_str(), "\u{fffd}", "{s:x?}");
                assert_eq!(t.grid.cell(0, 1).grapheme.as_str(), "z", "{s:x?}");
            }
        }
    }

    // A Sixel image crossing the bottom margin leaves within one frame.
    #[test]
    fn sixel_leaving_a_region_redraws_the_row_below_it() {
        let mut t = Terminal::for_test(20, 8);
        t.set_cell_size(8, 16);
        feed(&mut t, b"\x1b[5;1H\x1bPq---~\x1b\\");
        assert_eq!(t.grid.image_placements[0].height_cells, 2);
        t.clear_dirty();
        feed(&mut t, b"\x1b[3;5r\x1b[5;1H\n\n\n");
        assert!(t.grid.image_placements.is_empty());
        assert!(t.grid.is_row_dirty(5));
    }

    #[test]
    fn sixel_images_move_with_inserted_and_deleted_lines() {
        let mut t = Terminal::for_test(20, 8);
        t.set_cell_size(8, 16);
        feed(&mut t, b"\x1b[4;1H\x1bPq---~\x1b\\");
        let rows = |t: &Terminal| t.grid.image_placements.iter().map(|p| p.row).collect::<Vec<_>>();
        assert_eq!(rows(&t), [3]);
        feed(&mut t, b"\x1b[2;1H\x1b[2L");
        assert_eq!(rows(&t), [5]);
        feed(&mut t, b"\x1b[3M");
        assert_eq!(rows(&t), [2]);
        // Lines changed below it leave it in place.
        feed(&mut t, b"\x1b[6;1H\x1b[L\x1b[M");
        assert_eq!(rows(&t), [2]);
        t.clear_dirty();
        feed(&mut t, b"\x1b[3;1H\x1b[M");
        assert!(rows(&t).is_empty());
        assert!(t.grid.is_row_dirty(3));
    }

    // Descenders of a line scrolled off the top reach into the new first row.
    #[test]
    fn scroll_copy_repaints_under_the_ink_of_the_row_that_left() {
        let mut t = Terminal::for_test(20, 24);
        t.clear_dirty();
        t.grid.spread_overhang();
        t.grid.note_overhang(0, true);
        t.grid.track_scroll();
        feed(&mut t, b"\x1b[24;1H\n");
        let shift = t.grid.plan_scroll_copy();
        assert_eq!(shift, 1);
        t.grid.scroll_copied(shift);
        t.grid.spread_overhang();
        assert_eq!(t.grid.dirty_row_indices().collect::<Vec<_>>(), [0, 23]);
    }

    // Text erases one Sixel image and splits another in the same read.
    #[test]
    fn erased_sixel_is_freed_when_another_splits() {
        let mut t = Terminal::for_test(20, 5);
        t.set_cell_size(8, 16);
        feed(&mut t, b"\x1bPq~\x1b\\\x1b[3;1H\x1bPq!24~\x1b\\");
        assert_eq!(t.images.images.len(), 2);
        feed(&mut t, b"\x1b[1;1Hx\x1b[3;2Hx");
        assert_eq!(t.grid.image_placements.len(), 2);
        assert_eq!(t.images.images.len(), 1);
    }
}

#[cfg(test)]
mod application_output_tests {
    use super::*;
    fn feed(term: &mut Terminal, bytes: &[u8]) {
        term.read_buf[..bytes.len()].copy_from_slice(bytes);
        term.pending_output = 0..bytes.len();
        while term.has_buffered_output() { term.process_pty_output(bytes.len()).unwrap(); }
    }
    fn text(cells: &[Cell]) -> String {
        cells.iter().map(|c| c.grapheme.as_str()).collect::<String>().trim_end().to_owned()
    }
    fn all(t: &Terminal) -> (Vec<String>, Vec<String>) {
        (t.grid.test_history().iter().map(|r| text(r)).collect(),
         (0..t.grid.rows()).map(|r| text(&t.grid.test_row(r))).collect())
    }

    // apt's progress line, Codex and Ratatui's insert_before.
    #[test]
    fn rows_leaving_a_top_region_enter_history_above_the_fixed_rows() {
        for step in [1, 4096] {
            let mut t = Terminal::test_with_scrollback(20, 5, 100);
            t.set_cell_size(10, 20);
            feed(&mut t, b"\x1b[5;1Hstatus\x1b[4;3H\x1b_Ga=T,C=1,f=24,s=1,v=1,i=7,p=1,q=2;AAAA\x1b\\\x1b[1;3r\x1b[3;1H");
            let mut out = Vec::new();
            for i in 0..6 { out.extend_from_slice(format!("\r\nline {i}").as_bytes()); }
            for part in out.chunks(step) { feed(&mut t, part); }
            assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (2, 6));
            feed(&mut t, b"\x1b[r");
            let (history, screen) = all(&t);
            assert_eq!(history, ["", "", "", "line 0", "line 1", "line 2"]);
            assert_eq!(screen, ["line 3", "line 4", "line 5", "", "status"]);
            let p = &t.grid.image_placements[0];
            assert_eq!(p.row - t.grid.scrollback_total(), 3);
        }
        let mut t = Terminal::for_test(20, 4);
        feed(&mut t, b"a\r\nb\r\nc\r\nview\x1b[1;3r\x1b[2S\x1b[r");
        let (history, screen) = all(&t);
        assert_eq!(history, ["a", "b"]);
        assert_eq!(screen, ["c", "", "", "view"]);
        // A region below the top and the alternate screen keep no history.
        feed(&mut t, b"\x1b[2;3r\x1b[S\x1b[r\x1b[?1049h\x1b[1;3r\x1b[2S\x1b[?1049l");
        assert_eq!(t.grid.scrollback_len(), 2);
    }

    #[test]
    fn images_on_fixed_rows_stay_when_the_region_above_scrolls() {
        for (row, h, stays) in [(9, 1, true), (9, 2, true), (10, 3, true), (7, 4, true), (2, 2, false)] {
            let mut t = Terminal::test_with_scrollback(20, 10, 100);
            t.set_cell_size(10, 20);
            feed(&mut t, format!("\x1b[{row};3H\x1b_Ga=T,C=1,f=24,s=1,v=1,c=2,r={h},i=7,p=1,q=2;AAAA\x1b\\\x1b[1;8r\x1b[8;1H").as_bytes());
            let at = |t: &Terminal| t.grid.image_placements[0].row as i64 - t.grid.scrollback_total() as i64;
            let before = at(&t);
            feed(&mut t, b"\n\n\n");
            assert_eq!(at(&t), if stays { before } else { before - 3 }, "row {row} height {h}");
        }
    }

    #[test]
    fn invalid_bytes_inside_control_strings_print_nothing() {
        for s in [&b"\x1bP1;2zab\xa9\x80c\x1b\\Z"[..], b"\x1bXab\xa9\xffc\x1b\\Z", b"\x1b^\xe3\x81\x82\xff\x1b\\Z",
                  b"\x1b]0;\xff\xa9\x1b\\Z", b"\x1b_x\xff\x1b\\Z", b"\x1bPxx\xff\x18Z", b"\x1b]0;\xff\x18Z", b"\x1b[1;\xffmZ",
                  b"\x1bP$q\xff\x1b\\Z", b"\x1b(\xffBZ", b"\x1b]8;;http://a/\xff\x07Z"] {
            for step in [1, 3, s.len()] {
                let mut t = Terminal::for_test(20, 3);
                for part in s.chunks(step) { feed(&mut t, part); }
                assert_eq!(all(&t).1[0], "Z", "{s:x?} step {step}");
            }
        }
    }

    // `cat` of EUC-JP, Shift_JIS or Latin-1 text.
    #[test]
    fn bytes_that_cannot_start_a_character_are_visible() {
        for (bytes, expected) in [
            (&b"a\xa4\xa2b"[..], "a\u{fffd}\u{fffd}b"),
            (b"\xc0z", "\u{fffd}z"),
            (b"\x1b[31m\xb1z", "\u{fffd}z"),
            (b"\r\n\x1b[H\xff\x82z", "\u{fffd}\u{fffd}z"),
            (b"\xe3\xffz", "\u{fffd}\u{fffd}z"),
            (b"\xe3\x81\x82\xa0z", "\u{3042}\u{fffd}z"),
            (b"\x1b]2;t\x07\xa9z", "\u{fffd}z"),
            (b"\x1b[3\xb11mz", "z"),
        ] {
            for step in [1, 2, bytes.len()] {
                let mut t = Terminal::for_test(20, 3);
                for part in bytes.chunks(step) { feed(&mut t, part); }
                assert_eq!(all(&t).1[0], expected, "{bytes:x?} step {step}");
            }
        }
    }

    // Three columns wide in unicode-width. Search and copy sliced past the row.
    #[test]
    fn a_triple_width_character_never_leaves_its_row() {
        for col in 17..=20 {
            let mut t = Terminal::for_test(20, 3);
            feed(&mut t, format!("{}\u{17d8}", " ".repeat(col - 1)).as_bytes());
            assert!(t.grid.cursor_col <= 20);
            t.start_search();
            t.append_search_text("\u{17d8}");
            t.execute_search();
            assert_eq!(t.search.as_ref().unwrap().matches.len(), 1);
            t.search = None;
            t.select_line(0);
            assert!(t.get_selection_text().ends_with('\u{17d8}'));
        }
    }

    // The bytes zsh prints after output without a newline, and on SIGWINCH.
    #[test]
    fn widening_keeps_unfinished_output_apart_from_the_prompt() {
        for mark in ["", "\x1b]133;A\x07"] {
            let mut t = Terminal::for_test(20, 5);
            feed(&mut t, format!("foo%{}\r \r\r\x1b[0m\x1b[J{mark}host$ \x1b[K", " ".repeat(19)).as_bytes());
            t.resize(30, 5);
            feed(&mut t, b"\r\r\x1b[0m\x1b[Jhost$ ");
            assert_eq!(all(&t).1[..2], ["foo%", "host$"]);
        }
    }

    fn with_bash(cols: usize, rows: usize, args: &[&str]) -> Terminal {
        let pty = Pty::bash(cols as u16, rows as u16, args).unwrap();
        Terminal::from_grid(Grid::with_scrollback(cols, rows, 100), 0, 0, pty)
    }

    fn wait(t: &mut Terminal, what: &str, done: impl Fn(&Terminal) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(t) {
            assert!(std::time::Instant::now() < deadline, "no {what}: {:?}", all(t).1);
            if t.process_pty_output(4096).unwrap() == 0 { std::thread::sleep(std::time::Duration::from_millis(2)); }
        }
    }

    #[test]
    fn requires_pty_modes_of_a_killed_program_end_with_it() {
        const ON: &str = r"\e[?1003h\e[?1006h\e[>5u\e[>4;2m\e[?25l";
        for (before, main) in [(r"\e[?1049h", false), ("", true)] {
            let app = format!("printf '{before}{ON}'; read x; kill -9 $$");
            let script = format!("set -m; printf '\\e[?1004h'; read x; bash -c \"{}\"; echo over; read x", app.replace('$', "\\$"));
            let mut t = with_bash(60, 5, &["-c", &script]);
            wait(&mut t, "focus reports", |t| t.grid.modes.send_focus_events);
            t.write_to_pty(b"\r").unwrap();
            wait(&mut t, "modes", |t| !t.grid.modes.cursor_visible);
            assert_eq!((t.grid.modes.mouse_mode, t.grid.keyboard.kitty_flags), (grid::MouseMode::AnyEvent, 5));
            t.write_to_pty(b"\r").unwrap();
            wait(&mut t, "end", |t| all(t).1.iter().any(|row| row.contains("over")));
            let (m, k) = (&t.grid.modes, &t.grid.keyboard);
            assert_eq!((m.mouse_mode, m.mouse_sgr, m.cursor_visible), (grid::MouseMode::None, false, true));
            assert_eq!((k.kitty_flags, k.kitty_stack.len(), k.modify_other_keys), (0, 0, 0));
            assert!(m.send_focus_events, "the shell turned this on itself");
            assert_eq!(t.grid.is_alternate_screen(), !main);
        }
    }

    #[test]
    fn requires_pty_resizing_a_shell_keeps_one_prompt_and_the_output_above() {
        let mut t = with_bash(60, 8, &["-i"]);
        wait(&mut t, "prompt", |t| all(t).1.iter().any(|row| row == "$"));
        t.write_to_pty(b"echo one; echo two\recho 0123456789 abcdefghij ABCDEFGHIJ").unwrap();
        wait(&mut t, "input", |t| all(t).1.iter().any(|row| row.ends_with("echo 0123456789 abcdefghij ABCDEFGHIJ")));
        for cols in [30, 20, 30, 60, 25, 80] {
            t.resize(cols, 8);
            // Readline redraws after the signal. Wait until it is quiet again.
            let mut last = std::time::Instant::now();
            while last.elapsed() < std::time::Duration::from_millis(150) {
                if t.process_pty_output(4096).unwrap() > 0 { last = std::time::Instant::now(); }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let text = all(&t).1.concat();
            assert_eq!(text.matches("echo 0123").count(), 1, "{cols}: {:?}", all(&t).1);
            assert_eq!(text.matches("two").count(), 2, "{cols}: {:?}", all(&t).1);
        }
    }

    #[test]
    fn an_edited_line_keeps_its_rows_on_resize() {
        // The program redraws relative to the row of its cursor.
        let mut t = Terminal::for_test(20, 6);
        feed(&mut t, "0123456789abcdefghijklm\r\n$ 日本語の長い文字列をここに".as_bytes());
        t.grid.line_editor = true;
        t.resize(11, 6);
        let rows = all(&t).1;
        assert_eq!(rows[..5], ["0123456789a", "bcdefghijkl", "m", "$ 日本語の", "をここに"]);
        assert_eq!((t.grid.cursor_row, t.grid.cursor_col), (4, 8));
        // A marked prompt keeps all of its lines.
        let mut t = Terminal::for_test(20, 6);
        feed(&mut t, b"out\r\n\x1b]133;A\x07directory/of/prompt\r\n$ \x1b]133;B\x07ls");
        t.grid.line_editor = true;
        t.resize(10, 6);
        assert_eq!(all(&t).1[..3], ["out", "directory/", "$ ls"]);
        // Output of a running command still wraps.
        feed(&mut t, b"\r\n\x1b]133;C\x07abcdefghij");
        t.grid.line_editor = true;
        t.resize(5, 6);
        assert!(all(&t).1.contains(&"abcde".to_string()));
        // An image in the line stays inside the screen.
        let mut t = Terminal::for_test(20, 6);
        t.resize_with_cells(20, 6, 8, 16);
        feed(&mut t, b"$ 0123456789abcd\x1b_Ga=T,i=1,f=24,s=1,v=1;AAAA\x1b\\\r");
        t.grid.line_editor = true;
        t.resize(10, 6);
        assert_eq!(t.grid.image_placements.iter().map(|p| (p.row, p.col)).collect::<Vec<_>>(), [(0, 9)]);
    }

    #[test]
    fn clicks_select_japanese_words_and_whole_wrapped_lines() {
        let mut t = Terminal::for_test(20, 3);
        feed(&mut t, "日本語\u{3000}テキスト".as_bytes());
        t.select_word(0, 0, "", false);
        assert_eq!(t.get_selection_text(), "日本語");
        t.select_word(0, 9, "", false);
        assert_eq!(t.get_selection_text(), "テキスト");
        t.select_word(0, 9, "ス", false);
        assert_eq!(t.get_selection_text(), "テキ");
        let mut t = Terminal::for_test(10, 4);
        feed(&mut t, b"0123456789abcdef\r\nx");
        for row in 0..2 {
            t.select_line(row);
            assert_eq!(t.get_selection_text(), "0123456789abcdef");
        }
        t.select_line(2);
        assert_eq!(t.get_selection_text(), "x");
    }
}
