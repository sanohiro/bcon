//! Compare small grayscale masks only after a light stack fits.
//! All coordinates are baseline-relative, positive upwards.
use super::{GlyphSlot, Pos, Vector, PX};

pub(super) struct Trial {
    pub(super) original: Vec<Vector>,
    pub(super) compact: bool,
    // Top and full thickness of the last bar in the extended fit.
    pub(super) extended: Option<(Pos, Pos)>,
    pub(super) disjoint: bool,
    // Bottom of the first fitted bar, only for a separate lower component.
    pub(super) first: Option<Pos>,
}

struct Profile {
    top: Pos,
    bottom: Pos,
    light_ink: (Pos, Pos),
    // Maximum number of separate strokes in any column. Check both
    // modest and stronger coverage so faint strokes also have a vote.
    runs: [u8; 2],
    contrast: i32,
    ink: i32,
}

impl Profile {
    // A change of one row is conspicuous at 12–13 px. Only accept
    // a new opening with stronger vertical contrast at similar weight.
    fn improves_compact(&self, original: &Self) -> bool {
        self.bottom == original.bottom
            && (original.top..=original.top + 1).contains(&self.top)
            && self.light_ink.0 == original.light_ink.0
            && (original.light_ink.1..=original.light_ink.1 + 1).contains(&self.light_ink.1)
            && self.runs[0] >= original.runs[0]
            && self.runs[1] >= original.runs[1]
            && self.runs[1] > original.runs[0]
            && self.contrast * 20 >= original.contrast * 21
            && self.ink.abs_diff(original.ink) * 10 <= original.ink as u32
    }

    // Accept a shorter terminal only if it recovers the original row
    // without merging strokes or losing more than 5% of the contrast.
    fn preserves(&self, fitted: &Self, bottom: Pos) -> bool {
        self.bottom == bottom
            && self.runs[0] >= fitted.runs[0]
            && self.runs[1] >= fitted.runs[1]
            && self.contrast * 20 >= fitted.contrast * 19
    }
}

fn profile(bitmap: &[u8], width: usize, bottom: Pos) -> Option<Profile> {
    // Approximate visible edges for dark ink on white and light ink
    // on a dark background under the default grayscale tone curve.
    let limits = |threshold| {
        let mut rows = bitmap.rchunks_exact(width);
        let visible = |row: &[u8]| row.iter().any(|&v| v >= threshold);
        let first = rows.clone().position(visible)?;
        let last = rows.rposition(visible)?;
        Some((bottom + first as Pos, bottom + last as Pos))
    };
    let light_ink = limits(42)?;
    let (bottom, top) = limits(55)?;
    let mut runs = [0; 2];
    let mut contrast = 0;
    let mut ink = 0;
    for x in 0..width {
        let mut prev = 0;
        let mut count = [0; 2];
        for &v in bitmap[x..].iter().step_by(width) {
            for (k, threshold) in [96, 105].into_iter().enumerate() {
                if prev < threshold && v >= threshold {
                    count[k] += 1;
                }
            }
            contrast += i32::from(v.abs_diff(prev));
            ink += i32::from(v);
            prev = v;
        }
        contrast += i32::from(prev);
        for k in 0..2 {
            runs[k] = runs[k].max(count[k]);
        }
    }
    Some(Profile {
        top,
        bottom,
        light_ink,
        runs,
        contrast,
        ink,
    })
}

fn measure(
    slot: &GlyphSlot,
    points: &[Vector],
    ends: &[i16],
    tags: &[std::ffi::c_char],
) -> Option<Profile> {
    let left = points.iter().map(|p| p.x).min()?.div_euclid(PX);
    let bottom = points.iter().map(|p| p.y).min()?.div_euclid(PX);
    let right = (points.iter().map(|p| p.x).max()? + PX - 1).div_euclid(PX);
    let top = (points.iter().map(|p| p.y).max()? + PX - 1).div_euclid(PX);
    let (w, h) = (right - left, top - bottom);
    if !(1..=32).contains(&w) || !(1..=32).contains(&h) {
        return None;
    }
    let mut local = points.to_vec();
    for p in &mut local {
        p.x -= left * PX;
        p.y -= bottom * PX;
    }
    let bitmap = super::super::curves::render_path(
        slot,
        &mut local,
        &mut tags.to_vec(),
        &mut ends.to_vec(),
        w as i32,
        h as i32,
    )?;
    profile(&bitmap, w as usize, bottom)
}

impl Trial {
    pub(super) fn select(
        self,
        slot: &GlyphSlot,
        points: &mut [Vector],
        ends: &[i16],
        tags: &[std::ffi::c_char],
    ) -> bool {
        let preview = |p: &[Vector]| measure(slot, p, ends, tags);
        let (Some(original), Some(fitted)) = (preview(&self.original), preview(points)) else {
            if self.extended.is_some() || self.compact {
                points.copy_from_slice(&self.original);
            }
            return self.extended.is_none() && !self.compact;
        };
        if self.compact && !fitted.improves_compact(&original) {
            points.copy_from_slice(&self.original);
            return false;
        }
        // Require a new opening and retain at least four fifths of the
        // original coverage before allowing the extra displacement.
        if self.extended.is_some()
            && (fitted.bottom < original.bottom
                || fitted.runs[1] <= original.runs[1]
                || fitted.ink * 5 < original.ink * 4)
        {
            points.copy_from_slice(&self.original);
            return false;
        }
        // Strokes from different radicals can masquerade as one stack.
        // Keep the source when a stroke disappears without a substantial
        // gain in contrast across the remaining strokes.
        if self.disjoint
            && fitted.runs[1] < original.runs[0]
            && fitted.contrast * 5 < original.contrast * 6
            && original.bottom >= fitted.bottom
        {
            points.copy_from_slice(&self.original);
            return false;
        }
        if let Some((edge, thickness)) = self.extended {
            // Use the extra room only if contrast improves by at least
            // one percent without losing ink or closing an existing gap.
            if let Some(candidate) = rebalance(points, edge, thickness) {
                if preview(&candidate).is_some_and(|p| {
                    p.preserves(&fitted, fitted.bottom)
                        && p.contrast * 100 >= fitted.contrast * 101
                        && p.ink >= fitted.ink
                }) {
                    points.copy_from_slice(&candidate);
                }
            }
            return true;
        }
        let Some(first) = self.first.filter(|_| fitted.bottom < original.bottom) else {
            return true;
        };
        let min = self.original.iter().map(|p| p.y).min().unwrap();
        let Some(shorter) = shorten(points, first, min) else {
            return true;
        };
        if preview(&shorter).is_some_and(|p| p.preserves(&fitted, original.bottom)) {
            points.copy_from_slice(&shorter);
        }
        true
    }
}

// With just five rows above the stack, move its last bar towards
// the bottom of its own scanline. Distribute the spare fraction of a
// pixel over the upper component, favoring its crowded lower strokes.
fn rebalance(points: &[Vector], edge: Pos, thickness: Pos) -> Option<Vec<Vector>> {
    let height = points.iter().map(|p| p.y).max()? - edge;
    let base = edge - thickness;
    let spare = base.rem_euclid(PX);
    if !(1..=PX / 4).contains(&spare) || !(5 * PX..=11 * PX / 2).contains(&height) {
        return None;
    }
    let mut out = points.to_vec();
    for p in &mut out {
        if p.y >= edge {
            // The quadratic term vanishes at both ends and reaches
            // one quarter pixel at mid-height. The mapping is monotone.
            let y = p.y - edge;
            p.y = edge - spare + y * (height + spare) / height
                + y * (height - y) * PX / (height * height);
        } else if p.y > base - PX {
            p.y -= spare * (p.y - base + PX).min(PX) / PX;
        }
    }
    Some(out)
}

// Move the terminal back to the original tip. Taper the displacement
// to zero across the lower component, keeping every fitted bar fixed.
fn shorten(points: &[Vector], first: Pos, min: Pos) -> Option<Vec<Vector>> {
    let bottom = points.iter().map(|p| p.y).min()?;
    if min <= bottom || first - min <= PX {
        return None;
    }
    let mut out = points.to_vec();
    for p in &mut out {
        if p.y < first {
            p.y += (min - bottom) * (first - p.y) / (first - bottom);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_separation_at_two_coverages_and_ignore_a_faint_tail() {
        let p = profile(&[180, 0, 20, 0, 100, 40, 30, 0], 2, -2).unwrap();
        assert_eq!((p.bottom, p.top), (-1, 1));
        assert_eq!(p.runs, [2, 1]);
        assert_eq!(p.contrast, 600);
        assert!(profile(&[0, 20, 0, 0], 2, 0).is_none());
    }

    #[test]
    fn compact_preview_preserves_weight_and_baseline() {
        let original = Profile {
            top: 10,
            bottom: -1,
            light_ink: (-1, 10),
            runs: [4, 4],
            contrast: 1000,
            ink: 800,
        };
        let mut better = Profile {
            top: 11,
            bottom: -1,
            light_ink: (-1, 11),
            runs: [5, 5],
            contrast: 1100,
            ink: 820,
        };
        assert!(better.improves_compact(&original));
        better.light_ink.0 = -2;
        assert!(!better.improves_compact(&original));
        better.light_ink.0 = -1;
        better.runs[0] = 3;
        assert!(!better.improves_compact(&original));
        better.runs[0] = 5;
        better.top = 12;
        assert!(!better.improves_compact(&original));
        better.top = 11;
        better.bottom = -2;
        assert!(!better.improves_compact(&original));
        better.bottom = -1;
        better.runs[1] = 4;
        assert!(!better.improves_compact(&original));
        better.runs[1] = 5;
        better.ink = 900;
        assert!(!better.improves_compact(&original));
        better.ink = 820;
        better.contrast = 1010;
        assert!(!better.improves_compact(&original));
    }

    #[test]
    fn shortening_requires_restored_height_and_clear_strokes() {
        let fitted = Profile {
            top: 11,
            bottom: -3,
            light_ink: (-3, 11),
            runs: [7, 6],
            contrast: 1000,
            ink: 500,
        };
        let mut shorter = Profile {
            top: 11,
            bottom: -2,
            light_ink: (-2, 11),
            runs: [7, 6],
            contrast: 960,
            ink: 480,
        };
        assert!(shorter.preserves(&fitted, -2));
        assert!(!shorter.preserves(&fitted, -1));
        shorter.runs[1] = 5;
        assert!(!shorter.preserves(&fitted, -2));
        shorter.runs[1] = 6;
        shorter.contrast = 800;
        assert!(!shorter.preserves(&fitted, -2));
    }

    #[test]
    fn narrow_cap_keeps_its_row_and_the_outer_strokes() {
        let path: Vec<_> = (-64..=384).map(|y| Vector { x: 5, y }).collect();
        let fitted = rebalance(&path, 50, 36).unwrap();
        assert_eq!(fitted.first().unwrap().y, -64);
        assert_eq!(fitted.last().unwrap().y, 384);
        assert_eq!(fitted[64 + 14].y, 0);
        assert_eq!(fitted[64 + 50].y, 36);
        assert!(fitted.windows(2).all(|p| p[0].y <= p[1].y));
        assert!(fitted.iter().all(|p| p.x == 5));
        assert!(rebalance(&path, 8, 36).is_none());
        assert!(rebalance(&path, 64, 64).is_none());
    }

    #[test]
    fn shortening_stays_below_the_stack_without_moving_columns() {
        let path = [-128, -80, 64, 128].map(|y| Vector { x: 35, y });
        let shorter = shorten(&path, 64, -96).unwrap();
        assert!(shorter.iter().all(|p| p.x == 35));
        assert_eq!(shorter[0].y, -96);
        assert!((-96..64).contains(&shorter[1].y));
        assert_eq!(shorter[2].y, 64);
        assert_eq!(shorter[3].y, 128);
        assert!(shorten(&path, 64, -128).is_none());
        assert!(shorten(&path, -64, -96).is_none());
    }
}
