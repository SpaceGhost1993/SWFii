"""Mission 94 fixtures (original, CC0): texture residency (eviction and exact rebuild of gradient and SWF bitmap-fill
textures).

Writes into <outdir>:
  residency_m94.swf  SWF 8, 40 frames at 30 fps, four scenes of 10 frames (the root timeline loops, so every scene is
                     revisited):
                       A (0-9)   a 400x300 DefineBitsJPEG2 photo through two shapes (shared bitmap, one scaled and
                                 rotated with repeat + smoothing), a linear pad gradient, a radial reflect gradient,
                                 a focal repeat gradient in linear-RGB interpolation (many repeats: wide texture domain);
                       B (10-19) a DefineBitsJPEG3 with an alpha plane, a DefineBitsLossless2 ARGB image, a palette
                                 DefineBitsLossless with repeat, a linear gradient with translucent stops, and a radial
                                 gradient shape used as a mask over the JPEG2 shape and the focal gradient;
                       C (20-29) scene A again at other scales and rotations (moved every frame);
                       D (30-39) scene B again plus A, smaller.
                     A BitmapData made with BitmapData.loadBitmap from the same DefineBitsLossless2 character as the
                     scene B fill (exported as "imgB") is attached in a clip and modified every frame (setPixel, fillRect):
                     its pixels are its own and must never be replaced by the character's.
With WIIFLASH_M94_FORCE=2 every texture idle for two frames is evicted each frame, so every scene change rebuilds.
"""
import importlib.util
import io
import math
import struct
import sys
import zlib
from pathlib import Path

from PIL import Image

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm

_spec2 = importlib.util.spec_from_file_location('m92f', here / 'gen_m92_fixtures.py')
F = importlib.util.module_from_spec(_spec2)
_spec2.loader.exec_module(F)


def show_frame():
    return S.tag(1, b'')


def remove(depth):
    return S.tag(28, struct.pack('<H', depth))


# ---------------------------------------------------------------------------------------------------- images
def photo(w, h, seed):
    """Deterministic photo-like picture (smooth colour fields + texture), RGB."""
    im = Image.new('RGB', (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            u, v = x / w, y / h
            r = int(128 + 100 * math.sin(6.0 * u + seed) * math.cos(4.0 * v))
            g = int(128 + 90 * math.sin(9.0 * v + 2 * u + seed * 0.7))
            b = int(128 + 110 * math.cos(5.0 * (u + v) + seed * 1.3))
            n = ((x * 7919 + y * 104729 + seed * 31) % 61) - 30
            px[x, y] = (max(0, min(255, r + n)), max(0, min(255, g + n // 2)), max(0, min(255, b - n)))
    return im


def jpeg_bytes(im, q=85):
    o = io.BytesIO()
    im.save(o, 'JPEG', quality=q, subsampling=2)
    return o.getvalue()


def define_jpeg2(cid, im):
    return S.tag(21, struct.pack('<H', cid) + jpeg_bytes(im))


def define_jpeg3(cid, im, alpha):
    j = jpeg_bytes(im)
    return S.tag(35, struct.pack('<HI', cid, len(j)) + j + zlib.compress(bytes(alpha), 9))


# ------------------------------------------------------------------------------------------------- gradients
def grad_fill(shape, kind, mtx, stops, spread=0, interp=0, focal=None):
    """kind 0x10 linear, 0x12 radial, 0x13 focal; stops [(ratio, (r,g,b,a))]; DefineShape3 records (RGBA)."""
    body = bytes([kind]) + mtx + bytes([(spread << 6) | (interp << 4) | len(stops)])
    for ratio, c in stops:
        body += bytes([ratio]) + S.rgba(c)
    if kind == 0x13:
        body += struct.pack('<h', int((focal or 0.0) * 256))
    shape.fills.append(body)
    return len(shape.fills)


def gmatrix(x, y, w, h, rot=0.0):
    """Gradient square (-16384..16384 twips) mapped onto a w x h pixel box centred at (x, y)."""
    sx, sy = w * 20 / 32768.0, h * 20 / 32768.0
    c, s = math.cos(rot), math.sin(rot)
    return S.matrix(sx * c, sy * c, sx * s, -sy * s, tx=int(x * 20), ty=int(y * 20))


def rect_path(shape, fill, x, y, w, h):
    shape.path(fill, 0, (x, y), [('L', x + w, y), ('L', x + w, y + h), ('L', x, y + h), ('L', x, y)])


def blob_path(shape, fill, cx, cy, r):
    pts = [(cx + r * math.cos(k * math.pi / 4), cy + r * math.sin(k * math.pi / 4)) for k in range(8)]
    edges = []
    for k in range(8):
        a = (k + 0.5) * math.pi / 4
        edges.append(('Q', cx + r * 1.08 * math.cos(a), cy + r * 1.08 * math.sin(a), *pts[(k + 1) % 8]))
    shape.path(fill, 0, pts[0], edges)


def shapes():
    t = b''
    # bitmap fills
    s = S.Shape(); f = s.bitmap(10, S.matrix(20, 20, tx=10 * 20, ty=10 * 20), smooth=False, repeat=False)
    rect_path(s, f, 10, 10, 400, 300); t += s.encode(100)
    s = S.Shape(); f = s.bitmap(10, S.matrix(12, 12, 4, -4, tx=420 * 20, ty=20 * 20), smooth=True, repeat=True)
    rect_path(s, f, 420, 20, 200, 260); t += s.encode(101)
    s = S.Shape(); f = s.bitmap(11, S.matrix(20, 20, tx=20 * 20, ty=20 * 20), smooth=True, repeat=False)
    blob_path(s, f, 148, 116, 110); t += s.encode(102)
    s = S.Shape(); f = s.bitmap(12, S.matrix(20, 20, tx=300 * 20, ty=30 * 20), smooth=False, repeat=False)
    rect_path(s, f, 300, 30, 300, 200); t += s.encode(103)
    s = S.Shape(); f = s.bitmap(13, S.matrix(40, 40, tx=20 * 20, ty=260 * 20), smooth=False, repeat=True)
    rect_path(s, f, 20, 260, 600, 200); t += s.encode(104)
    # gradients
    s = S.Shape(); f = grad_fill(s, 0x10, gmatrix(120, 400, 220, 60, 0.3), [(0, (255, 0, 0, 255)), (128, (255, 255, 0, 255)), (255, (0, 0, 255, 255))])
    rect_path(s, f, 10, 340, 240, 120); t += s.encode(110)
    s = S.Shape(); f = grad_fill(s, 0x12, gmatrix(380, 400, 80, 80), [(0, (255, 255, 255, 255)), (200, (0, 160, 80, 255)), (255, (20, 20, 60, 255))], spread=1)
    rect_path(s, f, 260, 330, 240, 140); t += s.encode(111)
    s = S.Shape(); f = grad_fill(s, 0x13, gmatrix(570, 400, 24, 24), [(0, (255, 120, 0, 255)), (90, (40, 0, 120, 255)), (255, (255, 255, 200, 255))], spread=2, interp=1, focal=0.6)
    rect_path(s, f, 510, 330, 125, 140); t += s.encode(112)
    s = S.Shape(); f = grad_fill(s, 0x10, gmatrix(320, 120, 300, 300, 1.2), [(0, (0, 255, 255, 40)), (128, (255, 0, 255, 200)), (255, (255, 255, 255, 0))])
    blob_path(s, f, 320, 120, 115); t += s.encode(113)
    s = S.Shape(); f = grad_fill(s, 0x12, gmatrix(320, 240, 360, 360), [(0, (255, 255, 255, 255)), (255, (0, 0, 0, 0))])
    blob_path(s, f, 320, 240, 170); t += s.encode(114)
    return t


def bitmaps():
    t = define_jpeg2(10, photo(400, 300, 1))
    alpha = bytearray(256 * 192)
    for y in range(192):
        for x in range(256):
            d = math.hypot(x - 128, y - 96)
            alpha[y * 256 + x] = max(0, min(255, int(300 - d * 2.6)))
    t += define_jpeg3(11, photo(256, 192, 5), alpha)
    t += F.lossless(36, 12, 5, 300, 200, F.argb_image(300, 200, 9, True))
    t += F.lossless(20, 13, 3, 129, 77, F.palette_image(129, 77, 40, False, 3), 39)
    # ExportAssets: the lossless ARGB image as "imgB"
    t += S.tag(56, struct.pack('<HH', 1, 12) + b'imgB\x00')
    return t


def bd_setup():
    a = Asm()
    a.push('bd', 'imgB', 1)
    F.path('flash', 'display', 'BitmapData')(a)
    a.push('loadBitmap').callmethod().setvar()
    a.push(500, 'bm', 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
    F.callm(a, F.path('bm'), 'attachBitmap', F.path('bd'), 1)
    F.setm(a, F.path('bm'), '_x', 330)
    F.setm(a, F.path('bm'), '_y', 250)
    F.setm(a, F.path('bm'), '_xscale', 60)
    F.setm(a, F.path('bm'), '_yscale', 60)
    a.push('n', 0).setvar()
    return a


def bd_modify():
    """n++; bd.setPixel(n*3 % 300, n % 200, 0xff0000); bd.fillRect(new Rectangle(n*7 % 280, 20, 12, 12), 0x7f00ff00)"""
    a = Asm()
    a.push('n', 'n').getvar().push(1).raw(0x47).setvar()  # Add2
    a.push(0xff0000)
    a.push('n').getvar().push(200).raw(0x3f)  # Modulo
    a.push('n').getvar().push(3).raw(0x0c).push(300).raw(0x3f)  # Multiply, Modulo
    a.push(3)
    F.path('bd')(a)
    a.push('setPixel').callmethod().raw(0x17)
    a.push('r', 12, 12, 20)
    a.push('n').getvar().push(7).raw(0x0c).push(280).raw(0x3f)
    a.push(4)
    F.path('flash', 'geom')(a)
    a.push('Rectangle').raw(0x53).setvar()
    F.callm(a, F.path('bd'), 'fillRect', F.path('r'), 0x7f00ff00)
    return a


def build_residency():
    t = S.tag(9, bytes([0x30, 0x30, 0x40])) + bitmaps() + shapes()
    A = [(1, 100, S.matrix()), (2, 101, S.matrix()), (3, 110, S.matrix()), (4, 111, S.matrix()), (5, 112, S.matrix())]
    B = [(6, 102, S.matrix()), (7, 103, S.matrix()), (8, 104, S.matrix()), (9, 113, S.matrix())]
    for fr in range(40):
        tags = b''
        if fr == 0:
            tags += I.do_action(bd_setup())
        if fr in (0, 20):
            if fr == 20:
                tags += b''.join(remove(d) for d in (6, 7, 8, 9, 10, 11, 12))
            tags += b''.join(S.place(d, c, m) for d, c, m in A)
        if fr == 10:
            tags += b''.join(remove(d) for d, _, _ in A)
            tags += b''.join(S.place(d, c, m) for d, c, m in B)
            tags += S.place(10, 114, S.matrix(), clip_depth=12) + S.place(11, 100, S.matrix()) + S.place(12, 112, S.matrix(1.0, 1.0, tx=-300 * 20, ty=-200 * 20))
        if 20 < fr < 30:
            k = fr - 20
            tags += S.place(1, move=True, mtx=S.matrix(0.8 + k * 0.02, 0.8 + k * 0.02, k * 0.03, -k * 0.03, tx=k * 4 * 20, ty=k * 2 * 20))
            tags += S.place(3, move=True, mtx=S.matrix(1.0 + k * 0.05, 1.0, tx=-k * 3 * 20, ty=0))
            tags += S.place(4, move=True, mtx=S.matrix(0.7, 0.7, 0.1 * k, 0, tx=120 * 20, ty=100 * 20))
            tags += S.place(5, move=True, mtx=S.matrix(1.0 + k * 0.1, 1.0 + k * 0.1, tx=-k * 50 * 20, ty=-k * 30 * 20))
        if fr == 30:
            tags += b''.join(S.place(d, c, S.matrix(0.5, 0.5, tx=320 * 20, ty=240 * 20)) for d, c, _ in B)
        tags += I.do_action(bd_modify())
        t += tags + show_frame()
    return S.swf(8, 640, 480, 30, 40, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm94'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'residency_m94.swf').write_bytes(build_residency())
    for f in sorted(out.glob('*_m94.swf')):
        print(f.name, f.stat().st_size)
