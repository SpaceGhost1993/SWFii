// This lint is helpful, but right now we have too many instances of it.
// TODO: Remove this once all instances are fixed.
#![allow(clippy::needless_pass_by_ref_mut)]
// This lint is good in theory, but in AVMs we often need to do `let x = args.get(0); let y = args.get(1);` etc.
// It'd make those much less readable and consistent.
#![allow(clippy::get_first)]

#[macro_use]
mod display_object;
pub use display_object::{StageAlign, StageDisplayState, StageScaleMode};
pub use display_object::morph_shape::{M133_MORPH_DROP as WIIFLASH_M133_MORPH_DROP, M133_MORPH_LAZY as WIIFLASH_M133_MORPH_LAZY}; // WiiFlash Mission 133 (M2)

#[macro_use]
extern crate num_derive;

#[macro_use]
mod avm1;
mod avm2;
pub use avm2::bytearray::{wiiflash_m149_compress, WIIFLASH_M149_ZLIB, WIIFLASH_M149_ZLIB_REFUSED}; // WiiFlash Mission 149 (E4)
pub use avm2::{WIIFLASH_M116_LAZY_ABC, WIIFLASH_M116_LAZY_COUNTS, WIIFLASH_M117_CLASS_DOMAIN}; // WiiFlash Missions 116 (R3), 117 (C3)
mod avm_rng;
mod binary_data;
pub mod bitmap;
/// WiiFlash Mission #7: memory attribution tags (overlay addition).
pub mod memtag;
/// WiiFlash Mission #7: bounded cache of parsed DefineShape records (overlay addition).
pub mod shape_cache;
pub mod wiiflash_m133_tree; // WiiFlash Mission 133: display-list text dump (PC harness diagnostics)
mod character;
pub mod context;
pub mod context_menu;
mod drawing;
mod ecma_conversions;
pub mod events;
pub mod focus_tracker;
pub mod font;
mod frame_lifecycle;
pub mod fte;
mod html;
mod input;
mod library;
pub use library::{WIIFLASH_M149_LIBRARY, WIIFLASH_M149_LIBRARY_N}; // WiiFlash Mission 149 (E4) switch + counter
pub mod limits;
pub mod loader;
mod local_connection;
mod net_connection;
mod orphan_manager;
pub mod pixel_bender;
mod player;
mod prelude;
pub mod socket;
mod streams;
pub mod string;
mod system_properties;
pub mod tag_utils;
mod tessellation_cache;
pub mod timer;
mod types;
mod vminterface;

pub mod backend;
pub mod compatibility_rules;
pub mod config;
#[cfg(feature = "egui")]
pub mod debug_ui;
pub mod external;
pub mod i18n;
pub mod stub;

pub use context_menu::ContextMenuItem;
pub use events::PlayerEvent;
pub use indexmap;
pub use loader::LoadBehavior;
pub use player::{Player, PlayerBuilder, PlayerMode, PlayerRuntime, StaticCallstack};
pub use player::{WIIFLASH_M59_GC_PACING, WIIFLASH_M59_PACING}; // WiiFlash Mission 59
pub use player::WIIFLASH_M118_PICK_LOG; // WiiFlash Mission 118 (diagnostic)
pub use regress::WIIFLASH_M118_NATIVE_ORDER as WIIFLASH_M118_REGEX; // WiiFlash Mission 118 (regress-m118 patch)
pub use avm2::dynamic_map::WIIFLASH_M118_HASH_ORDER; // WiiFlash Mission 118 (platform-independent for..in order)
pub use avm1::{WIIFLASH_M100_AVM1, WIIFLASH_M100_STR_COUNTS}; // WiiFlash Mission 100
pub use avm1::wiiflash_m143 as wiiflash_m143_pcode; // WiiFlash Mission 143 (A2): predecoded AVM1 streams
pub use avm1::wiiflash_m145_native; // WiiFlash Mission 145 (B): native PowerPC AVM1
pub use ruffle_common::duration::FloatDuration;
pub use ruffle_render::backend::ViewportDimensions;
pub use swf;
pub use swf::Color;
pub use ttf_parser;

/// WiiFlash Mission 51 compatibility switches (Wii and PC). On by default; the PC harness turns them off with
/// WIIFLASH_M51_OFF for A/B runs.
pub mod wiiflash_m51 {
    /// unloadMovie() keeps a clip's "load event already ran" state (display_object/movie_clip.rs
    /// transform_to_unloaded_state), so onClipEvent(load) does not run a second time for the emptied clip.
    pub static UNLOAD_KEEPS_LOAD_STATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
}

/// WiiFlash Mission 52 (memory).
pub mod wiiflash_m52 {
    /// When a cacheAsBitmap/filter cache must change size, its old texture is released before the new one is
    /// created (display_object.rs BitmapCache::update) instead of after, so both are never held at once. The old
    /// contents are discarded either way (a resized cache is always re-rendered).
    pub static CACHE_FREE_BEFORE_RESIZE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
}

/// WiiFlash Mission 51: PC investigation probe only (not compiled for the Wii). Evaluates AVM1 variable paths
/// (GetVariable syntax, e.g. "_global.oGameControl.enemyArr.length") with `_root` as the target, the same lookup a
/// GetVariable action does, and returns each value as a string ("<error>" when the lookup throws).
#[cfg(not(target_os = "rvl-ios"))]
pub mod wiiflash_m51_probe {
    use crate::avm1::Value;
    use crate::display_object::TDisplayObject;
    use crate::string::AvmString;
    pub fn watch(ctx: &mut crate::context::UpdateContext<'_>, paths: &[String]) -> Vec<String> {
        let Some(root) = ctx.stage.root_clip() else { return vec!["<no root>".into(); paths.len()] };
        // "hover": path of the interactive object Ruffle currently picks under the mouse (or "-").
        use crate::display_object::TInteractiveObject;
        let hover = ctx
            .mouse_data
            .hovered
            .map(|o| o.as_displayobject().path().to_string())
            .unwrap_or_else(|| "-".into());
        if root.object1().is_none() {
            return vec!["<no avm1 root>".into(); paths.len()];
        }
        crate::avm1::Avm1::run_with_stack_frame_for_display_object(root, ctx, |act| {
            paths
                .iter()
                .map(|p| {
                    if p == "hover" {
                        return hover.clone();
                    }
                    // "bounds:<path>": stage-pixel engine bounds of the display object at <path> (x0,y0,x1,y1).
                    if let Some(rest) = p.strip_prefix("bounds:") {
                        let name = AvmString::new_utf8(act.gc(), rest);
                        let v: Option<Value<'_>> = act.get_variable(name).ok().map(|v| v.into());
                        let d = v.and_then(|v| v.as_object(act)).and_then(|o| o.as_display_object());
                        return match d {
                            Some(d) => {
                                let b = d.world_bounds(crate::display_object::BoundsMode::Engine);
                                format!(
                                    "{:.0},{:.0},{:.0},{:.0}",
                                    b.x_min.to_pixels(),
                                    b.y_min.to_pixels(),
                                    b.x_max.to_pixels(),
                                    b.y_max.to_pixels()
                                )
                            }
                            None => "-".into(),
                        };
                    }
                    let name = AvmString::new_utf8(act.gc(), p);
                    match act.get_variable(name) {
                        Ok(v) => {
                            let v: Value<'_> = v.into();
                            v.coerce_to_string(act).map(|s| s.to_string()).unwrap_or_else(|_| "<error>".into())
                        }
                        Err(_) => "<error>".into(),
                    }
                })
                .collect()
        })
    }
}

/// WiiFlash Mission 49: PC measurement probe only (not compiled for the Wii). Registers every bitmap character of the
/// loaded movies through `MovieLibrarySource::bitmap_handle` (the path shape tessellation uses for bitmap fills; the
/// handle is cached in the character as usual), largest first, so a harness can measure the whole-game peak with the
/// large bitmaps decoded on top of the resident game. Returns (bitmap characters, registered).
#[cfg(not(target_os = "rvl-ios"))]
pub mod wiiflash_m49_probe {
    use ruffle_render::bitmap::BitmapSource;
    /// mode 0: all, largest first; 1: all, largest last (worst case: big decode on top of the rest); 2: largest only.
    pub fn register_all_bitmaps(ctx: &mut crate::context::UpdateContext<'_>, mode: u8) -> (usize, usize) {
        let mut ids = Vec::new();
        for movie in ctx.library.known_movies().collect::<Vec<_>>() {
            if let Some(lib) = ctx.library.library_for_movie(movie) {
                let src = crate::library::MovieLibrarySource { library: lib };
                for &id in lib.characters().keys() {
                    if let Some(s) = src.bitmap_size(id) {
                        ids.push((s.width as u64 * s.height as u64, movie, id));
                    }
                }
            }
        }
        ids.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
        match mode {
            1 => ids.reverse(),
            2 => ids.truncate(1),
            _ => {}
        }
        let mut ok = 0;
        for &(_, movie, id) in &ids {
            if let Some(lib) = ctx.library.library_for_movie(movie) {
                let src = crate::library::MovieLibrarySource { library: lib };
                ok += src.bitmap_handle(id, &mut *ctx.renderer).is_some() as usize;
            }
        }
        (ids.len(), ok)
    }
}

/// The newest Flash Player version known to Ruffle.
pub const NEWEST_PLAYER_VERSION: u8 = 51;

/// The default Flash Player version that Ruffle will emulate.
pub const DEFAULT_PLAYER_VERSION: u8 = 32;

/// Path to the raw playerglobal ABC, for use as an `asc.jar` import library.
pub const PLAYERGLOBAL_ABC_PATH: &str = env!("RUFFLE_PLAYERGLOBAL_ABC_PATH");

pub mod wiiflash_profile;
pub mod wiiflash_m138; // Mission 138 (B): allocation-failure resilience (switches + counters)
pub mod wiiflash_m139; // Mission 139 (A): exact allocation recovery (switches + counters)
pub mod wiiflash_m155; // Mission 155: switches + counters (quiet walks, ...)
#[cfg(not(target_os = "rvl-ios"))]
pub mod wiiflash_m156_probe; // Mission 156: read-only AVM2 look for the PC gameplay tests
pub mod wiiflash_m1552; // Mission 155.2 (A/H): AVM2 lists on a broken-up heap
pub mod wiiflash_m156;
pub mod wiiflash_m150; // Mission 150: switches + counters (draw sync, ...)
pub mod wiiflash_m151r; // Mission 151 continuation: draw failure reporting
pub mod wiiflash_m142; // Mission 142 (E): verifier + PNG rows (switches + counters)
pub mod wiiflash_m140; // Mission 140
pub mod wiiflash_m146; // Mission 146 (A): localized display-list invalidation (M112 lookup cache)
pub mod wiiflash_m127; // Mission 127 (C3): moderated growth of large Vector/Array stores
pub mod wiiflash_m128; // Mission 128: AVM2 execution (stack-cached fast run)
pub mod wiiflash_m129; // Mission 129: AVM2 execution switches
#[cfg(feature = "wiiflash_census")]
pub mod wiiflash_m130_census; // Mission 130 (A1): diagnostic object census
pub mod wiiflash_ppc; // Mission 128 (E1): PowerPC encoder + interpreter for the AVM2 JIT
pub use avm2::wiiflash_m128_jit; // Mission 128 (E): experimental AVM2 JIT (switches, stats)
/// WiiFlash Mission 123: the library-image types, for the player crate's band tests.
pub mod wiiflash_m123 {
    pub use crate::character::{AssetBytes, CompressedBitmap, LosslessBitmap};
}
pub mod wiiflash_inputlog;

/// WiiFlash Mission 60: PC-only cache invalidation trace (M60_CACHE_TRACE=1); see display_object.rs.
#[cfg(not(target_os = "rvl-ios"))]
pub mod wiiflash_m60_trace {
    use std::cell::{Cell, RefCell};
    thread_local! {
        static DEPTH: Cell<u32> = const { Cell::new(0) };
        static ORIGIN: RefCell<String> = const { RefCell::new(String::new()) };
    }
    pub fn enabled() -> bool {
        static E: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *E.get_or_init(|| std::env::var_os("M60_CACHE_TRACE").is_some())
    }
    /// true for the outermost call (the object that changed).
    pub fn enter() -> bool {
        DEPTH.with(|d| { let v = d.get(); d.set(v + 1); v == 0 })
    }
    pub fn exit() {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
    pub fn set_origin(s: String) {
        ORIGIN.with(|o| *o.borrow_mut() = s);
    }
    pub fn cached_invalidated(cached: &str, first: bool) {
        ORIGIN.with(|o| println!("{} cached={} origin={}", if first { "m60inv" } else { "m60inv2" }, cached, o.borrow()));
    }
}

pub mod wiiflash_push;

/// WiiFlash Mission 97: display-tree path epoch (switch + counters for the player crate).
pub use crate::display_object::wiiflash_m97_path;

/// WiiFlash Mission 109: AVM1 interpreter-core switches and counters (README, Mission 109).
pub mod wiiflash_m109;
pub mod wiiflash_m110;
pub mod wiiflash_m120; // Mission 120: AS3 memory diet switches
pub mod wiiflash_m121; // Mission 121: cooperative escape from long work (HOME on STILL LOADING)
pub mod wiiflash_m111;
pub mod wiiflash_m112;
