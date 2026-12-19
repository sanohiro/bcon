//! HDR (High Dynamic Range) detection and metadata
//!
//! Parses EDID for HDR capabilities and provides HDR metadata structures
//! for DRM HDR_OUTPUT_METADATA property.

#![allow(dead_code)]

use log::{debug, info, trace};

/// HDR capabilities detected from display EDID
#[derive(Debug, Clone, Default)]
pub struct HdrCapabilities {
    /// Display supports HDR10 (SMPTE ST.2084 PQ)
    pub hdr10: bool,
    /// Display supports HLG (Hybrid Log-Gamma)
    pub hlg: bool,
    /// Display supports HDR10+ (dynamic metadata)
    pub hdr10_plus: bool,
    /// Display supports Rec. 2020 wide color gamut
    pub rec2020: bool,
    /// Display supports DCI-P3 color space
    pub dci_p3: bool,
    /// Maximum frame-average light level (nits), if reported
    pub max_fall: Option<u16>,
    /// Maximum luminance (cd/m2), if reported
    pub max_luminance: Option<u16>,
    /// Minimum luminance (0.0001 cd/m2 units), if reported
    pub min_luminance: Option<u32>,
}

impl HdrCapabilities {
    /// Returns true if any HDR format is supported
    pub fn supports_hdr(&self) -> bool {
        self.hdr10 || self.hlg || self.hdr10_plus
    }

    /// Returns true if wide color gamut is supported
    pub fn supports_wide_gamut(&self) -> bool {
        self.rec2020 || self.dci_p3
    }

    /// Log detected capabilities
    pub fn log(&self) {
        if self.supports_hdr() {
            info!(
                "HDR supported: HDR10={}, HLG={}, HDR10+={}, Rec2020={}, DCI-P3={}",
                self.hdr10, self.hlg, self.hdr10_plus, self.rec2020, self.dci_p3
            );
            if let Some(peak) = self.max_luminance {
                info!("  Desired peak luminance: {} nits", peak);
            }
            if let Some(min) = self.min_luminance {
                info!("  Desired minimum luminance: {:.4} nits", min as f64 / 10_000.0);
            }
            if let Some(fall) = self.max_fall {
                info!("  Max frame-average light level: {} nits", fall);
            }
        } else {
            debug!("HDR not supported by display");
        }
    }
}

/// Parse HDR capabilities from EDID data
///
/// EDID structure:
/// - Base EDID: 128 bytes
/// - Extension blocks: 128 bytes each (count at offset 126)
/// - CEA-861 extension (tag 0x02 or 0x03) contains HDR metadata
pub fn parse_edid_hdr(edid: &[u8]) -> HdrCapabilities {
    let mut caps = HdrCapabilities::default();

    // Minimum EDID size check
    if edid.len() < 128 {
        debug!("EDID too short: {} bytes", edid.len());
        return caps;
    }

    // Verify EDID header (bytes 0-7)
    const EDID_HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    if edid[0..8] != EDID_HEADER {
        debug!("Invalid EDID header");
        return caps;
    }

    // Extension block count at offset 126
    let extension_count = edid[126] as usize;
    trace!("EDID extension blocks: {}", extension_count);

    // Parse each extension block
    for ext_idx in 0..extension_count {
        let offset = 128 + ext_idx * 128;
        if offset + 128 > edid.len() {
            break;
        }

        let block = &edid[offset..offset + 128];

        // CTA data block collections start at revision 3. Only commit a
        // collection once every block fits before the detailed timings.
        if block[0] == 0x02 && block[1] >= 3 {
            let mut next = caps.clone();
            if parse_cea_extension(block, &mut next) {
                caps = next;
            }
        }
    }

    caps
}

/// Parse CEA-861 extension block for HDR data
fn parse_cea_extension(block: &[u8], caps: &mut HdrCapabilities) -> bool {
    // Byte 2: DTD begin offset (data blocks end before this)
    let dtd_offset = block[2] as usize;
    if dtd_offset < 4 || dtd_offset > 127 {
        return false;
    }

    // Parse data block collection (starts at byte 4)
    let mut offset = 4;
    while offset < dtd_offset {
        let header = block[offset];
        let tag = (header >> 5) & 0x07;
        let length = (header & 0x1F) as usize;
        offset += 1;

        if offset + length > dtd_offset {
            return false;
        }

        let data = &block[offset..offset + length];

        match tag {
            0x07 => {
                // Extended tag (first byte is extended tag code)
                if !data.is_empty() {
                    parse_extended_data_block(data, caps);
                }
            }
            _ => {
                // Other tags: Video, Audio, Speaker, Vendor-Specific, etc.
                trace!("CEA data block: tag={}, len={}", tag, length);
            }
        }

        offset += length;
    }
    true
}

/// Parse extended data block (tag 0x07)
fn parse_extended_data_block(data: &[u8], caps: &mut HdrCapabilities) {
    if data.is_empty() {
        return;
    }

    let extended_tag = data[0];
    let payload = &data[1..];

    match extended_tag {
        0x06 => {
            // HDR Static Metadata Data Block
            parse_hdr_static_metadata(payload, caps);
        }
        0x05 => {
            // Colorimetry Data Block
            parse_colorimetry(payload, caps);
        }
        _ => {
            trace!(
                "Extended data block: tag={:#04x}, len={}",
                extended_tag,
                payload.len()
            );
        }
    }
}

/// Parse HDR Static Metadata Data Block
fn parse_hdr_static_metadata(data: &[u8], caps: &mut HdrCapabilities) {
    // Both EOTF and static metadata descriptor bytes are mandatory.
    if data.len() < 2 {
        return;
    }

    // Byte 0: Supported EOTF (Electro-Optical Transfer Function)
    let eotf = data[0];
    // Bit 0: Traditional gamma - SDR luminance range
    // Bit 1: Traditional gamma - HDR luminance range
    // Bit 2: SMPTE ST 2084 (PQ) - HDR10
    // Bit 3: Hybrid Log-Gamma (HLG)
    caps.hdr10 |= (eotf & 0x04) != 0;
    caps.hlg |= (eotf & 0x08) != 0;

    debug!(
        "HDR EOTF support: SDR={}, HDR_gamma={}, PQ/HDR10={}, HLG={}",
        (eotf & 0x01) != 0,
        (eotf & 0x02) != 0,
        caps.hdr10,
        caps.hlg
    );

    // The static descriptor flags do not advertise HDR10+ support.

    // CTA-861 desired content luminance. Zero codes are unspecified.
    // The minimum is relative to the peak in this same descriptor.
    let nits = |code: u8| 50.0 * 2.0_f64.powf(f64::from(code) / 32.0);
    if let Some(&peak) = data.get(2).filter(|&&v| v != 0) {
        let max = nits(peak);
        caps.max_luminance = Some(max.round() as u16);
        caps.min_luminance = data.get(4).filter(|&&v| v != 0).map(|&v| {
            (max * (f64::from(v) / 255.0).powi(2) * 100.0).round() as u32
        });
    }
    if let Some(&avg) = data.get(3).filter(|&&v| v != 0) {
        caps.max_fall = Some(nits(avg).round() as u16);
    }
}

/// Parse Colorimetry Data Block
fn parse_colorimetry(data: &[u8], caps: &mut HdrCapabilities) {
    if data.is_empty() {
        return;
    }

    // Byte 0: Colorimetry support flags
    let flags = data[0];
    // Bit 5: BT2020_cYCC
    // Bit 6: BT2020_YCC
    // Bit 7: BT2020_RGB
    caps.rec2020 |= (flags & 0x80) != 0 || (flags & 0x40) != 0 || (flags & 0x20) != 0;

    // Byte 1 (if present): Extended colorimetry
    if data.len() > 1 {
        let ext_flags = data[1];
        // Bit 7: DCI-P3
        caps.dci_p3 |= (ext_flags & 0x80) != 0;
    }

    debug!(
        "Colorimetry: Rec2020={}, DCI-P3={}",
        caps.rec2020, caps.dci_p3
    );
}

/// HDR output metadata for DRM (matches kernel struct hdr_output_metadata)
#[repr(C)]
#[derive(Debug, Clone, Default)]
pub struct HdrOutputMetadata {
    /// Metadata type (0 = HDMI_STATIC_METADATA_TYPE1)
    pub metadata_type: u32,
    /// HDMI metadata type 1
    pub hdmi_type1: HdmiMetadataType1,
}

/// HDMI Static Metadata Type 1 (for HDR10)
#[repr(C)]
#[derive(Debug, Clone, Default)]
pub struct HdmiMetadataType1 {
    /// EOTF (0=SDR, 2=PQ, 3=HLG)
    pub eotf: u8,
    /// Static Metadata Descriptor ID
    pub metadata_type: u8,
    /// Display primaries (x0, y0, x1, y1, x2, y2) in 0.00002 units
    pub display_primaries: [[u16; 2]; 3],
    /// White point (x, y) in 0.00002 units
    pub white_point: [u16; 2],
    /// Max display mastering luminance (cd/m2)
    pub max_display_mastering_luminance: u16,
    /// Min display mastering luminance (0.0001 cd/m2)
    pub min_display_mastering_luminance: u16,
    /// Max content light level (nits)
    pub max_cll: u16,
    /// Max frame-average light level (nits)
    pub max_fall: u16,
}

impl HdrOutputMetadata {
    /// Create HDR10 metadata for typical content
    pub fn hdr10_default() -> Self {
        Self {
            metadata_type: 0, // HDMI_STATIC_METADATA_TYPE1
            hdmi_type1: HdmiMetadataType1 {
                eotf: 2, // SMPTE ST 2084 (PQ)
                metadata_type: 0,
                // Rec. 2020 primaries (in 0.00002 units)
                display_primaries: [
                    [35400, 14600], // Red
                    [8500, 39850],  // Green
                    [6550, 2300],   // Blue
                ],
                white_point: [15635, 16450], // D65
                max_display_mastering_luminance: 1000,
                min_display_mastering_luminance: 1,
                max_cll: 1000,
                max_fall: 400,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_extensions(blocks: &[(u8, u8, &[u8])]) -> HdrCapabilities {
        let mut edid = vec![0; 128];
        edid[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        edid[126] = blocks.len() as u8;
        for &(tag, revision, data) in blocks {
            let mut block = [0; 128];
            block[..3].copy_from_slice(&[tag, revision, 4 + data.len() as u8]);
            block[4..4 + data.len()].copy_from_slice(data);
            edid.extend(block);
        }
        for block in edid.chunks_exact_mut(128) {
            block[127] = block[..127].iter().fold(0u8, |sum, &v| sum.wrapping_sub(v));
        }
        parse_edid_hdr(&edid)
    }

    #[test]
    fn hdr_requires_a_complete_cta_collection() {
        let pq = &[0xe3, 6, 4, 1];
        for block in [
            (3, 3, &pq[..]), (2, 2, pq), (2, 3, &[0xe2, 6, 4]),
            (2, 3, &[0xe3, 6, 4, 1, 0xe2, 5]),
        ] {
            assert!(!with_extensions(&[block]).supports_hdr());
            let valid = (2, 3, &[0xe3, 6, 8, 1][..]);
            let caps = with_extensions(&[block, valid]);
            assert!(caps.hlg && !caps.hdr10);
        }
    }

    #[test]
    fn hdr_decodes_luminance_and_preserves_formats_across_extensions() {
        let pq = (2, 3, &[0xe6, 6, 4, 1, 128, 96, 51][..]);
        let caps = with_extensions(&[pq, (2, 3, &[0xe3, 6, 8, 1])]);
        assert!(caps.hdr10 && caps.hlg);
        assert_eq!(caps.max_luminance, Some(800));
        assert_eq!(caps.max_fall, Some(400));
        assert_eq!(caps.min_luminance, Some(3200));
        for (max, min) in [(0, 51), (128, 0)] {
            let caps = with_extensions(&[(2, 3, &[0xe6, 6, 4, 1, max, 96, min])]);
            assert_eq!(caps.min_luminance, None);
        }
    }

    #[test]
    fn reserved_static_bits_do_not_imply_dynamic_hdr() {
        let mut caps = HdrCapabilities::default();
        parse_hdr_static_metadata(&[4, 6], &mut caps);
        assert!(caps.hdr10 && !caps.hdr10_plus);
    }

    #[test]
    fn test_empty_edid() {
        let caps = parse_edid_hdr(&[]);
        assert!(!caps.supports_hdr());
    }

    #[test]
    fn test_short_edid() {
        let caps = parse_edid_hdr(&[0u8; 64]);
        assert!(!caps.supports_hdr());
    }

    #[test]
    fn test_basic_edid_no_extensions() {
        // Valid EDID header, no extensions
        let mut edid = vec![0u8; 128];
        edid[0..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        edid[126] = 0; // No extensions

        let caps = parse_edid_hdr(&edid);
        assert!(!caps.supports_hdr());
    }
}
