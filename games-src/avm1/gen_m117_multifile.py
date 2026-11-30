"""Mission 117 (A5): original CC0 multi-file AVM1 (AS2, SWF 8) test - written by this project's own tools.

  python -I gen_m117_multifile.py <games_dir>

Writes (all relative to <games_dir>, which plays the role of SD:/wiiflash/games):
  mf117_as2/main_as2.swf          the AS2 test ("MF2 ..." lines: trace + on-screen log)
  mf117_as2/levels/child_as2.swf  child movie (sets childMark; the first instance runs CHILDREL)
  mf117_site/main_site.swf        AS2 sitelock-style test (_url, URL built from _url, relative load)
  <folder>/data/...               written by build-m117-fixtures.py (shared data files)

AS2 tests (main_as2.swf). Each reports exactly once: "MF2 <NAME> PASS" or "MF2 <NAME> FAIL ...".
  LOADMOVIE   holder.loadMovie("levels/child_as2.swf")          child's childMark seen on holder
  LOADNUM     loadMovieNum("levels/child_as2.swf", 5)            _level5.childMark
  MCL         MovieClipLoader.loadClip(child, holder2)           onLoadInit (onLoadError = FAIL)
  XML         XML.load("data/data.xml")                           ok and root node "wiiflash"
  LOADVARS    LoadVars.load("data/vars.txt")                      ok and greeting
  SENDANDLOAD LoadVars.sendAndLoad("data/vars.txt", t, "GET")     ok and greeting
  LOADVARIABLES holder3.loadVariables("data/vars.txt")            holder3.greeting
  IMGJPG      holder4.loadMovie("data/pic.jpg")                   width 32
  IMGPNG      holder5.loadMovie("data/pic.png")                   width 16
  SOUND       Sound.loadSound("data/tone.mp3", false)             ok and duration > 0
  QUERY       "data/vars.txt?v=3"       FRAGMENT "data/vars.txt#part"
  MISSING     "data/missing.txt"        -> onLoad(false) is the PASS
  NONASCII    "data/数据.txt"           SPACE "data/with space.txt"
  BACKSLASH   "data\\vars.txt"          DOT "./data/vars.txt"       CASE "DATA/Vars.TXT"
  PARENT      "../mf117_shared/shared.txt"
  HTTP        "http://www.example.com/games/mf117_as2/data/vars.txt" (no network: needs the M117 local mapping)
  ABSFILE     _url's folder + "data/vars.txt" (an absolute URL)
  CHILDREL    the child (in levels/) loads "data/vars.txt": AS2 resolves against the root movie -> mf117_as2/data
  URL         _url contains "main_as2.swf"
Frame 150 (5 s): tests without a result -> "MF2 <NAME> PENDING"; then "MF2 RESULT pass=P fail=F of N" and
"MF2 ALL PASS" or "MF2 SOME FAILED".
"""
import importlib.util
import struct
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm
FONT = 1
GREETING = 'hello from vars'
_lab = [0]


def lab(p):
    _lab[0] += 1
    return f'{p}{_lab[0]}'


def emit(a, build_msg):
    """Builds the message, then trace + append to _root.log."""
    build_msg(a)
    a.raw(0x87, b'\x00')            # StoreRegister r0
    a.trace()
    a.push('_level0').getvar().push('log')
    a.push('_level0').getvar().push('log').getmember()
    a.raw(0x96, b'\x04\x00')        # push r0
    a.add2().push('\r').add2().setmember()


def msg(*parts):
    def b(a):
        a.push('')
        for p in parts:
            if isinstance(p, str):
                a.push(p)
            else:
                p(a)
            a.add2()
    return b


def gcount(a, name):
    a.push('_global').getvar().push(name)
    a.push('_global').getvar().push(name).getmember().increment()
    a.setmember()


def report(a, prefix, name, cond, detail=None):
    """cond(a) pushes a boolean. Emits PASS/FAIL once, counts it, marks _global.r_<name>."""
    p, e = lab('p'), lab('e')
    cond(a)
    a.if_(p)
    emit(a, msg(f'{prefix} {name} FAIL', *(([' '] + detail) if detail else [])))
    gcount(a, 'nfail')
    a.jump(e)
    a.label(p)
    emit(a, msg(f'{prefix} {name} PASS'))
    gcount(a, 'npass')
    a.label(e)
    a.push('_global').getvar().push('r_' + name, 1).setmember()


def this_m(name):
    return lambda a: a.push('this').getvar().push(name).getmember()


def var(name):
    return lambda a: a.push(name).getvar()


def eq(lhs, value):
    def c(a):
        lhs(a)
        a.push(value).raw(0x49)     # Equals2
    return c


def cat(*parts):
    """String concatenation of builders / literals (leaves one string on the stack)."""
    def b(a):
        a.push('')
        for p in parts:
            if isinstance(p, str):
                a.push(p)
            else:
                p(a)
            a.add2()
    return b


def new_obj(a, var_, cls):
    a.push(var_, 0, cls).new_object().setvar()


def set_fn(a, var_, member, params, body):
    a.push(var_).getvar().push(member)
    a.function('', params, body)
    a.setmember()


def callm(a, var_, method, *args):
    a.push(*reversed(args), len(args), var_).getvar().push(method).callmethod().raw(0x17)


def lv_test(a, prefix, name, url_builder, expect_ok=True, obj='LoadVars'):
    v = 'lv_' + name
    new_obj(a, v, obj)
    f = Asm()
    if expect_ok:
        report(f, prefix, name, eq(cat(var('ok'), '|', this_m('greeting')), 'true|' + GREETING),
               [cat('ok=', var('ok'), ' greeting=', this_m('greeting'))])
    else:
        report(f, prefix, name, eq(var('ok'), False), [cat('ok=', var('ok'))])
    set_fn(a, v, 'onLoad', ['ok'], f)
    url_builder(a)
    a.push(1, v).getvar().push('load').callmethod().raw(0x17)


def lit(s):
    return lambda a: a.push(s)


def abs_from_url(rel):
    """Builds  _root._url.substr(0, _root._url.lastIndexOf('/') + 1) + rel  on the stack."""
    def b(a):
        # args for substr(start, len): pushed in reverse -> len first, then start
        a.push('/', 1, '_root').getvar().push('_url').getmember().push('lastIndexOf').callmethod()
        a.push(1).add2()                 # len
        a.push(0)                        # start
        a.push(2, '_root').getvar().push('_url').getmember().push('substr').callmethod()
        a.push(rel).add2()
    return b


def header(t, title):
    t += S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes([0x18, 0x20, 0x30]))
    t += S.define_font2_device(FONT, '_sans')
    t += S.define_edit_text(10, 0, 0, 640, 30, FONT, 20, (255, 210, 64), title, align=2)
    t += S.define_edit_text(11, 0, 0, 470, 440, FONT, 12, (230, 240, 230), '', var='log', multiline=True)
    return t


def init(a):
    a.push('log', '').setvar()
    a.push('_global').getvar().push('npass', 0).setmember()
    a.push('_global').getvar().push('nfail', 0).setmember()


def finish(t, prefix, names, end_frame, check_frame=None, checks=None):
    for f in range(2, end_frame + 1):
        if check_frame and f == check_frame:
            a = Asm()
            for name, cond, detail in checks:
                report(a, prefix, name, cond, detail)
            t += I.do_action(a)
        if f == end_frame:
            a = Asm()
            for n in names:
                d = lab('d')
                a.push('_global').getvar().push('r_' + n).getmember()
                a.if_(d)
                emit(a, msg(f'{prefix} {n} PENDING (no result)'))
                gcount(a, 'nfail')
                a.label(d)
            emit(a, msg(f'{prefix} RESULT pass=', lambda b: b.push('_global').getvar().push('npass').getmember(),
                        ' fail=', lambda b: b.push('_global').getvar().push('nfail').getmember(), f' of {len(names)}'))
            ok, e = lab('ok'), lab('e')
            a.push('_global').getvar().push('npass').getmember().push(len(names)).raw(0x49)
            a.if_(ok)
            emit(a, msg(f'{prefix} SOME FAILED'))
            a.jump(e)
            a.label(ok)
            emit(a, msg(f'{prefix} ALL PASS'))
            a.label(e)
            a.stop()
            t += I.do_action(a)
        t += S.tag(1, b'')
    return t


def holders(a, spec):
    for name, depth, x, y in spec:
        a.push(depth, name, 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
        a.push(name).getvar().push('_x', x).setmember()
        a.push(name).getvar().push('_y', y).setmember()


AS2_NAMES = ['LOADMOVIE', 'LOADNUM', 'MCL', 'XML', 'LOADVARS', 'SENDANDLOAD', 'LOADVARIABLES', 'IMGJPG', 'IMGPNG',
             'SOUND', 'QUERY', 'FRAGMENT', 'MISSING', 'NONASCII', 'SPACE', 'BACKSLASH', 'DOT', 'CASE', 'PARENT', 'HTTP',
             'ABSFILE', 'CHILDREL', 'URL']


def main_as2():
    t = header(b'', 'SWFii M117 multi-file test (AS2)')
    a = Asm()
    init(a)
    emit(a, msg('MF2 START'))
    holders(a, (('holder', 10, 500, 40), ('holder2', 11, 560, 40), ('holder3', 12, 500, 140), ('holder4', 13, 500, 200),
                ('holder5', 14, 560, 200)))
    callm(a, 'holder', 'loadMovie', 'levels/child_as2.swf')
    # loadMovieNum = GetURL2 with target "_level5"
    a.push('levels/child_as2.swf', '_level5').raw(0x9A, b'\x00')
    # MovieClipLoader
    new_obj(a, 'mcl', 'MovieClipLoader')
    new_obj(a, 'lis', 'Object')
    f = Asm()
    report(f, 'MF2', 'MCL', lambda b: b.push(True))
    set_fn(a, 'lis', 'onLoadInit', ['mc'], f)
    f = Asm()
    report(f, 'MF2', 'MCL', lambda b: b.push(False), [cat('error ', var('err'))])
    set_fn(a, 'lis', 'onLoadError', ['mc', 'err'], f)
    a.push('lis').getvar().push(1, 'mcl').getvar().push('addListener').callmethod().raw(0x17)
    a.push('holder2').getvar().push('levels/child_as2.swf', 2, 'mcl').getvar().push('loadClip').callmethod().raw(0x17)
    # XML
    new_obj(a, 'x', 'XML')
    a.push('x').getvar().push('ignoreWhite', True).setmember()
    f = Asm()
    report(f, 'MF2', 'XML', eq(cat(var('ok'), '|', lambda b: b.push('this').getvar().push('firstChild').getmember()
                                    .push('nodeName').getmember()), 'true|wiiflash'), [cat('ok=', var('ok'))])
    set_fn(a, 'x', 'onLoad', ['ok'], f)
    callm(a, 'x', 'load', 'data/data.xml')
    # LoadVars family
    lv_test(a, 'MF2', 'LOADVARS', lit('data/vars.txt'))
    new_obj(a, 'snd_t', 'LoadVars')
    f = Asm()
    report(f, 'MF2', 'SENDANDLOAD', eq(cat(var('ok'), '|', this_m('greeting')), 'true|' + GREETING),
           [cat('ok=', var('ok'))])
    set_fn(a, 'snd_t', 'onLoad', ['ok'], f)
    new_obj(a, 'snd_s', 'LoadVars')
    a.push('snd_s').getvar().push('probe', 1).setmember()
    a.push('GET').push('snd_t').getvar().push('data/vars.txt', 3, 'snd_s').getvar().push('sendAndLoad').callmethod().raw(0x17)
    callm(a, 'holder3', 'loadVariables', 'data/vars.txt')
    callm(a, 'holder4', 'loadMovie', 'data/pic.jpg')
    callm(a, 'holder5', 'loadMovie', 'data/pic.png')
    # Sound.loadSound
    new_obj(a, 'snd', 'Sound')
    f = Asm()
    report(f, 'MF2', 'SOUND', eq(cat(var('ok'), '|', lambda b: b.push(0).push('this').getvar().push('duration')
                                      .getmember().raw(0x48)), 'true|true'),
           [cat('ok=', var('ok'), ' duration=', this_m('duration'))])
    set_fn(a, 'snd', 'onLoad', ['ok'], f)
    a.push(False, 'data/tone.mp3', 2, 'snd').getvar().push('loadSound').callmethod().raw(0x17)
    for name, url in (('QUERY', 'data/vars.txt?v=3'), ('FRAGMENT', 'data/vars.txt#part'), ('NONASCII', 'data/数据.txt'),
                      ('SPACE', 'data/with space.txt'), ('BACKSLASH', 'data\\vars.txt'), ('DOT', './data/vars.txt'),
                      ('CASE', 'DATA/Vars.TXT'), ('PARENT', '../mf117_shared/shared.txt'),
                      ('HTTP', 'http://www.example.com/games/mf117_as2/data/vars.txt')):
        lv_test(a, 'MF2', name, lit(url))
    lv_test(a, 'MF2', 'MISSING', lit('data/missing.txt'), expect_ok=False)
    lv_test(a, 'MF2', 'ABSFILE', abs_from_url('data/vars.txt'))
    t += I.do_action(a)
    t += S.place(1, char=10, mtx=S.matrix(ty=4 * 20))
    t += S.place(2, char=11, mtx=S.matrix(tx=8 * 20, ty=36 * 20))
    t += S.tag(1, b'')

    def mark(target):
        return eq(lambda b: b.push(target).getvar().push('childMark').getmember(), 'child')
    checks = [('LOADMOVIE', mark('holder'), [cat('childMark=', lambda b: b.push('holder').getvar().push('childMark').getmember())]),
              ('LOADNUM', mark('_level5'), None),
              ('LOADVARIABLES', eq(lambda b: b.push('holder3').getvar().push('greeting').getmember(), GREETING), None),
              ('IMGJPG', eq(lambda b: b.push('holder4').getvar().push('_width').getmember(), 32),
               [cat('width=', lambda b: b.push('holder4').getvar().push('_width').getmember())]),
              ('IMGPNG', eq(lambda b: b.push('holder5').getvar().push('_width').getmember(), 16),
               [cat('width=', lambda b: b.push('holder5').getvar().push('_width').getmember())]),
              ('URL', lambda b: b.push(-1).push('main_as2.swf', 1, '_root').getvar().push('_url').getmember()
               .push('indexOf').callmethod().raw(0x48), [cat('_url=', lambda b: b.push('_root').getvar().push('_url').getmember())])]
    return S.swf(8, 640, 480, 30, 150, finish(t, 'MF2', AS2_NAMES, 150, 120, checks))


def child_as2():
    t = S.tag(9, bytes([0, 0, 0]))
    t += I.rect_shape(1, 40, 30, (60, 120, 255), (3, (255, 255, 255)))
    t += S.place(1, char=1)
    a = Asm()
    a.push('childMark', 'child').setvar()
    skip = lab('s')
    a.push('_global').getvar().push('crs').getmember()
    a.if_(skip)
    a.push('_global').getvar().push('crs', 1).setmember()
    lv_test(a, 'MF2', 'CHILDREL', lit('data/vars.txt'))
    a.label(skip)
    a.stop()
    t += I.do_action(a)
    t += S.tag(1, b'')
    return S.swf(8, 40, 30, 30, 1, t)


SITE_NAMES = ['SITEURL', 'SITEABS', 'SITEREL']


def main_site():
    """Sitelock pattern: checks _url against the original website and loads data by an absolute URL built from _url."""
    t = header(b'', 'SWFii M117 sitelock test (AS2)')
    a = Asm()
    init(a)
    emit(a, msg('MFS START _url=', lambda b: b.push('_root').getvar().push('_url').getmember()))
    lv_test(a, 'MFS', 'SITEABS', abs_from_url('data/vars.txt'))
    lv_test(a, 'MFS', 'SITEREL', lit('data/vars.txt'))
    t += I.do_action(a)
    t += S.place(1, char=10, mtx=S.matrix(ty=4 * 20))
    t += S.place(2, char=11, mtx=S.matrix(tx=8 * 20, ty=36 * 20))
    t += S.tag(1, b'')
    # SITEURL: _url.substr(0, 23) == "http://www.example.com/"
    checks = [('SITEURL', eq(lambda b: b.push(23, 0, 2, '_root').getvar().push('_url').getmember().push('substr').callmethod(),
                             'http://www.example.com/'),
               [cat('_url=', lambda b: b.push('_root').getvar().push('_url').getmember())])]
    return S.swf(8, 640, 480, 30, 150, finish(t, 'MFS', SITE_NAMES, 150, 90, checks))


if __name__ == '__main__':
    out = Path(sys.argv[1])
    (out / 'mf117_as2' / 'levels').mkdir(parents=True, exist_ok=True)
    (out / 'mf117_site').mkdir(parents=True, exist_ok=True)
    (out / 'mf117_as2' / 'main_as2.swf').write_bytes(main_as2())
    (out / 'mf117_as2' / 'levels' / 'child_as2.swf').write_bytes(child_as2())
    (out / 'mf117_site' / 'main_site.swf').write_bytes(main_site())
    print('wrote AS2 fixtures into', out)
