"""Mission 60: original CC0 fixture for the GX render-to-texture cache path (no game assets). Writes games/gx_cache_m60.swf
(SWF 8, 640x480, 40 root frames). Sprite 100 holds what a cache can contain: overlapping translucent shapes, a linear
gradient with alpha, a bitmap fill with alpha (premultiplied ARGB), a mask layer, and a nested half-alpha clip that rotates
every frame (so every cache is redrawn every frame). The root places it with
  d1 cacheAsBitmap | d2 blur 8x8 (2 passes) | d3 glow (red, 6x6) | d4 a sprite that draws sprite 100 with blend ADD inside a
  cacheAsBitmap clip (not supported by the GX path -> CPU fallback) | d5 a 720-pixel-wide cacheAsBitmap clip (larger than
  the EFB -> CPU fallback) | d6 blur + 70% alpha with a scale animated on the root timeline.
Used by compare_m60.py (m59 identity, m60ab tolerance)."""
from pathlib import Path
import math
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s  # noqa: E402

H = Path(__file__).resolve().parents[1]


def place3(depth, char=None, mtx=None, cx=None, filters=b'', nfilters=0, blend=None, cache=False):
    f1 = (0x08 if cx else 0) | (0x04 if mtx else 0) | (0x02 if char else 0)
    f2 = (0x04 if cache else 0) | (0x02 if blend else 0) | (0x01 if nfilters else 0)
    body = bytes([f1, f2]) + struct.pack('<H', depth)
    if char:
        body += struct.pack('<H', char)
    if mtx:
        body += mtx
    if cx:
        body += cx
    if nfilters:
        body += bytes([nfilters]) + filters
    if blend:
        body += bytes([blend])
    if cache:
        body += b'\x01'
    return s.tag(70, body)


def fixed(v):
    return struct.pack('<I', int(v * 65536))


def blur(bx, by, passes):
    return b'\x01' + fixed(bx) + fixed(by) + bytes([passes << 3])


def glow(rgba, bx, by, strength, passes):
    return b'\x02' + bytes(rgba) + fixed(bx) + fixed(by) + struct.pack('<H', int(strength * 256)) + bytes([0x20 | passes])


def rect_path(sh, fill, x, y, w, h):
    sh.path(fill, 0, (x, y), [('L', x + w, y), ('L', x + w, y + h), ('L', x, y + h), ('L', x, y)])


def circle_path(sh, fill, cx, cy, r):
    k = r * math.tan(math.pi / 8)
    pts = []
    for i in range(8):
        a0, a1 = i * math.pi / 4, (i + 1) * math.pi / 4
        am = (a0 + a1) / 2
        c = r / math.cos(math.pi / 8)
        pts.append(('Q', cx + c * math.cos(am), cy + c * math.sin(am), cx + r * math.cos(a1), cy + r * math.sin(a1)))
    sh.path(fill, 0, (cx + r, cy), pts)


t = s.tag(9, b'\x30\x38\x40')
# bitmap 4: 16x16 checker, opaque yellow / half-transparent purple (premultiplied ARGB)
px = b''.join(bytes([255, 255, 230, 40]) if (x // 4 + y // 4) % 2 else bytes([128, 90, 20, 120]) for y in range(16) for x in range(16))
t += s.bits_lossless2(4, 16, 16, px)
# shape 1: two overlapping translucent squares
sh = s.Shape(); a = sh.solid((230, 40, 40, 150)); b = sh.solid((40, 200, 90, 110))
rect_path(sh, a, 0, 0, 90, 90); rect_path(sh, b, 45, 45, 90, 90); t += sh.encode(1)
# shape 2: gradient circle (opaque blue -> transparent white)
sh = s.Shape()
grad = b'\x10' + s.matrix(sx=160 * 20 / 32768, sy=160 * 20 / 32768, tx=80 * 20, ty=80 * 20) + b'\x02' + bytes([0, 30, 60, 220, 255]) + bytes([255, 255, 255, 255, 0])
sh.fills.append(grad); circle_path(sh, len(sh.fills), 80, 80, 70); t += sh.encode(2)
# shape 3: bitmap-filled rectangle (repeat)
sh = s.Shape(); f = sh.bitmap(4, s.matrix(sx=40, sy=40), smooth=False, repeat=True); rect_path(sh, f, 0, 0, 100, 60); t += sh.encode(3)
# shape 5: mask circle; shape 6: stripes under the mask
sh = s.Shape(); circle_path(sh, sh.solid((0, 0, 0, 255)), 50, 50, 45); t += sh.encode(5)
sh = s.Shape(); c1 = sh.solid((250, 160, 0, 255)); c2 = sh.solid((20, 20, 120, 200))
for i in range(10):
    rect_path(sh, c1 if i % 2 else c2, i * 10, 0, 10, 100)
t += sh.encode(6)
# sprite 101: shape 1 (nested, placed at half alpha by sprite 100)
t += s.tag(39, struct.pack('<HH', 101, 1) + s.place(1, char=1, mtx=s.matrix(tx=-45 * 20, ty=-45 * 20)) + s.tag(1, b'') + s.tag(0, b''))
# sprite 100: 20 frames, the nested clip rotates
body = s.place(1, char=2, mtx=s.matrix(tx=0, ty=0))
body += s.place(2, char=3, mtx=s.matrix(tx=30 * 20, ty=100 * 20))
body += s.place(10, char=5, mtx=s.matrix(tx=90 * 20, ty=10 * 20), clip_depth=11)
body += s.place(11, char=6, mtx=s.matrix(tx=90 * 20, ty=10 * 20))
half = s.cxform(mult=(256, 256, 256, 128))
for fr in range(20):
    ang = fr * math.pi / 10
    m = s.matrix(sx=math.cos(ang), sy=math.cos(ang), r0=math.sin(ang), r1=-math.sin(ang), tx=100 * 20, ty=90 * 20)
    body += s.place(20, char=101 if fr == 0 else None, mtx=m, cx=half if fr == 0 else None, move=fr != 0) + s.tag(1, b'')
t += s.tag(39, struct.pack('<HH', 100, 20) + body + s.tag(0, b''))
# sprite 102: sprite 100 drawn with blend ADD (PlaceObject3 inside a sprite)
t += s.tag(39, struct.pack('<HH', 102, 1) + place3(1, char=100, mtx=s.matrix(), blend=8) + s.tag(1, b'') + s.tag(0, b''))
# shape 7 + sprite 103: 720 pixels wide
sh = s.Shape(); g = sh.solid((60, 120, 200, 180)); rect_path(sh, g, 0, 0, 720, 30); t += sh.encode(7)
t += s.tag(39, struct.pack('<HH', 103, 1) + s.place(1, char=7, mtx=s.matrix()) + s.place(2, char=100, mtx=s.matrix(tx=300 * 20, ty=-40 * 20)) + s.tag(1, b'') + s.tag(0, b''))
# root
t += place3(1, char=100, mtx=s.matrix(tx=20 * 20, ty=20 * 20), cache=True)
t += place3(2, char=100, mtx=s.matrix(tx=230 * 20, ty=20 * 20), filters=blur(8, 8, 2), nfilters=1)
t += place3(3, char=100, mtx=s.matrix(tx=440 * 20, ty=20 * 20), filters=glow((255, 0, 0, 255), 6, 6, 1.5, 1), nfilters=1)
t += place3(4, char=102, mtx=s.matrix(tx=20 * 20, ty=240 * 20), cache=True)
t += place3(5, char=103, mtx=s.matrix(tx=-40 * 20, ty=440 * 20), cache=True)
t += place3(6, char=100, mtx=s.matrix(tx=330 * 20, ty=240 * 20), cx=s.cxform(mult=(256, 256, 256, 180)), filters=blur(4, 4, 1), nfilters=1)
for fr in range(40):
    if fr:
        k = 0.8 + 0.4 * math.sin(fr * math.pi / 20)
        t += s.place(6, mtx=s.matrix(sx=k, sy=k, tx=330 * 20, ty=240 * 20), move=True)
    t += s.tag(1, b'')
(H / 'games/gx_cache_m60.swf').write_bytes(s.swf(8, 640, 480, 25, 40, t))
print('wrote games/gx_cache_m60.swf')
