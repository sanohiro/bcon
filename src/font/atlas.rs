//! Find and load the system fonts.

use anyhow::{anyhow, Result};
use log::{info, warn};

/// Search and load system monospace font
///
/// Search order:
/// 1. BCON_FONT environment variable (file path)
/// 2. fontconfig (automatic best-match selection)
pub fn load_system_font() -> Result<super::fontconfig::FontData> {
    // Custom font can be specified via BCON_FONT environment variable
    if let Ok(path) = std::env::var("BCON_FONT") {
        let data = std::fs::read(&path)
            .map_err(|e| anyhow!("Failed to load BCON_FONT: {} ({})", path, e))?;
        info!("Font loaded: {} (BCON_FONT)", path);
        return Ok(super::fontconfig::FontData { bytes: data.into(), index: 0 });
    }

    // Use fontconfig to find the best monospace font
    if let Ok(data) = super::fontconfig::load_system_font_fc() {
        return Ok(data);
    }

    Err(anyhow!(
        "Monospace font not found. Install a monospace font (e.g. fonts-dejavu-core) or set BCON_FONT."
    ))
}

/// Search and load CJK font via fontconfig
pub fn find_cjk_font() -> Option<super::fontconfig::FontMatch> {
    if let Some(data) = super::fontconfig::find_cjk_font_fc() {
        return Some(data);
    }

    warn!("CJK font not found. Install a CJK font (e.g. fonts-noto-cjk) for Japanese display.");
    None
}
