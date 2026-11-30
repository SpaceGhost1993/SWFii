"""Mission 63: original CC0 AVM1 probes for the two M63 changes. Like the earlier probes they do not assert what Flash
does: they trace behaviour, and the regression compares frozen M62 with M63 (and M63 with WIIFLASH_M63_OFF).
Writes games/getmember_m63_v6.swf, getmember_m63_v8.swf (number names, undefined/null reads) and
games/scope_m63_v6.swf, scope_m63_v8.swf (kept local scopes: recursion, arguments, this, throw, closures, path reads,
and a DefineLocal hidden inside a Push payload - reached by a jump, invisible to the static body scan - which the
runtime guard must catch)."""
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
POP, RET, GM, ADD2 = A(0x17), A(0x3e), A(0x4e), A(0x47)


def trace(v): return v + A(0x26)
def string(v): return v + A(0x4b)
def plus(a, b): return a + b + ADD2
def label(text, v): return trace(plus(P(text + ':'), string(v)))
def typeof(v): return v + A(0x44)
def callf(n, *args): return b''.join(reversed(args)) + P(len(args), n) + A(0x3d)
def num(v):
    """Push one double (SWF stores the two 32-bit halves swapped)."""
    b = struct.pack('<d', v)
    return A(0x96, b'\6' + b[4:] + b[:4])
def reg(r): return A(0x96, b'\4' + bytes([r]))
def store(r): return A(0x87, bytes([r]))
def get(o, k): return o + k + GM
def setm(o, k, v): return o + k + v + A(0x4f)


def fn2(name, params, regs, flags, code):
    """DefineFunction2: params = [(register, name)], flags = the 16-bit preload/suppress flags."""
    head = (name.encode() + b'\0' + struct.pack('<HBH', len(params), regs, flags)
            + b''.join(bytes([r]) + n.encode() + b'\0' for r, n in params) + struct.pack('<H', len(code)))
    return A(0x8e, head) + code


def jump(offset): return A(0x99, struct.pack('<h', offset))
def if_(offset): return A(0x9d, struct.pack('<h', offset))


def emit(name, version, body):
    tags = s.tag(9, b'\xff\xff\xff') + s.tag(12, body + A(0x07) + b'\0') + s.tag(1, b'')
    out = H / 'games' / f'{name}.swf'
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


# ---- GetMember with number names; reads on undefined/null ----
g = TR('START getmember_m63')
g += SV('o', NEW('Object'))
for k, v in [('12', 'a12'), ('-3', 'aneg3'), ('2147483647', 'amax'), ('-2147483648', 'amin'), ('10000000000', 'a1e10'),
             ('12.5', 'a12.5'), ('NaN', 'anan'), ('0', 'a0'), ('5', 'a5'), ('100', 'a100'), ('Infinity', 'ainf')]:
    g += setm(V('o'), P(k), P(v))
for text, key in [('o[12]', P(12)), ('o[-3]', P(-3)), ('o[max]', P(2147483647)), ('o[min]', P(-2147483648)),
                  ('o[1e10]', num(1e10)), ('o[12.5]', num(12.5)), ('o[NaN]', num(float('nan'))), ('o[0]', P(0)),
                  ('o[-0]', num(-0.0)), ('o[5]', P(5)), ('o[100.0]', num(100.0)), ('o[13]', P(13)),
                  ('o[Inf]', num(float('inf'))), ('o[2^31]', num(2147483648.0)), ('o[-2^31-1]', num(-2147483649.0))]:
    g += label(text, get(V('o'), key))
# prototype chain
g += SV('p', NEW('Object')) + setm(V('p'), P('15'), P('proto15')) + SV('c', NEW('Object')) + SMEM(V('c'), '__proto__', V('p'))
g += label('c[15]', get(V('c'), P(15))) + label('c[16]', get(V('c'), P(16)))
g += setm(V('c'), P('15'), P('own15')) + label('c[15] own', get(V('c'), P(15)))
# getter made with addProperty
getter = FN(TR('getter 20 runs') + P('got20') + RET + b'\0')
g += SV('o2', NEW('Object')) + CALL(V('o2'), 'addProperty', P('20'), getter, P(None)) + POP
g += label('o2[20]', get(V('o2'), P(20))) + label('o2[21]', get(V('o2'), P(21)))
# __resolve, own and through the prototype
resolver = FN(plus(P('res:'), get(V('arguments'), P(0))) + RET + b'\0')
g += SV('o3', NEW('Object')) + SMEM(V('o3'), '__resolve', resolver)
g += label('o3[99]', get(V('o3'), P(99))) + label('o3[-7]', get(V('o3'), P(-7))) + label('o3.x', get(V('o3'), P('x')))
g += SV('o4', NEW('Object')) + SMEM(V('o4'), '__proto__', V('o3')) + label('o4[55]', get(V('o4'), P(55)))
g += SMEM(V('o3'), '55', P('own55')) + label('o4[55] after', get(V('o4'), P(55)))
# arrays
g += SV('a', NEW('Array')) + setm(V('a'), P(10), P('ten')) + setm(V('a'), P(-1), P('neg'))
g += label('a[10]', get(V('a'), P(10))) + label('a[-1]', get(V('a'), P(-1))) + label('a.length', M(V('a'), 'length'))
g += label('a[11]', get(V('a'), P(11)))
# nested grid like Line Rider: g[x][y].s
g += SV('grid', NEW('Object')) + setm(V('grid'), P(-12), NEW('Object')) + setm(get(V('grid'), P(-12)), P(40), NEW('Object'))
g += SMEM(get(get(V('grid'), P(-12)), P(40)), 's', P('cell'))
g += label('grid[-12][40].s', M(get(get(V('grid'), P(-12)), P(40)), 's'))
g += label('grid[-13][40].s', M(get(get(V('grid'), P(-13)), P(40)), 's'))
g += label('grid[-12][41].s', M(get(get(V('grid'), P(-12)), P(41)), 's'))
# clips: numeric child names
g += CALL(V('_root'), 'createEmptyMovieClip', P('33'), P(5)) + POP
g += label('typeof _root[33]', typeof(get(V('_root'), P(33)))) + label('typeof _root[34]', typeof(get(V('_root'), P(34))))
g += SV('rootobj', V('_root')) + label('_root[33]._name', M(get(V('rootobj'), P(33)), '_name'))
# undefined / null
UNDEF, NULL = A(0x96, b'\3'), P(None)                  # Push type 3 = undefined, type 2 = null
g += label('undefined[12]', get(UNDEF, P(12))) + label('null.x', get(NULL, P('x')))
g += label('undefined.y', get(UNDEF, P('y'))) + label('null[12]', get(NULL, P(12)))
g += SV('k', NEW('Object')) + SMEM(V('k'), 'toString', FN(TR('k.toString runs') + P('q') + RET + b'\0'))
g += label('undefined[k]', get(UNDEF, V('k')))
g += label('null[k]', get(NULL, V('k')))
# boxed primitives
g += label('(5)[12]', get(P(5), P(12))) + label('"abc".length', get(P('abc'), P('length')))
g += label('true[12]', get(P(True), P(12)))
# Number.prototype with a numeric key
g += setm(M(V('Number'), 'prototype'), P('77'), P('np77')) + label('(5)[77]', get(P(5), P(77)))
g += TR('END getmember_m63')

# ---- kept local scopes ----
z = TR('START scope_m63')
# add(a, b): registers only, suppress this/arguments/super (0x2a)
z += fn2('add', [(1, 'a'), (2, 'b')], 3, 0x2a, reg(1) + reg(2) + ADD2 + RET)
for i in range(3):
    z += label(f'add{i}', callf('add', P(i), P(10)))
# fib(n): recursion through the scope chain
fib = (reg(1) + P(2) + A(0x48) + A(0x12) + if_(len(reg(1) + RET)) + reg(1) + RET
       + callf('fib', reg(1) + P(1) + A(0x0b)) + callf('fib', reg(1) + P(2) + A(0x0b)) + ADD2 + RET)
z += fn2('fib', [(1, 'n')], 2, 0x2a, fib) + label('fib15', callf('fib', P(15))) + label('fib10', callf('fib', P(10)))
# arguments preloaded into a register (0x04 | 0x02 | 0x20)
z += fn2('cnt', [], 2, 0x26, M(reg(1), 'length') + RET)
z += label('cnt3', callf('cnt', P(1), P(2), P(3))) + label('cnt1', callf('cnt', P(9)))
# method with `this` preloaded (0x29), shared by two objects
z += SV('m1', NEW('Object')) + SV('m2', NEW('Object')) + SMEM(V('m1'), 'v', P('one')) + SMEM(V('m2'), 'v', P('two'))
meth = fn2('', [], 2, 0x29, M(reg(1), 'v') + RET)
z += SMEM(V('m1'), 'get', meth) + SMEM(V('m2'), 'get', M(V('m1'), 'get'))
for i in range(2):
    z += label(f'm1.get{i}', CALL(V('m1'), 'get')) + label(f'm2.get{i}', CALL(V('m2'), 'get'))
# path reads inside a kept-scope function
z += SV('pv', P('rootpv'))
z += fn2('paths', [], 1, 0x2a, plus(plus(string(V(':pv')), P('|')), plus(string(V('pv')), plus(P('|'), string(V('_root:pv'))))) + RET)
z += label('paths0', callf('paths')) + label('paths1', callf('paths'))
# throw inside a kept-scope function, caught by the caller, then normal calls
thr_body = reg(1) + if_(len(reg(1) + RET)) + reg(1) + RET
thr_body = reg(1) + A(0x12) + if_(len(P('boom') + A(0x2a))) + P('boom') + A(0x2a) + reg(1) + RET
z += fn2('thr', [(1, 'x')], 2, 0x2a, thr_body)
try_body = callf('thr', P(1)) + POP
catch_body = trace(plus(P('caught:'), reg(3)))
z += A(0x8f, struct.pack('<BHHHB', 0x05, len(try_body), len(catch_body), 0, 3)) + try_body + catch_body
z += label('thr0a', callf('thr', P(0))) + label('thr0b', callf('thr', P(0)))
# closures (not kept: defines a function) still see their own scope
mk_inner = fn2('', [], 1, 0x2a, V('k') + RET)
mk = P('k') + reg(1) + A(0x3c) + mk_inner + RET
z += fn2('mk', [(1, 'kk')], 2, 0x2a, mk)
z += SV('f1', callf('mk', P('kA'))) + SV('f2', callf('mk', P('kB')))
z += label('f1', callf('f1')) + label('f2', callf('f2')) + label('f1 again', callf('f1'))
# hidden DefineLocal: Jump into a Push payload (the static scan sees only Jump + Push)
after = trace(plus(P('hid v after:'), string(V('v')))) + RET
inner_tail = A(0x3c)                                    # DefineLocal
inner_push = P('v', 'set')
# inner = Push 'v','set'; DefineLocal; Jump -> after (skips the rest of the outer Push)
inner_wo_jump = inner_push + inner_tail
outer_pad = b'\x01'                                     # outer payload starts with an (unused) type byte
inner_jump_len = len(jump(0))
inner = inner_wo_jump + jump(0)
outer = A(0x96, outer_pad + inner)
# offsets: from the end of the first Jump to the inner start; from the end of the inner Jump to `after`
first_jump_to_inner = 3 + len(outer_pad)              # skip the outer Push header (op + u16) and the pad
inner_jump_to_after = 0                                 # the inner Jump ends exactly where the outer Push ends
inner = inner_wo_jump + jump(inner_jump_to_after)
outer = A(0x96, outer_pad + inner)
hid = trace(plus(P('hid v before:'), string(V('v')))) + jump(first_jump_to_inner) + outer + after
z += fn2('hid', [], 1, 0x2a, hid)
for i in range(3):
    z += callf('hid') + POP
z += label('_root.v', V('v'))
# a kept-scope function called again after the hidden one
for i in range(2):
    z += label(f'add again{i}', callf('add', P(i), P(100)))
z += TR('END scope_m63')

for v in (6, 8):
    emit(f'getmember_m63_v{v}', v, g)
    emit(f'scope_m63_v{v}', v, z)
