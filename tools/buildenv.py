"""Where the SWFii build scripts find their tools (one place; every value can be overridden by an environment variable).

  SWFII_RUST_TOOLCHAIN  folder of the Rust nightly-2026-11-01 x86_64-pc-windows-gnu toolchain (with the rust-src
                        component). Default: asked from rustup (`rustup which rustc --toolchain ...`).
  SWFII_DEVKITPRO       devkitPro folder (devkitPPC r50 + libogc 3.1.0). Default: DEVKITPRO if it is an existing
                        folder, otherwise C:/devkitPro (Windows) or /opt/devkitpro.
  CARGO_HOME            Cargo's download cache (Cargo's own default when unset).

The Wii build compiles Rust's std from source (-Zbuild-std). SWFii's std changes for the Wii (third_party/rust-std-wii)
are laid over the toolchain's own rust-src into build/rust-src-wii/library (made once; remade when either side changes).
"""
import hashlib, os, shutil, subprocess, sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
EXE = '.exe' if os.name == 'nt' else ''
RUST_CHANNEL = 'nightly-2026-11-01'
RUST_HOST = 'x86_64-pc-windows-gnu'
RUST_TOOLCHAIN_NAME = f'{RUST_CHANNEL}-{RUST_HOST}'
RUSTC_COMMIT = 'f9ceb4a4d45a471eed7bd8c40dddb7c38e749e21'   # rustc 1.101.0-nightly (f9ceb4a4d 2026-10-31)
STD_PATCH = REPO / 'third_party' / 'rust-std-wii' / 'library'
LIBC = REPO / 'third_party' / 'libc'
STD_OVERLAY = REPO / 'build' / 'rust-src-wii' / 'library'


def _fail(msg):
    sys.exit('SWFii build setup: ' + msg)


def rust_toolchain():
    p = os.environ.get('SWFII_RUST_TOOLCHAIN')
    if p:
        tc = Path(p)
    else:
        try:
            r = subprocess.run(['rustup', 'which', 'rustc', '--toolchain', RUST_TOOLCHAIN_NAME],
                               capture_output=True, text=True, timeout=120)
        except FileNotFoundError:
            r = None
        if r is None or r.returncode != 0:
            _fail(f'Rust toolchain {RUST_TOOLCHAIN_NAME} not found. Install it with\n'
                  f'  rustup toolchain install {RUST_TOOLCHAIN_NAME} --profile minimal --component rust-src\n'
                  'or set SWFII_RUST_TOOLCHAIN to the toolchain folder.')
        tc = Path(r.stdout.strip()).parents[1]
    rustc = tc / 'bin' / ('rustc' + EXE)
    if not rustc.is_file():
        _fail(f'{rustc} does not exist (SWFII_RUST_TOOLCHAIN / rustup toolchain)')
    v = subprocess.run([str(rustc), '-vV'], capture_output=True, text=True, timeout=120).stdout
    if RUSTC_COMMIT not in v:
        _fail(f'{rustc} is not rustc {RUST_CHANNEL} (commit {RUSTC_COMMIT[:9]}):\n{v}')
    if not (tc / 'lib/rustlib/src/rust/library/std').is_dir():
        _fail(f'the rust-src component is missing: rustup component add rust-src --toolchain {RUST_TOOLCHAIN_NAME}')
    return tc


def devkitpro():
    for cand in (os.environ.get('SWFII_DEVKITPRO'), os.environ.get('DEVKITPRO'),
                 'C:/devkitPro' if os.name == 'nt' else '/opt/devkitpro'):
        if cand and Path(cand).is_dir() and (Path(cand) / 'devkitPPC').is_dir():
            return Path(cand)
    _fail('devkitPro (devkitPPC + libogc) not found; install it or set SWFII_DEVKITPRO')


def _tree_hash(*roots):
    h = hashlib.sha256()
    for base in roots:
        files = [base] if base.is_file() else sorted(p for p in base.rglob('*') if p.is_file())
        for f in files:
            h.update(f.relative_to(base.parent).as_posix().encode()); h.update(f.read_bytes())
    return h.hexdigest()


def std_overlay(tc):
    """build/rust-src-wii/library = the toolchain's rust-src library + third_party/rust-std-wii/library on top."""
    src = tc / 'lib/rustlib/src/rust/library'
    stamp = STD_OVERLAY.parent / 'stamp.txt'
    want = RUSTC_COMMIT + ' ' + _tree_hash(STD_PATCH)
    if stamp.is_file() and stamp.read_text() == want and STD_OVERLAY.is_dir():
        return STD_OVERLAY
    print('preparing the Wii std source (rust-src + third_party/rust-std-wii) in', STD_OVERLAY, flush=True)
    if STD_OVERLAY.parent.exists():
        assert STD_OVERLAY.parent.resolve().is_relative_to((REPO / 'build').resolve())
        shutil.rmtree(STD_OVERLAY.parent)
    shutil.copytree(src, STD_OVERLAY)
    for f in sorted(p for p in STD_PATCH.rglob('*') if p.is_file()):
        dst = STD_OVERLAY / f.relative_to(STD_PATCH)
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(f, dst)
    stamp.write_text(want)
    return STD_OVERLAY


def sysroot_digest():
    """Content hash of the patched sysroot sources (Cargo does not re-fingerprint -Zbuild-std crates)."""
    return _tree_hash(LIBC / 'src', STD_OVERLAY / 'std', STD_OVERLAY / 'Cargo.toml')


def cargo_config_args():
    """The libc [patch] (Wii/newlib platform definitions) for SWFii and for the std build."""
    return ['--config', f'patch.crates-io.libc.path="{LIBC.as_posix()}"']


def remap_flags(tc):
    """--remap-path-prefix: keep the builder's folders out of boot.dol (panic locations name source files)."""
    cargo_home = Path(os.environ.get('CARGO_HOME') or Path.home() / '.cargo')
    pairs = [(REPO, 'swfii'), (cargo_home, 'cargo'), (tc, 'rust')]
    return ' '.join(f'--remap-path-prefix={p}=/{n}' for p, n in pairs)


def rust_env(env, tc, host_tools=True):
    """Environment for cargo/rustc of the pinned toolchain (both Wii and PC builds)."""
    env['RUSTC'] = str(tc / 'bin' / ('rustc' + EXE))
    env['PATH'] = os.pathsep.join([str(tc / 'bin'), str(REPO / 'tools' / 'dlltool-shim'), env.get('PATH', '')])
    gnu = tc / 'lib/rustlib' / RUST_HOST / 'bin'
    env['WIIFLASH_RUST_LLD'] = str(gnu / ('rust-lld' + EXE))
    env['CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER'] = str(gnu / 'self-contained' / ('x86_64-w64-mingw32-gcc' + EXE))
    if host_tools and os.name == 'nt':
        dlltool_shim(tc)
    return env


def dlltool_shim(tc):
    """Host build scripts need windows-sys raw-dylib import libraries; the toolchain's dlltool needs an assembler that
    is not installed, so tools/dlltool-shim/dlltool.exe (built here from dlltool.rs with the pinned rustc) delegates
    to the toolchain's rust-lld. Host build tools only, never Wii code."""
    d = REPO / 'tools' / 'dlltool-shim'
    exe = d / 'dlltool.exe'
    if exe.is_file() and exe.stat().st_mtime >= (d / 'dlltool.rs').stat().st_mtime:
        return
    print('building tools/dlltool-shim/dlltool.exe', flush=True)
    subprocess.run([str(tc / 'bin' / 'rustc.exe'), '-O', '--edition', '2021', str(d / 'dlltool.rs'), '-o', str(exe)],
                   check=True, timeout=600)


def cargo(tc):
    return str(tc / 'bin' / ('cargo' + EXE))
