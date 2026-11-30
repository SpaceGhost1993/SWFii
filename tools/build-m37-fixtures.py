"""Mission 37: original CC0 AVM1 probes for shape-accurate MovieClip.hitTest(x, y, true), aimed at the M37 change (a clip's
hit test skips children whose bounds, computed with the clip's matrix, are more than 4 twips from the point).
Like the M19/M36 fixtures they do not assert what Flash does: they trace hitTest results; the regression compares the same
binary with the change on and off (WIIFLASH_M37_OFF), and M37 against M36.
Structure, modelled on Chronotron's level (a `level` clip with y scale 65540/65536 holding a `platform` clip):
  platform children: shapes placed directly (Graphic), sprites, a nested sprite with a rotated sprite inside, a stroked
  shape, a mask layer (clip depth) covering two children, a rotated child, a scaled child, a hidden child, a far child,
  and a drawing-API child made at run time.
  level  : y scale 65540/65536            -> fast path condition holds
  level2 : x scale 1.25 (v8: also a scrollRect)  -> holds (one x scale; scroll rect offsets are translations)
  level3 : x scale 1.25 holding a platform with x scale 0.8 -> two x scales: condition fails, original path
  rot    : rotated 7 degrees              -> condition fails, original path
Shapes are encoded with bounds exactly equal to their edges (no padding) so bounds edges and fill edges coincide.
Each frame traces a 40 px grid for several targets and 1-twip scans across every shape edge (-8..+8 twips) of the
platform children. Frames 2-5 change positions by 1 twip, visibility, rotation, depth, duplicate/remove children and
the scale chain (to sizes inside and outside the condition), then scan again.
Writes games/hittest_m37_v6.swf and games/hittest_m37_v8.swf."""
from pathlib import Path
import math
import struct
import swfgen as s

H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
source = (H / 'tools/build-avm1-workloads.py').read_text()
exec(source[:source.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'TR']]
POP = A(0x17)


def shape_exact(shape_id, fills, lines, paths):
    """DefineShape3 with bounds exactly equal to the edge extents (swfgen.Shape pads 4 px)."""
    sh = s.Shape()
    for c in fills:
        sh.solid(c)
    for w, c in lines:
        sh.line(w, c)
    for p in paths:
        sh.path(*p)
    tag = sh.encode(shape_id)
    pts = [p[2] for p in paths] + [(e[-2], e[-1]) for p in paths for e in p[3]] + [(e[1], e[2]) for p in paths for e in p[3] if e[0] == 'Q']
    xs = [int(x * 20) for x, _ in pts]
    ys = [int(y * 20) for _, y in pts]
    old = s.rect(min(xs) - 80, max(xs) + 80, min(ys) - 80, max(ys) + 80)
    new = s.rect(min(xs), max(xs), min(ys), max(ys))
    body = tag[6:] if len(tag) - 6 >= 0x3F and (tag[0] & 0x3F) == 0x3F else tag[2:]
    assert body[2:2 + len(old)] == old
    body = body[:2] + new + body[2 + len(old):]
    return s.tag(32, body)


def rect_path(fill, line, x0, y0, x1, y1):
    return (fill, line, (x0, y0), [('L', x1, y0), ('L', x1, y1), ('L', x0, y1), ('L', x0, y0)])


def sprite(sid, tags):
    return s.tag(39, struct.pack('<HH', sid, 1) + tags + s.tag(1, b'') + s.tag(0, b''))


def mtx(sx=1.0, sy=1.0, rot=0.0, tx=0, ty=0):
    c, n = math.cos(math.radians(rot)), math.sin(math.radians(rot))
    return s.matrix(sx * c, sy * c, sx * n, -sy * n, tx, ty) if rot else s.matrix(sx, sy, 0.0, 0.0, tx, ty)


# Characters. Rectangles in pixels relative to their own origin.
RECT_A = (0, 0, 30.05, 20.1)                      # 601 x 402 twips
chars = shape_exact(1, [(200, 60, 60)], [], [rect_path(1, 0, *RECT_A)])
chars += shape_exact(2, [(60, 160, 60)], [], [(1, 0, (0, 10), [('Q', 0, 0, 10, 0), ('Q', 20, 0, 20, 10), ('Q', 20, 20, 10, 20), ('Q', 0, 20, 0, 10)])])
chars += shape_exact(3, [(60, 60, 200)], [(2, (0, 0, 0))], [rect_path(1, 1, 0, 0, 25, 15)])
chars += sprite(4, s.place(1, char=1))                                   # S1: one rect
chars += sprite(5, s.place(1, char=4, mtx=mtx(rot=30, tx=203, ty=101), name='inner') + s.place(2, char=2, mtx=mtx(tx=601, ty=-99)))
chars += sprite(6, s.place(1, char=1, mtx=mtx(sx=2.0, sy=2.5)))          # mask art
plat = b''
# depth, char, matrix, name, clip_depth ; twip offsets chosen odd so rounding differs from whole pixels
CHILDREN = [(1, 1, mtx(tx=801, ty=1203), None, None),
            (2, 4, mtx(tx=4003, ty=1607), 's1', None),
            (3, 5, mtx(sx=1.5, sy=1.5, tx=7001, ty=2409), 's2', None),
            (4, 3, mtx(tx=1005, ty=4011), None, None),
            (5, 6, mtx(tx=3001, ty=3003), 'mask', 7),
            (6, 2, mtx(tx=3501, ty=3307), None, None),
            (7, 4, mtx(rot=11, tx=4405, ty=4001), 'm7', None),
            (8, 4, mtx(tx=11999, ty=6013), 'far', None),
            (9, 4, mtx(tx=9007, ty=1013), 'hidden', None),
            (10, 1, mtx(sx=0.5, sy=0.75, tx=6203, ty=5507), None, None),
            (11, 4, mtx(sx=-1.0, sy=1.0, tx=10401, ty=3209), 'flip', None)]
for depth, char, m, name, clip in CHILDREN:
    plat += s.place(depth, char=char, mtx=m, name=name, clip_depth=clip)
chars += sprite(7, plat)                                                 # platform
chars += sprite(8, s.place(1, char=7, mtx=mtx(tx=1292, ty=291), name='platform'))
chars += sprite(9, s.place(1, char=7, mtx=mtx(tx=-301, ty=99), name='platform'))
chars += sprite(10, s.place(1, char=7, mtx=mtx(sx=0.8, sy=1.0, tx=301, ty=-99), name='platform'))
chars += sprite(11, s.place(1, char=7, mtx=mtx(tx=0, ty=0), name='platform'))
roots = s.place(1, char=8, mtx=s.matrix(1.0, 65540 / 65536, 0, 0, 1760, 1781), name='level')
roots += s.place(2, char=9, mtx=mtx(sx=1.25, sy=1.0, tx=503, ty=4003), name='level2')
roots += s.place(3, char=10, mtx=mtx(sx=1.25, sy=1.0, tx=403, ty=6007), name='level3')
roots += s.place(4, char=11, mtx=mtx(rot=7, tx=6000, ty=4500), name='rot')


def path(*names):
    v = V(names[0])
    for n in names[1:]:
        v = M(v, n)
    return v


def frac(n, d):  # n / d computed by the player
    return P(n) + P(d) + A(0x0d)


def tw(t):  # a twip value as pixels, computed by the player (exact: Divide of two integers)
    return P(t) + P(20) + A(0x0d)


def row(label, target, points):
    code = P(label)
    for x, y in points:
        code += CALL(target, 'hitTest', tw(x), tw(y), P(True)) + A(0x18) + A(0x21)
    return code + A(0x26)


def world_edges():
    """Approximate root-pixel x and y of every platform child's bounds edges inside `level` (for edge scans)."""
    lx, ly, lsy = 1760, 1781, 65540 / 65536
    px, py = 1292, 291
    ext = {1: RECT_A, 4: RECT_A, 3: (0, 0, 25, 15), 2: (0, 0, 20, 20)}
    out = []
    for depth, char, m, name, clip in CHILDREN:
        if char not in ext:
            continue
        x0, y0, x1, y1 = ext[char]
        tx = [c[4] for c in [(0, 0, 0, 0, 0)]]
        # recover tx/ty from our own table (re-derive instead of decoding the matrix)
        txy = {1: (801, 1203), 2: (4003, 1607), 4: (1005, 4011), 6: (3501, 3307), 7: (4405, 4001), 8: (11999, 6013),
               9: (9007, 1013), 10: (6203, 5507), 11: (10401, 3209)}.get(depth)
        if not txy:
            continue
        sx, sy = {10: (0.5, 0.75), 11: (-1.0, 1.0)}.get(depth, (1.0, 1.0))
        xs = sorted([lx + px + txy[0] + sx * x0 * 20, lx + px + txy[0] + sx * x1 * 20])
        ys = sorted([ly + (py + txy[1] + sy * y0 * 20) * lsy, ly + (py + txy[1] + sy * y1 * 20) * lsy])
        out.append((xs, ys))
    return out


def scan(label, v):
    code = TR(f'--- {label}')
    targets = [('L.platform', path('level', 'platform')), ('L2.platform', path('level2', 'platform')),
               ('L3.platform', path('level3', 'platform')), ('R.platform', path('rot', 'platform')),
               ('L', path('level')), ('root', V('_root')), ('L.platform.s2', path('level', 'platform', 's2'))]
    for name, target in targets:
        for y in range(0, 480 * 20, 800):
            code += row(f'{label} {name} y{y}:', target, [(x, y + 7) for x in range(0, 640 * 20, 800)])
    for i, (xs, ys) in enumerate(world_edges()):
        cy, cx = int((ys[0] + ys[1]) / 2), int((xs[0] + xs[1]) / 2)
        for e, xe in enumerate(xs):
            code += row(f'{label} edge{i} x{e}:', path('level', 'platform'), [(int(round(xe)) + k, cy) for k in range(-8, 9)])
        for e, ye in enumerate(ys):
            code += row(f'{label} edge{i} y{e}:', path('level', 'platform'), [(cx, int(round(ye)) + k) for k in range(-8, 9)])
    return code


def frames(v):
    pl = path('level', 'platform')
    f1 = TR(f'--- m37 hittest v{v}') + SMEM(M(pl, 'hidden'), '_visible', P(False))
    f1 += SV('d', CALL(pl, 'createEmptyMovieClip', P('drawn'), P(50))) + CALL(V('d'), 'beginFill', P(0x808000)) + POP
    f1 += CALL(V('d'), 'moveTo', P(0), P(0)) + POP
    for x, y in [(37, 0), (37, 23), (0, 23), (0, 0)]:
        f1 += CALL(V('d'), 'lineTo', P(x), P(y)) + POP
    f1 += CALL(V('d'), 'endFill') + POP + SMEM(V('d'), '_x', tw(5003)) + SMEM(V('d'), '_y', tw(6611))
    if v >= 8:   # scrollRect on an ancestor of a platform (offsets stay translations)
        rect = P(420) + P(600) + P(3) + P(2) + P(4) + M(V('flash'), 'geom') + P('Rectangle') + A(0x53)
        f1 += SMEM(V('level2'), 'scrollRect', rect)
    f1 += scan('f1', v)
    f2 = SMEM(M(pl, 'far'), '_x', M(M(pl, 'far'), '_x') + tw(1) + A(0x47))
    f2 += SMEM(pl, '_x', M(pl, '_x') + tw(1) + A(0x47)) + SMEM(V('level'), '_yscale', frac(100007, 1000))
    f2 += SMEM(M(pl, 'hidden'), '_visible', P(True)) + SMEM(M(pl, 's2'), '_rotation', P(45))
    f2 += SMEM(M(pl, 'm7'), '_x', M(M(pl, 'm7'), '_x') + tw(3) + A(0x47))
    f2 += CALL(M(pl, 'far'), 'duplicateMovieClip', P('dup'), P(60)) + POP + SMEM(M(pl, 'dup'), '_y', tw(2003))
    f2 += CALL(M(pl, 's1'), 'swapDepths', P(70)) + POP + CALL(M(pl, 's1'), 'removeMovieClip') + POP
    f2 += SMEM(M(pl, 'drawn'), '_x', M(M(pl, 'drawn'), '_x') + tw(1) + A(0x47))
    f2 += scan('f2', v)
    f3 = SMEM(V('level'), '_rotation', P(1)) + scan('f3', v)                                  # chain not diagonal
    f4 = SMEM(V('level'), '_rotation', P(0)) + SMEM(V('level'), '_xscale', frac(2005, 10)) + scan('f4', v)  # x scale 2.005: over the limit
    f5 = SMEM(V('level'), '_xscale', P(150)) + SMEM(pl, '_yscale', P(99)) + scan('f5', v)       # two y scales
    f6 = SMEM(pl, '_yscale', P(100)) + SMEM(V('level'), '_xscale', P(100)) + SMEM(V('level'), '_yscale', P(100)) + scan('f6', v) + A(0x07)  # Stop
    return [f1, f2, f3, f4, f5, f6]


for v in (6, 8):
    tags = s.tag(9, b'\x30\x40\x50') + chars + roots
    fs = frames(v)
    for i, code in enumerate(fs):
        tags += s.tag(12, code + b'\0') + s.tag(1, b'')
    out = H / 'games' / f'hittest_m37_v{v}.swf'
    out.write_bytes(s.swf(v, 640, 480, 30, len(fs), tags))
    print(out.name, out.stat().st_size)
