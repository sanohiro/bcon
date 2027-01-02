//! Glyphs by character or glyph ID.

use super::lcd_atlas::GlyphInfo;

/// Finds a glyph with plain indexing, as every drawn cell asks for one.
#[derive(Default)]
pub struct GlyphTable {
    /// Positions in `glyphs` plus one, for 256 keys each
    pages: Vec<Option<Box<[u32; 256]>>>,
    glyphs: Vec<GlyphInfo>,
}

impl GlyphTable {
    #[inline]
    pub fn get(&self, key: impl Into<u32>) -> Option<&GlyphInfo> {
        let key = key.into();
        let position = self.pages.get(key as usize >> 8)?.as_ref()?[key as usize & 255];
        self.glyphs.get((position as usize).wrapping_sub(1))
    }

    pub fn insert(&mut self, key: impl Into<u32>, glyph: GlyphInfo) {
        let key = key.into();
        let page = key as usize >> 8;
        if page >= self.pages.len() { self.pages.resize_with(page + 1, || None); }
        let position = &mut self.pages[page].get_or_insert_with(|| Box::new([0; 256]))[key as usize & 255];
        if let Some(known) = (*position as usize).checked_sub(1) {
            self.glyphs[known] = glyph;
        } else {
            self.glyphs.push(glyph);
            *position = self.glyphs.len() as u32;
        }
    }

    pub fn contains(&self, key: impl Into<u32>) -> bool { self.get(key).is_some() }

    pub fn len(&self) -> usize { self.glyphs.len() }

    pub fn clear(&mut self) { *self = Self::default(); }

    #[cfg(test)]
    pub fn keys(&self) -> impl Iterator<Item = u32> + '_ {
        self.pages.iter().enumerate().filter_map(|(page, keys)| Some((page, keys.as_ref()?)))
            .flat_map(|(page, keys)| (0..256).filter(|&i| keys[i] != 0).map(move |i| (page << 8 | i) as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_what_was_inserted() {
        let glyph = |width| GlyphInfo { width, ..Default::default() };
        let mut table = GlyphTable::default();
        let keys = [0u32, 255, 256, 0x3042, 0x4e00, 0x9fff, 0x1f600, 0x10ffff];
        for (i, &key) in keys.iter().enumerate() {
            assert!(!table.contains(key));
            table.insert(key, glyph(i as u32));
        }
        table.insert('一', glyph(99));
        assert_eq!((table.len(), table.get('一').unwrap().width, table.get(0x9fffu32).unwrap().width), (8, 99, 5));
        assert!([1u32, 254, 0x4e01, 0x11_0000, u32::MAX].iter().all(|&key| !table.contains(key)));
        assert!(table.keys().eq(keys));
        table.clear();
        assert!(table.len() == 0 && !table.contains(0u32));
    }
}
