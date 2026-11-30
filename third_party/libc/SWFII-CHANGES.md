# libc: modified copy of libc 0.2.191

- Upstream: https://github.com/rust-lang/libc
- Licence: MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE here)

## Changed by SWFii

- `src/unix/newlib/wii.rs` (new), `src/unix/newlib/mod.rs`, `src/unix/mod.rs`: definitions for the Wii target (`rvl-ios`, devkitPPC newlib + libogc). Used by SWFii and by Rust's std when it is built for the Wii.

All other files are identical to the upstream release.
