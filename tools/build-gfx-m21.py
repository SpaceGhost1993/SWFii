"""Original CC0 graphics fixtures for Mission 21. Static scenes drawn once with the AVM1 drawing API, at an
800x600 stage so they pass through the same 0.6 x 0.8 downscale as an 800x600 game on 16:9 Wii output."""
from pathlib import Path
import struct, sys
H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
source = (H / 'tools/build-avm1-workloads.py').read_text()
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
exec(source[:source.index('setup=SV(')], ns)
s, A, P, V, M, SV, SMEM, CALL, TR = [ns[n] for n in ['s', 'A', 'P', 'V', 'M', 'SV', 'SMEM', 'CALL', 'TR']]
POP = A(0x17)
n_depth = [100]


def clip(name, parent='_root'):
    n_depth[0] += 1
    return SV(name, CALL(V(parent), 'createEmptyMovieClip', P(name), P(n_depth[0])))


def call(o, f, *a):
    return CALL(V(o), f, *[P(x if isinstance(x, (int, type(None))) else str(x)) for x in a]) + POP


def style(o, w, rgb=0, alpha=100, *rest):
    return call(o, 'lineStyle', w, rgb, alpha, *rest)


def poly(o, pts):
    c = call(o, 'moveTo', *pts[0])
    for p in pts[1:]:
        c += call(o, 'lineTo', *p)
    return c


def curve_circle(o, cx, cy, rx, ry):
    k = 0.70710678
    t = 0.41421356
    c = call(o, 'moveTo', cx + rx, cy)
    pts = [(1, t, k, k), (t, 1, 0, 1), (-t, 1, -k, k), (-1, t, -1, 0), (-1, -t, -k, -k), (-t, -1, 0, -1), (t, -1, k, -k), (1, -t, 1, 0)]
    for a, b, x, y in pts:
        c += call(o, 'curveTo', round(cx + a * rx, 3), round(cy + b * ry, 3), round(cx + x * rx, 3), round(cy + y * ry, 3))
    return c


def setprop(o, n, v):
    return SMEM(V(o), n, P(str(v)))


def lines():
    c = clip('a')
    # Hairlines and thin strokes in every direction, thin near-vertical strokes matter most at 0.6.
    for i, w in enumerate([0, 1, 2, 3, 5]):
        c += style('a', w)
        x = 30 + i * 150
        for d in range(0, 13):
            c += call('a', 'moveTo', x, 40) + call('a', 'lineTo', round(x + d * 11.3, 2), 40 + (12 - d) * 11.3)
    # Fractional placement: the same vertical line every 0.1 pixel.
    c += style('a', 1)
    for i in range(10):
        x = 40 + i * 12.1
        c += call('a', 'moveTo', x, 230) + call('a', 'lineTo', x, 290)
    # Joins and caps (caps/joins need Flash 8 lineStyle arguments).
    for i, (cap, join) in enumerate([('none', 'miter'), ('round', 'round'), ('square', 'bevel')]):
        c += style('a', 12, 0x336699, 100, 'true', 'normal', cap, join, 3)
        x = 240 + i * 180
        c += poly('a', [(x, 290), (x + 40, 230), (x + 80, 290), (x + 130, 240)])
    # Curves, circles, ellipses.
    c += style('a', 1, 0x000000)
    for i in range(5):
        c += curve_circle('a', 80 + i * 150, 390, 10 + i * 12, 60 - i * 8)
    c += style('a', 3, 0x990000)
    c += call('a', 'moveTo', 30, 560) + call('a', 'curveTo', 200, 400, 400, 560) + call('a', 'curveTo', 600, 400, 770, 560)
    return c


def fills():
    c = clip('a')
    # Filled shapes with and without outlines, adjacent fills, thin slivers.
    c += call('a', 'beginFill', 0xCC2222) + style('a', 2, 0) + curve_circle('a', 110, 110, 80, 80) + call('a', 'endFill')
    c += style('a', None) + call('a', 'beginFill', 0x22AA44) + poly('a', [(220, 40), (380, 60), (340, 190), (240, 170), (220, 40)]) + call('a', 'endFill')
    c += call('a', 'beginFill', 0x2244CC) + poly('a', [(400, 40), (560, 40), (480, 190), (400, 40)]) + call('a', 'endFill')
    c += call('a', 'beginFill', 0xEEAA11) + poly('a', [(560, 40), (760, 40), (640, 190), (480, 190), (560, 40)]) + call('a', 'endFill')
    # Slivers narrower than a pixel after the downscale.
    for i in range(10):
        x = 30 + i * 30
        c += call('a', 'beginFill', 0x000000) + poly('a', [(x, 220), (x + 1, 220), (x + 16, 330), (x + 15, 330), (x, 220)]) + call('a', 'endFill')
    # Alpha over a mixed background.
    c += call('a', 'beginFill', 0x223366) + poly('a', [(400, 220), (770, 220), (770, 340), (400, 340), (400, 220)]) + call('a', 'endFill')
    c += call('a', 'beginFill', 0xFFFFFF, 50) + curve_circle('a', 500, 280, 70, 50) + call('a', 'endFill')
    c += style('a', 2, 0xFF0000, 40) + call('a', 'beginFill', 0x00FF00, 35) + curve_circle('a', 660, 280, 70, 50) + call('a', 'endFill')
    # Nested transforms, rotated and scaled sprites.
    c += clip('p') + setprop('p', '_x', 200) + setprop('p', '_y', 470) + setprop('p', '_rotation', 17)
    c += clip('q', 'p') + setprop('q', '_xscale', 60) + setprop('q', '_yscale', 140) + setprop('q', '_rotation', -41.5)
    c += style('q', 1, 0) + call('q', 'beginFill', 0x8833AA) + poly('q', [(-80, -50), (80, -50), (80, 50), (-80, 50), (-80, -50)]) + call('q', 'endFill')
    for i in range(6):
        c += clip(f'r{i}') + setprop(f'r{i}', '_x', 420 + i * 62) + setprop(f'r{i}', '_y', 470) + setprop(f'r{i}', '_rotation', i * 13.7)
        c += setprop(f'r{i}', '_xscale', 40 + i * 25)
        c += style(f'r{i}', 1, 0) + call(f'r{i}', 'beginFill', 0x55AACC) + poly(f'r{i}', [(-25, -60), (25, -60), (25, 60), (-25, 60), (-25, -60)]) + call(f'r{i}', 'endFill')
    return c


def rect_mask(name, x0, y0, x1, y1, parent='_root'):
    return clip(name, parent) + call(name, 'beginFill', 0) + poly(name, [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]) + call(name, 'endFill')


def circle_mask(name, cx, cy, r, parent='_root'):
    return clip(name, parent) + call(name, 'beginFill', 0) + curve_circle(name, cx, cy, r, r) + call(name, 'endFill')


def stripes(name, x0, y0, x1, y1, parent='_root'):
    c = clip(name, parent)
    for i, x in enumerate(range(x0, x1, 20)):
        c += call(name, 'beginFill', 0xDD4411 if i % 2 else 0x1144DD) + poly(name, [(x, y0), (x + 20, y0), (x + 20, y1), (x, y1), (x, y0)]) + call(name, 'endFill')
    return c


def masks():
    c = b''
    # Single masks, for reference.
    c += stripes('s1', 20, 20, 240, 180) + rect_mask('m1', 60, 40, 200, 160) + CALL(V('s1'), 'setMask', V('m1')) + POP
    c += stripes('s2', 280, 20, 500, 180) + circle_mask('m2', 390, 100, 70) + CALL(V('s2'), 'setMask', V('m2')) + POP
    # Nested: a masked clip inside a masked clip. Inner mask reaches outside the outer mask, so a renderer
    # that clips to the innermost mask alone shows content outside the outer one.
    c += clip('o1') + stripes('i1', 20, 220, 240, 380, 'o1') + rect_mask('n1', 20, 220, 240, 380, 'o1') + CALL(V('i1'), 'setMask', V('n1')) + POP
    c += rect_mask('m3', 80, 260, 180, 340) + CALL(V('o1'), 'setMask', V('m3')) + POP
    c += clip('o2') + stripes('i2', 280, 220, 500, 380, 'o2') + circle_mask('n2', 390, 300, 75, 'o2') + CALL(V('i2'), 'setMask', V('n2')) + POP
    c += rect_mask('m4', 300, 270, 480, 330) + CALL(V('o2'), 'setMask', V('m4')) + POP
    c += clip('o3') + stripes('i3', 540, 220, 760, 380, 'o3') + rect_mask('n3', 600, 240, 720, 360, 'o3') + CALL(V('i3'), 'setMask', V('n3')) + POP
    c += circle_mask('m5', 650, 300, 60) + CALL(V('o3'), 'setMask', V('m5')) + POP
    # Three levels, and content drawn after the nested group that must still be clipped by the outer mask.
    c += clip('t1') + clip('t2', 't1') + stripes('t3', 20, 420, 300, 580, 't2')
    c += rect_mask('k3', 20, 430, 300, 570, 't2') + CALL(V('t3'), 'setMask', V('k3')) + POP
    c += rect_mask('k2', 40, 440, 280, 500, 't1') + CALL(V('t2'), 'setMask', V('k2')) + POP
    c += clip('after', 't1') + call('after', 'beginFill', 0x00AA00) + poly('after', [(20, 505), (300, 505), (300, 580), (20, 580), (20, 505)]) + call('after', 'endFill')
    c += rect_mask('k1', 60, 450, 260, 560) + CALL(V('t1'), 'setMask', V('k1')) + POP
    # Sibling drawn after a nested group, unmasked: leftover mask levels must not affect it.
    c += clip('z') + call('z', 'beginFill', 0x777777, 60) + poly('z', [(340, 420), (770, 420), (770, 580), (340, 580), (340, 420)]) + call('z', 'endFill')
    return c


def write(name, code):
    tags = s.tag(9, b'\xe8\xe8\xe8') + s.tag(12, code + b'\0') + s.tag(1, b'')
    out = H / 'games' / f'{name}.swf'
    out.write_bytes(s.swf(8, 800, 600, 30, 1, tags))
    print(out.name, out.stat().st_size)


write('gfx_lines_m21', lines())
write('gfx_fills_m21', fills())
write('gfx_masks_m21', masks())
