r"""Mission 112: original CC0 AVM1 probes for the lookup cache guards (GetMember / CallMethod answers remembered per
(object, name)). Every read is done several times from the same bytecode site (fills the cache, then hits it) before and
after each change, and traced. Compared frozen M111 vs M112 (default, m112-off, verify, sim). Writes
tests/m112/ic_m112_v6/v7/v8.swf.
Covers: prototype value change (data write), own property added / deleted over a prototype one, prototype property deleted
and re-added, __proto__ replaced (also with a case-changed key), getter installed on a prototype after hits, watch(),
ASSetPropFlags, 3- and 6-level chains with a middle level changed, Object.prototype and MovieClip.prototype additions,
child clips (renamed, removed, replaced at another depth, shadowed by a variable then the variable deleted, swapDepths,
duplicateMovieClip), display properties (_x, case-changed _X), absent names then __resolve added and removed, names built
at run time with garbage between reads (string memory reuse), new objects and prototypes created in a loop with garbage
(object memory reuse), case differences (v6 ignores case, v7/v8 do not), CallMethod with the method replaced on the
prototype / shadowed / prototype swapped, with blocks, and reads through references to clips removed in frame 2.
"""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
src = (H / 'tools/build-m75-fixtures.py').read_text()
ns = {'__file__': str(H / 'tools/build-m75-fixtures.py')}
exec(src[:src.index('def frame1(')], ns)
for k in ['A', 'P', 'V', 'SV', 'SMEM', 'NEW', 'CALL', 'TR', 'M', 'POP', 'RET', 'TRACE', 'ADD2', 'LESS2', 'INC', 'NOT',
          'DEL', 'GM', 'SM', 'MODULO', 'asm', 'trv', 'with_', 'call', 'fn1']:
    if k in ns:
        globals()[k] = ns[k]
MOD = A(0x3f)


def rd3(label, fname, *args):
    """label: three reads from the same function site, joined with '|'."""
    one = call(fname, *args)
    return P(label + ': ') + one + ADD2 + P('|') + ADD2 + one + ADD2 + P('|') + ADD2 + one + ADD2 + TRACE


def getter_fn(name, params, body):
    return fn1(name, params, body)


def frame1(version):
    g = TR(f'START ic_m112 v{version}')
    root = V('_root')
    # read functions: one GetMember / CallMethod site each
    for n in ['p', 'q', 'kid', 'other', 'zz', 'mm', 'Mixed', 'mixed', '_x', '_X', 'nothere', 'deep', 'len']:
        g += fn1('r_' + n, ['o'], V('o') + P(n) + GM + RET)
    g += fn1('c_f', ['o'], CALL(V('o'), 'f') + RET)
    g += fn1('c_mm', ['o'], CALL(V('o'), 'mm') + RET)
    g += fn1('r_dyn', ['o', 'n'], V('o') + V('n') + GM + RET)
    # 1. prototype value / own shadow / delete
    g += SV('P', NEW('Object')) + SMEM(V('P'), 'p', P(1)) + SV('o', NEW('Object')) + SMEM(V('o'), '__proto__', V('P'))
    g += rd3('1 proto p', 'r_p', V('o'))
    g += SMEM(V('P'), 'p', P(2)) + rd3('1 proto data write', 'r_p', V('o'))
    g += SMEM(V('o'), 'p', P(3)) + rd3('1 own shadow', 'r_p', V('o'))
    g += SMEM(V('o'), 'p', P(33)) + rd3('1 own data write', 'r_p', V('o'))
    g += V('o') + P('p') + DEL + POP + rd3('1 own deleted', 'r_p', V('o'))
    g += V('P') + P('p') + DEL + POP + rd3('1 proto deleted', 'r_p', V('o'))
    g += SMEM(V('P'), 'p', P(4)) + rd3('1 proto re-added', 'r_p', V('o'))
    # 2. __proto__ replaced (plain and case-changed key)
    g += SV('Q', NEW('Object')) + SMEM(V('Q'), 'p', P('q-p')) + SMEM(V('o'), '__proto__', V('Q')) + rd3('2 proto swapped', 'r_p', V('o'))
    g += SMEM(V('o'), '__PROTO__', V('P')) + rd3('2 case-changed __PROTO__', 'r_p', V('o'))
    g += SMEM(V('o'), '__proto__', V('P')) + rd3('2 proto back', 'r_p', V('o'))
    # 3. getter installed after hits, then removed
    g += CALL(V('P'), 'addProperty', P('p'), fn1('', [], TR('getter runs') + P('got') + RET), P(None)) + POP
    g += rd3('3 getter on proto', 'r_p', V('o'))
    g += V('P') + P('p') + DEL + POP + rd3('3 getter deleted', 'r_p', V('o'))
    g += SMEM(V('P'), 'p', P(5)) + rd3('3 plain again', 'r_p', V('o'))
    # 4. watch
    g += SMEM(V('o'), 'q', P(1)) + rd3('4 q', 'r_q', V('o'))
    g += CALL(V('o'), 'watch', P('q'), fn1('', ['id', 'ov', 'nv'], P('w:') + V('nv') + ADD2 + RET)) + POP
    g += SMEM(V('o'), 'q', P(2)) + rd3('4 q watched write', 'r_q', V('o'))
    g += CALL(V('o'), 'unwatch', P('q')) + POP + SMEM(V('o'), 'q', P(3)) + rd3('4 q unwatched', 'r_q', V('o'))
    # 5. ASSetPropFlags (read-only, hidden from older versions)
    g += call('ASSetPropFlags', V('P'), P('p'), P(4)) + POP + SMEM(V('P'), 'p', P(6)) + rd3('5 read-only proto p', 'r_p', V('o'))
    g += call('ASSetPropFlags', V('P'), P('p'), P(0), P(7)) + POP + SMEM(V('P'), 'p', P(7)) + rd3('5 flags cleared', 'r_p', V('o'))
    g += call('ASSetPropFlags', V('P'), P('p'), P(8192)) + POP + rd3('5 hidden from v<=6? ', 'r_p', V('o'))
    g += call('ASSetPropFlags', V('P'), P('p'), P(0), P(16383)) + POP + rd3('5 unhidden', 'r_p', V('o'))
    # 6. chains: 3 and 6 levels, middle level changed
    g += SV('c0', NEW('Object')) + SMEM(V('c0'), 'deep', P('c0'))
    for i in range(1, 6):
        g += SV(f'c{i}', NEW('Object')) + SMEM(V(f'c{i}'), '__proto__', V(f'c{i-1}'))
    g += rd3('6 deep from c2', 'r_deep', V('c2')) + rd3('6 deep from c5', 'r_deep', V('c5'))
    g += SMEM(V('c3'), 'deep', P('c3')) + rd3('6 c3 shadow from c5', 'r_deep', V('c5')) + rd3('6 from c2', 'r_deep', V('c2'))
    g += SMEM(V('c1'), 'deep', P('c1')) + rd3('6 c1 shadow from c2', 'r_deep', V('c2')) + rd3('6 from c5', 'r_deep', V('c5'))
    g += SMEM(V('c4'), '__proto__', V('c0')) + rd3('6 c4 relinked to c0, from c5', 'r_deep', V('c5'))
    g += V('c3') + P('deep') + DEL + POP + V('c1') + P('deep') + DEL + POP + rd3('6 deleted shadows', 'r_deep', V('c2'))
    g += SMEM(V('c0'), 'deep', P('c0b')) + rd3('6 root data write c5', 'r_deep', V('c5')) + rd3('6 c2', 'r_deep', V('c2'))
    # 7. Object.prototype / MovieClip.prototype additions
    g += rd3('7 zz absent', 'r_zz', V('o'))
    g += SMEM(M(V('Object'), 'prototype'), 'zz', P('objproto')) + rd3('7 zz on Object.prototype', 'r_zz', V('o'))
    g += rd3('7 zz from c5', 'r_zz', V('c5'))
    g += M(V('Object'), 'prototype') + P('zz') + DEL + POP + rd3('7 zz deleted', 'r_zz', V('o'))
    g += CALL(root, 'createEmptyMovieClip', P('h'), P(10)) + POP
    g += rd3('7 h.mm absent', 'r_mm', V('h'))
    g += SMEM(M(V('MovieClip'), 'prototype'), 'mm', fn1('', [], P('mc-proto-mm') + RET)) + rd3('7 h.mm()', 'c_mm', V('h'))
    g += SMEM(V('h'), 'mm', fn1('', [], P('own-mm') + RET)) + rd3('7 h.mm() own', 'c_mm', V('h'))
    g += V('h') + P('mm') + DEL + POP + rd3('7 h.mm() own deleted', 'c_mm', V('h'))
    g += M(M(V('MovieClip'), 'prototype'), 'mm') + POP
    # 8. child clips
    g += CALL(V('h'), 'createEmptyMovieClip', P('kid'), P(1)) + POP + SMEM(M(V('h'), 'kid'), 'tag', P('kid1'))
    g += fn1('kidtag', ['o'], V('o') + P('kid') + GM + P('tag') + GM + RET)
    g += rd3('8 h.kid.tag', 'kidtag', V('h'))
    g += SMEM(M(V('h'), 'kid'), '_name', P('other')) + rd3('8 renamed: kid', 'r_kid', V('h')) + rd3('8 other', 'r_other', V('h'))
    g += CALL(V('h'), 'createEmptyMovieClip', P('kid'), P(2)) + POP + SMEM(M(V('h'), 'kid'), 'tag', P('kid2'))
    g += rd3('8 new kid at depth 2', 'kidtag', V('h'))
    g += SMEM(V('h'), 'kid', P('a-variable')) + rd3('8 variable shadows kid', 'r_kid', V('h'))
    g += V('h') + P('kid') + DEL + POP + rd3('8 variable deleted', 'kidtag', V('h'))
    g += CALL(M(V('h'), 'kid'), 'swapDepths', P(5)) + POP + rd3('8 after swapDepths', 'kidtag', V('h'))
    g += CALL(M(V('h'), 'kid'), 'duplicateMovieClip', P('kid'), P(7)) + POP + rd3('8 duplicate with same name', 'kidtag', V('h'))
    g += CALL(M(V('h'), 'kid'), 'removeMovieClip') + POP + rd3('8 one kid removed', 'kidtag', V('h'))
    g += CALL(M(V('h'), 'kid'), 'removeMovieClip') + POP + rd3('8 second kid removed', 'r_kid', V('h'))
    g += rd3('8 other still', 'r_other', V('h'))
    # 9. display properties
    g += rd3('9 h._x', 'r__x', V('h')) + SMEM(V('h'), '_x', P(50)) + rd3('9 h._x set', 'r__x', V('h'))
    g += rd3('9 h._X', 'r__X', V('h')) + SMEM(V('h'), '_X', P(70)) + rd3('9 h._X set', 'r__X', V('h')) + rd3('9 h._x', 'r__x', V('h'))
    # 10. absent then __resolve
    g += rd3('10 nothere', 'r_nothere', V('o'))
    g += SMEM(V('o'), '__resolve', fn1('', ['n'], P('res:') + V('n') + ADD2 + RET)) + rd3('10 resolve own', 'r_nothere', V('o'))
    g += V('o') + P('__resolve') + DEL + POP + rd3('10 resolve deleted', 'r_nothere', V('o'))
    g += SMEM(V('P'), '__resolve', fn1('', ['n'], P('pres:') + V('n') + ADD2 + RET)) + rd3('10 resolve on proto', 'r_nothere', V('o'))
    g += SMEM(V('P'), '__RESOLVE', P(None)) + rd3('10 case-changed __RESOLVE', 'r_nothere', V('o'))
    g += V('P') + P('__resolve') + DEL + POP + rd3('10 proto resolve deleted', 'r_nothere', V('o'))
    # 11. names built at run time, garbage between reads
    g += SV('dyn', NEW('Object'))
    for i in range(7):
        g += SMEM(V('dyn'), f'k{i}', P(i * 10 + 1))
    g += SV('i', P(0)) + SV('acc', P(0))
    loop = asm(('L', 'top'), V('i'), P(20000), LESS2, NOT, ('I', 'done'),
               SV('nm', P('k') + V('i') + P(7) + MOD + ADD2),
               SV('acc', V('acc') + call('r_dyn', V('dyn'), V('nm')) + ADD2),
               NEW('Object') + POP + NEW('Array') + POP + SV('junk', P('x') + V('i') + ADD2),
               SV('j2', P('y') + V('i') + P(10) + MOD + ADD2) + SV('j3', V('j2') + P('z') + ADD2),
               SV('i', V('i') + INC), ('J', 'top'), ('L', 'done'))
    g += loop + trv('11 acc', V('acc'))
    # 12. new objects and prototypes in a loop (address reuse)
    g += SV('i', P(0)) + SV('acc', P(0))
    loop = asm(('L', 'top'), V('i'), P(3000), LESS2, NOT, ('I', 'done'),
               SV('pp', NEW('Object')) + SMEM(V('pp'), 'p', V('i')),
               SV('oo', NEW('Object')) + SMEM(V('oo'), '__proto__', V('pp')),
               SV('acc', V('acc') + call('r_p', V('oo')) + ADD2),
               SV('o2', NEW('Object')) + SMEM(V('o2'), 'q', V('i') + V('i') + ADD2),
               SV('acc', V('acc') + call('r_q', V('o2')) + ADD2),
               NEW('Array') + POP + NEW('Object') + POP,
               SV('i', V('i') + INC), ('J', 'top'), ('L', 'done'))
    g += loop + trv('12 acc', V('acc'))
    # 13. case
    g += SV('cs', NEW('Object')) + SMEM(V('cs'), 'Mixed', P('M'))
    g += rd3('13 cs.Mixed', 'r_Mixed', V('cs')) + rd3('13 cs.mixed', 'r_mixed', V('cs'))
    g += SMEM(V('cs'), 'mixed', P('m')) + rd3('13 after cs.mixed=m: Mixed', 'r_Mixed', V('cs')) + rd3('13 mixed', 'r_mixed', V('cs'))
    g += V('cs') + P('MIXED') + DEL + POP + rd3('13 after delete MIXED: Mixed', 'r_Mixed', V('cs')) + rd3('13 mixed', 'r_mixed', V('cs'))
    # 14. CallMethod
    g += SMEM(V('P'), 'f', fn1('', [], P('P.f:') + V('this') + P('t') + GM + ADD2 + RET)) + SMEM(V('o'), 't', P('T'))
    g += rd3('14 o.f()', 'c_f', V('o'))
    g += SMEM(V('P'), 'f', fn1('', [], P('P.f2') + RET)) + rd3('14 proto method replaced', 'c_f', V('o'))
    g += SMEM(V('o'), 'f', fn1('', [], P('own f') + RET)) + rd3('14 own method', 'c_f', V('o'))
    g += V('o') + P('f') + DEL + POP + SMEM(V('Q'), 'f', fn1('', [], P('Q.f') + RET))
    g += SMEM(V('o'), '__proto__', V('Q')) + rd3('14 proto swapped', 'c_f', V('o'))
    g += SMEM(V('Q'), 'f', P('not-a-function')) + rd3('14 method became a string', 'c_f', V('o'))
    # 15. with block
    g += with_(V('o'), trv('15 with t', V('t')) + trv('15 with p', V('p')) + SV('t', P('T2')) + trv('15 with t2', V('t')))
    g += rd3('15 after with', 'r_p', V('o'))
    # frame 2 setup: keep a reference to a clip and its child
    g += CALL(root, 'createEmptyMovieClip', P('gone'), P(20)) + POP
    g += CALL(V('gone'), 'createEmptyMovieClip', P('kid'), P(1)) + POP + SMEM(M(V('gone'), 'kid'), 'tag', P('gone-kid'))
    g += SV('goneRef', V('gone')) + rd3('16 gone.kid.tag', 'kidtag', V('goneRef'))
    g += TR('END frame 1')
    return g


def frame2():
    g = TR('frame 2') + CALL(V('gone'), 'removeMovieClip') + POP
    g += rd3('16 removed clip kid.tag', 'kidtag', V('goneRef')) + rd3('16 removed clip kid', 'r_kid', V('goneRef'))
    g += rd3('16 h.other', 'r_other', V('h')) + rd3('16 o.p', 'r_p', V('o'))
    g += TR('END ic_m112') + A(0x07)
    return g


def build(version):
    tags = s.tag(9, b'\x30\x40\x50') + s.tag(12, frame1(version) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame2() + b'\0') + s.tag(1, b'')
    out = H / 'tests/m112' / f'ic_m112_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 2, tags))
    print(out, out.stat().st_size)


for v in (6, 7, 8):
    build(v)
