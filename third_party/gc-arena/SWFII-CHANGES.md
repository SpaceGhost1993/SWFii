# gc-arena: modified copy of gc-arena 0.7.0

- Upstream: https://github.com/kyren/gc-arena
- Licence: MIT OR CC0-1.0 (LICENSE-MIT, LICENSE-CC0 here)

## Changed by SWFii

- `src/metrics.rs`, `src/context.rs`, `src/gc.rs`: memory accounting used by SWFii's memory pressure controller, and optional allocation-origin counting (Cargo features `wiiflash-types`, `wiiflash-origins`, used only by PC diagnostics).
- `Cargo.toml`: the two features above.

All other files are identical to the upstream release.
