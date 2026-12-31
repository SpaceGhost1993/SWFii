"""Link the WiiFlash interactive Ruffle player into out/boot.dol (separate from the headless
diagnostic, the Rust std diagnostic and the no_std smoke test; all untouched).
Read-only use of the devkitPro tools and libraries (tools/buildenv.py finds them)."""
import os, subprocess, sys, shutil
from pathlib import Path
here = Path(__file__).resolve().parent
plat = here / 'platform' / 'wii'
sys.path.insert(0, str(here / 'tools'))
import buildenv
DKP = buildenv.devkitpro().as_posix()
X = buildenv.EXE
out = here / 'out'
# Mission 99: WIIFLASH_VARIANT=lto links target-lto into out/lto (see build.py).
VAR = os.environ.get('WIIFLASH_VARIANT', '')
if VAR:
    out = out / VAR
out.mkdir(parents=True, exist_ok=True)
(here / 'logs').mkdir(exist_ok=True)
env = os.environ.copy(); env.update(DEVKITPRO=DKP, DEVKITPPC=DKP + '/devkitPPC')
bin_ = DKP + '/devkitPPC/bin/'
gcc = bin_ + 'powerpc-eabi-gcc' + X
flags = ['-mrvl', '-mcpu=750', '-meabi', '-mhard-float', '-O2', '-Wall', '-Wextra',
         '-I', DKP + '/libogc/include', '-I', str(plat), '-I', str(here / 'crates' / 'gx_renderer' / 'c'), '-DHW_RVL']
# Mission 116.1 (H9): the C boot banner comes from VERSION.toml (the same source as the Rust strings and meta.xml).
sys.path.insert(0, str(here / 'tools'))
import swfii_version
VERSION = swfii_version.version(VAR)
STAMP = swfii_version.read_stamp(VAR)   # Mission 133 (P0): build.py's stamp; must also be inside the Rust staticlib
# Mission 136: the Mission 135.1 development keyboard ring (host.c swfii_dev_kbd) is compiled into DEVELOPMENT builds only
# (every variant except the tester/release one); the tester build must not contain it (checked after linking).
DEV_INPUT = VAR not in ('tester', 'public', 'compact')  # Mission 145: the public build has no dev ring either
if DEV_INPUT:
    flags.append('-DSWFII_DEV_INPUT=1')
flags.append('-DSWFII_BANNER="' + VERSION['banner'] + ' (build #' + STAMP + ')' + (' DEV-INPUT' if DEV_INPUT else '') + '"')
# Mission 112 (O7): WIIFLASH_VARIANT=order = the STANDARD staticlib (target/, same machine code) linked with the hot
# functions of the real-Wii profile placed first (out/order/order.txt, written by tools/order_m112.py; GNU ld 2.46
# --section-ordering-file). Comparison build only (app folder SWFii-avm1-m112-order); behaviour identical by construction.
ORDER = []
if VAR == 'order':
    staticlib = here / 'target' / 'wii' / 'release' / 'libwiiflash_memory_player.a'
    ORDER = ['-Wl,--section-ordering-file,' + str(out / 'order.txt')]
else:
    staticlib = here / ('target-' + VAR if VAR else 'target') / 'wii' / 'release' / 'libwiiflash_memory_player.a'
commands = [
    [gcc, *flags, '-c', str(plat / 'wiiflash_sysbase.c'), '-o', str(out / 'wiiflash_sysbase.o')],
    [gcc, *flags, '-c', str(here / 'crates' / 'gx_renderer' / 'c' / 'wiigx.c'), '-o', str(out / 'wiigx.o')],
    [gcc, *flags, *(['-DWF_SITES'] if os.environ.get('WIIFLASH_SITES') else []), '-c', str(here / 'host.c'), '-o', str(out / 'host.o')],
    [gcc, '-mrvl', '-mcpu=750', '-meabi', '-mhard-float',
     str(out / 'host.o'), str(out / 'wiigx.o'), str(out / 'wiiflash_sysbase.o'), str(staticlib),
     '-L', DKP + '/libogc/lib/wii', '-Wl,-Map,' + str(out / 'memory-player.map'), '-Wl,--gc-sections', '-Wl,--wrap=_sbrk_r,--wrap=__syscall_thread_create,--wrap=__syscall_clock_gettime,--wrap=sqrtf,--wrap=sqrt,--wrap=SYS_PreMain', '-Wl,--wrap=_malloc_r,--wrap=_free_r,--wrap=_realloc_r,--wrap=_memalign_r,--wrap=_calloc_r',  # Mission 115 O(1) in-use count (host.c)
     *ORDER,  # Mission 47 trace (host.c)
            
     '-Wl,--start-group', '-lwiikeyboard', '-lwiiuse', '-lbte', '-lfat', '-logc', '-lm', '-lc', '-lsysbase', '-lgcc',
     '-Wl,--end-group', '-o', str(out / 'memory-player.elf')],
    [bin_ + 'powerpc-eabi-size' + X, str(out / 'memory-player.elf')],
    [DKP + '/tools/bin/elf2dol' + X, str(out / 'memory-player.elf'), str(out / 'boot.dol')],
]
log_path = here / 'logs' / 'link.txt'
rc = 0
with log_path.open('w', encoding='utf-8') as log:
    for c in commands:
        log.write(subprocess.list2cmdline(c) + '\n'); log.flush()
        p = subprocess.run(c, cwd=here, env=env, stdout=log, stderr=subprocess.STDOUT)
        if p.returncode:
            rc = p.returncode
            break
print(log_path.read_text(encoding='utf-8', errors='replace')[-6000:])
if rc:
    sys.exit(rc)
# Mission 116.1 (H9): boot.dol must carry this variant's version strings (C banner and Rust build id/title).
_dol = (out / 'boot.dol').read_bytes()
for _k in ('banner', 'build_id', 'title'):
    assert VERSION[_k].encode() in _dol, f'boot.dol lacks VERSION.toml {_k}: {VERSION[_k]!r}'
assert (VERSION['tag'] + ' #' + STAMP).encode() in _dol, f'boot.dol lacks build stamp #{STAMP}: the staticlib is not from the last build.py run'
print('VERSION CHECK PASSED:', VERSION['build_id'], 'build #' + STAMP)
# Mission 136: dev keyboard ring present exactly in development builds.
_nm = subprocess.run([bin_ + 'powerpc-eabi-nm' + X, str(out / 'memory-player.elf')], capture_output=True, text=True).stdout
_ring = [l for l in _nm.splitlines() if l.endswith(' swfii_dev_kbd')]
assert bool(_ring) == DEV_INPUT and (b'SWKB' in _dol or b'BKWS' in _dol or not DEV_INPUT), f'dev keyboard ring check failed: {_ring} DEV_INPUT={DEV_INPUT}'
print('DEV INPUT CHECK PASSED:', ('ring ' + _ring[0].split()[0]) if _ring else 'no dev ring (tester)')

# ---- Mission #5 safety check: the AI DMA interrupt path must not use the FPU
# (interrupt handlers do not save FP state) or call anything (no locks, no
# allocation, no panics). Disassemble the callback chain and fail the build otherwise.
import re
objdump = bin_ + 'powerpc-eabi-objdump' + X
nm = subprocess.run([bin_ + 'powerpc-eabi-nm' + X, '-S', str(out / 'memory-player.elf')], capture_output=True, text=True).stdout
irq = {}
for l in nm.splitlines():
    parts = l.split()
    if len(parts) == 4 and (parts[3] in ('wiiflash_audio_fill', 'wfa_dma_callback', 'PPCDCacheFlushAsync', 'AUDIO_InitDMA')
                            or parts[3].endswith('4Ring8fill_raw')):
        irq[parts[3]] = (int(parts[0], 16), int(parts[1], 16))
assert len(irq) == 5, irq
# calls/branches allowed out of each function (everything reachable is itself checked)
allowed = {'wiiflash_audio_fill': ['fill_raw'], 'wfa_dma_callback': ['wiiflash_audio_fill', 'PPCDCacheFlushAsync', 'AUDIO_InitDMA'],
           'PPCDCacheFlushAsync': [], 'AUDIO_InitDMA': []}
report = []
for name, (addr, size) in irq.items():
    d = subprocess.run([objdump, '-d', '--no-show-raw-insn', f'--start-address={addr}', f'--stop-address={addr + size}',
                        str(out / 'memory-player.elf')], capture_output=True, text=True).stdout
    body = []
    for l in d.splitlines():
        m = re.match(r'\s*[0-9a-f]+:\s+(\S+)\s*(.*)', l)
        if m:
            body.append((m.group(1), m.group(2)))
    fp = [i for i in body if re.match(r'^(f|lf|stf|mffs|mtfs|psq)', i[0])]
    # direct calls and tail branches to other symbols (b <sym> outside this function)
    calls = [i for i in body if i[0] in ('bl', 'bctrl', 'blrl', 'bctr') or (i[0] == 'b' and '<' in i[1] and name not in i[1])]
    key = next((k for k in allowed if name.endswith(k)), None)
    ok_names = allowed.get(key, []) if key else []
    bad = [c for c in calls if not any(a in c[1] for a in ok_names)]
    report.append(f'IRQ check {name}: {len(body)} instructions, FP instructions {len(fp)}, calls {[c[1] for c in calls]}')
    if fp or bad:
        print(chr(10).join(report))
        sys.exit(f'IRQ SAFETY CHECK FAILED in {name}: fp={fp[:5]} calls={bad}')
print(chr(10).join(report))
print('IRQ SAFETY CHECK PASSED')
(here / 'logs' / 'irq-check.txt').write_text(chr(10).join(report + ['PASSED', '']), encoding='utf-8')

finish = subprocess.check_output([objdump, '-d', '--no-show-raw-insn', '--disassemble=wgx_finish_notice', str(out/'memory-player.elf')], text=True)
insns=[]
for line in finish.splitlines():
    m=re.match(r'\s*[0-9a-f]+:\s+(\S+)\s*(.*)',line)
    if m:insns.append((m[1],m[2]))
# Mission 116.1: one call allowed, LWP_ThreadBroadcast (wakes the bounded waiters; libogc's own finish handler makes the
# same call in the same interrupt). Direct calls or a tail branch to it only; nothing else, no FP.
def _irq_calls(ins, own):
    return [i for i in ins if i[0] in ('bl', 'bctrl', 'blrl', 'bctr') or (i[0] == 'b' and '<' in i[1] and own not in i[1])]
assert insns and not any(re.match(r'^(f|lf|stf|mffs|mtfs|psq)',i[0]) for i in insns),finish
assert all('<LWP_ThreadBroadcast>' in c[1] for c in _irq_calls(insns, 'wgx_finish_notice')) and len(_irq_calls(insns, 'wgx_finish_notice')) <= 1, finish
(here/'logs/gx-finish-irq.txt').write_text(finish+'\nPASS: GX finish notice is integer-only; only call LWP_ThreadBroadcast (Mission 116.1)\n')
print('GX finish IRQ check PASSED')

# Mission 69: the post-retrace callback runs in the VI interrupt: integer-only, no calls (same rule as the finish notice).
retr = subprocess.check_output([objdump, '-d', '--no-show-raw-insn', '--disassemble=wgx_retrace_notice', str(out/'memory-player.elf')], text=True)
rins = []
for line in retr.splitlines():
    m = re.match(r'\s*[0-9a-f]+:\s+(\S+)\s*(.*)', line)
    if m: rins.append((m[1], m[2]))
assert rins and not any(re.match(r'^(f|lf|stf|mffs|mtfs|psq)', i[0]) for i in rins), retr
assert all('<LWP_ThreadBroadcast>' in c[1] for c in _irq_calls(rins, 'wgx_retrace_notice')) and len(_irq_calls(rins, 'wgx_retrace_notice')) <= 1, retr
(here/'logs/vi-retrace-irq.txt').write_text(retr + '\nPASS: VI post-retrace notice is integer-only; only call LWP_ThreadBroadcast (Mission 116.1)\n')
# Mission 116.1: the 20 ms bounded-wait tick (alarm = decrementer interrupt): integer-only, only LWP_ThreadBroadcast; and
# LWP_ThreadBroadcast itself (libogc) must not use the FPU.
for _fn in ('m1161_tick_cb', 'LWP_ThreadBroadcast'):
    _d = subprocess.check_output([objdump, '-d', '--no-show-raw-insn', '--disassemble=' + _fn, str(out/'memory-player.elf')], text=True)
    _ins = [(m[1], m[2]) for m in (re.match(r'\s*[0-9a-f]+:\s+(\S+)\s*(.*)', l) for l in _d.splitlines()) if m]
    assert _ins and not any(re.match(r'^(f|lf|stf|mffs|mtfs|psq)', i[0]) for i in _ins), _d
    if _fn == 'm1161_tick_cb':
        _c = _irq_calls(_ins, _fn)
        assert len(_c) <= 1 and all('<LWP_ThreadBroadcast>' in c[1] for c in _c), _d
    (here/'logs'/f'irq-{_fn}.txt').write_text(_d + '\nPASS: integer-only (Mission 116.1)\n')
print('Mission 116.1 tick/broadcast IRQ checks PASSED')
print('VI retrace IRQ check PASSED')

# Mission 104: the sampling profiler's tick task runs in the decrementer interrupt: integer-only, no calls (same rule).
prof = subprocess.check_output([objdump, '-d', '--no-show-raw-insn', '--disassemble=wiiflash_prof_sample', str(out/'memory-player.elf')], text=True)
pins = []
for line in prof.splitlines():
    m = re.match(r'\s*[0-9a-f]+:\s+(\S+)\s*(.*)', line)
    if m: pins.append((m[1], m[2]))
assert pins and not any(re.match(r'^(f|lf|stf|mffs|mtfs|psq)', i[0]) or i[0] in ('bl', 'bctrl', 'blrl', 'bctr') or (i[0] == 'b' and '<' in i[1] and 'wiiflash_prof_sample' not in i[1]) for i in pins), prof
assert len(pins) < 160, len(pins)  # Mission 123: + the bounded back-chain walk (at most 14 frames)
(here/'logs/prof-sample-irq.txt').write_text(prof + f'\nPASS: profiler sample ({len(pins)} instructions) is integer-only, no calls/allocations/locks/printing\n')
print('Profiler sample IRQ check PASSED')
