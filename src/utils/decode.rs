//! Decode compressed images whose size is known in advance.
//!
//! The pixels go straight into the final buffer. Formats with fewer than
//! four channels are written at its end and expanded in place.

use zune_core::{bit_depth::BitDepth, bytestream::ZCursor, options::DecoderOptions};

/// Decode an intact PNG with 8 bits per channel to RGBA. Returns None for
/// anything else, so the caller can use a more general decoder.
pub fn png(data: &[u8], max_bytes: usize) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(image) = IndexedPng::decode(data, max_bytes / 4) { return Some(image.into_rgba()); }
    // Interlaced images have no row that is always decoded last.
    if !is_intact(data) || data.get(12..16)? != b"IHDR" || *data.get(28)? != 0 { return None; }
    let options = DecoderOptions::default().png_set_confirm_crc(false)
        .set_max_width(max_bytes / 4).set_max_height(max_bytes / 4)
        // Do not decompress color profiles and texts. Pixels are unaffected.
        .inflate_set_limit(0);
    let mut decoder = zune_png::PngDecoder::new_with_options(ZCursor::new(data), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    let channels = decoder.colorspace()?.num_components();
    let len = width.checked_mul(height)?.checked_mul(4).filter(|len| (1..=max_bytes).contains(len))?;
    let encoded = len / 4 * channels;
    if decoder.depth() != Some(BitDepth::Eight) || channels > 4 || decoder.output_buffer_size() != Some(encoded) {
        return None;
    }
    let mut pixels = vec![0; len];
    // The decoder reports success even if rows are missing. Mark the last
    // one, and leave an image that keeps the mark to the general decoder.
    let mark = |i: usize| (i as u8).wrapping_mul(167).wrapping_add(91);
    let last = len - width * channels;
    pixels[last..].iter_mut().enumerate().for_each(|(i, value)| *value = mark(i));
    decoder.decode_into(&mut pixels[len - encoded..]).ok()?;
    if pixels[last..].iter().enumerate().all(|(i, &value)| value == mark(i)) { return None; }
    expand(&mut pixels, channels);
    Some((width as u32, height as u32, pixels))
}

/// A PNG with up to 256 colors, as emoji fonts and image optimizers use.
pub struct IndexedPng {
    width: u32,
    height: u32,
    /// Each row follows one unused byte.
    rows: Vec<u8>,
    pub palette: [[u8; 4]; 256],
}

impl IndexedPng {
    /// Decode an intact PNG with 8-bit palette indices.
    pub fn decode(data: &[u8], max_pixels: usize) -> Option<Self> {
        let header = data.get(16..29).filter(|header| data[12..16] == *b"IHDR" && header[8..] == [8, 3, 0, 0, 0])?;
        if !is_intact(data) { return None; }
        let side = |i: usize| u32::from_be_bytes(header[i..i + 4].try_into().unwrap());
        let (width, height) = (side(0), side(4));
        let stride = width as usize + 1;
        (width as usize).checked_mul(height as usize).filter(|pixels| (1..=max_pixels).contains(pixels))?;

        let mut palette = [[0, 0, 0, 255]; 256];
        let mut stream = std::borrow::Cow::<[u8]>::default();
        let mut colors = false;
        for (kind, body) in chunks(data) {
            match kind {
                b"PLTE" => {
                    if colors || body.len() % 3 != 0 || !(3..=768).contains(&body.len()) { return None; }
                    colors = true;
                    for (color, rgb) in palette.iter_mut().zip(body.chunks_exact(3)) { color[..3].copy_from_slice(rgb); }
                }
                b"tRNS" => for (color, &alpha) in palette.iter_mut().zip(body) { color[3] = alpha; },
                b"IDAT" if stream.is_empty() => stream = body.into(),
                b"IDAT" => stream.to_mut().extend_from_slice(body),
                _ => {}
            }
        }
        if !colors { return None; }
        let mut rows = vec![0; stride * height as usize];
        if zlib(&stream, &mut rows)? != rows.len() { return None; }
        for y in 0..height as usize {
            let (done, rest) = rows.split_at_mut(y * stride);
            let (filter, row) = rest[..stride].split_first_mut()?;
            unfilter(*filter, row, done.len().checked_sub(stride - 1).map(|start| &done[start..]))?;
        }
        Some(Self { width, height, rows, palette })
    }

    pub fn into_rgba(self) -> (u32, u32, Vec<u8>) {
        let width = self.width as usize;
        let mut pixels = vec![0; width * self.height as usize * 4];
        for (out, row) in pixels.chunks_exact_mut(width * 4).zip(self.rows.chunks_exact(width + 1)) {
            for (out, &i) in out.chunks_exact_mut(4).zip(&row[1..]) { out.copy_from_slice(&self.palette[usize::from(i)]); }
        }
        (self.width, self.height, pixels)
    }
}

/// Undo the filter of a PNG row with one byte per pixel.
fn unfilter(filter: u8, row: &mut [u8], above: Option<&[u8]>) -> Option<()> {
    let mut left = 0u8;
    match (filter, above) {
        (0, _) | (2, None) => {}
        (1, _) | (4, None) => for value in row { left = left.wrapping_add(*value); *value = left; },
        (2, Some(above)) => for (value, up) in row.iter_mut().zip(above) { *value = value.wrapping_add(*up); },
        (3, _) => for (x, value) in row.iter_mut().enumerate() {
            let up = above.map_or(0, |above| above[x]);
            left = value.wrapping_add(((u16::from(left) + u16::from(up)) / 2) as u8);
            *value = left;
        },
        (4, Some(above)) => {
            let mut corner = 0i16;
            for (value, &up) in row.iter_mut().zip(above) {
                let (a, b) = (i16::from(left), i16::from(up));
                let (pa, pb, pc) = ((b - corner).abs(), (a - corner).abs(), (a + b - 2 * corner).abs());
                let nearest = if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { corner };
                left = value.wrapping_add(nearest as u8);
                *value = left;
                corner = b;
            }
        }
        _ => return None,
    }
    Some(())
}

/// The chunks of an intact PNG.
fn chunks(data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut rest = data.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (length, chunk) = rest.split_first_chunk()?;
        let (kind, chunk) = chunk.split_first_chunk()?;
        let (body, end) = chunk.split_at_checked(u32::from_be_bytes(*length) as usize)?;
        rest = if kind == b"IEND" { &[] } else { end.get(4..)? };
        Some((kind, body))
    })
}

/// Check all chunks of a still PNG.
fn is_intact(data: &[u8]) -> bool {
    let mut rest = data.get(8..).unwrap_or_default();
    while let Some((length, chunk)) = rest.split_first_chunk() {
        let length = u32::from_be_bytes(*length) as usize;
        let Some((chunk, end)) = chunk.split_at_checked(length.saturating_add(4)) else { return false };
        let Some((crc, next)) = end.split_first_chunk() else { return false };
        let mut sum = flate2::Crc::new();
        sum.update(chunk);
        if sum.sum() != u32::from_be_bytes(*crc) || chunk.starts_with(b"acTL") { return false; }
        if chunk.starts_with(b"IEND") { return true; }
        rest = next;
    }
    false
}

/// Expand pixels stored at the end of an RGBA buffer.
pub fn expand(pixels: &mut [u8], channels: usize) {
    const PIXELS: usize = 1024;
    if channels == 4 { return; }
    let count = pixels.len() / 4;
    let start = count * (4 - channels);
    let mut copy = [0; PIXELS * 3];
    for first in (0..count).step_by(PIXELS) {
        let n = PIXELS.min(count - first);
        // Output catches up with the packed input near the end. Only
        // overlapping blocks need a scratch copy.
        let read = start + first * channels;
        let write = first * 4..(first + n) * 4;
        let (dst, src) = if write.end <= read {
            let (out, input) = pixels.split_at_mut(read);
            (&mut out[write], &input[..n * channels])
        } else {
            copy[..n * channels].copy_from_slice(&pixels[read..][..n * channels]);
            (&mut pixels[write], &copy[..n * channels])
        };
        match channels {
            1 => for (dst, &y) in dst.chunks_exact_mut(4).zip(src) { dst.copy_from_slice(&[y, y, y, 255]); },
            2 => for (dst, ya) in dst.chunks_exact_mut(4).zip(src.chunks_exact(2)) {
                dst.copy_from_slice(&[ya[0], ya[0], ya[0], ya[1]]);
            },
            _ => crate::terminal::kitty::expand_rgb(dst, src),
        }
    }
}

/// Decompress zlib data that must not exceed `out`. Returns the length.
pub fn zlib(data: &[u8], out: &mut [u8]) -> Option<usize> {
    libdeflater::Decompressor::new().zlib_decompress(data, out).ok()
}

/// Decompress Zstandard frames that must fill `out` exactly.
pub fn zstd(data: &[u8], out: &mut [u8]) -> Result<(), String> {
    match zstd::bulk::decompress_to_buffer(data, out) {
        Ok(n) if n == out.len() => Ok(()),
        Ok(_) => Err("decompressed size does not match pixel layout".into()),
        Err(e) => Err(format!("zstd decompress error: {e}")),
    }
}

/// Reverse kitty's planar filter: one plane per channel, each row stored as
/// the difference from the row above, red and blue as differences from green.
pub fn planar(planes: &mut [u8], width: usize, channels: usize) -> Vec<u8> {
    fn add_above(plane: &mut [u8], row: usize, width: usize) -> &[u8] {
        let (above, rest) = plane.split_at_mut(row * width);
        let line = &mut rest[..width];
        if row > 0 {
            for (value, above) in line.iter_mut().zip(&above[(row - 1) * width..]) { *value = value.wrapping_add(*above); }
        }
        line
    }
    let size = planes.len() / channels;
    let mut pixels = vec![0; size * 4];
    let (red, rest) = planes.split_at_mut(size);
    let (green, rest) = rest.split_at_mut(size);
    let (blue, alpha) = rest.split_at_mut(size);
    // Finish each row while it is in the cache.
    for (row, out) in pixels.chunks_exact_mut(width * 4).enumerate() {
        let colors = add_above(red, row, width).iter().zip(add_above(green, row, width)).zip(add_above(blue, row, width))
            .map(|((r, g), b)| [r.wrapping_add(*g), *g, b.wrapping_add(*g)]);
        let out = out.chunks_exact_mut(4).zip(colors);
        if channels == 4 {
            for ((out, [r, g, b]), a) in out.zip(add_above(alpha, row, width)) { out.copy_from_slice(&[r, g, b, *a]); }
        } else {
            for (out, [r, g, b]) in out { out.copy_from_slice(&[r, g, b, 255]); }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::kitty::decode_other_image;

    fn encode(color: png::ColorType, width: u32, height: u32, pixels: &[u8], trns: Option<&'static [u8]>) -> Vec<u8> {
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, width, height);
        encoder.set_color(color);
        encoder.set_adaptive_filter(png::AdaptiveFilterType::Adaptive);
        if color == png::ColorType::Indexed { encoder.set_palette((0..600).map(|i| (i * 11) as u8).collect::<Vec<_>>()); }
        if let Some(trns) = trns { encoder.set_trns(trns); }
        encoder.write_header().unwrap().write_image_data(pixels).unwrap();
        data
    }

    #[test]
    fn expansion_matches_pixels_across_overlap_boundaries() {
        for channels in 1..=4 {
            for n in [0, 1, 1023, 1024, 1025, 2047, 2048, 2049, 4095, 4096, 4097, 8193] {
                let mut pixels = vec![0; n * 4];
                let mut expected = Vec::with_capacity(n * 4);
                for (i, p) in pixels[n * (4 - channels)..].chunks_exact_mut(channels).enumerate() {
                    for (k, byte) in p.iter_mut().enumerate() { *byte = (i * 17 + k * 31 + i / 257) as u8; }
                    expected.extend_from_slice(&match p {
                        [y] => [*y, *y, *y, 255],
                        [y, a] => [*y, *y, *y, *a],
                        [r, g, b] => [*r, *g, *b, 255],
                        [r, g, b, a] => [*r, *g, *b, *a],
                        _ => unreachable!(),
                    });
                }
                expand(&mut pixels, channels);
                assert!(pixels == expected, "{channels} channels, {n} pixels");
            }
        }
    }

    #[test]
    fn png_matches_the_general_decoder() {
        use png::ColorType::*;
        for (color, channels) in [(Grayscale, 1), (Indexed, 1), (GrayscaleAlpha, 2), (Rgb, 3), (Rgba, 4)] {
            for (width, height) in [(1, 1), (3, 2), (17, 9), (1100, 3), (64, 64)] {
                // Smooth areas and noise, so that all row filters appear.
                let pixels: Vec<u8> = (0..width * height * channels).map(|i| {
                    let (x, y) = (i % (width * channels), i / (width * channels));
                    if y % 5 == 4 { (i % 997 * (i % 997) * 31 >> 3) as u8 } else { (x / 3 + y * 2) as u8 }
                }).collect();
                let trns: [Option<&'static [u8]>; 2] = match color {
                    Indexed => [None, Some(&[0, 128, 255, 7])],
                    Grayscale => [None, Some(&[0, 2])],
                    Rgb => [None, Some(&[0, 1, 0, 1, 0, 1])],
                    _ => [None, None],
                };
                for trns in trns {
                    let data = encode(color, width as u32, height as u32, &pixels, trns);
                    let image = png(&data, 1 << 24).unwrap_or_else(|| panic!("{color:?} {trns:?}"));
                    assert!(image == decode_other_image(data).unwrap(), "{color:?} {width}x{height} {trns:?}");
                }
            }
        }
    }

    #[test]
    fn png_leaves_other_input_to_the_general_decoder() {
        let data = encode(png::ColorType::Rgb, 64, 64, &[9; 64 * 64 * 3], None);
        assert!(png(&data, 64 * 64 * 4 - 1).is_none());
        assert!(png(&data, 64 * 64 * 4).is_some());
        // A signature directly followed by the final chunk.
        assert!(png(&[&data[..8], &data[data.len() - 12..]].concat(), 1 << 20).is_none());
        for len in 0..data.len() { assert!(png(&data[..len], 1 << 20).is_none(), "{len}"); }
        for i in 8..data.len() {
            let mut damaged = data.clone();
            damaged[i] ^= 4;
            assert!(png(&damaged, 1 << 20).is_none(), "{i}");
        }

        // The still image of an animation is not always its first frame.
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, 2, 2);
        encoder.set_animated(1, 0).unwrap();
        encoder.write_header().unwrap().write_image_data(&[7; 4]).unwrap();
        assert!(png(&data, 1 << 20).is_none());
    }

    #[test]
    fn png_with_missing_rows_is_not_accepted() {
        use std::io::Write;
        for (color, channels) in [(3, 1), (0, 1), (2, 3), (6, 4)] {
            for rows in 0..=8 {
                let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
                for y in 0..rows { z.write_all(&[0]).unwrap(); z.write_all(&vec![y * 9; 8 * channels]).unwrap(); }
                let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
                let mut chunk = |kind: &[u8], body: &[u8]| {
                    data.extend((body.len() as u32).to_be_bytes());
                    let start = data.len();
                    data.extend(kind);
                    data.extend(body);
                    let mut crc = flate2::Crc::new();
                    crc.update(&data[start..]);
                    data.extend(crc.sum().to_be_bytes());
                };
                chunk(b"IHDR", &[0, 0, 0, 8, 0, 0, 0, 8, 8, color, 0, 0, 0]);
                chunk(b"PLTE", &[1, 2, 3, 4, 5, 6]);
                chunk(b"IDAT", &z.finish().unwrap());
                chunk(b"IEND", b"");
                let image = png(&data, 1 << 20);
                assert_eq!(image.is_some(), rows == 8, "color {color}, {rows} rows");
                if image.is_some() { assert!(image == decode_other_image(data).ok(), "color {color}"); }
            }
        }
    }

    #[test]
    #[ignore = "requires BCON_PNG_SUITE pointing to a directory of PNG files"]
    fn png_files_match_the_general_decoder() {
        let (mut fast, mut general) = (0, 0);
        for entry in std::fs::read_dir(std::env::var_os("BCON_PNG_SUITE").unwrap()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "png") { continue; }
            let data = std::fs::read(&path).unwrap();
            let Some(image) = png(&data, 1 << 28) else { general += 1; continue };
            assert!(image == decode_other_image(data).unwrap(), "{}", path.display());
            fast += 1;
        }
        eprintln!("{fast} files match, {general} left to the general decoder");
    }

    #[test]
    #[ignore = "requires BCON_PNG_SUITE pointing to a directory of PNG files"]
    fn bench_image_decode() {
        use std::{io::Write, time::{Duration, Instant}};
        fn time(name: &str, mut old: impl FnMut(), mut new: impl FnMut()) {
            let mut times = [Vec::new(), Vec::new()];
            let end = Instant::now() + Duration::from_millis(600);
            while Instant::now() < end || times[1].len() < 5 {
                let start = Instant::now(); old(); times[0].push(start.elapsed());
                let start = Instant::now(); new(); times[1].push(start.elapsed());
            }
            let [old, new] = times.map(|mut t| { t.sort_unstable(); t[t.len() / 2].as_secs_f64() * 1e3 });
            eprintln!("{name}: {old:.2} -> {new:.2} ms");
        }
        for entry in std::fs::read_dir(std::env::var_os("BCON_PNG_SUITE").unwrap()).unwrap() {
            let path = entry.unwrap().path();
            let data = std::fs::read(&path).unwrap();
            if data.len() < 100_000 { continue; }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            time(&name, || { decode_other_image(data.clone()).unwrap(); }, || { png(&data, 1 << 28).unwrap(); });
            let (_, _, rgba) = png(&data, 1 << 28).unwrap();
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
            z.write_all(&rgba).unwrap();
            let z = z.finish().unwrap();
            let s = zstd::bulk::compress(&rgba, 3).unwrap();
            let len = rgba.len();
            let inflate = || {
                use std::io::Read;
                let mut out = Vec::new();
                flate2::read::ZlibDecoder::new(&z[..]).read_to_end(&mut out).unwrap();
            };
            time(&format!("{name} zlib"), inflate, || { zlib(&z, &mut vec![0; len]).unwrap(); });
            time(&format!("{name} zlib and zstd"), || { zlib(&z, &mut vec![0; len]).unwrap(); }, || zstd(&s, &mut vec![0; len]).unwrap());
        }
    }
}
