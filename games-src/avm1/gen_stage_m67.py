"""Mission 67: stage layout test SWFs (CC0 test content written for SWFii; no game content).

stage_<w>x<h>_<mode>_<align>.swf (SWF 8, 30 fps, 1 frame, stop()). Frame 1 sets Stage.scaleMode / Stage.align the way a
game does at run time, then every frame traces
    LRS <n> <Stage.width> <Stage.height> <_root._xmouse> <_root._ymouse>
Visuals: a 2-px red frame exactly on the declared stage edge (like Line Rider's 800x600 frame), a blue cross at the stage
centre, a green square just LEFT of the stage (x -40..-10) and a magenta square just RIGHT of it (x w+10..w+40), so a
snapshot shows whether off-stage content and the stage edge are visible, and where.
usage: gen_stage_m67.py <outdir>"""
import importlib.util, struct, sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402
_spec = importlib.util.spec_from_file_location('headless_swf', proj / 'tools/build-test-swfs.py')
_mod = importlib.util.module_from_spec(_spec); _spec.loader.exec_module(_mod)
Asm = _mod.Asm

SIZES = [(800, 600), (550, 400)]
MODES = ['noScale', 'showAll', 'exactFit', 'noBorder']
ALIGNS = ['', 'TL']


def shape(w, h):
    s = S.Shape()
    red = s.line(2, (255, 0, 0, 255))
    s.path(0, red, (1, 1), [('L', w - 1, 1), ('L', w - 1, h - 1), ('L', 1, h - 1), ('L', 1, 1)])
    blue = s.line(2, (0, 0, 255, 255))
    s.path(0, blue, (w / 2 - 20, h / 2), [('L', w / 2 + 20, h / 2)])
    s.path(0, blue, (w / 2, h / 2 - 20), [('L', w / 2, h / 2 + 20)])
    g = s.solid((0, 160, 0, 255))
    s.path(g, 0, (-40, h / 2 - 15), [('L', -10, h / 2 - 15), ('L', -10, h / 2 + 15), ('L', -40, h / 2 + 15), ('L', -40, h / 2 - 15)])
    m = s.solid((200, 0, 200, 255))
    s.path(m, 0, (w + 10, h / 2 - 15), [('L', w + 40, h / 2 - 15), ('L', w + 40, h / 2 + 15), ('L', w + 10, h / 2 + 15), ('L', w + 10, h / 2 - 15)])
    return s.encode(1)


def actions(mode, align):
    a = Asm()
    a.push('Stage').getvar().push('scaleMode', mode).setmember()
    a.push('Stage').getvar().push('align', align).setmember()
    a.push('n', 0).setvar()
    body = Asm()
    body.push('n').push('n').getvar().increment().setvar()
    body.push('LRS ').push('n').getvar().add2()
    for obj, prop in (('Stage', 'width'), ('Stage', 'height'), ('_root', '_xmouse'), ('_root', '_ymouse')):
        body.push(' ').add2().push(obj).getvar().push(prop).getmember().add2()
    body.trace()
    a.push('_root').getvar().push('onEnterFrame').function('', [], body).setmember()
    a.stop()
    return a.assemble()


def main(out):
    out = Path(out); out.mkdir(parents=True, exist_ok=True)
    n = 0
    for w, h in SIZES:
        for mode in MODES:
            for align in ALIGNS:
                tags = (S.tag(9, struct.pack('<BBB', 255, 255, 255)) + shape(w, h) + S.place(1, char=1)
                        + S.tag(12, actions(mode, align)) + S.tag(1, b''))
                name = f'stage_{w}x{h}_{mode}_{align or "none"}.swf'
                (out / name).write_bytes(S.swf(8, w, h, 30, 1, tags))
                n += 1
    print('wrote', n, 'SWFs to', out)


if __name__ == '__main__':
    main(sys.argv[1])
