"""Mission 152 copy of thread_guard_m141.py. Two reviewed additions (review 2026-12-24, host.c):
 (Mission 155.1, review 2026-12-27: started in __wrap_SYS_PreMain, before libogc's first IOS request, on a static stack; as before main joins it.)
 main: one LWP thread (wf_boot_watch, 16 KiB heap stack) only after a clean restart; it returns when the start-up steps
   are done, main joins it (LWP_JoinThread) and frees the stack before the Rust runtime starts.
 ho_run: the worker of the supervised hand-off (32 KiB heap stack), at most one per hand-off step, never joined or
   detached: it exists only after the last game was unloaded and the process image is about to be replaced; a step that
   does not return leaves its worker suspended. New check: ho_run is called by wiiflash_m116_go only."""
r"""Mission 141 copy of thread_guard_m118.py: + reviewed spawn site wii::m141_crash_save (FATAL-screen crash report)."""
r"""Mission 116.2 copy of thread_guard_m1161.py (no new threads in 116.2). Mission 116.1 copy of thread_guard_m111.py. Reviewed additions: src/m1161.rs start_watchdog creates two std threads
(m1161-watchdog, m1161-log) once per process, only after a clean restart. Neither is detached: on a healthy restart
the watchdog joins the logger, then ends, and the game list joins the watchdog (m1161::reap); in recovery neither
ends (the process restarts or exits). The handle drops the guard sees in start_watchdog are spawn-failure / never-
reached paths of the never-ending recovery branch."""
r"""Mission 110 copy of thread_guard_m106.py. One reviewed addition: wgx_set_overlap (crates/gx_renderer/c/wiigx.c)
may call LWP_CreateThread. It creates the M110 flip thread ov_main once (guarded by ov_thread == LWP_THREAD_NULL), on a
static 16 KiB stack, and ov_main never returns (infinite loop), so it never exits or needs a join/detach."""
r"""Mission 106 copy of thread_guard_m99.py (no logic change). --lto also applies to the M106 codegen-units 1 build
(SWFii-avm1-m106-cgu1, no LTO), which inlines the reviewed spawn sites the same way."""
r"""Mission 99 copy: adds --lto (the codegen-units 1 + fat LTO comparison build inlines reviewed spawn sites into
their callers: create_worker into MpscWorker::start, start_watchdog and the player spawn into the extern
wiiflash_player_run; accepted only with --lto, and wiiflash_player_run must then hold exactly 2 Thread::new calls)."""
r"""Mission 98 copy of thread_guard_m97.py."""
"""Mission 92 copy of thread_guard_m48.py (only change: also recognises spawn sites named
<std::thread::builder::Builder>::spawn_unchecked::<owner::{closure}>, see spawn_site).
Mission 48: static thread-lifecycle guard for a linked Wii ELF (and optionally the source tree it was built from).

Fails (exit 1) when a build gains a thread-creation or detach path that has not been reviewed. Checks:
 1. every caller of std's <Thread>::new (pthread_create's only caller) is one of the reviewed std spawn sites;
 2. every function that can detach a std thread (<Thread as Drop>::drop, i.e. a JoinHandle dropped unjoined) is
    one of the reviewed ones (watchdog: intended, never exits; finish_session: drop glue of an Option already taken,
    always None at run time; MpscWorker::start: jpeg-decoder multithreaded worker, unreachable since M47);
 3. jpeg-decoder's MpscWorker::start has no direct caller (only the dyn Worker vtable, built for Multithreaded only);
 4. libogc LWP threads: LWP_CreateThread called only by KEYBOARD_Init / WPAD_Init, KThreadPrepare only by
    LWP_CreateThread / __syscall_thread_create;
 5. pthread_detach is still libsysbase's ENOSYS stub (informational: if a future libogc implements detach, the
    leak class disappears and this guard should be revisited);
 6. with --src DIR: DIR/jpeg-decoder-wii keeps the M47 immediate-worker patch and DIR/Cargo.toml applies it.
usage: thread_guard_m48.py <elf> [--src DIR]"""
import collections
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent)); import buildenv  # SWFii repo: devkitPro location
OD = str(buildenv.devkitpro() / 'devkitPPC/bin/powerpc-eabi-objdump') + buildenv.EXE
elf = sys.argv[1]
SPAWN_OK = {
    'jpeg_decoder::worker::multithreaded::create_worker',
    'wiiflash_memory_player::audio::spawn_mixer_thread',
    'wiiflash_memory_player::wii::finish_session',
    'wiiflash_memory_player::wii::start_watchdog',
    'wiiflash_memory_player::wii::wiiflash_player_run',
    'wiiflash_memory_player::m1161::start_watchdog',
    # Mission 141 (I): the crash-report writer, spawned only on the FATAL screen (the process ends there); its
    # JoinHandle is forgotten (std::mem::forget: no drop, so no detach path) and the hook waits at most 2 s for it.
    'wiiflash_memory_player::wii::m141_crash_save',
}
DETACH_OK = {'<jpeg_decoder::worker::multithreaded::MpscWorker as jpeg_decoder::worker::Worker>::start',
             'wiiflash_memory_player::wii::finish_session', 'wiiflash_player_run',
             'wiiflash_memory_player::m1161::start_watchdog',
             # Mission 116.1: the watchdog closure owns the logger's JoinHandle; its drop glue runs only when spawning
             # the watchdog fails (out of memory): the logger's channel closes, it ends, and at most one 32 KiB stack
             # is left once per process. Normal path: joined; recovery: never dropped.
             'core::ptr::drop_glue::<std::thread::lifecycle::spawn_unchecked<wiiflash_memory_player::m1161::start_watchdog::{closure#1}, ()>::{closure#1}>'}
LWP_OK = {'KEYBOARD_Init', 'WPAD_Init', 'wgx_set_overlap', '__wrap_SYS_PreMain', 'ho_run',
          # Mission 156 (L), reviewed 2026-12-30: the crash-report writer. At most once per process (m144k::crash_stack
          # hands its stack out once, by an atomic swap), on 32 KiB reserved at boot (nothing allocated, nothing leaked),
          # only on the FATAL screen, after which the process exits. The caller check below keeps it there.
          'wiiflash_m156_start'}
PREP_OK = {'LWP_CreateThread', '__syscall_thread_create'}

txt = subprocess.run([OD, '-d', '-C', '--no-show-raw-insn', elf], capture_output=True, text=True, timeout=900).stdout
head = re.compile(r'^([0-9a-f]+) <(.+)>:$')
br = re.compile(r'\s(bl|b)\s+([0-9a-f]+) <(.+?)(\+0x[0-9a-f]+)?>$')
callers = collections.defaultdict(set)
body = collections.defaultdict(list)
fn = None
for line in txt.splitlines():
    m = head.match(line)
    if m:
        fn = m.group(2)
        continue
    if fn in ('pthread_detach', 'wiiflash_player_run'):  # Mission 99: player_run body for --lto
        body[fn].append(line)
    m = br.search(line)
    if m and fn and m.group(4) is None and m.group(3) != fn:
        callers[m.group(3)].add(fn)

fails, notes = [], []


def spawn_site(c):
    m = re.match(r'std::thread::lifecycle::spawn_unchecked::<(.+?)::\{closure', c)
    # Mission 92: the same spawn path when LLVM inlines lifecycle::spawn_unchecked into the generic
    # Builder::spawn_unchecked (one copy per spawned closure); the reviewed site is the closure's owner function.
    m = m or re.match(r'<std::thread::builder::Builder>::spawn_unchecked::<(.+?)::\{closure', c)
    return m.group(1) if m else c


new = callers.get('<std::sys::thread::unix::Thread>::new', set())
sites = {spawn_site(c) for c in new}
if '--lto' in sys.argv:
    # Mission 99: LTO inlining of the reviewed sites (see the docstring).
    lto_map = {'<jpeg_decoder::worker::multithreaded::MpscWorker as jpeg_decoder::worker::Worker>::start': 'jpeg_decoder::worker::multithreaded::create_worker'}
    if 'wiiflash_player_run' in sites:
        n = sum(1 for l in body.get('wiiflash_player_run', []) if 'bl' in l and '<std::sys::thread::unix::Thread>::new>' in l)
        notes.append(f'LTO: wiiflash_player_run calls Thread::new {n} times (start_watchdog + player thread expected: 2)')
        if n == 2:
            lto_map['wiiflash_player_run'] = 'wiiflash_memory_player::wii::wiiflash_player_run'
        else:
            fails.append(f'LTO: wiiflash_player_run calls Thread::new {n} times, expected 2')
    notes.append(f'LTO name mapping applied: {sorted(k for k in lto_map if k in sites)}')
    sites = {lto_map.get(x, x) for x in sites}
notes.append(f'std spawn sites ({len(sites)}): {sorted(sites)}')
for s in sites - SPAWN_OK:
    fails.append(f'unreviewed std thread spawn site: {s}')
det = callers.get('<std::sys::thread::unix::Thread as core::ops::drop::Drop>::drop', set())
notes.append(f'detach (JoinHandle drop) sites ({len(det)}): {sorted(det)}')
for d in det - DETACH_OK:
    fails.append(f'unreviewed JoinHandle drop (detach) site: {d}')
mp = callers.get('<jpeg_decoder::worker::multithreaded::MpscWorker as jpeg_decoder::worker::Worker>::start', set())
if mp:
    fails.append(f'jpeg-decoder MpscWorker::start has direct callers: {sorted(mp)}')
notes.append(f'MpscWorker::start direct callers: {sorted(mp) or "none (vtable only)"}')
for api, ok in (('LWP_CreateThread', LWP_OK), ('KThreadPrepare', PREP_OK)):
    cs = callers.get(api, set())
    notes.append(f'{api} callers: {sorted(cs)}')
    for c in cs - ok:
        fails.append(f'unreviewed {api} caller: {c}')
ho = callers.get('ho_run', set())
notes.append(f'ho_run callers: {sorted(ho)}')
for c in ho - {'wiiflash_m116_go'}:
    fails.append(f'ho_run (hand-off worker) called outside the hand-off: {c}')
cw = callers.get('wiiflash_m156_start', set())
notes.append(f'wiiflash_m156_start callers: {sorted(cw)}')
for c in cw:
    if not ('oom_hook' in c or 'm141_crash_save' in c):
        fails.append(f'wiiflash_m156_start (crash-report writer) called outside the FATAL path: {c}')
pd = '\n'.join(body.get('pthread_detach', []))
notes.append('pthread_detach: ' + ('ENOSYS stub (li r3,88)' if 'li      r3,88' in pd else 'CHANGED - revisit the detach analysis'))

if '--src' in sys.argv:
    src = Path(sys.argv[sys.argv.index('--src') + 1])
    p = src / 'third_party/jpeg-decoder/src/decoder.rs'
    dec = p.read_text(encoding='utf8') if p.exists() else ''
    ok1 = 'const WIIFLASH_IMMEDIATE_ONLY: bool = true;' in dec and 'return PreferWorkerKind::Immediate;' in dec
    ok2 = 'jpeg-decoder = { path = "third_party/jpeg-decoder" }' in (src / 'Cargo.toml').read_text(encoding='utf8')
    notes.append(f'source: immediate-worker patch present {ok1}; Cargo [patch] applies it {ok2}')
    if not (ok1 and ok2):
        fails.append('M47 jpeg-decoder immediate-worker patch missing from the source tree')
for n in notes:
    print('  ' + n)
print('THREAD GUARD ' + ('PASSED' if not fails else 'FAILED'))
for f in fails:
    print('  FAIL ' + f)
sys.exit(1 if fails else 0)
