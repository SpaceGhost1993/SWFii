# symphonia-core: modified copy of symphonia-core 0.5.5

- Upstream: https://github.com/pdeljanov/Symphonia
- Licence: MPL-2.0 (LICENSE here; every source file keeps its MPL-2.0 header)

## Changed by SWFii

- `src/dsp/fft.rs`: the FFT twiddle-factor tables are built on the heap at first use instead of being stored inline in lazy statics. Values and algorithm unchanged; removes 512 KiB of permanent memory on the Wii (Mission 102).
- Release packages ship this complete modified source as `symphonia-core-m102-source.zip` (made by `tools/make_tester_package_m118.py`).

All other files are identical to the upstream release.
