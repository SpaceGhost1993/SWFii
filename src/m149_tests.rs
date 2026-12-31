//! Mission 149 (A5): segmented SWF bodies on REAL game files (read only, from the owner's library; skipped when absent;
//! Run 3 is never opened). For each body: the segmented build gives back the exact original bytes, the same header,
//! and decode_tags hands the same (code, payload) sequence (top level and inside every DefineSprite) as the contiguous
//! body. Prints core / largest block / segment numbers and build times (PC).
use ruffle_core::tag_utils::{decode_tags, ControlFlow};
use std::time::Instant;

/// The tester's own copy of the games (not in the repository); tests that need one cannot run without it.
pub const LIB: &str = "games";
pub const GAMES: &[&str] = &[
    "fancy_pants_adventure_world_2.swf", "sm63game.swf", "SuperSmashFlash.swf", "bloons-td-5-178395d58.swf",
    "raze-3-15979abf4.swf", "jurrasic fight club/jfc_37.swf", "jurrasic fight club/chars/trex.swf",
    "super-mario-crossover.swf", "papas-burgeria.swf", "the-last-stand-2-1443817f.swf", "stick-war-44059cba.swf",
    "Plants VS Zombies/pvz_8_21.swf", "learn-to-fly-3789.swf", "AlienHominid.swf", "age-of-war-6165ed4.swf",
];

/// (code, payload) of every tag decode_tags hands out, top level then each sprite's tags right after it.
fn walk(data: &[u8], version: u8, segs: Option<&swf::wiiflash_seg::Segments>, out: &mut Vec<(u16, Vec<u8>)>, depth: u8) {
    let mut r = swf::read::Reader::new(data, version).wiiflash_with_segs(segs);
    let mut inner = Vec::new();
    let _ = decode_tags(&mut r, |reader, code| {
        let p = reader.get_ref();
        out.push((code as u16, p.to_vec()));
        if code == swf::TagCode::DefineSprite && depth == 0 && p.len() >= 4 {
            inner.push(out.len());
            let mut sub = Vec::new();
            walk(&p[4..], version, segs, &mut sub, 1);
            out.extend(sub);
        }
        Ok(ControlFlow::Continue)
    });
}

#[test]
fn m149_real_bodies_roundtrip() {
    use swf::wiiflash_seg as g;
    let mut seen = 0;
    for name in GAMES {
        assert!(!name.to_ascii_lowercase().contains("run3"));
        let path = format!("{LIB}/{name}");
        let Ok(raw) = std::fs::read(&path) else { continue };
        let t0 = Instant::now();
        let cont = swf::decompress_swf(&raw[..]).expect("contiguous");
        let t_cont = t0.elapsed();
        let t1 = Instant::now();
        let (buf, segs) = swf::read::wiiflash_decompress_swf_segmented(&raw[..]).expect("segmented");
        let t_seg = t1.elapsed();
        assert_eq!(buf.header.version(), cont.header.version());
        assert_eq!(buf.header.num_frames(), cont.header.num_frames());
        assert_eq!(buf.header.uncompressed_len(), cont.header.uncompressed_len());
        assert_eq!(format!("{:?}", buf.header), format!("{:?}", cont.header), "{name}");
        let Some(segs) = segs else {
            println!("{name}: contiguous (small or segmentation off)");
            assert_eq!(buf.data, cont.data);
            continue;
        };
        seen += 1;
        let logical = g::logical_vec(&buf.data, Some(&segs)).unwrap();
        assert!(logical == cont.data, "{name}: logical bytes differ ({} vs {})", logical.len(), cont.data.len());
        assert_eq!(segs.logical_len(), cont.data.len(), "{name}");
        let mut a = Vec::new();
        walk(&cont.data, cont.header.version(), None, &mut a, 0);
        let mut b = Vec::new();
        walk(&buf.data, buf.header.version(), Some(&segs), &mut b, 0);
        assert_eq!(a.len(), b.len(), "{name}: tag counts");
        for (k, (x, y)) in a.iter().zip(&b).enumerate() {
            assert!(x == y, "{name}: tag {k} differs (code {} vs {})", x.0, y.0);
        }
        println!("{name}: body {} KiB -> core {} KiB + {} segments ({} KiB, largest {} KiB); tags {}; build {:.0} ms (contiguous {:.0} ms)",
            cont.data.len() >> 10, buf.data.len() >> 10, segs.len(), segs.bytes() >> 10, segs.largest() >> 10, a.len(),
            t_seg.as_secs_f64() * 1e3, t_cont.as_secs_f64() * 1e3);
    }
    println!("segmented bodies checked: {seen}");
}

/// Mission 149 (R4 wide follow-up): every SWF of the library (top level + one folder down; Run 3 excluded; read
/// only): the segmented body gives exactly the contiguous body's bytes and the same tag sequence. All mismatches are
/// collected and reported together. Run it alone (`-- m149_library_bodies --ignored`): it reads ~1 GB of games.
#[test]
#[ignore]
fn m149_library_bodies() {
    use swf::wiiflash_seg as g;
    let mut files = Vec::new();
    for e in std::fs::read_dir(LIB).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            for f in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                files.push(f.path());
            }
        } else {
            files.push(p);
        }
    }
    files.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("swf")) && !p.to_string_lossy().to_ascii_lowercase().contains("run3"));
    files.sort();
    let (mut seg, mut cont_n, mut skipped, mut bad) = (0, 0, 0, Vec::new());
    for path in &files {
        let name = path.strip_prefix(LIB).unwrap_or(path).to_string_lossy().to_string();
        let Ok(raw) = std::fs::read(path) else { skipped += 1; continue };
        let Ok(cont) = swf::decompress_swf(&raw[..]) else { skipped += 1; continue };
        let Ok((buf, segs)) = swf::read::wiiflash_decompress_swf_segmented(&raw[..]) else {
            bad.push(format!("{name}: segmented decompression failed"));
            continue;
        };
        let Some(segs) = segs else {
            cont_n += 1;
            if buf.data != cont.data { bad.push(format!("{name}: contiguous path differs")); }
            continue;
        };
        seg += 1;
        let logical = g::logical_vec(&buf.data, Some(&segs)).unwrap();
        if logical != cont.data {
            bad.push(format!("{name}: logical bytes differ ({} vs {} B)", logical.len(), cont.data.len()));
            continue;
        }
        let mut a = Vec::new();
        walk(&cont.data, cont.header.version(), None, &mut a, 0);
        let mut b = Vec::new();
        walk(&buf.data, buf.header.version(), Some(&segs), &mut b, 0);
        if a != b {
            let k = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let d = |v: &Vec<(u16, Vec<u8>)>| v.get(k).map(|t| format!("code {} len {} head {:02x?}", t.0, t.1.len(), &t.1[..t.1.len().min(12)])).unwrap_or_default();
            bad.push(format!("{name}: tag sequence differs ({} vs {} tags), first at {k}: contiguous {} / segmented {}", a.len(), b.len(), d(&a), d(&b)));
        }
        println!("{name}: ok, body {} KiB, core {} KiB, largest segment {} KiB", cont.data.len() >> 10, buf.data.len() >> 10, segs.largest() >> 10);
    }
    println!("library bodies: {} files, segmented {seg}, contiguous {cont_n}, not readable as SWF {skipped}, MISMATCHES {}", files.len(), bad.len());
    for l in &bad { println!("MISMATCH {l}"); }
    assert!(bad.is_empty());
}

/// Truncated files (a CWS cut at 30 / 60 / 99 % of its length, an FWS-like body cut inside a tag): the segmented build
/// keeps exactly what the contiguous decompression kept.
#[test]
fn m149_truncated_real_files() {
    for name in ["jurrasic fight club/chars/trex.swf", "learn-to-fly-3789.swf", "AlienHominid.swf"] {
        let Ok(raw) = std::fs::read(format!("{LIB}/{name}")) else { continue };
        for pct in [30usize, 60, 99] {
            let cut = &raw[..raw.len() * pct / 100];
            let a = swf::decompress_swf(cut);
            let b = swf::read::wiiflash_decompress_swf_segmented(cut);
            match (a, b) {
                (Ok(a), Ok((bb, segs))) => {
                    let l = swf::wiiflash_seg::logical_vec(&bb.data, segs.as_ref()).unwrap();
                    assert!(l == a.data, "{name} {pct} %: {} vs {}", l.len(), a.data.len());
                    println!("{name} cut {pct} %: identical ({} KiB kept, segmented {})", a.data.len() >> 10, segs.is_some());
                }
                (Err(_), Err(_)) => println!("{name} cut {pct} %: both refused"),
                (a, b) => panic!("{name} {pct} %: contiguous ok {} segmented ok {}", a.is_ok(), b.is_ok()),
            }
        }
    }
}

/// Mission 149 (B1): a large loaded PNG kept as its image source gives exactly what 1.48 made at load time
/// (decode_define_bits_jpeg -> BitmapData with `supports_transparency`): the same transparency flag
/// (wiiflash_png_transparent) and every pixel equal, for RGB, RGBA, grayscale, grayscale+alpha, palette+tRNS and
/// 16-bit images of 640 x 480 (1.2 MB decoded, above the band threshold).
#[test]
fn m149_png_source_exact() {
    use ruffle_core::bitmap::bitmap_data::{BitmapRawData, Color};
    use ruffle_core::wiiflash_m123::{AssetBytes, CompressedBitmap};
    let (w, h) = (640u32, 480u32);
    let px = |x: u32, y: u32, k: u32| ((x * 7 + y * 13 + k * 31) ^ (x * y)) as u8;
    let cases: Vec<(&str, png::ColorType, png::BitDepth, Vec<u8>)> = vec![
        ("rgb", png::ColorType::Rgb, png::BitDepth::Eight, (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); [px(x, y, 0), px(x, y, 1), px(x, y, 2)] }).collect()),
        ("rgba", png::ColorType::Rgba, png::BitDepth::Eight, (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); [px(x, y, 0), px(x, y, 1), px(x, y, 2), (y % 256) as u8] }).collect()),
        ("gray", png::ColorType::Grayscale, png::BitDepth::Eight, (0..w * h).map(|i| px(i % w, i / w, 3)).collect()),
        ("graya", png::ColorType::GrayscaleAlpha, png::BitDepth::Eight, (0..w * h).flat_map(|i| [px(i % w, i / w, 4), (i % 256) as u8]).collect()),
        ("palette+trns", png::ColorType::Indexed, png::BitDepth::Eight, (0..w * h).map(|i| (i % 16) as u8).collect()),
        ("rgb16", png::ColorType::Rgb, png::BitDepth::Sixteen, (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); [px(x, y, 0), px(x, y, 5), px(x, y, 1), px(x, y, 6), px(x, y, 2), px(x, y, 7)] }).collect()),
    ];
    for (name, ct, bd, raw) in cases {
        let mut file = Vec::new();
        {
            let mut e = png::Encoder::new(&mut file, w, h);
            e.set_color(ct);
            e.set_depth(bd);
            if ct == png::ColorType::Indexed {
                e.set_palette((0..16u8).flat_map(|i| [i * 16, 255 - i * 16, i * 7]).collect::<Vec<u8>>());
                e.set_trns((0..16u8).map(|i| i * 17).collect::<Vec<u8>>());
            }
            let mut wr = e.write_header().unwrap();
            wr.write_image_data(&raw).unwrap();
        }
        // 1.48 (loader, whole decode)
        let bitmap = ruffle_render::utils::decode_define_bits_jpeg(&file, None).unwrap();
        let t148 = bitmap.format().supports_transparency();
        let want: Vec<Color> = bitmap.as_colors().map(Color::from).collect();
        // 1.49 (source kept, decoded at first use)
        let t149 = ruffle_render::utils::wiiflash_png_transparent(&file).unwrap();
        assert_eq!(t149, t148, "{name}: transparency");
        let src = CompressedBitmap::Jpeg { data: AssetBytes::Owned(file.clone()), alpha: None, width: w, height: h };
        let d: BitmapRawData<'static> = BitmapRawData::m118_new_from_source(w, h, t149, src);
        for y in 0..h {
            for x in 0..w {
                assert!(d.get_pixel32_raw(x, y) == want[(y * w + x) as usize], "{name}: pixel {x},{y}");
            }
        }
        println!("{name}: {} KiB file, transparent {t149}, {} pixels equal, bands {} KiB", file.len() >> 10, w * h, d.m123_band_bytes() >> 10);
    }
}
