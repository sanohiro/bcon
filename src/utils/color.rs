//! Color parsing utilities
//!
//! Consolidates hex color parsing from config and terminal modules.

#![allow(dead_code)]

/// Parse 6-digit hex color (e.g., "ff0000" -> (255, 0, 0))
/// Also supports 3-digit short format (e.g., "f00" -> (255, 0, 0))
/// Returns None on invalid input.
pub fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.trim_start_matches('#');
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b))
        }
        3 => {
            // Short format: expand F -> FF
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((r, g, b))
        }
        _ => None,
    }
}

/// Parse hex color string (RRGGBB) to normalized RGB tuple (0.0-1.0)
/// Returns (0.0, 0.0, 0.0) on invalid input.
pub fn parse_hex_color_to_f32(hex: &str) -> (f32, f32, f32) {
    match parse_hex_color(hex) {
        Some((r, g, b)) => (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0),
        None => (0.0, 0.0, 0.0),
    }
}

/// Parse hex color to [f32; 4] RGBA (alpha = 1.0)
/// Returns white [1.0, 1.0, 1.0, 1.0] on invalid input.
pub fn parse_hex_color_to_rgba(hex: &str) -> [f32; 4] {
    match parse_hex_color(hex) {
        Some((r, g, b)) => [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0],
        None => [1.0, 1.0, 1.0, 1.0],
    }
}

/// Parse an X11 color specification, as OSC 4/10/11/12 take it:
/// - `rgb:R/G/B` with 1-4 hex digits per component, scaled to 8 bits
/// - `#RGB`, `#RRGGBB`, `#RRRGGGBBB`, `#RRRRGGGGBBBB` (left-justified bits,
///   so `#f00` is `f0/00/00` as in X11)
/// - `rgbi:R/G/B` with floating point intensities in 0.0-1.0
///
/// X11 color names are not supported.
pub fn parse_osc_color(data: &[u8]) -> Option<(u8, u8, u8)> {
    let s = std::str::from_utf8(data).ok()?;
    let triple = |s: &str, f: &dyn Fn(&str) -> Option<u8>| -> Option<(u8, u8, u8)> {
        let mut parts = s.split('/');
        let rgb = (f(parts.next()?)?, f(parts.next()?)?, f(parts.next()?)?);
        parts.next().is_none().then_some(rgb)
    };
    let hex = |s: &str| -> Option<u32> {
        (s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(s, 16).ok()).flatten()
    };
    if let Some(spec) = s.strip_prefix("rgb:") {
        triple(spec, &|c| {
            if !(1..=4).contains(&c.len()) {
                return None;
            }
            let max = (1u32 << (4 * c.len())) - 1;
            Some(((hex(c)? * 255 + max / 2) / max) as u8)
        })
    } else if let Some(spec) = s.strip_prefix("rgbi:") {
        triple(spec, &|c| {
            let v: f32 = c.parse().ok()?;
            (0.0..=1.0).contains(&v).then(|| (v * 255.0).round() as u8)
        })
    } else if let Some(digits) = s.strip_prefix('#') {
        let n = digits.len() / 3;
        // Check ASCII first: the components are cut at byte offsets.
        if !digits.is_ascii() || digits.len() % 3 != 0 || !(1..=4).contains(&n) {
            return None;
        }
        let c = |k: usize| hex(&digits[k * n..(k + 1) * n]).map(|v| ((v << (16 - 4 * n)) >> 8) as u8);
        Some((c(0)?, c(1)?, c(2)?))
    } else {
        None
    }
}

#[cfg(test)]
mod osc_color_tests {
    use super::parse_osc_color;

    #[test]
    fn x11_color_specs() {
        let p = |s: &str| parse_osc_color(s.as_bytes());
        assert_eq!(p("rgb:ff/00/80"), Some((255, 0, 128)));
        // Multi-byte text in place of digits is rejected, not sliced.
        assert_eq!(p("#a\u{e9}"), None);
        assert_eq!(p("#\u{e9}\u{e9}\u{e9}"), None);
        assert_eq!(p("rgb:f/0/8"), Some((255, 0, 136)));
        assert_eq!(p("rgb:fff/000/800"), Some((255, 0, 128)));
        assert_eq!(p("rgb:ffff/0000/8080"), Some((255, 0, 128)));
        assert_eq!(p("#f08"), Some((240, 0, 128)));
        assert_eq!(p("#ff0080"), Some((255, 0, 128)));
        assert_eq!(p("#fff000800"), Some((255, 0, 128)));
        assert_eq!(p("#ffff00008000"), Some((255, 0, 128)));
        assert_eq!(p("rgbi:1/0/0.5"), Some((255, 0, 128)));
        assert_eq!(p("rgb:ff/00"), None);
        assert_eq!(p("rgb:ff/00/00/00"), None);
        assert_eq!(p("rgb:fffff/0/0"), None);
        assert_eq!(p("#ff00"), None);
        assert_eq!(p("rgbi:2/0/0"), None);
        assert_eq!(p("rgb:+f/0/0"), None);
        assert_eq!(p("red"), None);
    }
}

/// Blend two colors with alpha compositing.
///
/// # Arguments
/// * `base` - Background color [r, g, b, a]
/// * `overlay` - Foreground color [r, g, b, a]
/// * `alpha` - Blend factor (0.0 = all base, 1.0 = all overlay)
///
/// # Returns
/// Blended color with base alpha preserved.
pub fn blend_colors(base: [f32; 4], overlay: [f32; 4], alpha: f32) -> [f32; 4] {
    [
        overlay[0] * alpha + base[0] * (1.0 - alpha),
        overlay[1] * alpha + base[1] * (1.0 - alpha),
        overlay[2] * alpha + base[2] * (1.0 - alpha),
        base[3],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hex_color() {
        assert_eq!(parse_hex_color("ff0000"), Some((255, 0, 0)));
        assert_eq!(parse_hex_color("00ff00"), Some((0, 255, 0)));
        assert_eq!(parse_hex_color("0000ff"), Some((0, 0, 255)));
        assert_eq!(parse_hex_color("#ff0000"), Some((255, 0, 0)));
        assert_eq!(parse_hex_color("f00"), Some((255, 0, 0)));
        assert_eq!(parse_hex_color("#f00"), Some((255, 0, 0)));
        assert_eq!(parse_hex_color("invalid"), None);
    }

    #[test]
    fn test_parse_osc_color() {
        assert_eq!(parse_osc_color(b"#ff0000"), Some((255, 0, 0)));
        assert_eq!(parse_osc_color(b"rgb:ff/00/00"), Some((255, 0, 0)));
        assert_eq!(parse_osc_color(b"rgb:ffff/0000/0000"), Some((255, 0, 0)));
    }
}
