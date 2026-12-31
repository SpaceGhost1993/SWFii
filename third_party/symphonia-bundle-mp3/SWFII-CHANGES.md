# symphonia-bundle-mp3: modified copy of symphonia-bundle-mp3 0.5.5

- Upstream: https://github.com/pdeljanov/Symphonia
- Licence: MPL-2.0 (LICENSE here; every source file keeps its MPL-2.0 header)

## Changed by SWFii

- `src/layer3/mod.rs`, `src/decoder.rs`: `reset()` writes the initial Layer 3 state into the existing state instead of allocating a new one (Mission 139).
- `src/decoder.rs`: `try_new` allocates the Layer 3 state (Mission 141) and the buffer for one decoded frame (Mission 153) so that missing memory is an error, not the end of the program.
- Decoding is unchanged. Release packages ship this complete modified source and its diff as `symphonia-bundle-mp3-m139-source.zip` (made by `tools/make_release_package.py`).

All other files are identical to the upstream release.
