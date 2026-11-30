"""Original CC0 AVM1 fixtures for Mission 19: benchmarks and semantic probes. The probes do not
assert what Flash does; they record behaviour, and the regression compares M18 with M19."""
from pathlib import Path
import struct
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
source = (H / 'tools/build-avm1-workloads.py').read_text()
exec(source[:source.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, FN, TR, EMIT = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'FN', 'TR', 'EMIT']]
POP = A(0x17)
RET = A(0x3e)


def trace(v): return v + A(0x26)
def string(v): return v + A(0x4b)
def plus(a, b): return a + b + A(0x47)
def eq(a, b): return a + b + A(0x49)
def label(text, v): return trace(plus(P(text + ':'), string(v)))
def delete(o, n): return o + P(n) + A(0x3a) + POP
def typeof(v): return v + A(0x44)


def keys(o, name):
    """Trace enumeration order: for (k in o) s = s + k + ','."""
    get_k = A(0x96, b'\x04\x00')
    tail = SV('_s', plus(plus(V('_s'), get_k), P(',')))
    head = A(0x87, b'\x00') + P(None) + A(0x49)
    jump_back = lambda dist: A(0x99, struct.pack('<h', -dist))
    skip = A(0x9d, struct.pack('<h', len(tail) + 5))
    loop = head + skip + tail
    loop += jump_back(len(loop) + 5)
    return SV('_s', P('')) + o + A(0x55) + loop + POP * 0 + trace(plus(P(name + ':'), V('_s')))


def frag(version, name, depth):
    """A new clip in `name`, on any version. Version 5 duplicates the `template` clip."""
    if version == 5:
        return CALL(V('template'), 'duplicateMovieClip', P(name), P(depth)) + POP + M(V('_root'), name)
    return CALL(V('_root'), 'createEmptyMovieClip', P(name), P(depth))


def child_of(version, parent, name, depth):
    if version == 5:
        return CALL(V('template'), 'duplicateMovieClip', P(name), P(depth)) + POP + M(V('_root'), name)
    return CALL(parent, 'createEmptyMovieClip', P(name), P(depth))


def clip_refs(v):
    c = TR('--- clip references v' + str(v))
    c += SV('c', frag(v, 'first', 10)) + SV('r1', V('c')) + SV('r2', V('c'))
    c += label('same', eq(V('r1'), V('r2'))) + label('path', V('r1'))
    c += SMEM(V('c'), '_name', P('renamed')) + label('after rename held', V('r1')) + label('after rename push', V('c')) + label('held==push', eq(V('r1'), V('c')))
    c += SMEM(V('c'), '_name', P('first')) + label('rename back held', V('r1')) + label('rename back push', V('c')) + label('held2==push', eq(V('r2'), V('c')))
    c += SMEM(V('c'), '_name', P('a.b')) + label('dotted', V('c')) + label('dotted held', V('r1'))
    c += SMEM(V('c'), '_name', P('')) + label('empty name', V('c')) + label('empty held', V('r2'))
    c += SMEM(V('c'), '_name', P('first'))
    c += SV('obj', NEW('Object')) + SMEM(V('obj'), 'held', V('c')) + label('in object', M(V('obj'), 'held'))
    if v >= 6:
        c += SV('parent', frag(v, 'parentClip', 20)) + SV('kid', child_of(v, V('parent'), 'kid', 1)) + SV('capKid', V('kid'))
        c += label('nested', V('kid')) + SMEM(V('parent'), '_name', P('parent2'))
        c += label('ancestor renamed held', V('capKid')) + label('ancestor renamed push', V('kid')) + label('held==push', eq(V('capKid'), V('kid')))
        c += SV('grand', child_of(v, V('kid'), 'grand', 1)) + SV('capGrand', V('grand')) + SMEM(V('kid'), '_name', P('kid2'))
        c += label('grand held', V('capGrand')) + label('grand push', V('grand'))
        c += SMEM(V('parent'), '_name', P('parentClip')) + SMEM(V('kid'), '_name', P('kid')) + label('all back', V('capGrand'))
        c += CALL(V('kid'), 'swapDepths', P(50)) + POP + label('after swapDepths', V('capKid'))
        c += SV('wide', CALL(V('String'), 'fromCharCode', P(0x3bb), P(49))) + SMEM(V('kid'), '_name', V('wide')) + label('wide', V('kid')) + label('wide held', V('capKid'))
        c += SV('twinA', frag(v, 'twinA', 30)) + SV('twinB', frag(v, 'twinB', 31))
        c += label('different clips', eq(V('twinA'), V('twinB'))) + SMEM(V('twinB'), '_name', P('twinA')) + label('same name eq', eq(V('twinA'), V('twinB'))) + label('twin strict', V('twinA') + V('twinB') + A(0x66))
        c += SMEM(V('twinA'), 'id', P('A')) + SMEM(V('twinB'), 'id', P('B')) + label('twinB resolves', M(V('twinB'), 'id'))
    c += SV('old', V('c')) + SMEM(V('c'), 'marker', P('old'))
    c += CALL(V('c'), 'removeMovieClip') + POP
    c += label('removed held', V('r1')) + label('removed type', typeof(V('r1'))) + label('removed marker', M(V('r1'), 'marker')) + label('removed eq undefined', V('r1') + A(0x96, b'\x03') + A(0x49))
    c += SV('again', frag(v, 'first', 11)) + SMEM(V('again'), 'marker', P('new'))
    c += label('recreated held', V('r1')) + label('recreated marker', M(V('r1'), 'marker')) + label('old marker', M(V('old'), 'marker')) + label('eq new', eq(V('r1'), V('again')))
    c += SV('r3', V('again')) + SMEM(V('again'), '_name', P('moved')) + label('moved r1', V('r1')) + label('moved r3', V('r3')) + label('moved push', V('again'))
    c += SMEM(M(V('_root'), 'moved'), 'seen', P(1)) + label('by path', M(V('r3'), 'seen'))
    # A fresh reference taken after a rename must carry the new path: once the clip is removed, only
    # the stored path decides what the reference resolves to.
    c += SV('pa', frag(v, 'pathA', 40)) + SV('paBefore', M(V('_root'), 'pathA')) + SMEM(V('pa'), '_name', P('pathB'))
    c += SV('paAfter', M(V('_root'), 'pathB')) + label('fresh after rename', V('paAfter')) + CALL(V('paAfter'), 'removeMovieClip') + POP
    c += SV('newA', frag(v, 'pathA', 41)) + SMEM(V('newA'), 'marker', P('in A')) + SV('newB', frag(v, 'pathB', 42)) + SMEM(V('newB'), 'marker', P('in B'))
    c += label('fresh ref marker', M(V('paAfter'), 'marker')) + label('fresh ref path', V('paAfter')) + label('older ref marker', M(V('paBefore'), 'marker')) + label('older ref path', V('paBefore'))
    if v >= 6:
        c += SV('up', frag(v, 'upA', 43)) + SV('down', child_of(v, V('up'), 'down', 1)) + SV('downBefore', M(M(V('_root'), 'upA'), 'down')) + SMEM(V('up'), '_name', P('upB'))
        c += SV('downAfter', M(M(V('_root'), 'upB'), 'down')) + label('fresh after ancestor rename', V('downAfter')) + CALL(V('up'), 'removeMovieClip') + POP
        c += SV('upA2', frag(v, 'upA', 44)) + SMEM(child_of(v, V('upA2'), 'down', 1), 'marker', P('under A')) + SV('upB2', frag(v, 'upB', 45)) + SMEM(child_of(v, V('upB2'), 'down', 1), 'marker', P('under B'))
        c += label('ancestor fresh marker', M(V('downAfter'), 'marker')) + label('ancestor older marker', M(V('downBefore'), 'marker'))
    c += SMEM(V('_root'), 'pass', FN(M(V('arguments'), '0') + RET)) + label('through call', CALL(V('_root'), 'pass', V('r3')))
    c += SV('arr', NEW('Array')) + SMEM(V('arr'), '0', V('again')) + SMEM(V('arr'), '1', V('again')) + label('array eq', eq(M(V('arr'), '0'), M(V('arr'), '1')))
    return c


def array_ops(v):
    c = TR('--- shift v' + str(v))
    fill = lambda name, n: SV(name, NEW('Array')) + b''.join(SMEM(V(name), str(i), P(i * 10)) for i in range(n))
    show = lambda name: label(name, CALL(V(name), 'join', P('|'))) + keys(V(name), name + ' keys') + label(name + ' length', M(V(name), 'length'))
    c += fill('a', 6) + show('a')
    for _ in range(3):
        c += label('shift', CALL(V('a'), 'shift')) + show('a')
    c += CALL(V('a'), 'push', P(1), P(2)) + POP + show('a') + label('shift', CALL(V('a'), 'shift')) + show('a')
    c += SMEM(V('a'), 'extra', P('x')) + show('a') + label('shift', CALL(V('a'), 'shift')) + show('a') + label('extra', M(V('a'), 'extra'))
    c += fill('h', 5) + delete(V('h'), '2') + label('shift hole', CALL(V('h'), 'shift')) + show('h') + label('shift hole', CALL(V('h'), 'shift')) + show('h')
    c += fill('n', 4) + SMEM(V('n'), 'length', P(9)) + label('shift long', CALL(V('n'), 'shift')) + show('n')
    c += fill('t', 4) + SMEM(V('t'), 'length', P(2)) + label('shift short', CALL(V('t'), 'shift')) + show('t')
    c += fill('s', 3) + SMEM(V('s'), 'length', P('3')) + label('shift strlen', CALL(V('s'), 'shift')) + show('s')
    c += fill('f', 4) + SMEM(V('f'), 'length', P(-2)) + label('shift neg', CALL(V('f'), 'shift')) + show('f')
    c += fill('g', 4) + CALL(V('g'), 'shift') + POP + show('g') + CALL(V('g'), 'shift') + POP + show('g')
    # Attributes, getters and hidden versions on one element
    c += fill('p', 4) + V('ASSetPropFlags')[:0] + P(0, 2, '1', 'p') * 0
    c += b''.join([P(0, 6, '1') + V('p') + P(4, 'ASSetPropFlags') + A(0x3d) + POP]) + label('protected shift', CALL(V('p'), 'shift')) + show('p')
    c += fill('d', 4) + P(0, 1, '2') + V('d') + P(4, 'ASSetPropFlags') + A(0x3d) + POP + label('dontenum shift', CALL(V('d'), 'shift')) + show('d')
    c += fill('w', 4) + CALL(V('w'), 'addProperty', P('1'), FN(P('getter') + RET), FN(trace(plus(P('set '), M(V('arguments'), '0'))) + b'\0')) + POP
    c += label('getter shift', CALL(V('w'), 'shift')) + show('w')
    c += fill('z', 4) + CALL(V('z'), 'watch', P('0'), FN(trace(P('watch fired')) + M(V('arguments'), '2') + RET)) + POP + label('watched shift', CALL(V('z'), 'shift')) + show('z')
    c += SV('o', NEW('Object')) + SMEM(V('o'), 'length', P(3)) + SMEM(V('o'), '0', P('x')) + SMEM(V('o'), '1', P('y')) + SMEM(V('o'), '2', P('z'))
    c += label('generic shift', CALL(M(M(V('Array'), 'prototype'), 'shift'), 'call', V('o'))) + keys(V('o'), 'generic keys') + label('generic length', M(V('o'), 'length'))
    c += fill('x', 3) + SMEM(M(V('Array'), 'prototype'), '1', P('fromProto')) + delete(V('x'), '1') + label('proto hole shift', CALL(V('x'), 'shift')) + show('x') + delete(M(V('Array'), 'prototype'), '1')
    c += SV('y', NEW('Array')) + SMEM(V('y'), 'first', P('named')) + SMEM(V('y'), '0', P('zero')) + SMEM(V('y'), 'second', P('named2')) + SMEM(V('y'), '1', P('one')) + SMEM(V('y'), '2', P('two')) + show('y') + label('mixed shift', CALL(V('y'), 'shift')) + show('y') + label('mixed shift', CALL(V('y'), 'shift')) + show('y')
    c += SV('rev', NEW('Array')) + SMEM(V('rev'), '2', P('c')) + SMEM(V('rev'), '1', P('b')) + SMEM(V('rev'), '0', P('a')) + show('rev') + label('reversed keys shift', CALL(V('rev'), 'shift')) + show('rev')
    c += fill('big', 40) + label('big', CALL(V('big'), 'shift')) + label('big2', CALL(V('big'), 'shift')) + show('big')
    c += SV('e', NEW('Array')) + label('empty shift', typeof(CALL(V('e'), 'shift'))) + show('e') + SMEM(V('e'), '0', P(5)) + label('one shift', CALL(V('e'), 'shift')) + show('e') + keys(V('e'), 'one keys')
    c += fill('so', 5) + CALL(V('so'), 'sort') + POP + CALL(V('so'), 'reverse') + POP + label('after sort shift', CALL(V('so'), 'shift')) + show('so')
    c += fill('sp', 6) + CALL(V('sp'), 'splice', P(1), P(2)) + POP + label('after splice shift', CALL(V('sp'), 'shift')) + show('sp') + CALL(V('sp'), 'unshift', P(99)) + POP + label('after unshift', CALL(V('sp'), 'shift')) + show('sp')
    return c


def strings(v):
    c = TR('--- index strings v' + str(v))
    for n in [0, 9, 10, 11, 99, 100, 511, 512, 513, 1000, -1, -10, 2147483647]:
        c += label('n', P(n)) + label('n+x', plus(string(P(n)), P('x'))) + label('n again', P(n))
    c += SV('s15', string(P(15))) + SV('s15b', plus(V('s15'), P('tail'))) + SV('s15c', plus(V('s15'), P('other'))) + label('s15', V('s15')) + label('s15b', V('s15b')) + label('s15c', V('s15c')) + label('fresh 15', string(P(15)))
    c += SV('m', NEW('Object')) + V('m') + string(P(25)) + P('v25') + A(0x4f) + label('index by number', V('m') + P(25) + A(0x4e)) + label('length', M(string(P(123)), 'length')) + label('charAt', CALL(string(P(123)), 'charAt', P(1)))
    c += label('eq', eq(string(P(77)), P('77'))) + label('strict', string(P(77)) + P('77') + A(0x66)) + label('lt', string(P(100)) + string(P(99)) + A(0x48))
    c += keys(V('m'), 'number key')
    return c


def scopes(v):
    c = TR('--- scope v' + str(v))
    c += SV('g', P('timeline')) + SMEM(V('_global') if v >= 6 else V('_root'), 'onlyGlobal', P('global'))
    c += SMEM(V('_root'), 'f', FN(trace(V('g')) + P('g', 'local') + A(0x96, b'') * 0 + P('g') + P('local') + A(0x3c) + trace(V('g')) + P('u') + A(0x41) + label('declared', typeof(V('u'))) + trace(V('onlyGlobal')) + b'\0'))
    c += CALL(V('_root'), 'f') + POP
    w = lambda o, body: o + A(0x94, struct.pack('<H', len(body))) + body
    c += SV('wo', NEW('Object')) + SMEM(V('wo'), 'g', P('with')) + SMEM(V('wo'), 'und', A(0x96, b'\x03')) + SV('und', P('outer'))
    c += w(V('wo'), trace(V('g')) + label('own undefined shadows', typeof(V('und'))) + SV('g', P('written')) + b'')
    c += label('with wrote', M(V('wo'), 'g')) + label('timeline g', V('g'))
    c += SV('ga', NEW('Object')) + CALL(V('ga'), 'addProperty', P('vp'), FN(P('getter value') + RET), FN(trace(P('setter ran')) + b'\0')) + POP + SV('vp', P('outer'))
    c += w(V('ga'), trace(V('vp')) + SV('vp', P('assign')))
    c += SV('pr', NEW('Object')) + SMEM(V('pr'), 'inherited', P('proto')) + SV('ch', NEW('Object')) + SMEM(V('ch'), '__proto__', V('pr'))
    c += SV('inherited', P('outer')) + w(V('ch'), trace(V('inherited')))
    c += SV('hid', NEW('Object')) + SMEM(V('hid'), 'secret', P('hidden')) + P(0, 16384, 'secret') + V('hid') + P(4, 'ASSetPropFlags') + A(0x3d) + POP + SV('secret', P('outer'))
    c += w(V('hid'), label('version hidden', typeof(V('secret'))))
    c += SV('res', NEW('Object')) + SMEM(V('res'), '__resolve', FN(plus(P('resolved '), M(V('arguments'), '0')) + RET)) + w(V('res'), label('resolve', typeof(V('nothingHere')))) + label('direct resolve', M(V('res'), 'nothingHere'))
    c += SV('Case', P('upper')) + label('case', V('case')) + label('CASE', V('CASE')) + SMEM(V('wo'), 'MiXeD', P('m')) + w(V('wo'), label('mixed exact', V('MiXeD')) + label('mixed lower', V('mixed')))
    c += SV('clipS', frag(v, 'scopeClip', 60)) + SMEM(V('clipS'), 'own', P('clipOwn')) + SV('own', P('outer')) + w(V('clipS'), label('clip scope own', V('own')) + label('clip _x', V('_x')) + label('clip _name', V('_name')) + label('no var', typeof(V('absentVar'))))
    if v >= 6:
        c += SV('sub', child_of(v, V('clipS'), 'namedKid', 1)) + w(V('clipS'), label('child by name', V('namedKid')) + label('child wrong case', V('NAMEDKID')))
    c += SMEM(V('clipS'), 'cb', FN(trace(V('own')) + trace(typeof(V('this'))) + b'\0'))
    c += SV('cbRef', M(V('clipS'), 'cb')) + CALL(V('clipS'), 'removeMovieClip') + POP + w(V('clipS'), label('removed scope own', typeof(V('own'))) + label('removed _x', typeof(V('_x'))))
    return c


def protos(v):
    c = TR('--- proto v' + str(v))
    c += SV('b', NEW('Object')) + SMEM(V('b'), 'x', P('fromB')) + SV('o', NEW('Object')) + label('no x', typeof(M(V('o'), 'x'))) + SMEM(V('o'), '__proto__', V('b')) + label('x via proto', M(V('o'), 'x'))
    c += label('delete proto', V('o') + P('__proto__') + A(0x3a)) + label('after delete', typeof(M(V('o'), 'x'))) + label('own proto', typeof(M(V('o'), '__proto__')))
    c += SMEM(V('o'), '__proto__', V('b')) + label('restored', M(V('o'), 'x')) + keys(V('o'), 'keys')
    c += SMEM(V('o'), '__proto__', P(None)) + label('null proto', typeof(M(V('o'), 'x'))) + label('toString', typeof(M(V('o'), 'toString')))
    c += SV('o2', NEW('Object')) + SMEM(V('o2'), '__PROTO__', V('b')) + label('upper proto key', typeof(M(V('o2'), 'x'))) + label('upper read', typeof(M(V('o2'), '__PROTO__'))) + keys(V('o2'), 'upper keys')
    c += SV('o3', P(0, 'Object') + A(0x40)) + delete(V('o3'), '__proto__') + SMEM(V('o3'), 'first', P(1)) + SMEM(V('o3'), '__proto__', V('b')) + label('proto not first', M(V('o3'), 'x')) + keys(V('o3'), 'keys3')
    c += P(0, 0, '__proto__') + V('o3') + P(4, 'ASSetPropFlags') + A(0x3d) + POP + label('flag changed proto', M(V('o3'), 'x'))
    c += SV('Cl', FN(SMEM(V('this'), 'made', P(1)) + b'\0')) + SMEM(M(V('Cl'), 'prototype'), 'm', FN(P('method') + RET)) + SV('inst', P(0, 'Cl') + A(0x40)) + label('class method', CALL(V('inst'), 'm')) + label('instanceof', V('inst') + V('Cl') + A(0x54))
    return c


def malformed(v):
    """If/Jump/StoreRegister with declared lengths the fast path must not handle."""
    c = TR('--- dispatch v' + str(v))
    c += P(1) + A(0x9d, struct.pack('<h', len(TR('not skipped')))) + TR('not skipped') + TR('after if')
    c += P(False) + A(0x9d, struct.pack('<h', 3)) + TR('fall through') + TR('after false if')
    # If with a longer declared length: the reader re-syncs to the declared end.
    c += P(True) + A(0x9d, struct.pack('<hBB', 0, 0, 0)) + TR('long if')
    c += A(0x99, struct.pack('<hBB', 0, 0, 0)) + TR('long jump')
    c += P('r') + A(0x87, b'\x01\x00') + POP + TR('long store')
    c += P('kept') + A(0x87, b'\x03') + POP + trace(A(0x96, b'\x04\x03'))
    t = TR('hop')
    c += A(0x99, struct.pack('<h', len(t))) + t + TR('after hop')
    # Every directly dispatched action, with operands that expose swapped or wrong handlers.
    pairs = [(7, 2), (2, 7), (3, 3), ('10', 9), (9, '10'), ('b', 'a'), ('a', 'b'), ('7', 7), (True, 1), (None, 0)]
    for name, op in [('Add2', 0x47), ('Subtract', 0x0b), ('Multiply', 0x0c), ('Divide', 0x0d), ('Less2', 0x48), ('Equals2', 0x49), ('StrictEquals', 0x66), ('Greater', 0x67)]:
        for a, b in pairs:
            c += label(f'{name} {a!r} {b!r}', P(a) + P(b) + A(op))
    for a in [0, 1, '', 'x', '0', None, True, False, '2.5']:
        c += label(f'Not {a!r}', P(a) + A(0x12)) + label(f'Increment {a!r}', P(a) + A(0x50)) + label(f'Decrement {a!r}', P(a) + A(0x51))
    c += label('PushDuplicate', P(5) + A(0x4c) + A(0x47)) + label('Pop keeps lower', P('lower') + P('upper') + POP)
    c += SV('dv', P(1)) + label('GetVariable', V('dv')) + SV('dv', P(2)) + label('SetVariable', V('dv'))
    c += SV('do', NEW('Object')) + SMEM(V('do'), 'm', P(3)) + label('GetMember', M(V('do'), 'm')) + label('GetMember absent', M(V('do'), 'none'))
    # DefineLocal, DefineLocal2 and Return inside a function; locals must not leak to the timeline.
    body = P('dl') + P('local') + A(0x3c) + P('dl2') + A(0x41) + plus(V('dl'), plus(P('/'), string(V('dl2')))) + RET
    c += SMEM(V('_root'), 'dfn', FN(body)) + label('DefineLocal result', CALL(V('_root'), 'dfn')) + label('local dl leaked', typeof(V('dl'))) + label('local dl2 leaked', typeof(V('dl2')))
    c += P('dl3') + P('timeline') + A(0x3c) + label('DefineLocal on timeline', V('dl3')) + P('dl4') + A(0x41) + label('DefineLocal2 on timeline', typeof(V('dl4')))
    # CallFunction and CallMethod: argument order, and `this`.
    c += SMEM(V('_root'), 'dsub', FN(M(V('arguments'), '0') + M(V('arguments'), '1') + A(0x0b) + RET))
    c += label('CallMethod args', CALL(V('_root'), 'dsub', P(9), P(4)))
    c += label('CallFunction args', P(4) + P(9) + P(2) + P('dsub') + A(0x3d))
    c += label('CallFunction missing', P(0) + P('noSuchFunction') + A(0x3d))
    c += label('CallMethod missing', P(0) + V('do') + P('noSuchMethod') + A(0x52))
    return c


def handlers(version):
    """Clips in a grid, with handler changes per frame; the harness probes the hand cursor."""
    def rect(name, depth, x, y):
        return SV(name, CALL(V('_root'), 'createEmptyMovieClip', P(name), P(depth)))\
            + CALL(V(name), 'beginFill', P(0x3366cc)) + POP\
            + CALL(V(name), 'moveTo', P(0), P(0)) + POP + CALL(V(name), 'lineTo', P(60), P(0)) + POP + CALL(V(name), 'lineTo', P(60), P(60)) + POP + CALL(V(name), 'lineTo', P(0), P(60)) + POP + CALL(V(name), 'endFill') + POP\
            + SMEM(V(name), '_x', P(x)) + SMEM(V(name), '_y', P(y))
    names = ['plain', 'own', 'upper', 'mixed', 'proto', 'mcproto', 'kid', 'enter', 'undef', 'getter', 'deleted', 'swapped', 'hidden', 'renamedkid', 'nullproto', 'later']
    code = b''
    for i, n in enumerate(names):
        code += rect(n, 10 + i, 12 + (i % 8) * 76, 12 + (i // 8) * 90)
    tr = FN(trace(P('event')) + b'\0')
    code += SMEM(V('own'), 'onRelease', tr)
    code += SMEM(V('upper'), 'ONPRESS', tr)
    code += SMEM(V('mixed'), 'oNrOlLoVeR', tr)
    code += SV('pb', NEW('Object')) + SMEM(V('pb'), 'onRollOut', tr) + SMEM(V('proto'), '__proto__', V('pb'))
    code += CALL(V('kid'), 'createEmptyMovieClip', P('onPress'), P(1)) + POP
    code += SMEM(V('enter'), 'onEnterFrame', FN(b'\0')) + SMEM(V('enter'), 'onLoad', tr)
    code += SMEM(V('undef'), 'onDragOver', A(0x96, b'\x03'))
    code += CALL(V('getter'), 'addProperty', P('onDragOut'), FN(P(1) + RET), FN(b'\0')) + POP
    code += SMEM(V('deleted'), 'onReleaseOutside', tr) + delete(V('deleted'), 'onReleaseOutside')
    code += SMEM(V('hidden'), 'onPress', tr) + P(0, 16384, 'onPress') + V('hidden') + P(4, 'ASSetPropFlags') + A(0x3d) + POP
    code += SV('rk', CALL(V('renamedkid'), 'createEmptyMovieClip', P('other'), P(1))) + SMEM(V('nullproto'), '__proto__', P(None))
    frames = [code + TR('phase 1')]
    frames.append(SMEM(M(V('MovieClip'), 'prototype'), 'onRollOver', tr) + TR('phase 2 MovieClip.prototype handler'))
    frames.append(delete(M(V('MovieClip'), 'prototype'), 'onRollOver') + SMEM(V('rk'), '_name', P('onRelease')) + SMEM(V('later'), 'onPress', tr) + SMEM(V('swapped'), '__proto__', V('pb')) + TR('phase 3 rename child and add'))
    frames.append(SMEM(V('rk'), '_name', P('nothing')) + delete(V('later'), 'onPress') + SMEM(V('swapped'), '__proto__', M(V('MovieClip'), 'prototype')) + CALL(M(V('kid'), 'onPress'), 'removeMovieClip') + POP + TR('phase 4 back'))
    tags = s.tag(9, b'\x30\x40\x50')
    for f in frames:
        tags += s.tag(12, f + b'\0') + s.tag(1, b'') + s.tag(1, b'') * 19
    tags += s.tag(12, A(0x07) + b'\0') + s.tag(1, b'')
    (H / 'games' / f'handlers_m19_v{version}.swf').write_bytes(s.swf(version, 640, 480, 40, len(frames) * 20 + 1, tags))


for version in [5, 6, 7, 8]:
    sprite = (s.tag(39, struct.pack('<HH', 1, 1) + s.tag(1, b'') + s.tag(0, b'')) + s.place(1, char=1, name='template')) if version == 5 else b''
    for name, build in [('clips', clip_refs), ('arrays', array_ops), ('strings', strings), ('scopes', scopes), ('protos', protos), ('dispatch', malformed)]:
        tags = s.tag(9, b'\x20\x30\x40') + sprite + s.tag(12, build(version) + b'\0') + s.tag(1, b'')
        tags += s.tag(12, TR('NEXT FRAME') + A(0x07) + b'\0') + s.tag(1, b'')
        (H / 'games' / f'{name}_m19_v{version}.swf').write_bytes(s.swf(version, 640, 480, 40, 2, tags))
for version in [6, 7, 8]:
    handlers(version)

# Benchmarks
clips = lambda n, prefix='c': b''.join(SV(prefix + str(i), CALL(V('_root'), 'createEmptyMovieClip', P(prefix + str(i)), P(100 + i))) for i in range(n))
# Scope: variable at each level of the chain from inside a function, with many sibling clips
setup = clips(40) + SV('atTimeline', P(1)) + SMEM(V('_global'), 'atGlobal', P(2))
inner = (V('atTimeline') + POP + V('atGlobal') + POP + V('Math') + POP) * 40
EMIT('bench_scope_m19', setup + SV('runIt', FN(P('lv', 'lv') * 0 + inner + b'\0')), P(0, 'runIt') + A(0x3d) + POP)
# Function calls, script and native, with arguments
setup = SV('addTwo', FN(M(V('arguments'), '0') + M(V('arguments'), '1') + A(0x47) + RET)) + SV('total', P(0))
EMIT('bench_call_m19', setup, (P(2, 1, 2, 'addTwo') + A(0x3d) + POP + CALL(V('Math'), 'abs', P(-3)) + POP) * 60)
# Arrays: shift plus push on a history buffer, index reads and writes
setup = SV('hist', NEW('Array')) + b''.join(SMEM(V('hist'), str(i), P(i)) for i in range(400)) + SV('w', NEW('Array')) + b''.join(SMEM(V('w'), str(i), P(i)) for i in range(32))
EMIT('bench_array_m19', setup, CALL(V('hist'), 'shift') + POP + CALL(V('hist'), 'push', P(1)) + POP + b''.join(V('w') + P(i) + A(0x4e) + POP + V('w') + P(i) + P(i) + A(0x4f) for i in range(32)) * 4)
# Mouse picking across clips with and without children, no handlers
setup = b''
for i in range(60):
    n = 'b' + str(i)
    setup += SV(n, CALL(V('_root'), 'createEmptyMovieClip', P(n), P(100 + i))) + CALL(V(n), 'beginFill', P(0x888888)) + POP + CALL(V(n), 'moveTo', P(0), P(0)) + POP + CALL(V(n), 'lineTo', P(500), P(0)) + POP + CALL(V(n), 'lineTo', P(500), P(400)) + POP + CALL(V(n), 'lineTo', P(0), P(400)) + POP + CALL(V(n), 'endFill') + POP
    for k in range(3):
        setup += CALL(V(n), 'createEmptyMovieClip', P('k' + str(k)), P(k + 1)) + POP
EMIT('bench_button_m19', setup, b'')
# Clip values passing through the stack, and clip equality
setup = clips(20, 'r') + SV('box', NEW('Object')) + b''.join(SMEM(V('box'), 'r' + str(i), V('r' + str(i))) for i in range(20))
EMIT('bench_refs_m19', setup, b''.join(M(V('box'), 'r' + str(i)) + POP + V('r' + str(i)) + POP + V('r' + str(i)) + V('r' + str((i + 1) % 20)) + A(0x49) + POP for i in range(20)) * 5)
print('fixtures built')
