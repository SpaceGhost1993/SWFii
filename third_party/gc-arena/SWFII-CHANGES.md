# gc-arena: modified copy of gc-arena 0.7.0

- Upstream: https://github.com/kyren/gc-arena
- Licence: MIT OR CC0-1.0 (LICENSE-MIT, LICENSE-CC0 here)

## Changed by SWFii

- `src/metrics.rs`, `src/context.rs`, `src/gc.rs`, `src/types.rs`: memory accounting for SWFii's memory pressure control, short collection steps, reading ahead while objects are visited, and optional allocation-origin counting (Cargo features `wiiflash-types`, `wiiflash-origins`, used only by PC diagnostics).
- `src/lib.rs`, `src/lock.rs`: what the above needs from the rest of the crate.
- `Cargo.toml`: the features.

All other files are identical to the upstream release.
