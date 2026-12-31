use crate::avm2::object::BitmapDataObject;
use crate::context::RenderContext;
use crate::display_object::{BoundsMode, DisplayObject, DisplayObjectWeak, TDisplayObject};
use bitflags::bitflags;
use gc_arena::lock::GcRefLock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::{
    Bitmap, BitmapFormat, BitmapHandle, PixelRegion, PixelSnapping, SyncHandle,
};
use ruffle_wstr::WStr;
use std::cell::Ref;
use std::sync::atomic::Ordering::Relaxed as M114R;

/// Mission 114 (O2): BitmapData pixel buffers made on first use (see `BitmapRawData::px`). Off = Mission 113 (buffer made
/// in the constructor). Counters: [bitmaps made without a buffer, their KiB, buffers made later, their KiB,
/// whole-bitmap fills that dropped a buffer, KiB dropped, temporary uniform images for texture registration, their KiB].
pub static WIIFLASH_M114_LAZY_FILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 125 (G5): a bitmap whose buffer was made again from a whole-bitmap fill twice in a row (filled, then
/// written: Canabalt's canvas every frame) keeps its buffer and the next whole fills write it in place (same pixels; no
/// free + malloc + fill of the whole buffer each time). A fill that finds the buffer unwritten since the last in-place
/// fill drops it as Mission 114 does (idle bitmaps keep no buffer). Switch m125-refill-off.txt (= Mission 114).
pub static WIIFLASH_M125_REFILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 125 (G5): [whole fills done in place, buffer KiB not made again by them, buffers dropped after an idle fill]
pub static WIIFLASH_M125_REFILL_STATS: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
const M125_UNWRITTEN: u8 = 0x80;
pub static WIIFLASH_M114_LAZY_STATS: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];
#[inline(never)]
#[cold]
fn m114_count(i: usize, bytes: usize) {
    WIIFLASH_M114_LAZY_STATS[i].fetch_add(1, M114R);
    WIIFLASH_M114_LAZY_STATS[i + 1].fetch_add((bytes >> 10) as u32, M114R);
}
/// Mission 115 (O1): a never-written BitmapData buffer is registered / updated through the backend's row interface from
/// ONE row of its fill colour (no whole-bitmap temporary: FPA2 FATAL B was a 7,925,760 B temporary on a fragmented
/// heap). Off (m115-mem-off.txt) = Mission 114 (temporary uniform image). Counters: [registrations by rows, their KiB
/// saved, updates by rows, their KiB saved].
pub static WIIFLASH_M115_UNIFORM_ROWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static WIIFLASH_M115_ROWS_STATS: [std::sync::atomic::AtomicU32; 4] = [const { std::sync::atomic::AtomicU32::new(0) }; 4];

/// Mission 118 (R6): a BitmapData made from a library bitmap (an embedded image class) keeps that image's compressed
/// bytes as its source instead of decoding it in the constructor: the pixels are decoded on first use, and while they
/// were never written they may be dropped again (`m118_evict`, oldest decode first, above M118_KEEP_BYTES of such
/// pixels) and decoded again later from the same bytes (same decoder = same pixels). A texture for one that is only
/// drawn is made from a temporary decode (no kept pixels). Any write first makes the pixels and ends the source link.
/// Off (m118-bitmapdata-off.txt) = decoded in the constructor, as before.
/// Counters: [made from a source, their KiB, decodes kept, their KiB, temporary decodes for textures, their KiB,
/// evictions, evicted KiB, decode failures].
pub static WIIFLASH_M118_SYMBOL_LAZY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static WIIFLASH_M118_STATS: [std::sync::atomic::AtomicU32; 9] = [const { std::sync::atomic::AtomicU32::new(0) }; 9];
pub const M118_KEEP_BYTES: usize = 4 * 1024 * 1024;
/// [source links ended by a write, eviction passes, held entries not clean, held entries busy, live list entries,
/// most entries holding pixels, most KiB held, entries holding pixels at the last pass]
/// Mission 118: Stage3D texture uploads of never-written library images decode into a temporary (m118_with_rgba).
pub static WIIFLASH_M118_TEXUPLOAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 119 (G2): an opaque (RGB) decode goes to the Stage3D texture as RGB rows (3 bytes per texel; the texture
/// backend tells them apart by length) instead of an RGBA copy. m119-texmem-off.txt clears it.
pub static WIIFLASH_M119_TEXRGB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 118: texture uploads that handed an RGBA decode over without the Color copy.
pub static WIIFLASH_M118_TEXUP_DIRECT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 122 (F): BitmapData pixels decoded row by row from a JPEG library image (ruffle_render
/// WIIFLASH_M122_JPEG_ROWS).
pub static WIIFLASH_M122_JPEG_ROW_DECODES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 123 (D2/E3, streambitmap): the pixels of a never-written library image are decoded once into row bands
/// (separate allocations of about WIIFLASH_M123_BAND_BYTES each) instead of one contiguous Vec<Color>, for the readers
/// that can work row by row: copyPixels / merge-free copies from it, getPixel/getPixel32, and registering or updating
/// its texture. A contiguous buffer is still made for every other use (and before any write), from the bands (a copy,
/// no second decode). m123-streambitmap-off.txt clears it (= M122).
pub static WIIFLASH_M123_BANDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 123 (E2): bytes per band (rows per band = max(1, this / (width * 4))).
pub static WIIFLASH_M123_BAND_BYTES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(32 * 1024);
/// [band sets made, bands made, KiB in band sets made, contiguous buffers made from bands, rows read by copies, pixel
/// reads, band sets dropped (write / eviction / dispose), band sets refused (a band allocation failed)]
pub static WIIFLASH_M123_BAND_STATS: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];

/// Mission 123 (E, writebands): a BitmapData of at least WIIFLASH_M123_WBANDS_MIN bytes that has no pixel buffer
/// (never written: one fill colour, or a library image) and is written by copyPixels keeps its pixels in row bands
/// (made in the fill colour, or the library image's bands) instead of making one contiguous buffer; its texture is
/// registered/updated from the bands. Any other write or reader makes the contiguous buffer from the bands, as
/// before. m123-writebands-off.txt clears it.
pub static WIIFLASH_M123_WBANDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub const WIIFLASH_M123_WBANDS_MIN: usize = 256 * 1024;
/// Mission 148 (A2, switch m148-off.txt / m148-bandwrite-off.txt): large BitmapData pixels stay in row bands for
/// every per-pixel and per-row write (setPixel, fillRect, colorTransform, threshold, scroll, merge, paletteMap,
/// copyChannel, noise, setPixels/setVector, floodFill, pixelDissolve, copyPixels within one bitmap) and for reads of
/// never-written pixels (copyPixels/compare sources): before M148 the first such write made the whole contiguous
/// buffer (w * h * 4 bytes in ONE block, 2880x1501 = 16.49 MiB, infallible) from the bands and dropped them. Below
/// WIIFLASH_M123_WBANDS_MIN (256 KiB) bitmaps keep the contiguous buffer, as before.
pub static WIIFLASH_M148_BANDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 149 (E1): floodFill allocates fallibly and undoes a refused fill (m149-off.txt = M148's fill).
pub static WIIFLASH_M149_FILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 149 (B1/B2): large loaded PNG/GIF images keep their file bytes as the image source (as M148's JPEGs).
pub static WIIFLASH_M149_IMG_SRC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 149 (B1/B2): loaded PNG/GIF images kept as source.
pub static WIIFLASH_M149_IMG_SRC_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 149 (C): Stage3D uploads of banded bitmaps staged in a temporary fallible buffer (not a kept pixel buffer).
pub static WIIFLASH_M149_S3D_STAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 149 (C): [uploads staged from bands, KiB staged, staging refused (upload skipped, counted)]
pub static WIIFLASH_M149_S3D_STATS: [std::sync::atomic::AtomicU32; 3] = [const { std::sync::atomic::AtomicU32::new(0) }; 3];
/// Mission 149 (B3): large JPEGs with a separate alpha channel are decoded into bands by the row stream (alpha streamed).
pub static WIIFLASH_M149_JPEG_ALPHA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Mission 149 (B3): band sets of JPEG+alpha images decoded by the stream.
pub static WIIFLASH_M149_JPEG_ALPHA_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mission 149 (E1): flood fills refused for memory (bitmap restored, nothing written).
pub static WIIFLASH_M149_FILL_REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cold]
pub fn m149_fill_refused() {
    WIIFLASH_M149_FILL_REFUSED.fetch_add(1, M114R);
    WIIFLASH_M148_STATS[3].fetch_add(1, M114R);
}
/// Mission 148: [band rows prepared for writes, whole buffers avoided (bitmaps that would have made one), never-written bitmaps
/// read as fill bands, operations refused before any write (no memory for the rows), self-copies by rows,
/// compare results built in bands, whole buffers still made from bands (KiB)]
pub static WIIFLASH_M148_STATS: [std::sync::atomic::AtomicU32; 11] = [const { std::sync::atomic::AtomicU32::new(0) }; 11];
#[inline]
pub fn m148_on() -> bool {
    WIIFLASH_M148_BANDS.load(M114R) && WIIFLASH_M123_WBANDS.load(M114R) && WIIFLASH_M123_BANDS.load(M114R)
}
/// Mission 148: the M148 line part of the BitmapData counters.
pub fn wiiflash_m148_line() -> String {
    let c = |i: usize| WIIFLASH_M148_STATS[i].load(M114R);
    format!(
        "bitmapdata bands {}: band rows prepared for writes {}, whole buffers avoided {}, never-written read as bands {}, operations refused (no memory, nothing written) {}, self-copies by rows {}, compare results in bands {}, whole buffers still made from bands {} KiB, unwritten bands given back after a refusal {}, AVM1 loadBitmap images kept as library source {}, loaded JPEGs kept as source {}, JPEG band sets decoded by the stream (no component planes) {}",
        if m148_on() { "on" } else { "off" }, c(0), c(1), c(2), c(3), c(4), c(5), c(6), c(7), c(8), c(9), c(10)
    )
}
/// [written band sets made (fill colour), library band sets that became written, rows written in bands, texture
/// updates from bands, contiguous buffers made from written bands]
pub static WIIFLASH_M123_WBAND_STATS: [std::sync::atomic::AtomicU32; 5] = [const { std::sync::atomic::AtomicU32::new(0) }; 5];

/// Mission 125 (G, lazybands): written band sets made from a fill colour start with EMPTY bands (no memory); an empty
/// band reads as the fill colour (one shared row) and is made, in the fill colour, when a row in it is first written.
/// m125-lazybands-off.txt = Mission 123/124 (every band made at once).
pub static WIIFLASH_M125_LAZYBANDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// [lazy band sets made, bands made on a write, KiB in bands made on a write, KiB not made at set creation, copy rows
/// into a not-made band that would not change a pixel (skipped: the band stays unmade)]
pub static WIIFLASH_M125_LAZYBAND_STATS: [std::sync::atomic::AtomicU32; 5] = [const { std::sync::atomic::AtomicU32::new(0) }; 5];

/// Mission 123: decoded pixels in row bands. Band k holds rows k*rows .. min(h, (k+1)*rows), row-major.
/// Mission 125: an empty band (only in sets made by `lazy`) = every pixel of its rows is `fill_row[0]`.
/// Mission 131 (D1): a band, shared between copies until one of them writes it (None: a lazy band, see `lazy`).
type M131Band = Option<std::rc::Rc<Box<[Color]>>>;
/// Mission 131 (D1): [band sets cloned, band bytes shared by those clones (KiB), shared bands copied on write, their
/// KiB]. Switch: m131-cow-off.txt (WIIFLASH_M131_COW false = a clone copies every band, as before).
pub static WIIFLASH_M131_COW_STATS: [std::sync::atomic::AtomicU32; 6] = [const { std::sync::atomic::AtomicU32::new(0) }; 6];
pub static WIIFLASH_M131_COW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub struct M123Bands {
    rows: u32,
    /// Mission 149 (D1): ceil(2^32 / rows) when that gives the exact band of every row (rows >= 2 and height * rows <
    /// 2^32), else 0 (plain division). Broadway's divwu costs ~19+ cycles per pixel access; mulhwu a few.
    inv: u32,
    width: u32,
    bands: Vec<M131Band>,
    /// Mission 125: rows in the image, and one row of the fill colour (empty for sets made by `build`)
    height: u32,
    fill_row: Box<[Color]>,
}
impl Clone for M123Bands {
    /// Mission 131 (D1): shares the bands (copy on write), or copies them all with the switch off.
    fn clone(&self) -> Self {
        let cow = WIIFLASH_M131_COW.load(M114R);
        let bands = if cow {
            WIIFLASH_M131_COW_STATS[0].fetch_add(1, M114R);
            WIIFLASH_M131_COW_STATS[1].fetch_add((self.bytes() >> 10) as u32, M114R);
            self.bands.clone()
        } else {
            self.bands.iter().map(|b| b.as_ref().map(|b| std::rc::Rc::new(Box::<[Color]>::clone(b)))).collect()
        };
        Self { rows: self.rows, inv: self.inv, width: self.width, bands, height: self.height, fill_row: self.fill_row.clone() }
    }
}
impl M123Bands {
    /// Mission 149 (D1): the reciprocal `band_of` uses, 0 = divide.
    fn inv_for(rows: u32, height: u32) -> u32 {
        if rows < 2 || (height as u64) * (rows as u64) >= 1 << 32 {
            return 0;
        }
        (((1u64 << 32) + rows as u64 - 1) / rows as u64) as u32
    }
    /// Mission 149 (D1): (band, offset of row `y` in it). Exact: y = q * rows + r, y * inv / 2^32 = q + r / rows +
    /// y * e / (rows * 2^32) with e = inv * rows - 2^32 < rows, and y * e < height * rows < 2^32, so the floor is q.
    #[inline(always)]
    fn band_of(&self, y: u32) -> (usize, usize) {
        let k = if self.inv != 0 { ((y as u64 * self.inv as u64) >> 32) as u32 } else { y / self.rows };
        (k as usize, ((y - k * self.rows) * self.width) as usize)
    }
    #[inline]
    pub fn row(&self, y: u32) -> &[Color] {
        let (k, o) = self.band_of(y);
        let Some(b) = &self.bands[k] else {
            return &self.fill_row[..self.width as usize];
        };
        &b[o..o + self.width as usize]
    }
    /// Mission 149 (D1): inline fast path (band made, not shared: three loads and a multiply); making a lazy band or
    /// unsharing a shared one is out of line, as before (same pixels, same allocations).
    #[inline]
    pub fn row_mut(&mut self, y: u32) -> &mut [Color] {
        let (k, o) = self.band_of(y);
        let w = self.width as usize;
        let own = matches!(&self.bands[k], Some(rc) if std::rc::Rc::strong_count(rc) == 1 && std::rc::Rc::weak_count(rc) == 0);
        if !own {
            self.m149_own_band(k);
        }
        let Some(rc) = self.bands[k].as_mut() else { unreachable!() };
        // No unsafe code: the band has one owner now, so get_mut always succeeds (make_mut would not copy either).
        let b = std::rc::Rc::get_mut(rc).expect("Mission 149 own band");
        &mut b[o..o + w]
    }
    /// Mission 149 (D1): the band `k` is made (lazy set) and given its own copy when shared (M131 copy on write).
    #[cold]
    #[inline(never)]
    fn m149_own_band(&mut self, k: usize) {
        if self.bands[k].is_none() {
            self.make_band(k);
        }
        let Some(rc) = self.bands[k].as_mut() else { unreachable!() };
        if std::rc::Rc::strong_count(rc) > 1 || std::rc::Rc::weak_count(rc) > 0 {
            Self::m131_unshare(rc);
        }
    }
    /// Mission 139 (B2): makes, fallibly, every band holding rows `y0..y1` (lazy bands in the fill colour) and gives
    /// shared bands their own copy, so that `row_mut` on those rows allocates nothing. false = refused (the bands made
    /// so far stay: they hold the same pixels as before).
    pub fn m139_prepare_rows(&mut self, y0: u32, y1: u32) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if y1 <= y0 || self.bands.is_empty() {
            return true;
        }
        let k1 = (((y1 - 1) / self.rows) as usize).min(self.bands.len() - 1);
        for k in (y0 / self.rows) as usize..=k1 {
            let first = k as u32 * self.rows;
            let n = (self.rows.min(self.height - first) * self.width) as usize;
            let made: Option<Vec<Color>> = match &self.bands[k] {
                None => {
                    let Some(&fill) = self.fill_row.first() else { return false };
                    let mut v: Vec<Color> = Vec::new();
                    let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                    if v.try_reserve_exact(n).is_err() {
                        crate::wiiflash_m139::PREP[3].fetch_add(1, Relaxed);
                        self.m148_give_back((y0 / self.rows) as usize, k);
                        return false;
                    }
                    v.resize(n, fill);
                    WIIFLASH_M125_LAZYBAND_STATS[1].fetch_add(1, M114R);
                    WIIFLASH_M125_LAZYBAND_STATS[2].fetch_add((n * 4 >> 10) as u32, M114R);
                    Some(v)
                }
                Some(rc) if std::rc::Rc::strong_count(rc) > 1 => {
                    let mut v: Vec<Color> = Vec::new();
                    let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                    if v.try_reserve_exact(rc.len()).is_err() {
                        crate::wiiflash_m139::PREP[3].fetch_add(1, Relaxed);
                        self.m148_give_back((y0 / self.rows) as usize, k);
                        return false;
                    }
                    v.extend_from_slice(rc);
                    WIIFLASH_M131_COW_STATS[2].fetch_add(1, M114R);
                    WIIFLASH_M131_COW_STATS[3].fetch_add((rc.len() * 4 >> 10) as u32, M114R);
                    Some(v)
                }
                Some(_) => None,
            };
            if let Some(v) = made {
                crate::wiiflash_m139::PREP[2].fetch_add(1, Relaxed);
                self.bands[k] = Some(std::rc::Rc::new(v.into_boxed_slice()));
            }
        }
        true
    }
    /// Mission 131 (D1): the first write to a shared band: this set gets its own copy (an allocation failure ends
    /// like any other one).
    #[cold]
    #[inline(never)]
    /// Mission 148: a refused preparation gives back what it took. Bands k0..k1 that hold nothing but the fill colour
    /// (made by this preparation, never written) go back to the lazy state (None = the fill colour: the same pixels), so
    /// a refused operation leaves the heap as it found it and not exhausted. Failure path only; M148 off = 1.47.
    fn m148_give_back(&mut self, k0: usize, k1: usize) {
        if !m148_on() {
            return;
        }
        let Some(&fill) = self.fill_row.first() else { return };
        let mut n = 0u32;
        for k in k0..k1.min(self.bands.len()) {
            let only_fill = matches!(&self.bands[k], Some(rc) if std::rc::Rc::strong_count(rc) == 1 && rc.iter().all(|&c| c == fill));
            if only_fill {
                self.bands[k] = None;
                n += 1;
            }
        }
        WIIFLASH_M148_STATS[7].fetch_add(n, M114R);
    }

    fn m131_unshare(rc: &mut std::rc::Rc<Box<[Color]>>) {
        let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
        WIIFLASH_M131_COW_STATS[2].fetch_add(1, M114R);
        WIIFLASH_M131_COW_STATS[3].fetch_add((rc.len() * 4 >> 10) as u32, M114R);
        *rc = std::rc::Rc::new(Box::<[Color]>::clone(rc));
    }
    /// Mission 131 (D1b): band `kd` of this set becomes band `ks` of `src` (shared, copy on write). Only when both
    /// sets have the same width and band height, the source band is made, and both bands hold the same rows count.
    fn m131_share_from(&mut self, kd: usize, src: &M123Bands, ks: usize) -> bool {
        if !WIIFLASH_M131_COW.load(M114R) || self.width != src.width || self.rows != src.rows {
            return false;
        }
        let Some(Some(b)) = src.bands.get(ks) else { return false };
        if kd >= self.bands.len() {
            return false;
        }
        let first = kd as u32 * self.rows;
        if (self.rows.min(self.height - first) * self.width) as usize != b.len() {
            return false;
        }
        WIIFLASH_M131_COW_STATS[4].fetch_add(1, M114R);
        WIIFLASH_M131_COW_STATS[5].fetch_add((b.len() * 4 >> 10) as u32, M114R);
        self.bands[kd] = Some(std::rc::Rc::clone(b));
        true
    }
    /// Mission 131 (D1): bytes of this set's bands divided among the sets sharing each band (census).
    pub fn m131_unique_bytes(&self) -> usize {
        self.bands.iter().flatten().map(|b| b.len() * 4 / std::rc::Rc::strong_count(b)).sum::<usize>() + self.fill_row.len() * 4
    }
    /// Mission 125: band k of a lazy set, in the fill colour (an allocation failure ends like any other one).
    #[cold]
    #[inline(never)]
    fn make_band(&mut self, k: usize) {
        let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
        let first = k as u32 * self.rows;
        let n = (self.rows.min(self.height - first) * self.width) as usize;
        self.bands[k] = Some(std::rc::Rc::new(vec![self.fill_row[0]; n].into_boxed_slice()));
        WIIFLASH_M125_LAZYBAND_STATS[1].fetch_add(1, M114R);
        WIIFLASH_M125_LAZYBAND_STATS[2].fetch_add((n * 4 >> 10) as u32, M114R);
    }
    /// Mission 125: a set whose every pixel is `fill`, with no band made yet (None: a refused allocation or no pixels).
    pub fn lazy(width: u32, height: u32, band_bytes: u32, fill: Color) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let rows = Self::rows_for(width, band_bytes);
        let nb = height.div_ceil(rows) as usize;
        let mut bands: Vec<M131Band> = Vec::new();
        let mut fill_row: Vec<Color> = Vec::new();
        if bands.try_reserve_exact(nb).is_err() || fill_row.try_reserve_exact(width as usize).is_err() {
            return None;
        }
        bands.resize_with(nb, || None);
        fill_row.resize(width as usize, fill);
        WIIFLASH_M125_LAZYBAND_STATS[0].fetch_add(1, M114R);
        WIIFLASH_M125_LAZYBAND_STATS[3].fetch_add(((width as usize * height as usize * 4) >> 10) as u32, M114R);
        Some(Self { rows, inv: Self::inv_for(rows, height), width, bands, height, fill_row: fill_row.into_boxed_slice() })
    }
    /// Mission 125: the fill colour of row `y` when its band is not made yet (a lazy set), else None.
    #[inline]
    pub fn empty_fill(&self, y: u32) -> Option<Color> {
        let b = &self.bands[self.band_of(y).0];
        (b.is_none() && !self.fill_row.is_empty()).then(|| self.fill_row[0])
    }
    /// Mission 125: every pixel, row-major, appended to `v` (empty bands as their fill colour).
    pub fn append_to(&self, v: &mut Vec<Color>) {
        for (k, band) in self.bands.iter().enumerate() {
            match band {
                None => {
                    let first = k as u32 * self.rows;
                    let n = (self.rows.min(self.height - first) * self.width) as usize;
                    v.resize(v.len() + n, self.fill_row[0]);
                }
                Some(band) => v.extend_from_slice(band),
            }
        }
    }
    pub fn bytes(&self) -> usize {
        self.bands.iter().flatten().map(|b| b.len() * 4).sum::<usize>() + self.fill_row.len() * 4
    }
    /// Rows per band for a width and a band size in bytes.
    pub fn rows_for(width: u32, band_bytes: u32) -> u32 {
        (band_bytes / (width.max(1) * 4)).max(1)
    }
    /// Collects rows (in order, each `width` pixels) into bands; None if a band allocation is refused or the row
    /// count/width does not match.
    pub fn build(width: u32, height: u32, band_bytes: u32, rows_in: &mut dyn FnMut(&mut dyn FnMut(&[Color])) -> bool) -> Option<Self> {
        let rows = Self::rows_for(width, band_bytes);
        let nb = height.div_ceil(rows) as usize;
        let mut bands: Vec<M131Band> = Vec::new();
        if bands.try_reserve_exact(nb).is_err() {
            return None;
        }
        let mut cur: Vec<Color> = Vec::new();
        let mut y = 0u32;
        let mut ok = true;
        let complete = rows_in(&mut |line: &[Color]| {
            if !ok || y >= height || line.len() != width as usize {
                ok = false;
                return;
            }
            if cur.is_empty() {
                let n = (rows.min(height - y) * width) as usize;
                if cur.try_reserve_exact(n).is_err() {
                    ok = false;
                    return;
                }
            }
            cur.extend_from_slice(line);
            y += 1;
            if y % rows == 0 || y == height {
                bands.push(Some(std::rc::Rc::new(std::mem::take(&mut cur).into_boxed_slice())));
            }
        });
        (complete && ok && y == height && bands.len() == nb).then_some(Self { rows, inv: Self::inv_for(rows, height), width, bands, height, fill_row: Box::new([]) })
    }
}

/// The rows of banded pixels as RGBA bytes, for the renderer's row registration.
struct M123BandRows<'a> {
    b: &'a M123Bands,
    h: u32,
    y: u32,
    /// Mission 144 (C19): the written region [x0, y0, w, h] (None = whole image)
    dirty: Option<[u32; 4]>,
}
impl ruffle_render::bitmap::WiiflashRows for M123BandRows<'_> {
    fn width(&self) -> u32 {
        self.b.width
    }
    fn height(&self) -> u32 {
        self.h
    }
    fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
        let w = self.b.width as usize * 4;
        if w == 0 {
            return Ok(());
        }
        for chunk in out.chunks_exact_mut(w) {
            if self.y >= self.h {
                return Err(());
            }
            chunk.copy_from_slice(Color::slice_as_rgba(self.b.row(self.y)));
            self.y += 1;
        }
        Ok(())
    }
    fn wiiflash_rows_at(&self, x0: u32, y0: u32, w: u32, out: &mut [u8]) -> Option<Result<(), ()>> {
        if w == 0 {
            return Some(Ok(()));
        }
        if x0 as u64 + w as u64 > self.b.width as u64 {
            return Some(Err(()));
        }
        let (a, b) = (x0 as usize, (x0 + w) as usize);
        for (k, chunk) in out.chunks_exact_mut(w as usize * 4).enumerate() {
            let y = y0 + k as u32;
            if y >= self.h {
                return Some(Err(()));
            }
            chunk.copy_from_slice(Color::slice_as_rgba(&self.b.row(y)[a..b]));
        }
        Some(Ok(()))
    }
    fn wiiflash_dirty(&self) -> Option<[u32; 4]> {
        self.dirty
    }
}

/// Mission 148 (A2): the bands of a baseline JPEG decoded through the M142 stream (`M133JpegRows::new_owned`: two MCU
/// rows of samples, no whole-height component planes: a 2880x1501 JPEG needed one 4,331,520-byte Y plane plus the
/// chroma planes). The RGBA rows are the texture rows of the same image (= `Bitmap::as_colors` of the whole decode,
/// converted as the lossless branch does). None = M148 or the stream off, not streamable, or any error: the caller
/// uses the plane decoder, as before.
fn m148_streamed_jpeg_bands(data: &crate::character::AssetBytes, alpha: Option<&crate::character::AssetBytes>, width: u32,
                            height: u32, bb: u32) -> Option<M123Bands> {
    use ruffle_render::bitmap::WiiflashRows;
    // Mission 149 (B3): a JPEG with a separate alpha channel (DefineBitsJPEG3/4) too: its alpha is inflated row by row
    // with the JPEG rows (the M144 stream: zlib state + one row, after the one-time exact-size check), instead of the
    // whole-height Y/Cb/Cr planes + the w*h alpha plane of the plane decoder. Same RGBA bytes (M133JpegRows' contract:
    // equal to decode_define_bits_jpeg). m149-jpegalpha-off / M149 off = M148 (alpha images use the plane decoder).
    let alpha_ok = alpha.is_none()
        || (WIIFLASH_M149_JPEG_ALPHA.load(M114R) && ruffle_render::utils::WIIFLASH_M144_ALPHA_STREAM.load(M114R));
    if !m148_on() || !ruffle_render::utils::WIIFLASH_M142_JPEG_STREAM.load(M114R) || !alpha_ok {
        return None;
    }
    let owner: std::sync::Arc<dyn AsRef<[u8]>> = std::sync::Arc::new(crate::character::M95Bytes(data.wiiflash_real_owned()?));
    let no_stream = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let before = ruffle_render::utils::m142_jpeg_stream_stats::STREAMS.load(M114R);
    let mut rows = match alpha {
        None => ruffle_render::utils::M133JpegRows::new_owned(owner, None, no_stream.clone())?,
        Some(a) => {
            let a: std::sync::Arc<dyn AsRef<[u8]>> = std::sync::Arc::new(crate::character::M95Bytes(a.wiiflash_real_owned()?));
            let state = std::sync::atomic::AtomicU8::new(ruffle_render::utils::M144_ALPHA_UNKNOWN);
            let streams0 = ruffle_render::utils::m144_alpha_stats::STREAMS.load(M114R);
            let r = ruffle_render::utils::M133JpegRows::new_owned_m144(owner, Some(ruffle_render::utils::M144AlphaIn::Owned(a)),
                                                                     no_stream.clone(), Some(&state))?;
            // only when the alpha really streams (an exact-size channel); otherwise the plane decoder below, as before
            if ruffle_render::utils::m144_alpha_stats::STREAMS.load(M114R) == streams0 {
                return None;
            }
            WIIFLASH_M149_JPEG_ALPHA_N.fetch_add(1, M114R);
            r
        }
    };
    if ruffle_render::utils::m142_jpeg_stream_stats::STREAMS.load(M114R) == before
        || rows.width() != width
        || rows.height() != height
    {
        return None; // not streamed (the planes): the plane decoder below does the same without the extra source
    }
    let mut rgba: Vec<u8> = Vec::new();
    rgba.try_reserve_exact(width as usize * 4).ok()?;
    rgba.resize(width as usize * 4, 0);
    let mut row: Vec<Color> = Vec::new();
    row.try_reserve_exact(width as usize).ok()?;
    let b = M123Bands::build(width, height, bb, &mut |push| {
        for _ in 0..height {
            if rows.next_rows(&mut rgba).is_err() {
                return false;
            }
            row.clear();
            row.extend(rgba.chunks_exact(4).map(|c| Color::from(u32::from_le_bytes([c[2], c[1], c[0], c[3]]))));
            push(&row);
        }
        true
    })?;
    if no_stream.load(M114R) {
        return None;
    }
    WIIFLASH_M148_STATS[10].fetch_add(1, M114R);
    Some(b)
}

/// Mission 123: the bands of a library image (same pixels as `m118_decode`), or None (switch off, refused, failed,
/// zero-sized).
#[inline(never)]
/// Mission 155.2 (G/H): `m123_make_bands`, and when its 32 KiB bands are refused (the owner's Run 3 heap: largest free
/// block 15 KiB) once more with 8 KiB bands.
fn m1552_make_bands(src: &crate::character::CompressedBitmap, width: u32, height: u32) -> Option<M123Bands> {
    let b = m123_make_bands(src, width, height);
    if b.is_some() || !crate::wiiflash_m1552::ON.load(M114R) {
        return b;
    }
    let bb = WIIFLASH_M123_BAND_BYTES.swap(8 << 10, M114R);
    let b = m123_make_bands(src, width, height);
    WIIFLASH_M123_BAND_BYTES.store(bb, M114R);
    b
}
fn m123_make_bands(src: &crate::character::CompressedBitmap, width: u32, height: u32) -> Option<M123Bands> {
    if width == 0 || height == 0 {
        return None;
    }
    let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
    let bb = WIIFLASH_M123_BAND_BYTES.load(M114R);
    let b = if let crate::character::CompressedBitmap::Lossless(l) = src {
        // Mission 123: a lossless (zlib) image inflated row by row (the M95 row decoder: the bytes of the whole-image
        // decoder, or an error for anything irregular, which falls back to that decoder below)
        match l.data.wiiflash_real() {
            Ok(real) if u32::from(l.width) == width && u32::from(l.height) == height => {
                match ruffle_render::utils::M95LosslessRows::new(l.version, l.format, l.width, l.height, &real[..]) {
                    Some(mut rows) => {
                        use ruffle_render::bitmap::WiiflashRows;
                        let mut rgba = vec![0u8; width as usize * 4];
                        let mut row: Vec<Color> = Vec::with_capacity(width as usize);
                        M123Bands::build(width, height, bb, &mut |push| {
                            for _ in 0..height {
                                if rows.next_rows(&mut rgba).is_err() {
                                    return false;
                                }
                                row.clear();
                                // as `Bitmap::as_colors` (RGBA bytes -> 0xAARRGGBB)
                                row.extend(rgba.chunks_exact(4).map(|c| Color::from(u32::from_le_bytes([c[2], c[1], c[0], c[3]]))));
                                push(&row);
                            }
                            true
                        })
                    }
                    None => None,
                }
            }
            _ => None,
        }
    } else if let crate::character::CompressedBitmap::Jpeg { data, alpha, .. } = src
        && (crate::wiiflash_m142::PNG_ROWS_ON.load(M114R) || ruffle_render::utils::WIIFLASH_M122_JPEG_ROWS.load(M114R))
    {
        let real = data.wiiflash_real();
        if crate::wiiflash_m142::PNG_ROWS_ON.load(M114R) && real.as_ref().is_ok_and(|d| ruffle_render::utils::wiiflash_is_png(d)) {
            // Mission 142 (E3): a PNG in DefineBitsJPEG2/3 decoded row by row straight into the bands (decode_png made
            // one whole-image buffer first: Escape #7 refused 3 MiB). Rows identical to decode_png's (render unit
            // test); anything the row decoder declines (interlaced, damaged) falls back to decode_png below, as before.
            let d = real.unwrap_or_default();
            let mut row: Vec<Color> = Vec::new();
            let b = M123Bands::build(width, height, bb, &mut |push| {
                let r = ruffle_render::utils::wiiflash_decode_png_rows(&d, &mut |line| {
                    row.clear();
                    row.extend(line.iter().map(|&c| Color::from(c)));
                    push(&row);
                });
                matches!(r, Ok(Some((w, h))) if w == width && h == height)
            });
            if b.is_some() {
                crate::wiiflash_m142::PNG_ROWS.fetch_add(1, M114R);
            }
            b
        } else if let Some(b) = m148_streamed_jpeg_bands(data, alpha.as_ref(), width, height, bb) {
            Some(b)
        } else if ruffle_render::utils::WIIFLASH_M122_JPEG_ROWS.load(M114R) {
            let a = match alpha {
                Some(a) => a.wiiflash_real().map(Some),
                None => Ok(None),
            };
            match (real, a) {
                (Ok(d), Ok(a)) => {
                    let mut row: Vec<Color> = Vec::new();
                    M123Bands::build(width, height, bb, &mut |push| {
                        let r = ruffle_render::utils::wiiflash_decode_jpeg_rows(&d, a.as_deref(), &mut |line| {
                            row.clear();
                            row.extend(line.iter().map(|&c| Color::from(c)));
                            push(&row);
                        });
                        matches!(r, Ok(Some((w, h))) if u32::from(w) == width && u32::from(h) == height)
                    })
                }
                _ => None,
            }
        } else {
            None
        }
    } else {
        None
    };
    let b = b.or_else(|| match src.decode() {
        Ok(bm) if bm.width() == width && bm.height() == height => {
            let mut it = bm.as_colors().map(Color::from);
            let mut row: Vec<Color> = Vec::with_capacity(width as usize);
            M123Bands::build(width, height, bb, &mut |push| {
                for _ in 0..height {
                    row.clear();
                    row.extend(it.by_ref().take(width as usize));
                    push(&row);
                }
                true
            })
        }
        _ => None,
    });
    match &b {
        Some(b) => {
            WIIFLASH_M123_BAND_STATS[0].fetch_add(1, M114R);
            WIIFLASH_M123_BAND_STATS[1].fetch_add(b.bands.len() as u32, M114R);
            WIIFLASH_M123_BAND_STATS[2].fetch_add((b.bytes() >> 10) as u32, M114R);
        }
        None => {
            WIIFLASH_M123_BAND_STATS[7].fetch_add(1, M114R);
        }
    }
    b
}
pub static WIIFLASH_M118_DIAG: [std::sync::atomic::AtomicU32; 8] = [const { std::sync::atomic::AtomicU32::new(0) }; 8];
static M118_EPOCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
#[inline(never)]
#[cold]
fn m118_count(i: usize, bytes: usize) {
    WIIFLASH_M118_STATS[i].fetch_add(1, M114R);
    if i + 1 < WIIFLASH_M118_STATS.len() {
        WIIFLASH_M118_STATS[i + 1].fetch_add((bytes >> 10) as u32, M114R);
    }
}
/// Mission 128 (J, switch m128-gpushare-off.txt): shared CPU/GPU storage of written BitmapData. A written bitmap that is
/// in sync with its texture (Clean), not written for M128_IDLE frames and at least M128_MIN_BYTES large is offered to
/// the renderer (`wiiflash_m128_adopt`); if adopted, its CPU pixels / written bands are dropped and its pixels become the
/// texture (CompressedBitmap::WiiflashGpu, read back exactly on the next CPU use). Before: every such bitmap was held
/// twice (CPU buffer or bands + GX texture; PvZ ~6.3 MB at level start, Mission 125).
pub static WIIFLASH_M128_GPUSHARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static M128_FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub const M128_IDLE: u32 = 30;
pub const M128_MIN_BYTES: usize = 16 * 1024;
/// Counters: 0 adopted, 1 KiB dropped, 2 read back, 3 readback failures, 4 refused by the renderer, 5 list length.
pub static M128_STATS: [std::sync::atomic::AtomicU32; 6] = [const { std::sync::atomic::AtomicU32::new(0) }; 6];

/// Mission 128 (J): the per-frame pass over the written BitmapData list (dead entries removed).
pub fn m128_share<'gc>(mc: &Mutation<'gc>, renderer: &mut dyn RenderBackend, list: &mut Vec<M118Weak<'gc>>) {
    let now = M128_FRAME.fetch_add(1, M114R).wrapping_add(1);
    let on = WIIFLASH_M128_GPUSHARE.load(M114R);
    list.retain(|w| {
        let Some(g) = w.upgrade(mc) else { return false };
        if !on {
            return true;
        }
        let Ok(mut b) = g.try_borrow_mut(mc) else { return true };
        if b.disposed {
            return false;
        }
        let bytes = b.width as usize * b.height as usize * 4;
        if bytes < M128_MIN_BYTES || !matches!(b.dirty_state, DirtyState::Clean) || now.wrapping_sub(b.m128_w.get()) < M128_IDLE {
            return true;
        }
        let gpu_src = matches!(b.m118_src, Some(crate::character::CompressedBitmap::WiiflashGpu { .. }));
        // something to drop: pixels (written, or read back from an adopted texture) or written bands
        let has = b.pixels.get().is_some() || (b.m118_src.is_none() && b.m123_bands.get().is_some());
        if !has || (b.m118_src.is_some() && !gpu_src) {
            return true;
        }
        let Some(h) = b.bitmap_handle.clone() else { return true };
        if !gpu_src {
            if !renderer.wiiflash_m128_adopt(&h, b.width, b.height) {
                M128_STATS[4].fetch_add(1, M114R);
                b.m128_w.set(now); // ask again after M128_IDLE frames
                return true;
            }
            M128_STATS[0].fetch_add(1, M114R);
            b.m118_src = Some(crate::character::CompressedBitmap::WiiflashGpu { handle: h, width: b.width, height: b.height });
        }
        let freed = if b.pixels.take().is_some() { bytes } else { b.m123_band_bytes() };
        b.m123_drop_bands();
        b.m118_made.set(0);
        M128_STATS[1].fetch_add((freed >> 10) as u32, M114R);
        true
    });
    M128_STATS[5].store(list.len() as u32, M114R);
}

/// Mission 138 (B): can a temporary whole image of width x height colours be allocated now? (A fallible probe of the
/// same size; freed at once, so the real allocation right after takes the same block.) Always true with the switch off.
fn m138_temp_ok(width: u32, height: u32) -> bool {
    if !crate::wiiflash_m138::BMP_ON.load(M114R) {
        return true;
    }
    let mut v: Vec<Color> = Vec::new();
    v.try_reserve_exact(width as usize * height as usize).is_ok()
}

/// Weak reference to a source-backed BitmapData (the eviction list in the Library).
pub type M118Weak<'gc> = gc_arena::GcWeak<'gc, gc_arena::lock::RefLock<BitmapRawData<'gc>>>;

/// The row-by-row JPEG decode of `m118_decode` (Mission 155.2: a function of its own); None = not a JPEG, refused or failed.
fn m122_jpeg_rows(src: &crate::character::CompressedBitmap, width: u32, height: u32) -> Option<Vec<Color>> {
    let n = width as usize * height as usize;
    // Mission 122 (F, jpegrows): a JPEG library image is decoded row by row straight into the colours (no whole RGB24
    // image and no decoded Bitmap besides the result; same pixels). Anything else, or a refused/failed decode: below.
    if let crate::character::CompressedBitmap::Jpeg { data, alpha, .. } = src
        && ruffle_render::utils::WIIFLASH_M122_JPEG_ROWS.load(M114R)
    {
        let mut out: Vec<Color> = Vec::new();
        if out.try_reserve_exact(n).is_ok() {
            let real = data.wiiflash_real();
            let a = match alpha {
                Some(a) => a.wiiflash_real().map(Some),
                None => Ok(None),
            };
            if let (Ok(d), Ok(a)) = (real, a) {
                let r = ruffle_render::utils::wiiflash_decode_jpeg_rows(&d, a.as_deref(), &mut |line| {
                    out.extend(line.iter().map(|&c| Color::from(c)));
                });
                match r {
                    Ok(Some((w, h))) if u32::from(w) == width && u32::from(h) == height && out.len() == n => {
                        WIIFLASH_M122_JPEG_ROW_DECODES.fetch_add(1, M114R);
                        return Some(out);
                    }
                    _ => {}
                }
            }
        }
    }
    None
}

/// WiiFlash Mission 155.2 (H): `m118_decode` for a temporary; None = memory refused (the caller defers or reports it; before,
/// the decoded picture and its colours were two whole images of which only one had been checked). Same pixels otherwise.
fn m1552_try_decode(src: &crate::character::CompressedBitmap, width: u32, height: u32) -> Option<Vec<Color>> {
    if !crate::wiiflash_m1552::ON.load(M114R) {
        return Some(m118_decode(src, width, height));
    }
    if let Some(v) = m122_jpeg_rows(src, width, height) {
        return Some(v);
    }
    let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
    let n = width as usize * height as usize;
    let mut out: Vec<Color> = Vec::new();
    out.try_reserve_exact(n).ok()?;
    match src.wiiflash_decode_once() {
        Ok(b) if b.width() == width && b.height() == height => out.extend(b.as_colors().map(Color::from)),
        // (TooLarge: how the PNG decoder reports refused memory)
        Err(e) if ruffle_render::utils::m95_is_refusal(&e) || matches!(e, ruffle_render::error::Error::TooLarge) => return None,
        // damaged data / wrong size: transparent pixels, counted, as m118_decode
        _ => {
            tracing::error!("BitmapData source could not be decoded at {width}x{height}");
            m118_count(8, 0);
            out.resize(n, Color::default());
        }
    }
    Some(out)
}

/// The pixels of a library bitmap, exactly as the constructor made them before Mission 118 (`fill_bitmap_data_from_symbol`).
/// A failed decode (damaged data, or the media file on the card unreadable) gives transparent pixels (and is counted).
#[inline(never)]
fn m118_decode(src: &crate::character::CompressedBitmap, width: u32, height: u32) -> Vec<Color> {
    let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
    let n = width as usize * height as usize;
    // Mission 128 (J): an adopted texture holds the RGBA bytes of the pixels exactly (Color is stored as RGBA).
    if let crate::character::CompressedBitmap::WiiflashGpu { handle, .. } = src {
        let mut v = vec![0u8; n * 4];
        if ruffle_render::backend::wiiflash_m128_readback(handle, width, height, &mut v) {
            M128_STATS[2].fetch_add(1, M114R);
            return v.chunks_exact(4).map(|c| Color::rgba(c[0], c[1], c[2], c[3])).collect();
        }
        tracing::error!("Mission 128: texture readback failed ({width}x{height})");
        M128_STATS[3].fetch_add(1, M114R);
        return vec![Color::default(); n];
    }
    if let Some(v) = m122_jpeg_rows(src, width, height) {
        return v;
    }
    match src.decode() {
        Ok(b) if b.width() == width && b.height() == height => b.as_colors().map(Color::from).collect(),
        Ok(b) => {
            tracing::error!("BitmapData source decoded to {}x{} instead of {width}x{height}", b.width(), b.height());
            m118_count(8, 0);
            vec![Color::default(); n]
        }
        Err(e) => {
            tracing::error!("BitmapData source could not be decoded: {e}");
            m118_count(8, 0);
            vec![Color::default(); n]
        }
    }
}

/// Mission 118 (R6): drops the pixels of source-backed BitmapData that were never written, oldest decode first, while
/// more than M118_KEEP_BYTES of such pixels are held. Dead entries are removed from the list.
pub fn m118_evict<'gc>(mc: &Mutation<'gc>, list: &mut Vec<M118Weak<'gc>>) {
    let mut held: Vec<(u32, usize, GcRefLock<'gc, BitmapRawData<'gc>>)> = Vec::new();
    let mut total = 0usize;
    let mut with_pixels = 0u32;
    WIIFLASH_M118_DIAG[1].fetch_add(1, M114R);
    list.retain(|w| {
        let Some(g) = w.upgrade(mc) else { return false };
        let Ok(b) = g.try_borrow() else {
            WIIFLASH_M118_DIAG[3].fetch_add(1, M114R);
            return true;
        };
        if b.m118_src.is_none() || b.disposed {
            return false;
        }
        with_pixels += b.pixels.get().is_some() as u32;
        // Mission 123: bands of never-written pixels count like decoded pixels
        if b.pixels.get().is_none() && b.m123_bands.get().is_some() && matches!(b.dirty_state, DirtyState::Clean) {
            let bytes = b.m123_band_bytes();
            total += bytes;
            held.push((b.m118_made.get(), bytes, g));
            return true;
        }
        if b.pixels.get().is_some() && !matches!(b.dirty_state, DirtyState::Clean) {
            WIIFLASH_M118_DIAG[2].fetch_add(1, M114R);
        }
        if b.pixels.get().is_some() && matches!(b.dirty_state, DirtyState::Clean) {
            let bytes = b.width as usize * b.height as usize * 4;
            total += bytes;
            held.push((b.m118_made.get(), bytes, g));
        }
        true
    });
    WIIFLASH_M118_DIAG[4].store(list.len() as u32, M114R);
    WIIFLASH_M118_DIAG[5].fetch_max(held.len() as u32, M114R);
    WIIFLASH_M118_DIAG[6].fetch_max((total >> 10) as u32, M114R);
    WIIFLASH_M118_DIAG[7].store(with_pixels, M114R);
    if total <= M118_KEEP_BYTES {
        return;
    }
    held.sort_by_key(|h| h.0);
    for (_, bytes, g) in held {
        if total <= M118_KEEP_BYTES {
            break;
        }
        let Ok(mut b) = g.try_borrow_mut(mc) else { continue };
        if b.m118_src.is_some() && matches!(b.dirty_state, DirtyState::Clean) && b.pixels.take().is_some() {
            b.m118_made.set(0);
            total -= bytes;
            m118_count(6, bytes);
        } else if b.m118_src.is_some() && matches!(b.dirty_state, DirtyState::Clean) && b.m123_bands.get().is_some() {
            b.m123_drop_bands();
            b.m118_made.set(0);
            total -= bytes;
            m118_count(6, bytes);
        }
    }
}

/// One colour repeated (the rows of a never-written bitmap).
struct M115Uniform {
    w: u32,
    h: u32,
    px: [u8; 4],
}
/// Mission 155.2 (F1): one contiguous pixel buffer as random-access rows.
struct M1552PixelRows<'a> {
    px: &'a [Color],
    w: u32,
    h: u32,
    y: u32,
}

impl ruffle_render::bitmap::WiiflashRows for M1552PixelRows<'_> {
    fn width(&self) -> u32 {
        self.w
    }
    fn height(&self) -> u32 {
        self.h
    }
    fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
        let r = self.wiiflash_rows_at(0, self.y, self.w, out).unwrap_or(Err(()));
        self.y += (out.len() / (self.w.max(1) as usize * 4)) as u32;
        r
    }
    fn wiiflash_rows_at(&self, x0: u32, y0: u32, w: u32, out: &mut [u8]) -> Option<Result<(), ()>> {
        if w == 0 {
            return Some(Ok(()));
        }
        if x0 as u64 + w as u64 > self.w as u64 {
            return Some(Err(()));
        }
        for (k, chunk) in out.chunks_exact_mut(w as usize * 4).enumerate() {
            let y = y0 as usize + k;
            if y >= self.h as usize {
                return Some(Err(()));
            }
            let a = y * self.w as usize + x0 as usize;
            chunk.copy_from_slice(Color::slice_as_rgba(&self.px[a..a + w as usize]));
        }
        Some(Ok(()))
    }
}

impl ruffle_render::bitmap::WiiflashRows for M115Uniform {
    fn width(&self) -> u32 {
        self.w
    }
    fn height(&self) -> u32 {
        self.h
    }
    fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
        for c in out.chunks_exact_mut(4) {
            c.copy_from_slice(&self.px);
        }
        Ok(())
    }
    fn wiiflash_rows_at(&self, _x0: u32, _y0: u32, _w: u32, out: &mut [u8]) -> Option<Result<(), ()>> {
        for c in out.chunks_exact_mut(4) {
            c.copy_from_slice(&self.px);
        }
        Some(Ok(()))
    }
    // Mission 151R (B2): every pixel is the fill colour
    fn wiiflash_uniform(&self) -> Option<[u8; 4]> {
        Some(self.px)
    }
}
use std::fmt::Debug;
use std::ops::Range;
use swf::{Rectangle, Twips};
use tracing::instrument;

/// An implementation of the Lehmer/Park-Miller random number generator
/// Uses the fixed parameters m = 2,147,483,647 and a = 16,807
pub struct LehmerRng {
    x: u32,
}

impl LehmerRng {
    pub fn with_seed(seed: u32) -> Self {
        Self { x: seed }
    }

    /// Generate the next value in the sequence via the following formula
    /// X_(k+1) = a * X_k mod m
    pub fn random(&mut self) -> u32 {
        self.x = ((self.x as u64).overflowing_mul(16_807).0 % 2_147_483_647) as u32;
        self.x
    }

    pub fn random_range(&mut self, rng: Range<u8>) -> u8 {
        rng.start + (self.random() % ((rng.end - rng.start) as u32 + 1)) as u8
    }
}

/// This can represent both a premultiplied and an unmultiplied ARGB color value.
///
/// Note that most operations only make sense on one of these representations:
/// For example, blending on premultiplied values, and applying a `ColorTransform` on
/// unmultiplied values. Make sure to convert the color to the correct form beforehand.
// TODO: Maybe split the type into `PremultipliedColor(u32)` and
//   `UnmultipliedColor(u32)`?
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, bytemuck::NoUninit)]
#[repr(C, align(4))]
pub struct Color {
    // Note: even though AS2/AS3 represent colors as (little-endian) BGRA `u32`s, this is stored
    // in RGBA order to be compatible with what the render backend expects.
    // TODO: consider switching renderers to use BGRA to avoid byteswaps when talking to ActionScript?
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

#[derive(Debug, Clone)]
pub enum BitmapDataDrawError {
    Unimplemented,
    /// WiiFlash Mission 139 (A): the operation could not be done (no texture memory for the target, or a source could
    /// not be drawn) even after the renderer's recovery. NOTHING was written: the target keeps its previous pixels and
    /// dirty state exactly (never a partial result). AVM2 throws Flash's "Error #1000: The system is out of memory.";
    /// AVM1 has no error for this, so the operation is counted as not done (export "M138: ... not done").
    OutOfMemory,
}

impl Color {
    #[must_use]
    pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[must_use]
    pub fn bgra_u32(bgra: u32) -> Self {
        let [b, g, r, a] = bgra.to_le_bytes();
        Self { r, g, b, a }
    }

    pub fn to_bgra_u32(&self) -> u32 {
        u32::from_le_bytes([self.b, self.g, self.r, self.a])
    }

    pub fn blue(&self) -> u8 {
        self.b
    }

    pub fn green(&self) -> u8 {
        self.g
    }

    pub fn red(&self) -> u8 {
        self.r
    }

    pub fn alpha(&self) -> u8 {
        self.a
    }

    #[must_use]
    pub fn to_premultiplied_alpha(self, transparency: bool) -> Self {
        // This has some accuracy issues with some alpha values

        let old_alpha = if transparency { self.alpha() } else { 255 };

        let a = old_alpha as u32;
        let r = ((self.red() as u32 * a + 127) / 255) as u8;
        let g = ((self.green() as u32 * a + 127) / 255) as u8;
        let b = ((self.blue() as u32 * a + 127) / 255) as u8;

        Self::rgba(r, g, b, old_alpha)
    }

    #[must_use]
    pub fn to_un_multiplied_alpha(self) -> Self {
        // We need to match Flash's results, and this lookup table was generated by brute force.
        // For each alpha value, every value between 0..256^3 was tested to see if it produced the
        // correct color value when reversing the premultiplication.
        // Source code used to generate this table can be found at:
        // https://gist.github.com/pdewacht/614b428cd42c2052dc0fd292516c9f9f
        const FLASH_PREMUL_FACTOR: [u32; 256] = [
            0, 16678912, 8339456, 5559638, 4169728, 3335783, 2779819, 2386603, 2086230, 1855488,
            1667892, 1518251, 1391151, 1285234, 1193302, 1111928, 1043895, 981113, 927744, 879275,
            834621, 795535, 759126, 726358, 695839, 668183, 642538, 618737, 596651, 576171, 555964,
            538706, 522104, 506319, 490557, 477321, 464038, 451353, 439544, 428244, 417582, 407500,
            397768, 388535, 379630, 371117, 363179, 355235, 348050, 340965, 334052, 327038, 321269,
            315077, 309159, 303586, 298189, 293092, 287981, 283080, 278251, 273892, 269268, 265179,
            261087, 256971, 253160, 249322, 245508, 242164, 238575, 235245, 231859, 228848, 225785,
            222712, 219616, 216827, 213985, 211432, 208835, 206075, 203750, 201196, 198895, 196223,
            194301, 191987, 189686, 187636, 185559, 183426, 181453, 179444, 177638, 175855, 174054,
            171948, 170489, 168695, 166889, 165365, 163519, 162045, 160508, 158970, 157429, 156150,
            154610, 153081, 151803, 150511, 148986, 147709, 146420, 145116, 143868, 142586, 141545,
            140277, 139194, 137957, 136954, 135676, 134652, 133621, 132604, 131577, 130552, 129527,
            128508, 127476, 126451, 125432, 124670, 123645, 122818, 121847, 121082, 120060, 119288,
            118263, 117502, 116720, 115967, 115195, 114424, 113655, 112893, 112125, 111356, 110563,
            109811, 109048, 108287, 107766, 107004, 106236, 105724, 104953, 104434, 103676, 102904,
            102375, 101879, 101119, 100604, 99834, 99321, 98813, 98112, 97533, 97019, 96509, 95994,
            95486, 94713, 94185, 93689, 93179, 92667, 92149, 91643, 91129, 90621, 90068, 89597,
            89342, 88829, 88318, 87804, 87294, 87034, 86523, 85994, 85499, 85245, 84732, 84222,
            83956, 83450, 82937, 82685, 82173, 81840, 81405, 80889, 80638, 80127, 79862, 79354,
            79103, 78590, 78332, 78077, 77565, 77308, 76795, 76541, 76284, 75766, 75518, 75262,
            74748, 74493, 74238, 73691, 73470, 73214, 72959, 72447, 72189, 71935, 71671, 71166,
            70911, 70651, 70399, 70140, 69886, 69615, 69116, 68861, 68603, 68350, 68093, 67839,
            67576, 67326, 67070, 66813, 66556, 66302, 66046, 65791, 65408,
        ];

        let alpha_factor = FLASH_PREMUL_FACTOR[self.alpha() as usize];
        let unmultiply = |c| ((c as u32 * alpha_factor + 0x8000) >> 16) as u8;

        let r = unmultiply(self.red());
        let g = unmultiply(self.green());
        let b = unmultiply(self.blue());

        Self::rgba(r, g, b, self.alpha())
    }

    #[must_use]
    pub fn with_alpha(&self, alpha: u8) -> Self {
        Self::rgba(self.red(), self.green(), self.blue(), alpha)
    }

    /// # Arguments
    ///
    /// * `self` - Must be in premultiplied form.
    /// * `source` - Must be in premultiplied form.
    #[must_use]
    pub fn blend_over(&self, source: &Self) -> Self {
        // The following formula was verified against Flash Player output across
        // the full 0..255 alpha range.
        let inv_sa = 256 - source.alpha() as u16;
        let r = source.red() + ((self.red() as u16 * inv_sa) >> 8) as u8;
        let g = source.green() + ((self.green() as u16 * inv_sa) >> 8) as u8;
        let b = source.blue() + ((self.blue() as u16 * inv_sa) >> 8) as u8;
        let a = source.alpha() + ((self.alpha() as u16 * inv_sa) >> 8) as u8;
        Self::rgba(r, g, b, a)
    }

    fn slice_as_rgba(slice: &[Self]) -> &[u8] {
        bytemuck::cast_slice(slice)
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format!("{:#x}", self.to_bgra_u32()))
    }
}

impl From<Color> for u32 {
    fn from(c: Color) -> Self {
        c.to_bgra_u32()
    }
}

impl From<u32> for Color {
    fn from(i: u32) -> Self {
        Color::bgra_u32(i)
    }
}

impl From<swf::Color> for Color {
    fn from(c: swf::Color) -> Self {
        Self::rgba(c.r, c.g, c.b, c.a)
    }
}

impl From<Color> for swf::Color {
    fn from(c: Color) -> Self {
        let r = c.red();
        let g = c.green();
        let b = c.blue();
        let a = c.alpha();
        Self { r, g, b, a }
    }
}

bitflags! {
    pub struct ChannelOptions: u8 {
        const RED = 1 << 0;
        const GREEN = 1 << 1;
        const BLUE = 1 << 2;
        const ALPHA = 1 << 3;
        const RGB = Self::RED.bits() | Self::GREEN.bits() | Self::BLUE.bits();
    }
}

#[derive(Copy, Clone, Collect, Debug)]
#[collect(no_drop)]
pub struct BitmapData<'gc>(BitmapRawDataWrapper<'gc>);

impl<'gc> BitmapData<'gc> {
    pub fn new(
        mc: &Mutation<'gc>,
        width: u32,
        height: u32,
        transparency: bool,
        fill_color: u32,
    ) -> Self {
        let data = BitmapRawData::new(width, height, transparency, fill_color);
        let data = BitmapRawDataWrapper::new(Gc::new(mc, data.into()));

        Self(data)
    }

    pub fn new_with_pixels(
        mc: &Mutation<'gc>,
        width: u32,
        height: u32,
        transparency: bool,
        pixels: Vec<Color>,
    ) -> Self {
        let data = BitmapRawData::new_with_pixels(width, height, transparency, pixels);
        let data = BitmapRawDataWrapper::new(Gc::new(mc, data.into()));

        Self(data)
    }

    pub fn dummy(mc: &Mutation<'gc>) -> Self {
        Self(BitmapRawDataWrapper::dummy(mc))
    }

    /// Mission 118 (R6): a BitmapData of a library image, decoded on first use (see WIIFLASH_M118_SYMBOL_LAZY).
    pub fn m118_new_from_source(
        mc: &Mutation<'gc>,
        width: u32,
        height: u32,
        transparency: bool,
        src: crate::character::CompressedBitmap,
    ) -> Self {
        let data = BitmapRawData::m118_new_from_source(width, height, transparency, src);
        Self(BitmapRawDataWrapper::new(Gc::new(mc, data.into())))
    }

    pub fn m118_weak(&self) -> M118Weak<'gc> {
        self.0.m118_weak()
    }

    /// Mission 118 (R6): true while the pixels come from a library image (a clone of one keeps it).
    pub fn m118_has_source(&self) -> bool {
        self.0.m118_has_source()
    }

    pub fn clone_data(
        &self,
        mc: &Mutation<'gc>,
        renderer: &mut dyn RenderBackend,
    ) -> BitmapData<'gc> {
        let data = self.0.clone_data(renderer);
        let data = BitmapRawDataWrapper::new(Gc::new(mc, data.into()));
        Self(data)
    }

    pub fn sync(&self, renderer: &mut dyn RenderBackend) -> GcRefLock<'gc, BitmapRawData<'gc>> {
        self.0.sync(renderer)
    }

    pub fn bitmap_handle(
        &self,
        gc_context: &Mutation<'gc>,
        renderer: &mut dyn RenderBackend,
    ) -> BitmapHandle {
        self.0.bitmap_handle(gc_context, renderer)
    }

    /// WiiFlash Mission 138 (B, F3): see the inner `wiiflash_try_handle`.
    pub fn wiiflash_try_handle(
        &self,
        gc_context: &Mutation<'gc>,
        renderer: &mut dyn RenderBackend,
    ) -> Option<BitmapHandle> {
        self.0.wiiflash_try_handle(gc_context, renderer)
    }

    /// Mission 139 (B1): see BitmapRawData::m139_prepare_gpu_write.
    pub fn m139_prepare_gpu_write(&self, mc: &Mutation<'gc>) -> bool {
        self.0.m139_prepare_gpu_write(mc)
    }

    pub fn overwrite_cpu_pixels_from_gpu(
        &self,
        mc: &Mutation<'gc>,
    ) -> (GcRefLock<'gc, BitmapRawData<'gc>>, Option<PixelRegion>) {
        self.0.overwrite_cpu_pixels_from_gpu(mc)
    }

    pub fn read_area(
        &self,
        read_area: PixelRegion,
        renderer: &mut dyn RenderBackend,
    ) -> Ref<'_, BitmapRawData<'gc>> {
        self.0.read_area(read_area, renderer)
    }

    pub fn height(&self) -> u32 {
        self.0.height()
    }

    pub fn width(&self) -> u32 {
        self.0.width()
    }

    pub fn object2(&self) -> Option<BitmapDataObject<'gc>> {
        self.0.object2()
    }

    pub fn disposed(&self) -> bool {
        self.0.disposed()
    }

    pub fn transparency(&self) -> bool {
        self.0.transparency()
    }

    pub fn check_valid(
        &self,
        activation: &mut crate::avm2::Activation<'_, 'gc>,
    ) -> Result<(), crate::avm2::Error<'gc>> {
        self.0.check_valid(activation)
    }

    pub fn dispose(&self, mc: &Mutation<'gc>) {
        self.0.dispose(mc);
    }

    pub fn init_object2(&self, mc: &Mutation<'gc>, object: BitmapDataObject<'gc>) {
        self.0.init_object2(mc, object);
    }

    pub fn remove_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
        self.0.remove_display_object(mc, callback);
    }

    pub fn add_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
        self.0.add_display_object(mc, callback);
    }

    pub fn render(
        &self,
        smoothing: bool,
        context: &mut RenderContext<'_, 'gc>,
        pixel_snapping: PixelSnapping,
    ) {
        self.0.render(smoothing, context, pixel_snapping);
    }

    pub fn can_read(&self, read_area: PixelRegion) -> bool {
        self.0.can_read(read_area)
    }

    #[cfg(feature = "egui")]
    pub fn debug_sync_status(&self) -> std::borrow::Cow<'static, str> {
        self.0.debug_sync_status()
    }

    pub fn is_point_in_bounds(&self, x: i32, y: i32) -> bool {
        self.0.is_point_in_bounds(x, y)
    }

    pub fn ptr_eq(&self, other: BitmapData<'gc>) -> bool {
        self.0.ptr_eq(other.0)
    }
}

#[derive(Collect)]
#[collect(no_drop)]
pub struct BitmapRawData<'gc> {
    /// The pixels in the bitmap, stored as a array of pre-multiplied ARGB colour values
    /// (Mission 114: unset = every pixel is `m114_fill`; made on first access by `px` / `px_mut`)
    #[collect(require_static)]
    pixels: std::cell::OnceCell<Vec<Color>>,
    #[collect(require_static)]
    m114_fill: Color,
    /// Mission 118 (R6): the library image these pixels come from while they were never written (unset pixels are then
    /// that image, not `m114_fill`), and the decode order of the kept pixels (0 = not decoded).
    #[collect(require_static)]
    m118_src: Option<crate::character::CompressedBitmap>,
    #[collect(require_static)]
    m118_made: std::cell::Cell<u32>,
    /// Mission 123 (D2/E3): the never-written source pixels in row bands (only while `pixels` is unset and `m118_src`
    /// is set; dropped whenever either changes).
    #[collect(require_static)]
    m123_bands: std::cell::OnceCell<M123Bands>,
    /// Mission 125 (G5): buffers made again from a whole fill in a row (low bits) | M125_UNWRITTEN (filled in place,
    /// not written since).
    #[collect(require_static)]
    m125_refill: std::cell::Cell<u8>,
    /// Mission 128 (J): the M128_FRAME of the last write (px_mut); the texture may become the only copy after
    /// M128_IDLE frames without one.
    #[collect(require_static)]
    m128_w: std::cell::Cell<u32>,

    width: u32,
    height: u32,
    transparency: bool,

    // Note that it's technically possible to have a BitmapData with zero width and height,
    // (by embedding it in the SWF instead of using the BitmapData constructor),
    // so we need a separate 'disposed' flag.
    disposed: bool,

    /// The bitmap handle for this data.
    ///
    /// This is lazily initialized; a value of `None` indicates that
    /// initialization has not yet happened.
    #[collect(require_static)]
    bitmap_handle: Option<BitmapHandle>,

    /// The AVM2 side of this `BitmapData`.
    ///
    /// AVM1 cannot retrieve `BitmapData` back from the display object tree, so
    /// this does not need to hold an AVM1 object.
    avm2_object: Option<BitmapDataObject<'gc>>,

    /// A list of display objects that are backed by this BitmapData
    display_objects: Vec<DisplayObjectWeak<'gc>>,

    #[collect(require_static)]
    dirty_state: DirtyState,

    /// Holds an egui texture handle, used for rendering this Bitmap in the debug ui.
    /// This is automatically set to `None` when the texture is updated (either from
    /// marking the CPU side dirty, or from performing a GPU -> CPU sync).
    #[cfg(feature = "egui")]
    pub egui_texture: std::cell::RefCell<Option<egui::TextureHandle>>,
}

#[derive(Clone, Debug)]
pub enum DirtyState {
    // Both the CPU and GPU pixels are up to date. We do not need to wait for any syncs to complete
    Clean,

    // The CPU pixels have been modified, and need to be synced to the GPU via `update_dirty_texture`
    CpuModified(PixelRegion),

    // The GPU pixels have been modified, and need to be synced to the CPU via `BitmapRawDataWrapper::sync`
    GpuModified(Box<dyn SyncHandle>, PixelRegion),
}

mod wrapper {
    use crate::avm2::object::BitmapDataObject;
    use crate::context::RenderContext;
    use crate::display_object::DisplayObjectWeak;
    use gc_arena::barrier::Write;
    use gc_arena::lock::GcRefLock;
    use gc_arena::{Collect, Gc, Mutation};
    use ruffle_render::backend::RenderBackend;
    use ruffle_render::bitmap::{BitmapHandle, PixelRegion, PixelSnapping};
    use ruffle_render::commands::CommandHandler;
    use std::cell::Ref;

    use super::{BitmapRawData, DirtyState, copy_pixels_to_bitmapdata, copy_row_to_bitmapdata};

    /// A wrapper type that ensures that we always wait for a pending
    /// GPU -> CPU sync to complete (using `sync_handle`) before accessing
    /// the CPU-side pixels.
    ///
    /// This is overly conservative - we perform a sync before allowing any access
    /// to the underlying `BitmapData`, even if we wouldn't be accessing the pixels.
    /// Implementing more fine-grained tracking turned out to be extremely invasive,
    /// and made the code much less readable. This should be enough for the simple
    /// case where ActionScript calls `BitmapData.draw`, and then doesn't interact
    /// with the Bitmap/BitmapData object at all for some time.
    ///
    /// There are three ways that this type gets used:
    /// 1. Blocking on the current GPU->CPU sync via the `sync` method,
    ///    and obtainng a `GcRefLock<'gc, BitmapData<'gc>>` (or implicily through `as_bitmap_data`).
    ///    This is done for the vast majority of BitmapData AS2/AS3 methods, as they need to access CPU-side pixels.
    /// 2. Ignoring the current GPU->CPU sync state. This is done by the `render` method defined on this type,
    ///    since rendering only uses GPU-side data, and ignores CPU-side pixels entirely.
    /// 3. Explicitly cancelling any in-progress GPU->CPU sync via `overwrite_cpu_pixels_from_gpu`. This is
    ///    used by `BitmapData.draw` and `BitmapData.apply_filter`, since the new rendering result will completely
    ///    replace the current CPU-side pixels. This performs a CPU -> GPU sync, to ensure that the GPU side
    ///    is up to date before we overwrite the CPU-side pixels.
    ///    In the future, we could explore using this in additional
    ///    cases where we know that the entire CPU-side pixel array will be overwritten without being read
    ///    (e.g. `BitmapData.fillRect` with a rectangle covering the entire bitmap). However, `overwrite_cpu_pixels`
    ///    is always a performance optimization, and can always be safely replaced with `sync` (at the cost of worse performance)
    ///
    /// Note that we also perform CPU-GPU syncs from `BitmapData.update_dirty_texture` when `dirty` is set.
    /// `sync_handle` and `dirty` can never be set at the same time - we can only have one of them set, or none of them set.
    #[derive(Copy, Clone, Collect, Debug)]
    #[collect(no_drop)]
    pub struct BitmapRawDataWrapper<'gc>(GcRefLock<'gc, BitmapRawData<'gc>>);

    impl<'gc> BitmapRawDataWrapper<'gc> {
        pub fn new(data: GcRefLock<'gc, BitmapRawData<'gc>>) -> Self {
            BitmapRawDataWrapper(data)
        }

        pub fn m118_weak(&self) -> super::M118Weak<'gc> {
            Gc::downgrade(self.0)
        }

        pub fn m118_has_source(&self) -> bool {
            self.0.try_borrow().is_ok_and(|b| b.m118_src.is_some())
        }

        // Creates a dummy BitmapData with no pixels or handle, marked as disposed.
        // This is used for AS3 `Bitmap` instances without a corresponding AS3 `BitmapData` instance.
        // Marking it as disposed skips rendering, and the unset `avm2_object` will cause this to
        // be inaccessible to AS3 code.
        pub fn dummy(mc: &Mutation<'gc>) -> Self {
            BitmapRawDataWrapper(Gc::new(
                mc,
                BitmapRawData {
                    pixels: std::cell::OnceCell::from(Vec::new()),
                    m114_fill: super::Color::default(),
                    m118_src: None,
                    m118_made: std::cell::Cell::new(0),
                    m125_refill: std::cell::Cell::new(0),
                    m128_w: std::cell::Cell::new(super::M128_FRAME.load(std::sync::atomic::Ordering::Relaxed)),
                    m123_bands: std::cell::OnceCell::new(),
                    width: 0,
                    height: 0,
                    transparency: false,
                    disposed: true,
                    bitmap_handle: None,
                    avm2_object: None,
                    display_objects: vec![],
                    dirty_state: DirtyState::Clean,
                    #[cfg(feature = "egui")]
                    egui_texture: Default::default(),
                }
                .into(),
            ))
        }

        /// Clones the underlying data, producing a new `BitmapData`
        /// that has no GPU texture or associated display objects
        pub fn clone_data(&self, renderer: &mut dyn RenderBackend) -> BitmapRawData<'gc> {
            // Sync from the GPU to CPU, since our new BitmapData starts out
            // with no GPU texture
            let data = self.sync(renderer).borrow();
            // Mission 128 (J): a copy never shares an adopted texture (the original may be written later)
            if matches!(data.m118_src, Some(crate::character::CompressedBitmap::WiiflashGpu { .. })) {
                // Mission 148: the copy reads the texture back for itself (one pixel buffer, the copy's own) instead of
                // making the original's buffer and then cloning it (two whole buffers); the original stays adopted.
                let px = match (&data.m118_src, data.pixels.get()) {
                    (Some(src), None) if super::m148_on() => super::m118_decode(src, data.width, data.height),
                    _ => data.px().clone(),
                };
                let mut d = BitmapRawData::new_with_pixels(data.width, data.height, data.transparency, px);
                d.disposed = data.disposed;
                return d;
            }
            BitmapRawData {
                // Mission 118 (R6): a copy of never-written source pixels keeps the source (pixels decoded on use)
                pixels: if data.m118_src.is_some() { std::cell::OnceCell::new() } else { data.pixels.clone() },
                m114_fill: data.m114_fill,
                m118_src: data.m118_src.clone(),
                m118_made: std::cell::Cell::new(0),
                    m125_refill: std::cell::Cell::new(0),
                    m128_w: std::cell::Cell::new(super::M128_FRAME.load(std::sync::atomic::Ordering::Relaxed)),
                // Mission 123 (E): written bands are the pixels: copied
                m123_bands: if data.m118_src.is_none() && data.pixels.get().is_none() {
                    data.m123_bands.clone()
                } else {
                    std::cell::OnceCell::new()
                },
                width: data.width,
                height: data.height,
                transparency: data.transparency,
                disposed: data.disposed,
                bitmap_handle: None,
                avm2_object: None,
                display_objects: vec![],
                // We have no GPU texture, so there's no need to mark as dirty
                dirty_state: DirtyState::Clean,
                #[cfg(feature = "egui")]
                egui_texture: Default::default(),
            }
        }

        // Provides access to the underlying `BitmapData`. If a GPU -> CPU sync
        // is in progress, waits for it to complete
        pub fn sync(&self, renderer: &mut dyn RenderBackend) -> GcRefLock<'gc, BitmapRawData<'gc>> {
            // SAFETY: The only fields that can store gc pointers are `avm2_object` and `dirty_callbacks`,
            // which we don't update here. Ideally, we would refactor this so that
            // `BitmapData` doesn't contain any gc pointers, allowing us to use a normal
            // `RefCell` instead of a `RefLock`.
            let mut write = unsafe { Write::assume(Gc::as_ref(self.0)) }
                .unlock()
                .borrow_mut();
            match std::mem::replace(&mut write.dirty_state, DirtyState::Clean) {
                DirtyState::GpuModified(sync_handle, bounds)
                    if crate::wiiflash_m139::A_ON.load(std::sync::atomic::Ordering::Relaxed)
                        && !write.m139_prepare_readback(bounds.y_min, bounds.y_max) =>
                {
                    // Mission 139 (B1): no memory for the rows the read-back writes: it waits (GPU result kept in the
                    // texture and the handle), the next read retries; counted
                    crate::wiiflash_m138::SYNC_FAILED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    write.dirty_state = DirtyState::GpuModified(sync_handle, bounds);
                }
                DirtyState::GpuModified(sync_handle, bounds) if crate::wiiflash_m139::A_ON.load(std::sync::atomic::Ordering::Relaxed) => {
                    // Mission 139 (A): the read-back arrives row by row (the GX backend reads it from the texture
                    // without a whole-region buffer: M138 made one region-sized Vec here, up to 4 MB in one block).
                    // A read-back that fails keeps the GPU-dirty state (handle given back): the next read retries
                    // instead of M138's "clean" with stale CPU pixels.
                    let r = renderer.wiiflash_resolve_rows(sync_handle, &mut |row, data| {
                        copy_row_to_bitmapdata(&mut write, data, bounds, row)
                    });
                    match r {
                        Ok(()) => write.dirty_state = DirtyState::Clean,
                        Err((e, back)) => {
                            tracing::error!("Mission 139: BitmapData GPU->CPU read-back failed: {e:?}");
                            crate::wiiflash_m138::SYNC_FAILED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            write.dirty_state = match back {
                                Some(h) => DirtyState::GpuModified(h, bounds),
                                None => DirtyState::Clean,
                            };
                        }
                    }
                    #[cfg(feature = "egui")]
                    write.egui_texture.borrow_mut().take();
                }
                DirtyState::GpuModified(sync_handle, bounds) => {
                    let r = renderer.resolve_sync_handle(
                        sync_handle,
                        Box::new(|buffer, buffer_width| {
                            copy_pixels_to_bitmapdata(&mut write, buffer, buffer_width, bounds)
                        }),
                    );
                    // Mission 138 (B): a read-back the renderer cannot make (memory refused) leaves the CPU pixels as
                    // they were (the texture keeps the GPU result for drawing); counted in the export. M137: FATAL.
                    if let Err(e) = r {
                        if !crate::wiiflash_m138::BMP_ON.load(std::sync::atomic::Ordering::Relaxed) {
                            panic!("Failed to sync BitmapData: {e:?}");
                        }
                        tracing::error!("Mission 138: BitmapData GPU->CPU sync failed: {e:?}");
                        crate::wiiflash_m138::SYNC_FAILED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    write.dirty_state = DirtyState::Clean;
                    #[cfg(feature = "egui")]
                    write.egui_texture.borrow_mut().take();
                }
                old_state => write.dirty_state = old_state,
            }
            self.0
        }

        /// Provides access to the underlying `BitmapHandle`.
        /// If the CPU pixels are dirty, syncs them to the GPU.
        /// If the GPU pixels are dirty, then handle is returned immediately
        /// without waiting for the sync to complete, as a BitmapHandle can
        /// only be used to access the GPU data. Unlike `overwrite_cpu_pixels_from_gpu`,
        /// this does not cancel the GPU -> CPU sync.
        pub fn bitmap_handle(
            &self,
            gc_context: &Mutation<'gc>,
            renderer: &mut dyn RenderBackend,
        ) -> BitmapHandle {
            let mut bitmap_data = self.0.borrow_mut(gc_context);
            bitmap_data.update_dirty_texture(renderer);
            bitmap_data.bitmap_handle(renderer)
        }

        /// Mission 139 (B1): see BitmapRawData::m139_prepare_gpu_write.
        pub fn m139_prepare_gpu_write(&self, gc_context: &Mutation<'gc>) -> bool {
            self.0.borrow_mut(gc_context).m139_prepare_gpu_write()
        }

        /// WiiFlash Mission 138 (B, F3): `bitmap_handle` that gives None (counted) when no texture can be made even
        /// after try_bitmap_handle's reclaim + retry; the caller skips that one operation instead of panicking.
        /// With m138-bmpretry-off.txt it panics as before (M137).
        pub fn wiiflash_try_handle(
            &self,
            gc_context: &Mutation<'gc>,
            renderer: &mut dyn RenderBackend,
        ) -> Option<BitmapHandle> {
            if !crate::wiiflash_m138::BMP_ON.load(std::sync::atomic::Ordering::Relaxed) {
                return Some(self.bitmap_handle(gc_context, renderer));
            }
            let mut bitmap_data = self.0.borrow_mut(gc_context);
            bitmap_data.update_dirty_texture(renderer);
            match bitmap_data.try_bitmap_handle(renderer) {
                Ok(h) => Some(h),
                Err(e) => {
                    tracing::error!("Mission 138: no texture for a {}x{} BitmapData: {e:?}", bitmap_data.width(), bitmap_data.height());
                    crate::wiiflash_m138::BMP_OP_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    None
                }
            }
        }

        /// Provides access to the underlying `BitmapData`.
        /// This should only be used when you will be overwriting the entire
        /// `pixels` vec without reading from it. Cancels any in-progress GPU -> CPU sync.
        /// This does not sync from cpu to gpu.
        pub fn overwrite_cpu_pixels_from_gpu(
            &self,
            mc: &Mutation<'gc>,
        ) -> (GcRefLock<'gc, BitmapRawData<'gc>>, Option<PixelRegion>) {
            let mut write = self.0.borrow_mut(mc);
            // Mission 118 (R6): the caller overwrites pixels: make them and end the source link first
            // (Mission 148: a large one as row bands)
            if write.m118_src.is_some() && write.m148_bands_mut().is_none() {
                write.px_mut();
            }
            let dirty_rect = match write.dirty_state {
                DirtyState::GpuModified(_, rect) => {
                    write.dirty_state = DirtyState::Clean;
                    Some(rect)
                }
                DirtyState::CpuModified(_) | DirtyState::Clean => None,
            };
            #[cfg(feature = "egui")]
            write.egui_texture.borrow_mut().take();
            (self.0, dirty_rect)
        }

        /// Provides read access to the BitmapData pixels.
        /// Only the provided region is guaranteed to be up-to-date.
        /// It is an error to access any other pixels outside of that region.
        pub fn read_area(
            &self,
            read_area: PixelRegion,
            renderer: &mut dyn RenderBackend,
        ) -> Ref<'_, BitmapRawData<'gc>> {
            let needs_update = if let DirtyState::GpuModified(_, area) = self.0.borrow().dirty_state
            {
                area.intersects(read_area)
            } else {
                false
            };
            if needs_update {
                self.sync(renderer);
            }
            self.0.borrow()
        }

        // These methods do not require a sync to complete, as they do not depend on the
        // CPU-side pixels. They are implemented directly on `BitmapRawDataWrapper`, allowing
        // callers to avoid calling sync()

        pub fn height(&self) -> u32 {
            self.0.borrow().height
        }

        pub fn width(&self) -> u32 {
            self.0.borrow().width
        }

        pub fn object2(&self) -> Option<BitmapDataObject<'gc>> {
            self.0.borrow().object2()
        }

        pub fn disposed(&self) -> bool {
            self.0.borrow().disposed
        }

        pub fn transparency(&self) -> bool {
            self.0.borrow().transparency
        }

        pub fn check_valid(
            &self,
            activation: &mut crate::avm2::Activation<'_, 'gc>,
        ) -> Result<(), crate::avm2::Error<'gc>> {
            if self.disposed() {
                Err(crate::avm2::error::make_error_2015(activation))
            } else {
                Ok(())
            }
        }

        pub fn dispose(&self, mc: &Mutation<'gc>) {
            self.0.borrow_mut(mc).dispose();
        }

        pub fn init_object2(&self, mc: &Mutation<'gc>, object: BitmapDataObject<'gc>) {
            self.0.borrow_mut(mc).avm2_object = Some(object);
        }

        pub fn remove_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
            // [NA] Removing is a rare operation, whereas insert is often, and iteration is extremely frequent.
            // The list will typically be 0-1 entries long too, so I think retain is fine for quick iteration.
            self.0
                .borrow_mut(mc)
                .display_objects
                .retain(|c| !std::ptr::eq(c.as_ptr(), callback.as_ptr()))
        }

        pub fn add_display_object(&self, mc: &Mutation<'gc>, callback: DisplayObjectWeak<'gc>) {
            self.0.borrow_mut(mc).display_objects.push(callback);
        }

        pub fn render(
            &self,
            smoothing: bool,
            context: &mut RenderContext<'_, 'gc>,
            pixel_snapping: PixelSnapping,
        ) {
            let mut inner_bitmap_data = self.0.borrow_mut(context.gc());
            if inner_bitmap_data.disposed() {
                return;
            }

            // Note - we do a CPU -> GPU sync, but we do *not* do a GPU -> CPU sync
            // (rendering is done on the GPU, so the CPU pixels don't need to be up-to-date).
            inner_bitmap_data.update_dirty_texture(context.renderer);
            // Mission 138 (B): a BitmapData that cannot get a texture this frame (even after the recovery) is drawn at the
            // next frame that gives it one: its pixels are kept, nothing is replaced or lost (M137: FATAL).
            let handle = if crate::wiiflash_m138::BMP_ON.load(std::sync::atomic::Ordering::Relaxed) {
                match inner_bitmap_data.try_bitmap_handle(context.renderer) {
                    Ok(h) => h,
                    Err(_) => {
                        crate::wiiflash_m138::BMP_DRAW_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        return;
                    }
                }
            } else {
                inner_bitmap_data.bitmap_handle(context.renderer)
            };

            context.commands.render_bitmap(
                handle,
                context.transform_stack.transform(),
                smoothing,
                pixel_snapping,
                inner_bitmap_data.full_region(),
            );
        }

        pub fn can_read(&self, read_area: PixelRegion) -> bool {
            if let DirtyState::GpuModified(_, area) = self.0.borrow().dirty_state {
                !area.intersects(read_area)
            } else {
                true
            }
        }

        #[cfg(feature = "egui")]
        pub fn debug_sync_status(&self) -> std::borrow::Cow<'static, str> {
            match self.0.borrow().dirty_state {
                DirtyState::Clean => std::borrow::Cow::Borrowed("Clean"),
                DirtyState::CpuModified(area) => std::borrow::Cow::Owned(format!(
                    "CPU modified from {}, {} to {}, {}",
                    area.x_min, area.y_min, area.x_max, area.y_max
                )),
                DirtyState::GpuModified(_, area) => std::borrow::Cow::Owned(format!(
                    "GPU modified from {}, {} to {}, {}",
                    area.x_min, area.y_min, area.x_max, area.y_max
                )),
            }
        }

        pub fn is_point_in_bounds(&self, x: i32, y: i32) -> bool {
            x >= 0 && x < self.width() as i32 && y >= 0 && y < self.height() as i32
        }

        pub fn ptr_eq(&self, other: BitmapRawDataWrapper<'gc>) -> bool {
            Gc::ptr_eq(self.0, other.0)
        }
    }
}

pub use wrapper::BitmapRawDataWrapper;

impl std::fmt::Debug for BitmapRawData<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BitmapRawData")
            .field("dirty_state", &self.dirty_state)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("transparency", &self.transparency)
            .field("disposed", &self.disposed)
            .field("bitmap_handle", &self.bitmap_handle)
            .finish()
    }
}

impl<'gc> BitmapRawData<'gc> {
    pub fn new(width: u32, height: u32, transparency: bool, fill_color: u32) -> Self {
        let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
        let fill = Color::bgra_u32(fill_color).to_premultiplied_alpha(transparency);
        let n = width as usize * height as usize;
        let pixels = std::cell::OnceCell::new();
        if !WIIFLASH_M114_LAZY_FILL.load(M114R) || n == 0 {
            let _ = pixels.set(vec![fill; n]);
        } else {
            m114_count(0, n * 4);
        }
        Self {
            pixels,
            m114_fill: fill,
            m118_src: None,
            m118_made: std::cell::Cell::new(0),
                    m125_refill: std::cell::Cell::new(0),
                    m128_w: std::cell::Cell::new(M128_FRAME.load(M114R)),
            m123_bands: std::cell::OnceCell::new(),
            width,
            height,
            transparency,
            disposed: false,
            bitmap_handle: None,
            avm2_object: None,
            display_objects: vec![],
            dirty_state: DirtyState::Clean,
            #[cfg(feature = "egui")]
            egui_texture: Default::default(),
        }
    }

    pub fn new_with_pixels(
        width: u32,
        height: u32,
        transparency: bool,
        pixels: Vec<Color>,
    ) -> Self {
        Self {
            pixels: std::cell::OnceCell::from(pixels),
            m114_fill: Color::default(),
            m118_src: None,
            m118_made: std::cell::Cell::new(0),
                    m125_refill: std::cell::Cell::new(0),
                    m128_w: std::cell::Cell::new(M128_FRAME.load(M114R)),
            m123_bands: std::cell::OnceCell::new(),
            width,
            height,
            transparency,
            bitmap_handle: None,
            avm2_object: None,
            disposed: false,
            dirty_state: DirtyState::Clean,
            display_objects: vec![],
            #[cfg(feature = "egui")]
            egui_texture: Default::default(),
        }
    }

    /// Mission 118 (R6): pixels of a library image, decoded on first use.
    pub fn m118_new_from_source(width: u32, height: u32, transparency: bool, src: crate::character::CompressedBitmap) -> Self {
        m118_count(0, width as usize * height as usize * 4);
        let mut d = Self::new_with_pixels(width, height, transparency, Vec::new());
        d.pixels = std::cell::OnceCell::new();
        d.m118_src = Some(src);
        d
    }

    pub fn disposed(&self) -> bool {
        self.disposed
    }

    pub fn dispose(&mut self) {
        self.m123_drop_bands();
        self.m118_src = None;
        self.width = 0;
        self.height = 0;
        self.pixels = std::cell::OnceCell::from(Vec::new()); // free the CPU pixel buffer
        self.bitmap_handle = None;
        // There's no longer a handle to update
        self.dirty_state = DirtyState::Clean;
        self.disposed = true;
    }

    /// Mission 115: the fill colour as the 4 RGBA bytes a whole-image registration would get for each pixel.
    fn m115_fill_rgba(&self) -> [u8; 4] {
        let one = [self.m114_fill];
        let b = Color::slice_as_rgba(&one);
        [b[0], b[1], b[2], b[3]]
    }

    /// Mission 138 (B): a texture refused at the first attempt gets one bounded recovery (the renderer releases idle
    /// reconstructible textures, `wiiflash_reclaim`) and one retry. Before M138 a refusal here reached
    /// `bitmap_handle`'s expect: beta 1.37 FATAL "Failed to register bitmap: GX texture allocation failed" (FPA World 2).
    pub fn try_bitmap_handle(
        &mut self,
        renderer: &mut dyn RenderBackend,
    ) -> Result<BitmapHandle, ruffle_render::error::Error> {
        if let Some(ref handle) = self.bitmap_handle {
            return Ok(handle.clone());
        }
        let r = self.m138_try_once(renderer);
        if r.is_ok() || !crate::wiiflash_m138::BMP_ON.load(M114R) {
            return r;
        }
        let bytes = self.width as usize * self.height as usize * 4;
        renderer.wiiflash_reclaim(bytes);
        let r = self.m138_try_once(renderer);
        use crate::wiiflash_m138 as m;
        if r.is_ok() {
            m::BMP_RETRY_OK.fetch_add(1, M114R);
        } else if let Some(handle) = self.m1552_register_cells(renderer) {
            self.dirty_state = DirtyState::Clean;
            self.bitmap_handle = Some(handle.clone());
            return Ok(handle);
        } else {
            m::BMP_RETRY_FAIL.fetch_add(1, M114R);
            m::BMP_FAIL_W.store(self.width, M114R);
            m::BMP_FAIL_H.store(self.height, M114R);
        }
        r
    }

    /// Mission 155.2 (F1): the pixels as random-access rows, whatever holds them, for `wiiflash_register_cells`. No
    /// whole-image block: a library image is decoded into bands (dropped afterwards).
    #[cold]
    #[inline(never)]
    fn m1552_register_cells(&mut self, renderer: &mut dyn RenderBackend) -> Option<BitmapHandle> {
        if !crate::wiiflash_m1552::ON.load(M114R) || matches!(self.dirty_state, DirtyState::GpuModified(..)) {
            return None;
        }
        let (w, h) = (self.width, self.height);
        if let Some(p) = self.pixels.get() {
            return renderer.wiiflash_register_cells(&mut M1552PixelRows { px: p, w, h, y: 0 });
        }
        if let Some(b) = self.m123_bands.get() {
            return renderer.wiiflash_register_cells(&mut M123BandRows { b, h, y: 0, dirty: None });
        }
        if let Some(src) = self.m118_src.as_ref() {
            let b = m1552_make_bands(src, w, h)?;
            return renderer.wiiflash_register_cells(&mut M123BandRows { b: &b, h, y: 0, dirty: None });
        }
        renderer.wiiflash_register_cells(&mut M115Uniform { w, h, px: self.m115_fill_rgba() })
    }

    fn m138_try_once(
        &mut self,
        renderer: &mut dyn RenderBackend,
    ) -> Result<BitmapHandle, ruffle_render::error::Error> {

        // Mission 114: a bitmap whose pixels were never made is registered from a temporary uniform image (freed
        // after registration) instead of making its kept buffer.
        if self.pixels.get().is_none() && self.m118_src.is_none() && self.m123_bands.get().is_none() && WIIFLASH_M115_UNIFORM_ROWS.load(M114R) {
            let mut rows = M115Uniform { w: self.width, h: self.height, px: self.m115_fill_rgba() };
            let r = {
                let _tag = crate::memtag::scope(crate::memtag::TEXTURE);
                renderer.wiiflash_register_rows(&mut rows)
            };
            if let Some(r) = r {
                if let Ok(ref handle) = r {
                    WIIFLASH_M115_ROWS_STATS[0].fetch_add(1, M114R);
                    WIIFLASH_M115_ROWS_STATS[1].fetch_add(((self.width as usize * self.height as usize * 4) >> 10) as u32, M114R);
                    self.dirty_state = DirtyState::Clean;
                    self.bitmap_handle = Some(handle.clone());
                }
                return r;
            }
        }
        // Mission 123: never-written library pixels register from their bands, row by row (no whole-image temporary)
        if self.pixels.get().is_none() && (self.m118_src.is_some() || self.m123_bands.get().is_some()) && WIIFLASH_M115_UNIFORM_ROWS.load(M114R) {
            let h = self.height;
            // Mission 123 (c7): bands that already exist (made by pixel reads/copies, or written bands) are used as
            // they are; otherwise the bands are a TEMPORARY for this upload and are dropped when it returns, like
            // the Mission 118 temporary decode (keeping them held up to 4 MiB more for the M118 budget: Run 3 +1.7 MB).
            let m123_tmp: Option<M123Bands>;
            let m123_b: Option<&M123Bands> = if self.m123_bands.get().is_some() {
                self.m123_bands.get()
            } else if WIIFLASH_M123_BANDS.load(M114R) && self.m118_src.is_some() {
                m123_tmp = m1552_make_bands(self.m118_src.as_ref().unwrap(), self.width, self.height);
                m123_tmp.as_ref()
            } else {
                None
            };
            if let Some(b) = m123_b {
                let mut rows = M123BandRows { b, h, y: 0, dirty: None };
                let r = {
                    let _tag = crate::memtag::scope(crate::memtag::TEXTURE);
                    renderer.wiiflash_register_rows(&mut rows)
                };
                if let Some(r) = r {
                    if let Ok(ref handle) = r {
                        self.dirty_state = DirtyState::Clean;
                        self.bitmap_handle = Some(handle.clone());
                    }
                    return r;
                }
            }
        }
        // Mission 123 (E): written bands the renderer could not take as rows: the contiguous buffer, as before
        if self.pixels.get().is_none() && self.m118_src.is_none() && self.m123_bands.get().is_some() {
            self.px_mut();
        }
        // Mission 138 (B): the temporary whole image below (decode or fill) is probed first: refused = Err (the caller
        // recovers, retries once, then defers the draw) instead of the FATAL of an infallible allocation.
        if self.pixels.get().is_none() && !m138_temp_ok(self.width, self.height) {
            return Err(ruffle_render::error::Error::Unimplemented("BitmapData temporary image refused".into()));
        }
        let m114_tmp: Vec<Color>;
        let rgba = match self.pixels.get() {
            Some(p) => Color::slice_as_rgba(p),
            // Mission 118 (R6): never-written source pixels: a temporary decode, not kept
            None if self.m118_src.is_some() => {
                m118_count(4, self.width as usize * self.height as usize * 4);
                m114_tmp = m1552_try_decode(self.m118_src.as_ref().unwrap(), self.width, self.height)
                    .ok_or_else(|| ruffle_render::error::Error::Unimplemented("BitmapData temporary image refused".into()))?;
                Color::slice_as_rgba(&m114_tmp)
            }
            None => {
                let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                let n = self.width as usize * self.height as usize;
                m114_count(6, n * 4);
                m114_tmp = vec![self.m114_fill; n];
                Color::slice_as_rgba(&m114_tmp)
            }
        };
        let bitmap = Bitmap::new(self.width(), self.height(), BitmapFormat::Rgba, rgba);
        let bitmap_handle = {
            let _tag = crate::memtag::scope(crate::memtag::TEXTURE);
            renderer.register_bitmap(bitmap)
        };
        if let Ok(ref handle) = bitmap_handle {
            self.dirty_state = DirtyState::Clean;
            self.bitmap_handle = Some(handle.clone());
        }
        bitmap_handle
    }

    pub fn bitmap_handle(&mut self, renderer: &mut dyn RenderBackend) -> BitmapHandle {
        let (w, h) = (self.width, self.height);
        // Mission 138 (B3): the controlled failure names the bitmap's size (after the recovery in try_bitmap_handle)
        self.try_bitmap_handle(renderer)
            .unwrap_or_else(|e| panic!("Failed to register bitmap {w}x{h}: {e:?}"))
    }

    pub fn transparency(&self) -> bool {
        self.transparency
    }

    pub fn dirty_state(&self) -> &DirtyState {
        &self.dirty_state
    }

    pub fn set_gpu_dirty(
        &mut self,
        gc_context: &Mutation<'gc>,
        sync_handle: Box<dyn SyncHandle>,
        region: PixelRegion,
    ) {
        // Mission 139 (B1): a banded bitmap stays banded (the read-back writes its rows into the bands): no contiguous
        // width * height * 4 buffer for a GPU write (M138: Canabalt 294,400 B FATAL here).
        let keep_bands = crate::wiiflash_m139::B_ON.load(M114R)
            && self.pixels.get().is_none()
            && (self.m123_bands.get().is_some() || m148_on())
            && self.m123_rows_mut().is_some();
        if !keep_bands && (self.m118_src.is_some() || self.m123_bands.get().is_some()) {
            self.px_mut();
        }
        self.dirty_state = DirtyState::GpuModified(sync_handle, region);
        self.inform_display_objects(gc_context);
    }

    pub fn set_cpu_dirty(&mut self, gc_context: &Mutation<'gc>, region: PixelRegion) {
        debug_assert!(region.x_max <= self.width);
        debug_assert!(region.y_max <= self.height);

        #[cfg(feature = "egui")]
        self.egui_texture.borrow_mut().take();

        let inform_changes = match &mut self.dirty_state {
            DirtyState::CpuModified(old_region) => {
                old_region.union(region);
                false
            }
            DirtyState::Clean => {
                self.dirty_state = DirtyState::CpuModified(region);
                true
            }
            DirtyState::GpuModified(_, _) => {
                panic!("Attempted to modify CPU dirty state while GPU sync is in progress!")
            }
        };
        if inform_changes {
            self.inform_display_objects(gc_context);
        }
    }

    /// Mission 114: the pixel buffer, made (every pixel `m114_fill`) on first use.
    #[inline]
    fn px(&self) -> &Vec<Color> {
        match self.pixels.get() {
            Some(p) => p,
            None => self.m114_make_shared(),
        }
    }

    #[inline]
    fn px_mut(&mut self) -> &mut Vec<Color> {
        if self.pixels.get().is_none() {
            self.m114_make_shared();
        }
        self.m128_w.set(M128_FRAME.load(M114R)); // Mission 128 (J): written now
        let r = self.m125_refill.get();
        if r & M125_UNWRITTEN != 0 {
            self.m125_refill.set(r & !M125_UNWRITTEN); // Mission 125 (G5): written since the in-place fill
        }
        self.m123_drop_bands();
        if self.m118_src.is_some() {
            WIIFLASH_M118_DIAG[0].fetch_add(1, M114R);
            self.m118_src = None;
            self.m118_made.set(0);
        }
        self.pixels.get_mut().expect("Mission 114 pixel buffer")
    }

    #[cold]
    #[inline(never)]
    fn m114_make_shared(&self) -> &Vec<Color> {
        self.pixels.get_or_init(|| self.m114_build(Vec::new()))
    }

    /// Mission 139 (B1): the pixel buffer `px`/`px_mut` would make, made now with its memory reserved fallibly (one
    /// block of width * height * 4 bytes: Canabalt 294,400 B, M138 fault sweep FATAL). false = refused, nothing
    /// changed. (A library image without bands is decoded after the reservation succeeded: the decoder's own
    /// temporaries are not covered.)
    pub fn m139_try_pixels(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.pixels.get().is_some() {
            return true;
        }
        let mut v: Vec<Color> = Vec::new();
        {
            let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
            if v.try_reserve_exact(self.width as usize * self.height as usize).is_err() {
                crate::wiiflash_m139::PREP[1].fetch_add(1, Relaxed);
                return false;
            }
        }
        crate::wiiflash_m139::PREP[0].fetch_add(1, Relaxed);
        let v = self.m114_build(v);
        let _ = self.pixels.set(v);
        true
    }

    /// Mission 139 (B1): before a GPU write (draw, applyFilter): a banded bitmap keeps its bands (set_gpu_dirty);
    /// a library image without bands needs its pixel buffer, made now, fallibly (switch m139-prepare-off.txt: true, as
    /// before).
    pub fn m139_prepare_gpu_write(&mut self) -> bool {
        if !crate::wiiflash_m139::B_ON.load(std::sync::atomic::Ordering::Relaxed) || self.pixels.get().is_some() {
            return true;
        }
        if self.m123_bands.get().is_some() && self.m123_rows_mut().is_some() {
            return true;
        }
        // Mission 148: a large bitmap keeps (or gets) row bands for the GPU result instead of one whole buffer
        if m148_on() && self.m148_bands_mut().is_some() {
            return true;
        }
        if self.m118_src.is_some() || self.m123_bands.get().is_some() {
            return self.m139_try_pixels();
        }
        true
    }

    /// Mission 139 (B1): before a GPU->CPU read-back of rows `y0..y1`: the bands of those rows (banded bitmap) or the
    /// pixel buffer, made fallibly. false = refused (the read-back waits; the GPU result stays in the texture).
    pub fn m139_prepare_readback(&mut self, y0: u32, y1: u32) -> bool {
        if !crate::wiiflash_m139::B_ON.load(std::sync::atomic::Ordering::Relaxed) || self.pixels.get().is_some() {
            return true;
        }
        if self.m123_bands.get().is_some()
            && let Some(b) = self.m123_rows_mut()
        {
            return b.m139_prepare_rows(y0, y1);
        }
        // Mission 148: a large never-written bitmap reads the GPU result back into the bands of those rows
        if m148_on() {
            return self.m148_prepare_rows(y0, y1);
        }
        self.m139_try_pixels()
    }

    /// Mission 139 (B2): before a CPU write of rows `y0..y1`: the written bands of those rows, or the pixel buffer
    /// (fallibly). true with the switch m139-prepare-off.txt (as before).
    pub fn m139_prepare_write(&mut self, y0: u32, y1: u32) -> bool {
        if !crate::wiiflash_m139::B_ON.load(std::sync::atomic::Ordering::Relaxed) || self.pixels.get().is_some() {
            return true;
        }
        if let Some(b) = self.m123_rows_mut() {
            return b.m139_prepare_rows(y0, y1);
        }
        self.m139_try_pixels()
    }

    /// Mission 114/139: the pixels of a bitmap without a buffer, built in `v` (reserved by the caller, or empty).
    fn m114_build(&self, mut v: Vec<Color>) -> Vec<Color> {
        {
            if let Some(src) = &self.m118_src {
                m118_count(2, self.width as usize * self.height as usize * 4);
                self.m118_made.set(M118_EPOCH.fetch_add(1, M114R));
                if let Some(b) = self.m123_bands.get() {
                    let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                    WIIFLASH_M123_BAND_STATS[3].fetch_add(1, M114R);
                    v.reserve_exact(self.width as usize * self.height as usize);
                    b.append_to(&mut v);
                    return v;
                }
                drop(v);
                return m118_decode(src, self.width, self.height);
            }
            let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
            let n = self.width as usize * self.height as usize;
            // Mission 123 (E): written bands are the pixels
            if let Some(b) = self.m123_bands.get() {
                WIIFLASH_M123_WBAND_STATS[4].fetch_add(1, M114R);
                WIIFLASH_M148_STATS[6].fetch_add((n * 4 >> 10) as u32, M114R);
                v.reserve_exact(n);
                b.append_to(&mut v);
                return v;
            }
            m114_count(2, n * 4);
            // Mission 125 (G5): made again from a whole fill
            let r = self.m125_refill.get() & !M125_UNWRITTEN;
            self.m125_refill.set(r.saturating_add(1).min(3));
            if v.capacity() >= n {
                v.resize(n, self.m114_fill);
                return v;
            }
            vec![self.m114_fill; n]
        }
    }

    /// Mission 155.2 (H): when no whole-image block can be had now, `f` gets the pixels as random-access rows (a library
    /// image decoded into bands that are dropped afterwards). None = a block is available, or no bands could be made.
    pub fn m1552_rows_if_refused<R>(&self, f: impl FnOnce(&dyn ruffle_render::bitmap::WiiflashRows) -> R) -> Option<R> {
        if !crate::wiiflash_m1552::ON.load(M114R) || self.pixels.get().is_some() || m138_temp_ok(self.width, self.height) {
            return None;
        }
        let (w, h) = (self.width, self.height);
        crate::wiiflash_m1552::TEX_ROWS.fetch_add(1, M114R);
        if let Some(b) = self.m123_bands.get() {
            return Some(f(&M123BandRows { b, h, y: 0, dirty: None }));
        }
        let Some(src) = self.m118_src.as_ref() else {
            return Some(f(&M115Uniform { w, h, px: self.m115_fill_rgba() }));
        };
        let b = m1552_make_bands(src, w, h)?;
        Some(f(&M123BandRows { b: &b, h, y: 0, dirty: None }))
    }

    /// Mission 118: `f(RGBA bytes of the pixels)` without keeping a decode: never-written pixels of a library image
    /// (R6, not decoded yet) are decoded into a temporary that is dropped when `f` returns, and an RGBA decode is
    /// handed over as it is (the same bytes `pixels_rgba` would give, without the second 4-byte-per-pixel copy).
    /// Used by Stage3D texture uploads, which copy the bytes into the texture at once. Switch m118-texupload-off.txt.
    pub fn m118_with_rgba<R>(&self, f: impl FnOnce(&[u8]) -> R) -> R {
        if self.pixels.get().is_none() && WIIFLASH_M118_TEXUPLOAD.load(M114R) {
            if let Some(src) = &self.m118_src {
                m118_count(4, self.width as usize * self.height as usize * 4);
                let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                if let Ok(b) = src.decode() {
                    if b.width() == self.width && b.height() == self.height {
                        if b.format() == ruffle_render::bitmap::BitmapFormat::Rgba {
                            WIIFLASH_M118_TEXUP_DIRECT.fetch_add(1, M114R);
                            return f(b.data());
                        }
                        if b.format() == ruffle_render::bitmap::BitmapFormat::Rgb && WIIFLASH_M119_TEXRGB.load(M114R) {
                            return f(b.data());
                        }
                        let mut v: Vec<Color> = Vec::new();
                        if v.try_reserve_exact(self.width as usize * self.height as usize).is_err() {
                            WIIFLASH_M149_S3D_STATS[2].fetch_add(1, M114R);
                            return f(&[]);
                        }
                        v.extend(b.as_colors().map(Color::from));
                        drop(b);
                        return f(Color::slice_as_rgba(&v));
                    }
                }
                // Mission 155.2 (H): refused memory, not damaged data: as M149 below (no copy, the texture keeps its contents)
                if !m138_temp_ok(self.width, self.height) {
                    WIIFLASH_M149_S3D_STATS[2].fetch_add(1, M114R);
                    return f(&[]);
                }
                // damaged data / wrong size: m118_decode's transparent pixels (and its error count)
                let Some(v) = m1552_try_decode(src, self.width, self.height) else {
                    WIIFLASH_M149_S3D_STATS[2].fetch_add(1, M114R);
                    return f(&[]);
                };
                return f(Color::slice_as_rgba(&v));
            }
        }
        // Mission 149 (C): a banded bitmap (written bands, or bands of a library image) is staged for the upload in a
        // temporary buffer reserved fallibly and dropped after `f` (before M149: `pixels_rgba` made the whole pixel
        // buffer infallibly and KEPT it next to the bands). Refused: `f` gets an empty slice (the renderer's
        // short-source checks skip the copy; the texture keeps its previous contents), counted.
        if self.pixels.get().is_none() && WIIFLASH_M149_S3D_STAGE.load(M114R)
            && let Some(b) = self.m123_bands.get()
        {
            let n = self.width as usize * self.height as usize;
            let mut v: Vec<Color> = Vec::new();
            let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
            if v.try_reserve_exact(n).is_err() {
                WIIFLASH_M149_S3D_STATS[2].fetch_add(1, M114R);
                tracing::error!("WiiFlash M149: Stage3D upload of a {}x{} bitmap refused (no {} KiB staging block)", self.width, self.height, n * 4 >> 10);
                return f(&[]);
            }
            b.append_to(&mut v);
            WIIFLASH_M149_S3D_STATS[0].fetch_add(1, M114R);
            WIIFLASH_M149_S3D_STATS[1].fetch_add((n * 4 >> 10) as u32, M114R);
            return f(Color::slice_as_rgba(&v));
        }
        f(self.pixels_rgba())
    }

    /// Mission 114: true while the pixel buffer has not been made (every pixel is the fill colour).
    pub fn m114_unmade(&self) -> bool {
        self.pixels.get().is_none() && self.m118_src.is_none() && self.m123_bands.get().is_none()
    }

    /// Mission 123: the row bands of never-written library pixels (made on first use), or None (pixels made,
    /// not a library image, switch off, or the bands could not be made).
    pub fn m123_src_bands(&self) -> Option<&M123Bands> {
        if self.pixels.get().is_some() {
            return None;
        }
        // existing bands (a library image's, or written bands: Mission 123 E) are the pixels
        if let Some(b) = self.m123_bands.get() {
            return Some(b);
        }
        if !WIIFLASH_M123_BANDS.load(M114R) {
            return None;
        }
        let src = self.m118_src.as_ref()?;
        let b = m1552_make_bands(src, self.width, self.height)?;
        self.m118_made.set(M118_EPOCH.fetch_add(1, M114R));
        let _ = self.m123_bands.set(b);
        self.m123_bands.get()
    }

    /// Mission 123: row `y` of the pixels (bands when the bitmap has them, else the contiguous buffer).
    #[inline]
    pub fn m123_row(&self, y: u32) -> &[Color] {
        if let Some(b) = self.m123_src_bands() {
            WIIFLASH_M123_BAND_STATS[4].fetch_add(1, M114R);
            return b.row(y);
        }
        // Mission 148: never-written pixels of a large bitmap are read as fill bands (no band made)
        if let Some(b) = self.m148_fill_bands() {
            return b.row(y);
        }
        let w = self.width as usize;
        let o = y as usize * w;
        &self.px()[o..o + w]
    }

    /// Mission 131 (D1b): for a plain full-width copy of source row `sy` to destination row `dy` with `left` rows
    /// still to copy: if both rows start a band of `left` rows or fewer, the destination band shares the source band
    /// and the number of rows done is returned; None = copy the row as usual.
    pub fn m131_share_rows_from(&mut self, src: &BitmapRawData<'_>, dy: u32, sy: u32, left: u32) -> Option<u32> {
        if !WIIFLASH_M131_COW.load(M114R) || self.width != src.width {
            return None;
        }
        let sb = src.m123_src_bands()?;
        let rows = sb.rows;
        if rows == 0 || dy % rows != 0 || sy % rows != 0 {
            return None;
        }
        let n = rows.min(self.height - dy);
        if n > left || rows.min(src.height - sy) != n {
            return None;
        }
        let db = self.m123_rows_mut()?;
        db.m131_share_from((dy / rows) as usize, sb, (sy / rows) as usize).then_some(n)
    }

    fn m123_drop_bands(&mut self) {
        if self.m123_bands.take().is_some() {
            WIIFLASH_M123_BAND_STATS[6].fetch_add(1, M114R);
        }
    }

    /// Mission 123 (E, writebands): the row bands a copy writes into instead of the contiguous buffer, or None (the
    /// caller uses `raw_pixels_mut`): a pixel buffer exists, the switch is off, the bitmap is smaller than
    /// WIIFLASH_M123_WBANDS_MIN, or the bands cannot be made. Never-written pixels become bands in the fill colour; a
    /// library image keeps its bands (the source link ends, as with any write).
    pub fn m123_rows_mut(&mut self) -> Option<&mut M123Bands> {
        self.m128_w.set(M128_FRAME.load(M114R)); // Mission 128 (J): a write
        if self.pixels.get().is_some() || !WIIFLASH_M123_WBANDS.load(M114R) || !WIIFLASH_M123_BANDS.load(M114R) {
            return None;
        }
        if self.m123_bands.get().is_none() {
            let (w, h) = (self.width, self.height);
            if (w as usize) * (h as usize) * 4 < WIIFLASH_M123_WBANDS_MIN {
                return None;
            }
            if self.m118_src.is_some() {
                self.m123_src_bands()?;
                WIIFLASH_M123_WBAND_STATS[1].fetch_add(1, M114R);
            } else {
                let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                let fill = self.m114_fill;
                // Mission 125 (lazybands): no band made until a row in it is written
                if WIIFLASH_M125_LAZYBANDS.load(M114R) {
                    let Some(b) = M123Bands::lazy(w, h, WIIFLASH_M123_BAND_BYTES.load(M114R), fill) else {
                        WIIFLASH_M123_BAND_STATS[7].fetch_add(1, M114R);
                        return None;
                    };
                    WIIFLASH_M123_WBAND_STATS[0].fetch_add(1, M114R);
                    let _ = self.m123_bands.set(b);
                    return self.m123_rows_mut_tail();
                }
                let mut row: Vec<Color> = Vec::new();
                if row.try_reserve_exact(w as usize).is_err() {
                    return None;
                }
                row.resize(w as usize, fill);
                let b = M123Bands::build(w, h, WIIFLASH_M123_BAND_BYTES.load(M114R), &mut |push| {
                    for _ in 0..h {
                        push(&row);
                    }
                    true
                });
                let Some(b) = b else {
                    WIIFLASH_M123_BAND_STATS[7].fetch_add(1, M114R);
                    return None;
                };
                WIIFLASH_M123_WBAND_STATS[0].fetch_add(1, M114R);
                WIIFLASH_M123_BAND_STATS[1].fetch_add(b.bands.len() as u32, M114R);
                WIIFLASH_M123_BAND_STATS[2].fetch_add((b.bytes() >> 10) as u32, M114R);
                let _ = self.m123_bands.set(b);
            }
        } else if self.m118_src.is_some() {
            WIIFLASH_M123_WBAND_STATS[1].fetch_add(1, M114R);
        }
        self.m123_rows_mut_tail()
    }
    /// Mission 148: a never-written large bitmap (no pixels, no library source, no bands) gets a lazy band set in its
    /// fill colour (only the fill row is allocated, width * 4 bytes), readable through `&self`; None otherwise.
    fn m148_fill_bands(&self) -> Option<&M123Bands> {
        if !m148_on() || self.pixels.get().is_some() || self.m118_src.is_some() || !WIIFLASH_M125_LAZYBANDS.load(M114R) {
            return None;
        }
        if let Some(b) = self.m123_bands.get() {
            return Some(b);
        }
        if (self.width as usize) * (self.height as usize) * 4 < WIIFLASH_M123_WBANDS_MIN {
            return None;
        }
        let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
        let b = M123Bands::lazy(self.width, self.height, WIIFLASH_M123_BAND_BYTES.load(M114R), self.m114_fill)?;
        WIIFLASH_M148_STATS[2].fetch_add(1, M114R);
        let _ = self.m123_bands.set(b);
        self.m123_bands.get()
    }

    /// Mission 148: true when the contiguous pixel buffer exists (tests, diagnostics).
    pub fn m148_has_buffer(&self) -> bool {
        self.pixels.get().is_some()
    }

    /// Mission 148: the bands a write goes to instead of the contiguous buffer (None: a pixel buffer exists, a small
    /// bitmap, or the switch is off; the caller writes the buffer as before).
    #[inline]
    pub fn m148_bands_mut(&mut self) -> Option<&mut M123Bands> {
        if self.pixels.get().is_some() || !m148_on() {
            return None;
        }
        let fresh = self.m123_bands.get().is_none() && self.m118_src.is_none();
        let b = self.m123_rows_mut();
        if fresh && b.is_some() {
            WIIFLASH_M148_STATS[1].fetch_add(1, M114R);
        }
        b
    }

    /// Mission 148: `x0..x1` of row `y` for writing: in the bands of a large bitmap, else in the contiguous buffer.
    #[inline]
    pub fn m148_row_mut(&mut self, y: u32, x0: u32, x1: u32) -> &mut [Color] {
        if self.pixels.get().is_none() && m148_on() && self.m148_bands_mut().is_some() {
            let b = self.m123_bands.get_mut().expect("Mission 148 bands");
            return &mut b.row_mut(y)[x0 as usize..x1 as usize];
        }
        let w = self.width as usize;
        let o = y as usize * w;
        &mut self.px_mut()[o + x0 as usize..o + x1 as usize]
    }

    /// Mission 148: makes, fallibly, the memory every write to rows `y0..y1` needs (bands of a large bitmap or the
    /// pixel buffer of a small one), so that the writes allocate nothing. false = refused: the operation must write
    /// nothing (counted).
    /// Mission 149 (I3): bands that hold only the fill colour go back to the lazy state (after a refused operation).
    pub(crate) fn m149_give_back_all(&mut self) {
        if let Some(b) = self.m123_bands.get_mut() {
            let n = b.bands.len();
            b.m148_give_back(0, n);
        }
    }

    pub fn m148_prepare_rows(&mut self, y0: u32, y1: u32) -> bool {
        let y1 = y1.min(self.height);
        if y1 <= y0 || self.pixels.get().is_some() || !m148_on() {
            return true;
        }
        let ok = if m148_on() && self.m148_bands_mut().is_some() {
            WIIFLASH_M148_STATS[0].fetch_add(y1 - y0, M114R);
            self.m123_bands.get_mut().is_some_and(|b| b.m139_prepare_rows(y0, y1))
        } else {
            self.m139_try_pixels()
        };
        if !ok {
            WIIFLASH_M148_STATS[3].fetch_add(1, M114R);
        }
        ok
    }

    fn m123_rows_mut_tail(&mut self) -> Option<&mut M123Bands> {
        if self.m118_src.is_some() {
            WIIFLASH_M118_DIAG[0].fetch_add(1, M114R);
            self.m118_src = None;
            self.m118_made.set(0);
        }
        self.m123_bands.get_mut()
    }

    /// Mission 125 (lazybands): the colour of every pixel of row `y` when the row is in a written band set and its band
    /// has not been made (None otherwise, and with the switch off).
    pub fn m125_unmade_row_fill(&self, y: u32) -> Option<Color> {
        if self.pixels.get().is_some() || !WIIFLASH_M125_LAZYBANDS.load(M114R) {
            return None;
        }
        self.m123_bands.get()?.empty_fill(y)
    }

    /// Mission 123: bytes held in bands (0 = none).
    pub fn m123_band_bytes(&self) -> usize {
        self.m123_bands.get().map_or(0, |b| b.bytes())
    }

    pub fn pixels(&self) -> &[Color] {
        self.px()
    }

    pub fn pixels_rgba(&self) -> &[u8] {
        Color::slice_as_rgba(self.px())
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn full_region(&self) -> PixelRegion {
        PixelRegion::for_whole_size(self.width(), self.height())
    }

    pub fn is_point_in_bounds(&self, x: i32, y: i32) -> bool {
        x >= 0 && x < self.width() as i32 && y >= 0 && y < self.height() as i32
    }


    /// Mission 148 (E) scanline flood fill (the same 4-connected pixels as Ruffle's per-pixel fill, one seed per run),
    /// Mission 149 (E1): every allocation fallible: the row of each run is prepared (its band made or unshared) before
    /// it is written; the seed list and an undo list of written runs grow by try_reserve. A refusal restores every
    /// written run to `expected` (each overwritten pixel had exactly that colour; its row is made, so the restore
    /// allocates nothing) and returns None: the bitmap is unchanged, the refusal counted. Some(dirty region) = filled.
    /// WIIFLASH_M149_FILL off = M148's fill (infallible).
    pub fn m149_flood_fill(&mut self, x: u32, y: u32, expected: Color, replace: Color) -> Option<PixelRegion> {
        let (w, h) = (self.width, self.height);
        let fallible = WIIFLASH_M149_FILL.load(M114R);
        let mut dirty = PixelRegion::for_pixel(x, y);
        let mut seeds: Vec<(u32, u32)> = Vec::new();
        let mut undo: Vec<(u32, u32, u32)> = Vec::new();
        if fallible && seeds.try_reserve(64).is_err() {
            m149_fill_refused();
            return None;
        }
        seeds.push((x, y));
        let mut refused = false;
        'fill: while let Some((sx, sy)) = seeds.pop() {
            if self.get_pixel32_raw(sx, sy) != expected {
                continue;
            }
            let mut l = sx;
            while l > 0 && self.get_pixel32_raw(l - 1, sy) == expected {
                l -= 1;
            }
            let mut r = sx;
            while r + 1 < w && self.get_pixel32_raw(r + 1, sy) == expected {
                r += 1;
            }
            if fallible && (undo.try_reserve(1).is_err() || !self.m148_prepare_rows(sy, sy + 1)) {
                refused = true;
                break 'fill;
            }
            self.set_pixel32_row_raw(l, r + 1, sy, replace);
            if fallible {
                undo.push((sy, l, r + 1));
            }
            dirty.encompass(l, sy);
            dirty.encompass(r, sy);
            for ny in [sy.wrapping_sub(1), sy + 1] {
                if ny >= h {
                    continue;
                }
                let mut in_run = false;
                for nx in l..=r {
                    let m = self.get_pixel32_raw(nx, ny) == expected;
                    if m && !in_run {
                        if fallible && seeds.try_reserve(1).is_err() {
                            refused = true;
                            break 'fill;
                        }
                        seeds.push((nx, ny));
                    }
                    in_run = m;
                }
            }
        }
        if refused {
            for &(ry, rl, rr) in undo.iter().rev() {
                self.set_pixel32_row_raw(rl, rr, ry, expected);
            }
            drop(undo);
            drop(seeds);
            // bands this fill made that hold only the fill colour again go back to the lazy state (M148 give-back)
            if let Some(b) = self.m123_bands.get_mut() {
                let n = b.bands.len();
                b.m148_give_back(0, n);
            }
            m149_fill_refused();
            return None;
        }
        Some(dirty)
    }

    #[inline]
    pub fn set_pixel32_raw(&mut self, x: u32, y: u32, color: Color) {
        // Mission 148: a large bitmap without a pixel buffer is written in its row bands
        if self.pixels.get().is_none() {
            // Mission 149 (D1): existing written bands, inline (band lookup by multiply, no call); the rest out of line
            if self.m118_src.is_none() && m148_on() {
                if let Some(b) = self.m123_bands.get_mut() {
                    assert!(x < self.width && y < self.height, "pixel index out of range");
                    self.m128_w.set(M128_FRAME.load(M114R)); // Mission 128 (J): a write
                    b.row_mut(y)[x as usize] = color;
                    return;
                }
            }
            return self.m149_set_pixel_slow(x, y, color);
        }
        let i = (x + y * self.width) as usize;
        self.px_mut()[i] = color;
    }

    /// Mission 149 (D1): `set_pixel32_raw` without a pixel buffer and without written bands (M148's code, unchanged).
    #[inline(never)]
    fn m149_set_pixel_slow(&mut self, x: u32, y: u32, color: Color) {
        if m148_on() {
            assert!(x < self.width && y < self.height, "pixel index out of range");
            if self.m118_src.is_none() {
                self.m128_w.set(M128_FRAME.load(M114R)); // Mission 128 (J): a write
            }
            self.m148_row_mut(y, x, x + 1)[0] = color;
            return;
        }
        let i = (x + y * self.width) as usize;
        self.px_mut()[i] = color;
    }

    #[inline]
    pub fn set_pixel32_row_raw(&mut self, x1: u32, x2: u32, y: u32, color: Color) {
        if self.pixels.get().is_none() && m148_on() {
            self.m148_row_mut(y, x1, x2).fill(color);
            return;
        }
        let p1 = (x1 + y * self.width) as usize;
        let p2 = (x2 + y * self.width) as usize;
        let slice = &mut self.px_mut()[p1..p2];
        slice.fill(color);
    }

    #[inline]
    pub fn fill(&mut self, color: Color) {
        // Mission 114: a whole-bitmap fill drops the buffer (made again, in this colour, on first use).
        if WIIFLASH_M114_LAZY_FILL.load(M114R) && self.width as usize * self.height as usize != 0 {
            // Mission 125 (G5): a bitmap refilled and written again and again keeps its buffer (filled in place)
            let r = self.m125_refill.get();
            if WIIFLASH_M125_REFILL.load(M114R) && r & 3 >= 2 && self.m118_src.is_none() && self.m123_bands.get().is_none() {
                if r & M125_UNWRITTEN == 0 {
                    if let Some(p) = self.pixels.get_mut() {
                        p.fill(color);
                        self.m114_fill = color;
                        self.m125_refill.set(r | M125_UNWRITTEN);
                        WIIFLASH_M125_REFILL_STATS[0].fetch_add(1, M114R);
                        WIIFLASH_M125_REFILL_STATS[1].fetch_add((p.len() * 4 / 1024) as u32, M114R);
                        return;
                    }
                } else {
                    WIIFLASH_M125_REFILL_STATS[2].fetch_add(1, M114R);
                }
                self.m125_refill.set(0);
            }
            if let Some(p) = self.pixels.take() {
                m114_count(4, p.capacity() * 4);
            }
            self.m123_drop_bands();
            self.m118_src = None;
            self.m118_made.set(0);
            self.m114_fill = color;
            return;
        }
        self.px_mut().fill(color);
    }

    #[inline]
    pub fn get_pixel32_raw(&self, x: u32, y: u32) -> Color {
        let i = (x + y * self.width()) as usize;
        match self.pixels.get() {
            Some(p) => p[i],
            // Mission 149 (D1): existing bands, inline (the M148 statistics only with M148 off, as before)
            None if WIIFLASH_M148_BANDS.load(M114R) && self.m123_bands.get().is_some() => {
                assert!(x < self.width && y < self.height, "pixel index out of range");
                let Some(b) = self.m123_bands.get() else { unreachable!() };
                b.row(y)[x as usize]
            }
            None => self.m149_get_pixel_slow(x, y),
        }
    }

    /// Mission 149 (D1): `get_pixel32_raw` without a pixel buffer and without bands yet (M148's code, unchanged).
    #[inline(never)]
    fn m149_get_pixel_slow(&self, x: u32, y: u32) -> Color {
        let i = (x + y * self.width()) as usize;
        match self.pixels.get() {
            Some(p) => p[i],
            None if self.m118_src.is_some() || self.m123_bands.get().is_some() => match self.m123_src_bands() {
                Some(b) => {
                    assert!(x < self.width && y < self.height, "pixel index out of range");
                    // Mission 148: no atomic read-modify-write per pixel once bands are common (counted with M148 off)
                    if !WIIFLASH_M148_BANDS.load(M114R) {
                        WIIFLASH_M123_BAND_STATS[5].fetch_add(1, M114R);
                    }
                    b.row(y)[x as usize]
                }
                None => self.px()[i],
            },
            None => {
                assert!(i < self.width as usize * self.height as usize, "pixel index out of range");
                self.m114_fill
            }
        }
    }

    pub fn raw_pixels_mut(&mut self) -> &mut Vec<Color> {
        self.px_mut()
    }

    pub fn raw_pixels(&self) -> &[Color] {
        self.px()
    }

    // Updates the data stored with our `BitmapHandle` if this `BitmapRawData`
    // is dirty
    pub fn update_dirty_texture(&mut self, renderer: &mut dyn RenderBackend) {
        // Mission 138 (B): no texture yet and none can be made now: nothing to update (the pixels stay as they are and
        // the next draw or update tries again); M137 ended the program here.
        let handle = if crate::wiiflash_m138::BMP_ON.load(M114R) {
            match self.try_bitmap_handle(renderer) {
                Ok(h) => h,
                Err(_) => return,
            }
        } else {
            self.bitmap_handle(renderer)
        };
        // Mission 123 (E): written bands update the texture row by row (the whole image), else make the buffer
        if matches!(self.dirty_state, DirtyState::CpuModified(_)) && self.pixels.get().is_none() && self.m118_src.is_none() {
            if let Some(b) = self.m123_bands.get() {
                if WIIFLASH_M115_UNIFORM_ROWS.load(M114R) {
                    // Mission 144 (C19): the written region, so that the backend refreshes only the tiles it touches
                    let dirty = match &self.dirty_state {
                        DirtyState::CpuModified(r) if r.x_min < r.x_max.min(self.width) && r.y_min < r.y_max.min(self.height) => {
                            Some([r.x_min, r.y_min, r.x_max.min(self.width) - r.x_min, r.y_max.min(self.height) - r.y_min])
                        }
                        _ => None,
                    };
                    let mut rows = M123BandRows { b, h: self.height, y: 0, dirty };
                    if let Some(r) = renderer.wiiflash_update_rows(&handle, &mut rows) {
                        if let Err(e) = r {
                            tracing::error!("Failed to update dirty bitmap {:?}: {:?}", handle, e);
                            // Mission 139 (A): the texture still has the old pixels: stay dirty, the next use retries
                            if m139_keep_dirty() {
                                return;
                            }
                        } else {
                            WIIFLASH_M123_WBAND_STATS[3].fetch_add(1, M114R);
                        }
                        self.dirty_state = DirtyState::Clean;
                        return;
                    }
                }
                self.px_mut();
            }
        }
        match &self.dirty_state {
            DirtyState::CpuModified(region) => {
                // Mission 115: an unmade buffer updates through the backend's rows (one colour), when it can.
                if self.pixels.get().is_none() && self.m118_src.is_none() && self.m123_bands.get().is_none() && WIIFLASH_M115_UNIFORM_ROWS.load(M114R) {
                    let mut rows = M115Uniform { w: self.width, h: self.height, px: self.m115_fill_rgba() };
                    if let Some(r) = renderer.wiiflash_update_rows(&handle, &mut rows) {
                        if let Err(e) = r {
                            tracing::error!("Failed to update dirty bitmap {:?}: {:?}", handle, e);
                            if m139_keep_dirty() {
                                return;
                            }
                        } else {
                            WIIFLASH_M115_ROWS_STATS[2].fetch_add(1, M114R);
                            WIIFLASH_M115_ROWS_STATS[3].fetch_add(((self.width as usize * self.height as usize * 4) >> 10) as u32, M114R);
                        }
                        self.dirty_state = DirtyState::Clean;
                        return;
                    }
                }
                // Mission 138 (B): temporary image refused: the texture keeps its old pixels this time, the state stays
                // dirty and the next draw or update tries again (M137: FATAL in the infallible allocation).
                if self.pixels.get().is_none() && !m138_temp_ok(self.width, self.height) {
                    crate::wiiflash_m138::BMP_DRAW_DEFERRED.fetch_add(1, M114R);
                    return;
                }
                // Mission 114: an unmade buffer (whole-bitmap fill) updates from a temporary uniform image.
                let m114_tmp: Vec<Color>;
                let rgba = match self.pixels.get() {
                    Some(p) => Color::slice_as_rgba(p),
                    None if self.m118_src.is_some() => {
                        m118_count(4, self.width as usize * self.height as usize * 4);
                        let Some(v) = m1552_try_decode(self.m118_src.as_ref().unwrap(), self.width, self.height) else {
                            crate::wiiflash_m138::BMP_DRAW_DEFERRED.fetch_add(1, M114R);
                            return; // still dirty: the next draw or update tries again
                        };
                        m114_tmp = v;
                        Color::slice_as_rgba(&m114_tmp)
                    }
                    None => {
                        let _tag = crate::memtag::scope(crate::memtag::BITMAPDATA);
                        let n = self.width as usize * self.height as usize;
                        m114_count(6, n * 4);
                        m114_tmp = vec![self.m114_fill; n];
                        Color::slice_as_rgba(&m114_tmp)
                    }
                };
                if let Err(e) = renderer.update_texture(
                    &handle,
                    Bitmap::new(self.width(), self.height(), BitmapFormat::Rgba, rgba),
                    *region,
                ) {
                    tracing::error!("Failed to update dirty bitmap {:?}: {:?}", handle, e);
                    // Mission 139 (A): M138 marked it clean here, so the texture kept stale pixels for good
                    if m139_keep_dirty() {
                        return;
                    }
                }
                self.dirty_state = DirtyState::Clean
            }
            DirtyState::Clean | DirtyState::GpuModified(_, _) => {}
        }
    }

    fn inform_display_objects(&self, gc_context: &Mutation<'gc>) {
        for object in &self.display_objects {
            if let Some(object) = object.upgrade(gc_context) {
                object.invalidate_cached_bitmap();
            }
        }
    }

    pub fn object2(&self) -> Option<BitmapDataObject<'gc>> {
        self.avm2_object
    }

    pub fn init_object2(&mut self, object: BitmapDataObject<'gc>) {
        self.avm2_object = Some(object);
    }
}

pub enum IBitmapDrawable<'gc> {
    BitmapData(BitmapData<'gc>),
    DisplayObject(DisplayObject<'gc>),
}

impl IBitmapDrawable<'_> {
    pub fn bounds(&self) -> Rectangle<Twips> {
        match self {
            IBitmapDrawable::BitmapData(bmd) => Rectangle {
                x_min: Twips::ZERO,
                x_max: Twips::from_pixels(bmd.width() as f64),
                y_min: Twips::ZERO,
                y_max: Twips::from_pixels(bmd.height() as f64),
            },
            IBitmapDrawable::DisplayObject(o) => o.bounds(BoundsMode::Engine),
        }
    }
}

#[instrument(level = "debug", skip_all)]
/// Mission 139 (A): one row (`row` = 0 for the region's top row) of a GPU read-back: the same bytes and conversions as
/// `copy_pixels_to_bitmapdata` gives that row.
fn copy_row_to_bitmapdata(write: &mut BitmapRawData, data: &[u8], area: PixelRegion, row: u32) {
    let y = area.y_min + row;
    if y >= area.y_max {
        return;
    }
    let opaque = !write.transparency();
    // Mission 139 (B1): one row at a time into the bands of a banded bitmap or the pixel buffer (prepared by
    // m139_prepare_readback: no allocation here), instead of set_pixel32_raw per pixel
    if crate::wiiflash_m139::B_ON.load(M114R) {
        let (x0, x1) = (area.x_min as usize, area.x_max as usize);
        let dst: &mut [Color] = if write.pixels.get().is_none() && write.m123_bands.get().is_some() {
            match write.m123_rows_mut() {
                Some(b) => &mut b.row_mut(y)[x0..x1],
                None => {
                    let w = write.width as usize;
                    &mut write.px_mut()[y as usize * w + x0..y as usize * w + x1]
                }
            }
        } else {
            let w = write.width as usize;
            &mut write.px_mut()[y as usize * w + x0..y as usize * w + x1]
        };
        for (d, c) in dst.iter_mut().zip(data.chunks_exact(4)) {
            *d = Color::rgba(c[0], c[1], c[2], if opaque { 255 } else { c[3] });
        }
        return;
    }
    for x in area.x_min..area.x_max {
        let ind = ((x - area.x_min) as usize) * 4;
        let a = if opaque { 255 } else { data[ind + 3] };
        write.set_pixel32_raw(x, y, Color::rgba(data[ind], data[ind + 1], data[ind + 2], a));
    }
}

/// Mission 139 (A): rollback switch m139-recovery-off.txt = the M138 behaviour (texture update errors mark clean).
fn m139_keep_dirty() -> bool {
    crate::wiiflash_m139::A_ON.load(M114R)
}

fn copy_pixels_to_bitmapdata(
    write: &mut BitmapRawData,
    buffer: &[u8],
    buffer_width: u32,
    area: PixelRegion,
) {
    let buffer_width_pixels = buffer_width / 4;

    for y in area.y_min..area.y_max {
        for x in area.x_min..area.x_max {
            // note: this order of conversions helps llvm realize the index is 4-byte-aligned
            let ind = (((x - area.x_min) + (y - area.y_min) * buffer_width_pixels) as usize) * 4;

            // TODO(mid): optimize this A LOT
            let r = buffer[ind];
            let g = buffer[ind + 1usize];
            let b = buffer[ind + 2usize];
            let a = if write.transparency() {
                buffer[ind + 3usize]
            } else {
                255
            };

            let nc = Color::rgba(r, g, b, a);

            // Ignore the original color entirely - the blending (including alpha)
            // was done by the renderer when it wrote over the previous texture contents.
            write.set_pixel32_raw(x, y, nc);
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum ThresholdOperation {
    Equals,
    NotEquals,
    LessThan,
    LessThanOrEquals,
    GreaterThan,
    GreaterThanOrEquals,
}

impl ThresholdOperation {
    pub fn from_wstr(str: &WStr) -> Option<Self> {
        if str == b"==" {
            Some(Self::Equals)
        } else if str == b"!=" {
            Some(Self::NotEquals)
        } else if str == b"<" {
            Some(Self::LessThan)
        } else if str == b"<=" {
            Some(Self::LessThanOrEquals)
        } else if str == b">" {
            Some(Self::GreaterThan)
        } else if str == b">=" {
            Some(Self::GreaterThanOrEquals)
        } else {
            None
        }
    }

    pub fn matches(&self, value: u32, masked_threshold: u32) -> bool {
        match self {
            ThresholdOperation::Equals => value == masked_threshold,
            ThresholdOperation::NotEquals => value != masked_threshold,
            ThresholdOperation::LessThan => value < masked_threshold,
            ThresholdOperation::LessThanOrEquals => value <= masked_threshold,
            ThresholdOperation::GreaterThan => value > masked_threshold,
            ThresholdOperation::GreaterThanOrEquals => value >= masked_threshold,
        }
    }
}

#[cfg(test)]
mod m114_lazy_tests {
    use super::*;

    /// Mission 149 (D1): the reciprocal band lookup equals the division for every row of every band height a bitmap
    /// can have (rows 1..=8192, heights up to 8191, plus tall 1-pixel-wide bitmaps that fall back to division).
    #[test]
    fn m149_band_of_is_exact() {
        for rows in 1u32..=8192 {
            for height in [1u32, 2, 3, 255, 1501, 8191] {
                let inv = M123Bands::inv_for(rows, height);
                let b = M123Bands { rows, inv, width: 3, bands: Vec::new(), height, fill_row: Box::new([]) };
                for y in 0..height {
                    let (k, o) = b.band_of(y);
                    assert_eq!((k as u32, o as u32), (y / rows, (y % rows) * 3), "rows {rows} height {height} y {y}");
                }
            }
        }
        for (rows, height) in [(8192u32, 16_777_215u32), (2, 16_777_215), (8191, 524_288)] {
            let inv = M123Bands::inv_for(rows, height);
            let b = M123Bands { rows, inv, width: 1, bands: Vec::new(), height, fill_row: Box::new([]) };
            for y in (0..height).step_by(997).chain([height - 1]) {
                assert_eq!(b.band_of(y).0 as u32, y / rows, "rows {rows} height {height} y {y}");
            }
        }
    }

    /// Mission 114 (O2): a buffer made on first use holds exactly what the constructor used to make.
    #[test]
    fn lazy_buffer_matches_the_constructor_buffer() {
        let (w, h) = (7u32, 5u32);
        let fill = 0x80_20_40_60u32;
        let expect = Color::bgra_u32(fill).to_premultiplied_alpha(true);
        let mut b = BitmapRawData::new(w, h, true, fill);
        // reads of an unmade buffer return the fill colour without making it
        assert_eq!(b.get_pixel32_raw(6, 4), expect);
        assert!(b.m114_unmade() || !WIIFLASH_M114_LAZY_FILL.load(M114R));
        assert_eq!(b.pixels(), vec![expect; (w * h) as usize].as_slice());
        assert!(!b.m114_unmade());
        b.set_pixel32_raw(1, 2, Color::from(0x11223344u32));
        assert_eq!(b.get_pixel32_raw(1, 2), Color::from(0x11223344u32));
        // a whole fill drops the buffer; the next access makes it in the new colour
        let c2 = Color::from(0xff00ff00u32);
        b.fill(c2);
        assert_eq!(b.get_pixel32_raw(1, 2), c2);
        b.set_pixel32_row_raw(0, 3, 4, expect);
        let mut want = vec![c2; (w * h) as usize];
        for x in 0..3 {
            want[(x + 4 * w) as usize] = expect;
        }
        assert_eq!(b.raw_pixels(), want.as_slice());
        assert_eq!(b.pixels_rgba().len(), (w * h * 4) as usize);
    }

    /// Mission 125 (G5): repeated whole fills + writes give the same pixels with the in-place refill on and off; the
    /// buffer is kept while the bitmap is written between fills and dropped again after an idle fill.
    #[test]
    fn m125_refill_same_pixels_on_and_off() {
        let (w, h) = (9u32, 6u32);
        let run = |on: bool| -> (Vec<Vec<Color>>, Vec<bool>) {
            let mut got = Vec::new();
            let mut unmade = Vec::new();
            let mut b = BitmapRawData::new(w, h, true, 0x40_10_20_30);
            for round in 0..12u32 {
                WIIFLASH_M125_REFILL.store(on, M114R);
                let c = Color::from(0xff00_0000u32 | round.wrapping_mul(0x0012_3457));
                b.fill(c);
                unmade.push(b.m114_unmade());
                // rounds 8 and 9: the bitmap is filled but not written (idle)
                if !(8..10).contains(&round) {
                    b.set_pixel32_raw(round % w, round % h, Color::from(0x8000_0000u32 | round));
                    b.set_pixel32_row_raw(1, 4, (round + 1) % h, c);
                }
                got.push(b.raw_pixels().to_vec());
            }
            (got, unmade)
        };
        let (off, off_unmade) = run(false);
        let (on, on_unmade) = run(true);
        WIIFLASH_M125_REFILL.store(true, M114R);
        assert_eq!(on, off);
        if WIIFLASH_M114_LAZY_FILL.load(M114R) {
            assert!(off_unmade.iter().all(|u| *u), "M114: every whole fill drops the buffer");
            // rounds 0-1 make the buffer again twice; from round 2 the fills are in place; round 9 finds it unwritten
            // since round 8's fill and drops it; then two more refills before in-place again
            assert!(on_unmade[0] && on_unmade[1] && !on_unmade[2] && !on_unmade[8] && on_unmade[9], "{on_unmade:?}");
        }
    }

    /// Mission 125 (lazybands): a never-written bitmap written in row bands (the copyPixels path) gives the same rows,
    /// the same contiguous buffer and the same pixel reads with lazy bands on and off; with lazy bands only the
    /// written bands exist.
    #[test]
    fn m125_lazy_bands_same_pixels_on_and_off() {
        let (w, h) = (300u32, 301u32); // 361,200 B >= WIIFLASH_M123_WBANDS_MIN; 27 rows per band, last band 4 rows
        let run = |lazy: bool| -> (Vec<Vec<Color>>, Vec<Color>, Vec<Color>, usize) {
            WIIFLASH_M125_LAZYBANDS.store(lazy, M114R);
            let mut b = BitmapRawData::new(w, h, true, 0x40_10_20_30);
            let mut rng = 0x1234_5678u32;
            for k in 0..40u32 {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // rows 0..30 (bands 0-1) and the last rows (last band) only
                let y = if k % 2 == 0 { rng % 30 } else { h - 1 - rng % 4 };
                let x = rng % (w - 10);
                let bands = b.m123_rows_mut().expect("bands");
                for (i, px) in bands.row_mut(y)[x as usize..x as usize + 10].iter_mut().enumerate() {
                    *px = Color::from(rng ^ i as u32);
                }
            }
            let bytes = b.m123_band_bytes();
            // rows 30..h-4 lie in bands never written: with lazy bands they report the fill colour (copies that
            // would not change them leave them unmade); written bands and the eager set report None
            let fill = Color::bgra_u32(0x40_10_20_30).to_premultiplied_alpha(true);
            for y in [0u32, 29, 53, h - 1] {
                assert_eq!(b.m125_unmade_row_fill(y), None, "y {y}");
            }
            for y in [60u32, 150, h - 5] {
                assert_eq!(b.m125_unmade_row_fill(y), lazy.then_some(fill), "y {y}");
            }
            let rows: Vec<Vec<Color>> = (0..h).map(|y| b.m123_row(y).to_vec()).collect();
            let reads: Vec<Color> = (0..h).step_by(7).map(|y| b.get_pixel32_raw(y % w, y)).collect();
            let all = b.raw_pixels().to_vec();
            (rows, reads, all, bytes)
        };
        let (r0, p0, a0, b0) = run(false);
        let (r1, p1, a1, b1) = run(true);
        WIIFLASH_M125_LAZYBANDS.store(true, M114R);
        assert_eq!(r1, r0);
        assert_eq!(p1, p0);
        assert_eq!(a1, a0);
        if WIIFLASH_M123_WBANDS.load(M114R) && WIIFLASH_M123_BANDS.load(M114R) {
            // eager: every band; lazy: bands 0, 1 and the last (27 + 27 + 4 rows) + the fill row
            assert_eq!(b0, (w * h * 4) as usize);
            assert_eq!(b1, ((27 + 27 + 4) * w * 4 + w * 4) as usize, "{b1}");
        }
    }

    #[test]
    #[should_panic]
    fn unmade_read_out_of_range_still_panics() {
        let b = BitmapRawData::new(3, 3, false, 0);
        let _ = b.get_pixel32_raw(0, 3);
    }
}

/// Mission 130 (A1/E1, diagnostic census): pixel storage of one BitmapData (reads only).
///
/// # Safety
/// As `crate::avm2::object::m130_census_visit`.
#[cfg(feature = "wiiflash_census")]
pub unsafe fn m130_census_visit<'gc>(c: &mut crate::wiiflash_m130_census::Census<'gc>, name: &'static str, ptr: *const ()) {
    if name != core::any::type_name::<gc_arena::lock::RefLock<BitmapRawData<'gc>>>() {
        return;
    }
    let l = unsafe { &*(ptr as *const gc_arena::lock::RefLock<BitmapRawData<'gc>>) };
    let Ok(b) = l.try_borrow() else { return };
    c.bitmaps += 1;
    let nominal = b.width as u64 * b.height as u64 * 4;
    c.bitmap_nominal += nominal;
    let px = b.pixels.get().map_or(0, |p| p.capacity() as u64 * 4);
    c.bitmap_pixels += px;
    let bands = b.m123_band_bytes() as u64;
    c.bitmap_bands += bands;
    let handle = b.bitmap_handle.is_some();
    c.bitmap_handles += handle as u64;
    let src = match &b.m118_src {
        None => 0u8,
        Some(crate::character::CompressedBitmap::WiiflashGpu { .. }) => {
            c.bitmap_gpu_src += 1;
            2
        }
        Some(_) => {
            c.bitmap_lib_src += 1;
            1
        }
    };
    {
        let w = b.width as usize;
        let mut rows: Vec<&[Color]> = Vec::new();
        if let Some(p) = b.pixels.get() {
            if w > 0 {
                rows.extend(p.chunks_exact(w));
            }
        } else if let Some(bs) = b.m123_bands.get() {
            for y in 0..b.height {
                if bs.bands[(y / bs.rows) as usize].is_some() {
                    rows.push(bs.row(y));
                }
            }
        }
        let mut prev: Option<&[Color]> = None;
        for r in rows {
            let x = &mut c.bitmap_cx;
            x[0] += r.len() as u64;
            x[1] += 1;
            if r.iter().all(|p| *p == r[0]) {
                x[2] += 1;
            }
            if prev == Some(r) {
                x[3] += 1;
            }
            let mut runs = 1u64;
            for i in 1..r.len() {
                runs += (r[i] != r[i - 1]) as u64;
            }
            x[4] += runs;
            x[5] += r.iter().filter(|p| p.alpha() == 0).count() as u64;
            prev = Some(r);
        }
    }
    if nominal >= 16 * 1024 && c.bitmap_big.len() < 400 {
        c.bitmap_big.push((b.width, b.height, px, bands, handle, src));
    }
}
