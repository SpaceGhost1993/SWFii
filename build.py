"""Build the WiiFlash interactive Ruffle player staticlib for the Wii (rvl-ios) target.

RUSTFLAGS (target only): --cfg getrandom_backend="unsupported" selects getrandom's
upstream backend that returns Error::UNSUPPORTED (no entropy is faked).

Tools (see tools/buildenv.py and docs/building.md): Rust nightly-2026-11-01 (x86_64-pc-windows-gnu, with rust-src),
devkitPro (devkitPPC r50, libogc 3.1.0), Java (Ruffle's playerglobal is compiled with its bundled asc.jar).
Crates come from crates.io / GitHub at the versions in Cargo.lock. third_party/libc is [patch]ed in for SWFii and std;
Rust's std is built from build/rust-src-wii/library (the toolchain's rust-src + third_party/rust-std-wii), which Cargo
is pointed at via __CARGO_TESTS_ONLY_SRC_ROOT for this child process only. The toolchain itself is NOT modified.
"""
import os, subprocess, sys
from pathlib import Path
here = Path(__file__).resolve().parent
sys.path.insert(0, str(here / 'tools'))
import buildenv
tc = buildenv.rust_toolchain()
dkp = buildenv.devkitpro()
std_src = buildenv.std_overlay(tc)
env = buildenv.rust_env(os.environ.copy(), tc)
env.update(CARGO_TARGET_DIR=str(here / ('target-' + os.environ['WIIFLASH_VARIANT'] if os.environ.get('WIIFLASH_VARIANT') else 'target')),
           DEVKITPRO=dkp.as_posix(), DEVKITPPC=(dkp / 'devkitPPC').as_posix(),
           __CARGO_TESTS_ONLY_SRC_ROOT=str(std_src))
env['RUSTFLAGS'] = '--cfg getrandom_backend="unsupported" ' + buildenv.remap_flags(tc)
# Mission 128 (N): isolated codegen experiment, OFF unless WIIFLASH_PPC_JT=<n> is set: LLVM's PowerPC backend builds a
# jump table only for switches with >= 64 cases (ppc-min-jump-table-entries); smaller matches become compare trees.
if os.environ.get('WIIFLASH_PPC_JT'):
    env['RUSTFLAGS'] += f" -C llvm-args=-ppc-min-jump-table-entries={int(os.environ['WIIFLASH_PPC_JT'])}"
    print('M128 N: isolated variant, RUSTFLAGS', env['RUSTFLAGS'])
# Mission 99: WIIFLASH_VARIANT=lto = comparison build with codegen-units 1 + fat LTO (target-lto, out/lto, app folder
# SWFii-avm1-m100-lto; build tag "M99 LTO"). Unset = the normal build, unchanged.
if os.environ.get('WIIFLASH_VARIANT') == 'lto':
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='fat', WIIFLASH_VARIANT_TAG=' LTO')
elif os.environ.get('WIIFLASH_VARIANT') == 'cgu1':
    # Mission 106 (O3f): codegen-units 1, still NO LTO (target-cgu1, out/cgu1, app folder SWFii-avm1-m106-cgu1).
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_VARIANT_TAG=' cgu1')
elif os.environ.get('WIIFLASH_VARIANT') == 'cgu16':
    # Mission 107 (O1c): the M106 standard setting (codegen-units 16, no LTO) as a comparison build (target-cgu16,
    # out/cgu16, app folder SWFii-avm1-m107-cgu16).
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='16', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_VARIANT_TAG=' cgu16')
elif os.environ.get('WIIFLASH_VARIANT') == 'o3':
    # Mission 112 (O7): the standard settings (codegen-units 1, no LTO) with opt-level 3 instead of 2 (target-o3, out/o3,
    # app folder SWFii-avm1-m112-o3). Comparison build only; Measure Gameplay's Build line shows the tag.
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', CARGO_PROFILE_RELEASE_OPT_LEVEL='3', WIIFLASH_VARIANT_TAG=' opt3')
elif os.environ.get('WIIFLASH_VARIANT') == 'memprof':
    # Mission 116 (R2): DIAGNOSTIC build = the standard settings + feature memprof (per-subsystem live bytes, 16-byte
    # header per block; target-memprof, out/memprof, app folder SWFii-avm1-m116-memprof). Never a release build.
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_VARIANT_TAG=' memprof')
elif os.environ.get('WIIFLASH_VARIANT') == 'census':
    # Mission 130 (A1/A2): DIAGNOSTIC census build (target-census, out/census, app folder SWFii-avm1-m131-census).
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_VARIANT_TAG=' census')
elif os.environ.get('WIIFLASH_VARIANT') == 'tester':
    # Mission 116 (P1): the tester build = the standard settings and code; only WIIFLASH_TESTER (compile time) changes the
    # build id ("SWFii v1.16 (tester build)") and the fallback app folder (SD:/apps/SWFii). target-tester, out/tester.
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_TESTER='1', WIIFLASH_VARIANT_TAG=' tester')
elif os.environ.get('WIIFLASH_VARIANT') == 'compact':
    # Mission 156 (F1): the tester build with packed 8-byte object slots (target-compact, out/compact): EXPERIMENTAL package.
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_TESTER='1', WIIFLASH_VARIANT_TAG=' compact')
elif os.environ.get('WIIFLASH_VARIANT') == 'public':
    # Mission 145 (I): a public release build = the tester build + public defaults (no automatic diagnostic files
    # until the user turns "Automatic diagnostics" on). target-public, out/public. Same version strings as the tester.
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false', WIIFLASH_TESTER='1', WIIFLASH_PUBLIC='1', WIIFLASH_VARIANT_TAG=' public')
elif os.environ.get('WIIFLASH_VARIANT') == 'order':
    sys.exit('WIIFLASH_VARIANT=order is link-only (link.py with the standard target/ staticlib); nothing to build')
elif os.environ.get('WIIFLASH_VARIANT'):
    sys.exit('unknown WIIFLASH_VARIANT')
else:
    # Mission 107 (O1c): the standard Wii build is codegen-units 1, NO LTO (M106's cgu1 comparison build: 5% fewer
    # instructions and 6.6% fewer cycles per tick on the owner's Wii). Cargo.toml keeps 16 for the PC harness builds.
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS='1', CARGO_PROFILE_RELEASE_LTO='false')
# Mission 107 (O1a): the real build settings, compiled into the app (recorder::PROFILE, shown by Measure Gameplay).
# Values = the Cargo.toml [profile.release] entries overridden by the CARGO_PROFILE_RELEASE_* variables set above.
import tomllib
_rel = tomllib.loads((here / 'Cargo.toml').read_text(encoding='utf-8'))['profile']['release']
def _p(k, d):
    return env.get('CARGO_PROFILE_RELEASE_' + k.upper().replace('-', '_'), str(_rel.get(k, d)).lower())
_lto = _p('lto', 'false')
env['WIIFLASH_BUILD_PROFILE'] = (f"codegen-units {_p('codegen-units', '16')}, "
    + ('no LTO' if _lto in ('false', 'off', 'no') else f'LTO {_lto}')
    + f", opt-level {_p('opt-level', '3')}, panic {_p('panic', 'unwind')}, debug {_p('debug', '0')}")
print('build profile:', env['WIIFLASH_BUILD_PROFILE'], flush=True)
# Mission 116.1 (H9): every version string comes from VERSION.toml (tools/swfii_version.py).
sys.path.insert(0, str(here / 'tools'))
import swfii_version
# Mission 133 (P0): a new build stamp for every Wii build (tools/swfii_version.py new_stamp).
_var = os.environ.get('WIIFLASH_VARIANT', '')
env.update(swfii_version.env(_var, swfii_version.new_stamp(_var)))
print('version:', env['SWFII_BUILD_ID'], flush=True)
# Host build tools need windows-sys raw-dylib import libraries: buildenv.rust_env() sets up tools/dlltool-shim
# (host build tools only, never Wii target code), rust-lld and the toolchain's own mingw linker.
# Cargo treats -Zbuild-std sysroot crates (std from the overlay, [patch]ed libc) as
# non-local: after a SUCCESSFUL build it does not re-fingerprint their sources, so
# overlay edits were silently ignored (observed: std/libc stayed "Fresh").
# Hash both overlays by content; on any change, discard the target-specific build
# tree so the whole sysroot (and everything depending on it) is rebuilt.
import shutil
stamp = here / 'target' / 'overlay-sources.sha256'
digest = buildenv.sysroot_digest()
if not stamp.is_file() or stamp.read_text() != digest:
    shutil.rmtree(here / 'target' / 'wii', ignore_errors=True)
    print('overlay sources changed (or no stamp): full sysroot rebuild')
(here / 'target').mkdir(exist_ok=True)
cmd = [buildenv.cargo(tc), '-Zbuild-std=std,panic_abort',
       '-Zunstable-options', '-Zjson-target-spec', 'build', '--release',
       '--target', str(here / 'wii.json'), *buildenv.cargo_config_args()]
sys.stdout.reconfigure(errors='replace')
tag = sys.argv[1] if len(sys.argv) > 1 else 'build'
features = ['offscreen-fast'] if '--no-offscreen-fast' not in sys.argv else []
if '--no-bitmap-backing' not in sys.argv: features.append('bitmap-backing')
if '--no-borrowed-indices' not in sys.argv: features.append('borrowed-indices')
if '--no-button-atoms' not in sys.argv: features.append('button-atoms')
if '--no-lazy-clip-paths' not in sys.argv: features.append('lazy-clip-paths')
if '--no-profile' not in sys.argv: features.append('cpu-profile')
if '--no-fast-push' not in sys.argv: features.append('fast-push')
if '--no-single-lookup' not in sys.argv: features.append('single-lookup')
for m19 in ['clip-ref-reuse', 'handler-filter', 'fast-shift', 'clip-eq', 'proto-first', 'fast-dispatch', 'child-filter', 'm44-resolve']:
    if '--no-' + m19 not in sys.argv: features.append(m19)
if os.environ.get('WIIFLASH_VARIANT') == 'memprof': features.append('memprof')  # Mission 116 (R2)
if os.environ.get('WIIFLASH_VARIANT') == 'census': features.append('census')  # Mission 130 (A1/A2)
# Mission 131: packed 8-byte slots are OPT-IN (--compact-slots): -2.2 MB on Run 3 but +7 % JIT time (every slot read
# unpacks; notes/M131_PERFORMANCE_LEDGER.md). --no-compact-slots kept as a no-op for old scripts.
# Mission 156 (F1): type bytes apart from the values (m156_slots.rs); --no-split-slots = the 16-byte slots
if '--no-split-slots' not in sys.argv and '--compact-slots' not in sys.argv and os.environ.get('WIIFLASH_VARIANT') != 'compact': features.append('split-slots')
if '--compact-slots' in sys.argv or os.environ.get('WIIFLASH_VARIANT') == 'compact': features.append('compact-slots')  # Mission 130 (B3)
if '--no-compact-objects' not in sys.argv: features.append('compact-objects')  # Mission 130 (C1)
# Mission 131: packed Vector.<*> elements are OPT-IN too (--compact-vectors): -0.6 MB on Run 3, but slower with and
# without the JIT (window 23.96 vs 25.05 M with the JIT, 37.75 vs 38.24 M without; ledger).
if '--compact-vectors' in sys.argv: features.append('compact-vectors')  # Mission 130 (B3b)
if features: cmd += ['--features', ','.join(features)]
cmd += [a for a in sys.argv[2:] if not a.startswith('--no-') and a not in ('--compact-slots', '--compact-vectors') and a not in ('--no-borrowed-indices', '--no-bitmap-backing', '--no-offscreen-fast', '--no-profile', '--no-fast-push', '--no-single-lookup', '--no-button-atoms', '--no-lazy-clip-paths')]
(here / 'logs').mkdir(exist_ok=True)
log_path = here / 'logs' / f'{tag}.txt'
with log_path.open('w', encoding='utf-8') as log:
    log.write(subprocess.list2cmdline(cmd) + '\n'); log.flush()
    p = subprocess.run(cmd, cwd=here, env=env, stdout=log, stderr=subprocess.STDOUT)
if p.returncode == 0:
    stamp.write_text(digest)  # only record sources that actually built
print(f'exit={p.returncode} log={log_path}')
sys.exit(p.returncode)
