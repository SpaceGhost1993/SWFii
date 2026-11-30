"""Mission #11: original CC0 text-rendering fixture (no third-party data).

Device-font (_sans -> embedded Noto Sans glyphs) dynamic text at 8..24 px,
upper/lower case and thin-stroke letters, on white, dark and coloured panels,
plus a horizontally scaled (0.75) and an enlarged (1.5) copy. Used to compare
glyph rendering at 4:3 and in the emulated 16:9 squeeze, with and without
glyph edge antialiasing.
"""
import struct, sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s

W, H = 640, 480
t = s.tag(9, b'\x30\x30\x30') + s.define_font2_device(1, '_sans')
panels = [((255, 255, 255), (0, 0, 0)), ((40, 40, 48), (255, 255, 255)), ((150, 160, 150), (10, 50, 60))]
cid, depth = 10, 1
for i, (bg, fg) in enumerate(panels):
    y0 = 10 + i * 150
    sh = s.Shape()
    f = sh.solid(bg + (255,))
    sh.path(f, 0, (5, y0), [('L', 635, y0), ('L', 635, y0 + 145), ('L', 5, y0 + 145), ('L', 5, y0)])
    t += s.tag(32, sh.encode(cid)) + s.place(depth, char=cid)
    cid += 1; depth += 1
    y = y0 + 4
    for size in (8, 10, 12, 14, 16, 20, 24):
        if y + size + 6 > y0 + 145:
            break
        txt = f'{size}px Explosives Items Modes Counter mwMW iIlt1 ABCxyz'
        t += s.define_edit_text(cid, 0, 0, 620, size + 6, 1, size, fg + (255,), txt)
        t += s.place(depth, char=cid, mtx=s.matrix(tx=int(12 * 20), ty=int(y * 20)))
        cid += 1; depth += 1
        y += size + 6
# scaled copies (glyphs through a non-identity transform)
for sx, sy, ty in ((0.75, 1.0, 452), (1.5, 1.5, 420)):
    t += s.define_edit_text(cid, 0, 0, 420, 20, 1, 12, (255, 220, 120, 255), f'scale {sx}x{sy} Explosives mwMW iIlt1')
    t += s.place(depth, char=cid, mtx=s.matrix(sx=sx, sy=sy, tx=int(330 * 20), ty=int(ty * 20)))
    cid += 1; depth += 1
t += s.tag(1, b'')
out = Path(__file__).resolve().parents[1] / 'games/text_glyphs.swf'
out.write_bytes(s.swf(8, W, H, 30, 1, t))
print(out, out.stat().st_size, 'bytes')
