"""Build the graphics harness for the BUILD PC (x86_64-pc-windows-gnu) and run it:
real Ruffle + GxRenderBackend<SoftDevice> (software emulation of the GX
semantics), writing PNG frames to logs/frames/. Host results validate Ruffle
integration, geometry, transforms and texel conversion; they do NOT prove Wii
GX behaviour.
Usage: python host-build.py [tag] [--test] [--perf]
Default: profiling build (per-category memory tags + shape re-parse verification)
in target-host/. --perf: same allocator configuration as the Wii (plain
counting, no tags, no verification) in target-host-perf/, for timing."""
import os, subprocess, sys
from pathlib import Path
here = Path(__file__).resolve().parent
sys.path.insert(0, str(here / 'tools'))
import buildenv   # SWFii repo: toolchain location (tools/buildenv.py)
tc = buildenv.rust_toolchain()
# Mission 99: --target-suffix S = separate target dir target-host-perf-S (compiler-setting experiments: pass
# CARGO_PROFILE_RELEASE_* in the environment; the default build is unchanged).
_suffix = ('-' + sys.argv[sys.argv.index('--target-suffix') + 1]) if '--target-suffix' in sys.argv else ''
env = buildenv.rust_env(dict(os.environ, CARGO_TARGET_DIR=str(here / (('target-host-perf' if '--perf' in sys.argv else 'target-host') + _suffix))), tc)
sys.path.insert(0, str(here / 'tools'))  # Mission 116.1 (H9): version strings from VERSION.toml
import swfii_version
env.update(swfii_version.env(''))
sys.stdout.reconfigure(errors='replace')
tag = sys.argv[1] if len(sys.argv) > 1 else 'host'
feat = [] if '--perf' in sys.argv else ['--features', 'wiiflash-memory-player/memprof,wiiflash-memory-player/verify-shapes']
if '--memprof' in sys.argv: feat += ['--features', 'wiiflash-memory-player/memprof']   # M119: perf harness + per-tag live bytes
if '--borrowed-indices' in sys.argv: feat += ['--features', 'wiiflash-memory-player/borrowed-indices']
if '--small-indices' in sys.argv: feat += ['--features', 'wiiflash-memory-player/small-indices']
if '--gc-origins' in sys.argv: feat += ['--features', 'wiiflash-memory-player/gc-origins']
if '--gc-types' in sys.argv: feat += ['--features', 'wiiflash-memory-player/gc-types']
if '--compact-vectors' in sys.argv: feat += ['--features', 'wiiflash-memory-player/compact-vectors']  # Mission 130 (B3b)
if '--compact-objects' in sys.argv: feat += ['--features', 'wiiflash-memory-player/compact-objects']  # Mission 130 (C1)
if '--no-split-slots' not in sys.argv and '--compact-slots' not in sys.argv: feat += ['--features', 'wiiflash-memory-player/split-slots']  # Mission 156 (F1)
if '--compact-slots' in sys.argv: feat += ['--features', 'wiiflash-memory-player/compact-slots']  # Mission 130 (B3)
if '--census' in sys.argv: feat += ['--features', 'wiiflash-memory-player/census']  # Mission 130 (A1): object census
if '--bitmap-backing' in sys.argv: feat += ['--features', 'wiiflash-memory-player/bitmap-backing']
if '--offscreen-fast' in sys.argv: feat += ['--features', 'wiiflash-memory-player/offscreen-fast']
if '--profile' in sys.argv: feat += ['--features', 'wiiflash-memory-player/cpu-profile']
if '--opcode' in sys.argv: feat += ['--features', 'wiiflash-memory-player/opcode-profile']
if '--fast-push' in sys.argv: feat += ['--features', 'wiiflash-memory-player/fast-push']
if '--lazy-clip-paths' in sys.argv: feat += ['--features', 'wiiflash-memory-player/lazy-clip-paths']
if '--button-atoms' in sys.argv: feat += ['--features', 'wiiflash-memory-player/button-atoms']
for m19 in ['clip-ref-reuse','handler-filter','fast-shift','clip-eq','proto-first','fast-dispatch','child-probe','child-filter','m44-resolve']:
    if '--'+m19 in sys.argv: feat += ['--features', 'wiiflash-memory-player/'+m19]
if '--memprof' in sys.argv and '--perf' in sys.argv: feat += ['--features', 'wiiflash-memory-player/memprof']  # Mission 31: lifecycle harness
if '--verify-hits' in sys.argv: feat += ['--features', 'wiiflash-memory-player/verify-hits']  # Mission 32: PC check of the hit-test change
if '--hit-probe' in sys.argv: feat += ['--features', 'wiiflash-memory-player/hit-probe']  # Mission 37: PC hit-test probe
if '--old-round' in sys.argv: feat += ['--features', 'wiiflash-memory-player/old-round']  # Mission 43: M42 twips rounding (A/B)
if '--single-lookup' in sys.argv: feat += ['--features', 'wiiflash-memory-player/single-lookup']
cfg = [*feat, *buildenv.cargo_config_args()]
cargo = buildenv.cargo(tc)
(here / 'logs').mkdir(exist_ok=True)
def run(cmd, log):
    with open(here / 'logs' / log, 'w', encoding='utf-8') as f:
        r = subprocess.run(cmd, cwd=here, env=env, stdout=f, stderr=subprocess.STDOUT)
    print(subprocess.list2cmdline(cmd[1:4]), 'exit', r.returncode, 'log', log)
    return r.returncode
if '--gc-test' in sys.argv or '--gc-type-test' in sys.argv or '--gc-origin-test' in sys.argv:
    rc=run([cargo,'test','--release','--test',('gc_origins' if '--gc-origin-test' in sys.argv else ('gc_types' if '--gc-type-test' in sys.argv else 'gc_diagnostics')),*cfg],f'{tag}-gc-tests.txt')
    print((here/'logs'/f'{tag}-gc-tests.txt').read_text(encoding='utf8',errors='replace')[-4000:])
    sys.exit(rc)
if '--pkg-test' in sys.argv:  # Mission 155.2: one path dependency's own unit tests
    pkg = sys.argv[sys.argv.index('--pkg-test') + 1]
    rest = [c for i, c in enumerate(cfg) if c != '--features' and cfg[i - 1] != '--features' and not c.startswith('--features=')]
    rc = run([cargo, 'test', '--release', '--lib', '-p', pkg, *rest], f'{tag}-{pkg}-tests.txt')
    print((here / 'logs' / f'{tag}-{pkg}-tests.txt').read_text(encoding='utf-8', errors='replace')[-2500:])
    sys.exit(rc)
if '--core-test' in sys.argv:  # Mission #10: run selected ruffle_core unit tests
    flt = sys.argv[sys.argv.index('--core-test') + 1] if sys.argv.index('--core-test') + 1 < len(sys.argv) else ''
    # ruffle_core is a path dependency: its features are enabled through the
    # frontend package (feature unification), so both libs are tested.
    swfp = ['-p', 'swf@0.4.0'] if '--with-swf' in sys.argv else []  # Mission 132: also the swf crate's tests
    rc = run([cargo, 'test', '--release', '--lib', '-p', 'ruffle_core', '-p', 'ruffle_render', '-p', 'wiiflash-memory-player', *swfp, *cfg, '--', flt], f'{tag}-core-tests.txt')
    print((here / 'logs' / f'{tag}-core-tests.txt').read_text(encoding='utf-8', errors='replace')[-3000:])
    sys.exit(rc)
if '--test' in sys.argv:
    # Mission 129: --no-fail-fast (a failing player test no longer hides the gx results)
    rc = run([cargo, 'test', '--release', '--no-fail-fast', '--lib', '-p', 'wiiflash_gx', '-p', 'wiiflash-memory-player', *cfg], f'{tag}-gx-tests.txt')
    print((here / 'logs' / f'{tag}-gx-tests.txt').read_text(encoding='utf-8', errors='replace')[-2500:])
    if rc: sys.exit(rc)
rc = run([cargo, 'build', '--release', *(['--bin', sys.argv[sys.argv.index('--bin')+1]] if '--bin' in sys.argv else ['--bins']), *cfg], f'{tag}-build.txt')
if rc: sys.exit(rc)
