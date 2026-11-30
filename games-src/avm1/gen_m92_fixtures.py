"""Mission 92 fixtures (original, CC0): shape registration, lossless bitmap decoding and glow/shadow filter caches.

Writes into <outdir>:
  shapes_m92.swf    SWF 8, 12 frames. Large shapes: 120 curved flower contours with 12 fill styles and 4 line styles,
                    a 6000-edge zigzag spiral (vertex/index buffer growth), a 1200-contour grid with alternating fills.
                    They are placed, removed, placed again at other scales and rotations (repeated registration and
                    scale copies of the same definitions).
  lossless_m92.swf  SWF 8, 4 frames. DefineBitsLossless (tag 20) in all three formats (8-bit palette, 15-bit RGB, 32-bit
                    XRGB) and DefineBitsLossless2 (tag 36) palette with alpha (indices beyond the palette included) and
                    32-bit ARGB, odd widths (row padding), plus a 1025x580 palette image (the size class of the Mission 91
                    Super Smash Flash failure). All are drawn through bitmap fills of shapes (the lazy-decode path).
  glow_m92.swf      SWF 8, 16 frames. Drawing-API clips with GlowFilter, inner glow, knockout glow, DropShadowFilter
                    (with and without hideObject) and Glow+Blur lists, rotated and scaled every frame so their
                    filter caches are re-rendered each frame.
"""
import importlib.util
import math
import struct
import sys
import zlib
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm


def show_frame():
    return S.tag(1, b'')


def remove(depth):
    return S.tag(28, struct.pack('<H', depth))  # RemoveObject2


# ------------------------------------------------------------------------------------------------ shapes_m92
def flower_shape(sid):
    s = S.Shape()
    fills = [s.solid(((i * 53) % 256, (i * 97 + 40) % 256, (i * 31 + 90) % 256, 255)) for i in range(12)]
    lines = [s.line(w, c) for w, c in ((1, (0, 0, 0, 255)), (2, (255, 255, 255, 200)), (3, (20, 20, 120, 255)), (0.5, (200, 0, 0, 255)))]
    for k in range(120):
        cx, cy = 30 + (k % 12) * 50, 30 + (k // 12) * 42
        r, petals = 14 + (k % 5) * 3, 5 + k % 4
        pts = []
        for j in range(petals * 2):
            a = j * math.pi / petals
            rr = r if j % 2 == 0 else r * 0.45
            pts.append((cx + rr * math.cos(a), cy + rr * math.sin(a)))
        edges = []
        for j in range(len(pts)):
            p0, p1 = pts[j], pts[(j + 1) % len(pts)]
            mid = ((p0[0] + p1[0]) / 2, (p0[1] + p1[1]) / 2)
            ctl = (cx + (mid[0] - cx) * 1.35, cy + (mid[1] - cy) * 1.35)
            edges.append(('Q', ctl[0], ctl[1], p1[0], p1[1]))
        s.path(fills[k % 12], lines[k % 4] if k % 3 else 0, pts[0], edges)
    return s.encode(sid)


def spiral_shape(sid, n=6000):
    s = S.Shape()
    f = s.solid((40, 160, 220, 255))
    ln = s.line(1, (10, 10, 10, 255))
    pts = []
    for i in range(n):
        a = i * 0.05
        rad = 4 + i * 0.035 + (3 if i % 2 else -3)
        pts.append((320 + rad * math.cos(a), 240 + rad * math.sin(a)))
    s.path(f, ln, pts[0], [('L', x, y) for x, y in pts[1:]] + [('L', pts[0][0], pts[0][1])])
    return s.encode(sid)


def grid_shape(sid):
    s = S.Shape()
    fa, fb = s.solid((230, 200, 40, 255)), s.solid((60, 40, 140, 255))
    for k in range(1200):
        x, y = (k % 40) * 16, (k // 40) * 16
        s.path(fa if (k + k // 40) % 2 else fb, 0, (x + 1, y + 1), [('L', x + 14, y + 1), ('L', x + 14, y + 14), ('L', x + 1, y + 14), ('L', x + 1, y + 1)])
    return s.encode(sid)


def build_shapes():
    t = flower_shape(1) + spiral_shape(2) + grid_shape(3)
    frames = [
        [S.place(1, 1, S.matrix())],
        [S.place(2, 2, S.matrix(0.8, 0.8, tx=64 * 20, ty=48 * 20))],
        [remove(1), remove(2), S.place(3, 3, S.matrix())],
        [remove(3), S.place(1, 1, S.matrix(0.5, 0.5, tx=160 * 20, ty=120 * 20))],
        [S.place(2, 2, S.matrix(0.4, 0.4, tx=10 * 20, ty=10 * 20)), S.place(3, 3, S.matrix(0.3, 0.3, tx=400 * 20, ty=300 * 20))],
        [remove(1), remove(2), remove(3)],
        [S.place(1, 1, S.matrix(1.6, 1.6, 0.3, -0.3, tx=-100 * 20, ty=-50 * 20))],
        [S.place(2, 2, S.matrix(1.0, 1.0, 0.5, -0.5, tx=0, ty=0))],
        [remove(1), S.place(3, 3, S.matrix(2.0, 2.0, tx=-200 * 20, ty=-100 * 20))],
        [remove(2), remove(3), S.place(1, 1, S.matrix())],
        [S.place(1, move=True, mtx=S.matrix(0.9, 0.9, 0.1, -0.1, tx=20 * 20, ty=10 * 20))],
        [S.place(2, 2, S.matrix(0.7, 0.7, tx=100 * 20, ty=70 * 20))],
    ]
    for f in frames:
        t += b''.join(f) + show_frame()
    return S.swf(8, 640, 480, 30, len(frames), t)


# ---------------------------------------------------------------------------------------------- lossless_m92
def lossless(tag_code, cid, fmt, w, h, data, table=None):
    body = struct.pack('<HBHH', cid, fmt, w, h) + (bytes([table]) if fmt == 3 else b'') + zlib.compress(data, 9)
    return S.tag(tag_code, body)


def pixels(seed, n):
    x = seed * 2654435761 % (1 << 32) or 1
    out = bytearray()
    for _ in range(n):
        x ^= (x << 13) & 0xffffffff
        x ^= x >> 17
        x ^= (x << 5) & 0xffffffff
        out.append((x >> 7) & 0xff)
    return bytes(out)


def palette_image(w, h, colors, alpha, seed, beyond=0):
    pal = bytearray()
    for i in range(colors):
        r, g, b = (i * 37) % 256, (i * 91 + 20) % 256, (i * 151 + 60) % 256
        a = (i * 29 + 30) % 256 if alpha else None
        if alpha:  # premultiplied
            pal += bytes([r * a // 255, g * a // 255, b * a // 255, a])
        else:
            pal += bytes([r, g, b])
    pw = (w + 3) & ~3
    rnd = pixels(seed, pw * h)
    idx = bytearray()
    for y in range(h):
        for x in range(pw):
            v = (x // 3 + y // 2 + rnd[y * pw + x] % 3) % (colors + beyond)
            idx.append(v)
    return bytes(pal) + bytes(idx)


def rgb15_image(w, h, seed):
    pw = (w + 1) & ~1
    out = bytearray()
    for y in range(h):
        for x in range(pw):
            v = ((x * 3) & 31) << 10 | ((y * 2) & 31) << 5 | ((x + y + seed) & 31)
            out += struct.pack('>H', v)
    return bytes(out)


def argb_image(w, h, seed, alpha):
    out = bytearray()
    for y in range(h):
        for x in range(w):
            a = (x * 255 // max(w - 1, 1)) if alpha else 255
            r, g, b = (x * 7 + seed) % 256, (y * 11) % 256, (x * y + seed) % 256
            if alpha:
                r, g, b = r * a // 255, g * a // 255, b * a // 255
            out += bytes([a if alpha else 0, r, g, b])
    return bytes(out)


def bitmap_rect(sid, bid, x, y, w, h, scale=1.0):
    s = S.Shape()
    # bitmap matrix in twips per pixel = 20 * scale, placed at (x, y)
    f = s.bitmap(bid, S.matrix(20 * scale, 20 * scale, tx=int(x * 20), ty=int(y * 20)), smooth=False, repeat=False)
    W, H = w * scale, h * scale
    s.path(f, 0, (x, y), [('L', x + W, y), ('L', x + W, y + H), ('L', x, y + H), ('L', x, y)])
    return s.encode(sid)


def build_lossless():
    imgs = [  # (tag, id, fmt, w, h, data, table)
        (20, 10, 3, 37, 23, palette_image(37, 23, 20, False, 1), 19),
        (20, 11, 4, 35, 21, rgb15_image(35, 21, 3), None),
        (20, 12, 5, 33, 19, argb_image(33, 19, 5, False), None),
        (36, 13, 3, 39, 17, palette_image(39, 17, 12, True, 7, beyond=4), 11),
        (36, 14, 5, 31, 25, argb_image(31, 25, 9, True), None),
        (36, 15, 3, 1025, 580, palette_image(1025, 580, 256, True, 11), 255),
    ]
    t = b''
    for tg, cid, fmt, w, h, data, table in imgs:
        t += lossless(tg, cid, fmt, w, h, data, table)
    pos = [(10, 10), (80, 10), (150, 10), (220, 10), (290, 10)]
    for k, (tg, cid, fmt, w, h, _, _) in enumerate(imgs[:5]):
        t += bitmap_rect(100 + k, cid, pos[k][0], pos[k][1], w, h, 2.0 if k % 2 else 1.5)
    t += bitmap_rect(105, 15, 10, 100, 1025, 580, 0.5)
    t += b''.join(S.place(1 + k, 100 + k, S.matrix()) for k in range(5)) + show_frame()
    t += S.place(10, 105, S.matrix()) + show_frame()
    t += S.place(10, move=True, mtx=S.matrix(1.1, 1.1, 0.05, -0.05, tx=-20 * 20, ty=-10 * 20)) + show_frame()
    t += remove(10) + S.place(11, 105, S.matrix(0.6, 0.6, tx=200 * 20, ty=200 * 20)) + show_frame()
    return S.swf(8, 640, 480, 30, 4, t)


# ------------------------------------------------------------------------------------------------- glow_m92
def path(*names):
    def b(a):
        a.push(names[0]).getvar()
        for n in names[1:]:
            a.push(n).getmember()
    return b


def callm(a, obj, method, *args):
    for v in reversed(args):
        if callable(v):
            v(a)
        else:
            a.push(v)
    a.push(len(args))
    obj(a)
    a.push(method).callmethod()
    a.raw(0x17)


def new_flash(a, var, pkg, cls, *args):
    a.push(var, *reversed(args), len(args))
    path('flash', pkg)(a)
    a.push(cls).raw(0x53).setvar()


def setm(a, obj, member, val):
    obj(a)
    a.push(member)
    val(a) if callable(val) else a.push(val)
    a.setmember()


def build_glow():
    a = Asm()
    clips = []
    # (name, depth, x, y, colour, filter builders)
    specs = [
        ('g1', 'GlowFilter', (0xff3300, 1.0, 12, 12, 2.0, 2, False, False)),
        ('g2', 'GlowFilter', (0x00ffcc, 0.8, 20, 6, 1.5, 3, True, False)),       # inner
        ('g3', 'GlowFilter', (0x3366ff, 1.0, 10, 10, 3.0, 1, False, True)),       # knockout
        ('g4', 'DropShadowFilter', (8, 45, 0x000000, 0.7, 6, 6, 1.0, 2, False, False, False)),
        ('g5', 'DropShadowFilter', (6, 135, 0x660066, 1.0, 10, 4, 2.0, 1, False, False, True)),  # hideObject
        ('g6', 'GlowFilter', (0xffff00, 1.0, 8, 8, 1.0, 2, False, False)),        # + blur below
    ]
    for k, (name, cls, fargs) in enumerate(specs):
        x, y = 90 + (k % 3) * 200, 110 + (k // 3) * 220
        a.push(10 + k, name, 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
        clip = path(name)
        callm(a, clip, 'beginFill', 0x30a0f0 + k * 0x101010, 100)
        callm(a, clip, 'lineStyle', 2, 0x202020, 100)
        callm(a, clip, 'moveTo', -50, -30)
        callm(a, clip, 'curveTo', 0, -70, 50, -30)
        callm(a, clip, 'curveTo', 70, 20, 30, 40)
        callm(a, clip, 'lineTo', -30, 40)
        callm(a, clip, 'curveTo', -70, 10, -50, -30)
        callm(a, clip, 'endFill')
        setm(a, clip, '_x', x)
        setm(a, clip, '_y', y)
        new_flash(a, 'f' + name, 'filters', cls, *fargs)
        if name == 'g6':
            new_flash(a, 'b' + name, 'filters', 'BlurFilter', 3, 3, 1)
            a.push('b' + name).getvar().push('f' + name).getvar().push(2).raw(0x42)
        else:
            a.push('f' + name).getvar().push(1).raw(0x42)
        a.raw(0x87, b'\x00').raw(0x17)  # StoreRegister r0; pop
        clip(a)
        a.push('filters').raw(0x96, b'\x04\x00').setmember()
        clips.append(name)
    a.push('n', 0).setvar()
    t = I.do_action(a) + show_frame()
    for fr in range(1, 16):
        b = Asm()
        for k, name in enumerate(clips):
            setm(b, path(name), '_rotation', (fr * (7 + k * 3)) % 360)
            setm(b, path(name), '_xscale', 80 + (fr * 9 + k * 13) % 60)
            setm(b, path(name), '_yscale', 120 - (fr * 5 + k * 7) % 50)
        t += I.do_action(b) + show_frame()
    return S.swf(8, 640, 480, 30, 16, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm92'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'shapes_m92.swf').write_bytes(build_shapes())
    (out / 'lossless_m92.swf').write_bytes(build_lossless())
    (out / 'glow_m92.swf').write_bytes(build_glow())
    for f in sorted(out.glob('*_m92.swf')):
        print(f.name, f.stat().st_size)
