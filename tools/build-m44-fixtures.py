"""Mission 44: original CC0 AVM1 probes for the child-clip scope shortcut (Scope::resolve on display-object scope levels).
Like the M19/M36 fixtures they do not assert what Flash does: they trace behaviour, and the regression compares M44
(shortcut on), the same binary with WIIFLASH_M44_OFF, and frozen M43. Writes games/scope_m44_v5..v8.swf, 3 frames:
frame 2 and 3 re-resolve after renames, depth swaps, removals and prototype changes made on the frame before."""
from pathlib import Path
import struct
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
source = (H / 'tools/build-avm1-workloads.py').read_text()
exec(source[:source.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, FN, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'FN', 'TR']]
POP, RET = A(0x17), A(0x3e)


def trace(v): return v + A(0x26)
def string(v): return v + A(0x4b)
def plus(a, b): return a + b + A(0x47)
def label(text, v): return trace(plus(P(text + ':'), string(v)))
def typeof(v): return v + A(0x44)
def delete_var(n): return P(n) + A(0x3b) + POP
def delete(o, n): return o + P(n) + A(0x3a) + POP
def with_(o, body): return o + A(0x94, struct.pack('<H', len(body))) + body
def callf(n, *args): return b''.join(reversed(args)) + P(len(args), n) + A(0x3d)
def dyn(expr): return expr + A(0x1c)                                   # GetVariable with a computed name
def mkclip(parent, name, depth): return CALL(parent, 'createEmptyMovieClip', P(name), P(depth)) + POP
def ident(v): return typeof(v)                                         # 'movieclip', 'object', 'string', ...
def clipname(v): return string(M(v, '_name'))


def fnp(name, params, code):
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return A(0x9b, head + struct.pack('<H', len(code))) + code


def frame1(v):
    mcp = M(V('MovieClip'), 'prototype')
    op = M(V('Object'), 'prototype')
    c = TR('--- m44 scope v' + str(v))
    # A. root timeline code resolving a child of the root by bare name (the Interactive Buddy pattern)
    c += mkclip(V('_root'), 'rootKid', 5) + SMEM(V('rootKid'), 'tag', P('root kid tag'))
    c += label('A bare child', ident(V('rootKid'))) + label('A child member', M(V('rootKid'), 'tag'))
    c += SV('rootKid', P('root var')) + label('A own var beats child', V('rootKid'))
    c += delete_var('rootKid') + label('A child again after delete', ident(V('rootKid'))) + label('A name', clipname(V('rootKid')))
    # B. a host clip as a with() scope: child vs prototype (plain and getter with a side-effect counter) vs outer
    c += mkclip(V('_root'), 'host', 10) + mkclip(V('host'), 'kid', 1) + SMEM(M(V('host'), 'kid'), 'tag', P('kid tag'))
    c += SMEM(mcp, 'kid', P('proto kid')) + SV('kid', P('outer kid')) + SV('getterCalls', P(0))
    c += with_(V('host'), label('B child beats proto', ident(V('kid'))) + label('B child tag', M(V('kid'), 'tag')))
    c += CALL(mcp, 'addProperty', P('gk'), FN(SV('getterCalls', plus(V('getterCalls'), P(1))) + P('proto getter') + RET), FN(b'')) + POP
    c += mkclip(V('host'), 'gk', 2)
    c += with_(V('host'), label('B child beats proto getter', ident(V('gk')))) + label('B getter calls', V('getterCalls'))
    c += SMEM(mcp, 'protoOnly', P('proto only')) + with_(V('host'), label('B proto only', V('protoOnly')))
    c += SMEM(op, 'objOnly', P('object proto only')) + with_(V('host'), label('B Object.prototype only', V('objOnly')))
    c += with_(V('host'), label('B proto method', ident(V('gotoAndStop'))) + label('B missing', ident(V('nowhere1'))))
    c += SV('outerOnly', P('outer only')) + with_(V('host'), label('B outer only', V('outerOnly')))
    # C. own property on the host vs a child of the same name: plain, getter, then deleted
    c += mkclip(V('host'), 'dual', 3) + SMEM(M(V('host'), 'dual'), 'tag', P('dual child'))
    c += SMEM(V('host'), 'dual', P('own dual')) + with_(V('host'), label('C own beats child', V('dual')))
    c += delete(V('host'), 'dual') + with_(V('host'), label('C child after delete', M(V('dual'), 'tag')))
    c += CALL(V('host'), 'addProperty', P('dual'), FN(SV('getterCalls', plus(V('getterCalls'), P(100))) + P('own getter') + RET), FN(b'')) + POP
    c += with_(V('host'), label('C own getter beats child', V('dual'))) + label('C getter calls', V('getterCalls'))
    c += delete(V('host'), 'dual') + with_(V('host'), label('C child after getter deleted', M(V('dual'), 'tag')))
    # D. case rules: child 'CaseKid' read as 'casekid' and 'CASEKID' (SWF<=6 case-insensitive, SWF7+ sensitive)
    c += mkclip(V('host'), 'CaseKid', 4) + SV('casekid', P('outer casekid'))
    c += with_(V('host'), label('D exact case', ident(V('CaseKid'))) + label('D lower', ident(V('casekid'))) + label('D upper', ident(V('CASEKID'))))
    # E. names with '_' (path and display properties win over children) and numeric names
    c += mkclip(V('host'), '_parent', 5) + mkclip(V('host'), '_kidx', 6) + mkclip(V('host'), '42', 7)
    c += with_(V('host'), label('E _parent', clipname(V('_parent'))) + label('E _kidx', ident(V('_kidx'))) + label('E _x', V('_x'))
               + label('E numeric', ident(dyn(P('42')))) + label('E numeric value', ident(dyn(P(42)))))
    # F. closures created inside with(host): later calls resolve through host (function scope -> host -> global)
    body = (label('F kid', ident(V('kid'))) + label('F protoOnly', V('protoOnly')) + label('F outerOnly', V('outerOnly'))
            + label('F dupKid', ident(V('dupKid'))) + label('F renamed', ident(V('renamedKid'))) + label('F swapKid tag', M(V('swapKid'), 'tag')))
    c += with_(V('host'), SV('probe', FN(body)))
    c += callf('probe') + POP
    # G. duplicate, rename, two children with one name (render order decides), then swap depths (frame 2)
    c += mkclip(V('host'), 'srcKid', 8) + SMEM(M(V('host'), 'srcKid'), 'tag', P('src'))
    c += CALL(M(V('host'), 'srcKid'), 'duplicateMovieClip', P('dupKid'), P(9)) + POP
    c += with_(V('host'), label('G dup', ident(V('dupKid'))) + label('G dup name', clipname(V('dupKid'))))
    c += mkclip(V('host'), 'oldName', 11) + SMEM(M(V('host'), 'oldName'), '_name', P('renamedKid'))
    c += with_(V('host'), label('G old name', ident(V('oldName'))) + label('G new name', ident(V('renamedKid'))))
    c += mkclip(V('host'), 'swapKid', 12) + SMEM(M(V('host'), 'swapKid'), 'tag', P('first swapKid'))
    c += mkclip(V('host'), 'tmp2', 13) + SMEM(M(V('host'), 'tmp2'), 'tag', P('second swapKid')) + SMEM(M(V('host'), 'tmp2'), '_name', P('swapKid'))
    c += with_(V('host'), label('G same name order', M(V('swapKid'), 'tag')))
    # H. text field child, __resolve on the prototype (scope resolution must not call it)
    c += CALL(V('host'), 'createTextField', P('tfKid'), P(14), P(0), P(0), P(50), P(20)) + POP
    c += with_(V('host'), label('H text field child', ident(V('tfKid'))))
    c += SMEM(mcp, '__resolve', FN(SV('getterCalls', plus(V('getterCalls'), P(10000))) + P('resolved') + RET))
    c += with_(V('host'), label('H missing with __resolve', ident(V('nowhere2')))) + label('H getter calls', V('getterCalls'))
    c += label('H member __resolve', M(V('host'), 'nowhere3')) + label('H getter calls 2', V('getterCalls'))
    c += delete(mcp, '__resolve')
    return c


def frame2(v):
    mcp = M(V('MovieClip'), 'prototype')
    c = TR('--- m44 frame 2 v' + str(v))
    c += CALL(M(V('host'), 'swapKid'), 'swapDepths', P(20)) + POP
    c += with_(V('host'), label('2 swapped order', M(V('swapKid'), 'tag')))
    c += CALL(M(V('host'), 'dupKid'), 'removeMovieClip') + POP
    c += with_(V('host'), label('2 dup removed', ident(V('dupKid'))))
    c += CALL(M(V('host'), 'kid'), 'removeMovieClip') + POP
    c += with_(V('host'), label('2 kid removed -> proto', V('kid')))
    c += delete(mcp, 'kid') + with_(V('host'), label('2 proto deleted -> outer', V('kid')))
    c += SMEM(M(V('host'), 'renamedKid'), '_name', P('oldName')) + with_(V('host'), label('2 renamed back', ident(V('oldName'))) + label('2 renamed gone', ident(V('renamedKid'))))
    c += callf('probe') + POP
    c += label('2 rootKid', ident(V('rootKid')))
    return c


def frame3(v):
    c = TR('--- m44 frame 3 v' + str(v))
    c += CALL(V('host'), 'removeMovieClip') + POP
    c += with_(V('host'), label('3 removed host kid', ident(V('kid'))) + label('3 removed host outerOnly', V('outerOnly')))
    c += callf('probe') + POP
    c += label('3 getter calls', V('getterCalls'))
    return c


for version in [5, 6, 7, 8]:
    tags = s.tag(9, b'\x20\x30\x40') + s.tag(12, frame1(version) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame2(version) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame3(version) + A(0x07) + b'\0') + s.tag(1, b'')
    (H / 'games' / f'scope_m44_v{version}.swf').write_bytes(s.swf(version, 640, 480, 40, 3, tags))
print('m44 fixtures built')
