"""Mission 95 fixtures (original, CC0).

masks_m95.swf  SWF 8, 640x480, 24 frames at 30 fps: masks inside cached objects (the M60-M94 Wii black-rectangle defect:
               a mask stencil drawn into a GX render-to-texture target wrote alpha, so the mask's area became opaque
               over transparent, black-cleared pixels). Over a background that moves every frame (gameplay under a
               HUD), twelve parents are cached (cacheAsBitmap or filters); each holds masked content whose mask is
               larger than the content, so the cache has transparent pixels inside the mask area:
                 p0  cacheAsBitmap, opaque content, rectangle mask
                 p1  cacheAsBitmap, 40% alpha content (partial transparency inside the mask)
                 p2  glow, HUD-like: a text field (no background) and an icon, masked
                 p3  glow + blur
                 p4  cacheAsBitmap parent whose child has a scrollRect (Ruffle draws scrollRect as a mask)
                 p5  nested caches: cached parent with its own mask, holding a cached child with a mask
                 p6  nested masks (content masked inside a masked clip) under a drop shadow
                 p7  fully transparent cache: the content lies outside its mask
                 p8  alpha mask (mask and content both cacheAsBitmap; gradient-alpha mask) inside a glow parent
                 p9  odd-sized circle mask, blur, rotated every frame
                 p10 colour transform with alpha offset on a masked cached object
                 p11 cached object without any mask (control)
               Masks and parents move every frame, so every cache is rendered again.
"""
import importlib.util
import struct
import sys
from pathlib import Path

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
path, callm, setm, new_flash = F.path, F.callm, F.setm, F.new_flash


def show_frame():
    return S.tag(1, b'')


def mk(a, parent, name, depth):
    callm(a, path(*parent), 'createEmptyMovieClip', name, depth)


def rect(a, clip, x, y, w, h, colour, alpha):
    callm(a, clip, 'beginFill', colour, alpha)
    callm(a, clip, 'moveTo', x, y)
    callm(a, clip, 'lineTo', x + w, y)
    callm(a, clip, 'lineTo', x + w, y + h)
    callm(a, clip, 'lineTo', x, y + h)
    callm(a, clip, 'lineTo', x, y)
    callm(a, clip, 'endFill')


def blob(a, clip, w, h, colour, alpha):
    callm(a, clip, 'beginFill', colour, alpha)
    callm(a, clip, 'moveTo', -w, 0)
    callm(a, clip, 'curveTo', -w, -h, 0, -h)
    callm(a, clip, 'curveTo', w, -h, w, 0)
    callm(a, clip, 'curveTo', w, h, 0, h)
    callm(a, clip, 'curveTo', -w, h, -w, 0)
    callm(a, clip, 'endFill')


def circle(a, clip, r, colour, alpha):
    blob(a, clip, r, r, colour, alpha)


def filters(a, clip, var, names):
    a.push(var)
    for n in reversed(names):
        a.push(n).getvar()
    a.push(len(names)).raw(0x42).setvar()
    clip(a)
    a.push('filters', var).getvar().setmember()


def build_masks():
    a = Asm()
    new_flash(a, 'gl', 'filters', 'GlowFilter', 0xffffff, 1.0, 6, 6, 3.0, 1, False, False)
    new_flash(a, 'gk', 'filters', 'GlowFilter', 0x000000, 1.0, 4, 4, 4.0, 2, False, False)
    new_flash(a, 'bl', 'filters', 'BlurFilter', 3, 3, 1)
    new_flash(a, 'ds', 'filters', 'DropShadowFilter', 4, 45, 0x000000, 0.7, 5, 5, 1.0, 1, False, False, False)
    # moving background (gameplay under the HUD)
    mk(a, ['_root'], 'bg', 1)
    for k in range(8):
        rect(a, path('_root', 'bg'), k * 100 - 50, 0, 50, 480, [0x2a8f3c, 0x3f6fd8, 0xd8a03f, 0x8f2a8f][k % 4], 100)
    rect(a, path('_root', 'bg'), -50, 200, 900, 40, 0xffffff, 60)
    for k in range(12):
        x, y = 80 + (k % 4) * 160, 70 + (k // 4) * 150
        p = 'p%d' % k
        P = ['_root', p]
        mk(a, ['_root'], p, 10 + k)
        setm(a, path(*P), '_x', x)
        setm(a, path(*P), '_y', y)
        if k == 2:
            # HUD counter: icon + text field with a transparent background, masked by a box larger than both
            mk(a, P, 'c', 1)
            circle(a, path(*P, 'c'), 11, 0xffd700, 100)
            callm(a, path(*P, 'c'), 'createTextField', 't', 2, 14, -12, 60, 24)
            setm(a, path(*P, 'c', 't'), 'text', '=0')
            setm(a, path(*P, 'c', 't'), 'textColor', 0xffffff)
            mk(a, P, 'm', 2)
            rect(a, path(*P, 'm'), -20, -20, 100, 40, 0x000000, 100)
            callm(a, path(*P, 'c'), 'setMask', path(*P, 'm'))
            filters(a, path(*P), 'f2', ['gk'])
            continue
        if k == 4:
            mk(a, P, 'c', 1)
            blob(a, path(*P, 'c'), 45, 30, 0xe04040, 100)
            new_flash(a, 'r4', 'geom', 'Rectangle', -30, -25, 47, 41)
            setm(a, path(*P, 'c'), 'scrollRect', lambda b: b.push('r4').getvar())
            setm(a, path(*P), 'cacheAsBitmap', True)
            continue
        if k == 5:
            mk(a, P, 'q', 1)
            mk(a, P + ['q'], 'c', 1)
            blob(a, path(*P, 'q', 'c'), 25, 18, 0x40e0e0, 80)
            mk(a, P + ['q'], 'm', 2)
            rect(a, path(*P, 'q', 'm'), -40, -30, 80, 45, 0, 100)
            callm(a, path(*P, 'q', 'c'), 'setMask', path(*P, 'q', 'm'))
            setm(a, path(*P, 'q'), 'cacheAsBitmap', True)
            mk(a, P, 'm', 2)
            rect(a, path(*P, 'm'), -55, -40, 105, 75, 0, 100)
            callm(a, path(*P, 'q'), 'setMask', path(*P, 'm'))
            setm(a, path(*P), 'cacheAsBitmap', True)
            continue
        if k == 6:
            mk(a, P, 'o', 1)
            mk(a, P + ['o'], 'c', 1)
            blob(a, path(*P, 'o', 'c'), 30, 20, 0xa0ff60, 100)
            mk(a, P + ['o'], 'm', 2)
            circle(a, path(*P, 'o', 'm'), 33, 0, 100)
            callm(a, path(*P, 'o', 'c'), 'setMask', path(*P, 'o', 'm'))
            mk(a, P, 'm', 2)
            rect(a, path(*P, 'm'), -50, -12, 100, 50, 0, 100)
            callm(a, path(*P, 'o'), 'setMask', path(*P, 'm'))
            filters(a, path(*P), 'f6', ['ds'])
            continue
        if k == 8:
            mk(a, P, 'c', 1)
            blob(a, path(*P, 'c'), 40, 28, 0xff80c0, 100)
            mk(a, P, 'm', 2)
            # gradient-alpha mask: concentric discs of rising alpha
            for i, r in enumerate([50, 40, 30, 20]):
                circle(a, path(*P, 'm'), r, 0, 25 + i * 25)
            setm(a, path(*P, 'c'), 'cacheAsBitmap', True)
            setm(a, path(*P, 'm'), 'cacheAsBitmap', True)
            callm(a, path(*P, 'c'), 'setMask', path(*P, 'm'))
            filters(a, path(*P), 'f8', ['gl'])
            continue
        mk(a, P, 'c', 1)
        if k == 7:
            blob(a, path(*P, 'c'), 15, 10, 0x8080ff, 100)
            setm(a, path(*P, 'c'), '_x', 60)  # outside the mask: nothing visible, cache fully transparent
        else:
            blob(a, path(*P, 'c'), 37 if k == 9 else 30, 21 if k == 9 else 20, 0x3080f0 + k * 0x0b0b00, 40 if k == 1 else 100)
        if k != 11:
            mk(a, P, 'm', 2)
            if k == 9:
                circle(a, path(*P, 'm'), 27, 0, 100)
            else:
                rect(a, path(*P, 'm'), -45, -35, 91, 69, 0, 100)
            callm(a, path(*P, 'c'), 'setMask', path(*P, 'm'))
        if k in (0, 1, 7, 10, 11):
            setm(a, path(*P), 'cacheAsBitmap', True)
        elif k == 3:
            filters(a, path(*P), 'f3', ['gl', 'bl'])
        elif k == 9:
            filters(a, path(*P), 'f9', ['bl'])
        if k == 10:
            # colour transform with an alpha offset (setTransform-style via _alpha and a Color object)
            new_flash(a, 'ct', 'geom', 'ColorTransform', 1, 1, 1, 0.6, 0, 0, 0, 40)
            setm(a, path(*P, 'transform'), 'colorTransform', lambda b: b.push('ct').getvar())
    t = I.do_action(a) + show_frame()
    for fr in range(1, 24):
        b = Asm()
        setm(b, path('_root', 'bg'), '_x', -(fr * 9) % 100)
        for k in range(12):
            P = ['_root', 'p%d' % k]
            setm(b, path(*P), '_x', 80 + (k % 4) * 160 + (fr % 5) - 2)
            if k == 9:
                setm(b, path(*P), '_rotation', (fr * 17) % 360)
            if k not in (2, 4, 11):
                setm(b, path(*P, 'm'), '_x', (fr % 7) - 3)
        t += I.do_action(b) + show_frame()
    return S.swf(8, 640, 480, 30, 24, t)


def build_bitmaps():
    """bitmaps_m95.swf: lossless bitmaps registered row by row (M95) vs whole image (M94), all formats and edge sizes:
    a 917x910 256-colour palette image with alpha (the size of the M94 Super Smash Flash FATAL: 3,337,880 B RGBA),
    1x1 palette, 1024x1 RGB15, 1x1024 RGB32, 5x3 RGB15, 2x2 RGB32 v1 (no alpha), a fully transparent 23x11 ARGB,
    a one-colour palette with indices beyond it (missing colour), and a 13x7 image with a damaged zlib checksum
    (both paths reject it the same way: the shape is drawn without that fill). Three frames (placed, moved, scaled)."""
    import zlib as Z
    L = F.lossless
    imgs = [  # (tag, id, fmt, w, h, data, table)
        (36, 20, 3, 917, 910, F.palette_image(917, 910, 256, True, 21), 255),
        (20, 21, 3, 1, 1, F.palette_image(1, 1, 2, False, 3), 1),
        (20, 22, 4, 1024, 1, F.rgb15_image(1024, 1, 5), None),
        (36, 23, 5, 1, 1024, F.argb_image(1, 1024, 7, True), None),
        (20, 24, 4, 5, 3, F.rgb15_image(5, 3, 9), None),
        (20, 25, 5, 2, 2, F.argb_image(2, 2, 11, False), None),
        (36, 26, 5, 23, 11, bytes(23 * 11 * 4), None),
        (36, 27, 3, 9, 5, F.palette_image(9, 5, 1, True, 13, beyond=3), 0),
    ]
    t = b''
    for tg, cid, fmt, w, h, data, table in imgs:
        t += L(tg, cid, fmt, w, h, data, table)
    # damaged checksum
    body = struct.pack('<HBHH', 28, 4, 13, 7) + bytearray(Z.compress(F.rgb15_image(13, 7, 1), 9))
    body = body[:-1] + bytes([body[-1] ^ 0x5a])
    t += S.tag(20, bytes(body))
    rects = [(20, 917, 910, 10, 10, 0.25), (21, 1, 1, 260, 10, 20.0), (22, 1024, 1, 300, 10, 0.3), (23, 1, 1024, 300, 40, 0.2),
             (24, 5, 3, 360, 60, 8.0), (25, 2, 2, 420, 60, 15.0), (26, 23, 11, 480, 60, 3.0), (27, 9, 5, 260, 120, 9.0),
             (28, 13, 7, 360, 120, 6.0)]
    for k, (bid, w, h, x, y, sc) in enumerate(rects):
        t += F.bitmap_rect(200 + k, bid, x, y, w, h, sc)
    # a coloured backdrop so transparent texels show the colour behind them
    s = S.Shape()
    f = s.solid((40, 120, 200, 255))
    s.path(f, 0, (0, 0), [('L', 640, 0), ('L', 640, 480), ('L', 0, 480), ('L', 0, 0)])
    t += s.encode(199) + S.place(1, 199, S.matrix())
    t += b''.join(S.place(2 + k, 200 + k, S.matrix()) for k in range(len(rects))) + show_frame()
    t += S.place(2, move=True, mtx=S.matrix(1.2, 1.2, tx=20 * 20, ty=40 * 20)) + show_frame()
    t += S.place(2, move=True, mtx=S.matrix(0.7, 0.7, 0.1, -0.1, tx=60 * 20, ty=200 * 20)) + show_frame()
    return S.swf(8, 640, 480, 30, 3, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm95'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'masks_m95.swf').write_bytes(build_masks())
    print('masks_m95.swf', (out / 'masks_m95.swf').stat().st_size)
    (out / 'bitmaps_m95.swf').write_bytes(build_bitmaps())
    print('bitmaps_m95.swf', (out / 'bitmaps_m95.swf').stat().st_size)
