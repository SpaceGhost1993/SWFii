r"""Mission 71: original CC0 AVM1 probe for the M71 lookup changes (traces behaviour; the regression compares frozen M70,
M71 and M71 with WIIFLASH_M71_OFF=1). Writes tests/m71/lookup_m71_v6.swf (case-insensitive) and lookup_m71_v8.swf.
Covers: __proto__ set/replaced/deleted/re-set (also as __PROTO__), __resolve added later on an instance, a prototype and
Object.prototype and then removed, absent names on empty and small objects before and after they are added, keys whose
insert-record bit is shared, alternating x/y/a/b/digit reads with writes on many objects, hasOwnProperty, deleted and
re-added keys, local variables created by SetVariable/DefineLocal inside functions, If on every value type, and
StoreRegister on an empty stack."""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
src = (H / 'tools/build-avm1-workloads.py').read_text()
exec(src[:src.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, FN, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'FN', 'TR']]
POP, GM, SM, ADD2, LESS2, NOT, DELETE, STRING, TRACE = A(0x17), A(0x4e), A(0x4f), A(0x47), A(0x48), A(0x12), A(0x3a), A(0x4b), A(0x26)
GETVAR, SETVAR, DEFLOCAL, MOD, RET = A(0x1c), A(0x1d), A(0x3c), A(0x3f), A(0x3e)


def plus(a, b): return a + b + ADD2
def label(text, v): return plus(P(text + ':'), v + STRING) + TRACE
def reg(r): return A(0x96, b'\4' + bytes([r]))
def store(r): return A(0x87, bytes([r]))
def setreg(r, v): return v + store(r) + POP
def jump(off): return A(0x99, struct.pack('<h', off))
def if_(off): return A(0x9d, struct.pack('<h', off))
def get(o, k): return o + k + GM
def setm(o, k, v): return o + k + v + SM
def UNDEF(): return A(0x96, b'\3')


def D(x):
    b = struct.unpack('<Q', struct.pack('<d', x))[0]
    return A(0x96, b'\6' + struct.pack('<II', b >> 32, b & 0xffffffff))


def loop(r, n, body):
    incr = setreg(r, plus(reg(r), P(1)))
    cond = reg(r) + P(n) + LESS2 + NOT
    inner = body + incr
    back = -(len(cond) + 5 + len(inner) + 5)
    return setreg(r, P(0)) + cond + if_(len(inner) + 5) + inner + jump(back)


def build(version):
    g = TR(f'START lookup_m71 v{version}')
    # __proto__ life cycle
    g += SV('base', NEW('Object')) + SMEM(V('base'), 'inh', P('base-inh')) + SV('alt', NEW('Object')) + SMEM(V('alt'), 'inh', P('alt-inh'))
    g += SV('o', NEW('Object')) + label('o.inh before', M(V('o'), 'inh'))
    g += SMEM(V('o'), '__proto__', V('base')) + label('o.inh proto=base', M(V('o'), 'inh'))
    g += SMEM(V('o'), '__proto__', V('alt')) + label('o.inh proto=alt', M(V('o'), 'inh'))
    g += V('o') + P('__proto__') + DELETE + POP + label('o.inh deleted proto', M(V('o'), 'inh'))
    g += SMEM(V('o'), '__PROTO__', V('base')) + label('o.inh __PROTO__=base', M(V('o'), 'inh'))
    g += SMEM(V('o'), '__proto__', V('base')) + label('o.inh re-set', M(V('o'), 'inh'))
    # __resolve on an instance, a prototype, Object.prototype
    g += SV('r', NEW('Object')) + label('r.zz before', M(V('r'), 'zz'))
    g += SMEM(V('r'), '__resolve', FN(plus(P('inst-resolve:'), get(P('arguments') + GETVAR, P(0))) + RET + b'\0'))
    g += label('r.zz inst resolve', M(V('r'), 'zz')) + label('r[7]', get(V('r'), P(7)))
    g += V('r') + P('__resolve') + DELETE + POP + label('r.zz removed', M(V('r'), 'zz'))
    g += SV('k', NEW('Object')) + SMEM(V('k'), '__proto__', V('base')) + label('k.q before', M(V('k'), 'q'))
    g += SMEM(V('base'), '__RESOLVE', FN(P('proto-resolve') + RET + b'\0'))
    g += label('k.q proto resolve', M(V('k'), 'q')) + label('base.q', M(V('base'), 'q'))
    g += V('base') + P('__RESOLVE') + DELETE + POP + label('k.q removed', M(V('k'), 'q'))
    g += SMEM(M(V('Object'), 'prototype'), '__resolve', FN(P('global-resolve') + RET + b'\0'))
    g += label('new.w Object.prototype resolve', M(NEW('Object'), 'w')) + label('arr.w', M(NEW('Array'), 'w'))
    g += M(V('Object'), 'prototype') + P('__resolve') + DELETE + POP + label('new.w removed', M(NEW('Object'), 'w'))
    # absent then present, shared bits, case variants
    g += SV('e', NEW('Object'))
    for k in ['x', 'y', 'X', 'a', 'b', '0', '1', 'colide', 'Colide', 'zzz', 'Math']:
        g += label('e.' + k + ' absent', M(V('e'), k)) + SMEM(V('e'), k, P('e-' + k)) + label('e.' + k + ' added', M(V('e'), k))
        g += label('e has ' + k, CALL(V('e'), 'hasOwnProperty', P(k)))
    g += V('e') + P('a') + DELETE + POP + label('e.a deleted', M(V('e'), 'a')) + label('e has a deleted', CALL(V('e'), 'hasOwnProperty', P('a')))
    g += SMEM(V('e'), 'a', P('e-a2')) + label('e.a re-added', M(V('e'), 'a'))
    # many objects, alternating x/y/a/b/digit reads and writes
    g += SV('arr', NEW('Array')) + SV('sum', P(0))
    g += loop(1, 40, setm(V('arr'), reg(1), NEW('Object')) + setm(get(V('arr'), reg(1)), P('x'), reg(1))
              + setm(get(V('arr'), reg(1)), P('y'), plus(reg(1), P(1000))))
    body = (setreg(2, get(V('arr'), reg(1) + P(40) + MOD))
            + SV('sum', plus(V('sum'), plus(M(reg(2), 'x'), M(reg(2), 'y'))))
            + setm(reg(2), P('x'), plus(M(reg(2), 'y'), P(1))) + setm(reg(2), P('a'), M(reg(2), 'x'))
            + SV('sum', plus(V('sum'), plus(M(reg(2), 'a'), get(reg(2), P('3'))))))
    g += loop(1, 4000, body) + label('xy sum', V('sum'))
    # locals created inside a function
    f = (label('in f lv before', P('lv') + GETVAR) + P('lv') + P('local-1') + DEFLOCAL + label('in f lv', P('lv') + GETVAR)
         + P('gv') + P('set-in-f') + SETVAR + label('in f gv', P('gv') + GETVAR) + P('f-done') + RET)
    g += A(0x9b, b'f\0\0\0' + struct.pack('<H', len(f))) + f
    g += label('call f', CALL(V('_root'), 'f')) + label('gv after f', V('gv')) + label('lv after f', V('lv'))
    # If on every type
    for name, v in [('true', P(True)), ('false', P(False)), ('0', D(0.0)), ('-0', D(-0.0)), ('nan', D(float('nan'))), ('2', P(2)),
                    ('undef', UNDEF()), ('null', P(None)), ("''", P('')), ("'0'", P('0')), ("'abc'", P('abc')), ('obj', V('o'))]:
        not_taken = P('if ' + name + ': not taken') + TRACE
        taken = P('if ' + name + ': taken') + TRACE
        g += v + if_(len(not_taken) + 5) + not_taken + jump(len(taken)) + taken
    # StoreRegister with an empty stack, then on a value
    g += POP + POP + store(3) + label('r3 empty-stack store', reg(3)) + POP
    g += P(42) + store(3) + POP + label('r3 after 42', reg(3))
    g += TR('END lookup_m71')
    tags = s.tag(9, b'\xff\xff\xff') + s.tag(12, g + A(0x07) + b'\0') + s.tag(1, b'')
    out = H / 'tests/m71' / f'lookup_m71_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


for v in (6, 8):
    build(v)
