"""Assemble the channel WAD: build_wad.py [out.wad] [--vwii]

Starts from Tantric's FCE Ultra GX channel, as the VBoy Color GX channel does: its ticket, TMD (IOS58) and
certificate chain, its untouched NAND loader (content 1), and its forwarder (content 2) with three data changes
in place: the two splash PNGs, zero-padded to their slots, and the boot path, which is shorter than the
original. Content 0 is its banner archive with our icon.bin, banner.bin and sound.bin; the IMET header gets the
new sizes and the name.
"""

import hashlib
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(__file__))

from config import BOOT_PATH, CHANNEL_DONORS, OUT, ROOT, TITLE, TITLE_ID, USERNAME
from wiilib import U8, WAD, imd5_unwrap, imet_set, imet_verify, unpack_lz77_imd5

OLD_PATH = b"%s:/apps/fceugx/boot.dol"
SPLASH_ROOM = {"4-3": 165_683, "16-9": 157_270}    # the PNGs' lengths in Tantric's Wii and vWii forwarders


def splash_path(tag):
    return os.path.join(ROOT, "splash", f"splash-{tag}.png")


def splash_slots(fw):
    """{tag: (offset, length)} of the forwarder's two splash PNGs: its first two 640x480 RGB PNGs, 4:3 first."""
    found, i = [], 0
    while len(found) < 2:
        i = fw.find(b"\x89PNG\r\n\x1a\n", i)
        assert i >= 0, "the forwarder has fewer than two splash PNGs"
        if fw[i + 16:i + 24] == struct.pack(">II", 640, 480) and fw[i + 25] == 2:
            found.append((i, fw.find(b"IEND", i) + 8 - i))
        i += 8
    out = dict(zip(SPLASH_ROOM, found))
    assert all(room == SPLASH_ROOM[tag] for tag, (_, room) in out.items()), "the splash slots aren't the expected sizes"
    return out


def patch_forwarder(fw):
    """The splash PNGs and the boot path, in place; the rest of each slot is zeroed."""
    out = bytearray(fw)
    for tag, (at, room) in splash_slots(fw).items():
        png = open(splash_path(tag), "rb").read()
        assert png[25] == 2 and len(png) <= room, f"splash-{tag}.png must be an RGB PNG of at most {room:,} bytes"
        out[at:at + room] = png.ljust(room, b"\0")
    i = fw.index(OLD_PATH)
    assert fw.count(OLD_PATH) == 1 and len(BOOT_PATH) <= len(OLD_PATH)
    out[i:i + len(OLD_PATH)] = BOOT_PATH.ljust(len(OLD_PATH), b"\0")
    return bytes(out), i


def wad_path(console):
    return os.path.join(OUT, f"{TITLE} - {TITLE_ID} [{USERNAME}] ({'vWii' if console == 'vwii' else 'Wii'}).wad")


def build(console="wii", out_path=None):
    w = WAD.load(CHANNEL_DONORS[console])
    app = w.contents[0]
    cut = app.find(U8.MAGIC.to_bytes(4, "big"))
    prefix, meta = app[:cut], U8.load(app[cut:])
    for part in ("icon", "banner", "sound"):
        meta.replace(f"meta/{part}.bin", open(os.path.join(OUT, f"{part}.bin"), "rb").read())
    assert not meta.check_tree()

    sizes = (len(unpack_lz77_imd5(meta.get("meta/icon.bin"))), len(unpack_lz77_imd5(meta.get("meta/banner.bin"))),
             len(imd5_unwrap(meta.get("meta/sound.bin"))))
    app = imet_set(prefix + meta.to_bytes(), TITLE, sizes)
    assert imet_verify(app)
    w.contents[0] = app
    w.contents[2], at = patch_forwarder(w.contents[2])
    w.set_title_id(TITLE_ID)
    out = out_path or wad_path(console)
    return out, w.save(out), sizes, at


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if a != "--vwii"]
    console = "vwii" if "--vwii" in sys.argv else "wii"
    out, size, sizes, at = build(console, args[0] if args else None)
    print(f"wrote {out}  {size:,} bytes")
    print(f"  IMET sizes icon={sizes[0]:,} banner={sizes[1]:,} sound={sizes[2]:,}; boot path patched at {at:#x}")
    for i, c in enumerate(WAD.load(out).contents):
        print(f"  content{i}  {len(c):,} bytes  sha1 {hashlib.sha1(c).hexdigest()[:16]}")
