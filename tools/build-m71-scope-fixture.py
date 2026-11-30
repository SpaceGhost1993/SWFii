r"""Mission 71: original CC0 AVM1 probe for the empty-local-scope skip in Scope::resolve (traces behaviour; compared
frozen M70 vs M71 vs M71 with WIIFLASH_M71_OFF). Writes tests/m71/scope_m71_v5.swf (functions are not closures),
scope_m71_v6.swf and scope_m71_v8.swf. Covers: nested closures reading outer locals before and after they exist,
locals created later by DefineLocal/SetVariable, `with` over an empty object (Object with __proto__ deleted is not
possible, so an object from new Object() and one made empty by deleting its keys), `with` over an object that gains the
name later, timeline variables shadowed by locals, recursion, and the global fallback (_global and undefined names)."""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
src = (H / 'tools/build-avm1-workloads.py').read_text()
exec(src[:src.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'TR']]
POP, ADD2, STRING, TRACE, GETVAR, SETVAR, DEFLOCAL, DEFLOCAL2, RET, DELETE = (
    A(0x17), A(0x47), A(0x4b), A(0x26), A(0x1c), A(0x1d), A(0x3c), A(0x41), A(0x3e), A(0x3a))
CALLFN, SUB, LESS2, NOT = A(0x3d), A(0x0b), A(0x48), A(0x12)


def plus(a, b): return a + b + ADD2
def label(text, v): return plus(P(text + ':'), v + STRING) + TRACE
def gv(n): return P(n) + GETVAR
def if_(off): return A(0x9d, struct.pack('<h', off))
def deffn(name, params, body):
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return A(0x9b, head + struct.pack('<H', len(body))) + body
def call(name, *args): return b''.join(reversed(args)) + P(len(args)) + P(name) + CALLFN
def with_(obj, body): return obj + A(0x94, struct.pack('<H', len(body))) + body


def build(version):
    g = TR(f'START scope_m71 v{version}')
    g += SV('tl', P('timeline-tl')) + SV('shadow', P('timeline-shadow'))
    # inner reads an outer local that is created only after inner is defined, and a timeline variable
    inner = label('inner outerLocal', gv('outerLocal')) + label('inner tl', gv('tl')) + label('inner shadow', gv('shadow')) + RET
    outer = (deffn('inner', [], inner) + call('inner') + POP
             + P('outerLocal') + P('made-later') + DEFLOCAL + P('shadow') + P('local-shadow') + DEFLOCAL
             + call('inner') + POP + label('outer shadow', gv('shadow')) + RET)
    g += deffn('outer', [], outer) + call('outer') + POP + label('after outer shadow', gv('shadow'))
    # a function that sets a timeline variable through an empty local scope, and one that reads undefined names
    g += deffn('setter', [], P('fromSetter') + P('set-through-empty') + SETVAR + RET) + call('setter') + POP
    g += label('fromSetter', gv('fromSetter')) + label('nobody', gv('nobodyHasThis'))
    g += deffn('reader', [], label('reader nobody', gv('nobodyHasThis')) + label('reader Math', M(gv('Math'), 'PI')) + RET)
    g += call('reader') + POP
    # recursion: each level has its own (empty, then filled) locals
    rec = (gv('n') + P(1) + LESS2 + NOT + if_(len(P('base') + RET)) + P('base') + RET
           + P('mine') + plus(P('lvl'), gv('n')) + DEFLOCAL
           + call('rec', gv('n') + P(1) + SUB) + POP + label('rec mine', gv('mine')) + gv('mine') + RET)
    g += deffn('rec', ['n'], rec) + label('rec(3)', call('rec', P(3)))
    # with over an empty-made object and over an object that gains the name
    g += SV('w', NEW('Object')) + SMEM(V('w'), 'k', P(1)) + V('w') + P('k') + DELETE + POP
    g += with_(V('w'), label('with empty tl', gv('tl')) + label('with empty k', gv('k')))
    g += SV('w2', NEW('Object'))
    g += with_(V('w2'), label('with w2 tl before', gv('tl')) + SMEM(V('w2'), 'tl', P('w2-tl')) + label('with w2 tl after', gv('tl')))
    # a function called from inside `with`
    g += with_(V('w2'), call('reader') + POP)
    g += TR('END scope_m71')
    tags = s.tag(9, b'\xff\xff\xff') + s.tag(12, g + A(0x07) + b'\0') + s.tag(1, b'')
    out = H / 'tests/m71' / f'scope_m71_v{version}.swf'
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


for v in (5, 6, 8):
    build(v)
