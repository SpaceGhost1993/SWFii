r"""Mission 68: original CC0 AVM1 probes for the name-hash memo. Like the earlier probes they trace behaviour and do not
assert what Flash does; the regression compares the frozen M67R harness with M68 (memo on) and M68 WIIFLASH_M68_OFF=1.
Writes tests/m68/propname_m68_v8.swf (case-sensitive: memo path) and propname_m68_v6.swf (case-insensitive: unchanged path).
What it stresses: tens of thousands of short-lived dynamic name strings (built with Add2, so not interned; the GC frees
them and reuses their addresses), present and absent names, inserts/overwrites/deletes, GetVariable/SetVariable by
dynamic name, prototype shadowing and deletion, addProperty getters, __resolve, case variants and wide-character names."""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
source = (H / 'tools/build-avm1-workloads.py').read_text()
exec(source[:source.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, FN, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'FN', 'TR']]
POP, RET, GM, SM, ADD2, MOD = A(0x17), A(0x3e), A(0x4e), A(0x4f), A(0x47), A(0x3f)
LESS2, NOT, STRICTEQ, DELETE, GETVAR, SETVAR = A(0x48), A(0x12), A(0x66), A(0x3a), A(0x1c), A(0x1d)


def trace(v): return v + A(0x26)
def string(v): return v + A(0x4b)
def plus(a, b): return a + b + ADD2
def label(text, v): return trace(plus(P(text + ':'), string(v)))
def reg(r): return A(0x96, b'\4' + bytes([r]))
def store(r): return A(0x87, bytes([r]))
def get(o, k): return o + k + GM
def setm(o, k, v): return o + k + v + SM
def jump(off): return A(0x99, struct.pack('<h', off))
def if_(off): return A(0x9d, struct.pack('<h', off))
def setreg(r, v): return v + store(r) + POP
def name(prefix, idx): return plus(P(prefix), idx)          # a new, non-interned string each time


def loop(r, n, body):
    """for (reg r = 0; r < n; r++) body"""
    incr = setreg(r, plus(reg(r), P(1)))
    cond = reg(r) + P(n) + LESS2 + NOT
    inner = body + incr
    back = -(len(cond) + 5 + len(inner) + 5)
    return setreg(r, P(0)) + cond + if_(len(inner) + 5) + inner + jump(back)


def fromcc(c): return CALL(V('String'), 'fromCharCode', P(c))


def emit(fname, version, body):
    tags = s.tag(9, b'\xff\xff\xff') + s.tag(12, body + A(0x07) + b'\0') + s.tag(1, b'')
    out = H / 'tests/m68' / f'{fname}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


g = TR('START propname_m68')
# 1. a table of 50 names, then churn: every read builds its name anew
g += SV('o', NEW('Object')) + SV('p', NEW('Object')) + SV('sum', P(0)) + SV('bad', P(0)) + SV('hits', P(0))
g += loop(1, 50, setm(V('o'), name('k', reg(1)), reg(1)))
body = (SV('sum', plus(V('sum'), get(V('o'), name('k', reg(1) + P(50) + MOD))))                 # present
        + get(V('o'), name('z', reg(1))) + A(0x96, b'\3') + STRICTEQ + NOT                       # absent -> undefined
        + if_(len(SV('bad', plus(V('bad'), P(1))))) + SV('bad', plus(V('bad'), P(1)))
        + setm(V('p'), name('d', reg(1) + P(37) + MOD), reg(1))                                    # insert / overwrite
        + name('v', reg(1) + P(23) + MOD) + reg(1) + SETVAR                          # SetVariable by name
        + SV('hits', plus(V('hits'), name('v', reg(1) + P(23) + MOD) + GETVAR))                    # GetVariable by name
        + SV('junk', NEW('Array')))                                                                # more garbage
g += loop(1, 30000, body)
g += label('sum', V('sum')) + label('bad', V('bad')) + label('hits', V('hits'))
for k in ['k0', 'k49', 'k50', 'd0', 'd36', 'd37', 'v0', 'v22', 'v23']:
    g += label('o.' + k, get(V('o'), P(k))) + label('p.' + k, get(V('p'), P(k))) + label('var ' + k, P(k) + GETVAR)
# 2. delete and re-add under churned names
g += loop(1, 2000, get(V('p'), name('d', reg(1) + P(37) + MOD)) + POP
          + V('p') + name('d', reg(1) + P(37) + MOD) + DELETE + POP
          + setm(V('p'), name('d', reg(1) + P(37) + MOD), plus(P('re'), reg(1))))
for k in ['d0', 'd1', 'd36']:
    g += label('p.' + k + ' re', get(V('p'), P(k)))
g += V('p') + P('d5') + DELETE + POP + label('p.d5 deleted', get(V('p'), name('d', P(5))))
# 3. prototype shadowing with dynamic names
g += SV('base', NEW('Object')) + SV('kid', NEW('Object')) + SMEM(V('kid'), '__proto__', V('base'))
g += setm(V('base'), name('x', P(1)), P('base-x1'))
g += label('kid.x1 proto', get(V('kid'), name('x', P(1))))
g += setm(V('kid'), name('x', P(1)), P('kid-x1')) + label('kid.x1 own', get(V('kid'), name('x', P(1))))
g += V('kid') + name('x', P(1)) + DELETE + POP + label('kid.x1 after delete', get(V('kid'), name('x', P(1))))
g += V('base') + name('x', P(1)) + DELETE + POP + label('kid.x1 none', get(V('kid'), name('x', P(1))))
# 4. getter (addProperty) and __resolve reached by dynamic names
getter = FN(P('got-g7') + RET + b'\0')
g += SV('q', NEW('Object')) + CALL(V('q'), 'addProperty', P('g7'), getter, P(None)) + POP
g += label('q.g7', get(V('q'), name('g', P(7)))) + label('q.g8', get(V('q'), name('g', P(8))))
resolver = FN(plus(P('res:'), get(V('arguments'), P(0))) + RET + b'\0')
g += SV('r', NEW('Object')) + SMEM(V('r'), '__resolve', resolver)
g += label('r.miss', get(V('r'), name('m', P(3)))) + setm(V('r'), name('m', P(3)), P('own-m3'))
g += label('r.m3 own', get(V('r'), name('m', P(3))))
# 5. case variants and wide characters
g += SV('c', NEW('Object')) + setm(V('c'), P('Foo'), P('upper')) + setm(V('c'), P('foo'), P('lower'))
g += label('c.Foo', get(V('c'), name('F', P('oo')))) + label('c.foo', get(V('c'), name('f', P('oo'))))
g += label('c.FOO', get(V('c'), name('FO', P('O'))))
g += setm(V('c'), plus(fromcc(201), P('cole')), P('wide-upper')) + setm(V('c'), plus(fromcc(233), P('cole')), P('wide-lower'))
g += label('c.Ecole', get(V('c'), plus(fromcc(201), P('cole')))) + label('c.ecole', get(V('c'), plus(fromcc(233), P('cole'))))
g += label('c.wide-miss', get(V('c'), plus(fromcc(0x3a9), P('cole'))))
g += loop(1, 3000, setm(V('c'), plus(fromcc(0x3b1), reg(1) + P(11) + MOD), reg(1)))
g += label('c.alpha3', get(V('c'), plus(fromcc(0x3b1), P(3)))) + label('c.alpha10', get(V('c'), plus(fromcc(0x3b1), P(10))))
g += TR('END propname_m68')
emit('propname_m68_v8', 8, g)
emit('propname_m68_v6', 6, g)
