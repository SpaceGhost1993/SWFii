//! WiiFlash Mission 146 (B1): PC-only census of AVM1 property/variable SITES (never compiled for the Wii).
//!
//! A site is one predecoded op (stream address, op index). For every GetMember-type lookup (`wiiflash_m109_get_member_tail`)
//! and every scope-chain `resolve` started while a site runs, the census records the receiver / the scope level where
//! the name is an own key, and that key's index in the map. It then asks what per-site caches could serve:
//! * same object as last time at this site (monomorphic in identity: an (object, index) cache would hit),
//! * same INDEX as last time but maybe another object (a "layout hint": index + key check would hit),
//! * not an own key (clip child / display property / prototype / absent: needs other cache kinds).
//! Switch: PC env WIIFLASH_M146_SITES. Report: `report()` (printed by the harness).
#![cfg(not(target_os = "rvl-ios"))]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(false);
#[inline(always)]
pub fn on() -> bool {
    ON.load(Relaxed)
}

#[derive(Default, Clone)]
struct Site {
    kind: u8,
    execs: u64,
    last_obj: usize,
    last_index: Option<usize>,
    objs_changed: u64,
    own: u64,
    own_same_obj_same_index: u64,
    own_same_index_other_obj: u64,
    own_other_index: u64,
    not_own: u64,
    level: [u64; 4],
}

thread_local! {
    static CUR: Cell<(usize, u32, u8)> = const { Cell::new((0, u32::MAX, 0)) };
    static SITES: RefCell<HashMap<(usize, u32, u8), Site>> = RefCell::new(HashMap::new());
}

/// The predecoded op about to run (stream address, op index, op kind).
#[inline]
pub fn enter(stream: usize, pc: u32, k: u8) {
    CUR.with(|c| c.set((stream, pc, k)));
}
#[inline]
pub fn leave() {
    CUR.with(|c| c.set((0, u32::MAX, 0)));
}

/// One lookup at the current site. `what`: 0 = GetMember, 1 = scope resolve. `own`: (object, index of the name as an
/// own key) at the receiver (GetMember) or at the first scope level that has it (resolve, `level`); None = not own.
pub fn record(what: u8, obj: usize, own: Option<usize>, level: usize) {
    let (s, pc, k) = CUR.with(|c| c.get());
    if pc == u32::MAX {
        return;
    }
    SITES.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry((s, pc, what)).or_default();
        e.kind = k;
        e.execs += 1;
        if e.execs > 1 && e.last_obj != obj {
            e.objs_changed += 1;
        }
        match own {
            Some(i) => {
                e.own += 1;
                e.level[level.min(3)] += 1;
                if e.execs > 1 && e.last_index == Some(i) {
                    if e.last_obj == obj {
                        e.own_same_obj_same_index += 1;
                    } else {
                        e.own_same_index_other_obj += 1;
                    }
                } else if e.execs > 1 {
                    e.own_other_index += 1;
                }
                e.last_index = Some(i);
            }
            None => {
                e.not_own += 1;
                e.last_index = None;
            }
        }
        e.last_obj = obj;
    });
}

pub fn report() -> String {
    SITES.with(|m| {
        let m = m.borrow();
        let mut out = String::new();
        for what in 0..2u8 {
            let sites: Vec<&Site> = m.iter().filter(|(k, _)| k.2 == what).map(|(_, v)| v).collect();
            let execs: u64 = sites.iter().map(|s| s.execs).sum();
            let sum = |f: &dyn Fn(&Site) -> u64| -> u64 { sites.iter().map(|s| f(s)).sum() };
            let mono = sum(&|s| if s.objs_changed == 0 { s.execs } else { 0 });
            let few = sum(&|s| if s.objs_changed * 10 <= s.execs { s.execs } else { 0 });
            let hot = sites.iter().filter(|s| s.execs >= 1000).count();
            let mut by_execs: Vec<u64> = sites.iter().map(|s| s.execs).collect();
            by_execs.sort_unstable_by(|a, b| b.cmp(a));
            let top = |n: usize| -> u64 { by_execs.iter().take(n).sum() };
            out += &format!(
                "m146 sites {}: sites {} (>=1000 runs: {}), lookups {} | top 100 sites {} %, top 500 {} %, top 1000 {} % | receiver identity: monomorphic sites {} % of lookups, <=10 % changes {} %, object changes {} | own key {} (level 0 {}, 1 {}, 2 {}, 3+ {}): same object+index {}, same index other object {}, other index {} | not own {}\n",
                if what == 0 { "GetMember" } else { "resolve" },
                sites.len(), hot, execs,
                pct(top(100), execs), pct(top(500), execs), pct(top(1000), execs),
                pct(mono, execs), pct(few, execs), sum(&|s| s.objs_changed),
                sum(&|s| s.own), sum(&|s| s.level[0]), sum(&|s| s.level[1]), sum(&|s| s.level[2]), sum(&|s| s.level[3]),
                sum(&|s| s.own_same_obj_same_index), sum(&|s| s.own_same_index_other_obj), sum(&|s| s.own_other_index),
                sum(&|s| s.not_own),
            );
            let mut kinds: HashMap<u8, u64> = HashMap::new();
            for s in &sites {
                *kinds.entry(s.kind).or_default() += s.execs;
            }
            let mut kv: Vec<(u8, u64)> = kinds.into_iter().collect();
            kv.sort_by(|a, b| b.1.cmp(&a.1));
            out += &format!("m146 sites {} by op kind: {}\n", if what == 0 { "GetMember" } else { "resolve" },
                kv.iter().map(|(k, n)| format!("{k:02x}:{n}")).collect::<Vec<_>>().join(" "));
        }
        out
    })
}

fn pct(a: u64, b: u64) -> u64 {
    if b == 0 { 0 } else { a * 100 / b }
}
