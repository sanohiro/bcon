//! fontconfig integration
//!
//! Search and select system fonts

use anyhow::{anyhow, Result};
use fontconfig::Fontconfig;
use log::{info, warn};
use std::path::PathBuf;

/// Font search result
#[derive(Debug, Clone)]
pub struct FontMatch {
    /// Font file path
    pub path: PathBuf,
    /// Font name
    pub family: String,
    pub index: u32,
}

/// A font collection can contain several faces in a single file.
#[derive(Clone)]
pub struct FontData {
    pub bytes: FontBytes,
    pub index: u32,
}

/// Immutable font file contents, shared by all threads that use the font
#[derive(Clone)]
pub struct FontBytes(std::sync::Arc<dyn AsRef<[u8]> + Send + Sync>);

impl FontBytes {
    pub(super) fn is_same(&self, other: &Self) -> bool {
        std::ptr::eq(&**self, &**other)
    }
}

impl std::ops::Deref for FontBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] { (*self.0).as_ref() }
}

impl std::borrow::Borrow<[u8]> for FontBytes {
    fn borrow(&self) -> &[u8] { self }
}

impl<T: AsRef<[u8]> + Send + Sync + 'static> From<T> for FontBytes {
    fn from(bytes: T) -> Self { Self(std::sync::Arc::new(bytes)) }
}

impl FontMatch {
    pub(super) fn load(&self) -> Result<FontData> {
        Ok(FontData { bytes: load_font_file(&self.path)?.into(), index: self.index })
    }
}

/// Search fonts using fontconfig
pub struct FontFinder {
    _fc: Fontconfig,
}

impl FontFinder {
    /// Initialize FontFinder
    pub fn new() -> Result<Self> {
        crate::latency::startup_mark("fc_start");
        let fc = Fontconfig::new().ok_or_else(|| anyhow!("fontconfig initialization failed"))?;
        crate::latency::startup_mark("fc_init");
        info!("fontconfig initialized");
        Ok(Self { _fc: fc })
    }

    /// Search by font name
    /// Verifies that the returned font actually matches the requested family name
    /// (fontconfig always returns the "closest" match, even if completely unrelated)
    pub fn find_font(&self, family: &str) -> Option<FontMatch> {
        let name = std::ffi::CString::new(family.trim()).ok()?;
        unsafe {
            let pat = fontconfig_sys::FcPatternCreate();
            if pat.is_null() { return None; }
            fontconfig_sys::FcPatternAddString(pat, fontconfig_sys::constants::FC_FAMILY.as_ptr(), name.as_ptr().cast());
            match_pattern(pat, Some(family.trim()))
        }
    }

    pub fn find_style(&self, family: &str, bold: bool, italic: bool) -> Option<FontMatch> {
        use fontconfig_sys::{self as fc, constants::*};
        let name = std::ffi::CString::new(family).ok()?;
        let weight = if bold { FC_WEIGHT_BOLD } else { FC_WEIGHT_REGULAR };
        let slant = if italic { FC_SLANT_ITALIC } else { FC_SLANT_ROMAN };
        // SAFETY: Fontconfig copies pattern values. match_pattern consumes pat.
        unsafe {
            let pat = fc::FcPatternCreate();
            if pat.is_null() { return None; }
            fc::FcPatternAddString(pat, FC_FAMILY.as_ptr(), name.as_ptr().cast());
            fc::FcPatternAddInteger(pat, FC_WEIGHT.as_ptr(), weight);
            fc::FcPatternAddInteger(pat, FC_SLANT.as_ptr(), slant);
            match_pattern(pat, Some(family))
        }
    }

    /// Search for monospace font
    pub fn find_monospace(&self) -> Option<FontMatch> {
        // Fallback candidates
        let fallbacks = [
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Noto Sans Mono",
            "Source Code Pro",
            "Inconsolata",
            "Courier New",
            "monospace",
        ];

        for name in fallbacks {
            if let Some(m) = self.find_font(name) {
                return Some(m);
            }
        }

        warn!("Monospace font not found");
        None
    }

    /// Search for CJK font
    pub fn find_cjk(&self) -> Option<FontMatch> {
        let candidates = [
            "Noto Sans CJK JP",
            "Noto Sans CJK",
            "Source Han Sans",
            "IPA Gothic",
            "IPAGothic",
            "VL Gothic",
            "Takao Gothic",
        ];

        for name in candidates {
            if let Some(m) = self.find_font(name) {
                return Some(m);
            }
        }

        warn!("CJK font not found");
        None
    }

    /// Try known families first. Only enumerate other faces on a miss.
    pub fn emoji_fonts(&self) -> impl Iterator<Item = FontMatch> + '_ {
        let candidates = [
            "Noto Color Emoji",
            "Apple Color Emoji",
            "Twemoji",
            "EmojiOne",
        ];

        candidates.into_iter().filter_map(|name| self.find_font(name))
            .chain(std::iter::once_with(|| self.color_fonts()).flatten())
    }

    fn color_fonts(&self) -> Vec<FontMatch> {
        use fontconfig_sys as fc;
        use std::ptr;

        let mut query = fontconfig::Pattern::new(&self._fc);
        query.add_string(c"family", c"emoji");
        // Do not trim faces with overlapping charsets. Their ligatures can differ.
        // SAFETY: the query stays live and FontSet takes ownership of the result.
        let fonts = unsafe {
            let pattern = query.as_mut_ptr();
            fc::FcConfigSubstitute(ptr::null_mut(), pattern, fc::FcMatchPattern);
            fc::FcDefaultSubstitute(pattern);
            let mut result = fc::FcResultNoMatch;
            let set = fc::FcFontSort(ptr::null_mut(), pattern, 0, ptr::null_mut(), &mut result);
            if set.is_null() { return Vec::new(); }
            let fonts = fontconfig::FontSet::from_raw(&self._fc, set);
            if (*set).nfont == 0 { return Vec::new(); }
            fonts
        };
        fonts.iter().filter_map(|mut face| {
            let mut color = 0;
            // SAFETY: the pattern is borrowed for this call only.
            let status = unsafe {
                fc::FcPatternGetBool(face.as_mut_ptr(), c"color".as_ptr(), 0, &mut color)
            };
            if status != fc::FcResultMatch || color == 0 { return None; }
            Some(FontMatch {
                path: face.filename()?.into(),
                family: face.get_string(c"family").unwrap_or_default().into(),
                index: u32::try_from(face.face_index().unwrap_or(0)).ok()? & 0xffff,
            })
        }).collect()
    }

    pub fn find_emoji(&self) -> Option<FontMatch> {
        self.emoji_fonts().next().or_else(|| {
            warn!("Color emoji font not found");
            None
        })
    }

    /// Search for Nerd Font (symbol/icon font)
    pub fn find_nerd_font(&self) -> Option<FontMatch> {
        let candidates = [
            // Icons in the Mono variants are shrunk to one cell. The renderer
            // fits larger icons itself and uses a blank cell after them.
            "Hack Nerd Font",
            "HackNerdFont",
            "FiraCode Nerd Font",
            "FiraCodeNerdFont",
            "JetBrainsMono Nerd Font",
            "JetBrainsMonoNerdFont",
            "DejaVuSansMono Nerd Font",
            "DejaVuSansM Nerd Font",
            "SauceCodePro Nerd Font",
            "Symbols Nerd Font",
            "Hack Nerd Font Mono",
            "HackNerdFontMono",
            "FiraCode Nerd Font Mono",
            "FiraCodeNerdFontMono",
            "JetBrainsMono Nerd Font Mono",
            "JetBrainsMonoNerdFontMono",
            "DejaVuSansMono Nerd Font Mono",
            "DejaVuSansM Nerd Font Mono",
            "SauceCodePro Nerd Font Mono",
            "Symbols Nerd Font Mono",
        ];

        for name in candidates {
            if let Some(m) = self.find_font(name) {
                return Some(m);
            }
        }

        None
    }
}

/// Load font file
pub fn load_font_file(path: &std::path::Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| anyhow!("Failed to read font file: {} ({})", path.display(), e))
}

/// Resolve a font specifier: if it's a valid file path, read it directly.
/// Otherwise, treat it as a font family name and search via fontconfig.
pub fn resolve_font(specifier: &str) -> Result<FontData> {
    resolve_face(specifier)?.load()
}

pub fn resolve_face(specifier: &str) -> Result<FontMatch> {
    let path = std::path::Path::new(specifier);
    if path.is_absolute() && path.is_file() {
        info!("Font loaded from path: {}", specifier);
        return Ok(FontMatch { path: path.into(), family: specifier.into(), index: 0 });
    }

    // Try as font family name via fontconfig
    let finder = FontFinder::new()?;
    if let Some(font_match) = finder.find_font(specifier) {
        info!(
            "Font resolved by name: \"{}\" → {} ({})",
            specifier,
            font_match.family,
            font_match.path.display()
        );
        return Ok(font_match);
    }

    // Last resort: try as relative path
    if path.is_file() {
        info!("Font loaded from relative path: {}", specifier);
        return Ok(FontMatch { path: path.into(), family: specifier.into(), index: 0 });
    }

    Err(anyhow!(
        "Font not found: \"{}\" (not a valid path or font name)",
        specifier
    ))
}

/// Search and load system font using fontconfig
pub fn load_system_font_fc() -> Result<FontData> {
    let finder = FontFinder::new()?;

    if let Some(font_match) = finder.find_monospace() {
        info!(
            "System font (fontconfig): {} ({})",
            font_match.family,
            font_match.path.display()
        );
        return font_match.load();
    }

    Err(anyhow!("Monospace font not found via fontconfig"))
}

/// Search and load CJK font using fontconfig
pub fn find_cjk_font_fc() -> Option<FontMatch> {
    let finder = match FontFinder::new() {
        Ok(f) => f,
        Err(e) => {
            warn!("fontconfig initialization failed: {:?}", e);
            return None;
        }
    };

    if let Some(font_match) = finder.find_cjk() {
        info!(
            "CJK font (fontconfig): {} ({})",
            font_match.family,
            font_match.path.display()
        );
        return Some(font_match);
    }

    None
}

/// Search and load emoji font using fontconfig
#[allow(dead_code)]
pub fn load_emoji_font_fc() -> Option<FontData> {
    let finder = match FontFinder::new() {
        Ok(f) => f,
        Err(e) => {
            warn!("fontconfig initialization failed: {:?}", e);
            return None;
        }
    };

    if let Some(font_match) = finder.find_emoji() {
        info!(
            "Emoji font (fontconfig): {} ({})",
            font_match.family,
            font_match.path.display()
        );
        return font_match.load().ok();
    }

    None
}

/// Union of character sets advertised by installed fonts. Build lazily on
/// the first fallback and avoid a full match for each unsupported scalar.
struct Coverage(std::ptr::NonNull<fontconfig_sys::FcCharSet>);

impl Coverage {
    fn load() -> Option<Self> {
        use fontconfig_sys as fc;
        use std::ptr;
        let _fc = Fontconfig::new()?;
        // SAFETY: FcFontSort gives the caller an independently owned charset
        // and font set. No borrowed font patterns escape the call.
        unsafe {
            let pattern = fc::FcPatternCreate();
            if pattern.is_null() { return None; }
            fc::FcConfigSubstitute(ptr::null_mut(), pattern, fc::FcMatchPattern);
            fc::FcDefaultSubstitute(pattern);
            let mut result = fc::FcResultNoMatch;
            let mut charset = ptr::null_mut();
            let set = fc::FcFontSort(ptr::null_mut(), pattern, 0, &mut charset, &mut result);
            fc::FcPatternDestroy(pattern);
            if !set.is_null() { fc::FcFontSetDestroy(set); }
            ptr::NonNull::new(charset).map(Self)
        }
    }
}

impl Drop for Coverage {
    fn drop(&mut self) {
        // SAFETY: this is the owned charset returned by FcFontSort.
        unsafe { fontconfig_sys::FcCharSetDestroy(self.0.as_ptr()); }
    }
}

/// Find a font that supports a specific Unicode codepoint using fontconfig.
pub fn find_font_for_char(ch: char) -> Option<FontMatch> {
    thread_local! { static COVERAGE: Option<Coverage> = Coverage::load(); }
    if COVERAGE.with(|set| set.as_ref().is_some_and(|set| {
        // SAFETY: the charset is live for this thread-local borrow.
        unsafe { fontconfig_sys::FcCharSetHasChar(set.0.as_ptr(), ch as u32) == 0 }
    })) { return None; }
    let _fc = Fontconfig::new()?;
    let query = std::ffi::CString::new(format!(":charset={:X}:scalable=true:color=false", ch as u32)).ok()?;
    unsafe { match_pattern(fontconfig_sys::FcNameParse(query.as_ptr().cast()), None) }
}

/// Takes ownership of the query. FcFontMatch returns a second owned pattern.
unsafe fn match_pattern(pattern: *mut fontconfig_sys::FcPattern, requested: Option<&str>) -> Option<FontMatch> {
    use fontconfig_sys as fc;
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::ptr;
    if pattern.is_null() { return None; }
    fc::FcConfigSubstitute(ptr::null_mut(), pattern, fc::FcMatchPattern);
    fc::FcDefaultSubstitute(pattern);
    let mut result = fc::FcResultNoMatch;
    let matched = fc::FcFontMatch(ptr::null_mut(), pattern, &mut result);
    fc::FcPatternDestroy(pattern);
    if matched.is_null() { return None; }
    let string = |key: &CStr, index: i32| {
        let mut ptr = ptr::null_mut();
        (fc::FcPatternGetString(matched, key.as_ptr(), index, &mut ptr) == fc::FcResultMatch && !ptr.is_null())
            .then(|| CStr::from_ptr(ptr.cast()).to_bytes())
    };
    let result = (|| {
        // FcFontMatch treats the requested properties as preferences. The
        // monochrome fallback path cannot load a bitmap-only color strike.
        if requested.is_none() {
            let mut color = 0;
            let mut outline = 0;
            if fc::FcPatternGetBool(matched, c"color".as_ptr(), 0, &mut color) == fc::FcResultMatch
                && color != 0
                && fc::FcPatternGetBool(matched, c"outline".as_ptr(), 0, &mut outline) == fc::FcResultMatch
                && outline == 0 { return None; }
        }
        let mut index = 0;
        fc::FcPatternGetInteger(matched, fc::constants::FC_INDEX.as_ptr(), 0, &mut index);
        if let Some(name) = requested {
            let generic = ["monospace", "sans-serif", "serif", "emoji", "system-ui"].iter().any(|s| name.eq_ignore_ascii_case(s));
            let exact = [fc::constants::FC_FAMILY, fc::constants::FC_FULLNAME].into_iter().any(|key|
                (0..).map_while(|i| string(key.as_cstr(), i)).any(|s| s.eq_ignore_ascii_case(name.as_bytes())));
            if !generic && !exact { return None; }
        }
        Some(FontMatch {
            path: PathBuf::from(OsStr::from_bytes(string(fc::constants::FC_FILE.as_cstr(), 0)?)),
            family: String::from_utf8_lossy(string(fc::constants::FC_FAMILY.as_cstr(), 0)?).into_owned(),
            index: u32::try_from(index).ok()?,
        })
    })();
    fc::FcPatternDestroy(matched);
    result
}

/// Locate Nerd Font (symbol/icon font) using fontconfig
pub fn find_nerd_font_fc() -> Option<FontMatch> {
    let finder = match FontFinder::new() {
        Ok(f) => f,
        Err(e) => {
            warn!("fontconfig initialization failed: {:?}", e);
            return None;
        }
    };

    if let Some(font_match) = finder.find_nerd_font() {
        info!(
            "Nerd Font (fontconfig): {} ({})",
            font_match.family,
            font_match.path.display()
        );
        return Some(font_match);
    }

    None
}

/// Find Nerd Font path (for config generation)
#[allow(dead_code)]
pub fn find_nerd_font_path() -> Option<String> {
    let finder = FontFinder::new().ok()?;
    let font_match = finder.find_nerd_font()?;
    Some(font_match.path.to_string_lossy().to_string())
}
