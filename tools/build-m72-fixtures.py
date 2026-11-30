r"""Mission 72: original CC0 AVM1 probe for the number-key cache (traces behaviour; compared frozen M71 vs M72 vs M72
with WIIFLASH_M72_OFF=1). Writes tests/m72/numkeys_m72_v5.swf, _v6.swf (case-insensitive names) and _v8.swf.
Covers: integer keys of 10 and more read by number and by string, negative integers, decimals, -0, NaN, +-Infinity,
int32 limits and beyond, numeric strings with leading zeros and exponent forms, keys inherited from a prototype then
shadowed and deleted, a getter/setter made with addProperty on a number name, __resolve, delete and re-add with entry
indices shifting, many inserts (table growth), the same key on several objects, arrays (shift moves elements), a movie
clip, native objects (Math), string primitives, and SetMember with number keys."""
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
GETVAR, MUL, RET, INITARR = A(0x1c), A(0x0c), A(0x3e), A(0x42)


def plus(a, b): return a + b + ADD2
def label(text, v): return plus(P(text + ':'), v + STRING) + TRACE
def reg(r): return A(0x96, b'\4' + bytes([r]))
def store(r): return A(0x87, bytes([r]))
def setreg(r, v): return v + store(r) + POP
def jump(off): return A(0x99, struct.pack('<h', off))
def if_(off): return A(0x9d, struct.pack('<h', off))
def get(o, k): return o + k + GM
def setm(o, k, v): return o + k + v + SM
def delm(o, k): return o + k + DELETE + POP


def D(x):
    b = struct.unpack('<Q', struct.pack('<d', x))[0]
    return A(0x96, b'\6' + struct.pack('<II', b >> 32, b & 0xffffffff))


def loop(r, start, n, body):
    """for (reg r = start; r < n; r++) body"""
    incr = setreg(r, plus(reg(r), P(1)))
    cond = reg(r) + P(n) + LESS2 + NOT
    inner = body + incr
    back = -(len(cond) + 5 + len(inner) + 5)
    return setreg(r, P(start)) + cond + if_(len(inner) + 5) + inner + jump(back)


def build(version):
    g = TR(f'START numkeys_m72 v{version}')
    # 1. basic number keys, by number and by string
    g += SV('g', NEW('Object')) + setm(V('g'), P(14), P('n14')) + setm(V('g'), P('15'), P('s15'))
    for k, t in [(P(14), 'g[14]'), (P(15), 'g[15]'), (P('14'), 'g["14"]'), (D(14.0), 'g[14.0]'), (P(-14), 'g[-14]')]:
        g += label(t, get(V('g'), k))
    g += setm(V('g'), P(-14), P('neg14')) + label('g[-14] set', get(V('g'), P(-14))) + label('g["-14"]', get(V('g'), P('-14')))
    g += setm(V('g'), D(1.5), P('dec')) + label('g[1.5]', get(V('g'), D(1.5))) + label('g["1.5"]', get(V('g'), P('1.5')))
    g += setm(V('g'), D(-0.0), P('negzero')) + label('g[-0]', get(V('g'), D(-0.0))) + label('g[0]', get(V('g'), P(0))) + label('g["0"]', get(V('g'), P('0')))
    g += setm(V('g'), D(float('nan')), P('nan')) + label('g[NaN]', get(V('g'), D(float('nan')))) + label('g["NaN"]', get(V('g'), P('NaN')))
    g += setm(V('g'), D(float('inf')), P('inf')) + label('g[Infinity]', get(V('g'), D(float('inf')))) + label('g[-Infinity]', get(V('g'), D(float('-inf'))))
    for x in [2147483647.0, -2147483648.0, 2147483648.0, -2147483649.0, 1e21, 123456789012.0, 10.0, -10.0, 9.0, 99999.0]:
        g += setm(V('g'), D(x), P(f'v{x!r}')) + label(f'g[{x!r}]', get(V('g'), D(x)))
    # 2. leading zeros, exponent forms, case (numbers never become these strings)
    g += setm(V('g'), P('014'), P('lead014')) + label('g[14] with "014"', get(V('g'), P(14))) + label('g["014"]', get(V('g'), P('014')))
    g += setm(V('g'), P('1E3'), P('exp')) + label('g[1000]', get(V('g'), P(1000))) + label('g["1e3"]', get(V('g'), P('1e3')))
    g += setm(V('g'), P(1000), P('n1000')) + label('g[1000] set', get(V('g'), P(1000))) + label('g["1E3"]', get(V('g'), P('1E3')))
    # 3. prototype: inherited, shadowed, deleted
    g += SV('p', NEW('Object')) + setm(V('p'), P(20), P('proto20')) + SV('c', NEW('Object')) + SMEM(V('c'), '__proto__', V('p'))
    g += label('c[20] inherited', get(V('c'), P(20)))
    g += setm(V('c'), P(20), P('own20')) + label('c[20] own', get(V('c'), P(20)))
    g += delm(V('c'), P(20)) + label('c[20] own deleted', get(V('c'), P(20)))
    g += delm(V('p'), P(20)) + label('c[20] proto deleted', get(V('c'), P(20)))
    g += setm(V('p'), P(20), P('proto20b')) + label('c[20] proto re-added', get(V('c'), P(20)))
    # 4. getter/setter on a number name (addProperty)
    g += SV('o', NEW('Object'))
    g += label('addProperty', CALL(V('o'), 'addProperty', P('30'), FN(P('got30') + RET + b'\0'), FN(TR('setter30') + b'\0')))
    g += label('o[30] getter', get(V('o'), P(30))) + setm(V('o'), P(30), P('x')) + label('o[30] after set', get(V('o'), P(30)))
    g += delm(V('o'), P('30')) + label('o[30] deleted', get(V('o'), P(30)))
    g += setm(V('o'), P(30), P('plain30')) + label('o[30] plain', get(V('o'), P(30)))
    # 5. __resolve
    g += SV('r', NEW('Object')) + label('r[40] before', get(V('r'), P(40)))
    g += SMEM(V('r'), '__resolve', FN(plus(P('res:'), get(P('arguments') + GETVAR, P(0))) + RET + b'\0'))
    g += label('r[40] resolve', get(V('r'), P(40))) + setm(V('r'), P(41), P('own41')) + label('r[41] own', get(V('r'), P(41)))
    g += delm(V('r'), P('__resolve')) + label('r[40] resolve removed', get(V('r'), P(40)))
    # 6. delete and re-add with indices shifting, then growth
    g += SV('m', NEW('Object')) + loop(1, 10, 60, setm(V('m'), reg(1), plus(reg(1), reg(1))))
    g += SV('sum', P(0)) + loop(1, 10, 60, SV('sum', plus(V('sum'), get(V('m'), reg(1))))) + label('m sum', V('sum'))
    g += loop(1, 10, 21, delm(V('m'), reg(1)))
    g += label('m[30] after deletes', get(V('m'), P(30))) + label('m[21]', get(V('m'), P(21))) + label('m[10] deleted', get(V('m'), P(10)))
    g += SV('sum', P(0)) + loop(1, 21, 60, SV('sum', plus(V('sum'), get(V('m'), reg(1))))) + label('m sum after deletes', V('sum'))
    g += setm(V('m'), P(10), P('new10')) + label('m[10] re-added', get(V('m'), P(10))) + label('m[59]', get(V('m'), P(59)))
    g += loop(1, 100, 400, setm(V('m'), reg(1), reg(1)))
    g += SV('sum', P(0)) + loop(1, 21, 60, SV('sum', plus(V('sum'), get(V('m'), reg(1))))) + loop(1, 100, 400, SV('sum', plus(V('sum'), get(V('m'), reg(1))))) + label('m sum after growth', V('sum'))
    g += label('m[10] after growth', get(V('m'), P(10)))
    g += loop(1, 100, 400, delm(V('m'), reg(1))) + label('m[150] after delete all', get(V('m'), P(150))) + label('m[59] kept', get(V('m'), P(59)))
    # 7. the same keys on several objects, alternating
    g += SV('a', NEW('Object')) + SV('b', NEW('Object')) + loop(1, 10, 30, setm(V('a'), reg(1), P('a')) + setm(V('b'), reg(1), P('b')))
    g += SV('ab', P('')) + loop(1, 10, 30, SV('ab', plus(plus(V('ab'), get(V('a'), reg(1))), get(V('b'), reg(1))))) + label('ab', V('ab'))
    g += setm(V('b'), P(15), P('B')) + label('a[15] b[15]', plus(get(V('a'), P(15)), get(V('b'), P(15))))
    # 8. arrays (shift moves elements to lower indices)
    arr = b''.join(P(f'e{i}') for i in reversed(range(20))) + P(20) + INITARR
    g += SV('arr', arr) + label('arr[12]', get(V('arr'), P(12))) + label('arr[19]', get(V('arr'), P(19)))
    g += CALL(V('arr'), 'shift') + POP + label('arr[12] after shift', get(V('arr'), P(12))) + label('arr[19] after shift', get(V('arr'), P(19)))
    g += setm(V('arr'), P(25), P('e25')) + label('arr[25]', get(V('arr'), P(25))) + label('arr.length', M(V('arr'), 'length'))
    g += CALL(V('arr'), 'unshift', P('first')) + POP + label('arr[12] after unshift', get(V('arr'), P(12)))
    # 9. a movie clip, a native object, a string primitive
    g += setm(V('_root'), P(14), P('clip14')) + label('_root[14]', get(V('_root'), P(14))) + label('_root[15]', get(V('_root'), P(15)))
    g += label('Math[14]', get(V('Math'), P(14))) + label('"abcdefghijklmnop"[12]', get(P('abcdefghijklmnop'), P(12)))
    # 10. many objects with the same two keys (slot sharing between maps)
    g += SV('objs', NEW('Array')) + loop(1, 0, 40, setm(V('objs'), reg(1), NEW('Object')) + setm(get(V('objs'), reg(1)), P(14), reg(1)) + setm(get(V('objs'), reg(1)), P(15), plus(reg(1), P(100))))
    g += SV('tot', P(0)) + loop(1, 0, 40, SV('tot', plus(plus(V('tot'), get(get(V('objs'), reg(1)), P(14))), get(get(V('objs'), reg(1)), P(15)))))
    g += label('objs total', V('tot'))
    g += loop(1, 0, 40, delm(get(V('objs'), reg(1)), P(14)))
    g += SV('tot', P(0)) + loop(1, 0, 40, SV('tot', plus(V('tot'), get(get(V('objs'), reg(1)), P(15))))) + label('objs total after delete', V('tot'))
    g += label('objs[3][14] deleted', get(get(V('objs'), P(3)), P(14)))
    g += TR('END numkeys_m72')
    tags = s.tag(9, b'\xff\xff\xff') + s.tag(12, g + A(0x07) + b'\0') + s.tag(1, b'')
    out = H / 'tests/m72' / f'numkeys_m72_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


for v in (5, 6, 8):
    build(v)
