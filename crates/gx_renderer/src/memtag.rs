//! Mission #7: GX-backend side of the memory attribution tags. Same numbering
//! as ruffle_core::memtag; 0 = "not set" (the allocator then uses the core tag).
use std::cell::Cell;

pub const TEXTURE: u8 = 6;
pub const SHAPE_BUFFERS: u8 = 7;
pub const OFFSCREEN: u8 = 8;
pub const FILTER: u8 = 9;
/// Mission 62: the PC-only model of the Wii's EFB (SoftDevice render-to-texture); = ruffle_core::memtag::HARNESS, so the
/// allocation event log and the Wii heap model treat it as PC-only memory.
pub const PC_MODEL: u8 = 15;

thread_local! {
    static CURRENT: Cell<u8> = const { Cell::new(0) };
}

pub fn current() -> u8 {
    CURRENT.try_with(|c| c.get()).unwrap_or(0)
}

pub struct Scope(u8);

impl Drop for Scope {
    fn drop(&mut self) {
        let _ = CURRENT.try_with(|c| c.set(self.0));
    }
}

#[must_use]
pub fn scope(tag: u8) -> Scope {
    Scope(CURRENT.try_with(|c| c.replace(tag)).unwrap_or(0))
}
