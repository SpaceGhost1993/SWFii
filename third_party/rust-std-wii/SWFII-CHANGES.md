# rust-std-wii: SWFii's changes to Rust's standard library

These are only the CHANGED or ADDED files of Rust's `library/` (toolchain `nightly-2026-11-01`, rustc 1.101.0-nightly
f9ceb4a4d 2026-10-31). The build (`tools/buildenv.py`) copies the toolchain's own `rust-src` component to
`build/rust-src-wii/library` and lays these files over it; Rust's std is then compiled for the Wii with `-Zbuild-std`.

- Upstream: https://github.com/rust-lang/rust (library/)
- Licence: MIT OR Apache-2.0, like Rust's std (texts: https://github.com/rust-lang/rust/blob/master/LICENSE-MIT and
  LICENSE-APACHE; the toolchain also installs them under `share/doc/rust/licenses`).

## Changed by SWFii

- `std/src/os/rvl_ios/` (new): `std::os::rvl_ios` for the Wii target (`target_os = "rvl-ios"`).
- `std/src/os/mod.rs`, `os/unix/mod.rs`, `os/unix/process.rs`, `os/fd/*`: the Wii target as a Unix-like newlib platform.
- `std/src/sys/{alloc,args,fd,fs,paths,random,thread}/unix.rs`, `sys/pal/unix/mod.rs`, `sys/env_consts.rs`,
  `sys/net/connection/mod.rs`, `sys/process/*`: libogc/newlib equivalents or "unsupported" for features the Wii does not
  have (no processes, no sockets in std, no entropy source).
