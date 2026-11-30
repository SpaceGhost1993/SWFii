"""Mission 97 fixtures (original, CC0).

bitmaps_m97.swf    SWF 8, 640x480, 3 frames: lossless bitmaps LARGER THAN 1024 px (GX textures are at most 1024; the image is
                   box-downscaled). M97 builds the downscaled texture from rows (streamed) instead of decoding the whole
                   image; the texture must be identical. A 203x3688 256-colour palette image with alpha (the size of the
                   M96 Super Smash Flash FATAL bitmap: 2,994,656 B RGBA, over the 2 MiB CPU-backing budget), 2100x300 ARGB,
                   1100x600 RGB15, 1025x3 palette (under the budget: M96 path kept), 9x2051 RGB15 (under the budget).
                   Placed, moved/scaled, rotated.
gradients_m97.swf  SWF 8, 640x480, 3 frames: 30 shapes with linear and radial gradient fills (pad / repeat / reflect,
                   RGB and linear-RGB interpolation, 1..15 records, out-of-order ratios, transparent stops), first
                   appearing on frames 1 and 2 (scene-transition shape registrations; M97 bakes the gradient textures with
                   the stop table built once - identical texels).
"""
import importlib.util
import random
import struct
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec2 = importlib.util.spec_from_file_location('m92f', here / 'gen_m92_fixtures.py')
F = importlib.util.module_from_spec(_spec2)
_spec2.loader.exec_module(F)


def show_frame():
    return S.tag(1, b'')


def build_bitmaps():
    L = F.lossless
    imgs = [  # (tag, id, fmt, w, h, data, table)
        (36, 20, 3, 203, 3688, F.palette_image(203, 3688, 256, True, 31), 255),
        (36, 21, 5, 2100, 300, F.argb_image(2100, 300, 33, True), None),
        (20, 22, 4, 1100, 600, F.rgb15_image(1100, 600, 35), None),
        (20, 23, 3, 1025, 3, F.palette_image(1025, 3, 40, False, 37), 39),
        (20, 24, 4, 9, 2051, F.rgb15_image(9, 2051, 39), None),
    ]
    t = b''
    for tg, cid, fmt, w, h, data, table in imgs:
        t += L(tg, cid, fmt, w, h, data, table)
    rects = [(20, 203, 3688, 10, 10, 0.12), (21, 2100, 300, 60, 20, 0.25), (22, 1100, 600, 60, 120, 0.3),
             (23, 1025, 3, 60, 330, 0.5), (24, 9, 2051, 450, 10, 0.2)]
    for k, (bid, w, h, x, y, sc) in enumerate(rects):
        t += F.bitmap_rect(200 + k, bid, x, y, w, h, sc)
    s = S.Shape()
    f = s.solid((200, 60, 40, 255))
    s.path(f, 0, (0, 0), [('L', 640, 0), ('L', 640, 480), ('L', 0, 480), ('L', 0, 0)])
    t += s.encode(199) + S.place(1, 199, S.matrix())
    t += b''.join(S.place(2 + k, 200 + k, S.matrix()) for k in range(len(rects))) + show_frame()
    t += S.place(3, move=True, mtx=S.matrix(1.3, 1.1, tx=20 * 20, ty=40 * 20)) + show_frame()
    t += S.place(2, move=True, mtx=S.matrix(0.8, 0.8, 0.15, -0.15, tx=200 * 20, ty=30 * 20)) + show_frame()
    return S.swf(8, 640, 480, 30, 3, t)


def gradient_fill(shape, kind, x, y, w, h, spread, interp, records):
    """kind 0x10 linear / 0x12 radial; gradient square (32768 twips) mapped onto (x, y, w, h) in pixels, scaled down
    so repeat / reflect spreads show several periods."""
    sx, sy = w * 20 / 32768 * 0.45, h * 20 / 32768 * 0.45
    mtx = S.matrix(sx, sy, tx=int((x + w / 2) * 20), ty=int((y + h / 2) * 20))
    body = bytes([kind]) + mtx + bytes([(spread << 6) | (interp << 4) | len(records)])
    for ratio, c in records:
        body += bytes([ratio]) + bytes(c)
    shape.fills.append(body)
    return len(shape.fills)


def build_gradients():
    rnd = random.Random(0x97)
    t = b''
    s = S.Shape()
    f = s.solid((30, 30, 60, 255))
    s.path(f, 0, (0, 0), [('L', 640, 0), ('L', 640, 480), ('L', 0, 480), ('L', 0, 0)])
    t += s.encode(99) + S.place(1, 99, S.matrix())
    places = [b'', b'']
    for k in range(30):
        x, y = 10 + (k % 6) * 105, 10 + (k // 6) * 92
        w, h = 95, 82
        n = 1 + rnd.randrange(15)
        ratios = sorted(rnd.randrange(256) for _ in range(n)) if k % 5 else [rnd.randrange(256) for _ in range(n)]
        recs = [(r, (rnd.randrange(256), rnd.randrange(256), rnd.randrange(256), 255 if k % 7 else rnd.randrange(256))) for r in ratios]
        s = S.Shape()
        g = gradient_fill(s, 0x10 if k % 2 else 0x12, x, y, w, h, k % 3, (k // 3) % 2, recs)
        if k % 4 == 3:  # two gradient fills in one shape
            g2 = gradient_fill(s, 0x12, x + 20, y + 20, w - 40, h - 40, (k + 1) % 3, 1 - (k // 3) % 2, list(reversed(recs)))
            s.path(g, 0, (x, y), [('L', x + w, y), ('L', x + w, y + h), ('L', x, y + h), ('L', x, y)])
            s.path(g2, 0, (x + 20, y + 20), [('Q', x + w / 2, y, x + w - 20, y + 20), ('L', x + w - 20, y + h - 20), ('L', x + 20, y + h - 20), ('L', x + 20, y + 20)])
        else:
            s.path(g, 0, (x, y), [('Q', x + w / 2, y - 10, x + w, y), ('L', x + w, y + h), ('L', x, y + h), ('L', x, y)])
        t += s.encode(100 + k)
        places[0 if k < 18 else 1] += S.place(2 + k, 100 + k, S.matrix())
    t += places[0] + show_frame()
    t += places[1] + show_frame()  # second "scene": more first registrations
    t += S.place(2, move=True, mtx=S.matrix(1.5, 1.5, 0.2, -0.2, tx=-30 * 20, ty=-20 * 20)) + show_frame()
    return S.swf(8, 640, 480, 30, 3, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm97'
    out.mkdir(parents=True, exist_ok=True)
    for name, fn in (('bitmaps_m97.swf', build_bitmaps), ('gradients_m97.swf', build_gradients)):
        (out / name).write_bytes(fn())
        print(name, (out / name).stat().st_size)
