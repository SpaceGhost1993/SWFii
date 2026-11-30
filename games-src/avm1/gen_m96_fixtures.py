"""Mission 96 fixtures (original, CC0).

blend_aa_m96.swf  SWF 8, 640x480, 30 frames at 30 fps: every command kind that the Wii's two-pass anti-aliasing replays
                  (Mission 96 replays the frame's command list by reference in the first pass instead of copying it):
                  shapes, a bitmap fill, nested blend-mode groups (Blend commands carry their own nested list),
                  an alpha mask (RenderAlphaMask carries two nested lists), stencil masks inside a blend group,
                  a cached (cacheAsBitmap) object inside a blend group, and a mask whose maskee holds a blend group.
                  Over a background that moves every frame. Run with M25_FORCE_AA=1 (two passes) and without.
                    b0..b7  blend modes multiply, screen, lighten, darken, difference, add, subtract, invert
                    b8      layer group holding an alpha-blend child and an erase child (Flash: both need a layer)
                    b9      overlay inside a hardlight group (blend inside blend)
                    b10     alpha mask (both cacheAsBitmap) whose maskee is a screen group
                    b11     stencil mask over a multiply group with a cacheAsBitmap child
"""
import importlib.util
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec = importlib.util.spec_from_file_location('m95f', here / 'gen_m95_fixtures.py')
M = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(M)
I, F, Asm = M.I, M.F, M.Asm
path, callm, setm = M.path, M.callm, M.setm
mk, rect, blob, circle = M.mk, M.rect, M.blob, M.circle

MODES = ['multiply', 'screen', 'lighten', 'darken', 'difference', 'add', 'subtract', 'invert']


def build_blend():
    a = Asm()
    mk(a, ['_root'], 'bg', 1)
    for k in range(8):
        rect(a, path('_root', 'bg'), k * 100 - 50, 0, 50, 480, [0x2a8f3c, 0x3f6fd8, 0xd8a03f, 0x8f2a8f][k % 4], 100)
    rect(a, path('_root', 'bg'), -50, 220, 900, 50, 0xffffff, 70)
    for k in range(12):
        x, y = 80 + (k % 4) * 160, 70 + (k // 4) * 150
        P = ['_root', 'b%d' % k]
        mk(a, ['_root'], 'b%d' % k, 10 + k)
        setm(a, path(*P), '_x', x)
        setm(a, path(*P), '_y', y)
        if k < 8:
            mk(a, P, 'c', 1)
            blob(a, path(*P, 'c'), 40, 28, 0x30a0f0 + k * 0x101000, 100)
            mk(a, P, 'd', 2)
            circle(a, path(*P, 'd'), 18, 0xf04080, 80)
            setm(a, path(*P, 'd'), '_x', 15)
            setm(a, path(*P), 'blendMode', MODES[k])
        elif k == 8:
            mk(a, P, 'c', 1)
            blob(a, path(*P, 'c'), 45, 30, 0xe0e040, 100)
            mk(a, P, 'e', 2)
            circle(a, path(*P, 'e'), 16, 0x000000, 100)
            setm(a, path(*P, 'e'), 'blendMode', 'erase')
            mk(a, P, 'f', 3)
            circle(a, path(*P, 'f'), 14, 0x000000, 50)
            setm(a, path(*P, 'f'), '_x', 25)
            setm(a, path(*P, 'f'), 'blendMode', 'alpha')
            setm(a, path(*P), 'blendMode', 'layer')
        elif k == 9:
            mk(a, P, 'c', 1)
            blob(a, path(*P, 'c'), 45, 30, 0x808080, 100)
            mk(a, P, 'o', 2)
            circle(a, path(*P, 'o'), 22, 0x20ff60, 100)
            setm(a, path(*P, 'o'), 'blendMode', 'overlay')
            setm(a, path(*P), 'blendMode', 'hardlight')
        elif k == 10:
            mk(a, P, 'g', 1)
            mk(a, P + ['g'], 'c', 1)
            blob(a, path(*P, 'g', 'c'), 45, 30, 0x4060ff, 100)
            mk(a, P + ['g'], 'd', 2)
            circle(a, path(*P, 'g', 'd'), 18, 0xff8020, 100)
            setm(a, path(*P, 'g'), 'blendMode', 'screen')
            setm(a, path(*P, 'g'), 'cacheAsBitmap', True)
            mk(a, P, 'm', 2)
            circle(a, path(*P, 'm'), 30, 0x000000, 60)
            mk(a, P + ['m'], 'h', 1)
            circle(a, path(*P, 'm', 'h'), 20, 0x000000, 100)
            setm(a, path(*P, 'm'), 'cacheAsBitmap', True)
            callm(a, path(*P, 'g'), 'setMask', path(*P, 'm'))
        else:
            mk(a, P, 'g', 1)
            mk(a, P + ['g'], 'c', 1)
            blob(a, path(*P, 'g', 'c'), 45, 30, 0xc0c0ff, 100)
            mk(a, P + ['g'], 'k', 2)
            circle(a, path(*P, 'g', 'k'), 18, 0xff2020, 100)
            setm(a, path(*P, 'g', 'k'), 'cacheAsBitmap', True)
            setm(a, path(*P, 'g'), 'blendMode', 'multiply')
            mk(a, P, 'm', 2)
            rect(a, path(*P, 'm'), -35, -25, 70, 50, 0, 100)
            callm(a, path(*P, 'g'), 'setMask', path(*P, 'm'))
    t = I.do_action(a) + M.show_frame()
    for fr in range(1, 30):
        b = Asm()
        setm(b, path('_root', 'bg'), '_x', -(fr * 7) % 100)
        for k in range(12):
            P = ['_root', 'b%d' % k]
            setm(b, path(*P), '_x', 80 + (k % 4) * 160 + (fr % 5) - 2)
            if k in (10, 11):
                setm(b, path(*P, 'm'), '_x', (fr % 7) - 3)
            if k < 8:
                setm(b, path(*P, 'd'), '_rotation', (fr * 13) % 360)
        t += I.do_action(b) + M.show_frame()
    return S.swf(8, 640, 480, 30, 30, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm96'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'blend_aa_m96.swf').write_bytes(build_blend())
    print('blend_aa_m96.swf', (out / 'blend_aa_m96.swf').stat().st_size)
