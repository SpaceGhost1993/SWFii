//! Mission 123 ("Breaking the AS3 performance and memory barriers").
//! - streambitmap (core bitmap_data.rs M123Bands): the pixels of a never-written library image are decoded once into
//!   row bands (separate ~32 KiB allocations) instead of one contiguous Vec<Color>; copyPixels from it, getPixel /
//!   getPixel32 and its texture registration read the bands row by row. Any write, and any reader that needs the
//!   whole buffer, makes the contiguous buffer from the bands (a copy, no second decode). Same pixels.
//!   Switch m123-streambitmap-off.txt (= Mission 122).
//! - s3dfast (gx_renderer s3d.rs): Stage3D vertex programs and the GX path's per-vertex fragment evaluations run on a
//!   pre-decoded interpreter with a kept register file (bit-identical results; the m123 s3d tests compare it with the
//!   Mission 122 interpreter); the GX triangle loop tests positions in place. Switch m123-s3dfast-off.txt.
//! - writebands (core bitmap_data.rs / copy_on_cpu.rs, E): a BitmapData of at least 256 KiB without a pixel buffer
//!   that copyPixels writes keeps its pixels in row bands (fill colour or the library image's bands); its texture is
//!   registered/updated from the bands; any other write or whole-buffer reader makes the contiguous buffer from them.
//!   Switch m123-writebands-off.txt.
//! m123-off.txt turns every Mission 123 change off. All switches are empty files in SD:/wiiflash/.
#![cfg_attr(not(target_os = "rvl-ios"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);

/// The switch names (m123-<name>-off.txt), in `line()` order.
pub const NAMES: &[&str] = &["streambitmap", "s3dfast", "writebands"];

fn sw_at(dir: &str, name: &str) -> bool {
    crate::devcfg::marker_in(dir, &format!("{name}"))
}

fn apply(on: bool, off: &dyn Fn(&str) -> bool) {
    ON.store(on, Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_BANDS.store(on && !off("streambitmap"), Relaxed);
    wiiflash_gx::s3d::WIIFLASH_M123_S3DFAST.store(on && !off("s3dfast"), Relaxed);
    ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_WBANDS.store(on && !off("writebands"), Relaxed);
}

/// Reads the switches from `dir` (the Wii: "sd:/wiiflash", after the SD card is mounted).
pub fn read_switches_in(dir: &str) {
    let on = !sw_at(dir, "m123-off.txt");
    apply(on, &|n| sw_at(dir, &format!("m123-{n}-off.txt")));
}

#[cfg(target_os = "rvl-ios")]
pub fn read_switches() {
    read_switches_in("sd:/wiiflash");
}

/// PC harness: WIIFLASH_M123_OFF / WIIFLASH_M123_<NAME>_OFF (NAME upper case, e.g. STREAMBITMAP).
#[cfg(not(target_os = "rvl-ios"))]
pub fn read_env() {
    let on = std::env::var_os("WIIFLASH_M123_OFF").is_none();
    apply(on, &|n| std::env::var_os(format!("WIIFLASH_M123_{}_OFF", n.to_ascii_uppercase())).is_some());
}

/// One line for logs: which Mission 123 changes are on, and the band counters.
pub fn line() -> String {
    use std::sync::atomic::Ordering::Relaxed as R;
    let b = &ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_BAND_STATS;
    let w = &ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_WBAND_STATS;
    format!(
        "m123: on {} streambitmap {} s3dfast {} writebands {} | bands: sets {} bands {} KiB {} contiguous-from-bands {} row reads {} pixel reads {} dropped {} refused {} | written bands: sets {} from library {} rows {} texture updates {} made contiguous {}",
        ON.load(Relaxed) as u8,
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_BANDS.load(Relaxed) as u8,
        wiiflash_gx::s3d::WIIFLASH_M123_S3DFAST.load(Relaxed) as u8,
        ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_WBANDS.load(Relaxed) as u8,
        b[0].load(R), b[1].load(R), b[2].load(R), b[3].load(R), b[4].load(R), b[5].load(R), b[6].load(R), b[7].load(R),
        w[0].load(R), w[1].load(R), w[2].load(R), w[3].load(R), w[4].load(R)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_core::bitmap::bitmap_data::{BitmapRawData, WIIFLASH_M123_BANDS, WIIFLASH_M123_BAND_BYTES};

    fn switch_files() {
        let d = std::env::temp_dir().join(format!("m123sw-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let ds = d.to_string_lossy().to_string();
        read_switches_in(&ds);
        assert!(ON.load(Relaxed) && WIIFLASH_M123_BANDS.load(Relaxed));
        std::fs::write(d.join("m123-streambitmap-off.txt"), "").unwrap();
        read_switches_in(&ds);
        assert!(ON.load(Relaxed) && !WIIFLASH_M123_BANDS.load(Relaxed));
        std::fs::remove_file(d.join("m123-streambitmap-off.txt")).unwrap();
        std::fs::write(d.join("m123-off.txt"), "").unwrap();
        read_switches_in(&ds);
        assert!(!ON.load(Relaxed) && !WIIFLASH_M123_BANDS.load(Relaxed) && !wiiflash_gx::s3d::WIIFLASH_M123_S3DFAST.load(Relaxed));
        std::fs::remove_file(d.join("m123-off.txt")).unwrap();
        std::fs::write(d.join("m123-writebands-off.txt"), "").unwrap();
        read_switches_in(&ds);
        assert!(!ruffle_core::bitmap::bitmap_data::WIIFLASH_M123_WBANDS.load(Relaxed) && WIIFLASH_M123_BANDS.load(Relaxed));
        std::fs::remove_file(d.join("m123-writebands-off.txt")).unwrap();
        std::fs::write(d.join("m123-s3dfast-off.txt"), "").unwrap();
        read_switches_in(&ds);
        assert!(ON.load(Relaxed) && WIIFLASH_M123_BANDS.load(Relaxed) && !wiiflash_gx::s3d::WIIFLASH_M123_S3DFAST.load(Relaxed));
        std::fs::remove_file(d.join("m123-s3dfast-off.txt")).unwrap();
        read_switches_in(&ds);
        assert!(ON.load(Relaxed) && WIIFLASH_M123_BANDS.load(Relaxed) && wiiflash_gx::s3d::WIIFLASH_M123_S3DFAST.load(Relaxed));
        let _ = std::fs::remove_dir_all(&d);
    }


    /// Mission 123 (D3): synthetic DefineBitsLossless images (ColorMap8 / Rgb15 / Rgb32, version 1 and 2, odd widths,
    /// palette indices past the palette, and damaged streams: cut short, or with bytes after the image) as library
    /// BitmapData: banded rows and getPixel32 equal the contiguous decode; damaged ones fall back (same pixels).
    fn lossless_images() -> (u32, u32) {
        use std::io::Write;
        let (mut banded, mut fallback) = (0u32, 0u32);
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for case in 0..240u32 {
            let (w, h) = (1 + rnd() % 300, 1 + rnd() % 200);
            let version = 1 + (case % 2) as u8;
            let kind = (case / 2) % 3;
            let mut raw: Vec<u8> = Vec::new();
            let format = match kind {
                0 => {
                    let n = 1 + rnd() % 256;
                    for _ in 0..n * if version == 2 { 4 } else { 3 } {
                        raw.push(rnd() as u8);
                    }
                    let pw = (w + 3) & !3;
                    for _ in 0..pw * h {
                        raw.push((rnd() % (n + 8)) as u8);
                    }
                    swf::BitmapFormat::ColorMap8 { num_colors: (n - 1) as u8 }
                }
                1 => {
                    for _ in 0..((w + 1) & !1) * 2 * h {
                        raw.push(rnd() as u8);
                    }
                    swf::BitmapFormat::Rgb15
                }
                _ => {
                    for _ in 0..w * h {
                        let a = if version == 2 { rnd() as u8 } else { 0xff };
                        let m = |c: u32| ((c & 0xff) * a as u32 / 255) as u8;
                        raw.extend([a, m(rnd()), m(rnd()), m(rnd())]);
                    }
                    swf::BitmapFormat::Rgb32
                }
            };
            // damage: 1 in 8 cut short, 1 in 8 with extra bytes after the image
            // (cut short only for Rgb32: the upstream whole-image decoder, the fallback and the reference here, indexes
            // past the end of a short Rgb15/ColorMap8 stream - a pre-existing panic, see the M123 journal)
            match case % 8 {
                3 if kind == 2 => raw.truncate(raw.len() * 2 / 3),
                5 => raw.extend([7u8; 40]),
                _ => {}
            }
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(&raw).unwrap();
            let data = z.finish().unwrap();
            let src = || ruffle_core::wiiflash_m123::CompressedBitmap::Lossless(ruffle_core::wiiflash_m123::LosslessBitmap {
                version,
                id: 1,
                format,
                width: w as u16,
                height: h as u16,
                data: ruffle_core::wiiflash_m123::AssetBytes::Owned(data.clone()),
            });
            let transparent = version == 2;
            WIIFLASH_M123_BAND_BYTES.store([4u32 << 10, 16 << 10, 32 << 10, 64 << 10][case as usize % 4], Relaxed);
            let reference: BitmapRawData<'static> = BitmapRawData::m118_new_from_source(w, h, transparent, src());
            let want = reference.raw_pixels().to_vec();
            let d: BitmapRawData<'static> = BitmapRawData::m118_new_from_source(w, h, transparent, src());
            assert_eq!(d.get_pixel32_raw(w - 1, h - 1), want[(w * h - 1) as usize], "case {case}");
            if d.m123_band_bytes() == 0 {
                fallback += 1;
            } else {
                banded += 1;
            }
            for y in 0..h {
                assert!(d.m123_row(y) == &want[(y * w) as usize..((y + 1) * w) as usize], "case {case} ({kind}, v{version}, {w}x{h}): row {y}");
            }
        }
        WIIFLASH_M123_BAND_BYTES.store(32 << 10, Relaxed);
        (banded, fallback)
    }


    /// Mission 123 (E): rows written into the bands of a never-written bitmap (fill colour) and of a library image
    /// equal the same writes into the contiguous buffer: every row, getPixel32, and the contiguous buffer made from
    /// the bands afterwards (then the bands are gone).
    fn written_bands() {
        use ruffle_core::bitmap::bitmap_data::{Color, WIIFLASH_M123_WBANDS};
        assert!(WIIFLASH_M123_WBANDS.load(Relaxed));
        let mut seed = 0xdead_beefu32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for case in 0..24u32 {
            let (w, h) = (257 + rnd() % 500, 256 + rnd() % 300); // >= 256 KiB
            WIIFLASH_M123_BAND_BYTES.store([4u32 << 10, 16 << 10, 32 << 10, 64 << 10][case as usize % 4], Relaxed);
            let make = |lib: bool| -> BitmapRawData<'static> {
                if lib {
                    // a library image: Rgb32 lossless, deterministic pixels
                    use std::io::Write;
                    let raw: Vec<u8> = (0..w * h).flat_map(|i| [0xff, (i * 7) as u8, (i * 13) as u8, (i / w) as u8]).collect();
                    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
                    z.write_all(&raw).unwrap();
                    let src = ruffle_core::wiiflash_m123::CompressedBitmap::Lossless(ruffle_core::wiiflash_m123::LosslessBitmap {
                        version: 1, id: 1, format: swf::BitmapFormat::Rgb32, width: w as u16, height: h as u16,
                        data: ruffle_core::wiiflash_m123::AssetBytes::Owned(z.finish().unwrap()),
                    });
                    BitmapRawData::m118_new_from_source(w, h, false, src)
                } else {
                    BitmapRawData::new(w, h, true, 0x8040_2010 ^ case)
                }
            };
            let lib = case % 3 == 2;
            let mut banded = make(lib);
            let mut plain = make(lib);
            let _ = plain.raw_pixels_mut(); // the contiguous buffer (no bands)
            assert!(banded.m123_rows_mut().is_some(), "case {case}: no bands");
            for _ in 0..40 {
                let y = rnd() % h;
                let x0 = rnd() % w;
                let n = 1 + rnd() % (w - x0);
                let c = Color::from(rnd());
                banded.m123_rows_mut().unwrap().row_mut(y)[x0 as usize..(x0 + n) as usize].fill(c);
                let o = (y * w + x0) as usize;
                plain.raw_pixels_mut()[o..o + n as usize].fill(c);
            }
            let want = plain.raw_pixels().to_vec();
            for y in 0..h {
                assert!(banded.m123_row(y) == &want[(y * w) as usize..((y + 1) * w) as usize], "case {case}: row {y}");
            }
            for _ in 0..200 {
                let (x, y) = (rnd() % w, rnd() % h);
                assert_eq!(banded.get_pixel32_raw(x, y), want[(x + y * w) as usize], "case {case} ({x},{y})");
            }
            assert!(!banded.m114_unmade());
            // Mission 148: a pixel write stays in the bands
            banded.set_pixel32_raw(0, 0, want[0]);
            assert!(banded.m123_band_bytes() > 0 && !banded.m148_has_buffer(), "case {case}: M148 write left the bands");
            // with M148 off (= 1.47): a whole-buffer write makes the contiguous buffer from the bands and drops them
            ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_BANDS.store(false, Relaxed);
            banded.set_pixel32_raw(0, 0, want[0]);
            ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_BANDS.store(true, Relaxed);
            assert_eq!(banded.m123_band_bytes(), 0);
            assert!(banded.raw_pixels() == &want[..], "case {case}: contiguous from bands");
        }
        WIIFLASH_M123_BAND_BYTES.store(32 << 10, Relaxed);
        // below the minimum size: no bands
        let mut small = BitmapRawData::new(100, 100, true, 0);
        assert!(small.m123_rows_mut().is_none());
    }

    /// Mission 148 (A4): a large bitmap written through the per-pixel / per-row primitives (set_pixel32_raw,
    /// set_pixel32_row_raw, m148_row_mut in-place transforms), with fallible row preparation, stays in row bands (no
    /// contiguous buffer is ever made) and holds exactly the pixels the same writes give in the contiguous buffer
    /// (M148 off = 1.47); never-written pixels read as bands without making one; 2880 x 1501 included.
    fn m148_band_writes() {
        use ruffle_core::bitmap::bitmap_data::{Color, WIIFLASH_M148_BANDS};
        assert!(WIIFLASH_M148_BANDS.load(Relaxed));
        let mut seed = 0x0148_0148u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for case in 0..10u32 {
            let (w, h) = if case == 0 { (2880, 1501) } else { (257 + rnd() % 700, 256 + rnd() % 400) };
            WIIFLASH_M123_BAND_BYTES.store([32u32 << 10, 4 << 10, 16 << 10, 64 << 10][case as usize % 4], Relaxed);
            let fill = 0x8040_2010 ^ case;
            let mut banded: BitmapRawData<'static> = BitmapRawData::new(w, h, true, fill);
            let mut plain: BitmapRawData<'static> = BitmapRawData::new(w, h, true, fill);
            WIIFLASH_M148_BANDS.store(false, Relaxed);
            let _ = plain.raw_pixels_mut();
            WIIFLASH_M148_BANDS.store(true, Relaxed);
            // never-written: rows read as the fill colour, no band made (only the fill row)
            let row0 = banded.m123_row(h / 2).to_vec();
            assert!(row0.iter().all(|&c| c == plain.raw_pixels()[0]), "case {case}: fill row");
            assert!(!banded.m148_has_buffer() && banded.m123_band_bytes() <= w as usize * 4, "case {case}: read made memory");
            for op in 0..300u32 {
                let y = rnd() % h;
                let x0 = rnd() % w;
                let x1 = x0 + 1 + rnd() % (w - x0);
                let c = Color::from(rnd());
                assert!(banded.m148_prepare_rows(y, y + 1), "case {case}: prepare refused");
                match op % 3 {
                    0 => {
                        banded.set_pixel32_raw(x0, y, c);
                        plain.raw_pixels_mut()[(y * w + x0) as usize] = c;
                    }
                    1 => {
                        banded.set_pixel32_row_raw(x0, x1, y, c);
                        plain.raw_pixels_mut()[(y * w + x0) as usize..(y * w + x1) as usize].fill(c);
                    }
                    _ => {
                        for p in banded.m148_row_mut(y, x0, x1) {
                            *p = Color::from(u32::from(*p).rotate_left(5) ^ 0x0101_0101);
                        }
                        for p in &mut plain.raw_pixels_mut()[(y * w + x0) as usize..(y * w + x1) as usize] {
                            *p = Color::from(u32::from(*p).rotate_left(5) ^ 0x0101_0101);
                        }
                    }
                }
            }
            assert!(!banded.m148_has_buffer(), "case {case}: a contiguous buffer was made");
            let want = plain.raw_pixels().to_vec();
            for y in 0..h {
                assert!(banded.m123_row(y) == &want[(y * w) as usize..((y + 1) * w) as usize], "case {case}: row {y}");
            }
            for _ in 0..500 {
                let (x, y) = (rnd() % w, rnd() % h);
                assert_eq!(banded.get_pixel32_raw(x, y), want[(x + y * w) as usize], "case {case} ({x},{y})");
            }
            // the largest block a band set holds: one band (32 KiB bands: 2 rows of 2880 = 23,040 B)
            if case == 0 {
                let rows = (32u32 << 10) / (w * 4);
                assert!(banded.m123_band_bytes() < w as usize * h as usize * 4 / 2, "case 0: bands not lazy");
                eprintln!("m148 2880x1501: band bytes {} KiB after 300 sparse writes ({} rows per band = {} B per band; whole buffer would be {} B)",
                    banded.m123_band_bytes() >> 10, rows, rows * w * 4, w * h * 4);
            }
        }
        WIIFLASH_M123_BAND_BYTES.store(32 << 10, Relaxed);
        // small bitmaps keep the contiguous buffer
        let mut small: BitmapRawData<'static> = BitmapRawData::new(100, 100, true, 0);
        small.set_pixel32_raw(3, 3, Color::from(7u32));
        assert!(small.m148_has_buffer());
    }

    /// Mission 131 (D1b): whole bands shared by a full-width copy are equal to the source; a write to either bitmap
    /// afterwards changes only that bitmap (copy on write); misaligned or partial copies do not share.
    fn m131_cow_bands() {
        use ruffle_core::bitmap::bitmap_data::{Color, WIIFLASH_M131_COW, WIIFLASH_M131_COW_STATS};
        assert!(WIIFLASH_M131_COW.load(Relaxed));
        let mut seed = 0x1234_5679u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for case in 0..12u32 {
            let (w, h) = (300 + rnd() % 400, 256 + rnd() % 300);
            // >= 16 KiB bands: every band holds several rows (the misaligned/partial checks below need that)
            WIIFLASH_M123_BAND_BYTES.store([16u32 << 10, 32 << 10, 64 << 10, 24 << 10][case as usize % 4], Relaxed);
            let mut a: BitmapRawData<'static> = BitmapRawData::new(w, h, true, 0x1100_0000 | case);
            let mut b: BitmapRawData<'static> = BitmapRawData::new(w, h, true, 0x2200_0000 | case);
            for _ in 0..30 {
                let y = rnd() % h;
                let c = Color::from(rnd());
                a.m123_rows_mut().unwrap().row_mut(y).fill(c);
            }
            let rows_a: Vec<Vec<Color>> = (0..h).map(|y| a.m123_row(y).to_vec()).collect();
            let before = WIIFLASH_M131_COW_STATS[4].load(Relaxed);
            // a full-width copy of every row, sharing what can be shared
            let mut y = 0;
            while y < h {
                if let Some(n) = b.m131_share_rows_from(&a, y, y, h - y) {
                    y += n;
                    continue;
                }
                let r = a.m123_row(y).to_vec();
                b.m123_rows_mut().unwrap().row_mut(y).copy_from_slice(&r);
                y += 1;
            }
            assert!(WIIFLASH_M131_COW_STATS[4].load(Relaxed) > before, "case {case}: nothing shared");
            for y in 0..h {
                assert!(b.m123_row(y) == &rows_a[y as usize][..], "case {case}: shared row {y}");
            }
            // write to a: b keeps the copied pixels
            for _ in 0..20 {
                let y = rnd() % h;
                let x = rnd() % w;
                a.m123_rows_mut().unwrap().row_mut(y)[x as usize] = Color::from(rnd());
            }
            for y in 0..h {
                assert!(b.m123_row(y) == &rows_a[y as usize][..], "case {case}: b changed by a write to a, row {y}");
            }
            // write to b: a keeps its pixels
            let rows_a2: Vec<Vec<Color>> = (0..h).map(|y| a.m123_row(y).to_vec()).collect();
            for _ in 0..20 {
                let y = rnd() % h;
                b.m123_rows_mut().unwrap().row_mut(y).fill(Color::from(rnd()));
            }
            for y in 0..h {
                assert!(a.m123_row(y) == &rows_a2[y as usize][..], "case {case}: a changed by a write to b, row {y}");
            }
            // misaligned (row 1 into row 0) and partial (one row left) copies never share
            let mut c: BitmapRawData<'static> = BitmapRawData::new(w, h, true, 0);
            assert!(c.m131_share_rows_from(&a, 0, 1, h).is_none(), "case {case}: misaligned");
            assert!(c.m131_share_rows_from(&a, 0, 0, 1).is_none(), "case {case}: partial");
            // different width: no sharing
            let mut d: BitmapRawData<'static> = BitmapRawData::new(w + 1, h, true, 0);
            assert!(d.m131_share_rows_from(&a, 0, 0, h).is_none(), "case {case}: width");
        }
        WIIFLASH_M123_BAND_BYTES.store(32 << 10, Relaxed);
    }

    /// Mission 123 (D3): one test (the switches are process-wide statics): the switch files, then every corpus JPEG
    /// (with its alpha where there is one) as a never-written library BitmapData: every row read from the bands and
    /// getPixel32 at the corners/edges equal the ordinary contiguous decode (= Mission 122), at band sizes 4/16/32/64
    /// KiB; a write (px_mut via set_pixel32_raw) drops the bands and keeps every other pixel.
    #[test]
    fn m123_switches_and_bands_equal_the_contiguous_decode() {
        let _lock = crate::m125::TEST_SWITCHES.lock().unwrap_or_else(|e| e.into_inner());
        switch_files();
        written_bands();
        m131_cow_bands();
        m148_band_writes();
        let (lb, lf) = lossless_images();
        eprintln!("m123 lossless bands: {lb} images banded, {lf} contiguous fallback (damaged streams)");
        // (a damaged stream the row decoder refuses is decoded whole and then banded: it still counts as banded;
        // what matters is that every row equals the contiguous decode, asserted above)
        assert!(lb + lf == 240 && lb >= 150, "{lb} {lf}");
        let (Some(corpus), Some(alpha_dir)) = (std::env::var_os("WIIFLASH_JPEG_CORPUS"), std::env::var_os("WIIFLASH_JPEG_ALPHA")) else {
            eprintln!("WIIFLASH_JPEG_CORPUS / WIIFLASH_JPEG_ALPHA not set: corpus part skipped");
            return;
        };
        let (corpus, alpha_dir) = (std::path::PathBuf::from(corpus), std::path::PathBuf::from(alpha_dir));
        let (mut banded, mut fallback, mut with_alpha, mut rows_checked) = (0u32, 0u32, 0u32, 0u64);
        let sizes = [4u32 << 10, 16 << 10, 32 << 10, 64 << 10];
        for sub in ["real", "synth", "malformed"] {
            let Ok(rd) = std::fs::read_dir(corpus.join(sub)) else { continue };
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for (k, f) in files.iter().enumerate() {
                let data = std::fs::read(f).unwrap();
                let name = f.file_name().unwrap().to_string_lossy().to_string();
                let alpha = std::fs::read(alpha_dir.join(format!("{name}.alpha"))).ok();
                let Ok(b) = ruffle_render::utils::decode_define_bits_jpeg(&data, alpha.as_deref()) else { continue };
                let (w, h) = (b.width(), b.height());
                if w == 0 || h == 0 || (w as u64 * h as u64) > 4_000_000 {
                    continue;
                }
                drop(b);
                let src = || ruffle_core::wiiflash_m123::CompressedBitmap::Jpeg {
                    data: ruffle_core::wiiflash_m123::AssetBytes::Owned(data.clone()),
                    alpha: alpha.clone().map(ruffle_core::wiiflash_m123::AssetBytes::Owned),
                    width: w,
                    height: h,
                };
                let transparent = alpha.is_some();
                WIIFLASH_M123_BAND_BYTES.store(sizes[k % sizes.len()], Relaxed);
                // reference: Mission 122's contiguous decode
                let reference: BitmapRawData<'static> = BitmapRawData::m118_new_from_source(w, h, transparent, src());
                let want = reference.raw_pixels().to_vec();
                let mut d: BitmapRawData<'static> = BitmapRawData::m118_new_from_source(w, h, transparent, src());
                assert_eq!(d.get_pixel32_raw(0, 0), want[0], "{name}");
                if d.m123_band_bytes() == 0 {
                    fallback += 1; // not decodable row by row (e.g. CMYK/grey): the contiguous path, same pixels
                } else {
                    banded += 1;
                    with_alpha += transparent as u32;
                }
                for y in 0..h {
                    let row = d.m123_row(y);
                    assert!(row == &want[(y * w) as usize..((y + 1) * w) as usize], "{name}: row {y} differs");
                    rows_checked += 1;
                }
                for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (w / 2, h / 2)] {
                    assert_eq!(d.get_pixel32_raw(x, y), want[(x + y * w) as usize], "{name} ({x},{y})");
                }
                // a write ends the source link: bands dropped, contiguous buffer = the same pixels plus the write
                // (M148 off = the 1.47 whole-buffer write; M148's band writes are checked in m148_band_writes)
                let c = ruffle_core::bitmap::bitmap_data::Color::from(0x12345678u32);
                ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_BANDS.store(false, Relaxed);
                d.set_pixel32_raw(w - 1, h - 1, c);
                ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_BANDS.store(true, Relaxed);
                assert_eq!(d.m123_band_bytes(), 0, "{name}");
                let got = d.raw_pixels();
                assert_eq!(got[(w * h - 1) as usize], c);
                assert!(got[..(w * h - 1) as usize] == want[..(w * h - 1) as usize], "{name}: pixels changed by the write");
            }
        }
        WIIFLASH_M123_BAND_BYTES.store(32 << 10, Relaxed);
        eprintln!("m123 bands: {banded} images banded ({with_alpha} with alpha), {fallback} contiguous fallback, {rows_checked} rows equal");
        eprintln!("m149 JPEG+alpha band sets streamed: {} (M148 streamed JPEG band sets {})", ruffle_core::bitmap::bitmap_data::WIIFLASH_M149_JPEG_ALPHA_N.load(std::sync::atomic::Ordering::Relaxed), ruffle_core::bitmap::bitmap_data::WIIFLASH_M148_STATS[10].load(std::sync::atomic::Ordering::Relaxed));
        eprintln!("m148 line after the corpus: {}", ruffle_core::bitmap::bitmap_data::wiiflash_m148_line());
        assert!(banded > 1000);
    }
}
