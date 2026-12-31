//! Mission 155.2 (F/G): a cell of a large picture (256 x 256 texels = one block of 256 KiB) whose texture was refused is
//! shown from smaller exact textures (64, 16 or 4 KiB each), made from the cell's own code (m142tile::Cold), instead of
//! from its low-resolution copy or not at all. Each piece carries one more texel on its inner sides, so a smoothed draw
//! reads the same neighbours as from the whole cell. The pieces belong to the code object: whatever replaces the code
//! (a write into the cell, the whole texture made after all) ends them, so they never show old pixels. m1552-off.txt.
use crate::m142tile::Cold;
use crate::texels::TexImage;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
/// [cells made as pieces, textures made for them, KiB of these, cells refused in every size, cells drawn from pieces,
/// updates of cells by changed rows refused, cells outside the screen left out]
pub static STATS: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];
/// Texture sizes tried, largest first.
pub const SIZES: [u32; 3] = [128, 64, 32];

pub fn line() -> String {
    let s = |i: usize| STATS[i].load(Relaxed);
    format!("M1552 cells in pieces {}: made {} ({} textures, {} KiB), refused {}, drawn {}; cell codes in bands {}; row updates refused {}; cells off screen left out {}", if ON.load(Relaxed) { "on" } else { "off" }, s(0), s(1), s(2), s(3), s(4), crate::m142tile::BANDED.load(Relaxed), s(5), s(6))
}

/// The range of cells of `all` ([i0, i1, j0, j1]) whose box under `m` reaches the screen (`dim` = its size, `view` =
/// [x scale, left edge]) or its margin `pad`; a term that is not finite or huge keeps every cell. None = none does.
pub fn seen(m: &[f32; 6], r: [u32; 4], ts: u32, all: [u32; 4], view: [f32; 2], dim: [f32; 2], pad: f32) -> Option<[u32; 4]> {
    let mut o: Option<[u32; 4]> = None;
    for j in all[2]..=all[3] {
        for i in all[0]..=all[1] {
            let (x0, x1) = (((i * ts).max(r[0]) - r[0]) as f32, ((i * ts + ts).min(r[2]) - r[0]) as f32);
            let (y0, y1) = (((j * ts).max(r[1]) - r[1]) as f32, ((j * ts + ts).min(r[3]) - r[1]) as f32);
            let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
            for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                let (sx, sy) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
                if !(sx.abs() <= 1.0e5 && sy.abs() <= 1.0e5) {
                    return Some(all);
                }
                let sx = (sx - view[1]) * view[0];
                b = [b[0].min(sx), b[1].min(sy), b[2].max(sx), b[3].max(sy)];
            }
            if b[2] + pad < 0.0 || b[0] - pad > dim[0] || b[3] + pad < 0.0 || b[1] - pad > dim[1] {
                continue;
            }
            o = Some(o.map_or([i, i, j, j], |a| [a[0].min(i), a[1].max(i), a[2].min(j), a[3].max(j)]));
        }
    }
    o
}

/// Piece `i` of a side of `n` texels, `pay` of them per piece: (first texel shown, texels shown, first texel stored,
/// texels stored).
pub fn span(i: u32, pay: u32, n: u32) -> (u32, u32, u32, u32) {
    let s = i * pay;
    let e = (s + pay).min(n);
    let (a, b) = (s.saturating_sub(1), (e + 1).min(n));
    (s, e - s, a, b - a)
}

/// The cell (`w` x `h` texels) as pieces, row by row, with their payload size; None = refused in every size.
pub fn make(cd: &Cold, w: u32, h: u32) -> Option<(u32, Vec<TexImage>)> {
    SIZES.iter().filter(|s| **s < w.max(h)).find_map(|s| make_size(cd, w, h, s - 2).map(|v| (s - 2, v)))
}

fn make_size(cd: &Cold, w: u32, h: u32, pay: u32) -> Option<Vec<TexImage>> {
    let (nx, ny) = (w.div_ceil(pay), h.div_ceil(pay));
    let mut out: Vec<TexImage> = Vec::new();
    out.try_reserve_exact((nx * ny) as usize).ok()?;
    let bw = w.next_multiple_of(4) / 4;
    let mut row: Vec<[u8; 4]> = Vec::new();
    row.try_reserve_exact((bw * 16) as usize).ok()?;
    row.resize((bw * 16) as usize, [0; 4]);
    for j in 0..ny {
        for i in 0..nx {
            out.push(TexImage::zeroed(span(i, pay, w).3, span(j, pay, h).3)?);
        }
    }
    for y in 0..h {
        if y % 4 == 0 {
            cd.block_row(y / 4, &mut row);
        }
        let j = y / pay;
        for jj in j.saturating_sub(1)..=(j + 1).min(ny - 1) {
            let (_, _, ay, sh) = span(jj, pay, h);
            if y < ay || y >= ay + sh {
                continue;
            }
            for i in 0..nx {
                let (_, _, ax, sw) = span(i, pay, w);
                let d = out[(jj * nx + i) as usize].data.as_mut_slice();
                for x in ax..ax + sw {
                    crate::s3dgx::tiled_put(d, sw, x - ax, y - ay, row[((x / 4) * 16 + (y % 4) * 4 + x % 4) as usize]);
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every texel of every piece, border included, is the cell's texel; the payloads cover the cell exactly once.
    #[test]
    fn m1552_pieces_hold_the_cell() {
        for (w, h) in [(256u32, 256u32), (180, 208), (256, 33), (37, 129), (129, 3)] {
            let px = |x: u32, y: u32| -> [u8; 4] {
                if (40..90).contains(&x) && y > 9 { [7, 8, 9, 255] } else { let v = x * 31 ^ y * 17; [v as u8, (v >> 3) as u8, x as u8, y as u8] }
            };
            let mut img = TexImage::zeroed(w, h).unwrap();
            for y in 0..h {
                for x in 0..w {
                    crate::s3dgx::tiled_put(img.data.as_mut_slice(), w, x, y, px(x, y));
                }
            }
            let cd = Cold::encode(img.data.as_slice(), w).unwrap();
            for s in SIZES {
                let pay = s - 2;
                let v = make_size(&cd, w, h, pay).unwrap();
                let (nx, ny) = (w.div_ceil(pay), h.div_ceil(pay));
                let mut seen = vec![0u8; (w * h) as usize];
                for j in 0..ny {
                    for i in 0..nx {
                        let ((x0, nw, ax, sw), (y0, nh, ay, sh)) = (span(i, pay, w), span(j, pay, h));
                        let t = &v[(j * nx + i) as usize];
                        assert!((t.w, t.h) == (sw, sh) && sw <= s && sh <= s);
                        for y in 0..sh {
                            for x in 0..sw {
                                assert_eq!(crate::texels::tiled_texel(t.data.as_slice(), sw, x, y), px(ax + x, ay + y), "{w}x{h} {s} ({i},{j}) {x},{y}");
                            }
                        }
                        for y in y0..y0 + nh {
                            for x in x0..x0 + nw {
                                seen[(y * w + x) as usize] += 1;
                            }
                        }
                    }
                }
                assert!(seen.iter().all(|n| *n == 1));
            }
        }
    }
}

#[cfg(test)]
mod seen_tests {
    use super::seen;
    #[test]
    fn m1552_seen_keeps_every_cell_on_screen() {
        let (r, all, dim) = ([0, 0, 2402, 1304], [0, 9, 0, 5], [640.0, 480.0]);
        let f = |m: [f32; 6]| seen(&m, r, 256, all, [1.0, 0.0], dim, 8.0);
        // Fancy Pants 2, cannon room: the picture at -1344,-702: x 1344..1984, y 702..1182 of it are on the screen
        assert_eq!(f([1.0, 0.0, 0.0, 1.0, -1344.0, -702.0]), Some([5, 7, 2, 4]));
        assert_eq!(f([1.0, 0.0, 0.0, 1.0, 5000.0, 0.0]), None);
        assert_eq!(f([1.0, 0.0, 0.0, 1.0, f32::NAN, 0.0]), Some(all));
        // any matrix: every cell with a point on the screen is inside the range
        let mut s = 7u32;
        let mut rnd = |n: f32| {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            ((s >> 8) as f32 / 16777216.0 * 2.0 - 1.0) * n
        };
        for _ in 0..300 {
            let m = [rnd(2.0), rnd(2.0), rnd(2.0), rnd(2.0), rnd(2500.0), rnd(2500.0)];
            let o = f(m);
            for y in (0..1304).step_by(16) {
                for x in (0..2402).step_by(16) {
                    let (sx, sy) = (m[0] * x as f32 + m[2] * y as f32 + m[4], m[1] * x as f32 + m[3] * y as f32 + m[5]);
                    if sx >= 0.0 && sx <= dim[0] && sy >= 0.0 && sy <= dim[1] {
                        let o = o.expect("a visible cell");
                        assert!(o[0] <= x / 256 && x / 256 <= o[1] && o[2] <= y / 256 && y / 256 <= o[3]);
                    }
                }
            }
        }
    }
}
