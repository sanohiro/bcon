//! AArch64 bulk operations. Callers check NEON support and finish any
//! incomplete block with the same scalar path used on other architectures.
use std::arch::aarch64::*;

#[inline]
pub fn available() -> bool {
    std::arch::is_aarch64_feature_detected!("neon")
}

/// Return the number of complete pixels expanded.
#[target_feature(enable = "neon")]
pub unsafe fn expand_rgb(dst: &mut [u8], src: &[u8]) -> usize {
    let mut pixels = 0;
    let alpha = vdupq_n_u8(255);
    for (out, input) in dst.chunks_exact_mut(64).zip(src.chunks_exact(48)) {
        // SAFETY: 16 interleaved RGB triples and 16 RGBA quads fit exactly.
        unsafe {
            let rgb = vld3q_u8(input.as_ptr());
            vst4q_u8(out.as_mut_ptr(), uint8x16x4_t(rgb.0, rgb.1, rgb.2, alpha));
        }
        pixels += 16;
    }
    pixels
}

/// Return the bytes written, or None if the image needs alpha blending.
#[target_feature(enable = "neon")]
pub unsafe fn shuffle_row(dst: &mut [u8], src: &[u8]) -> Option<usize> {
    let mut opaque = vdupq_n_u8(255);
    let mut written = 0;
    for (out, input) in dst.chunks_exact_mut(64).zip(src.chunks_exact(64)) {
        // SAFETY: both chunks hold exactly 16 pixels, with no alignment requirement.
        unsafe {
            let rgba = vld4q_u8(input.as_ptr());
            opaque = vandq_u8(opaque, rgba.3);
            vst4q_u8(
                out.as_mut_ptr(),
                uint8x16x4_t(rgba.2, rgba.1, rgba.0, rgba.3),
            );
        }
        written += 64;
    }
    (vminvq_u8(opaque) == 255).then_some(written)
}

/// Stop before the first vector with a control, DEL or non-ASCII byte.
#[target_feature(enable = "neon")]
pub unsafe fn printable_blocks(bytes: &[u8]) -> usize {
    let mut n = 0;
    for block in bytes.chunks_exact(16) {
        // SAFETY: the chunk contains all 16 bytes read by the load.
        let data = unsafe { vld1q_u8(block.as_ptr()) };
        // Unsigned subtraction wraps bytes below space above the allowed range.
        if vmaxvq_u8(vsubq_u8(data, vdupq_n_u8(b' '))) > b'~' - b' ' {
            break;
        }
        n += 16;
    }
    n
}

/// Decode only complete groups of ordinary wide UTF-8 triples. A mixed
/// group stays untouched for the grid's scalar classifier.
#[target_feature(enable = "neon")]
pub unsafe fn decode_wide(
    bytes: &[u8],
    dst: &mut [u8],
    ordinary: impl Fn(u16) -> bool,
) -> (usize, u16) {
    let (mut n, mut last) = (0, 0);
    for (input, out) in bytes.chunks_exact(24).zip(dst.chunks_exact_mut(16)) {
        // SAFETY: eight triples fit the 24-byte input chunk.
        let uint8x8x3_t(a, b, c) = unsafe { vld3_u8(input.as_ptr()) };
        let tails = vorr_u8(vsub_u8(b, vdup_n_u8(0x80)), vsub_u8(c, vdup_n_u8(0x80)));
        if vmaxv_u8(vsub_u8(a, vdup_n_u8(0xe3))) > 6 || vmaxv_u8(tails) > 63 {
            break;
        }
        let lead = vshlq_n_u16::<12>(vmovl_u8(a));
        let mid = vshll_n_u8::<6>(vand_u8(b, vdup_n_u8(63)));
        let low = vmovl_u8(vand_u8(c, vdup_n_u8(63)));
        let cps = vorrq_u16(lead, vorrq_u16(mid, low));
        let mut values = [0u16; 8];
        // SAFETY: values has eight lanes. Validate before touching the grid.
        unsafe {
            vst1q_u16(values.as_mut_ptr(), cps);
        }
        if !values.iter().copied().all(&ordinary) {
            break;
        }
        for (slot, cp) in out.chunks_exact_mut(2).zip(values) {
            slot.copy_from_slice(&cp.to_le_bytes());
        }
        last = values[7];
        n += 8;
    }
    (n, last)
}

#[test]
fn wide_blocks_leave_unaccepted_groups_untouched() {
    if !available() {
        return;
    }
    let text = "日本語の表示と入力を確認します。";
    let expected: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for capacity in 0..=expected.len() {
        let mut dst = [0xa5; 34];
        // SAFETY: NEON was detected above. Both slices may be unaligned.
        let (n, last) =
            unsafe { decode_wide(text.as_bytes(), &mut dst[1..1 + capacity], |_| true) };
        assert_eq!(n, capacity / 16 * 8);
        assert_eq!(last, text.encode_utf16().take(n).last().unwrap_or(0));
        assert_eq!(&dst[1..1 + n * 2], &expected[..n * 2]);
        assert_eq!(dst[0], 0xa5);
        assert!(dst[1 + n * 2..].iter().all(|&b| b == 0xa5));
    }
    for lane in 0..16 {
        let mut bytes = text.as_bytes().to_vec();
        // A well-formed combining mark still belongs to scalar rendering.
        bytes[lane * 3..lane * 3 + 3].copy_from_slice("\u{3099}".as_bytes());
        let mut dst = [0xa5; 32];
        // SAFETY: NEON was detected above.
        let (n, _) = unsafe { decode_wide(&bytes, &mut dst, |cp| cp != 0x3099) };
        assert_eq!(n, lane / 8 * 8);
        assert_eq!(&dst[..n * 2], &expected[..n * 2]);
        assert!(dst[n * 2..].iter().all(|&b| b == 0xa5));
    }
}
