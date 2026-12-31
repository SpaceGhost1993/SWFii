//! Mission 154 (A2): which BitmapData.draw calls are slow, and why. A fixed table of the slowest draws of the current
//! loading episode; each entry holds the differences of counters that exist anyway, read once before and once after
//! the draw. No allocation, no text and no per-pixel work while a draw runs; the text is made when the episode ends
//! (session log, tester builds) or in an export. One thread (the player's) writes.
use crate::backend as gb;
use crate::soft::m152 as sm;
use ruffle_render::commands::{Command, CommandList};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(true);
/// Draws faster than this are only counted (us).
const MIN_US: u32 = 2000;
pub const TOP: usize = 6;
/// Triangles and lines that reached the rasteriser: [triangles set up, rejected by the corner test, lines, vertices transformed by whole-mesh box tests]
pub static RUN_N: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

const NC: usize = 24;
#[rustfmt::skip]
fn counters() -> [u32; NC] {
    let s = |i: usize| gb::M150_STREAM_US[i].load(Relaxed) as u32;
    let b = |i: usize| gb::m152_band::BANDS_N[i].load(Relaxed);
    let l = |a: &AtomicU32| a.load(Relaxed);
    let p = |i: usize| gb::m92_phase::US[i].load(Relaxed);
    [s(1), s(2), s(3), s(4), b(0), b(2), l(&sm::CELLS_N[0]), l(&sm::CELLS_N[1]),
        l(&RUN_N[0]), l(&RUN_N[1]), l(&RUN_N[2]), l(&sm::CULL_N[0]), l(&sm::CULL_N[1]), l(&sm::CULL_N[2]),
        l(&sm::SPAN_N[0]), l(&sm::SPAN_N[2]), l(&sm::SPAN_N[3]), l(&sm::TEX_N[0]), l(&sm::TEX_N[1]), l(&sm::TEX_N[2]),
        p(gb::m92_phase::REGEN), p(gb::m92_phase::REBUILD), p(gb::m92_phase::RECLAIM), l(&gb::M144_TILE_STATS[0])]
}
const LABEL: [&str; NC] = ["in us", "raster us", "out us", "encode us", "whole-bitmap windows", "windows", "cells kept", "cells uniform",
    "triangles set up", "corner rejects", "lines", "boxes tested", "groups of 4 skipped", "meshes without boxes",
    "flat triangles", "px copied", "px blended/masked", "textured triangles", "px textured", "px same texels",
    "shape rebuild us", "texture rebuild us", "reclaim us", "tiled"];

/// [us, target w<<16|h, region x0<<16|y0, region x1<<16|y1, commands: shapes, bitmaps, rects/lines, masks, blends, KiB before, KiB after] + source + counters
const NF: usize = 11;
const NS: usize = 8;
const N: usize = NF + NS + NC;
type Table = [[AtomicU32; N]; TOP];
static TABLE: Table = [const { [const { AtomicU32::new(0) }; N] }; TOP];
/// The table of the last finished loading episode (manual exports).
static LAST: Table = [const { [const { AtomicU32::new(0) }; N] }; TOP];
/// [draws, total us, slowest us] since `clear`
static SUM: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

fn census(c: &CommandList, n: &mut [u32; 5]) {
    for c in c.wiiflash_iter() {
        n[match c {
            Command::RenderShape { .. } => 0,
            Command::RenderBitmap { .. } | Command::RenderStage3D { .. } => 1,
            Command::PushMask | Command::ActivateMask | Command::DeactivateMask | Command::PopMask => 3,
            Command::Blend(l, _) => {
                census(l, n);
                4
            }
            _ => 2,
        }] += 1;
    }
}

pub struct Probe {
    t: std::time::Instant,
    c: [u32; NC],
    n: [u32; 5],
    at: [u32; 3],
    kib: u32,
}
fn avail() -> u32 {
    gb::m102s::AVAIL_KIB.load(Relaxed)
}
/// Before a draw; None = off.
pub fn begin(size: Option<(u32, u32)>, r: [u32; 4], commands: &CommandList) -> Option<Probe> {
    if !ON.load(Relaxed) {
        return None;
    }
    let mut n = [0; 5];
    census(commands, &mut n);
    let (w, h) = size.unwrap_or_default();
    let p = |a: u32, b: u32| a.min(0xFFFF) << 16 | b.min(0xFFFF);
    Some(Probe { t: std::time::Instant::now(), c: counters(), n, at: [p(w, h), p(r[0], r[1]), p(r[2], r[3])], kib: avail() })
}
pub fn end(p: Option<Probe>) {
    let Some(p) = p else { return };
    let us = p.t.elapsed().as_micros().min(u32::MAX as u128) as u32;
    SUM[0].fetch_add(1, Relaxed);
    SUM[1].fetch_add(us, Relaxed);
    SUM[2].fetch_max(us, Relaxed);
    #[cfg(not(target_os = "rvl-ios"))]
    if std::env::var_os("WIIFLASH_M154_LOG").is_some() {
        clear();
    }
    if us < MIN_US {
        return;
    }
    let slot = TABLE.iter().min_by_key(|e| e[0].load(Relaxed)).unwrap();
    if slot[0].load(Relaxed) >= us {
        return;
    }
    let now = counters();
    let put = |i: usize, v: u32| slot[i].store(v, Relaxed);
    put(0, us);
    (0..3).for_each(|i| put(1 + i, p.at[i]));
    (0..5).for_each(|i| put(4 + i, p.n[i]));
    put(9, p.kib);
    put(10, avail());
    (0..NS).for_each(|i| put(NF + i, ruffle_render::backend::WIIFLASH_M154_SRC[i].load(Relaxed)));
    (0..NC).for_each(|i| put(NF + NS + i, now[i].wrapping_sub(p.c[i])));
    #[cfg(not(target_os = "rvl-ios"))]
    if std::env::var_os("WIIFLASH_M154_LOG").is_some() {
        println!("m154 {}", lines(1, 0).concat()); // PC only: every slow draw
    }
}
/// A new episode.
pub fn clear() {
    TABLE.iter().for_each(|e| e[0].store(0, Relaxed));
    SUM.iter().for_each(|a| a.store(0, Relaxed));
}
/// An episode ended: keep its table for exports.
pub fn keep() {
    for (a, b) in TABLE.iter().flatten().zip(LAST.iter().flatten()) {
        b.store(a.load(Relaxed), Relaxed);
    }
}
/// The slowest draws since `clear`, slowest first, one text per draw; only draws of `min_us` or more.
pub fn lines(max: usize, min_us: u32) -> Vec<String> {
    texts(&TABLE, max, min_us)
}
/// The same for the last finished loading episode.
pub fn last_lines(max: usize) -> Vec<String> {
    texts(&LAST, max, 0)
}
fn texts(t: &Table, max: usize, min_us: u32) -> Vec<String> {
    let mut e: Vec<&[AtomicU32; N]> = t.iter().filter(|e| e[0].load(Relaxed) > min_us).collect();
    e.sort_by_key(|e| std::cmp::Reverse(e[0].load(Relaxed)));
    e.truncate(max);
    let k = e.len();
    e.into_iter().enumerate().map(|(i, e)| {
        let g = |i: usize| e[i].load(Relaxed);
        let (hi, lo) = (|v: u32| v >> 16, |v: u32| v & 0xFFFF);
        let s = |i: usize| g(NF + i);
        let f = |i: usize| f32::from_bits(s(i));
        let mut o = format!("draw {}/{k} | {:.3} s | source {} {} | target {}x{} area {},{}..{},{} | matrix {:.4} {:.4} {:.4} {:.4} {:.1} {:.1} | blend {}{}{}{} | commands: shapes {} bitmaps {} rects {} masks {} blends {} | obtainable {} -> {} KiB |",
            i + 1, g(0) as f32 / 1e6, ["?", "clip", "bitmap"][(s(0) & 3).min(2) as usize], s(1), hi(g(1)), lo(g(1)), hi(g(2)), lo(g(2)), hi(g(3)), lo(g(3)),
            f(2), f(3), f(4), f(5), f(6), f(7), s(0) >> 8 & 0xFF, if s(0) & 1 << 16 != 0 { " clip rect" } else { "" },
            if s(0) & 1 << 17 != 0 { " colour transform" } else { "" }, if s(0) & 1 << 18 != 0 { " smoothing" } else { "" },
            g(4), g(5), g(6), g(7), g(8), g(9), g(10));
        for i in 0..NC {
            let v = g(NF + NS + i);
            if v != 0 {
                o += &format!(" {} {v},", LABEL[i]);
            }
        }
        o
    }).collect()
}
pub fn line() -> String {
    format!("draw attribution {} (draws {}, {} ms, slowest {} ms)", ON.load(Relaxed) as u8, SUM[0].load(Relaxed), SUM[1].load(Relaxed) / 1000, SUM[2].load(Relaxed) / 1000)
}
