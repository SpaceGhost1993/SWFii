# jpeg-decoder: modified copy of jpeg-decoder 0.3.2

- Upstream: https://github.com/image-rs/jpeg-decoder
- Licence: MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE here)

## Changed by SWFii

- `src/decoder.rs`, `src/worker/mod.rs`: always the immediate (single-thread) worker. The multithreaded worker started threads that libogc cannot detach, which leaked 2 MiB stacks on the Wii (Mission 47).

All other files are identical to the upstream release.
