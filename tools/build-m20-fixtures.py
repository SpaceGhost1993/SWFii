"""Original CC0 AVM1 fixtures for Mission 20: MovieClip child-name lookup semantics. Probes record
behaviour; the comparison is against the frozen M19 build. Lists are large enough for any filter
threshold, and every mutation is followed by repeated lookups in the same frame, so anything
remembered before the mutation would show."""
from pathlib import Path
import struct, sys
H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
src = (H / 'tools/build-m19-fixtures.py').read_text(encoding='utf8')
exec(src[:src.index('for version in [5, 6, 7, 8]:')].replace("Path(__file__).resolve().parents[1]", repr(str(H)) + ' and Path(' + repr(str(H)) + ')'))
SIZES = {'big': 40, 'small': 3}


def make(v, parent, prefix, count, base):
    """count children prefix0.. on parent, each with an id property."""
    c = b''
    for i in range(count):
        n = f'{prefix}{i}'
        c += SV('tmp', child_of(v, parent, n, base + i)) + SMEM(V('tmp'), 'id', P(n))
    return c


def show(text, o, n):
    """What a lookup through GetMember finds, and which clip it is."""
    got = M(o, n)
    return trace(plus(plus(plus(P(text + ' ' + n + ': '), typeof(got)), P(' ')), string(M(got, 'id'))))


def var(text, path):
    """What GetVariable finds for a name or path, from the current scope."""
    return trace(plus(plus(plus(P(text + ' var ' + path + ': '), typeof(V(path))), P(' ')), string(V(path))))


def with_(o, block):
    return o + A(0x94, struct.pack('<H', len(block))) + block


def twice(text, o, n):
    return show(text, o, n) + show(text + ' again', o, n)


def lists(v, p, kind):
    """All dynamic mutation probes against one parent. `first`..: children made by make()."""
    a, b, c, d = 'c0', 'c1', 'c2', f'c{SIZES[kind] - 1}'
    t = TR(f'--- {kind} list, v{v}')
    get = lambda n: M(p, n)
    # Hits, misses, case
    t += twice('hit', p, a) + twice('hit last', p, d) + twice('miss', p, 'nothing') + twice('miss near', p, 'c999') + twice('miss empty', p, '')
    t += twice('case', p, a.upper()) + twice('case2', p, 'C1') + twice('builtin', p, 'Math') + twice('magic', p, '_x') + twice('magic2', p, '_parent') + twice('magic3', p, '_ROOT')
    # Rename, immediately visible, old name gone; the miss first, so a remembered miss would show
    t += twice('before rename', p, 'renamed1') + SMEM(get(a), '_name', P('renamed1')) + twice('after rename new', p, 'renamed1') + twice('after rename old', p, a)
    t += SMEM(get('renamed1'), '_name', P(a)) + twice('rename back old', p, a) + twice('rename back new', p, 'renamed1')
    # Rename through a held reference; unusual names
    t += SV('held', get(b)) + twice('pre held', p, 'zz') + SMEM(V('held'), '_name', P('zz')) + twice('held rename', p, 'zz') + twice('held rename old', p, b)
    for name in ['', 'a.b', 'a/b', '_x', 'Math', 'onEnterFrame', 'ZZ', 'zZ', 'Été', 'éTÉ', 'λ1', 'a' * 300]:
        t += twice('pre odd', p, name) + SMEM(V('held'), '_name', P(name)) + twice('odd', p, name) + twice('odd upper', p, name.upper()) + twice('odd lower', p, name.lower())
    t += SMEM(V('held'), '_name', P(b)) + twice('restored', p, b)
    # Rename to a number and to undefined
    t += SMEM(V('held'), '_name', P(77)) + twice('number name', p, '77') + SMEM(V('held'), '_name', P(None)) + twice('null name', p, 'null') + twice('null name2', p, 'undefined') + SMEM(V('held'), '_name', P(b))
    # Duplicates: which wins, before and after swaps and removals
    t += SV('dupA', get(a)) + SV('dupB', get(c)) + twice('pre dup', p, 'dup') + SMEM(V('dupB'), '_name', P('dup')) + twice('one dup', p, 'dup') + SMEM(V('dupA'), '_name', P('dup')) + twice('two dup', p, 'dup')
    t += CALL(V('dupA'), 'swapDepths', V('dupB')) + POP + twice('dup after clip swap', p, 'dup')
    t += CALL(V('dupA'), 'swapDepths', P(9000)) + POP + twice('dup after depth move', p, 'dup') + CALL(V('dupA'), 'swapDepths', P(-5)) + POP + twice('dup at negative depth', p, 'dup')
    t += SMEM(V('dupA'), '_name', P('other')) + twice('dup released', p, 'dup') + twice('dup released other', p, 'other') + SMEM(V('dupA'), '_name', P(a)) + SMEM(V('dupB'), '_name', P(c))
    # Remove and recreate, same name, with a held reference; a miss between
    t += SV('old', get(c)) + CALL(V('old'), 'removeMovieClip') + POP + twice('removed', p, c) + show('removed held', V('old'), 'id') + var('removed held', 'old')
    t += SV('tmp', child_of(v, p, c, 500)) + SMEM(V('tmp'), 'id', P('recreated')) + twice('recreated', p, c) + trace(string(M(V('old'), 'id')))
    # Replacement at the same depth
    t += SV('tmp', child_of(v, p, 'replaceMe', 501)) + SMEM(V('tmp'), 'id', P('first')) + twice('placed', p, 'replaceMe')
    t += SV('tmp', child_of(v, p, 'replacer', 501)) + SMEM(V('tmp'), 'id', P('second')) + twice('replaced old name', p, 'replaceMe') + twice('replaced new name', p, 'replacer')
    # Depth swap then lookup, and duplicate clone
    t += CALL(get(d), 'swapDepths', get(a)) + POP + twice('after swap', p, d) + twice('after swap', p, a)
    if v >= 6:
        t += SV('dupe', CALL(get(a), 'duplicateMovieClip', P('cloned'), P(502))) + SMEM(V('dupe'), 'id', P('clone')) + twice('clone', p, 'cloned')
        t += CALL(V('dupe'), 'removeMovieClip') + POP + twice('clone gone', p, 'cloned')
    # Own property, child and prototype of the same name: GetMember and GetVariable differ
    t += twice('pre shadow', p, 'shade') + SMEM(p, 'shade', P('own')) + trace(plus(P('own value '), string(get('shade'))))
    t += SV('tmp', child_of(v, p, 'shade', 503)) + SMEM(V('tmp'), 'id', P('shadeChild')) + trace(plus(P('own vs child '), string(get('shade')))) + show('shade clip', p, 'shade')
    t += delete(p, 'shade') + trace(plus(P('after delete '), string(get('shade')))) + show('shade clip after delete', p, 'shade')
    t += SMEM(M(M(V('MovieClip'), 'prototype'), '__proto__'), 'protoName', P('objproto')) + SMEM(M(V('MovieClip'), 'prototype'), 'protoName', P('proto'))
    t += trace(plus(P('proto only '), string(get('protoName'))))
    t += SV('tmp', child_of(v, p, 'protoName', 504)) + SMEM(V('tmp'), 'id', P('protoChild')) + trace(plus(P('proto vs child '), string(get('protoName')))) + show('proto clip', p, 'protoName')
    t += delete(M(V('MovieClip'), 'prototype'), 'protoName') + trace(plus(P('proto deleted '), string(get('protoName'))))
    t += CALL(get('protoName'), 'removeMovieClip') + POP + trace(plus(P('all gone '), string(get('protoName')))) + delete(M(M(V('MovieClip'), 'prototype'), '__proto__'), 'protoName')
    t += SV('protoBox', NEW('Object')) + SMEM(V('protoBox'), 'viaBox', P('boxed')) + SMEM(V('protoBox'), a, P('box shadow')) + SMEM(p, '__proto__', V('protoBox'))
    t += trace(plus(P('swapped proto '), string(get('viaBox')))) + show('swapped proto child', p, a) + SMEM(p, '__proto__', M(V('MovieClip'), 'prototype'))
    # Scope: with, function and SetVariable on an absent name
    w = var('with', a) + var('with', 'nothing') + var('with', 'Math') + var('with', '_parent') + P('madeInWith') + P(1) + A(0x1d) + var('with', 'madeInWith')
    t += with_(p, w) + trace(plus(P('made on target '), typeof(get('madeInWith'))))
    w2 = SMEM(p, 'scopeVar', P('own')) + b''
    t += w2 + with_(p, var('with own', 'scopeVar') + P('scopeVar') + P('changed') + A(0x1d) + var('with own', 'scopeVar')) + delete(p, 'scopeVar')
    f = trace(plus(P('in function '), typeof(M(V('this'), a)))) + trace(plus(P('this miss '), typeof(M(V('this'), 'nothing')))) + trace(plus(P('this var '), typeof(V(a)))) + trace(plus(P('math '), typeof(V('Math')))) + RET
    t += SMEM(p, 'probeFn', FN(f)) + CALL(p, 'probeFn') + POP + delete(p, 'probeFn')
    # Enumeration includes children in order
    t += keys(p, 'keys')
    return t


def dynamic(v):
    c = TR(f'START children v{v}') + SV('template_ready', P(1))
    # Big and small lists under a script-created parent; on v5 a single list under _root.
    if v >= 6:
        c += SV('big', frag(v, 'bigParent', 100)) + make(v, V('big'), 'c', SIZES['big'], 1)
        c += SV('small', frag(v, 'smallParent', 101)) + make(v, V('small'), 'c', SIZES['small'], 1)
        c += lists(v, V('big'), 'big') + lists(v, V('small'), 'small')
        # Grow a small list past any threshold, then shrink it, checking misses and hits along the way
        c += SV('grow', frag(v, 'growParent', 102))
        for i in range(44):
            n = f'g{i}'
            c += twice('pre grow', V('grow'), n) + SV('tmp', child_of(v, V('grow'), n, i + 1)) + SMEM(V('tmp'), 'id', P(n)) + twice('grown', V('grow'), n) + twice('earlier', V('grow'), 'g0')
        for i in range(44):
            n = f'g{i}'
            c += CALL(M(V('grow'), n), 'removeMovieClip') + POP + twice('shrunk', V('grow'), n)
        # Nested lookups and paths; a rename of a middle level
        c += SV('outer', frag(v, 'outer', 103)) + SV('mid', child_of(v, V('outer'), 'mid', 1)) + SV('inner', child_of(v, V('mid'), 'inner', 1)) + SMEM(V('inner'), 'id', P('innerId'))
        c += make(v, V('outer'), 'o', 40, 10) + make(v, V('mid'), 'm', 40, 60)
        for path in ['outer.mid.inner', 'outer/mid/inner', '/outer/mid/inner', '_root.outer.mid.inner', 'outer:mid', 'outer.nope.inner', 'outer.mid.nope', '_level0.outer.mid']:
            c += var('path', path)
        c += SMEM(V('mid'), '_name', P('mid2'))
        for path in ['outer.mid.inner', 'outer.mid2.inner', 'outer/mid2/inner']:
            c += var('renamed path', path)
        c += SMEM(V('mid'), '_name', P('mid'))
        # Reparenting is not offered to AVM1 scripts; recreating under another parent is the equivalent.
        c += SV('moved', child_of(v, V('outer'), 'movable', 90)) + SMEM(V('moved'), 'id', P('in outer')) + show('a', V('outer'), 'movable') + show('a', V('mid'), 'movable')
        c += CALL(V('moved'), 'removeMovieClip') + POP + SV('moved', child_of(v, V('mid'), 'movable', 90)) + SMEM(V('moved'), 'id', P('in mid')) + show('b', V('outer'), 'movable') + show('b', V('mid'), 'movable')
        # Delayed removal: onUnload keeps the clip until later, using the pending-removal path
        c += SV('wait', child_of(v, V('big'), 'waiter', 600)) + SMEM(V('wait'), 'id', P('waiter')) + SMEM(V('wait'), 'onUnload', FN(TR('waiter unload') + RET))
        c += SV('wait2', child_of(v, V('big'), 'waiter2', 601)) + SMEM(V('wait2'), 'id', P('waiter2'))
        c += twice('pre pending', V('big'), 'waiter') + CALL(V('wait'), 'removeMovieClip') + POP + twice('pending', V('big'), 'waiter') + twice('pending other', V('big'), 'waiter2') + twice('pending miss', V('big'), 'absent') + twice('pending hit', V('big'), 'c5')
        c += SV('tmp', child_of(v, V('big'), 'waiter', 602)) + SMEM(V('tmp'), 'id', P('waiterNew')) + twice('pending recreated', V('big'), 'waiter')
        # unloadMovie then lookups; the clip remains while its children go
        c += SV('unl', frag(v, 'unlParent', 104)) + make(v, V('unl'), 'u', 40, 1) + twice('pre unload', V('unl'), 'u3') + CALL(V('unl'), 'unloadMovie') + POP + twice('post unload', V('unl'), 'u3') + var('post unload', 'unlParent')
    else:
        c += make(v, V('_root'), 'c', SIZES['big'], 1) + lists(v, V('_root'), 'big')
    return c


def next_frame_checks(v):
    c = TR('NEXT FRAME')
    if v >= 6:
        c += twice('next', V('big'), 'waiter') + twice('next', V('big'), 'waiter2') + twice('next', V('big'), 'absent') + twice('next', V('unl'), 'u3') + var('next', 'unlParent') + keys(V('big'), 'next keys')
    else:
        c += twice('next', V('_root'), 'c5') + twice('next', V('_root'), 'absent')
    return c + TR('END') + A(0x07)


def write_dynamic(v):
    sprite = (s.tag(39, struct.pack('<HH', 1, 1) + s.tag(1, b'') + s.tag(0, b'')) + s.place(1, char=1, name='template')) if v == 5 else b''
    tags = s.tag(9, b'\x20\x30\x40') + sprite + s.tag(12, dynamic(v) + b'\0') + s.tag(1, b'') + s.tag(12, TR('SECOND FRAME') + b'\0') + s.tag(1, b'') + s.tag(12, next_frame_checks(v) + b'\0') + s.tag(1, b'')
    (H / 'games' / f'children_m20_v{v}.swf').write_bytes(s.swf(v, 640, 480, 40, 3, tags))


def write_timeline(v):
    """Children placed and removed by the timeline; rewinding with gotoAndStop; script renames in between."""
    sprite = s.tag(39, struct.pack('<HH', 1, 1) + s.tag(1, b'') + s.tag(0, b''))
    sprite2 = s.tag(39, struct.pack('<HH', 2, 1) + s.tag(1, b'') + s.tag(0, b''))
    root = V('_root')
    remove = lambda d: s.tag(28, struct.pack('<H', d))
    names = ['t0', 't3', 't5', 't11', 'tNew', 'tLate', 'scripted', 'absent', 'T0']
    check = lambda label: b''.join(twice(label, root, n) for n in names) + b''.join(var(label, n) for n in ['t0', 'absent']) + keys(root, label + ' keys')
    ids = lambda: b''.join(SMEM(M(root, f't{i}'), 'id', P(f't{i} placed')) for i in range(40))
    tags = s.tag(9, b'\x20\x30\x40') + sprite + sprite2
    # Frame 1: twelve named children
    for i in range(40):
        tags += s.place(i + 1, char=1, name=f't{i}')
    tags += s.tag(12, TR(f'START timeline v{v}') + SV('passes', P(0)) + ids() + check('frame1') + b'\0') + s.tag(1, b'')
    # Frame 2: one removed; a new child with the same name elsewhere; one renamed by script
    tags += remove(4) + s.place(30, char=1, name='t3')
    tags += s.tag(12, SMEM(M(root, 't3'), 'id', P('t3 again')) + check('frame2 before rename') + SMEM(M(root, 't5'), '_name', P('scripted')) + check('frame2 after rename') + b'\0') + s.tag(1, b'')
    # Frame 3: replacement at the same depth with a different character and name; another removed
    tags += remove(1) + s.place(1, char=2, name='tNew') + s.place(31, char=1, name='tLate')
    tags += s.tag(12, SMEM(M(root, 'tNew'), 'id', P('tNew placed')) + SMEM(M(root, 'tLate'), 'id', P('tLate placed')) + check('frame3') + b'\0') + s.tag(1, b'')
    # Frame 4: rewind once, then forward again, then stop
    script = check('frame4') + SV('passes', V('passes') + P(1) + A(0x47))
    jump = A(0x81, struct.pack('<H', 0))  # GotoFrame 0
    body = jump + A(0x07)
    skip = TR('rewinding') + body
    tags += s.tag(12, script + V('passes') + P(2) + A(0x48) + A(0x12) + A(0x9d, struct.pack('<h', len(skip))) + skip + TR('END') + A(0x07) + b'\0') + s.tag(1, b'')
    (H / 'games' / f'children_timeline_m20_v{v}.swf').write_bytes(s.swf(v, 640, 480, 40, 4, tags))


for version in [5, 6, 7, 8]:
    write_dynamic(version)
    write_timeline(version)
print('children fixtures built')
