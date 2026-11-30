r"""Mission 75: original CC0 AVM1 probes for variable and property lookups (traces behaviour; compared frozen M74 vs M75 vs
M75 with WIIFLASH_M75_OFF=1). Writes tests/m75/scope_m75_v4/v5/v6/v8.swf.
Covers (v5, v6, v8): local variables (DefineLocal, function parameters, DefineFunction2 registers), nested functions that
read and write outer locals, shadowing of timeline and _global variables, _global lookups, missing variables (undefined /
typeof), deleted variables (delete name / delete obj.name, then read again), with blocks (reads, writes, new names, nested
with, with on an object whose property is inherited, with on a clip, __resolve on a with object), prototype chains as
scope objects, child clips found by name in the scope chain and shadowed by a variable of the same name, '_' names
(_x, _name, _currentframe, _global, _root, _parent, _level0, this), dot / colon / slash paths (a.b, _root.v, _root:v,
/:v, c1/c2:v, c1.c2.v, slash path to a clip, path to a missing clip), getters and setters made with addProperty on the
timeline, on _global and on a prototype (seen as variables, through SetVariable and through SetMember), a getter that
throws (caught), hasOwnProperty on own / inherited / deleted / case-changed names, names built at run time (new string
objects with the same text), 3000 run-time names with garbage objects in between, case differences (v5/v6 ignore case,
v8 does not), built-in global names (typeof of 24 names; some are hidden from older SWF versions), method calls through
prototypes (this binding), SetTarget2 (tellTarget) followed by plain reads, and a function called after its clip was
removed (frame 2). v4: Flash 4 style get/set variable with ':' and '.' and '/' names and plain names.
"""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
src = (H / 'tools/build-avm1-workloads.py').read_text()
exec(src[:src.index('setup=SV(')], ns)
A, P, V, SV, SMEM, NEW, CALL, TR, M = [ns[n] for n in ['A', 'P', 'V', 'SV', 'SMEM', 'NEW', 'CALL', 'TR', 'M']]
GET, SET, POP, RET, TRACE = A(0x1c), A(0x1d), A(0x17), A(0x3e), A(0x26)
ADD2, LESS2, INC, NOT, THROW, DEFL, DEFL2, GM, SM, TYPEOF, DEL, DEL2, CALLFN, SADD = (
    A(o) for o in (0x47, 0x48, 0x50, 0x12, 0x2a, 0x3c, 0x41, 0x4e, 0x4f, 0x44, 0x3a, 0x3b, 0x3d, 0x21))


def asm(*items):
    pos, labels, out = 0, {}, []
    for it in items:
        if isinstance(it, tuple) and it[0] == 'L':
            labels[it[1]] = pos
        else:
            pos += 5 if isinstance(it, tuple) else len(it)
    pos = 0
    for it in items:
        if isinstance(it, tuple) and it[0] == 'L':
            continue
        if isinstance(it, tuple):
            pos += 5
            out.append(bytes([0x99 if it[0] == 'J' else 0x9d, 2, 0]) + struct.pack('<h', labels[it[1]] - pos))
        else:
            pos += len(it)
            out.append(it)
    return b''.join(out)


def trv(label, value): return P(label + ': ') + value + ADD2 + TRACE
def tr_typeof(label, value): return P(label + ': ') + value + TYPEOF + ADD2 + TRACE
def with_(obj, body): return obj + A(0x94, struct.pack('<H', len(body))) + body
def call(name, *args): return b''.join(reversed(args)) + P(len(args), name) + CALLFN
def fn1(name, params, body):
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return A(0x9b, head + struct.pack('<H', len(body))) + body
def fn2(name, params, regs, body, flags=0):
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + bytes([regs]) + struct.pack('<H', flags)
    head += b''.join(bytes([i + 1]) + p.encode() + b'\0' for i, p in enumerate(params))
    return A(0x8e, head + struct.pack('<H', len(body))) + body
def preg(r): return A(0x96, b'\x04' + bytes([r]))
def try_(body, catch=None, var='e', finally_=None):
    flags = (1 if catch is not None else 0) | (2 if finally_ is not None else 0)
    c, f = catch or b'', finally_ or b''
    return A(0x8f, bytes([flags]) + struct.pack('<HHH', len(body), len(c), len(f)) + var.encode() + b'\0') + body + c + f
def settarget(path): return P(path) + A(0x20)
def deflocal(n, v): return P(n) + v + DEFL


def frame1(version):
    g = TR(f'START scope_m75 v{version}')
    root = V('_root')
    # timeline, _global, shadowing
    g += SV('tv', P('timeline')) + SMEM(V('_global'), 'gv', P('global')) + SMEM(V('_global'), 'tv', P('global-tv'))
    g += trv('tv', V('tv')) + trv('gv', V('gv')) + trv('missing', V('nope')) + tr_typeof('typeof missing', V('nope2'))
    # function locals, parameters, nested closures
    inner = fn1('', [], trv('inner reads a', V('a')) + trv('inner reads tv', V('tv')) + SV('a', P('set-by-inner')) +
                deflocal('b', P('inner-local')) + trv('inner b', V('b')) + RET)
    outer = fn1('outer', ['a'], trv('param a', V('a')) + deflocal('tv', P('local-tv')) + trv('local shadows tv', V('tv')) +
                deflocal('k', inner) + P(0, 'k') + CALLFN + POP +
                trv('a after inner', V('a')) + trv('b outside inner', V('b')) + trv('gv from fn', V('gv')) +
                SV('newname', P('set-in-fn')) + RET)
    g += outer + call('outer', P('arg1')) + POP + trv('tv after', V('tv')) + trv('newname on timeline', V('newname'))
    # registers (DefineFunction2) mixed with scope names
    f2 = fn2('regf', ['p'], 3, trv('reg p', preg(1)) + trv('scope gv', V('gv')) + trv('scope p (not in scope)', V('p')) + RET)
    g += f2 + call('regf', P('rp')) + POP
    # delete
    g += SV('dv', P(5)) + trv('dv', V('dv')) + P('dv') + DEL2 + POP + trv('dv deleted', V('dv'))
    g += SV('o', NEW('Object')) + SMEM(V('o'), 'x', P(1)) + V('o') + P('x') + DEL + POP + trv('o.x deleted', M(V('o'), 'x'))
    # with blocks
    g += SV('wo', NEW('Object')) + SMEM(V('wo'), 'x', P('wo.x')) + SV('x', P('timeline-x'))
    g += with_(V('wo'), trv('with x', V('x')) + trv('with tv', V('tv')) + SV('x', P('with-set-x')) + SV('wnew', P('with-new')) +
               with_(V('o'), trv('nested with x', V('x'))) + deflocal('wl', P('with-local')))
    g += trv('wo.x', M(V('wo'), 'x')) + trv('timeline x', V('x')) + trv('wnew', V('wnew')) + trv('wo.wnew', M(V('wo'), 'wnew'))
    g += trv('wl', V('wl')) + trv('wo.wl', M(V('wo'), 'wl'))
    # prototype chain as scope object
    g += SV('base', NEW('Object')) + SMEM(V('base'), 'pv', P('proto-value')) + SV('kid', NEW('Object'))
    g += SMEM(V('kid'), '__proto__', V('base'))
    g += with_(V('kid'), trv('with inherited pv', V('pv')) + SV('pv', P('kid-own-pv')))
    g += trv('kid.pv', M(V('kid'), 'pv')) + trv('base.pv', M(V('base'), 'pv'))
    # __resolve on a with object
    g += SV('ro', NEW('Object')) + SMEM(V('ro'), '__resolve', fn1('', ['n'], P('resolved:') + V('n') + ADD2 + RET))
    g += with_(V('ro'), trv('with __resolve', V('anything')) + trv('with __resolve gv', V('gv')))
    # child clips in scope, shadowing by a variable
    g += CALL(root, 'createEmptyMovieClip', P('c1'), P(10)) + POP
    g += CALL(V('c1'), 'createEmptyMovieClip', P('c2'), P(1)) + POP
    g += SMEM(V('c1'), 'v', P('c1.v')) + SMEM(M(V('c1'), 'c2'), 'v', P('c2.v'))
    g += trv('c1 by name', V('c1')) + trv('c1._name', M(V('c1'), '_name'))
    g += with_(V('c1'), trv('with c1: c2', V('c2')) + trv('with c1: v', V('v')) + trv('with c1: _name', V('_name')) +
               trv('with c1: tv', V('tv')) + trv('with c1: _x', V('_x')))
    g += SV('c1shadow', P(0)) + CALL(root, 'createEmptyMovieClip', P('cs'), P(11)) + POP + trv('cs clip', V('cs'))
    g += SV('cs', P('var-cs')) + trv('cs after var', V('cs'))
    # '_' names and paths
    for n in ['_x', '_name', '_currentframe', '_root', '_level0', 'this', '_global.gv', '_root.tv', '_root:tv', '/:tv',
              'c1.v', 'c1:v', 'c1/c2:v', 'c1.c2.v', '_root.c1.c2.v', 'c1/c2', '/c1', 'nosuch/clip:v', 'nosuch.v', 'c1.nope',
              '_parent', '_level0:tv', 'C1.V', 'TV', 'Gv']:
        g += trv('get ' + n, V(n))
    for n, v in [('_root.set1', 'a'), ('c1:set2', 'b'), ('c1/c2:set3', 'c'), ('/:set4', 'd'), ('nosuch.set5', 'e')]:
        g += SV(n, P(v))
    g += trv('set1', V('set1')) + trv('c1.set2', M(V('c1'), 'set2')) + trv('c2.set3', M(M(V('c1'), 'c2'), 'set3'))
    g += trv('set4', V('set4')) + trv('set5', V('set5'))
    # getters/setters seen as variables
    getter = fn1('', [], TR('getter runs') + P('got') + RET)
    setter = fn1('', ['v'], TR('setter runs') + trv('setter got', V('v')) + RET)
    g += CALL(root, 'addProperty', P('gp'), getter, setter) + POP + trv('gp', V('gp')) + SV('gp', P('sv')) + trv('gp again', V('gp'))
    g += CALL(V('_global'), 'addProperty', P('ggp'), getter, setter) + POP + trv('ggp', V('ggp')) + SV('ggp', P(1))
    g += fn1('PC', [], b'') + SV('pco', NEW('PC')) + trv('typeof pco', V('pco') + TYPEOF)
    g += CALL(M(V('PC'), 'prototype'), 'addProperty', P('pp'), getter, setter) + POP
    g += trv('pco.pp', M(V('pco'), 'pp')) + SMEM(V('pco'), 'pp', P('m')) + with_(V('pco'), trv('with pp', V('pp')) + SV('pp', P(2)))
    thrower = fn1('', [], P('getter-error') + THROW)
    g += CALL(root, 'addProperty', P('tp'), thrower, P(None)) + POP
    g += try_(trv('tp', V('tp')), TR('caught') + trv('e', V('e')), 'e')
    # hasOwnProperty
    for o, n in [('o', 'x'), ('wo', 'x'), ('kid', 'pv'), ('kid', '__proto__'), ('base', 'pv'), ('wo', 'X'), ('pco', 'pp')]:
        g += trv(f'{o}.hasOwnProperty({n})', CALL(V(o), 'hasOwnProperty', P(n)))
    # names built at run time
    g += SV('dyn', NEW('Object')) + SMEM(V('dyn'), 'name7', P('seven'))
    g += SV('nm', P('na') + P('me7') + ADD2) + trv('dyn[nm]', V('dyn') + V('nm') + GM)
    g += P('dynvar') + P('dyn-value') + SET + trv('dynvar via built name', P('dyn') + P('var') + ADD2 + GET)
    g += SV('i', P(0)) + SV('acc', P(0))
    loop = asm(('L', 'top'), V('i'), P(3000), LESS2, NOT, ('I', 'done'),
               V('dyn') + P('k') + V('i') + ADD2 + V('i') + SM,
               NEW('Object') + POP + NEW('Array') + POP,
               SV('acc', V('acc') + V('dyn') + P('k') + V('i') + ADD2 + GM + ADD2),
               SV('i', V('i') + INC), ('J', 'top'), ('L', 'done'))
    g += loop + trv('acc', V('acc')) + trv('dyn.k2999', M(V('dyn'), 'k2999')) + trv('dyn.K5', M(V('dyn'), 'K5'))
    # case
    g += SV('CaseVar', P('cv')) + trv('casevar', V('casevar')) + trv('CASEVAR', V('CASEVAR')) + trv('CaseVar', V('CaseVar'))
    g += SMEM(V('o'), 'Mixed', P('m')) + trv('o.mixed', M(V('o'), 'mixed')) + trv('o.Mixed', M(V('o'), 'Mixed'))
    # built-in global names
    for n in ['Array', 'Object', 'MovieClip', 'Math', 'String', 'Number', 'Boolean', 'Date', 'XML', 'XMLSocket',
              'LoadVars', 'TextFormat', 'TextField', 'Stage', 'System', 'Key', 'Mouse', 'Sound', 'Color', 'NetStream',
              'MovieClipLoader', 'ASSetPropFlags', 'getTimer', 'escape']:
        g += tr_typeof('typeof ' + n, V(n))
    # method calls through prototypes
    g += SMEM(M(V('PC'), 'prototype'), 'who', fn1('', [], P('who:') + V('this') + P('tag') + GM + ADD2 + RET))
    g += SMEM(V('pco'), 'tag', P('pco-tag')) + trv('pco.who()', CALL(V('pco'), 'who'))
    g += SMEM(V('o'), 'who', M(M(V('PC'), 'prototype'), 'who')) + SMEM(V('o'), 'tag', P('o-tag')) + trv('o.who()', CALL(V('o'), 'who'))
    # tellTarget then plain reads
    g += settarget('c1') + trv('tellTarget c1: v', V('v')) + trv('tellTarget c1: tv', V('tv')) + SV('tt', P('in-c1')) + settarget('')
    g += trv('tt timeline', V('tt')) + trv('c1.tt', M(V('c1'), 'tt'))
    # function defined on a clip that is removed next frame
    g += CALL(root, 'createEmptyMovieClip', P('gone'), P(20)) + POP + SMEM(V('gone'), 'gv2', P('gone-var'))
    g += with_(V('gone'), SV('later', fn1('', [], trv('later reads gv2', V('gv2')) + trv('later reads tv', V('tv')) + RET)))
    g += SMEM(V('gone'), 'later', V('later'))
    g += TR('END frame 1')
    return g


def frame2():
    g = TR('frame 2') + CALL(V('gone'), 'removeMovieClip') + POP + call('later') + POP
    g += CALL(V('gone'), 'later') + POP + trv('gone', V('gone')) + trv('tv', V('tv')) + TR('END scope_m75') + A(0x07)
    return g


def build(version):
    tags = s.tag(9, b'\x30\x40\x50') + s.tag(12, frame1(version) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame2() + b'\0') + s.tag(1, b'')
    out = H / 'tests/m75' / f'scope_m75_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 2, tags))
    print(out, out.stat().st_size)


def build_v4():
    g = TR('START scope_m75 v4') + SV('plain', P('p')) + trv('plain', V('plain')) + SV('a.b', P('dotname'))
    g += trv('a.b', V('a.b')) + trv('missing', V('none')) + SV('/:slashvar', P('s')) + trv('/:slashvar', V('/:slashvar'))
    g += trv('slashvar', V('slashvar')) + trv('_root:plain', V('_root:plain')) + trv('x/y', V('x/y')) + SV('x/y', P('xy'))
    g += trv('x/y after set', V('x/y')) + TR('END scope_m75 v4') + A(0x07)
    tags = s.tag(9, b'\x30\x40\x50') + s.tag(12, g + b'\0') + s.tag(1, b'')
    out = H / 'tests/m75' / 'scope_m75_v4.swf'
    out.write_bytes(s.swf(4, 640, 480, 30, 1, tags))
    print(out, out.stat().st_size)


for v in (5, 6, 8):
    build(v)
build_v4()
