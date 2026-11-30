"""Mission 97 AVM1 fixture (original, CC0): clip references (Value::MovieClip) pushed, stored and traced while clip paths
change (rename via _name, nested rename, swapDepths, removal + re-creation under the same name, renaming back). Exercises
the M97 path epoch (a reference's path check skipped while no name / parent / depth / movie changed).

clipref_m97.swf  SWF 8, 100x100, 30 fps, 4 frames. Trace lines "R<step> <value>"; ends with "RDONE".
Runs unchanged in Adobe's standalone Flash Player (reference), M96 and M97.
"""
import importlib.util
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


def get(a, path):
    """push the value of a dotted path (first element a variable)"""
    parts = path.split('.')
    a.push(parts[0]).getvar()
    for p in parts[1:]:
        a.push(p).getmember()


def trace(a, label, path):
    a.push(label)
    get(a, path)
    a.raw(0x21).raw(0x26)  # string concat, trace


def trace_eq(a, label, p1, p2):
    a.push(label)
    get(a, p1)
    get(a, p2)
    a.raw(0x49)  # Equals2
    a.raw(0x21).raw(0x26)


def create(a, parent, name, depth):
    a.push(depth, name, 2)
    get(a, parent)
    a.push('createEmptyMovieClip').callmethod().raw(0x17)


def setprop(a, path, prop, value):
    get(a, path)
    a.push(prop, value).raw(0x4F)  # SetMember


def setvar(a, name, path):
    a.push(name)
    get(a, path)
    a.setvar()


def call0(a, path, method, *args):
    for v in reversed(args):
        a.push(v)
    a.push(len(args))
    get(a, path)
    a.push(method).callmethod().raw(0x17)


def frame1():
    a = Asm()
    create(a, 'this', 'a', 1)
    create(a, 'this.a', 'c', 1)
    create(a, 'this', 'e', 2)
    setvar(a, 'r', 'this.a.c')
    setvar(a, 'q', 'this.a')
    trace(a, 'R1 ', 'r')
    # push the same clip many times: references shared while the path is unchanged
    for i in range(20):
        setvar(a, 'k%d' % i, 'this.a.c')
    trace_eq(a, 'R2 ', 'k0', 'k19')
    trace(a, 'R3 ', 'k7')
    setprop(a, 'this.a', '_name', 'b')         # rename the parent
    trace(a, 'R4 ', 'r')
    setvar(a, 's', 'this.b.c')                 # push after the rename
    trace(a, 'R5 ', 's')
    trace(a, 'R6 ', 'k3')
    trace_eq(a, 'R7 ', 's', 'r')
    setprop(a, 'this.b.c', '_name', 'd')       # rename the child itself
    setvar(a, 't', 'this.b.d')
    trace(a, 'R8 ', 't')
    trace(a, 'R9 ', 'r')
    trace(a, 'R10 ', 'q')
    call0(a, 'this.b', 'swapDepths', 7)        # depth change of a non-root clip
    setvar(a, 'u', 'this.b.d')
    trace(a, 'R11 ', 'u')
    call0(a, 'this.e', 'swapDepths', 'b')      # swap with a clip (by name)
    setvar(a, 'u2', 'this.b.d')
    trace(a, 'R12 ', 'u2')
    setprop(a, 'this.b', '_name', 'a')         # rename back
    setprop(a, 'this.a.d', '_name', 'c')
    setvar(a, 'v', 'this.a.c')
    trace(a, 'R13 ', 'v')
    trace(a, 'R14 ', 'r')
    trace_eq(a, 'R15 ', 'v', 'k0')
    return a


def frame2():
    a = Asm()
    call0(a, 'this.a', 'removeMovieClip')      # removal: references fall back to their stored paths
    trace(a, 'R20 ', 'r')
    trace(a, 'R21 ', 'v')
    create(a, 'this', 'a', 1)                  # re-created under the same name
    create(a, 'this.a', 'c', 1)
    trace(a, 'R22 ', 'r')
    trace(a, 'R23 ', 'r._name')
    setvar(a, 'w', 'this.a.c')
    trace(a, 'R24 ', 'w')
    trace_eq(a, 'R25 ', 'w', 'r')
    setprop(a, 'this.a', '_name', 'z')         # rename the new clip: the old stored path no longer resolves
    trace(a, 'R26 ', 'r')
    trace(a, 'R27 ', 'w')
    setvar(a, 'x', 'this.z.c')
    trace(a, 'R28 ', 'x')
    trace_eq(a, 'R29 ', 'x', 'w')
    return a


def frame3():
    a = Asm()
    create(a, 'this.z', 'n', 3)
    for i in range(10):                        # rename between pushes, every time
        setprop(a, 'this.z.n', '_name', 'n%d' % i)
        setvar(a, 'm%d' % i, 'this.z.n%d' % i)
        trace(a, 'R3%d ' % i, 'm%d' % i)
        setprop(a, 'this.z.n%d' % i, '_name', 'n')
    trace(a, 'R40 ', 'm4')
    trace_eq(a, 'R41 ', 'm0', 'm9')
    a.push('RDONE').raw(0x26)
    a.raw(0x07)
    return a


def build():
    t = b''
    for f in (frame1, frame2, frame3):
        t += I.do_action(f()) + S.tag(1, b'')
    t += S.tag(1, b'')
    return S.swf(8, 100, 100, 30, 4, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm97'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'clipref_m97.swf').write_bytes(build())
    print('clipref_m97.swf', (out / 'clipref_m97.swf').stat().st_size)
