"""Build icon.bin: Wii Radio's icon with SWFii's logo on its dotted backdrop, retinted red."""

import os
import sys

from PIL import Image

sys.path.insert(0, os.path.dirname(__file__))

import tpl as T
from config import ICON_CAP, LAYOUT_DONOR, OUT, ROOT
from wiilib import U8, WAD, pack_lz77_imd5, unpack_lz77_imd5


def main():
    app = WAD.load(LAYOUT_DONOR).contents[0]
    meta = U8.load(app[app.find(U8.MAGIC.to_bytes(4, "big")):])
    arc = U8.load(unpack_lz77_imd5(meta.get("meta/icon.bin")))
    for name in ("back", "title"):
        img = Image.open(os.path.join(ROOT, "icon", name + ".png")).convert("RGBA")
        arc.replace(f"arc/timg/{name}.tpl", T.build([(img, T.RGB5A3, None, img.size)]))
    assert not arc.check_tree()
    raw = arc.to_bytes()
    assert len(raw) <= ICON_CAP, f"icon.bin is {len(raw):,} bytes, over the Menu's {ICON_CAP:,}"
    open(os.path.join(OUT, "icon.bin"), "wb").write(pack_lz77_imd5(raw))
    print(f"icon.bin: {len(raw):,} bytes uncompressed ({len(raw) / ICON_CAP:.0%} of the Menu's cap)")


if __name__ == "__main__":
    main()
