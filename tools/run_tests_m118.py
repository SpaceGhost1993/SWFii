"""Mission 118 copy of run_tests_m117.py (folder name)."""
"""Mission 116.2 copy of run_tests_m1161.py (folder name)."""
r"""Mission 116 copy of run_tests_m114 (unchanged). Mission 106 copy (+ --region: ONLY the region tests, own binary with feature region-tests, one thread). Mission 105 copy (+ --core: also the ruffle_core lib tests). Mission 92: PC lib tests with exactly host-build.py's environment, perf allocator and the Wii feature list
(target-host-perf), without building the harness binaries. Usage:
  python -I tools/run_tests_m95.py TAG [--gx] [--no-run] [-- FILTER...]
--gx also tests the wiiflash_gx crate (as host-build.py --test does). Log: logs/TAG-tests.txt."""
import os, subprocess, sys
from pathlib import Path
here = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(here / 'tools')); import buildenv   # SWFii repo: toolchain location
tc = buildenv.rust_toolchain()
env = buildenv.rust_env(dict(os.environ, CARGO_TARGET_DIR=str(here / 'target-host-perf')), tc)
# Mission 116.1: version strings from VERSION.toml (env! in recorder.rs / wii.rs)
sys.path.insert(0, str(here / 'tools')); import swfii_version; env.update(swfii_version.env(''))
WII_FEATURES = ['offscreen-fast', 'bitmap-backing', 'borrowed-indices', 'button-atoms', 'lazy-clip-paths', 'cpu-profile', 'fast-push',
                'single-lookup', 'clip-ref-reuse', 'handler-filter', 'fast-shift', 'clip-eq', 'proto-first', 'fast-dispatch',
                'child-filter', 'm44-resolve']
args = sys.argv[1:]
tag = args.pop(0) if args and not args[0].startswith('-') else 'm113'
flt = args[args.index('--') + 1:] if '--' in args else []
feat = []
for f in WII_FEATURES:
    feat += ['--features', 'wiiflash-memory-player/' + f]
cfg = [*feat, *buildenv.cargo_config_args()]
pk = (['-p', 'wiiflash_gx', '-p', 'wiiflash-memory-player'] if '--gx' in args else ['-p', 'wiiflash-memory-player']) + (['-p', 'ruffle_core'] if '--core' in args else [])
if '--region' in args:
    pk = ['-p', 'wiiflash-memory-player']
    cfg = ['--features', 'wiiflash-memory-player/region-tests', *cfg]
    flt = ['dmaregion::m92_overflow_tests', 'm101_trace::tests', '--test-threads=1', *flt]
cmd = [buildenv.cargo(tc), 'test', '--release', '--lib', *pk, *cfg, *(['--no-run'] if '--no-run' in args else []), '--', *flt]
(here / 'logs').mkdir(exist_ok=True)
log = here / 'logs' / f'{tag}-tests.txt'
with open(log, 'w', encoding='utf-8') as f:
    r = subprocess.run(cmd, cwd=here, env=env, stdout=f, stderr=subprocess.STDOUT)
text = log.read_text(encoding='utf-8', errors='replace')
errs = [l for l in text.splitlines() if l.startswith('error') or 'panicked' in l or l.startswith('test result') or 'FAILED' in l]
print('\n'.join(errs[-60:]))
print(text[-1500:])
print('exit', r.returncode, 'log', log)
sys.exit(r.returncode)
