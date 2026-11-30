#!/usr/bin/env python3
"""Turns a WiiFlash framebuffer file (framebuffer.wfb) into a PNG, with no Wii and no network.
    python wfb_to_png.py framebuffer.wfb                 writes framebuffer.png next to it
    python wfb_to_png.py framebuffer.wfb -o picture.png  chooses the name
It decodes with the receiver's own functions, so the two cannot disagree. It never overwrites a file unless you add --force, and it never changes the .wfb.
Needs Python 3 and wiiflash_receiver.py in the same folder. Nothing else."""
import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import wiiflash_receiver as R

MAX_BYTES = R.FILES[5][1]  # the same limit the receiver applies to this file
FULL_FRAME_LINES = 480


def convert(source, target=None, force=False):
    """Returns (target path, facts). Raises ValueError with a plain reason if the file is refused."""
    source = Path(source)
    if not source.is_file():
        raise ValueError(f'{source} is not a file')
    size = source.stat().st_size
    if size == 0:
        raise ValueError(f'{source.name} is empty, so there is no image in it. Files from a failed transfer can be empty: use the copy on the SD card')
    if size > MAX_BYTES:
        raise ValueError(f'{source.name} is {size} bytes, over the {MAX_BYTES} byte limit for a framebuffer file')
    data = source.read_bytes()
    _, width, height, stride, offset = R.parse_fb(data)
    target = Path(target) if target else source.with_suffix('.png')
    if target.exists() and not force:
        raise ValueError(f'{target} already exists. Use -o for another name, or --force to replace it')
    target.write_bytes(R.png_bytes(width, height, R.yuyv_to_rgb(data, offset, width, height, stride)))
    return target, dict(width=width, height=height, stride=stride, size=size)


def main(argv=None):
    p = argparse.ArgumentParser(description='Convert a WiiFlash framebuffer.wfb file to PNG.')
    p.add_argument('wfb', help='the .wfb file')
    p.add_argument('-o', '--output', help='PNG file to write. Default: same name, ending in .png')
    p.add_argument('--force', action='store_true', help='replace the PNG if it already exists')
    args = p.parse_args(argv)
    try:
        target, f = convert(args.wfb, args.output, args.force)
    except (ValueError, OSError) as e:
        print(f'Not converted: {e}')
        return 1
    print(f'Wrote {target}')
    print(f'  Image:   {f["width"]} x {f["height"]} pixels, YUV 4:2:2 from the Wii XFB, stride {f["stride"]} bytes, file {f["size"]} bytes')
    if f['height'] < FULL_FRAME_LINES:
        print(f'  WARNING: this file has only {f["height"]} lines, so it is not a full frame. WiiFlash M28 saved only the top 120 of 480 lines. That is a capture bug fixed in M29,')
        print('           and the rest of the frame was never saved. Colours and the top of the picture are still real.')
    manifest = Path(args.wfb).with_name('manifest.json')
    try:
        m = json.loads(manifest.read_text(encoding='utf8'))
        print(f'  Build:   {m.get("wiiflash_version")}')
        print(f'  Game:    {m.get("game")}, session {m.get("session_id")}, AA {"on" if m.get("aa_on") else "off"}, Adaptive {"on" if m.get("adaptive_resolution_on") else "off"}')
    except (OSError, ValueError, AttributeError):
        print('  No readable manifest.json beside this file, so there are no further details.')
    print('  The PNG shows pixels as stored. On a TV, the Wii stretches them to the display shape.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
