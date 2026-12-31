"""Build banner.bin: Wii Radio's banner in SWFii red, with SWFii's logo, the Ruffle badge and ten game tiles.

Everything else is Wii Radio's layout and animation. Three panes change size: bg widens to 880 units so it
covers a 16:9 set (the Menu shows 832 there), Picture_01 takes the logo's shape, and m_hudson, which held the
SHOUTcast badge, takes the Ruffle badge. banner_Start runs at half speed, 60 frames, as long as the sound's
fade-in. The four textures Wii Radio left blank become 4x4 transparent ones.
"""

import os
import re
import sys

from PIL import Image

sys.path.insert(0, os.path.dirname(__file__))

import tpl as T
from config import BENZIN, LAYOUT_DONOR, OUT, ROOT, benzin
from wiilib import U8, WAD, pack_lz77_imd5, unpack_lz77_imd5

ART = os.path.join(ROOT, "banner")
BLANK = ("bann_00_eu", "bann_02_eu", "Dolby_PLII_v7_large", "moji_eu")
START_STRETCH = 2
NULL_SCALE = 0.9                 # Null_00's scale, which the logo pane sits under
LOGO_UNITS = (289.3, 203.4)      # the drop-shadow logo, its mark 286 x 201
LOGO_SHIFT = (1.95, -5.47)       # keeps the mark in place; the shadow reaches right and down
BADGE_SPOT = (94, -17)           # set on real Menu frames, clear of the frame's rounded corner


def donor_arc():
    app = WAD.load(LAYOUT_DONOR).contents[0]
    meta = U8.load(app[app.find(U8.MAGIC.to_bytes(4, "big")):])
    return U8.load(unpack_lz77_imd5(meta.get("meta/banner.bin")))


BINARY = {".xmlyt": ".brlyt", ".xmlan": ".brlan"}


def rip(data, ext):
    """Benzin picks the format from the file extension."""
    name = "in" + BINARY[ext]
    open(os.path.join(BENZIN, name), "wb").write(data)
    benzin("r", name, "out" + ext)
    return open(os.path.join(BENZIN, "out" + ext), encoding="utf-8").read()


def make(xml, ext):
    open(os.path.join(BENZIN, "in" + ext), "w", encoding="utf-8").write(xml)
    benzin("m", "in" + ext, "out" + BINARY[ext])
    return open(os.path.join(BENZIN, "out" + BINARY[ext]), "rb").read()


def set_pane(xml, name, size=None, x=None, y=None):
    """Change one picture pane's size or translation in Benzin's XML."""
    start = xml.index(f'<tag type="pic1" name="{name}"')
    end = xml.index("</tag>", start)
    block = xml[start:end]
    if size:
        block = re.sub(r"<width>[^<]*</width>", f"<width>{size[0]:.6f}</width>", block, count=1)
        block = re.sub(r"<height>[^<]*</height>", f"<height>{size[1]:.6f}</height>", block, count=1)
    if x is not None:
        block = re.sub(r"(<translate>\s*<x>)[^<]*(</x>)", rf"\g<1>{x:.6f}\g<2>", block, count=1)
    if y is not None:
        block = re.sub(r"(<translate>\s*<x>[^<]*</x>\s*<y>)[^<]*(</y>)", rf"\g<1>{y:.6f}\g<2>", block, count=1)
    return xml[:start] + block + xml[end:]


def stretch(xml, k):
    """Slow an animation by k; Wii Radio's keys one past its last frame hold values, so they move to the new end."""
    size = int(re.search(r'framesize="(\d+)"', xml).group(1))
    end = (size - 1) * k + 1
    xml = re.sub(r'framesize="\d+"', f'framesize="{end}"', xml)
    return re.sub(r"<frame>([^<]*)</frame>", lambda m: f"<frame>{min(float(m.group(1)) * k, end):.15f}</frame>", xml)


def texture(name, fmt=T.RGB5A3):
    img = Image.open(os.path.join(ART, name)).convert("RGBA")
    return T.build([(img, fmt, None, img.size)])


def main():
    arc = donor_arc()
    lyt = rip(arc.get("arc/blyt/banner.brlyt"), ".xmlyt")
    lyt = set_pane(lyt, "bg", size=(880, 480))
    lw, lh = (v / NULL_SCALE for v in LOGO_UNITS)
    dx, dy = (v / NULL_SCALE for v in LOGO_SHIFT)
    lyt = set_pane(lyt, "Picture_01", size=(lw, lh), x=dx, y=dy)
    badge = Image.open(os.path.join(ART, "badge.png"))
    lyt = set_pane(lyt, "m_hudson", size=badge.size, x=BADGE_SPOT[0], y=BADGE_SPOT[1])
    arc.replace("arc/blyt/banner.brlyt", make(lyt, ".xmlyt"))
    start = rip(arc.get("arc/anim/banner_Start.brlan"), ".xmlan")
    arc.replace("arc/anim/banner_Start.brlan", make(stretch(start, START_STRETCH), ".xmlan"))

    timg = "arc/timg/"
    arc.replace(timg + "bn_bg.tpl", texture("bn_bg.png"))
    arc.replace(timg + "bann_00.tpl", texture("swirl.png"))
    arc.replace(timg + "bann_01_eu.tpl", texture("logo.png", T.RGBA8))
    arc.replace(timg + "HUDSONCI_us.tpl", texture("badge.png"))
    tiles = sorted(os.listdir(os.path.join(ART, "tiles")))
    assert [t[:3] for t in tiles] == [f"m{i:02}" for i in range(1, 11)], tiles
    for t in tiles:
        arc.replace(timg + t[:3] + ".tpl", texture(os.path.join("tiles", t)))
    clear = Image.new("RGBA", (4, 4), (0, 0, 0, 0))
    for name in BLANK:
        arc.replace(timg + name + ".tpl", T.build([(clear, T.RGB5A3, None, clear.size)]))
    assert not arc.check_tree()

    raw = arc.to_bytes()
    os.makedirs(OUT, exist_ok=True)
    open(os.path.join(OUT, "banner.bin"), "wb").write(pack_lz77_imd5(raw))
    print(f"banner.bin: {len(raw):,} bytes uncompressed")
    for i, path in arc.paths():
        node = arc.nodes[i]
        if not node.is_dir:
            print(f"  {path:34} {len(node.data):>8,}")


if __name__ == "__main__":
    main()
