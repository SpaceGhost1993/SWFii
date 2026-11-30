"""Mission 36: original CC0 AVM1 probes for scope resolution (the M36 one-lookup fast path in Scope::resolve).
Like the M19 fixtures they do not assert what Flash does: they trace behaviour, and the regression compares the
same binary with the fast path on and off (WIIFLASH_M36_OFF), and M36 against M34. Writes games/scope_m36_v5..v8.swf
(2 frames each: the second frame re-resolves after prototype and scope changes made on the first)."""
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
def delete_var(n): return P(n) + A(0x3b) + POP                       # Delete2: from the scope chain
def delete(o, n): return o + P(n) + A(0x3a) + POP
def local(n, v): return P(n) + v + A(0x3c)                           # DefineLocal
def with_(o, body): return o + A(0x94, struct.pack('<H', len(body))) + body
def callf(n, *args): return b''.join(reversed(args)) + P(len(args), n) + A(0x3d)


def fnp(name, params, code):
    """DefineFunction with a name and named parameters (statement form when name is set)."""
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return A(0x9b, head + struct.pack('<H', len(code))) + code


def frame1(v):
    g = V('_global') if v >= 6 else V('_root')
    c = TR('--- m36 scope v' + str(v))
    # 1. delete, then the next scope (or nothing) must answer; no stale value.
    c += SMEM(g, 'dv', P('global')) + SV('dv', P('timeline')) + label('dv first', V('dv'))
    c += delete_var('dv') + label('dv after delete', V('dv')) + delete(g, 'dv') + label('dv gone', typeof(V('dv')))
    # 2. the same name read repeatedly while it changes (a loop-like sequence)
    for i in range(4):
        c += SV('ctr', P(i * 7)) + label('ctr', V('ctr'))
    c += SV('ctr', P(None)) + label('ctr null', typeof(V('ctr'))) + SV('ctr', P(True)) + label('ctr bool', V('ctr'))
    # 3. locals shadow timeline and global; parameters; arguments; recursion
    c += SV('sh', P('timeline sh')) + SMEM(g, 'sh', P('global sh'))
    body = local('sh', P('local sh')) + label('in fn sh', V('sh')) + label('param a', V('a')) + label('param b', typeof(V('b')))
    body += label('arguments.length', M(V('arguments'), 'length')) + label('arguments[1]', V('arguments') + P('1') + A(0x4e))
    body += label('this type', typeof(V('this')))
    c += fnp('shadow', ['a', 'b'], body) + callf('shadow', P('A1'), P('B1'), P('C1')) + POP + callf('shadow', P('only')) + POP
    c += label('timeline sh after', V('sh'))
    fact = V('n') + P(2) + A(0x0f) + A(0x12)                                        # !(n < 2)
    rec = V('n') + P(1) + A(0x0b)                                                   # n - 1
    fbody = fact + A(0x9d, struct.pack('<h', len(P(1) + RET))) + P(1) + RET + V('n') + callf('fact', rec) + A(0x0c) + label('n after call', V('n')) * 0 + RET
    c += fnp('fact', ['n'], fbody) + label('fact 6', callf('fact', P(6)))
    # 4. closures keep their defining scope; a later outer write is seen, not a copy
    inner = FN(label('captured', V('cap')) + label('outer sh from closure', V('sh')) + b'')
    c += fnp('maker', [], local('cap', P('first')) + SV('fnInner', inner) + local('cap', P('second')) + b'')
    c += callf('maker') + POP + callf('fnInner') + POP
    # 5. a plain value replaced by a getter, then by a plain value again; deleted
    c += SV('o', NEW('Object')) + SMEM(V('o'), 'p', P('plain')) + with_(V('o'), label('p plain', V('p')))
    c += CALL(V('o'), 'addProperty', P('p'), FN(P('got') + RET), FN(b'')) + POP + with_(V('o'), label('p getter', V('p')))
    c += delete(V('o'), 'p') + SMEM(V('o'), 'p', P('plain again')) + with_(V('o'), label('p again', V('p')))
    c += delete(V('o'), 'p') + SV('p', P('timeline p')) + with_(V('o'), label('p deleted falls through', V('p')))
    # 6. own undefined/null values stop the search (they are found, not missing)
    c += SMEM(V('o'), 'u', A(0x96, b'\x03')) + SMEM(V('o'), 'nl', A(0x96, b'\x02')) + SV('u', P('outer u')) + SV('nl', P('outer nl'))
    c += with_(V('o'), label('own undefined', typeof(V('u'))) + label('own null', typeof(V('nl'))))
    # 7. path forms resolve the same variable (eval-style GetVariable with dots, slashes, colons)
    c += SV('pathVar', P('pv')) + label('dot path', V('_root.pathVar')) + label('slash path', V('/:pathVar'))
    c += SV('nm', P('pathVar')) + label('dynamic name', V('nm') + A(0x1c))
    # 8. prototype-chain values through with; a later own value shadows
    c += SMEM(M(V('Object'), 'prototype'), 'pp', P('proto one')) + SV('q', NEW('Object')) + with_(V('q'), label('pp proto', V('pp')))
    # 9. a clip as scope: own variable, child named like a variable, built-in property
    if v >= 6:
        c += SV('host', CALL(V('_root'), 'createEmptyMovieClip', P('host'), P(70))) + SMEM(V('host'), 'hv', P('host var'))
        c += CALL(V('host'), 'createEmptyMovieClip', P('kidName'), P(1)) + POP + SV('kidName', P('timeline kidName'))
        c += with_(V('host'), label('host own', V('hv')) + label('child beats outer', typeof(V('kidName'))) + label('host _name', V('_name')))
        c += SMEM(V('host'), 'kidName', P('own beats child')) + with_(V('host'), label('own vs child', V('kidName')))
    # 10. method `this` and member reads inside a method
    c += SV('obj', NEW('Object')) + SMEM(V('obj'), 'val', P('member')) + SMEM(V('obj'), 'get', FN(M(V('this'), 'val') + RET))
    c += label('method this', CALL(V('obj'), 'get'))
    return c


def frame2(v):
    c = TR('--- m36 frame 2 v' + str(v))
    c += label('pp before', typeof(M(V('q'), 'pp')))
    c += SMEM(M(V('Object'), 'prototype'), 'pp', P('proto two')) + with_(V('q'), label('pp changed proto', V('pp')))
    c += SMEM(V('q'), 'pp', P('own pp')) + with_(V('q'), label('pp own', V('pp')))
    c += delete(V('q'), 'pp') + with_(V('q'), label('pp own deleted', V('pp')))
    c += delete(M(V('Object'), 'prototype'), 'pp') + with_(V('q'), label('pp all deleted', typeof(V('pp'))))
    c += label('ctr still', V('ctr')) + label('dv still gone', typeof(V('dv')))
    if v >= 6:
        c += CALL(V('host'), 'removeMovieClip') + POP + with_(V('host'), label('removed host var', typeof(V('hv'))))
    c += callf('fnInner') + POP
    return c


for version in [5, 6, 7, 8]:
    tags = s.tag(9, b'\x20\x30\x40') + s.tag(12, frame1(version) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame2(version) + A(0x07) + b'\0') + s.tag(1, b'')
    (H / 'games' / f'scope_m36_v{version}.swf').write_bytes(s.swf(version, 640, 480, 40, 2, tags))
print('m36 fixtures built')
