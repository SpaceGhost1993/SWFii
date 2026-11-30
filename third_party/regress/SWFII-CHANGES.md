# regress: modified copy of regress 0.10.3 (Ruffle's fork, https://github.com/ruffle-rs/regras3 rev 6d48179d)

- Upstream: https://github.com/ruffle-rs/regras3
- Licence: MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE here)

## Changed by SWFii

- `src/bytesearch.rs` `ByteBitmap::unsafe_find_in_slice`: `to_le_bytes` -> `to_ne_bytes`, so character-class searches report correct positions on big-endian CPUs such as the Wii (they were up to 3 bytes off). Little-endian code is unchanged.
- `src/lib.rs`: `WIIFLASH_M118_NATIVE_ORDER` switch (SD:/wiiflash/m118-regex-off.txt restores the old order).
- Details: `CHANGES-WIIFLASH.txt`.

All other files are identical to the upstream release.
