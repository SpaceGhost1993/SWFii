use crate::drawing::Drawing;
use crate::font::{FontMetrics, Glyph};
use crate::prelude::*;
use ruffle_render::shape_utils::{DrawCommand, FillRule};

use std::cell::OnceCell;
use std::sync::Arc;
use swf::FillStyle;

struct GlyphToDrawing<'a>(&'a mut Drawing);

/// Convert from a TTF outline, to a flash Drawing.
///
/// Note that the Y axis is flipped. I do not know why, but Flash does this.
impl ttf_parser::OutlineBuilder for GlyphToDrawing<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.draw_command(DrawCommand::MoveTo(Point::new(
            Twips::new(x as i32),
            Twips::new(-y as i32),
        )));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.draw_command(DrawCommand::LineTo(Point::new(
            Twips::new(x as i32),
            Twips::new(-y as i32),
        )));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.draw_command(DrawCommand::QuadraticCurveTo {
            control: Point::new(Twips::new(x1 as i32), Twips::new(-y1 as i32)),
            anchor: Point::new(Twips::new(x as i32), Twips::new(-y as i32)),
        });
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.draw_command(DrawCommand::CubicCurveTo {
            control_a: Point::new(Twips::new(x1 as i32), Twips::new(-y1 as i32)),
            control_b: Point::new(Twips::new(x2 as i32), Twips::new(-y2 as i32)),
            anchor: Point::new(Twips::new(x as i32), Twips::new(-y as i32)),
        });
    }

    fn close(&mut self) {
        self.0.close_path();
    }
}

pub struct FontFileData(Arc<dyn AsRef<[u8]>>);

impl FontFileData {
    pub fn new(data: impl AsRef<[u8]> + 'static) -> Self {
        Self(Arc::new(data))
    }

    pub fn new_shared(data: Arc<dyn AsRef<[u8]>>) -> Self {
        Self(data)
    }
}

impl std::ops::Deref for FontFileData {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        self.0.as_ref().as_ref()
    }
}

impl std::fmt::Debug for FontFileData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FontFileData").field(&"<data>").finish()
    }
}

/// Represents a raw font file (ie .ttf).
///
/// This should be shared and reused where possible, and it's reparsed every
/// time a new glyph is required.
///
/// Parsing of a font is near-free (according to [ttf_parser::Face::parse]),
/// but the storage isn't.
///
/// Font files may contain multiple individual font faces, but those font faces
/// may reuse the same Glyph from the same file. For this reason, glyphs are
/// reused where possible.
#[derive(Debug)]
pub struct FontFace {
    data: FontFileData,
    glyphs: Vec<OnceCell<Option<Glyph>>>,
    font_index: u32,

    ascender: i32,
    descender: i32,
    leading: i16,
    scale: f32,
    might_have_kerning: bool,
    /// WiiFlash Mission 107: character -> glyph id cache (see `wiiflash_m107_glyph_id`).
    wiiflash_m107_ids: Box<[std::sync::atomic::AtomicU32]>,
}

/// WiiFlash Mission 107 (m107-font-off.txt / WIIFLASH_M107_FONT_OFF): `get_glyph` re-parsed the whole font file
/// (`ttf_parser::Face::parse`, table directory copies) on EVERY call just to map the character to its glyph id, even
/// when the glyph itself was cached (SM63 on the Wii: ~1.4% of the player thread). Exact cache of that mapping: 512
/// direct-mapped slots per font face (2 KiB, bounded), one u32 each = valid bit | char >> 9 (12 bits: chars are at
/// most 0x10FFFF) << 16 | glyph id (0xFFFF = the font has no glyph for it; real ids are < number_of_glyphs <= 0xFFFF).
/// A font file never changes, so a cached answer is always the parser's answer (verify mode: WIIFLASH_M107_VERIFY).
pub static WIIFLASH_M107_FONT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static WIIFLASH_M107_FONT_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static WIIFLASH_M107_FONT_PARSES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static WIIFLASH_M107_VERIFY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static WIIFLASH_M107_VERIFY_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static WIIFLASH_M107_VERIFY_BAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const WIIFLASH_M107_SLOTS: usize = 512;
const WIIFLASH_M107_NONE: u32 = 0xFFFF;

impl FontFace {
    pub fn new(data: FontFileData, font_index: u32) -> Result<Self, ttf_parser::FaceParsingError> {
        // TODO: Support font collections

        // We validate that the font is good here, so we can just `.expect()` it later
        let face = ttf_parser::Face::parse(&data, font_index)?;

        let ascender = face.ascender() as i32;
        let descender = -face.descender() as i32;
        let leading = face.line_gap();
        let scale = face.units_per_em() as f32;
        let glyphs = vec![OnceCell::new(); face.number_of_glyphs() as usize];

        // [NA] TODO: This is technically correct for just Kerning, but in practice kerning comes in many forms.
        // We need to support GPOS to do better at this, but that's a bigger change to font rendering as a whole.
        let might_have_kerning = face
            .tables()
            .kern
            .map(|k| {
                k.subtables
                    .into_iter()
                    .any(|sub| sub.horizontal && !sub.has_state_machine)
            })
            .unwrap_or_default();

        Ok(Self {
            data,
            font_index,
            glyphs,
            ascender,
            descender,
            leading,
            scale,
            might_have_kerning,
            wiiflash_m107_ids: (0..WIIFLASH_M107_SLOTS).map(|_| std::sync::atomic::AtomicU32::new(0)).collect(),
        })
    }

    pub fn font_index(&self) -> u32 {
        self.font_index
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn metrics(&self) -> FontMetrics {
        FontMetrics {
            scale: self.scale,
            ascent: self.ascender,
            descent: self.descender,
            leading: self.leading,
        }
    }

    /// WiiFlash Mission 107: the cached glyph id of `character` (Some(None) = cached "no glyph"), None on a miss.
    #[inline]
    fn wiiflash_m107_glyph_id(&self, character: char) -> Option<Option<u16>> {
        use std::sync::atomic::Ordering::Relaxed;
        if !WIIFLASH_M107_FONT.load(Relaxed) {
            return None;
        }
        let c = character as u32;
        let e = self.wiiflash_m107_ids[c as usize & (WIIFLASH_M107_SLOTS - 1)].load(Relaxed);
        if e >> 31 == 0 || (e >> 16) & 0x7FFF != c >> 9 {
            return None;
        }
        let id = e & 0xFFFF;
        Some(if id == WIIFLASH_M107_NONE { None } else { Some(id as u16) })
    }

    fn wiiflash_m107_store(&self, character: char, id: Option<u16>) {
        use std::sync::atomic::Ordering::Relaxed;
        let c = character as u32;
        let id = id.map_or(WIIFLASH_M107_NONE, u32::from);
        self.wiiflash_m107_ids[c as usize & (WIIFLASH_M107_SLOTS - 1)].store(1 << 31 | (c >> 9) << 16 | id, Relaxed);
    }

    pub fn get_glyph(&self, character: char) -> Option<&Glyph> {
        use std::sync::atomic::Ordering::Relaxed;
        // WiiFlash Mission 107: a cached id whose glyph is already built needs no parse at all.
        if let Some(id) = self.wiiflash_m107_glyph_id(character) {
            let done = match id {
                None => Some(None),
                Some(g) => self.glyphs.get(g as usize).and_then(|c| c.get()).map(|o| o.as_ref()),
            };
            if let Some(r) = done {
                WIIFLASH_M107_FONT_HITS.fetch_add(1, Relaxed);
                if WIIFLASH_M107_VERIFY.load(Relaxed) {
                    WIIFLASH_M107_VERIFY_N.fetch_add(1, Relaxed);
                    let face = ttf_parser::Face::parse(&self.data, self.font_index)
                        .expect("Font was already checked to be valid");
                    if face.glyph_index(character).map(|g| g.0) != id {
                        WIIFLASH_M107_VERIFY_BAD.fetch_add(1, Relaxed);
                    }
                }
                return r;
            }
        }
        WIIFLASH_M107_FONT_PARSES.fetch_add(1, Relaxed);
        let face = ttf_parser::Face::parse(&self.data, self.font_index)
            .expect("Font was already checked to be valid");
        let gid = face.glyph_index(character);
        if WIIFLASH_M107_FONT.load(Relaxed) && gid.is_none_or(|g| (g.0 as usize) < self.glyphs.len()) {
            self.wiiflash_m107_store(character, gid.map(|g| g.0));
        }
        if let Some(glyph_id) = gid {
            return self.glyphs[glyph_id.0 as usize]
                .get_or_init(|| {
                    let mut drawing = Drawing::new();
                    // TTF uses NonZero
                    drawing.new_fill(
                        Some(FillStyle::Color(Color::WHITE)),
                        Some(FillRule::NonZero),
                    );
                    if face
                        .outline_glyph(glyph_id, &mut GlyphToDrawing(&mut drawing))
                        .is_some()
                    {
                        let advance = face.glyph_hor_advance(glyph_id).map_or_else(
                            || drawing.self_bounds(true).width(),
                            |a| Twips::new(a as i32),
                        );
                        Some(Glyph::from_drawing(character, advance, drawing))
                    } else {
                        let advance = Twips::new(face.glyph_hor_advance(glyph_id)? as i32);
                        // If we have advance, then this is either an image, SVG or simply missing (ie whitespace)
                        Some(Glyph::whitespace(character, advance))
                    }
                })
                .as_ref();
        }
        None
    }

    pub fn has_kerning_info(&self) -> bool {
        self.might_have_kerning
    }

    pub fn get_kerning_offset(&self, left: char, right: char) -> Twips {
        let face = ttf_parser::Face::parse(&self.data, self.font_index)
            .expect("Font was already checked to be valid");

        if let Some(kern) = face.tables().kern
            && let (Some(left_glyph), Some(right_glyph)) =
                (face.glyph_index(left), face.glyph_index(right))
        {
            for subtable in kern.subtables {
                if subtable.horizontal
                    && let Some(value) = subtable.glyphs_kerning(left_glyph, right_glyph)
                {
                    return Twips::new(value as i32);
                }
            }
        }

        Twips::ZERO
    }
}

#[cfg(test)]
mod wiiflash_m107_tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    /// WiiFlash Mission 107: with the glyph-id cache, every character (all of the BMP plus samples above it, each asked
    /// several times, so slots are reused and evicted) gives the same glyph (or none) as a fresh parse.
    #[test]
    #[cfg(feature = "default_font")]
    fn m107_glyph_id_cache_equals_parse() {
        use std::io::Read;
        let mut ttf = Vec::new();
        flate2::read::DeflateDecoder::new(crate::player::FALLBACK_DEVICE_FONT).read_to_end(&mut ttf).unwrap();
        let cached = FontFace::new(FontFileData::new(ttf.clone()), 0).unwrap();
        let face = ttf_parser::Face::parse(&ttf, 0).unwrap();
        let chars: Vec<char> = (0u32..0x1_0000).chain((0x1_0000..0x11_0000).step_by(4093)).filter_map(char::from_u32).collect();
        let (mut found, mut checked) = (0, 0);
        for round in 0..3 {
            for &c in chars.iter().rev().skip(round) {
                let want = face.glyph_index(c);
                let got = cached.get_glyph(c);
                assert_eq!(got.is_some(), want.is_some() && cached.glyphs[want.unwrap().0 as usize].get().unwrap().is_some(), "{c:?}");
                if let (Some(g), Some(id)) = (got, want) {
                    assert!(std::ptr::eq(g, cached.glyphs[id.0 as usize].get().unwrap().as_ref().unwrap()), "{c:?}");
                    found += 1;
                }
                checked += 1;
            }
        }
        assert!(found > 300 && checked > 190_000, "{found} {checked}");
        assert!(WIIFLASH_M107_FONT.load(Relaxed));
    }
}
