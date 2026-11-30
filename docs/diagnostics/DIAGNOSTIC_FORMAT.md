# WiiFlash diagnostic session format, version 1

A session is a finished set of files. WiiFlash saves it to `SD:/wiiflash/diagnostics/session_NNNN/`, then sends the same files to the PC if the bridge is on. Nothing streams during play.

## Files

| File | From | Contents |
|---|---|---|
| `manifest.json` | Wii, always | Build, session ID and type, game, stage, video mode, AA and Adaptive state, EFB and XFB sizes, copy filter, sample pattern, capture length, performance summary, and `missing` |
| `graphics.json` | Wii, always | GX state read at the capture, and whether a framebuffer was collected |
| `performance.csv` | Wii, recordings | One row per main loop, up to 1024 rows |
| `audio.json` | Wii, recordings | Audio counters for the capture |
| `report.txt` | Wii, recordings | The same Performance Recorder report as `export N.txt` |
| `framebuffer.wfb` | Wii, when collected | Raw frame from the XFB |
| `notes.txt` | Reserved | Not written by the Wii in this version |
| `framebuffer.png` | PC receiver | Made from `framebuffer.wfb` |
| `receipt.json` | PC receiver | Sizes, checksums, PC receive time. Its presence means the session was validated |

On the PC the folder is `session_YYYYMMDD_HHMMSS_<session id>`, using the PC clock. A folder named `incomplete_...` is a transfer that did not finish; `why_incomplete.txt` says why. Do not treat its contents as a session.

## Honesty rules

- A value that was not measured is `null`, or is listed in `missing`. Nothing is estimated in its place.
- `wall_clock_start` and `wall_clock_end` are always null, because the Wii's clock may be wrong.
- Timing uses the monotonic timebase (`t_us`, `monotonic_clock_us_at_capture`).

## performance.csv columns

All times are microseconds measured on the Wii's CPU.

| Column | Meaning |
|---|---|
| `t_us` | Time since the capture began, monotonic |
| `loop_us` | One whole main loop |
| `avm_us` | Script time, from the CPU profiler |
| `gc_us` | Garbage collection time, from the CPU profiler |
| `render_us` | Whole render step. Includes `gpu_wait_us` and `vsync_wait_us` |
| `gpu_wait_us` | Time the CPU waited at the end of the frame for GX completion and the display copy. This is not how long the GPU was busy, since the GPU also works while the CPU is submitting |
| `vsync_wait_us` | Time the CPU waited for the next retrace |
| `input_us` | Input phase |
| `tick_us` | Ruffle update |
| `draws`, `tris` | GX draw calls and triangles submitted in this frame, including both AA passes after culling |
| `allocs` | GC allocations in this loop |
| `heap_kib` | Rust heap |

CPU time to prepare and submit a frame is `render_us - gpu_wait_us - vsync_wait_us`. The summary gives it as `render_cpu_avg_us`. GPU rendering time on its own is **not collected**.

## framebuffer.wfb

A 24-byte header, big-endian, then `stride × height` bytes in the order they are stored.

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | `WFFB` |
| 4 | 2 | Version, 1 |
| 6 | 2 | Format, 1 = YUYV |
| 8 | 4 | Width in pixels |
| 12 | 4 | Height in lines |
| 16 | 4 | Stride in bytes |
| 20 | 4 | Reserved, 0 |

Each two pixels are stored as Y0 Cb Y1 Cr, ITU-R BT.601 limited range, top line first. This is the completed display copy: with AA on it holds both passes, the top half from pass 1 and the bottom half from pass 2. So it includes the vertical copy filter, dither and 4:2:2 colour sharing, and the VI then scales it horizontally.

The image is stored at XFB width. To see the display shape, use `vi_width` and `vi_height` from `manifest.json` and the `widescreen_setting`. With Adaptive Resolution the width is smaller and the VI shows it 1:1. The PNG shows stored pixels, not the TV's scaling or any analog effects.

Files saved by M28 have `height` 120: M28 saved only the top 120 of 480 lines. M29 saves all of them. The format is the same.

From M30, `manifest.json` and `graphics.json` also have `aa_preset`: `"Balanced"`, `"Sharper"` or `"Smooth"`, or `null` with hardware AA off. `gx_copy_vertical_filter` and `copy_vertical_filter` hold the coefficients the copy unit was given.

## Protocol, version 1

M28 and M29 both use version 1, and the bytes on the wire have the same format. A receiver from M29 accepts an M28 sender, and the reverse.

TCP, default port 47128. The Wii connects to the PC. All numbers are big-endian.

Every message starts with a 28-byte header: `WFDB`, version u16, type u16, session ID (12 lowercase hex characters), payload length u32, CRC-32 of the payload u32.

| Type | Name | Payload | Reply |
|---|---|---|---|
| 1 | HELLO | files u16, total bytes u32, build text up to 80 bytes | ACK |
| 2 | FILE_BEGIN | file number u16, size u32, CRC-32 u32 | none |
| 3 | FILE_DATA | file number u16, offset u32, up to 16 KiB | none |
| 4 | FILE_END | file number u16 | ACK |
| 5 | SESSION_END | none | ACK |
| 0x80 | ACK | message type u16, status u16, detail u32 | |

File numbers: 1 manifest.json, 2 performance.csv, 3 audio.json, 4 graphics.json, 5 framebuffer.wfb, 6 notes.txt, 7 report.txt. The Wii sends a number, never a name, so it cannot choose a path.

Status: 0 ok, 1 already received, 2 unsupported version, 3 malformed, 4 checksum mismatch, 5 too large, 6 unknown file, 7 incomplete, 8 receiver error.

The Wii reports success only after status 0 for SESSION_END, or status 1 for HELLO, which means the PC already holds that validated session.

### Limits enforced by the receiver

| Limit | Value |
|---|---|
| Message payload | 32 KiB, refused before reading it |
| Session total | 3 MiB |
| manifest, audio, graphics | 64 KiB each |
| performance.csv | 512 KiB |
| report.txt | 256 KiB |
| framebuffer.wfb | 1.5 MiB |
| notes.txt | 16 KiB |
| Silence | 20 s, then the connection is dropped |
| One session | 180 s |
| Output folder | 2048 MB, then sessions are refused |
| Source address | Private addresses only |

### Wii limits

| Step | Limit |
|---|---|
| Network start | 30 s |
| Connect | 8 s |
| Waiting for room to send one chunk (4 KiB), or for one ACK | 15 s |
| A chunk already handed to the IOS | The IOS's own TCP limit, unknown. Only the worker waits, not the game |
| Whole session | 120 s (checked between data messages) |
| Attempts | One per session. No automatic retry. After a failed send the position is unknown (`send error -1001`), so nothing is resent |
| Workers | One at a time |
