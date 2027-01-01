//! Kitty graphics protocol implementation
//!
//! Supports the Kitty terminal's graphics protocol for displaying images
//! inline in the terminal. Used by tools like ranger, viu, termpdf, etc.
//!
//! ## Protocol Overview
//!
//! Images are sent via APC (Application Program Command) sequences:
//! ```text
//! ESC _G <control-data>;<payload> ESC \
//! ```
//!
//! ### Transmission Actions (a=t/T)
//! - `a=t`: Transmit image data (direct/base64)
//! - `a=T`: Transmit with display
//! - `t=d`: Direct data in payload
//! - `t=f`: Read from file path
//! - `t=t`: Read from temp file
//! - `t=s`: Read from shared memory
//!
//! ### Display Actions (a=p)
//! - Place image at cursor position
//! - `i=<id>`: Image ID to display
//! - `c=<cols>`, `r=<rows>`: Size in cells
//!
//! ### Animation (a=f)
//! - Frame-based animation support
//! - `r=<frame>`: Frame number
//! - `z=<gap>`: Inter-frame delay in ms
//!
//! ## Data Formats (f=)
//! - 8: palette index (1 byte/pixel, opaque)
//! - 16: palette index + alpha (2 bytes/pixel)
//! - 24: RGB (3 bytes/pixel)
//! - 32: RGBA (4 bytes/pixel, default)
//! - 100: PNG (decoded automatically)
//!
//! ## Reference
//! - <https://sw.kovidgoyal.net/kitty/graphics-protocol/>

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod rgb;

use super::session_image::Source;
use crate::utils::decode;
use log::{trace, warn};

pub(super) type DecodedImage = (u32, u32, Vec<u8>);

/// The one reply for any failure to read image data from a file or shared
/// memory object (the wording kitty uses)
pub const FILE_READ_ERROR: &str = "EBADF:Failed to read image file";

/// Maximum accumulated image data size (256MB)
/// Allows 8K RGBA images (7680x4320x4 = 132MB raw)
const MAX_IMAGE_DATA_SIZE: usize = 256 * 1024 * 1024;

/// Animation frame
#[derive(Debug, Clone)]
pub struct KittyFrame {
    /// Frame ID (1 = root frame)
    pub id: u32,
    /// Frame width
    pub width: u32,
    /// Frame height
    pub height: u32,
    /// X offset within image
    pub x: u32,
    /// Y offset within image
    pub y: u32,
    /// Gap to next frame in milliseconds
    pub gap: u32,
    /// Frame data (RGBA)
    pub data: Vec<u8>,
    /// Base frame ID (for delta frames, 0 = none)
    pub base_frame_id: u32,
    /// Background color for composition
    pub bgcolor: u32,
    /// Alpha blend mode (false = overwrite)
    pub alpha_blend: bool,
}

/// Kitty graphics image (with animation support)
#[derive(Debug)]
pub struct KittyImage {
    pub transient: bool,
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>, // RGBA - root frame data (frame 1)
    /// Do not move cursor after display (C=1)
    pub do_not_move_cursor: bool,
    /// Display columns (c= parameter, 0 = auto-calculate from pixel size)
    pub display_cols: u32,
    /// Display rows (r= parameter, 0 = auto-calculate from pixel size)
    pub display_rows: u32,
    /// Z-index for layering
    pub z_index: i32,
    /// Source rect (x, y, w, h)
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    /// Unicode virtual placement (U=1)
    pub unicode_placement: bool,
    /// Placement ID (p)
    pub placement_id: u32,
    /// `Some(has_alpha)` when `data` holds palette indices (f=8/16)
    /// instead of RGBA; the terminal colors them with its palette.
    pub indexed: Option<bool>,
}

/// Frame data result from a=f action
#[derive(Debug)]
pub struct KittyFrameData {
    pub transient: bool,
    /// Image ID
    pub image_id: u32,
    /// Frame number (1-based)
    pub frame_number: u32,
    /// Frame width
    pub width: u32,
    /// Frame height
    pub height: u32,
    /// X offset
    pub x: u32,
    /// Y offset
    pub y: u32,
    /// Gap to next frame as sent (z): 0 = unspecified, negative = gapless
    pub gap: i32,
    /// Frame data (RGBA)
    pub data: Vec<u8>,
    /// Base frame to copy from
    pub base_frame: u32,
    /// Compose mode (0=blend, 1=overwrite)
    pub compose_mode: u8,
    /// Background color
    pub bgcolor: u32,
}

/// Compose command parameters
#[derive(Debug)]
pub struct KittyComposeCmd {
    /// Image ID
    pub image_id: u32,
    /// Source frame number
    pub src_frame: u32,
    /// Destination frame number
    pub dst_frame: u32,
    /// Source X offset
    pub src_x: u32,
    /// Source Y offset
    pub src_y: u32,
    /// Destination X offset
    pub dst_x: u32,
    /// Destination Y offset
    pub dst_y: u32,
    /// Width to copy
    pub width: u32,
    /// Height to copy
    pub height: u32,
    /// Compose mode (0=blend, 1=overwrite)
    pub compose_mode: u8,
}

/// Animation control command
#[derive(Debug)]
pub struct KittyAnimationCmd {
    /// Image ID
    pub image_id: u32,
    /// Frame number to modify (0 = none)
    pub frame_number: u32,
    /// Frame to display (0 = no change)
    pub current_frame: u32,
    /// Animation state (0=no change, 1=stop, 2=loading, 3=running)
    pub state: u8,
    /// Loop count (0 = no change)
    pub loop_count: u32,
    /// Gap for frame_number (0 = no change, negative = gapless)
    pub gap: i32,
}

/// Result of decoding a Kitty command
#[derive(Debug)]
pub enum KittyDecodeResult {
    /// New image (a=t, a=T)
    Image(KittyImage),
    /// Frame data (a=f)
    Frame(KittyFrameData),
    /// Compose command (a=c) - no data, just parameters
    Compose(KittyComposeCmd),
    /// Animation control (a=a) - no data, just parameters
    Animation(KittyAnimationCmd),
}

/// Kitty command action
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KittyAction {
    Unsupported,
    /// Transmit only (a=t)
    Transmit,
    /// Transmit and display (a=T, default)
    TransmitAndDisplay,
    /// Display (a=p)
    Display,
    /// Delete (a=d)
    Delete,
    /// Query (a=q)
    Query,
    /// Frame load (a=f) - load frame data for animation
    Frame,
    /// Compose (a=c) - copy rectangle from one frame to another
    Compose,
    /// Animation control (a=a) - start/stop/control animation
    Animation,
}

impl Default for KittyAction {
    fn default() -> Self {
        KittyAction::Transmit
    }
}

/// Image format
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KittyFormat {
    /// RGB (f=24)
    Rgb,
    /// RGBA (f=32)
    Rgba,
    /// PNG (f=100)
    Png,
    /// Palette indices (f=8)
    Indexed,
    /// Palette indices with alpha (f=16)
    IndexedAlpha,
    /// Any other f value
    Unsupported,
}

impl Default for KittyFormat {
    fn default() -> Self {
        KittyFormat::Rgba
    }
}

/// Transmission medium
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KittyTransmission {
    /// Direct (t=d)
    Direct,
    /// File (t=f)
    File,
    /// Shared memory (t=s)
    SharedMemory,
    /// Temporary file (t=t)
    TempFile,
    /// An unrecognized t value must not fall back to direct transfer.
    Unsupported,
}

impl Default for KittyTransmission {
    fn default() -> Self {
        KittyTransmission::Direct
    }
}

/// Kitty command parameters
#[derive(Debug, Default)]
pub struct KittyParams {
    pub transient: bool,
    /// Action (a)
    pub action: KittyAction,
    /// Format (f)
    pub format: KittyFormat,
    /// Transmission medium (t)
    pub transmission: KittyTransmission,
    /// Image ID (i)
    pub id: u32,
    /// Image number (I) - for identifying multiple images
    pub number: u32,
    /// Width (s)
    pub width: u32,
    /// Height (v)
    pub height: u32,
    /// Chunk continuation flag (m): 1=continue, 0=end
    pub more: bool,
    /// Compression (o): z=zlib
    pub compression: Option<char>,
    /// Quiet mode (q): 1=no response on success, 2=no response
    pub quiet: u8,
    /// Placement X (x)
    pub x: u32,
    /// Placement Y (y)
    pub y: u32,
    /// Cell width (c)
    pub cols: u32,
    /// Cell height (r)
    pub rows: u32,
    /// Z index (z)
    pub z_index: i32,
    /// Delete target (d): a=all, i=id, etc.
    pub delete_target: Option<char>,
    /// Bytes to read from a file or shared memory object (S, 0 = to the end)
    pub data_size: u32,
    /// Offset to start reading a file or shared memory object at (O)
    pub data_offset: u32,
    /// Feature query target action (e)
    pub feature: Option<char>,
    /// Supported keys in request order, only for feature queries.
    pub feature_keys: String,

    // Animation parameters
    /// Frame number (r) - 1-based frame index
    pub frame_number: u32,
    /// Other frame number (c) - for compose: destination frame
    pub other_frame_number: u32,
    /// Frame gap (z) - milliseconds between frames
    pub gap: i32,
    /// Compose mode (C) - 0=alpha blend, 1=overwrite
    pub compose_mode: u8,
    /// Animation state (s) - 1=stop, 2=loading, 3=running
    pub animation_state: u8,
    /// Loop count (v) - 0=ignored, 1=infinite, n>1=play n-1 times
    pub loop_count: u32,
    /// Base frame (c) - frame to copy from for new frames
    pub base_frame: u32,
    /// Frame X offset (X) - where to place frame data
    pub frame_x: u32,
    /// Frame Y offset (Y) - where to place frame data
    pub frame_y: u32,
    /// Background color (Y) - for frame composition
    pub bgcolor: u32,
    /// Source rect width (w parameter, 0=full)
    pub src_w: u32,
    /// Source rect height (h parameter, 0=full)
    pub src_h: u32,
    /// Do not move cursor (C=1 for display actions)
    pub do_not_move_cursor: bool,
    /// Unicode virtual placement (U=1)
    pub unicode_placement: bool,
    /// Placement ID (p)
    pub placement_id: u32,
    /// Parent image ID for relative placement (P)
    pub parent_id: u32,
    /// Parent placement ID for relative placement (Q)
    pub parent_placement_id: u32,
    /// Horizontal offset from parent (H)
    pub rel_h: i32,
    /// Vertical offset from parent (V)
    pub rel_v: i32,
}

/// Expand direct RGB transfers while the latest chunk is still hot. Keep
/// at most two incomplete pixel bytes for the next independently padded chunk.
struct StreamingRgb {
    rgba: Vec<u8>,
    limit: usize,
    consumed: usize,
}

impl StreamingRgb {
    // Recycled storage starts full. Only pixels from this transfer are valid.
    fn written(&self) -> usize {
        (self.consumed / 3 * 4).min(self.limit)
    }

    /// Recycled frames have space for the full image. Decode into the
    /// unwritten tail, advancing only after validating every Base64 byte.
    /// On fallback absorb overwrites this space and finish truncates it.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn decode_into_spare(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() < 128 || bytes.len() % rgb::BLOCK != 0 || !rgb::available() {
            return false;
        }
        let start = self.written();
        let Some(dst) = self.rgba.get_mut(start..start + bytes.len()) else { return false };
        // SAFETY: the CPU feature is available and both slices hold complete blocks.
        if !unsafe { rgb::decode_rgb(dst, bytes) } {
            return false;
        }
        self.consumed += bytes.len() / 4 * 3;
        true
    }

    fn absorb(&mut self, bytes: &mut Vec<u8>) {
        let complete = bytes.len() / 3 * 3;
        let start = self.written();
        let end = (start + complete / 3 * 4).min(self.limit);
        // Wait for actual data before trusting dimensions. Once enough of
        // a 1080p frame has arrived, avoid growing past the recycle limit.
        if start >= 64 * 1024 && end > self.rgba.capacity()
            && self.limit <= 8 * 1024 * 1024 && self.limit - start <= 4 * 1024 * 1024
        {
            self.rgba.reserve_exact(self.limit - start);
        }
        if end > self.rgba.len() {
            self.rgba.resize(end, 0);
        }
        expand_rgb(&mut self.rgba[start..end], bytes);
        self.consumed += complete;
        bytes.copy_within(complete.., 0);
        bytes.truncate(bytes.len() - complete);
    }
}

/// Kitty decoder
pub struct KittyDecoder {
    /// Accumulated decoded payload bytes.
    /// Each chunk's base64 payload is a self-contained unit (may end with `=`
    /// padding), so we decode per-chunk and append the resulting bytes here.
    payload_buffer: Vec<u8>,
    rgb: Option<StreamingRgb>,
    /// Current parameters
    params: KittyParams,
    /// Whether this is the first chunk
    first_chunk: bool,
    last_chunk: std::time::Instant,
    discard: bool,
    /// The transfer was dropped because no chunk arrived for a minute.
    expired: bool,
}

impl KittyDecoder {
    pub fn new() -> Self {
        Self {
            payload_buffer: Vec::new(),
            rgb: None,
            params: KittyParams::default(),
            first_chunk: true,
            last_chunk: std::time::Instant::now(),
            discard: false,
            expired: false,
        }
    }

    /// Release an abandoned transfer. Keep its state until the final chunk so
    /// a delayed suffix cannot be published as a complete image.
    pub fn expire(&mut self, now: std::time::Instant) {
        if !self.discard
            && now.duration_since(self.last_chunk) >= std::time::Duration::from_secs(60)
        {
            self.discard = true;
            self.expired = true;
            self.params.feature_keys = String::new();
            self.payload_buffer = Vec::new();
            self.rgb = None;
        }
    }

    /// Consume a full-size continuation straight from the PTY. Strict
    /// Base64 validation also rules out embedded APC terminators and cancels.
    /// Leave malformed or split chunks to the normal escape parser.
    pub fn try_continuation(&mut self, data: &[u8]) -> Option<usize> {
        const HEADER: &[u8] = b"Gm=1;";
        const END: usize = HEADER.len() + 4096;
        if self.first_chunk || self.discard || data.get(END..END + 2) != Some(b"\x1b\\")
            || !data.starts_with(HEADER)
        {
            return None;
        }
        let bytes = &data[HEADER.len()..END];
        if !self.decode_strict(bytes, self.remaining()) {
            return None;
        }
        self.convert_rgb();
        self.last_chunk = std::time::Instant::now();
        Some(END + 2)
    }

    fn remaining(&self) -> usize {
        let consumed = self.rgb.as_ref().map_or(0, |rgb| rgb.consumed);
        MAX_IMAGE_DATA_SIZE - consumed - self.payload_buffer.len()
    }

    fn decode_strict(&mut self, bytes: &[u8], room: usize) -> bool {
        let upper = bytes.len() / 4 * 3;
        if bytes.len() % 4 != 0 || upper > room {
            return false;
        }
        // A partial pixel needs the general decoder. Charge both decoding
        // and expansion to Decode when the operations are fused.
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if self.payload_buffer.is_empty() {
            if let Some(rgb) = &mut self.rgb {
                if crate::latency::video(crate::latency::VideoStage::Decode, || rgb.decode_into_spare(bytes)) {
                    return true;
                }
            }
        }
        // Reserve geometrically before decode_append to avoid growing per chunk.
        let len = self.payload_buffer.len();
        let cap = self.payload_buffer.capacity();
        if len + upper > cap {
            // Cap the last doubling at the raw frame size. Do not trust
            // dimensions to allocate ahead of normal geometric growth.
            let p = &self.params;
            let mut needed = upper;
            if len >= 64 * 1024 && p.transmission == KittyTransmission::Direct
                && p.format == KittyFormat::Rgba && p.compression.is_none()
            {
                // Padding can put the upper bound two bytes past a full frame.
                needed -= bytes.iter().rev().take(2).take_while(|&&b| b == b'=').count();
                if let Ok(size) = rgba_size(p.width, p.height) {
                    if len + needed <= size && size < cap * 2 {
                        self.payload_buffer.reserve_exact(size - len);
                    }
                }
            }
            self.payload_buffer.reserve(needed);
        }
        crate::latency::video(crate::latency::VideoStage::Decode, || {
            base64_simd::STANDARD.decode_append(bytes, &mut self.payload_buffer).is_ok()
        })
    }

    fn convert_rgb(&mut self) {
        if self.payload_buffer.is_empty() { return; }
        if let Some(rgb) = &mut self.rgb {
            crate::latency::video(crate::latency::VideoStage::Convert, || rgb.absorb(&mut self.payload_buffer));
        }
    }

    #[cfg(test)]
    fn process(&mut self, data: &[u8]) -> (bool, Option<Vec<u8>>) {
        self.process_with_spare(data, &mut Vec::new())
    }

    /// Process an APC and return the completion flag and optional reply.
    pub fn process_with_spare(&mut self, data: &[u8], spare: &mut Vec<u8>) -> (bool, Option<Vec<u8>>) {
        self.last_chunk = std::time::Instant::now();
        // Parse data after 'G'
        // Format: key=value,key=value,...;base64data

        // Validate the entire initial command before applying any parameters.
        // For continuations a strict Base64 decode proves the payload is ASCII.
        let end = memchr::memchr(b';', data).unwrap_or(data.len());
        let payload = data.get(end + 1..).unwrap_or_default();
        let checked = if self.first_chunk { data } else { &data[..end] };
        let params_str = match std::str::from_utf8(checked) {
            Ok(s) => &s[..end],
            Err(_) => {
                self.discard = true;
                warn!("Kitty: invalid UTF-8 in APC");
                return (true, None);
            }
        };

        // Parse parameters if first chunk
        if self.first_chunk {
            self.parse_params(params_str);
            let p = &self.params;
            if p.more && p.transmission == KittyTransmission::Direct
                && p.format == KittyFormat::Rgb && p.compression.is_none()
                && matches!(p.action, KittyAction::Transmit | KittyAction::TransmitAndDisplay)
            {
                if let Ok(limit) = rgba_size(p.width, p.height) {
                    // Overwrite matching storage without zeroing each chunk.
                    let rgba = if spare.len() == limit {
                        std::mem::take(spare)
                    } else {
                        Vec::new()
                    };
                    self.rgb = Some(StreamingRgb { rgba, limit, consumed: 0 });
                }
            }
            self.first_chunk = false;
        } else if matches!(params_str, "m=1" | "m=0") {
            self.params.more = params_str == "m=1";
        } else {
            // The continuation flag belongs to this chunk. An omitted m on
            // the final chunk means m=0, even when preceding chunks had m=1.
            self.params.more = false;
            // For subsequent chunks, only update the m and q parameters.
            for part in params_str.split(',') {
                if let Some((key, value)) = part.split_once('=') {
                    match key {
                        "m" => self.params.more = value == "1",
                        // kitty lets any chunk ask for silence.
                        "q" => if let Ok(quiet @ 1..) = value.parse() { self.params.quiet = quiet; },
                        _ => {}
                    }
                }
            }
        }

        // Decode each chunk's base64 payload independently and append the
        // resulting bytes. Chunks are self-contained base64 units per the Kitty
        // protocol — e.g. chafa ends every chunk with `=` padding — so we must
        // NOT concatenate raw base64 across chunks (that would drop the
        // leftover bits of each chunk's final group into the next chunk's
        // bitstream and shift the decoded output).
        if !self.discard && !payload.is_empty() {
            let bytes = payload;
            let room = self.remaining();
            let fast = self.decode_strict(bytes, room);
            if !fast && std::str::from_utf8(bytes).is_err() {
                self.discard = true;
                warn!("Kitty: invalid UTF-8 in APC");
                return (true, None);
            }
            if !fast && !append_lenient(bytes, &mut self.payload_buffer, room) {
                self.payload_buffer = Vec::new();
                self.rgb = None;
                self.discard = true;
                warn!(
                    "Kitty: image data exceeds {}MB limit, discarding transfer",
                    MAX_IMAGE_DATA_SIZE / 1024 / 1024
                );
            } else {
                self.convert_rgb();
            }
        }

        // mpv sends m=1 with each complete shared memory name. Waiting
        // for a continuation would concatenate names across video frames.
        if self.params.more && self.params.transmission != KittyTransmission::SharedMemory {
            return (false, None);
        }

        // Complete
        (true, None)
    }

    /// Parse parameters
    fn parse_params(&mut self, params_str: &str) {
        for part in params_str.split(',') {
            if let Some((key, value)) = part.split_once('=') {
                match key {
                    "a" => {
                        self.params.action = match value {
                            "t" => KittyAction::Transmit,
                            "T" => KittyAction::TransmitAndDisplay,
                            "p" => KittyAction::Display,
                            "d" => KittyAction::Delete,
                            "q" => KittyAction::Query,
                            "f" => KittyAction::Frame,
                            "c" => KittyAction::Compose,
                            "a" => KittyAction::Animation,
                            _ => KittyAction::Unsupported,
                        };
                    }
                    "f" => {
                        self.params.format = match value {
                            "8" => KittyFormat::Indexed,
                            "16" => KittyFormat::IndexedAlpha,
                            "24" => KittyFormat::Rgb,
                            "32" => KittyFormat::Rgba,
                            "100" => KittyFormat::Png,
                            _ => KittyFormat::Unsupported,
                        };
                    }
                    "S" => {
                        self.params.data_size = value.parse().unwrap_or(u32::MAX);
                    }
                    "O" => {
                        self.params.data_offset = value.parse().unwrap_or(u32::MAX);
                    }
                    "e" => {
                        self.params.feature = value.chars().next();
                    }
                    "N" => self.params.transient = value.parse::<u32>().unwrap_or(0) & 1 != 0,
                    "t" => {
                        self.params.transmission = match value {
                            "d" => KittyTransmission::Direct,
                            "f" => KittyTransmission::File,
                            "s" => KittyTransmission::SharedMemory,
                            "t" => KittyTransmission::TempFile,
                            _ => KittyTransmission::Unsupported,
                        };
                    }
                    "i" => {
                        self.params.id = value.parse().unwrap_or(0);
                    }
                    "I" => {
                        self.params.number = value.parse().unwrap_or(0);
                    }
                    "s" => {
                        // s = width for images, animation_state for a=a
                        let v = value.parse().unwrap_or(0);
                        self.params.width = v;
                        self.params.animation_state = u8::try_from(v).unwrap_or_default();
                    }
                    "v" => {
                        // v = height for images, loop_count for animation
                        let v = value.parse().unwrap_or(0);
                        self.params.height = v;
                        self.params.loop_count = v;
                    }
                    "w" => {
                        self.params.src_w = value.parse().unwrap_or(0);
                    }
                    "h" => {
                        self.params.src_h = value.parse().unwrap_or(0);
                    }
                    "m" => {
                        self.params.more = value == "1";
                    }
                    "o" => {
                        self.params.compression = Some(match value { "z" => 'z', "s" => 's', "p" => 'p', _ => '?' });
                    }
                    "q" => {
                        self.params.quiet = value.parse().unwrap_or(0);
                    }
                    "x" => {
                        self.params.x = value.parse().unwrap_or(0);
                    }
                    "y" => {
                        self.params.y = value.parse().unwrap_or(0);
                    }
                    "c" => {
                        let v = value.parse().unwrap_or(0);
                        self.params.cols = v;
                        self.params.base_frame = v;
                        self.params.other_frame_number = v;
                    }
                    "r" => {
                        // r = rows for placement, frame_number for animation
                        let v = value.parse().unwrap_or(0);
                        self.params.rows = v;
                        self.params.frame_number = v;
                    }
                    "z" => {
                        // z = z_index for placement, gap for animation
                        let v: i32 = value.parse().unwrap_or(0);
                        self.params.z_index = v;
                        self.params.gap = v;
                    }
                    "d" => {
                        self.params.delete_target = value.chars().next();
                    }
                    // Animation-specific parameters (uppercase)
                    "X" => {
                        self.params.frame_x = value.parse().unwrap_or(0);
                    }
                    "Y" => {
                        // Y = frame_y for animation, bgcolor for certain commands
                        let v = value.parse().unwrap_or(0);
                        self.params.frame_y = v;
                        self.params.bgcolor = v;
                    }
                    "C" => {
                        let v: u8 = value.parse().unwrap_or(0);
                        self.params.compose_mode = v;
                        // C=1 also means "do not move cursor" for display actions
                        self.params.do_not_move_cursor = v == 1;
                    }
                    "U" => {
                        let v: u8 = value.parse().unwrap_or(0);
                        self.params.unicode_placement = v == 1;
                    }
                    "p" => {
                        self.params.placement_id = value.parse().unwrap_or(0);
                    }
                    "P" => {
                        self.params.parent_id = value.parse().unwrap_or(0);
                    }
                    "Q" => {
                        self.params.parent_placement_id = value.parse().unwrap_or(0);
                    }
                    "H" => {
                        self.params.rel_h = value.parse().unwrap_or(0);
                    }
                    "V" => {
                        self.params.rel_v = value.parse().unwrap_or(0);
                    }
                    _ => trace!("Kitty: unknown param {}={}", key, value),
                }
            }
        }
        // Ordinary image transfers never need a copy of their header.
        if self.params.action == KittyAction::Query {
            if let Some(action) = self.params.feature {
                self.params.feature_keys = supported_feature_keys(action, params_str);
            }
        }
    }

    /// Decode complete, generate result based on action.
    /// `id` is the image the command acts on, already resolved from `i=`/`I=`.
    pub(super) fn finish(
        self,
        id: u32,
        allow_remote: bool,
        spare: Vec<u8>,
        read_session: impl FnOnce(Source, &str, &KittyParams, Vec<u8>) -> Result<DecodedImage, String>,
    ) -> Result<KittyDecodeResult, String> {
        if self.discard {
            return Err("image transfer expired or exceeds memory limit".into());
        }
        let mut params = self.params;
        if params.action == KittyAction::Unsupported {
            return Err("EINVAL:unsupported action".into());
        }
        if params.transmission == KittyTransmission::Unsupported {
            return Err("EINVAL:unsupported transmission medium".into());
        }
        if params.format == KittyFormat::Unsupported {
            return Err("EINVAL:unsupported format".into());
        }
        if !matches!(params.compression, None | Some('z' | 's' | 'p')) {
            return Err("EINVAL:unsupported compression".into());
        }

        // payload_buffer already contains decoded bytes (chunks are decoded
        // on arrival in process_with_spare()).
        let raw_data = if let Some(mut rgb) = self.rgb {
            rgb.rgba.truncate(rgb.written());
            // The RGBA decoder also pads truncated images with transparent
            // pixels, matching the non-streaming RGB conversion.
            params.format = KittyFormat::Rgba;
            rgb.rgba
        } else {
            self.payload_buffer
        };
        trace!("Kitty: total decoded payload = {} bytes", raw_data.len());

        // Handle non-data actions first
        match params.action {
            KittyAction::Delete => {
                return Err("delete action".to_string());
            }
            KittyAction::Compose => {
                // Compose command - no data payload needed
                return Ok(KittyDecodeResult::Compose(KittyComposeCmd {
                    image_id: id,
                    src_frame: params.frame_number,
                    dst_frame: params.other_frame_number,
                    src_x: params.frame_x,
                    src_y: params.frame_y,
                    dst_x: params.x,
                    dst_y: params.y,
                    width: params.src_w,
                    height: params.src_h,
                    compose_mode: params.compose_mode,
                }));
            }
            KittyAction::Animation => {
                // Animation control - no data payload needed
                return Ok(KittyDecodeResult::Animation(KittyAnimationCmd {
                    image_id: id,
                    frame_number: params.frame_number,
                    current_frame: params.other_frame_number,
                    state: params.animation_state,
                    loop_count: params.loop_count,
                    gap: params.gap,
                }));
            }
            _ => {}
        }

        // Actions that need data (Transmit, TransmitAndDisplay, Display, Frame, Query)
        // Every failure to read a file or shared memory object gets the same
        // reply, so a client learns nothing about files it cannot read
        // (spec); the reason goes to the log only.
        if params.action == KittyAction::Frame
            && matches!(params.format, KittyFormat::Indexed | KittyFormat::IndexedAlpha)
        {
            return Err("EINVAL:indexed color frames are not supported".into());
        }
        let (width, height, rgba) = if params.transmission == KittyTransmission::Direct {
            decode_payload(&params, raw_data)?
        } else {
            // kitten icat sets S to the name length in its 1x1 RGB capability
            // probes. Read the whole object and still require exactly three
            // bytes. Never reinterpret a range on a real image transfer.
            if params.action == KittyAction::Query
                && matches!(params.transmission, KittyTransmission::TempFile | KittyTransmission::SharedMemory)
                && params.format == KittyFormat::Rgb
                && (params.width, params.height) == (1, 1)
                && params.compression.is_none()
                && params.data_offset == 0
                && params.data_size as usize == raw_data.len()
                && params.data_size > 3
            {
                params.data_size = 0;
            }
            load_data_from_transmission(&params, raw_data, allow_remote, spare, read_session)
                .map_err(|e| {
                    warn!("Kitty: failed to read image data: {}", e);
                    FILE_READ_ERROR.to_string()
                })?
        };

        if params.action == KittyAction::Frame {
            return Ok(KittyDecodeResult::Frame(KittyFrameData {
                transient: params.transient,
                image_id: id,
                frame_number: params.frame_number,
                width,
                height,
                x: params.x,
                y: params.y,
                gap: params.gap,
                data: rgba,
                base_frame: params.base_frame,
                compose_mode: u8::from(params.frame_x == 1),
                bgcolor: params.bgcolor,
            }));
        }

        // For image actions (Transmit, TransmitAndDisplay, Query)
        trace!("Kitty: decoded image {}x{} (id={})", width, height, id);

        Ok(KittyDecodeResult::Image(KittyImage {
            transient: params.transient,
            id,
            width,
            height,
            data: rgba,
            do_not_move_cursor: params.do_not_move_cursor,
            display_cols: params.cols,
            display_rows: params.rows,
            z_index: params.z_index,
            src_x: params.x,
            src_y: params.y,
            src_w: params.src_w,
            src_h: params.src_h,
            unicode_placement: params.unicode_placement,
            placement_id: params.placement_id,
            indexed: match params.format {
                KittyFormat::Indexed => Some(false),
                KittyFormat::IndexedAlpha => Some(true),
                _ => None,
            },
        }))
    }

    /// Direct PNG or compressed data large enough to delay a frame.
    pub fn slow_to_decode(&self) -> bool {
        if self.params.transmission != KittyTransmission::Direct
            || (self.params.format != KittyFormat::Png && self.params.compression.is_none())
        {
            return false;
        }
        if self.payload_buffer.len() >= 256 * 1024 { return true; }
        // Highly compressible images can be expensive despite a tiny payload.
        let mut size = (self.params.width, self.params.height);
        if self.params.format == KittyFormat::Png && self.payload_buffer.starts_with(b"\x89PNG\r\n\x1a\n") {
            if let Some(header) = self.payload_buffer.get(16..24) {
                size = (u32::from_be_bytes(header[..4].try_into().unwrap()),
                        u32::from_be_bytes(header[4..].try_into().unwrap()));
            }
        }
        u64::from(size.0) * u64::from(size.1) >= 512 * 512
    }

    /// After handling standalone actions, check for a new transfer replacing
    /// one whose client was killed or disconnected. Clients may
    /// repeat the whole header on every chunk, so look for keys that cannot
    /// belong to this transfer.
    pub fn interrupted_by(&self, data: &[u8]) -> bool {
        if data.starts_with(b"m=1;") || data.starts_with(b"m=0;") {
            return false;
        }
        let end = memchr::memchr(b';', data).unwrap_or(data.len());
        let Ok(control) = std::str::from_utf8(&data[..end]) else { return false };
        let (mut action, mut named, mut other_medium) = (None, false, false);
        for (key, value) in control.split(',').filter_map(|part| part.split_once('=')) {
            match key {
                "a" => action = Some(value),
                "i" => named |= value.parse().is_ok_and(|id: u32| id != 0 && id != self.params.id),
                "I" => named |= value.parse().is_ok_and(|id: u32| id != 0 && id != self.params.number),
                "t" => other_medium = matches!(value, "f" | "t" | "s"),
                _ => {}
            }
        }
        if other_medium && self.params.transmission == KittyTransmission::Direct { return true; }
        match action {
            Some("q") => self.params.action != KittyAction::Query || named || self.expired,
            Some("t" | "T") => named || self.expired,
            // An omitted action defaults to transmit, but an m/q-only
            // continuation still belongs to the old transfer after expiry.
            None => named,
            _ => false,
        }
    }

    /// Direct, uncompressed RGB data decoded across multiple APCs.
    pub fn streaming_rgb(&self) -> bool {
        self.rgb.is_some()
    }

    pub fn params(&self) -> &KittyParams {
        &self.params
    }
}

pub(super) fn read_regular_image(file: &std::fs::File, params: &KittyParams) -> Result<Vec<u8>, String> {
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    read_range(file, image_range(&metadata, params)?)
}

fn read_range(file: &std::fs::File, range: std::ops::Range<usize>) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::FileExt;
    let mut data = vec![0; range.len()];
    file.read_exact_at(&mut data, range.start as u64).map_err(|e| e.to_string())?;
    Ok(data)
}

/// Select the access policy before passing a path to the pane's opener.
fn load_data_from_transmission(
    params: &KittyParams,
    raw_data: Vec<u8>,
    allow_remote: bool,
    spare: Vec<u8>,
    read_session: impl FnOnce(Source, &str, &KittyParams, Vec<u8>) -> Result<DecodedImage, String>,
) -> Result<DecodedImage, String> {
    let source = match params.transmission {
        KittyTransmission::Direct => unreachable!("direct images have no path"),
        KittyTransmission::File if !allow_remote => Source::Staged,
        KittyTransmission::File => Source::File,
        KittyTransmission::TempFile if allow_remote => Source::Temporary,
        KittyTransmission::SharedMemory if allow_remote => Source::Shared,
        _ => return Err("transfer disabled by security.allow_kitty_remote".into()),
    };
    let path = std::str::from_utf8(&raw_data).map_err(|_| "invalid image path encoding")?;
    read_session(source, path, params, spare)
}

/// Decode image data according to format
fn rgba_size(width: u32, height: u32) -> Result<usize, String> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > (MAX_IMAGE_DATA_SIZE / 4) as u64 {
        return Err("image dimensions exceed RGBA limit".into());
    }
    Ok(pixels as usize * 4)
}

// Validate the opened descriptor before allocating or unlinking. A file can
// contain several images, so compare the selected range with the raw layout.
pub(super) fn image_range(metadata: &std::fs::Metadata, params: &KittyParams) -> Result<std::ops::Range<usize>, String> {
    if !metadata.is_file() || metadata.len() > MAX_IMAGE_DATA_SIZE as u64 {
        return Err("expected a regular image file within the size limit".into());
    }
    let mut range = select_range(metadata.len() as usize, params.data_offset, params.data_size)?;
    if params.compression.is_none() {
        if let Some(bytes) = pixel_bytes(params)? {
            // A shared buffer may have spare capacity (e.g. terminal-code).
            // Without S, read just the raw frame. Queries and explicit ranges
            // still require an exact match before authorizing cleanup.
            if params.transmission == KittyTransmission::SharedMemory
                && params.data_size == 0
                && params.action != KittyAction::Query
                && range.len() > bytes
            {
                range.end = range.start + bytes;
            }
            if range.len() != bytes {
                return Err("image size does not match pixel layout".into());
            }
        }
    }
    Ok(range)
}

fn pixel_bytes(params: &KittyParams) -> Result<Option<usize>, String> {
    let channels = match params.format {
        KittyFormat::Rgb => 3,
        KittyFormat::Rgba => 4,
        KittyFormat::Indexed => 1,
        KittyFormat::IndexedAlpha => 2,
        KittyFormat::Png | KittyFormat::Unsupported => return Ok(None),
    };
    Ok(Some(rgba_size(params.width, params.height)? / 4 * channels))
}

fn validate_pixel_size(params: &KittyParams, size: usize) -> Result<(), String> {
    if pixel_bytes(params)?.is_some_and(|bytes| size != bytes) {
        return Err("image size does not match pixel layout".into());
    }
    Ok(())
}

fn select_range(len: usize, offset: u32, size: u32) -> Result<std::ops::Range<usize>, String> {
    let start = offset as usize;
    let end = if size == 0 { len } else { start.saturating_add(size as usize) };
    if start > len || end > len {
        return Err("image data is smaller than the requested range".into());
    }
    Ok(start..end)
}

// Complete validation before authorizing removal of a named image. Encoded
// and compressed data cannot be validated from the file length alone.
pub(super) fn decode_payload(params: &KittyParams, mut data: Vec<u8>) -> Result<DecodedImage, String> {
    if let Some(compression @ ('s' | 'p')) = params.compression {
        return decode_zstd(params, &data, compression == 'p');
    }
    if params.compression == Some('z') {
        let bytes = pixel_bytes(params)?;
        if let (KittyFormat::Rgb, Some(bytes)) = (params.format, bytes) {
            let mut pixels = vec![0; bytes / 3 * 4];
            if decode::zlib(&data, &mut pixels[bytes / 3..]) == Some(bytes) {
                decode::expand(&mut pixels, 3);
                return Ok((params.width, params.height, pixels));
            }
        } else if let Some(bytes) = bytes {
            let mut pixels = vec![0; bytes];
            if decode::zlib(&data, &mut pixels) == Some(bytes) {
                return Ok((params.width, params.height, pixels));
            }
        }
        // PNG data, or pixels that do not match their layout.
        data = decompress_zlib(&data, bytes.unwrap_or(MAX_IMAGE_DATA_SIZE))?;
    }
    // Do not acknowledge a truncated probe just because the regular video
    // path tolerates and pads partial frames.
    if params.action == KittyAction::Query
        || (params.compression.is_some() && params.transmission != KittyTransmission::Direct)
    {
        validate_pixel_size(params, data.len())?;
    }
    decode_image_data(params, data)
}

fn decode_zstd(params: &KittyParams, data: &[u8], planar: bool) -> Result<DecodedImage, String> {
    let einval = |e| format!("EINVAL:{e}");
    let bytes = pixel_bytes(params)?.ok_or("EINVAL:zstd compression cannot be used with PNG images")?;
    let pixels = params.width as usize * params.height as usize;
    let channels = bytes / pixels;
    if planar && channels < 3 {
        return Err("EINVAL:the planar filter cannot be used with indexed images".into());
    }
    let expand = channels == 3 && !planar;
    let mut out = vec![0; if expand { pixels * 4 } else { bytes }];
    let start = out.len() - bytes;
    decode::zstd(data, &mut out[start..]).map_err(einval)?;
    if planar { out = decode::planar(&mut out, params.width as usize, channels); }
    if expand { decode::expand(&mut out, 3); }
    Ok((params.width, params.height, out))
}

fn decode_image_data(params: &KittyParams, data: Vec<u8>) -> Result<(u32, u32, Vec<u8>), String> {
    match params.format {
        KittyFormat::Unsupported => Err("EINVAL:unsupported format".into()),
        KittyFormat::Indexed | KittyFormat::IndexedAlpha => {
            let (w, h) = (params.width, params.height);
            if w == 0 || h == 0 {
                return Err("missing width/height for indexed data".to_string());
            }
            // Same pixel limit as RGBA; the colored image is RGBA.
            let pixels = rgba_size(w, h)? / 4;
            let bpp = if params.format == KittyFormat::IndexedAlpha { 2 } else { 1 };
            if data.len() != pixels * bpp {
                return Err(format!(
                    "indexed data size mismatch: expected {}, got {}",
                    pixels * bpp,
                    data.len()
                ));
            }
            Ok((w, h, data))
        }
        KittyFormat::Png => decode_png(data),
        KittyFormat::Rgb => {
            let w = params.width;
            let h = params.height;
            if w == 0 || h == 0 {
                return Err("missing width/height for RGB".to_string());
            }
            let rgba = rgb_to_rgba(&data, w, h)?;
            Ok((w, h, rgba))
        }
        KittyFormat::Rgba => {
            let w = params.width;
            let h = params.height;
            if w == 0 || h == 0 {
                return Err("missing width/height for RGBA".to_string());
            }
            let expected_size = rgba_size(w, h)?;
            if data.len() > expected_size {
                return Err("RGBA data exceeds pixel layout".into());
            }
            let mut data = data;
            if data.len() != expected_size {
                trace!(
                    "RGBA size: expected {}, got {} (delta {})",
                    expected_size, data.len(),
                    expected_size as i64 - data.len() as i64
                );
                data.resize(expected_size, 0);
            }
            Ok((w, h, data))
        }
    }
}

/// Base64 decode — lenient: skips invalid bytes instead of aborting.
/// Some mpv versions emit chunks with stray bytes; aborting the
/// entire frame on a single bad byte makes video unplayable.
fn append_lenient(input: &[u8], output: &mut Vec<u8>, room: usize) -> bool {
    let limit = output.len() + room;
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;

    for &byte in input {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => continue, // skip invalid bytes instead of aborting
        };
        buf = (buf << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if output.len() == limit { return false; }
            output.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    true
}

/// Recalculate PNG chunk CRCs for compatibility with non-conforming PNGs.
/// Many image generators produce PNGs with incorrect CRCs; real terminals
/// (Kitty, etc.) silently accept them. We do the same by fixing CRCs before decode.
fn fix_png_checksums(data: &mut Vec<u8>) {
    if data.len() < 12 || !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return;
    }

    // The decoder owns the encoded bytes. Only the four checksum bytes
    // need changing, even for a multi-megabyte IDAT chunk.
    let mut any_fixed = false;
    let mut pos = 8;
    while data.len() - pos >= 12 {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        if len > data.len() - pos - 12 {
            return;
        }
        let end = pos + 8 + len;
        let mut crc = flate2::Crc::new();
        crc.update(&data[pos + 4..end]);
        let checksum = crc.sum().to_be_bytes();
        if data[end..end + 4] != checksum {
            data[end..end + 4].copy_from_slice(&checksum);
            any_fixed = true;
        }
        pos = end + 4;
    }
    if any_fixed {
        trace!("Kitty: fixed PNG chunk CRCs");
    }
    // Preserve the previous decoder's handling of short trailing fragments.
    data.truncate(pos);
}

/// PNG decode
fn decode_png(data: Vec<u8>) -> Result<DecodedImage, String> {
    decode::png(&data, MAX_IMAGE_DATA_SIZE).map_or_else(|| decode_other_image(data), Ok)
}

/// Decode 16-bit and damaged PNGs, and other image formats.
pub(crate) fn decode_other_image(mut data: Vec<u8>) -> Result<DecodedImage, String> {
    use image::io::Reader as ImageReader;
    use std::io::Cursor;

    fix_png_checksums(&mut data);

    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return decode_png_pixels(&data);
    }
    // Keep accepting other image formats supported by the legacy path.
    let reader = ImageReader::new(Cursor::new(&data))
        .with_guessed_format()
        .map_err(|e| format!("PNG format error: {}", e))?;

    let format = reader.format().ok_or("unknown image format")?;
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    rgba_size(w, h)?;
    let mut reader = ImageReader::with_format(Cursor::new(&data), format);
    let mut limits = image::io::Limits::default();
    limits.max_alloc = Some(MAX_IMAGE_DATA_SIZE as u64);
    reader.limits(limits);

    let img = reader
        .decode()
        .map_err(|e| format!("PNG decode error: {}", e))?;

    // RGB conversion can allocate another full frame. Release the encoded
    // chunks before that allocation.
    drop(data);
    let rgba = img.into_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    let raw = rgba.into_raw();

    // Guard against decompression bombs: decoded RGBA can be far larger than compressed PNG
    if raw.len() > MAX_IMAGE_DATA_SIZE {
        return Err(format!(
            "decoded PNG too large: {}x{} = {} bytes (max {})",
            width,
            height,
            raw.len(),
            MAX_IMAGE_DATA_SIZE
        ));
    }

    Ok((width, height, raw))
}

/// Decode into one allocation. Narrow 16-bit channels from the front and
/// expand shorter pixels backwards, so unread source bytes stay intact.
fn decode_png_pixels(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    use image::ImageDecoder;
    let mut limits = image::io::Limits::default();
    limits.max_alloc = Some(MAX_IMAGE_DATA_SIZE as u64);
    let decoder = image::codecs::png::PngDecoder::with_limits(data, limits)
        .map_err(|e| format!("PNG decode error: {e}"))?;
    let (width, height) = decoder.dimensions();
    let len = rgba_size(width, height)?;
    let color = decoder.color_type();
    let channels = color.channel_count() as usize;
    let bytes = usize::try_from(decoder.total_bytes()).ok()
        .filter(|&n| n <= MAX_IMAGE_DATA_SIZE).ok_or("PNG exceeds pixel limit")?;
    let mut pixels = vec![0; bytes.max(len)];
    decoder.read_image(&mut pixels[..bytes]).map_err(|e| format!("PNG decode error: {e}"))?;
    if color.bytes_per_pixel() as usize == channels * 2 {
        for i in 0..bytes / 2 {
            let sample = u16::from_ne_bytes([pixels[2*i], pixels[2*i+1]]);
            pixels[i] = ((u32::from(sample) + 128) / 257) as u8;
        }
    }
    if channels < 4 {
        for i in (0..len / 4).rev() {
            let offset = channels * i;
            let c = pixels[offset];
            let rgba = match channels {
                1 => [c, c, c, 255],
                2 => [c, c, c, pixels[offset + 1]],
                _ => [c, pixels[offset + 1], pixels[offset + 2], 255],
            };
            pixels[i*4..i*4+4].copy_from_slice(&rgba);
        }
    }
    pixels.truncate(len);
    if bytes > len { pixels.shrink_to_fit(); }
    Ok((width, height, pixels))
}

/// Only expand complete pixels, leaving any truncated image tail transparent.
pub(crate) fn expand_rgb(dst: &mut [u8], src: &[u8]) {
    #[cfg(target_arch = "x86_64")]
    if src.len() >= 64 && std::is_x86_feature_detected!("ssse3") {
        // SAFETY: guard each implementation with its CPU feature check.
        let blocks = if std::is_x86_feature_detected!("avx2") {
            unsafe { expand_rgb_avx2(dst, src) }
        } else {
            unsafe { expand_rgb_ssse3(dst, src) }
        };
        return expand_rgb_scalar(&mut dst[blocks * 16..], &src[blocks * 12..]);
    }
    #[cfg(target_arch = "aarch64")]
    if src.len() >= 48 && crate::neon::available() {
        // SAFETY: NEON is available and the helper bounds both slices.
        let n = unsafe { crate::neon::expand_rgb(dst, src) };
        return expand_rgb_scalar(&mut dst[n * 4..], &src[n * 3..]);
    }
    expand_rgb_scalar(dst, src);
}

fn expand_rgb_scalar(dst: &mut [u8], src: &[u8]) {
    for (pixel, rgb) in dst.chunks_exact_mut(4).zip(src.chunks_exact(3)) {
        pixel.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn expand_rgb_ssse3(dst: &mut [u8], src: &[u8]) -> usize {
    use std::arch::x86_64::*;
    let order = _mm_setr_epi8(0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1);
    let alpha = _mm_set1_epi32(0xff00_0000u32 as i32);
    // Each unaligned load reads four bytes beyond its 12-byte RGB group.
    let blocks = (dst.len() / 16).min(src.len().saturating_sub(4) / 12);
    for i in 0..blocks {
        // SAFETY: the block count bounds both 16-byte accesses. The input
        // and output slices are disjoint and need no special alignment.
        unsafe {
            let rgb = _mm_loadu_si128(src.as_ptr().add(i * 12).cast());
            let rgba = _mm_or_si128(_mm_shuffle_epi8(rgb, order), alpha);
            _mm_storeu_si128(dst.as_mut_ptr().add(i * 16).cast(), rgba);
        }
    }
    blocks
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn expand_rgb_avx2(dst: &mut [u8], src: &[u8]) -> usize {
    use std::arch::x86_64::*;
    // Align the boundary between two 12-byte groups to the shuffle lanes
    // by loading four preceding bytes. Handle the first group separately.
    let blocks = (dst.len() / 16).min(src.len().saturating_sub(4) / 12);
    if blocks == 0 {
        return 0;
    }
    let order = _mm256_setr_epi8(
        4, 5, 6, -1, 7, 8, 9, -1, 10, 11, 12, -1, 13, 14, 15, -1,
        0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1,
    );
    let alpha = _mm256_set1_epi32(0xff00_0000u32 as i32);
    let first = 2 - blocks % 2;
    // SAFETY: AVX2 implies SSSE3. The prefix consumes one or two groups.
    unsafe { expand_rgb_ssse3(&mut dst[..first * 16], &src[..first * 12 + 4]) };
    let mut i = first;
    while i < blocks {
        // SAFETY: i >= 1 and i + 2 <= blocks. The load ends at
        // (i + 2) * 12 + 4 and the store ends at (i + 2) * 16.
        unsafe {
            let rgb = _mm256_loadu_si256(src.as_ptr().add(i * 12 - 4).cast());
            let rgba = _mm256_or_si256(_mm256_shuffle_epi8(rgb, order), alpha);
            _mm256_storeu_si256(dst.as_mut_ptr().add(i * 16).cast(), rgba);
        }
        i += 2;
    }
    blocks
}

/// Convert RGB to RGBA
fn rgb_to_rgba(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let output_size = rgba_size(width, height)?;
    let expected = output_size / 4 * 3;
    // Tolerate minor size differences — base64 chunk boundaries or
    // mpv version quirks can cause a few hundred bytes of drift.
    // Use whichever is smaller to avoid out-of-bounds reads.
    let usable = data.len().min(expected);
    if data.len() != expected {
        trace!(
            "RGB size: expected {}, got {} (delta {}), using {}",
            expected, data.len(),
            expected as i64 - data.len() as i64, usable
        );
    }

    let pixel_count = usable / 3;
    let mut rgba = vec![0; output_size];
    expand_rgb(&mut rgba, &data[..pixel_count * 3]);

    Ok(rgba)
}

/// zlib decompression (with output size limit)
fn decompress_zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut decoder = flate2::read::ZlibDecoder::new(data);
    let mut output = Vec::new();

    // Read in chunks with size limit to prevent memory exhaustion
    let mut buf = [0u8; 65536];
    loop {
        match decoder.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if n > limit - output.len() {
                    return Err(format!("decompressed data too large (max {limit} bytes)"));
                }
                output.extend_from_slice(&buf[..n]);
            }
            Err(e) => return Err(format!("zlib decompress error: {}", e)),
        }
    }
    Ok(output)
}

/// Read data from shared memory (POSIX shm)
fn open_shared_memory(name: &std::ffi::CStr) -> std::io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;

    // SAFETY: name is NUL-terminated and the flags never create an object.
    let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: shm_open returned a new descriptor owned by this File.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

pub(super) fn open_owned_shm(name: &str) -> Result<(std::fs::File, std::ffi::CString), String> {
    use std::os::unix::fs::MetadataExt;
    let leaf = name.strip_prefix('/').unwrap_or(name);
    if matches!(leaf, "" | "." | "..") || leaf.contains('/') {
        return Err("invalid shm name".into());
    }
    let c_name = std::ffi::CString::new(format!("/{leaf}")).map_err(|_| "invalid shm name")?;

    let file = open_shared_memory(&c_name).map_err(|e| format!("shm_open failed: {e}"))?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.uid() != nix::unistd::Uid::effective().as_raw() {
        return Err("shared memory belongs to another user".into());
    }

    Ok((file, c_name))
}

pub(super) fn read_shared_memory(name: &str, params: &KittyParams, spare: Vec<u8>) -> Result<DecodedImage, String> {
    let (file, c_name) = open_owned_shm(name)?;
    let range = image_range(&file.metadata().map_err(|e| e.to_string())?, params)?;
    read_then_unlink(file, &c_name, raw_layout(params), |file| read_shm_pixels(file, params, range, spare))
}

pub(super) fn raw_layout(params: &KittyParams) -> bool {
    params.compression.is_none() && params.format != KittyFormat::Png
}

pub(super) fn read_shm_pixels(
    file: &std::fs::File,
    params: &KittyParams,
    range: std::ops::Range<usize>,
    spare: Vec<u8>,
) -> Result<DecodedImage, String> {
    // A producer can truncate the object. Use bounded reads rather than
    // mmap, expanding packed RGB directly into the texture buffer.
    if params.format == KittyFormat::Rgb && params.compression.is_none()
        && range.start == 0
    {
        let bytes = rgba_size(params.width, params.height)?;
        let rgba = crate::latency::video(crate::latency::VideoStage::Convert,
            || read_packed_rgb(file, bytes, spare))?;
        return Ok((params.width, params.height, rgba));
    }
    decode_payload(params, read_range(file, range)?)
}

/// Kitty t=s requires read, unlink, then close. Clean up a validated object
/// even on a short read, without losing the original read error.
fn read_then_unlink<T>(
    file: std::fs::File,
    name: &std::ffi::CStr,
    validated: bool,
    read: impl FnOnce(&std::fs::File) -> Result<T, String>,
) -> Result<T, String> {
    let result = read(&file);
    if validated || result.is_ok() {
        unlink_if_same(&file, name);
    }
    result
}

pub(super) fn unlink_if_same(file: &std::fs::File, name: &std::ffi::CStr) {
    use std::os::unix::fs::MetadataExt;
    // Renaming the previous frame keeps its link count nonzero. Verify
    // the name still identifies our open object. POSIX has no atomic
    // compare-and-unlink, so replacement after this check is still possible.
    let same_object = file.metadata().is_ok_and(|opened| {
        opened.nlink() != 0
            && open_shared_memory(name).and_then(|f| f.metadata()).is_ok_and(|current| {
                current.dev() == opened.dev() && current.ino() == opened.ino()
            })
    });
    if same_object {
        // SAFETY: name is a validated, NUL-terminated POSIX shm name.
        if unsafe { libc::shm_unlink(name.as_ptr()) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::NotFound {
                warn!("Kitty: shm_unlink failed: {err}");
            }
        }
    }
}

fn read_packed_rgb(mut source: impl std::io::Read, rgba_bytes: usize, mut pixels: Vec<u8>) -> Result<Vec<u8>, String> {
    // Every output byte is overwritten, including alpha. Discard mismatched
    // buffers rather than growing a previous frame past the requested size.
    if pixels.len() != rgba_bytes {
        pixels = vec![0u8; rgba_bytes];
    }
    const PIXELS_PER_BLOCK: usize = 64 * 1024;
    let mut block = [0u8; 3 * PIXELS_PER_BLOCK];
    for dst in pixels.chunks_mut(4 * PIXELS_PER_BLOCK) {
        let src = &mut block[..dst.len() / 4 * 3];
        source.read_exact(src).map_err(|e| format!("shm read failed: {e}"))?;
        expand_rgb(dst, src);
    }
    Ok(pixels)
}

/// Keys a reply echoes back to identify the command it answers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ReplyKeys {
    /// Image id (i)
    pub id: u32,
    /// Image number (I)
    pub number: u32,
    /// Placement id (p)
    pub placement: u32,
    /// Frame number (r), for a=f and a=a
    pub frame: u32,
}

/// Generate a Kitty response: `ESC _G i=..,I=..,p=..,r=..[,extra];message ESC \`.
/// `extra` holds the supported keys of a feature query.
pub fn make_response(keys: ReplyKeys, extra: &str, message: &str) -> Vec<u8> {
    use std::fmt::Write;
    let mut out = String::from("\x1b_G");
    let pairs = [("i", keys.id), ("I", keys.number), ("p", keys.placement), ("r", keys.frame)];
    for (key, value) in pairs.into_iter().filter(|&(_, v)| v != 0) {
        if out.len() > 3 {
            out.push(',');
        }
        let _ = write!(out, "{key}={value}");
    }
    if !extra.is_empty() {
        if out.len() > 3 {
            out.push(',');
        }
        out.push_str(extra);
    }
    let _ = write!(out, ";{message}\x1b\\");
    out.into_bytes()
}

/// Whether an APC arriving during a chunked transfer is a command of its own
/// rather than the transfer's next chunk. Continuation chunks carry only `m`
/// and `q` (plus `a=f` for frames), so an explicit delete, put, animation,
/// compose or feature query action marks a new command. Returns the action.
pub fn standalone_action(data: &[u8]) -> Option<char> {
    // The common video continuation cannot contain a standalone action.
    if data.starts_with(b"m=1;") || data.starts_with(b"m=0;") {
        return None;
    }
    // The payload is validated by process_with_spare(). Only the header selects the action.
    let end = memchr::memchr(b';', data).unwrap_or(data.len());
    let control = std::str::from_utf8(&data[..end]).ok()?;
    let mut action = None;
    let mut feature = false;
    for part in control.split(',') {
        match part.split_once('=') {
            Some(("a", value)) => action = value.chars().next(),
            Some(("e", _)) => feature = true,
            _ => {}
        }
    }
    match action? {
        a @ ('d' | 'p' | 'a' | 'c') => Some(a),
        'q' if feature => Some('q'),
        _ => None,
    }
}

/// Keys of a feature query (`a=q,e=<action>`) that bcon supports with that
/// action, in the order they were sent, led by `e` itself. Empty when the
/// action is unknown, which tells the client it is unsupported.
fn supported_feature_keys(action: char, header: &str) -> String {
    use std::fmt::Write;
    if !"tTqpdfac".contains(action) {
        return String::new();
    }
    let mut out = format!("e={action}");
    for (key, value) in header.split(',').filter_map(|part| part.split_once('=')) {
        if feature_supported(action, key, value) {
            let _ = write!(out, ",{key}={value}");
        }
    }
    out
}

fn feature_supported(action: char, key: &str, value: &str) -> bool {
    let uint = || value.parse::<u32>().is_ok_and(|v| v != 0);
    let int = || value.parse::<i32>().is_ok_and(|v| v != 0);
    let one = || value == "1";
    let transmit = matches!(action, 't' | 'T' | 'q' | 'f');
    let display = matches!(action, 'T' | 'p');
    match (key, action) {
        ("t", _) if transmit => matches!(value, "d" | "f" | "t" | "s"),
        ("o", _) if transmit => matches!(value, "z" | "s" | "p"),
        ("f", 'f') => matches!(value, "24" | "32" | "100"),
        ("f", _) if transmit => matches!(value, "8" | "16" | "24" | "32" | "100"),
        ("s" | "v" | "S" | "O", _) if transmit => uint(),
        ("N", _) if transmit => one(),
        ("x" | "y" | "c" | "r" | "Y", 'f') => uint(),
        ("z", 'f') => int(),
        ("X", 'f') => one(),
        ("p" | "x" | "y" | "w" | "h" | "X" | "Y" | "c" | "r" | "P" | "Q", _) if display => uint(),
        ("C" | "U", _) if display => one(),
        ("z" | "H" | "V", _) if display => int(),
        ("d", 'd') => value.len() == 1 && "aAcCfFnNiIpPqQrRxXyYzZ".contains(value),
        ("p" | "x" | "y", 'd') => uint(),
        ("z", 'd') => int(),
        ("s", 'a') => matches!(value, "1" | "2" | "3"),
        ("v" | "r" | "c", 'a') => uint(),
        ("z", 'a') => int(),
        ("r" | "c" | "x" | "y" | "w" | "h" | "X" | "Y", 'c') => uint(),
        ("C", 'c') => one(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_frame_cost_accounts_for_dimensions() {
        let mut decoder = KittyDecoder::new();
        decoder.process(b"a=t,f=24,s=1920,v=1080,o=z;");
        assert!(decoder.slow_to_decode());
        let mut decoder = KittyDecoder::new();
        decoder.process(b"a=t,f=100;");
        decoder.payload_buffer = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x04\0\0\0\x03\0".to_vec();
        assert!(decoder.slow_to_decode());
    }

    #[test]
    fn in_place_png_conversion_matches_image() {
        use image::{ColorType::*, ImageEncoder};
        for color in [L8, La8, Rgb8, Rgba8, L16, La16, Rgb16, Rgba16] {
            let mut png = Vec::new();
            let pixels: Vec<_> = (0..35 * color.bytes_per_pixel() as usize).map(|i| (i * 77) as u8).collect();
            image::codecs::png::PngEncoder::new(&mut png).write_image(&pixels, 7, 5, color).unwrap();
            let expected = image::load_from_memory(&png).unwrap().into_rgba8().into_raw();
            assert_eq!(decode_png(png).unwrap(), (7, 5, expected), "{color:?}");
        }
    }

    #[test]
    fn png_crc_repair_keeps_the_input_allocation_and_pixels() {
        use image::ImageEncoder;
        let mut png = Vec::new();
        let rgba = [10, 20, 30, 40, 50, 60, 70, 80];
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, 2, 1, image::ColorType::Rgba8)
            .unwrap();
        let original = png.clone();
        png[29] ^= 1; // IHDR checksum
        *png.last_mut().unwrap() ^= 1; // IEND checksum
        let address = png.as_ptr();
        fix_png_checksums(&mut png);
        assert_eq!(png.as_ptr(), address);
        assert_eq!(png, original);
        assert_eq!(decode_png(png).unwrap(), (2, 1, rgba.to_vec()));
        let mut invalid = b"\x89PNG\r\n\x1a\n\xff\xff\xff\xffIDAT1234".to_vec();
        let before = invalid.clone();
        fix_png_checksums(&mut invalid);
        assert_eq!(invalid, before);
        assert!(decode_png(invalid).is_err());
    }

    fn b64_encode(data: &[u8]) -> String {
        const TBL: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
        let mut i = 0;
        while i + 3 <= data.len() {
            let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | data[i + 2] as u32;
            out.push(TBL[((n >> 18) & 0x3f) as usize] as char);
            out.push(TBL[((n >> 12) & 0x3f) as usize] as char);
            out.push(TBL[((n >> 6) & 0x3f) as usize] as char);
            out.push(TBL[(n & 0x3f) as usize] as char);
            i += 3;
        }
        let rem = data.len() - i;
        if rem == 1 {
            let n = (data[i] as u32) << 16;
            out.push(TBL[((n >> 18) & 0x3f) as usize] as char);
            out.push(TBL[((n >> 12) & 0x3f) as usize] as char);
            out.push_str("==");
        } else if rem == 2 {
            let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
            out.push(TBL[((n >> 18) & 0x3f) as usize] as char);
            out.push(TBL[((n >> 12) & 0x3f) as usize] as char);
            out.push(TBL[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        out
    }

    /// Reproduces the chafa-style chunked Kitty transmission where each chunk
    /// is a self-contained base64 unit ending in `=` padding. The bug: bcon
    /// used to concatenate raw base64 across chunks and skip `=` during decode,
    /// leaking 2 leftover bits from each chunk's final group into the next
    /// chunk and producing `num_chunks * 2 / 8` extra bytes in the output.
    #[test]
    fn chunked_base64_with_per_chunk_padding_decodes_exact() {
        let w = 32u32;
        let h = 16u32;
        let pixel_count = (w * h) as usize;
        // Distinct byte pattern so off-by-one errors become visible.
        let rgba: Vec<u8> = (0..pixel_count * 4).map(|i| (i & 0xff) as u8).collect();
        assert_eq!(rgba.len(), 32 * 16 * 4);

        // Chunk size chosen so each chunk encodes to a base64 unit ending in
        // `=` padding (512 bytes → 684 chars with one trailing `=`, matching
        // chafa's actual chunking).
        let chunk_bytes = 512;
        let chunks: Vec<&[u8]> = rgba.chunks(chunk_bytes).collect();
        let num_chunks = chunks.len();
        assert!(num_chunks >= 2);

        let mut decoder = KittyDecoder::new();
        // First APC: metadata only, no payload, m=1 (chafa-style).
        let first = format!("a=T,f=32,s={},v={},m=1", w, h);
        decoder.process(first.as_bytes());

        for (i, chunk) in chunks.iter().enumerate() {
            let more = if i + 1 < num_chunks { 1 } else { 0 };
            let body = format!("m={};{}", more, b64_encode(chunk));
            decoder.process(body.as_bytes());
        }

        let result = decoder.finish(1, false, Vec::new(), |_, _, _, _| Err("no session file".into())).expect("decode");
        match result {
            KittyDecodeResult::Image(img) => {
                assert_eq!(img.width, w);
                assert_eq!(img.height, h);
                assert_eq!(img.data.len(), rgba.len());
                assert_eq!(img.data, rgba);
            }
            _ => panic!("expected Image result"),
        }
    }

    #[test]
    fn packed_rgb_crosses_block_boundaries_and_rejects_short_reads() {
        for count in [1usize, 16383, 16384, 16385, 49153, 65535, 65536, 65537, 131073] {
            let rgb: Vec<_> = (0..3 * count).map(|n| n as u8).collect();
            let rgba = read_packed_rgb(rgb.as_slice(), count * 4, vec![71; count * 4]).unwrap();
            assert_eq!(rgba, rgb_to_rgba(&rgb, count as u32, 1).unwrap());
            assert!(read_packed_rgb(&rgb[1..], count * 4, Vec::new()).is_err());
        }
    }

    #[test]
    fn rgb_expansion_matches_scalar_for_unaligned_and_truncated_chunks() {
        let src: Vec<_> = (0..4096).map(|i| (i * 17) as u8).collect();
        for len in (0..128).chain(3056..3088) {
            for size in [0, 17, len / 3 * 4, len * 2] {
                let mut expected = vec![23; size + 3];
                let mut actual = expected.clone();
                expand_rgb_scalar(&mut expected[1..1 + size], &src[3..3 + len]);
                expand_rgb(&mut actual[1..1 + size], &src[3..3 + len]);
                assert_eq!(actual, expected, "len={len} size={size}");
            }
        }
    }

    #[test]
    fn invalid_utf8_is_rejected_before_lenient_base64() {
        let mut command = KittyDecoder::new();
        assert!(command.process(b"a=d;bad\xff").0);
        assert_ne!(command.params.action, KittyAction::Delete);
        let mut chunks = KittyDecoder::new();
        assert!(!chunks.process(b"m=1;QUJD").0);
        assert!(chunks.process(b"m=1;QQ==\xff").0);
        assert!(chunks.discard);

        for bytes in [b"m=1;QU\xffD".as_slice(), b"m=1;QQ==\xff", b"m=\xff;QUJD"] {
            let mut d = KittyDecoder::new();
            assert!(d.process(bytes).0);
            assert!(d.discard);
        }
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[test]
    fn later_chunks_can_ask_for_silence() {
        let mut d = KittyDecoder::new();
        assert!(!d.process(b"a=t,f=24,s=1,v=1,m=1;").0);
        assert!(!d.process(b"m=1,q=2;AQ").0);
        assert!(d.process(b"m=0,q=0;ID").0);
        assert_eq!(d.params().quiet, 2);
    }

    #[test]
    fn recycled_rgb_decodes_without_a_staging_buffer() {
        if !rgb::available() { return; }
        let mut d = KittyDecoder::new();
        let mut spare = vec![0xaa; 4096];
        assert!(!d.process_with_spare(b"a=T,f=24,s=1024,v=1,m=1;", &mut spare).0);
        let raw: Vec<u8> = (0..3072).map(|i| (i * 71 + i / 23) as u8).collect();
        let data = format!("Gm=1;{}\x1b\\", b64_encode(&raw));
        assert_eq!(d.try_continuation(data.as_bytes()), Some(data.len()));
        let pixels = d.rgb.as_ref().unwrap();
        assert_eq!(pixels.consumed, raw.len());
        for (pixel, rgb) in pixels.rgba.chunks_exact(4).zip(raw.chunks_exact(3)) {
            assert_eq!(pixel, [rgb[0], rgb[1], rgb[2], 255]);
        }
        assert_eq!(d.payload_buffer.capacity(), 0);
    }

    #[test]
    fn recycled_rgb_resumes_after_independently_padded_chunks() {
        let mut d = KittyDecoder::new();
        let mut spare = vec![0xaa; 96 * 4];
        assert!(!d.process_with_spare(b"a=T,f=24,s=96,v=1,m=1;", &mut spare).0);
        let input: Vec<_> = (0..288).map(|i| (i * 53) as u8).collect();
        // The first block has a full vector of Base64 but ends in padding.
        // The second starts mid-pixel. Only the last can use fused decoding.
        for chunk in [&input[..94], &input[94..190], &input[190..192], &input[192..]] {
            assert!(!d.process(format!("m=1;{}", b64_encode(chunk)).as_bytes()).0);
        }
        assert!(d.process(b"m=0;").0);
        let result = d.finish(1, false, Vec::new(), |_, _, _, _| unreachable!()).unwrap();
        let KittyDecodeResult::Image(image) = result else { panic!("expected image") };
        let mut expected = vec![0; 96 * 4];
        expand_rgb_scalar(&mut expected, &input);
        assert_eq!(image.data, expected);
    }

    #[test]
    fn rejected_rgb_continuation_cannot_publish_tentative_pixels() {
        let mut d = KittyDecoder::new();
        let mut spare = vec![0xaa; 4100];
        assert!(!d.process_with_spare(b"a=T,f=24,s=1025,v=1,m=1;AQID", &mut spare).0);
        let mut data = format!("Gm=1;{}\x1b\\", "AQID".repeat(1024)).into_bytes();
        data[4100] = 0x18;
        assert_eq!(d.try_continuation(&data), None);
        assert_eq!(d.rgb.as_ref().unwrap().consumed, 3);
        assert!(d.process(b"m=0;BAUG").0);
        let result = d.finish(1, false, Vec::new(), |_, _, _, _| unreachable!()).unwrap();
        let KittyDecodeResult::Image(image) = result else { panic!("expected image") };
        assert_eq!(&image.data[..8], &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(image.data[8..].iter().all(|&x| x == 0));
    }

    #[test]
    fn invalid_full_continuation_leaves_partial_payload_intact() {
        let mut d = KittyDecoder::new();
        assert!(!d.process(b"a=T,f=24,s=1025,v=1,m=1;/w==").0);
        let mut data = b"Gm=1;".to_vec();
        data.extend_from_slice(&b"AQID".repeat(1024));
        data.extend_from_slice(b"\x1b\\");
        for bad in [0x18, 0x1a, 0x1b, 0x9c, b'!'] {
            data[4098] = bad;
            assert_eq!(d.try_continuation(&data), None);
            assert_eq!(d.payload_buffer, [255]);
            assert_eq!(d.rgb.as_ref().unwrap().consumed, 0);
        }
        data[4098] = b'Q';
        assert_eq!(d.try_continuation(&data[..data.len()-1]), None);
        assert_eq!(d.try_continuation(&data), Some(data.len()));
        assert_eq!(d.rgb.as_ref().unwrap().consumed, 3072);
        d.expire(std::time::Instant::now() + std::time::Duration::from_secs(61));
        assert_eq!(d.try_continuation(&data), None);
    }

    #[test]
    fn direct_rgba_growth_stops_at_the_padded_frame_size() {
        let mut d = KittyDecoder::new();
        assert!(!d.process(b"a=T,f=32,s=257,v=257,m=1;").0);
        assert_eq!(d.payload_buffer.capacity(), 0);
        let input = vec![0x85; 257 * 257 * 4];
        for chunk in input.chunks(3072) {
            assert!(!d.process(format!("m=1;{}", b64_encode(chunk)).as_bytes()).0);
        }
        assert_eq!(d.payload_buffer, input);
        assert!(d.payload_buffer.capacity() < input.len() * 3 / 2);
        assert!(d.process(b"m=0;AAAA").0);
        assert!(d.finish(1, false, Vec::new(), |_, _, _, _| unreachable!()).is_err());
    }

    #[test]
    fn full_hd_stream_stays_within_the_recycle_budget() {
        let mut rgb = StreamingRgb { rgba: Vec::new(), limit: 1920 * 1080 * 4, consumed: 0 };
        let mut bytes = Vec::new();
        while rgb.written() < rgb.limit {
            bytes.resize(3072, 0);
            rgb.absorb(&mut bytes);
        }
        assert!(rgb.rgba.capacity() <= 8 * 1024 * 1024);
    }

    #[test]
    fn streamed_video_reserves_only_after_receiving_data() {
        let mut d = KittyDecoder::new();
        assert!(!d.process(b"a=T,f=24,s=640,v=360,m=1;").0);
        assert_eq!(d.rgb.as_ref().unwrap().rgba.capacity(), 0);
        let input: Vec<_> = (0..640 * 360 * 3).map(|i| (i * 13) as u8).collect();
        for chunk in input.chunks(3071) {
            assert!(!d.process(format!("m=1;{}", b64_encode(chunk)).as_bytes()).0);
        }
        assert!(d.process(b"m=0;").0);
        let KittyDecodeResult::Image(img) = d.finish(1, false, Vec::new(), |_, _, _, _| unreachable!()).unwrap()
            else { panic!("expected image") };
        let mut expected = vec![0; 640 * 360 * 4];
        expand_rgb_scalar(&mut expected, &input);
        assert_eq!(img.data, expected);
    }

    #[test]
    fn streamed_rgb_respects_independent_padding_and_partial_pixels() {
        for spare_len in [0, 8, 12, 16] {
            for len in 0..=13 {
                let bytes: Vec<u8> = (0..len).collect();
                for size in 1..=5 {
                    let mut d = KittyDecoder::new();
                    let mut spare = vec![0xaa; spare_len];
                    d.process_with_spare(b"a=T,f=24,s=3,v=1,m=1;", &mut spare);
                    assert_eq!(spare.is_empty(), matches!(spare_len, 0 | 12));
                    for chunk in bytes.chunks(size) {
                        d.process(format!("m=1;{}", b64_encode(chunk)).as_bytes());
                        assert!(d.payload_buffer.len() < 3);
                    }
                    assert!(d.process(b"m=0;").0);
                    let KittyDecodeResult::Image(img) = d.finish(1, false, spare, |_, _, _, _| unreachable!()).unwrap()
                        else { panic!("expected image") };
                    assert_eq!(img.data, rgb_to_rgba(&bytes, 3, 1).unwrap());
                }
            }
        }
    }

    #[test]
    fn reject_unknown_action_before_requesting_an_image() {
        let mut decoder = KittyDecoder::new();
        decoder.process(b"a=X,t=t,f=32,s=1,v=1;YWJj");
        let result = decoder.finish(1, true, Vec::new(), |_, _, _, _| panic!("unexpected read"));
        assert!(matches!(result, Err(e) if e.starts_with("EINVAL")));
    }

    #[test]
    fn compressed_pixels_respect_the_declared_layout() {
        use std::io::Write;
        for (format, size) in [(32, 4), (32, 5), (24, 4), (16, 3), (8, 2)] {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
            z.write_all(&vec![0; size]).unwrap();
            let data = b64_encode(&z.finish().unwrap());
            let mut decoder = KittyDecoder::new();
            decoder.process(format!("a=t,f={format},s=1,v=1,o=z;{data}").as_bytes());
            let result = decoder.finish(1, false, Vec::new(), |_, _, _, _| unreachable!());
            assert_eq!(result.is_ok(), size == format / 8);
        }
    }

    #[test]
    fn zstd_pixels_match_for_every_format_and_filter() {
        let decode = |keys: &str, data: &[u8]| {
            let mut decoder = KittyDecoder::new();
            decoder.process(format!("a=t,s=7,v=5,{keys};{}", b64_encode(data)).as_bytes());
            decoder.finish(1, false, Vec::new(), |_, _, _, _| unreachable!())
        };
        let compress = |data: &[u8]| zstd::bulk::compress(data, 3).unwrap();
        for channels in [1, 2, 3, 4] {
            let pixels: Vec<u8> = (0..35 * channels).map(|i| (i * i * 7 + i / 3) as u8).collect();
            let format = channels * 8;
            let raw = decode(&format!("f={format}"), &pixels);
            let Ok(KittyDecodeResult::Image(raw)) = raw else { panic!() };
            let keys = format!("f={format},o=s");
            let Ok(KittyDecodeResult::Image(image)) = decode(&keys, &compress(&pixels)) else { panic!("{keys}") };
            assert_eq!(image.data, raw.data, "{keys}");
            // The size must match exactly.
            for data in [&pixels[1..], &[&pixels[..], &[0]].concat()] {
                assert!(matches!(decode(&keys, &compress(data)), Err(e) if e.starts_with("EINVAL")));
            }
            assert!(matches!(decode(&keys, &pixels), Err(e) if e.starts_with("EINVAL")));

            // Apply the filter as the specification describes it.
            let mut planes = Vec::new();
            for channel in 0..channels {
                let plane: Vec<u8> = pixels.chunks_exact(channels)
                    .map(|p| if channel % 2 == 0 && channels > 2 { p[channel].wrapping_sub(p[1]) } else { p[channel] }).collect();
                planes.extend((0..35).map(|i| if i < 7 { plane[i] } else { plane[i].wrapping_sub(plane[i - 7]) }));
            }
            let result = decode(&format!("f={format},o=p"), &compress(&planes));
            if channels < 3 {
                assert!(matches!(result, Err(e) if e.starts_with("EINVAL")));
            } else {
                let Ok(KittyDecodeResult::Image(image)) = result else { panic!("planar {channels}") };
                assert_eq!(image.data, raw.data, "planar {channels}");
            }
        }
        assert!(matches!(decode("f=100,o=s", &compress(b"PNG")), Err(e) if e.starts_with("EINVAL")));
    }

    #[test]
    fn reject_unknown_compression_and_excess_rgba() {
        for body in ["o=x", "o=zz", "o=", "q=0"] {
            let mut decoder = KittyDecoder::new();
            let pixels = if body == "q=0" { "AAAAAAAA" } else { "AAAAAA==" };
            decoder.process(format!("a=t,f=32,s=1,v=1,{body};{pixels}").as_bytes());
            assert!(decoder.finish(1, false, Vec::new(), |_, _, _, _| unreachable!()).is_err());
        }
    }

    #[test]
    fn mpv_shared_memory_name_is_complete_even_with_more_flag() {
        let mut decoder = KittyDecoder::new();
        let name = b"mpv-kitty-0x1234";
        let body = format!("a=T,t=s,f=24,s=640,v=360,C=1,q=2,m=1;{}", b64_encode(name));
        assert!(decoder.process(body.as_bytes()).0);
        assert_eq!(decoder.payload_buffer, name);
        assert!(decoder.finish(1, false, Vec::new(), |_, _, _, _| panic!("unexpected file access")).is_err());
    }

    #[test]
    fn final_chunk_without_m_completes_kitten_transmission() {
        let rgba = [0x10, 0x20, 0x30, 0xff];
        let mut decoder = KittyDecoder::new();
        let first = format!("a=T,f=32,s=1,v=1,m=1;{}", b64_encode(&rgba[..2]));
        assert!(!decoder.process(first.as_bytes()).0);
        let last = format!("a=T;{}", b64_encode(&rgba[2..]));
        assert!(decoder.process(last.as_bytes()).0);

        match decoder.finish(1, false, Vec::new(), |_, _, _, _| Err("no session file".into())).expect("decode") {
            KittyDecodeResult::Image(image) => assert_eq!(image.data, rgba),
            _ => panic!("expected Image result"),
        }
    }

    #[test]
    fn idle_chunked_transfer_releases_payload() {
        let mut decoder = KittyDecoder::new();
        decoder.process(b"a=T,f=32,s=1,v=1,m=1;AQI=");
        assert_eq!(decoder.payload_buffer.len(), 2);
        decoder.expire(decoder.last_chunk + std::time::Duration::from_secs(61));
        assert_eq!(decoder.payload_buffer.capacity(), 0);
        assert!(decoder.process(b"m=0;AwQ=").0);
        assert!(decoder.finish(1, false, Vec::new(), |_, _, _, _| Err("no session file".into())).is_err());
    }

    /// Reproduces the mpv v0.40.0 bug from issue #7: RGB data is slightly
    /// short of expected w*h*3 (720 bytes / 240 pixels missing). bcon must
    /// pad with zeros instead of rejecting the frame.
    #[test]
    fn rgb_size_mismatch_tolerant() {
        let w = 100u32;
        let h = 100u32;
        let expected_rgb = (w * h * 3) as usize; // 30000
        let short_by = 720usize; // same magnitude as reported bug
        let actual_rgb = expected_rgb - short_by; // 29280

        let rgb_data: Vec<u8> = (0..actual_rgb).map(|i| (i & 0xff) as u8).collect();
        let b64 = b64_encode(&rgb_data);

        let mut decoder = KittyDecoder::new();
        let first = format!("a=T,f=24,s={},v={},m=0;{}", w, h, b64);
        decoder.process(first.as_bytes());

        let result = decoder.finish(1, false, Vec::new(), |_, _, _, _| Err("no session file".into()));
        assert!(result.is_ok(), "should not reject short RGB data");
        match result.unwrap() {
            KittyDecodeResult::Image(img) => {
                assert_eq!(img.width, w);
                assert_eq!(img.height, h);
                // RGBA output padded to full size
                assert_eq!(img.data.len(), (w * h * 4) as usize);
            }
            _ => panic!("expected Image result"),
        }
    }

    /// base64 with stray bytes should not abort decoding.
    #[test]
    fn base64_stray_bytes_tolerated() {
        let data = vec![0xFFu8; 12]; // 12 bytes = 16 base64 chars
        let mut b64 = b64_encode(&data);
        // Insert a stray byte (tab, null, or other non-base64)
        b64.insert(4, '\t');
        b64.insert(8, '\0' as char);

        let mut decoder = KittyDecoder::new();
        assert!(decoder.process(format!("f=24,s=4,v=1;{b64}").as_bytes()).0);
        assert_eq!(decoder.payload_buffer, data);

        let mut limited = Vec::new();
        assert!(!super::append_lenient(b64.as_bytes(), &mut limited, 11));
        assert_eq!(limited.len(), 11);
    }

    #[test]
    fn data_range_selects_size_and_offset() {
        assert_eq!(select_range(10, 0, 0).unwrap(), 0..10);
        assert_eq!(select_range(10, 2, 3).unwrap(), 2..5);
        assert_eq!(select_range(10, 7, 0).unwrap(), 7..10);
        assert!(select_range(10, 8, 3).is_err());
        assert!(select_range(10, 11, 0).is_err());
    }

    #[test]
    fn replies_list_the_identifying_keys() {
        let keys = ReplyKeys { id: 7, number: 13, placement: 2, frame: 0 };
        assert_eq!(make_response(keys, "", "OK"), b"\x1b_Gi=7,I=13,p=2;OK\x1b\\");
        let keys = ReplyKeys { number: 13, ..Default::default() };
        assert_eq!(make_response(keys, "", "ENOENT:x"), b"\x1b_GI=13;ENOENT:x\x1b\\");
        let keys = ReplyKeys { id: 31, ..Default::default() };
        assert_eq!(make_response(keys, "e=T,U=1", "OK"), b"\x1b_Gi=31,e=T,U=1;OK\x1b\\");
    }

    #[test]
    fn standalone_actions_are_recognized_mid_transfer() {
        assert_eq!(standalone_action(b"a=d,d=a"), Some('d'));
        assert_eq!(standalone_action(b"a=p,i=3;"), Some('p'));
        assert_eq!(standalone_action(b"a=q,i=3,e=T"), Some('q'));
        assert_eq!(standalone_action(b"a=q,i=3;AAAA"), None);
        assert_eq!(standalone_action(b"m=1;AAAA"), None);
        assert_eq!(standalone_action(b"a=f,m=1;AAAA"), None);
    }

    #[test]
    fn oversized_animation_and_cursor_values_do_not_wrap_to_one() {
        let mut decoder = KittyDecoder::new();
        decoder.parse_params("s=257,C=257");
        assert_eq!(decoder.params.width, 257);
        assert_eq!(decoder.params.animation_state, 0);
        assert!(!decoder.params.do_not_move_cursor);
    }

    #[test]
    fn invalid_format_does_not_open_external_payload() {
        let mut decoder = KittyDecoder::new();
        decoder.process(b"a=t,t=f,f=99,s=1,v=1;L3RtcC94");
        let err = decoder.finish(1, false, Vec::new(), |_, _, _, _| panic!("unexpected read")).unwrap_err();
        assert!(err.starts_with("EINVAL"));
    }

    #[test]
    fn indexed_and_unknown_formats() {
        let decode = |cmd: &str| {
            let mut decoder = KittyDecoder::new();
            decoder.process(cmd.as_bytes());
            decoder.finish(1, false, Vec::new(), |_, _, _, _| Err("no session file".into()))
        };
        match decode("a=t,f=16,s=1,v=1;AYA=").expect("decode") {
            KittyDecodeResult::Image(image) => {
                assert_eq!(image.indexed, Some(true));
                assert_eq!(image.data, [1, 128]);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(decode("a=t,f=8,s=2,v=1;AQ==").is_err());
        assert!(decode("a=t,f=7,s=1,v=1;/wAA").unwrap_err().starts_with("EINVAL"));
    }


    #[test]
    fn shared_frames_can_have_unused_capacity_but_not_missing_pixels() {
        let file = tempfile::tempfile().unwrap();
        file.set_len(16).unwrap();
        let meta = file.metadata().unwrap();
        let mut p = KittyParams {
            transmission: KittyTransmission::SharedMemory,
            format: KittyFormat::Rgba, width: 2, height: 1, data_offset: 3,
            ..Default::default()
        };
        assert_eq!(image_range(&meta, &p).unwrap(), 3..11);
        p.data_offset = 9;
        assert!(image_range(&meta, &p).is_err());
        p.data_offset = 0;
        p.data_size = 16;
        assert!(image_range(&meta, &p).is_err());
        p.data_size = 0;
        p.action = KittyAction::Query;
        assert!(image_range(&meta, &p).is_err());
    }

    #[test]
    fn file_ranges_validate_pixels_and_read_only_the_selected_bytes() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&[7, 8, 9, 10, 11, 12, 13]).unwrap();
        let mut p = KittyParams {
            format: KittyFormat::Rgb, width: 1, height: 1, data_offset: 2, data_size: 3,
            ..Default::default()
        };
        assert_eq!(read_regular_image(&file, &p).unwrap(), [9, 10, 11]);
        for size in [0, 2, 4, 8, u32::MAX] {
            p.data_size = size;
            assert!(read_regular_image(&file, &p).is_err());
        }
        p.data_size = 4;
        p.format = KittyFormat::Rgba;
        assert_eq!(read_regular_image(&file, &p).unwrap(), [9, 10, 11, 12]);
        let range = image_range(&file.metadata().unwrap(), &p).unwrap();
        file.set_len(5).unwrap();
        assert!(read_range(&file, range).is_err());
        assert!(read_regular_image(&std::fs::File::open("/dev/null").unwrap(), &p).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shared_rgb_checks_the_object_before_unlinking() {
        use std::io::Write;
        let p = KittyParams {
            format: KittyFormat::Rgb, width: 1, height: 1,
            ..Default::default()
        };
        for invalid in ["", "/", "/.", "..", "//name", "dir/name"] {
            assert!(read_shared_memory(invalid, &p, Vec::new()).is_err());
        }
        let mut file = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let path = file.path().to_owned();
        let name = path.file_name().unwrap().to_str().unwrap();
        file.write_all(&[1, 2]).unwrap();
        assert!(read_shared_memory(name, &p, Vec::new()).is_err());
        assert!(path.exists());
        file.write_all(&[3]).unwrap();
        assert_eq!(read_shared_memory(&format!("/{name}"), &p, Vec::new()).unwrap().2,
                   [1, 2, 3, 255]);
        assert!(!path.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shared_memory_cleanup_follows_the_read_even_on_error() {
        for short in [false, true] {
            let object = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
            let path = object.path();
            let leaf = path.file_name().unwrap().to_str().unwrap();
            let name = std::ffi::CString::new(format!("/{leaf}")).unwrap();
            object.as_file().set_len(4).unwrap();
            let result = read_then_unlink(object.reopen().unwrap(), &name, true, |file| {
                assert!(path.exists());
                if short {
                    object.as_file().set_len(2).unwrap();
                }
                read_range(file, 0..4)
            });
            assert_eq!(result.is_err(), short);
            assert!(!path.exists());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shared_memory_cleanup_skips_an_already_unlinked_object() {
        let object = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let path = object.path();
        let leaf = path.file_name().unwrap().to_str().unwrap();
        let name = std::ffi::CString::new(format!("/{leaf}")).unwrap();
        let replacement = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        object.as_file().set_len(4).unwrap();
        let result = read_then_unlink(object.reopen().unwrap(), &name, true, |file| {
            std::fs::rename(replacement.path(), path).unwrap();
            read_range(file, 0..4)
        });
        assert_eq!(result.unwrap(), [0; 4]);
        assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shared_memory_cleanup_preserves_replacement_when_original_is_renamed() {
        let original = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let moved = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let replacement = tempfile::NamedTempFile::new_in("/dev/shm").unwrap();
        let path = original.path();
        let leaf = path.file_name().unwrap().to_str().unwrap();
        let name = std::ffi::CString::new(format!("/{leaf}")).unwrap();
        original.as_file().set_len(4).unwrap();
        let result = read_then_unlink(original.reopen().unwrap(), &name, true, |file| {
            std::fs::rename(path, moved.path()).unwrap();
            std::fs::rename(replacement.path(), path).unwrap();
            read_range(file, 0..4)
        });
        assert_eq!(result.unwrap(), [0; 4]);
        assert!(path.exists(), "removed the producer's next frame");
    }

    #[test]
    fn restricted_mode_blocks_shared_memory_before_session_access() {
        let mut decoder = KittyDecoder::new();
        decoder.process(b"a=t,t=s,f=24,s=1,v=1;ZnJhbWU=");
        let result = decoder.finish(1, false, Vec::new(), |_, _, _, _| {
            panic!("shared memory reached the session without permission")
        });
        assert!(matches!(result, Err(e) if e == FILE_READ_ERROR));
    }

    #[test]
    fn icat_name_length_is_only_accepted_for_complete_rgb_probes() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let name = file.path().as_os_str().as_encoded_bytes();
        let decode = |action: char, size: usize| {
            let mut decoder = KittyDecoder::new();
            let cmd = format!("a={action},t=t,f=24,s=1,v=1,S={size};{}", b64_encode(name));
            decoder.process(cmd.as_bytes());
            decoder.finish(1, true, Vec::new(), |_, _, params, _| {
                decode_payload(params, read_regular_image(file.as_file(), params)?)
            })
        };
        file.as_file().set_len(3).unwrap();
        assert!(decode('q', name.len()).is_ok());
        assert!(decode('q', name.len() + 1).is_err());
        assert!(decode('t', name.len()).is_err());
        for len in [2, 4] {
            file.as_file().set_len(len).unwrap();
            assert!(decode('q', name.len()).is_err());
        }
    }

    #[test]
    fn file_read_failures_share_one_reply() {
        let dir = std::env::temp_dir().join(format!("bcon-kitty-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("image.rgb");
        std::fs::write(&file, [255u8, 0, 0]).unwrap();
        let decode = |medium: &str, path: &std::path::Path, extra: &str| {
            let mut decoder = KittyDecoder::new();
            let cmd = format!("a=t,t={medium},f=24,s=1,v=1{extra};{}", b64_encode(path.to_str().unwrap().as_bytes()));
            decoder.process(cmd.as_bytes());
            decoder.finish(1, true, Vec::new(), |_, p, params, _| {
                if params.transmission != KittyTransmission::File {
                    return Err("no session".into());
                }
                let file = std::fs::File::open(p).map_err(|e| e.to_string())?;
                decode_payload(params, read_regular_image(&file, params)?)
            })
        };
        assert!(decode("f", &file, "").is_ok());
        let failures = [
            decode("f", &dir.join("missing"), ""),
            decode("f", &dir, ""),
            decode("f", &file, ",S=4"),
            decode("f", &file, ",S=2"),
            decode("f", &file, ",S=invalid"),
            decode("f", &file, ",O=4294967296"),
            decode("f", &file, ",O=4"),
            decode("t", &dir.join("missing-tty-graphics-protocol"), ""),
            decode("s", std::path::Path::new("/bcon-missing-shm"), ""),
        ];
        for failure in failures {
            assert_eq!(failure.unwrap_err(), FILE_READ_ERROR);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

}
