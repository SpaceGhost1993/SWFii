"""Source of loader_avm1.swf + loader_test/* - Mission #6 resource-loading test (AVM1, SWF 8), CC0.

Writes into <outdir>:
  loader_avm1.swf          the test (shown in the game selector)
  loader_test/child_avm1.swf  a child movie (blue box, trace "LDA CHILD RUNNING")
  loader_test/vars.txt     greeting=hello+from+vars&n=42
  loader_test/data.xml     <wiiflash><item id="1">xml ok</item></wiiflash>
Frame 1 starts, all relative to the movie's own URL:
  holder.loadMovie("loader_test/child_avm1.swf")         -> child appears, traces
  LoadVars.load("loader_test/vars.txt")                  -> onLoad(true) greeting
  XML.load("loader_test/data.xml")                       -> onLoad(true) firstChild
  MovieClipLoader.loadClip("loader_test/child_avm1.swf") -> onLoadInit
  MovieClipLoader.loadClip("loader_test/missing.swf")    -> onLoadError
  LoadVars.load("../../saves/secret.txt")  (sandbox)     -> onLoad(false)
  LoadVars.load("http://example.com/x.txt") (no network) -> onLoad(false)
  LoadVars.load("loader_test/missing.txt")               -> onLoad(false)
Frame 40: holder.unloadMovie(); frame 60 traces holder._width (0 after unload).
Every result is traced as "LDA ..." and appended to the on-screen text `log`.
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


def emit(a, build_msg):
    """Builds the message with build_msg(a), then trace + append to `log`."""
    build_msg(a)
    a.raw(0x87, b'\x00')            # StoreRegister r0 (value stays on stack)
    a.trace()
    a.push('log', 'log').getvar()
    a.raw(0x96, b'\x04\x00')        # push r0
    a.add2().push('\r').add2().setvar()


def msg(*parts):
    def b(a):
        a.push('LDA ')
        for p in parts:
            if isinstance(p, str):
                a.push(p)
            else:
                p(a)
            a.add2()
    return b


def this_member(name):
    return lambda a: a.push('this').getvar().push(name).getmember()


def arg(name):
    return lambda a: a.push(name).getvar()


def new_obj(a, var, cls):
    a.push(var, 0, cls).new_object().setvar()


def set_fn(a, var, member, params, body):
    a.push(var).getvar().push(member)
    a.function('', params, body)
    a.setmember()


def callm(a, var, method, *args):
    a.push(*reversed(args), len(args), var).getvar().push(method).callmethod().raw(0x17)


def loadvars_test(a, var, label, url, with_greeting=False):
    new_obj(a, var, 'LoadVars')
    f = Asm()
    if with_greeting:
        emit(f, msg(label + ' ok=', arg('ok'), ' greeting=', this_member('greeting'), ' n=', this_member('n')))
    else:
        emit(f, msg(label + ' ok=', arg('ok')))
    set_fn(a, var, 'onLoad', ['ok'], f)
    callm(a, var, 'load', url)


def child():
    t = S.tag(9, bytes([0, 0, 0]))
    t += I.rect_shape(1, 120, 80, (60, 120, 255), (3, (255, 255, 255)))
    t += S.place(1, char=1)
    a = Asm()
    a.push('LDA CHILD RUNNING').trace()
    a.stop()
    t += I.do_action(a)
    t += S.tag(1, b'')
    return S.swf(8, 120, 80, 30, 1, t)


def build():
    t = S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes([0x18, 0x20, 0x30]))
    t += S.define_font2_device(FONT, '_sans')
    t += S.define_edit_text(10, 0, 0, 640, 40, FONT, 26, (255, 210, 64), 'WiiFlash Loader Test (AVM1)', align=2)
    t += S.define_edit_text(11, 0, 0, 600, 380, FONT, 15, (230, 240, 230), '', var='log', multiline=True)
    a = Asm()
    a.push('log', '').setvar()
    emit(a, msg('START'))
    # holder = _root.createEmptyMovieClip("holder", 10); holder._x = 500; holder._y = 60
    for name, depth, x, y in (('holder', 10, 500, 60), ('holder2', 11, 500, 170), ('holder3', 12, 500, 280)):
        a.push(depth, name, 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
        a.push(name).getvar().push('_x', x).setmember()
        a.push(name).getvar().push('_y', y).setmember()
    callm(a, 'holder', 'loadMovie', 'loader_test/child_avm1.swf')
    loadvars_test(a, 'lv', 'VARS', 'loader_test/vars.txt', with_greeting=True)
    new_obj(a, 'x', 'XML')
    a.push('x').getvar().push('ignoreWhite', True).setmember()
    f = Asm()
    emit(f, msg('XML ok=', arg('ok'), ' root=', lambda b: b.push('this').getvar().push('firstChild').getmember()
                .push('nodeName').getmember(),
                ' text=', lambda b: b.push('this').getvar().push('firstChild').getmember().push('firstChild').getmember()
                .push('firstChild').getmember().push('nodeValue').getmember()))
    set_fn(a, 'x', 'onLoad', ['ok'], f)
    callm(a, 'x', 'load', 'loader_test/data.xml')
    # MovieClipLoader with a listener object
    new_obj(a, 'mcl', 'MovieClipLoader')
    new_obj(a, 'lis', 'Object')
    f = Asm()
    emit(f, msg('MCL init ', lambda b: b.push('mc').getvar().push('_name').getmember()))
    set_fn(a, 'lis', 'onLoadInit', ['mc'], f)
    f = Asm()
    emit(f, msg('MCL error ', lambda b: b.push('mc').getvar().push('_name').getmember(), ' ', arg('err')))
    set_fn(a, 'lis', 'onLoadError', ['mc', 'err'], f)
    a.push('lis').getvar().push(1, 'mcl').getvar().push('addListener').callmethod().raw(0x17)
    a.push('holder3').getvar().push('loader_test/missing.swf', 2, 'mcl').getvar().push('loadClip').callmethod().raw(0x17)
    a.push('holder2').getvar().push('loader_test/child_avm1.swf', 2, 'mcl').getvar().push('loadClip').callmethod().raw(0x17)
    loadvars_test(a, 'b1', 'SANDBOX ../../saves', '../../saves/secret.txt')
    loadvars_test(a, 'b2', 'NETWORK http', 'http://example.com/x.txt')
    loadvars_test(a, 'b3', 'MISSING', 'loader_test/missing.txt')
    t += I.do_action(a)
    t += S.place(1, char=10, mtx=S.matrix(ty=8 * 20))
    t += S.place(2, char=11, mtx=S.matrix(tx=16 * 20, ty=50 * 20))
    t += S.tag(1, b'')
    for f in range(2, 61):
        if f == 40:
            a = Asm()
            callm(a, 'holder', 'unloadMovie')
            emit(a, msg('UNLOAD requested'))
            t += I.do_action(a)
        if f == 60:
            a = Asm()
            emit(a, msg('AFTER UNLOAD holder width=', lambda b: b.push('holder').getvar().push('_width').getmember(),
                        ' holder2 width=', lambda b: b.push('holder2').getvar().push('_width').getmember()))
            emit(a, msg('DONE'))
            a.stop()
            t += I.do_action(a)
        t += S.tag(1, b'')
    return S.swf(8, 640, 480, 30, 60, t)


if __name__ == '__main__':
    out = Path(sys.argv[1])
    (out / 'loader_test').mkdir(parents=True, exist_ok=True)
    (out / 'loader_avm1.swf').write_bytes(build())
    (out / 'loader_test/child_avm1.swf').write_bytes(child())
    (out / 'loader_test/vars.txt').write_text('greeting=hello+from+vars&n=42', encoding='ascii')
    (out / 'loader_test/data.xml').write_text('<wiiflash>\n  <item id="1">xml ok</item>\n</wiiflash>\n', encoding='ascii')
    print('wrote', out / 'loader_avm1.swf', 'and', out / 'loader_test')
