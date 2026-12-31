//! Use the named instance selected by Fontconfig for shaping and style checks.
//! FreeType applies it to the outline but can keep the base face's style flags.
use super::{FontBytes, Library, StyleFlag};
use freetype::ffi;
use rustybuzz::ttf_parser::Tag;

struct Axis {
    tag: Tag,
    value: f32,
    blend: i32,
}

pub(super) struct Instance {
    axes: Box<[Axis]>,
    pub(super) flags: StyleFlag,
}

impl Instance {
    pub(super) fn read(face: &mut freetype::Face<FontBytes>, library: &Library) -> Option<Self> {
        // The low 16 bits encode the face within a collection.
        if face.raw().face_index <= 0xffff { return None; }
        // ttf-parser 0.20 rejects variation changes at 32 axes.
        let mut design = [0; 31];
        let mut blend = [0; 31];
        let mut mm = std::ptr::null_mut();
        // SAFETY: the face belongs to this library. FreeType owns the axis
        // array until FT_Done_MM_Var. Both buffers fit the checked count.
        let axes = unsafe {
            if ffi::FT_Get_MM_Var(face.raw_mut(), &mut mm) != 0 || mm.is_null() {
                return None;
            }
            let n = (*mm).num_axis;
            let valid = (1..=31).contains(&n) && !(*mm).axis.is_null()
                && ffi::FT_Get_Var_Design_Coordinates(face.raw_mut(), n, design.as_mut_ptr()) == 0
                && ffi::FT_Get_Var_Blend_Coordinates(face.raw_mut(), n, blend.as_mut_ptr()) == 0;
            let axes = valid.then(|| {
                std::slice::from_raw_parts((*mm).axis, n as usize).iter().enumerate()
                    .map(|(i, axis)| Axis {
                        tag: Tag(axis.tag as u32),
                        value: design[i] as f32 / 65536.,
                        blend: blend[i] as i32,
                    }).collect::<Box<[_]>>()
            });
            ffi::FT_Done_MM_Var(library.raw(), mm);
            axes?
        };
        let mut flags = face.style_flags();
        for axis in &axes {
            if axis.tag == Tag::from_bytes(b"wght") {
                flags.set(StyleFlag::BOLD, axis.value >= 700.);
            }
            if (axis.tag == Tag::from_bytes(b"ital") && axis.value >= 0.5)
                || (axis.tag == Tag::from_bytes(b"slnt") && axis.value != 0.)
            {
                flags.insert(StyleFlag::ITALIC);
            }
        }
        Some(Self { axes, flags })
    }

    pub(super) fn heavy(&self) -> bool {
        self.axes.iter().any(|axis| axis.tag == Tag::from_bytes(b"wght")
            && matches!(axis.value, 800. | 900.))
    }

    pub(super) fn apply(&self, face: &mut rustybuzz::Face<'_>) -> bool {
        // ttf-parser remaps every axis through avar on each set_variation.
        // Set endpoints first, leave defaults alone and verify the final
        // coordinates against FreeType before using the shaped glyphs.
        for endpoint in [true, false] {
            for axis in &self.axes {
                if axis.blend != 0 && (axis.blend.unsigned_abs() == 65536) == endpoint
                    && face.set_variation(axis.tag, axis.value).is_none()
                {
                    return false;
                }
            }
        }
        // Allow two units for rounding from 16.16 to F2DOT14.
        let coords = face.variation_coordinates();
        coords.len() == self.axes.len() && coords.iter().zip(&self.axes)
            .all(|(coord, axis)| (i32::from(coord.get()) * 4).abs_diff(axis.blend) <= 8)
    }
}
