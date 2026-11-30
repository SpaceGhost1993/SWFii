# Building SWFii

This builds `boot.dol` for the Wii from source and, if you want, the same release zip that is published on GitHub.
It is written for **Windows 10/11 (x64)**, which is the only build host that has been tested. The scripts are Python
and could be ported, but Linux/macOS builds have not been tried.

A full build from scratch takes about 30-60 minutes (Rust's standard library and Ruffle are compiled for the Wii) and
needs about 8 GB of free disk space and 8 GB of RAM (`-j4`; use `-j2` on smaller machines).

## 1. Install the tools (exact versions)

| Tool | Version used for beta 1.18 | Notes |
|---|---|---|
| Rust (rustup) | toolchain `nightly-2026-11-01-x86_64-pc-windows-gnu` = rustc 1.101.0-nightly (f9ceb4a4d 2026-10-31), with the `rust-src` component | Only this nightly: the Wii target spec (`wii.json`) and the std changes are made for it. The **GNU** host toolchain is needed (not MSVC). |
| devkitPro | devkitPPC **r50** (gcc 16.1.0, binutils 2.46, newlib 4.6.0), **libogc 3.1.0**, libfat-ogc 2.1.0, gamecube-tools 1.0.7 (`elf2dol`) | Install with the devkitPro installer (https://devkitpro.org/wiki/Getting_Started), group "Wii development". Default folder `C:\devkitPro`. |
| Python | 3.12 or newer (tested 3.14.4) | Standard library only for the build. Pillow is needed only by a few test-fixture generators. |
| Java | any Java 8+ runtime (tested Eclipse Temurin 21) | `java` must be on PATH. Ruffle compiles its built-in ActionScript classes with its bundled `asc.jar` during the build. |
| Git | any | Also provides `diff`, which `tools/make_tester_package_m118.py` uses. |

Install the Rust toolchain:

```
rustup toolchain install nightly-2026-11-01-x86_64-pc-windows-gnu --profile minimal --component rust-src
```

(If you install rustup only for this, `rustup-init.exe --default-toolchain none --profile minimal` is enough.)

The build finds everything by itself (see `tools/buildenv.py`). Override with environment variables if needed:

| Variable | Meaning | Default |
|---|---|---|
| `SWFII_RUST_TOOLCHAIN` | folder of the Rust toolchain above | asked from `rustup which rustc --toolchain nightly-2026-11-01-x86_64-pc-windows-gnu` |
| `SWFII_DEVKITPRO` | devkitPro folder | `DEVKITPRO` if it is a real folder, otherwise `C:\devkitPro` |
| `CARGO_HOME` | where Cargo keeps downloaded crates | Cargo's default (`%USERPROFILE%\.cargo`) |

The first build downloads the Rust crates listed in `Cargo.lock` from crates.io and four of Ruffle's Git dependencies
from github.com (h263-rs, nellymoser, rust-flash-lso, regras3). Later builds work offline.

## 2. Build the release `boot.dol`

From the repository folder, in **PowerShell**:

```powershell
$env:WIIFLASH_VARIANT = 'tester'           # the release build ("SWFii beta 1.18", app folder SD:/apps/SWFii)
python build.py release --lib -j4           # Rust staticlib for the Wii   -> target-tester\wii\release\
python link.py                              # C host + link + elf2dol       -> out\tester\boot.dol
python package.py                           # SD layout                     -> out\sd-tester\apps\SWFii\, out\sd-tester\wiiflash\
python tools\thread_guard_m118.py out\tester\memory-player.elf --src . --lto
```

In **Git Bash** use `export WIIFLASH_VARIANT=tester` and forward slashes; in **cmd** `set WIIFLASH_VARIANT=tester`.

What you should see:

- `build.py` prints `build profile: codegen-units 1, no LTO, opt-level 2, panic abort, debug 1`, `version: SWFii beta 1.18`,
  the first time `preparing the Wii std source ...` and `overlay sources changed (or no stamp): full sysroot rebuild`,
  and ends with `exit=0 log=...\logs\release.txt`. The Cargo output is in that log, not on screen.
- `link.py` prints the program size (`text data bss dec hex filename`), then `VERSION CHECK PASSED: SWFii beta 1.18`,
  `IRQ SAFETY CHECK PASSED`, `GX finish IRQ check PASSED`, `Mission 116.1 tick/broadcast IRQ checks PASSED`,
  `VI retrace IRQ check PASSED` and `Profiler sample IRQ check PASSED`.
- `package.py` lists the packaged files with their hashes.
- the thread guard ends with `THREAD GUARD PASSED`.

The result is `out\tester\boot.dol` (about 11 MB) and a ready SD layout in `out\sd-tester\`: copy its `apps` and
`wiiflash` folders to the root of an SD card. `out\sd-tester\wiiflash\` also gets diagnostics examples and PC tools.

Your `boot.dol` will **not** be byte-identical to the published beta 1.18 `boot.dol` (SHA-256 `c54ebd76...`): Rust
writes the source path of every crate into panic messages, and the published build was made from the developer's own
folder layout. A build from this repository contains only relative or remapped paths (`src\...`, `third_party\...`,
`build\...`, `/cargo/...`, `/rust/...`), never your own folders. The program code is the same: in the test build only
the path strings (about 32 KiB smaller `.data`) and a few generic helper functions placed in a different crate (+480
bytes of `.text`) differed. A clean build of this repository with the toolchain above gave
`boot.dol` SHA-256 `3fceee3f65469cf1ffbe149d7268583e8c8d4ffac722300c464c9a436f5dd20e` (11,227,808 bytes).

## 3. The release zip (optional)

```powershell
python tools\make_tester_package_m118.py
```

This makes `out\release\SWFii beta 1.18\` and `out\release\SWFii beta 1.18.zip` from `out\sd-tester\apps\SWFii`:
only `apps\SWFii\` (boot.dol, meta.xml, icon.png, themes, mapping pictures, `LICENSES\`) and `wiiflash\` (README.txt,
CHANGES.txt, empty `games\`, `music\`, `fonts\`). It regenerates `THIRD-PARTY-NOTICES.txt` (every crate in the Wii build)
and `WII-LIBRARIES-NOTICES.txt` (every library `link.py` links), downloads the upstream symphonia-core 0.5.5 once from
crates.io (checksum-checked) to put the modified MPL-2.0 source and its diff in `LICENSES\symphonia-core-m102-source.zip`,
and refuses to overwrite an existing output. It stops on unknown files, crates without licence information or
GPL/LGPL code without a linking exception.

## 4. Other builds

- Developer build (app folder `SD:/apps/SWFii-avm1-m118`, title "SWFii v1.18 (Mission 118)"): the same commands
  without `WIIFLASH_VARIANT`; outputs in `target\`, `out\boot.dol`, `out\sd\`. It runs side by side with the release
  app. Thread guard: `python tools\thread_guard_m118.py out\memory-player.elf --src . --lto`.
- PC test harness (runs SWFii's player core on Windows with a software model of the Wii GPU; used for regression
  tests):

  ```powershell
  python host-build.py pc --perf --bin player-performance --offscreen-fast --bitmap-backing --borrowed-indices --button-atoms --lazy-clip-paths --profile --fast-push --single-lookup --clip-ref-reuse --handler-filter --fast-shift --clip-eq --proto-first --fast-dispatch --child-filter --m44-resolve
  ```

  Without that feature list the PC results do not match the Wii build.
- Unit tests (PC): `python tools\run_tests_m118.py tests --gx` (add `--core` for Ruffle core's own tests). Some tests
  read SWF fixtures that are not in the repository; make them with the generators first (below) or expect those tests to
  fail.

## 5. Test fixtures

The repository contains no SWF files. The original test movies used during development (all made by this project,
CC0) are produced by generators:

- `tools/swfgen.py`, `tools/audiogen.py`: SWF and sound writers used by the generators.
- `tools/build-*.py`, `tools/*fixture*.py`, `tools/make_music_fixtures_m88.py`: write fixtures into `games/` or
  `tests/`.
- `games-src/avm1/*.py` (AVM1 generators) and `games-src/avm2/*.as` (ActionScript 3 sources, compiled with
  `third_party/ruffle/tools/asc/asc.jar`; `tools/build-games.py`).

`package.py` copies whatever is in `games/` into the developer SD layout; the release package never contains games.

## 6. Layout of the repository

| Path | What |
|---|---|
| `src/` | SWFii's player: game list, menus, controllers, Wii integration, memory management, diagnostics (Rust) |
| `crates/gx_renderer/` | Ruffle render backend for the Wii GPU (GX), filters, Stage3D; `c/wiigx.c` is its C side |
| `crates/dlmalloc-model/` | the Wii allocator model used only by PC tests |
| `host.c`, `platform/wii/` | C entry point and libogc glue |
| `wii.json` | Rust target spec for the Wii (`powerpc-unknown-eabi`, Broadway, newlib/libogc) |
| `build.py`, `link.py`, `package.py` | the three build steps; `host-build.py` = PC harness |
| `VERSION.toml` | every version string (dev and release) |
| `assets/` | built-in layouts (`browser/`, `mapping/`), artwork (`themes/`, `mapping/art/`, `branding/`), release texts, licence texts |
| `third_party/` | modified third-party code, each with its licence and `SWFII-CHANGES.md` / `UPSTREAM.md` |
| `tools/` | build environment, packaging, licence notices, thread guard, test runners, fixture generators, PC diagnostics receiver |
| `licenses/` | notices as shipped in beta 1.18 |

## Troubleshooting

- `Rust toolchain nightly-2026-11-01-x86_64-pc-windows-gnu not found`: install it (step 1) or set `SWFII_RUST_TOOLCHAIN`.
- `the rust-src component is missing`: `rustup component add rust-src --toolchain nightly-2026-11-01-x86_64-pc-windows-gnu`.
- `Failed to build playerglobal`: Java is not on PATH.
- A build error: read `logs\<tag>.txt` (the Cargo output).
- Out of memory while compiling: use `-j2` or `-j1`.
- After changing anything in `third_party/rust-std-wii` or `third_party/libc`, the next build rebuilds the whole
  sysroot by itself (it hashes those sources).
