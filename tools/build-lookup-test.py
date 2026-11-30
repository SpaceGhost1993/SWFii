"""Mission #10: original CC0 AVM1 property-lookup regression (no third-party data).

Exercises the paths changed by the single-lookup optimization in
search_prototype: own/prototype values, addProperty getters (own and inherited,
`this` binding), a self-recursive getter (PropertyRecursionLimit path), __resolve,
case (in)sensitivity, display-object children / _x / path properties, timeline,
_global and local variables, `super`, shadowing, deletes and missing names.
Built twice: SWF 6 (case-insensitive) and SWF 8 (case-sensitive). Every result
is traced; Mission 9 and Mission 10 traces are compared line by line.
"""
import struct, sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s


def act(code, body=b''):
    return bytes([code]) + (struct.pack('<H', len(body)) + body if code >= 0x80 else b'')


def P(*vals):  # Push
    b = b''
    for v in vals:
        if v is None: b += b'\x03'
        elif v is True or v is False: b += b'\x05' + bytes([v])
        elif isinstance(v, int): b += b'\x07' + struct.pack('<i', v)
        elif v == 'null': b += b''
        elif isinstance(v, str): b += b'\x00' + v.encode() + b'\0'
    return act(0x96, b)


GETV, SETV, GETM, SETM = act(0x1c), act(0x1d), act(0x4e), act(0x4f)
TRACE, ADD2, POP, RET, CALLF, CALLM, NEWO = act(0x26), act(0x47), act(0x17), act(0x3e), act(0x3d), act(0x52), act(0x40)
DELETE, DEFLOCAL = act(0x3a), act(0x3c)


def fn(body, params=()):  # anonymous DefineFunction, leaves function on stack
    h = b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return act(0x9b, h + struct.pack('<H', len(body))) + body


def t(label, expr):  # trace(label + expr)
    return P(label) + expr + ADD2 + TRACE


def var(n): return P(n) + GETV
def mem(obj, n): return obj + P(n) + GETM
def setv(n, val): return P(n) + val + SETV
def setm(obj, n, val): return obj + P(n) + val + SETM
def callm(obj, n, *args):
    return b''.join(reversed(args)) + P(len(args)) + obj + P(n) + CALLM
def new(n): return P(0, n) + NEWO


a = t('start ', P('lookup'))
a += setv('o', new('Object')) + setm(var('o'), 'x', P(5)) + setm(var('o'), 'Foo', P(1))
a += t('own x=', mem(var('o'), 'x')) + t('miss=', mem(var('o'), 'nope'))
a += t('case Foo=', mem(var('o'), 'Foo')) + t('case foo=', mem(var('o'), 'foo')) + t('case FOO=', mem(var('o'), 'FOO'))
# prototype chain
a += setv('Base', fn(b'')) + setm(mem(var('Base'), 'prototype'), 'y', P(7))
a += setv('b', new('Base')) + t('proto y=', mem(var('b'), 'y')) + t('proto miss=', mem(var('b'), 'zz'))
a += t('proto toString=', callm(var('b'), 'toString'))
# shadowing then delete
a += setm(var('b'), 'y', P(8)) + t('shadow y=', mem(var('b'), 'y'))
a += var('b') + P('y') + DELETE + POP + t('deleted y=', mem(var('b'), 'y'))
# own getter (this binding) and inherited getter
g = fn(P('g:') + mem(P('this') + GETV, 'x') + ADD2 + RET)
a += t('addProperty=', callm(var('o'), 'addProperty', P('gg'), g, P('null')))
a += t('own getter=', mem(var('o'), 'gg')) + t('own getter case GG=', mem(var('o'), 'GG'))
pg = fn(P('pg:') + mem(P('this') + GETV, 'y') + ADD2 + RET)
a += callm(mem(var('Base'), 'prototype'), 'addProperty', P('pg'), pg, P('null')) + POP
a += t('inherited getter=', mem(var('b'), 'pg'))
# getter returning a function value, then called
a += setm(var('o'), 'fv', fn(P('called') + RET))
a += t('method via member=', callm(var('o'), 'fv'))
# self-recursive getter: exercises the PropertyRecursionLimit fallback
rg = fn(mem(P('this') + GETV, 'r') + RET)
a += callm(var('o'), 'addProperty', P('r'), rg, P('null')) + POP
a += t('recursive getter=', mem(var('o'), 'r'))
# __resolve on object and on prototype
a += setv('q', new('Object')) + setm(var('q'), '__resolve', fn(P('res:') + var('n') + ADD2 + RET, ('n',)))
a += t('resolve=', mem(var('q'), 'missing')) + setm(var('q'), 'here', P(3)) + t('resolve not used=', mem(var('q'), 'here'))
a += setm(mem(var('Base'), 'prototype'), '__resolve', fn(P('pres:') + var('n') + ADD2 + RET, ('n',)))
a += t('proto resolve=', mem(var('b'), 'absent')) + t('proto resolve not for y=', mem(var('b'), 'pg'))
# super: Child extends Base
a += setv('Child', fn(b''))
a += setm(mem(var('Child'), 'prototype'), '__proto__', mem(var('Base'), 'prototype'))
a += setm(mem(var('Child'), 'prototype'), 'sy', fn(mem(P('super') + GETV, 'y') + RET))
a += setv('c', new('Child')) + t('super.y=', callm(var('c'), 'sy')) + t('child inherited getter=', mem(var('c'), 'pg'))
# display objects: children, case, _x, path properties, MovieClip.prototype
a += callm(P('_root') + GETV, 'createEmptyMovieClip', P('kid'), P(5)) + POP
a += setm(mem(P('_root') + GETV, 'kid'), '_x', P(12)) + setm(mem(P('_root') + GETV, 'kid'), 'v', P(3))
a += t('child _name=', mem(mem(var('_root'), 'kid'), '_name')) + t('child KID=', mem(mem(var('_root'), 'KID'), '_name'))
a += t('child _x=', mem(mem(var('_root'), 'kid'), '_x')) + t('child _X=', mem(mem(var('_root'), 'kid'), '_X'))
a += t('child var=', mem(mem(var('_root'), 'kid'), 'v')) + t('child _parent=', mem(mem(mem(var('_root'), 'kid'), '_parent'), '_name'))
a += setm(mem(var('MovieClip'), 'prototype'), 'mp', P(9)) + t('MovieClip.prototype=', mem(mem(var('_root'), 'kid'), 'mp'))
a += t('clip getter _currentframe=', mem(var('_root'), '_currentframe')) + t('clip miss=', mem(mem(var('_root'), 'kid'), 'nothing'))
a += t('slash path var=', var('/kid:v')) + t('dot path var=', var('_root.kid.v'))
# variables: timeline, _global, locals inside a function
a += setv('tv', P(21)) + setm(var('_global'), 'gv', P(11))
a += t('timeline var=', var('tv')) + t('global var=', var('gv')) + t('global case GV=', var('GV'))
a += t('global Math.PI floor=', callm(var('Math'), 'floor', mem(var('Math'), 'PI')))
f = P('loc') + P(4) + DEFLOCAL + P('in fn: ') + var('loc') + ADD2 + P(' ') + ADD2 + var('tv') + ADD2 + P(' ') + ADD2 + var('gv') + ADD2 + RET
a += setv('ff', fn(f)) + t('locals=', P(0, 'ff') + CALLF)
a += t('end ', P('lookup')) + act(0x07) + b'\0'  # stop(), End

for ver in (6, 8):
    tg = s.tag(9, b'\x40\x40\x40') + s.tag(12, a) + s.tag(1, b'') + s.tag(0, b'')
    body = s.rect(0, 640 * 20, 0, 480 * 20) + struct.pack('<HH', 30 * 256, 1) + tg
    out = Path(__file__).resolve().parents[1] / f'games/lookup_regression_v{ver}.swf'
    out.write_bytes(b'FWS' + bytes([ver]) + struct.pack('<I', len(body) + 8) + body)
    print(out, len(body) + 8, 'bytes')
