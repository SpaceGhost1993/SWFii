//! WiiFlash Mission 130 (A1): object census. DIAGNOSTIC builds only (feature `wiiflash_census`; never a release).
//!
//! After a full collection (`Player::wiiflash_m130_census`) every allocation on the GC arena's list is visited once
//! (gc-arena-profile `Mutation::wiiflash_walk`, collector asleep): per Rust type (count, allocation bytes = GC header +
//! value, sizes of the build that runs it: the Wii build reports PowerPC sizes), per AS3 class (instances, slots,
//! bound-method tables, dynamic maps), the type tags of every stored Value (slots, dense arrays, vectors, dynamic
//! properties) and the BitmapData pixel storage. Nothing is written to any object; no GC allocation is made. All tables
//! are bounded (types 256, classes 1024; the rest is summed in an "(other)" row).
use crate::avm2::{Class, Value};
use std::fmt::Write;

/// Value tags: undefined, null, bool, number, integer, string, object.
#[derive(Default, Clone, Copy)]
pub struct Tags(pub [u64; 7]);
impl Tags {
    #[inline]
    pub fn add(&mut self, v: &Value<'_>) {
        let i = match v {
            Value::Undefined => 0,
            Value::Null => 1,
            Value::Bool(_) => 2,
            Value::Number(_) => 3,
            Value::Integer(_) => 4,
            Value::String(_) => 5,
            Value::Object(_) => 6,
        };
        self.0[i] += 1;
    }
    fn total(&self) -> u64 {
        self.0.iter().sum()
    }
    fn text(&self) -> String {
        format!(
            "undefined {} null {} bool {} number {} integer {} string {} object {}",
            self.0[0], self.0[1], self.0[2], self.0[3], self.0[4], self.0[5], self.0[6]
        )
    }
}

pub struct ClassRow<'gc> {
    class: Option<Class<'gc>>,
    count: u64,
    gc_bytes: u64,
    slots: u64,
    bound: u64,
    dynamic: u64,
    kind: &'static str,
}

/// One object's ScriptObjectData facts (filled by `ScriptObjectData::m130_census`).
pub struct ObjFacts<'gc> {
    pub class: Class<'gc>,
    pub slots: usize,
    pub bound_alloc: bool,
    pub bound_len: usize,
    pub bound_cap: usize,
    pub dyn_alloc: bool,
    pub dyn_len: usize,
    pub dyn_cap: usize,
    pub proto_set: bool,
}

#[derive(Default)]
pub struct Census<'gc> {
    types: Vec<(&'static str, u64, u64)>,
    type_other: (u64, u64),
    classes: Vec<ClassRow<'gc>>,
    class_other: (u64, u64, u64),
    pub objects: u64,
    pub object_gc_bytes: u64,
    pub slots: u64,
    pub slot_tags: Tags,
    pub slot_hist: [u64; 8], // objects with 0, 1-2, 3-4, 5-8, 9-16, 17-32, 33-64, >64 slots
    pub bound_alloc: u64,
    pub bound_len: u64,
    pub bound_cap: u64,
    pub dyn_alloc: u64,
    pub dyn_len: u64,
    pub dyn_cap: u64,
    pub dyn_tags: Tags,
    pub proto_set: u64,
    pub arrays: u64,
    pub array_dense: u64,
    pub array_dense_len: u64,
    pub array_dense_cap: u64,
    pub array_holes: u64,
    pub array_sparse_len: u64,
    pub array_sparse_entries: u64,
    pub array_tags: Tags,
    pub vectors: u64,
    pub vector_len: u64,
    pub vector_cap: u64,
    pub vector_cap_bytes: u64,
    pub vectors_wide: u64,
    pub vector_tags: Tags,
    pub bitmaps: u64,
    pub bitmap_nominal: u64,
    pub bitmap_pixels: u64,
    pub bitmap_bands: u64,
    pub bitmap_handles: u64,
    pub bitmap_gpu_src: u64,
    pub bitmap_lib_src: u64,
    pub bitmap_big: Vec<(u32, u32, u64, u64, bool, u8)>, // w, h, pixel bytes, band bytes, handle, source kind
    /// stored pixels (pixel vectors + made bands): [pixels, rows, rows of one colour, rows equal to the row above,
    /// RLE runs (equal neighbours), fully transparent pixels]
    pub bitmap_cx: [u64; 6],
    pub functions: u64,
    pub pmaps: u64,
    pub vt_count: u64,
    pub vt_slots: u64,
    pub vt_slot_bytes: u64,
    pub vt_methods: u64,
    pub vt_method_bytes: u64,
    pub vt_meta_cap: u64,
    pub vt_meta_bytes: u64,
    pub pmap_names: u64,
    pub pmap_cap: u64,
    pub pmap_bytes: u64,
    pub pmap_spilled: u64,
    pub walked: u64,
    pub walked_bytes: u64,
}

impl<'gc> Census<'gc> {
    fn add_type(&mut self, name: &'static str, bytes: usize) {
        if let Some(r) = self.types.iter_mut().find(|r| std::ptr::eq(r.0, name) || r.0 == name) {
            r.1 += 1;
            r.2 += bytes as u64;
        } else if self.types.len() < 256 {
            self.types.push((name, 1, bytes as u64));
        } else {
            self.type_other.0 += 1;
            self.type_other.1 += bytes as u64;
        }
    }

    /// Records one AS3 object (any `*ObjectData` type; `kind` = the Rust type's last path segment).
    pub fn object(&mut self, f: ObjFacts<'gc>, gc_bytes: usize, kind: &'static str) {
        self.objects += 1;
        self.object_gc_bytes += gc_bytes as u64;
        self.slots += f.slots as u64;
        let b = match f.slots {
            0 => 0,
            1..=2 => 1,
            3..=4 => 2,
            5..=8 => 3,
            9..=16 => 4,
            17..=32 => 5,
            33..=64 => 6,
            _ => 7,
        };
        self.slot_hist[b] += 1;
        if f.bound_alloc {
            self.bound_alloc += 1;
            self.bound_len += f.bound_len as u64;
            self.bound_cap += f.bound_cap as u64;
        }
        if f.dyn_alloc {
            self.dyn_alloc += 1;
            self.dyn_len += f.dyn_len as u64;
            self.dyn_cap += f.dyn_cap as u64;
        }
        if f.proto_set {
            self.proto_set += 1;
        }
        let key = Some(f.class);
        if let Some(r) = self
            .classes
            .iter_mut()
            .find(|r| r.class.map(|c| Class::ptr_eq_m130(c, f.class)).unwrap_or(false) && r.kind == kind)
        {
            r.count += 1;
            r.gc_bytes += gc_bytes as u64;
            r.slots += f.slots as u64;
            r.bound += f.bound_alloc as u64;
            r.dynamic += f.dyn_alloc as u64;
        } else if self.classes.len() < 1024 {
            self.classes.push(ClassRow {
                class: key,
                count: 1,
                gc_bytes: gc_bytes as u64,
                slots: f.slots as u64,
                bound: f.bound_alloc as u64,
                dynamic: f.dyn_alloc as u64,
                kind,
            });
        } else {
            self.class_other.0 += 1;
            self.class_other.1 += gc_bytes as u64;
            self.class_other.2 += f.slots as u64;
        }
    }

    fn report(&self, label: &str, value_size: usize, slot_size: usize) -> String {
        let mut s = String::with_capacity(24 * 1024);
        let _ = writeln!(
            s,
            "M130 census {label}: GC allocations {} = {} bytes (header + value; sizes of THIS build: Value {} B, slot {} B, pointer {} B)",
            self.walked,
            self.walked_bytes,
            value_size,
            slot_size,
            std::mem::size_of::<usize>()
        );
        let _ = writeln!(
            s,
            "objects: {} AS3 objects, {} bytes of GC allocations; slots {} ({} bytes of slot storage); tags: {}",
            self.objects,
            self.object_gc_bytes,
            self.slots,
            self.slots * slot_size as u64,
            self.slot_tags.text()
        );
        let _ = writeln!(
            s,
            "slot histogram (objects with 0 / 1-2 / 3-4 / 5-8 / 9-16 / 17-32 / 33-64 / >64 slots): {:?}",
            self.slot_hist
        );
        let _ = writeln!(
            s,
            "bound-method tables: {} allocated, {} entries, capacity {}; dynamic maps: {} allocated, {} entries, capacity {}; tags: {}; proto set {}",
            self.bound_alloc,
            self.bound_len,
            self.bound_cap,
            self.dyn_alloc,
            self.dyn_len,
            self.dyn_cap,
            self.dyn_tags.text(),
            self.proto_set
        );
        let _ = writeln!(
            s,
            "arrays: {} ({} dense: length {} capacity {} holes {}; sparse length {} entries {}); element tags: {}",
            self.arrays,
            self.array_dense,
            self.array_dense_len,
            self.array_dense_cap,
            self.array_holes,
            self.array_sparse_len,
            self.array_sparse_entries,
            self.array_tags.text()
        );
        let _ = writeln!(
            s,
            "vectors: {} (length {} capacity {}, element store bytes {}, stores in the plain 16-byte form {}); element tags: {}",
            self.vectors,
            self.vector_len,
            self.vector_cap,
            self.vector_cap_bytes,
            self.vectors_wide,
            self.vector_tags.text()
        );
        let total_values = self.slot_tags.total() + self.dyn_tags.total() + self.array_tags.total() + self.vector_tags.total();
        let _ = writeln!(
            s,
            "stored Values (slots + dynamic + dense arrays + vectors): {} = {} bytes at {} B each; capacity bytes (slots + array cap + vector cap) {}",
            total_values,
            total_values * value_size as u64,
            value_size,
            (self.slots + self.array_dense_cap + self.vector_cap) * value_size as u64
        );
        let _ = writeln!(
            s,
            "bitmaps: {} BitmapData, nominal {} bytes (w*h*4), CPU pixel vectors {} bytes, bands {} bytes, GPU handles {}, GPU-held sources {}, library sources {}",
            self.bitmaps,
            self.bitmap_nominal,
            self.bitmap_pixels,
            self.bitmap_bands,
            self.bitmap_handles,
            self.bitmap_gpu_src,
            self.bitmap_lib_src
        );
        let x = self.bitmap_cx;
        let _ = writeln!(
            s,
            "bitmap content: stored pixels {} ({} bytes) in {} rows; rows of one colour {}; rows equal to the row above {}; RLE runs {} (~{} bytes at 8 B/run); fully transparent pixels {}",
            x[0], x[0] * 4, x[1], x[2], x[3], x[4], x[4] * 8, x[5]
        );
        let mut big = self.bitmap_big.clone();
        big.sort_by(|a, b| (b.2 + b.3).cmp(&(a.2 + a.3)));
        for (w, h, px, bands, handle, src) in big.iter().take(40) {
            let _ = writeln!(s, "bitmap: {w}x{h} pixels {px} bands {bands} handle {handle} source {src}");
        }
        let _ = writeln!(s, "functions (FunctionObjectData): {}", self.functions);
        let _ = writeln!(
            s,
            "property maps (vtable trait maps): {} maps, {} names, capacity {}, table bytes ~{} (capacity x (entry + 1 control byte)), spilled namespace lists {}",
            self.pmaps, self.pmap_names, self.pmap_cap, self.pmap_bytes, self.pmap_spilled
        );
        let _ = writeln!(
            s,
            "vtables: {} (GC part listed as VTableData); slot tables {} entries = {} bytes; method tables {} entries = {} bytes; metadata tables capacity {} = ~{} bytes",
            self.vt_count, self.vt_slots, self.vt_slot_bytes, self.vt_methods, self.vt_method_bytes, self.vt_meta_cap, self.vt_meta_bytes
        );
        let mut t = self.types.clone();
        t.sort_by(|a, b| b.2.cmp(&a.2));
        for (n, c, b) in t.iter() {
            let _ = writeln!(s, "gc-type: {c:>8} {b:>10} {n}");
        }
        if self.type_other.0 > 0 {
            let _ = writeln!(s, "gc-type: {:>8} {:>10} (other types)", self.type_other.0, self.type_other.1);
        }
        let mut idx: Vec<usize> = (0..self.classes.len()).collect();
        idx.sort_by(|&a, &b| {
            let ka = self.classes[a].gc_bytes + self.classes[a].slots * slot_size as u64;
            let kb = self.classes[b].gc_bytes + self.classes[b].slots * slot_size as u64;
            kb.cmp(&ka)
        });
        for &i in idx.iter().take(150) {
            let r = &self.classes[i];
            let name = match r.class {
                Some(c) => {
                    let q = c.name();
                    format!("{}::{}", q.namespace().as_uri_opt().map(|u| u.to_string()).unwrap_or_default(), q.local_name())
                }
                None => "?".into(),
            };
            let _ = writeln!(
                s,
                "as3-class: {:>7} objects {:>9} gc bytes {:>8} slots {:>6} bound {:>6} dynamic  {} [{}]",
                r.count, r.gc_bytes, r.slots, r.bound, r.dynamic, name, r.kind
            );
        }
        if self.class_other.0 > 0 {
            let _ = writeln!(
                s,
                "as3-class: {:>7} objects {:>9} gc bytes {:>8} slots (classes beyond the table)",
                self.class_other.0, self.class_other.1, self.class_other.2
            );
        }
        s
    }
}

/// Walks the arena (collector must be asleep) and returns the census text.
pub fn run<'gc>(mc: &gc_arena::Mutation<'gc>, label: &str) -> String {
    use crate::avm2::object::m130_census_visit;
    let mut c: Census<'gc> = Census::default();
    let ok = mc.wiiflash_walk(&mut |name, ptr, size| {
        c.walked += 1;
        c.walked_bytes += size as u64;
        c.add_type(name, size);
        // SAFETY: the collector sleeps (checked by wiiflash_walk), so every listed value is alive and nothing it points
        // to has been freed; the visitors only read, through the exact Rust type the allocation was made with.
        unsafe { m130_census_visit(&mut c, name, ptr, size) };
        unsafe { crate::bitmap::bitmap_data::m130_census_visit(&mut c, name, ptr) };
    });
    if !ok {
        return format!("M130 census {label}: not taken (collector not asleep)\n");
    }
    c.report(label, std::mem::size_of::<Value<'static>>(), crate::avm2::object::m130_slot_size())
}
