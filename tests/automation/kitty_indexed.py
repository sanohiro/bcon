"""Measure indexed Kitty image recoloring on palette changes in bcon."""
from terminal_probe import run_probe

PROBE = r"""
#[test]
fn kitty_indexed_refresh_cost() {
    use std::time::Instant;
    for alpha in [false, true] {
        let mut t = Terminal::new(100, 37).unwrap();
        let mut pixels = IndexedPixels::new(
            if alpha { [1, 127].repeat(1920 * 1080) } else { vec![1; 1920 * 1080] }, alpha);
        let palette = t.indexed_palette();
        let mut image = TerminalImage::new(1, 1920, 1080, pixels.colorize(&palette));
        image.indexed = Some(pixels);
        eprintln!("alpha={alpha} reserved={}", image_byte_size(&image));
        t.images.insert(image);
        let mut expected = palette[1];
        for index in [2, 1] {
            let mut times = Vec::new();
            let mut dirty = 0;
            for n in 1..=21 {
                t.grid.set_palette_color(index, n, 42, 63);
                t.dirty_image_ids.clear();
                let start = Instant::now();
                t.refresh_indexed_images();
                times.push(start.elapsed());
                dirty += usize::from(t.dirty_image_ids.contains(&1));
                if index == 1 { expected = [n, 42, 63]; }
                let [r, g, b] = expected;
                let want = [r, g, b, if alpha { 127 } else { 255 }];
                assert!(t.images.get(1).unwrap().data.chunks_exact(4).all(|px| px == want));
            }
            times.sort();
            assert_eq!(dirty, if index == 1 { 21 } else { 0 });
            eprintln!("alpha={alpha} index={index} median={:?} dirty={dirty}/21", times[10]);
        }
    }
}
"""

if __name__ == "__main__":
    run_probe("kitty_indexed_refresh_cost", {"mod.rs": PROBE})
