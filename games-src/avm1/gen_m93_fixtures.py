"""Mission 93 fixtures (original, CC0): filter lists on cacheAsBitmap/filter caches, and a burst of one short sound.

Writes into <outdir>:
  filters_m93.swf  SWF 8, 20 frames. Drawing-API clips (odd sizes, so partial 4x4 texture blocks) with the filter lists the
                   Mission 93 tile-order path takes: two inner glows with bevels in between (the Super Mario 63 menu
                   pattern), bevels only, two bevels, outer glow + bevel + outer glow, inner knockout glow, inner drop
                   shadow, drop shadow with hideObject, and lists it hands back to the M92 path (glow + colour matrix,
                   glow + blur, a blur beyond the radius limit). Rotated and scaled every frame, so the caches are
                   re-rendered each frame; one clip is moved only (no re-render).
  burst_m93.swf    SWF 8, 50 frames at 30 fps. One constructed MP3 tone (0.9 s) started by a StartSound tag on every
                   frame 1-35 (voices overlap, up to the 32-sound limit), plus a second, longer tone started on frames 5,
                   6 and 7 with two loops (in/out points). Exercises the Mission 93 early decode of overlapping repeats
                   and the 32-sound limit counters.
"""
import importlib.util
import struct
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402
import audiogen as A  # noqa: E402

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm

_spec2 = importlib.util.spec_from_file_location('m92f', here / 'gen_m92_fixtures.py')
F = importlib.util.module_from_spec(_spec2)
_spec2.loader.exec_module(F)


def show_frame():
    return S.tag(1, b'')


def array_of(a, var, names):
    """var = [names...] (variables holding filter objects), as the M92 builder does."""
    a.push(var)
    for n in reversed(names):
        a.push(n).getvar()
    a.push(len(names)).raw(0x42).setvar()


def build_filters():
    a = Asm()
    # filter objects: (variable, class, constructor arguments)
    objs = [
        ('ig1', 'GlowFilter', (0x00ff00, 1.0, 8.1, 8.1, 10.0, 1, True, False)),        # inner, composite (SM63)
        ('ig2', 'GlowFilter', (0xffffff, 1.0, 5.3, 5.3, 5.0, 1, True, False)),
        ('bv1', 'BevelFilter', (4, 45, 0xffffff, 1.0, 0x000000, 1.0, 4, 4, 1.0, 1, 'inner', False)),
        ('bv2', 'BevelFilter', (2, 225, 0xffff00, 0.5, 0x0000ff, 0.5, 2, 2, 2.0, 2, 'inner', False)),
        ('og1', 'GlowFilter', (0xff3300, 1.0, 12, 12, 2.0, 2, False, False)),
        ('og2', 'GlowFilter', (0x3366ff, 0.6, 4, 9, 1.5, 3, False, False)),
        ('ik', 'GlowFilter', (0xff00ff, 1.0, 6, 6, 2.0, 1, True, True)),                 # inner knockout
        ('ds1', 'DropShadowFilter', (5, 60, 0x000000, 0.8, 7, 7, 1.0, 2, True, False, False)),   # inner shadow
        ('ds2', 'DropShadowFilter', (9, 300, 0x003300, 1.0, 5, 11, 2.0, 1, False, False, True)), # hideObject
        ('bl', 'BlurFilter', (3, 3, 1)),
        ('bl9', 'BlurFilter', (400, 2, 1)),                                               # radius beyond the M61 limit
    ]
    for var, cls, fargs in objs:
        F.new_flash(a, var, 'filters', cls, *fargs)
    F.new_flash(a, 'cm', 'filters', 'ColorMatrixFilter')
    # (clip name, filter variables)
    specs = [
        ('c1', ['ig1', 'bv1', 'ig2', 'bv1']),
        ('c2', ['bv1']),
        ('c3', ['bv1', 'bv2']),
        ('c4', ['og1', 'bv2', 'og2']),
        ('c5', ['ik']),
        ('c6', ['ds1', 'bv1']),
        ('c7', ['ds2']),
        ('c8', ['og1', 'cm']),
        ('c9', ['og2', 'bl']),
        ('c10', ['ig1', 'bl9']),
        ('c11', ['ig1', 'bv1', 'ig2', 'bv1']),  # moved only
    ]
    for k, (name, fl) in enumerate(specs):
        x, y = 70 + (k % 4) * 160, 80 + (k // 4) * 150
        a.push(10 + k, name, 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
        clip = F.path(name)
        w, h = 37 + k * 3, 23 + k * 2  # odd sizes
        F.callm(a, clip, 'beginFill', 0x30a0f0 + k * 0x0b0b0b, 100 - k * 4)
        F.callm(a, clip, 'lineStyle', 1 + k % 3, 0x202020, 100)
        F.callm(a, clip, 'moveTo', -w, -h)
        F.callm(a, clip, 'curveTo', 0, -h - 25, w, -h)
        F.callm(a, clip, 'lineTo', w, h)
        F.callm(a, clip, 'curveTo', 0, h + 15, -w, h)
        F.callm(a, clip, 'endFill')
        # a hole and a translucent inner disc, so alpha has soft edges and interior zeros
        F.callm(a, clip, 'beginFill', 0xffffff, 40)
        F.callm(a, clip, 'moveTo', -8, -6)
        F.callm(a, clip, 'curveTo', 0, -16, 8, -6)
        F.callm(a, clip, 'curveTo', 12, 6, 0, 8)
        F.callm(a, clip, 'curveTo', -12, 6, -8, -6)
        F.callm(a, clip, 'endFill')
        F.setm(a, clip, '_x', x)
        F.setm(a, clip, '_y', y)
        array_of(a, 'fl' + name, fl)
        clip(a)
        a.push('filters', 'fl' + name).getvar().setmember()
    t = I.do_action(a) + show_frame()
    for fr in range(1, 20):
        b = Asm()
        for k, (name, _) in enumerate(specs):
            if name == 'c11':
                F.setm(b, F.path(name), '_x', 70 + 3 * 160 + fr * 2)
                continue
            F.setm(b, F.path(name), '_rotation', (fr * (5 + k * 3)) % 360)
            F.setm(b, F.path(name), '_xscale', 70 + (fr * 11 + k * 13) % 70)
            F.setm(b, F.path(name), '_yscale', 130 - (fr * 7 + k * 5) % 60)
        t += I.do_action(b) + show_frame()
    return S.swf(8, 640, 480, 30, 20, t)


def build_burst():
    t = S.tag(9, bytes([0x10, 0x18, 0x28]))
    mp3, n = A.mp3_tone(0.9, line=14, gain=205, fade=0.15)
    t += A.define_mp3_sound(1, mp3, n)
    mp3b, nb = A.mp3_tone(1.6, line=9, gain=200, fade=0.2)
    t += A.define_mp3_sound(2, mp3b, nb)
    t += I.rect_shape(20, 120, 40, (255, 200, 40))
    for f in range(50):
        if f == 0:
            t += S.place(1, char=20, mtx=S.matrix(tx=40 * 20, ty=200 * 20))
        else:
            t += S.place(1, mtx=S.matrix(tx=(40 + f * 10) * 20, ty=200 * 20), move=True)
        if 1 <= f <= 35:
            t += A.start_sound(1)
        if f in (5, 6, 7):
            t += A.tag(15, struct.pack('<H', 2) + bytes([0x04 | 0x01 | 0x02]) + struct.pack('<IIH', 1000, 40000, 2))
        t += show_frame()
    return S.swf(8, 640, 480, 30, 50, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm93'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'filters_m93.swf').write_bytes(build_filters())
    (out / 'burst_m93.swf').write_bytes(build_burst())
    for f in sorted(out.glob('*_m93.swf')):
        print(f.name, f.stat().st_size)
