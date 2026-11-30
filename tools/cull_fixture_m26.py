"""Mission 26: builds games/gx_cull_m26.swf, 640x480, so one stage unit is one screen line in the 480-line EFB.
Hard cases for vertical culling near the two passes' limits (lines 238 and 242) and the culling margin (230 and 250):
bars at every line and at fractions, hairlines, rotated tips, objects partly or fully off screen, huge scales, blends, masks in the other
half from their content, nested masks, text, borders, a gradient, a bitmap, and timeline objects and a timeline mask moving through the join."""
import struct
from pathlib import Path

H = Path(__file__).resolve().parents[1]
src = (H / 'tools/aa_model_m25.py').read_text()
ns = {'__file__': str(H / 'tools/aa_model_m25.py')}
exec(src[:src.index('# Stage units, 800x600')], ns)
s, A, P0, V, SV, SMEM, CALL, POP = [ns[n] for n in ['s', 'A', 'P', 'V', 'SV', 'SMEM', 'CALL', 'POP']]
rect, matrix, rect_records, place, gradient, bitmap, circle = [ns[n] for n in ['rect', 'matrix', 'rect_records', 'place', 'gradient', 'bitmap', 'circle']]


def P(x):
    return P0(str(x)) if isinstance(x, float) else P0(x)


def call(o, f, *a):
    return CALL(V(o), f, *[P(x) for x in a]) + POP


def poly(o, pts):
    return call(o, 'moveTo', *pts[0]) + b''.join(call(o, 'lineTo', *q) for q in pts[1:])


class B:
    def __init__(self):
        self.c = b''
        self.n = 0
        self.depth = 100

    def clip(self, parent='_root'):
        self.n += 1
        self.depth += 1
        name = f'c{self.n}'
        self.c += SV(name, CALL(V(parent), 'createEmptyMovieClip', P0(name), P0(self.depth)))
        return name

    def box(self, x0, y0, x1, y1, colour, alpha=100, parent='_root'):
        o = self.clip(parent)
        self.c += call(o, 'beginFill', colour, alpha) + poly(o, [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]) + call(o, 'endFill')
        return o

    def prop(self, o, name, value):
        self.c += SMEM(V(o), name, P(value))


def build():
    b = B()
    # Rotated squares: only a tip reaches the limit.
    half_diagonal = 14.142
    for i, tip in enumerate((228, 230, 232, 236, 238, 239, 240)):
        o = b.box(-10, -10, 10, 10, 0xE05000)
        b.prop(o, '_x', 450 + i * 26)
        b.prop(o, '_y', float(round(tip - half_diagonal, 3)))
        b.prop(o, '_rotation', 45)
    for i, tip in enumerate((240, 241, 242, 243, 246, 250, 252)):
        o = b.box(-10, -10, 10, 10, 0x0090A0)
        b.prop(o, '_x', 450 + i * 26)
        b.prop(o, '_y', float(round(tip + half_diagonal, 3)))
        b.prop(o, '_rotation', 45)
    # Partly and fully off screen, and transforms much larger than the screen.
    b.box(10, -40, 60, 12, 0x707070)
    b.box(70, 470, 120, 530, 0x707070)
    b.box(130, -100, 180, -60, 0xFF00FF)
    b.box(190, 560, 240, 600, 0xFF00FF)
    o = b.box(-1, -1, 1, 1, 0x60A060, 40)
    b.prop(o, '_x', 300)
    b.prop(o, '_y', 240)
    b.prop(o, '_xscale', 1500)
    b.prop(o, '_yscale', 2000000)  # beyond the limit where culling trusts the transform: covers the screen in x 285..315
    o = b.box(-1, -1, 1, 1, 0xA06060, 40)
    b.prop(o, '_x', 330)
    b.prop(o, '_y', 3000000)
    b.prop(o, '_xscale', 1500)
    b.prop(o, '_yscale', 2000000)
    # Blends and alpha, across the join, and just inside each side of it.
    for i, mode in enumerate(('normal', 'add', 'multiply', 'screen', 'subtract', 'layer')):
        x = 10 + i * 60
        b.box(x, 130, x + 40, 350, 0x406080)
        for y0, y1, col in ((200, 280, 0xC06020), (222, 229, 0x20C040), (251, 258, 0x20C040), (233, 240, 0x2020C0)):
            o = b.box(x + 5, y0, x + 35, y1, col, 60)
            b.prop(o, 'blendMode', mode)
    for cy in (222, 232, 240, 248, 258):
        o = b.clip()
        b.c += call(o, 'beginFill', 0xFF0000, 50) + circle(o, 390 + (cy - 222), cy, 12) + call(o, 'endFill')
    # setMask cases: (content box, mask box)
    cases = [((10, 300, 90, 400, 0x8000A0), (20, 310, 80, 330)), ((100, 180, 180, 300, 0x00A080), (110, 190, 170, 225)),  # mask and content in one half, content crossing
             ((190, 180, 270, 300, 0x00A080), (200, 255, 260, 290)), ((280, 180, 360, 300, 0x8000A0), (290, 225, 350, 255)),  # mask in the other half, across the join
             ((370, 140, 450, 200, 0xC00000), (380, 280, 440, 340)), ((460, 280, 540, 340, 0xC00000), (470, 140, 530, 200)),  # no overlap at all
             ((550, 225, 630, 235, 0x0000C0), (560, 228, 620, 252)), ((550, 245, 630, 255, 0x0000C0), (560, 228, 620, 252))]
    for (x0, y0, x1, y1, col), (mx0, my0, mx1, my1) in cases:
        c = b.box(x0, y0, x1, y1, col)
        m = b.box(mx0, my0, mx1, my1, 0)
        b.c += CALL(V(c), 'setMask', V(m)) + POP
    # Nested: a masked clip holding a masked clip, one mask in each half.
    outer = b.clip()
    inner = b.box(40, 30, 200, 120, 0x00C0C0, parent=outer)
    inner_mask = b.box(50, 40, 190, 70, 0, parent=outer)
    b.c += CALL(V(inner), 'setMask', V(inner_mask)) + POP
    outer_mask = b.box(30, 35, 120, 110, 0)
    b.c += CALL(V(outer), 'setMask', V(outer_mask)) + POP
    outer = b.clip()
    inner = b.box(240, 160, 340, 320, 0xC0C000, parent=outer)
    inner_mask = b.box(245, 225, 335, 260, 0, parent=outer)
    b.c += CALL(V(inner), 'setMask', V(inner_mask)) + POP
    outer_mask = b.box(250, 170, 300, 310, 0)
    b.c += CALL(V(outer), 'setMask', V(outer_mask)) + POP
    # Drawn after the columns and masks, so nothing covers them.
    # Bars one line tall, at every line around the limits.
    for i, k in enumerate(range(222, 260)):
        b.box(8 + i * 4, k, 11 + i * 4, k + 1, 0x202020 if i % 2 else 0xC02020)
    # Slivers at fractions of a line.
    for i, k in enumerate(range(226, 256, 2)):
        b.box(165 + i * 8, k + 0.5, 171 + i * 8, k + 0.75, 0x2040C0)
        b.box(165 + i * 8, k + 1.05, 171 + i * 8, k + 1.3, 0x008040)
    # Hairlines and 1-unit strokes at each line.
    for i, k in enumerate(range(228, 254, 2)):
        o = b.clip()
        b.c += call(o, 'lineStyle', 0, 0x000000) + poly(o, [(295, k), (345, k)]) + call(o, 'lineStyle')
        o = b.clip()
        b.c += call(o, 'lineStyle', 1, 0x800080) + poly(o, [(350, k + 0.25), (400, k + 0.25)]) + call(o, 'lineStyle')
        o = b.clip()
        b.c += call(o, 'lineStyle', 3, 0x806000) + poly(o, [(405, k), (440, k + 0.5)]) + call(o, 'lineStyle')
    # Text, above, across and below, and text fields whose borders and backgrounds lie on the limits.
    for i, (y, h, text) in enumerate([(205, 24, 'Above the join, close'), (228, 24, 'Crossing the join'), (252, 24, 'Below the join, close'), (20, 24, 'Far above'), (440, 24, 'Far below')]):
        n = f't{i}'
        b.c += CALL(V('_root'), 'createTextField', P0(n), P0(800 + i), P0(460), P0(y), P0(170), P0(h)) + POP
        b.c += SMEM(V(n), 'text', P0(text))
    for i, y in enumerate((228, 232, 236, 238, 240, 242, 244, 248)):
        n = f'u{i}'
        b.c += CALL(V('_root'), 'createTextField', P0(n), P0(820 + i), P0(460 + i * 20), P0(y), P0(16), P0(2)) + POP
        b.c += SMEM(V(n), 'border', P0(True)) + SMEM(V(n), 'background', P0(True))
    tags = s.tag(9, bytes((232, 232, 232)))
    tags += gradient(100, 1, 500, 60, 120, 60, (0, 0, 0), (255, 255, 255)) + gradient(102, 2, 500, 360, 120, 60, (30, 60, 120), (70, 110, 180)) + gradient(104, 3, 10, 225, 40, 40, (200, 0, 0), (0, 0, 200))
    tags += bitmap(106, 4, 60, 228, 26, 8) + bitmap(108, 5, 240, 40, 60, 8) + bitmap(110, 6, 310, 400, 60, 8)
    # Timeline objects moved every frame through the join: a bar, a tall transparent bar, and a mask over stripes.
    bar = lambda cid, w, h, rgb, a: s.tag(32, struct.pack('<H', cid) + rect(0, w * 20, 0, h * 20) + bytes((1, 0)) + bytes(rgb) + bytes((a,)) + b'\0' + rect_records(w * 20, h * 20))
    tags += bar(200, 60, 3, (0, 0, 0), 255) + bar(201, 30, 40, (0, 120, 0), 128) + bar(202, 60, 12, (0, 0, 0), 255) + bar(203, 10, 120, (200, 40, 40), 255) + bar(204, 10, 120, (40, 40, 200), 255)
    place2 = lambda flags, depth, cid, x, y, extra=b'': s.tag(26, bytes((flags,)) + struct.pack('<H', depth) + (struct.pack('<H', cid) if cid else b'') + matrix(None, int(x * 20), int(y * 20)) + extra)
    tags += place2(0x06, 700, 200, 560, 200) + place2(0x06, 701, 201, 590, 180)
    tags += place2(0x46, 710, 202, 460, 200, struct.pack('<H', 712))  # a mask with clip depth 712
    tags += place2(0x06, 711, 203, 465, 180) + place2(0x06, 712, 204, 475, 180)
    code = s.tag(12, b.c + b'\0')
    tags += code + s.tag(1, b'')
    frames = 60
    for i in range(1, frames):
        tags += place2(0x05, 700, 0, 560, 200 + i) + place2(0x05, 701, 0, 590, 180 + i * 1.5) + place2(0x05, 710, 0, 460, 200 + i) + s.tag(1, b'')
    f = H / 'games/gx_cull_m26.swf'
    f.write_bytes(s.swf(8, 640, 480, 30, frames, tags))
    return f


if __name__ == '__main__':
    print(build(), 'clips', )
