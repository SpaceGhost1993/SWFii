//! Mission 155 switches and export line (ActionScript 3 execution).
//! Runtime switches (empty files in SD:/wiiflash/; PC: environment variables):
//!   m155-off.txt         every M155 change that has a switch off (= beta 1.54); PC WIIFLASH_M155_OFF
//!   m155-walk-off.txt    every goto walks the whole stage again; WIIFLASH_M155_WALK_OFF
//!   m155-events-off.txt  frame events nobody listens to are created again; WIIFLASH_M155_EVENTS_OFF
//!   m155-native-off.txt  small native methods are called with their own activation again; WIIFLASH_M155_NATIVE_OFF
//!   m155-fold-off.txt    branches on constants stay in ActionScript 3 code; WIIFLASH_M155_FOLD_OFF
//!   m155-small-off.txt   small ActionScript 3 methods always get an activation; WIIFLASH_M155_SMALL_OFF
//!   m155-shader-off.txt  Stage3D programs run in the interpreter, not compiled to PowerPC; WIIFLASH_M155_SHADER_OFF
//!   m155-gcahead-off.txt the garbage collector looks at each object the moment it is found; WIIFLASH_M155_GCAHEAD_OFF
//!   m155-flat-off.txt     Stage3D: the pixel program is evaluated at every vertex also when only its coordinate varies
//!   m155-vary-off.txt     Stage3D vertices store all 10 varyings
//!   m155-types-off.txt    every ActionScript 3 type check walks the class chain
//!   m155-gcyield-off.txt  forced collections every 30 loops while memory is low, also when they free nothing
//!   m155-gcearly-off.txt  no early start in short slices for the collections that low memory forces
//!   m155-restartcheck-off.txt  Restart Game loads again without the memory check
//!   m155-loops-off.txt   no compiled ActionScript 3 loops (default: on, after a self-test of generated code on this console)
//! PC only: WIIFLASH_M155_WALK_VERIFY checks every skipped subtree.
use ruffle_core::wiiflash_m128_jit as j;
use ruffle_core::wiiflash_m155 as m;
use std::sync::atomic::Ordering::Relaxed;

/// I1: Restart Game / a changed start file settle and check the memory as a launch from the list does.
pub static RESTART_CHECK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// I1: the game now closing was left with Restart Game. A memory restart then hands the controls in effect to the new process
/// (one-time file beside the saved controls), which starts the game without asking for the controller again.
pub static RESUME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn resume_file(identity: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("sd:/wiiflash/config/controls/{identity}-restart.txt"))
}

fn apply(off: &dyn Fn(&str) -> bool) {
    let all = !off("");
    m::WALK.store(all && !off("walk"), Relaxed);
    m::QUIET_EVENTS.store(all && !off("events"), Relaxed);
    m::LEAN_NATIVE.store(all && !off("native"), Relaxed);
    wiiflash_gx::s3djit::DEFAULT.store(all && !off("shader"), Relaxed);
    gc_arena::WIIFLASH_AHEAD.store(all && !off("gcahead"), Relaxed);
    wiiflash_gx::s3d::M155_VARY.store(all && !off("vary"), Relaxed);
    wiiflash_gx::s3d::M155_FLAT.store(all && !off("flat"), Relaxed);
    RESTART_CHECK.store(all && !off("restartcheck"), Relaxed);
    crate::m94::M155_YIELD.store(all && !off("gcyield"), Relaxed);
    crate::m94::M155_EARLY.store(all && !off("gcearly"), Relaxed);
    // E2: compiled loops, after the code generator's self-test on this machine
    let loops = all && !off("loops");
    if loops && j::SELFTEST.load(Relaxed) == 0 {
        println!("[M155] {}", j::selftest());
    }
    j::LOOPS.store(loops && j::SELFTEST.load(Relaxed) == 1, Relaxed);
    m::TYPES.store(all && !off("types"), Relaxed);
    m::SMALL.store(all && !off("small"), Relaxed);
    m::FOLD.store(all && !off("fold"), Relaxed);
}

pub fn read_env() {
    apply(&|n| std::env::var_os(if n.is_empty() { "WIIFLASH_M155_OFF".to_string() } else { format!("WIIFLASH_M155_{}_OFF", n.to_uppercase()) }).is_some());
    crate::m94::M155_EARLY_TEST.store(std::env::var("WIIFLASH_M155_EARLY_TEST").ok().and_then(|v| v.parse().ok()).unwrap_or(0), Relaxed);
    m::WALK_VERIFY.store(std::env::var_os("WIIFLASH_M155_WALK_VERIFY").is_some(), Relaxed);
}

pub fn read_switches_in(dir: &str) {
    apply(&|n| crate::devcfg::marker_in(dir, &if n.is_empty() { "m155-off.txt".to_string() } else { format!("m155-{n}-off.txt") }));
}

pub fn line() -> String {
    m::line()
}
