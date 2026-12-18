//! Decode unpadded RGB directly into recycled RGBA storage.

// High nibbles select classes for +/, 0-9, A-O/a-o and P-Z/p-z.
// Each low nibble lists the classes that accept it as a bit mask.
const HIGH: [i8; 16] = [0, 0, 1, 2, 4, 8, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0];
const LOW: [i8; 16] = [10, 14, 14, 14, 14, 14, 14, 14, 14, 14, 12, 5, 4, 4, 4, 5];
const OFFSET: [i8; 16] = [0, 16, 19, 4, -65, -65, -71, -71, 0, 0, 0, 0, 0, 0, 0, 0];

#[cfg(target_arch = "x86_64")]
pub(super) const BLOCK: usize = 32;
#[cfg(target_arch = "aarch64")]
pub(super) const BLOCK: usize = 64;

pub(super) fn available() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(target_arch = "aarch64")]
    {
        crate::neon::available()
    }
}

#[cfg(target_arch = "x86_64")]
/// The caller must check AVX2 support. Only commit the destination if
/// the whole chunk passed validation. Padding needs the ordinary decoder.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn decode_rgb(dst: &mut [u8], src: &[u8]) -> bool {
    use std::arch::x86_64::*;
    // One Base64 quartet represents one opaque RGB pixel. Check the
    // alphabet before accepting the output, including the last quartet.
    debug_assert_eq!(dst.len(), src.len());
    debug_assert_eq!(src.len() % BLOCK, 0);
    let table = |bytes: [i8; 16]| {
        // SAFETY: the array holds exactly one unaligned 128-bit load.
        _mm256_broadcastsi128_si256(unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) })
    };
    let high = table(HIGH);
    let low = table(LOW);
    let offset = table(OFFSET);
    let order = table([2, 1, 0, -1, 6, 5, 4, -1, 10, 9, 8, -1, 14, 13, 12, -1]);
    let mut invalid = _mm256_setzero_si256();
    let mask = _mm256_set1_epi8(15);
    for (input, output) in src.chunks_exact(BLOCK).zip(dst.chunks_exact_mut(BLOCK)) {
        // SAFETY: chunks_exact bounds both unaligned 32-byte accesses.
        let x = unsafe { _mm256_loadu_si256(input.as_ptr().cast()) };
        let hi = _mm256_and_si256(_mm256_srli_epi16(x, 4), mask);
        let lo = _mm256_and_si256(x, mask);
        let allowed = _mm256_and_si256(_mm256_shuffle_epi8(high, hi), _mm256_shuffle_epi8(low, lo));
        invalid = _mm256_or_si256(invalid, _mm256_cmpeq_epi8(allowed, _mm256_setzero_si256()));
        // Each class has a constant ASCII-to-sextet offset. Give slash
        // a separate table slot by subtracting one from its index.
        let slash = _mm256_cmpeq_epi8(x, _mm256_set1_epi8(47));
        let index = _mm256_add_epi8(hi, slash);
        let value = _mm256_add_epi8(x, _mm256_shuffle_epi8(offset, index));
        // Combine sextets in pairs, then quartets. Reverse the three
        // bytes of each little-endian result and insert opaque alpha.
        let pairs = _mm256_maddubs_epi16(value, _mm256_set1_epi16(0x0140));
        let rgb = _mm256_madd_epi16(pairs, _mm256_set1_epi32(0x0001_1000));
        let rgba = _mm256_or_si256(
            _mm256_shuffle_epi8(rgb, order),
            _mm256_set1_epi32(0xff00_0000u32 as i32),
        );
        unsafe { _mm256_storeu_si256(output.as_mut_ptr().cast(), rgba) };
    }
    _mm256_movemask_epi8(invalid) == 0
}

#[cfg(target_arch = "aarch64")]
/// The caller must check NEON support and discard rejected chunks.
#[target_feature(enable = "neon")]
pub(super) unsafe fn decode_rgb(dst: &mut [u8], src: &[u8]) -> bool {
    use std::arch::aarch64::*;
    debug_assert_eq!(dst.len(), src.len());
    debug_assert_eq!(src.len() % BLOCK, 0);
    // SAFETY: all three lookup tables contain exactly 16 bytes.
    let (high, low, offset) = unsafe {
        (
            vld1q_u8(HIGH.as_ptr().cast()),
            vld1q_u8(LOW.as_ptr().cast()),
            vld1q_u8(OFFSET.as_ptr().cast()),
        )
    };
    let mut invalid = vdupq_n_u8(0);
    let mut sextets = |x| {
        let hi = vshrq_n_u8::<4>(x);
        let lo = vandq_u8(x, vdupq_n_u8(15));
        let allowed = vandq_u8(vqtbl1q_u8(high, hi), vqtbl1q_u8(low, lo));
        invalid = vorrq_u8(invalid, vceqzq_u8(allowed));
        let index = vaddq_u8(hi, vceqq_u8(x, vdupq_n_u8(b'/')));
        vaddq_u8(x, vqtbl1q_u8(offset, index))
    };
    for (input, output) in src.chunks_exact(BLOCK).zip(dst.chunks_exact_mut(BLOCK)) {
        // SAFETY: deinterleave exactly 16 quartets, one lane per pixel.
        let uint8x16x4_t(a, b, c, d) = unsafe { vld4q_u8(input.as_ptr()) };
        let (a, b, c, d) = (sextets(a), sextets(b), sextets(c), sextets(d));
        let r = vorrq_u8(vshlq_n_u8::<2>(a), vshrq_n_u8::<4>(b));
        let g = vorrq_u8(vshlq_n_u8::<4>(b), vshrq_n_u8::<2>(c));
        let b = vorrq_u8(vshlq_n_u8::<6>(c), d);
        // SAFETY: 16 interleaved RGBA pixels fill the 64-byte output.
        unsafe { vst4q_u8(output.as_mut_ptr(), uint8x16x4_t(r, g, b, vdupq_n_u8(255))) };
    }
    vmaxvq_u8(invalid) == 0
}

#[test]
fn every_byte_in_every_lane_obeys_the_standard_alphabet() {
    if !available() {
        return;
    }
    for lane in 0..64 {
        for byte in 0..=255u8 {
            let mut data = [b'A'; 128];
            data[64 + lane] = byte;
            let mut pixels = [0; 128];
            // SAFETY: The feature is available and both buffers cover full blocks.
            let ok = unsafe { decode_rgb(&mut pixels, &data) };
            assert_eq!(
                ok,
                byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/')
            );
            if ok {
                let raw = base64_simd::STANDARD.decode_to_vec(&data).unwrap();
                for (pixel, rgb) in pixels.chunks_exact(4).zip(raw.chunks_exact(3)) {
                    assert_eq!(pixel, [rgb[0], rgb[1], rgb[2], 255]);
                }
            }
        }
    }
}
