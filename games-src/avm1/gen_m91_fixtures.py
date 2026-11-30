"""Mission 91 fixtures (original, CC0): AVM1 root movies with the AVM2 built-in classes deferred (lazy AVM2).

Writes into <outdir>:
  lazy_image_m91.swf    AVM1 (SWF 8): loads m91_assets/pic.png with MovieClipLoader and m91_assets/pic.jpg with
                        loadMovie. A loaded image becomes AVM2 Bitmap/BitmapData objects inside Ruffle, so this must
                        load the AVM2 built-ins once, late (harness: "loaded later 1 time(s)"), and show both images.
  lazy_mixed_m91.swf    AVM1 (SWF 8): loads m91_assets/as3child.swf (an AVM2 SWF; played as AVM1 when AVM1 loads it,
                        so no AVM2 needed) and uses AVM1 features that share code with AVM2 inside Ruffle while the
                        built-ins are not loaded: BitmapData (fillRect, draw, getPixel, attachBitmap), BlurFilter,
                        SharedObject, Stage listener + scaleMode change (resize event), Key.isDown, Sound volume,
                        createTextField, duplicateMovieClip. Expected: "loaded later 0 time(s)".
  m91_assets/pic.png, pic.jpg, as3child.swf (copy of games/draw_avm2.swf, an AVM2 test movie)
Every result is traced as "M91 ..." and appended to the on-screen text `log`.
"""
import importlib.util
import io
import shutil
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
    build_msg(a)
    a.raw(0x87, b'\x00')            # StoreRegister r0
    a.trace()
    a.push('log', 'log').getvar()
    a.raw(0x96, b'\x04\x00')        # push r0
    a.add2().push('\r').add2().setvar()


def msg(*parts):
    def b(a):
        a.push('M91 ')
        for p in parts:
            if isinstance(p, str):
                a.push(p)
            else:
                p(a)
            a.add2()
    return b


def path(*names):
    """push the value of a.b.c"""
    def b(a):
        a.push(names[0]).getvar()
        for n in names[1:]:
            a.push(n).getmember()
    return b


def arg(name):
    return lambda a: a.push(name).getvar()


def callm(a, obj, method, *args, keep=False):
    for v in reversed(args):
        if callable(v):
            v(a)
        else:
            a.push(v)
    a.push(len(args))
    obj(a)
    a.push(method).callmethod()
    if not keep:
        a.raw(0x17)


def new_obj(a, var, cls, *args):
    a.push(var, *reversed(args), len(args), cls).new_object().setvar()


def new_flash(a, var, pkg, cls, *args):
    """var = new flash.<pkg>.<cls>(args)"""
    a.push(var, *reversed(args), len(args))
    path('flash', pkg)(a)
    a.push(cls).raw(0x53).setvar()  # NewMethod


def set_fn(a, var, member, params, body):
    a.push(var).getvar().push(member)
    a.function('', params, body)
    a.setmember()


def setm(a, obj, member, val):
    obj(a)
    a.push(member, val).setmember()


def header(title):
    t = S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes([0x20, 0x18, 0x30]))
    t += S.define_font2_device(FONT, '_sans')
    t += S.define_edit_text(10, 0, 0, 640, 40, FONT, 24, (255, 210, 64), title, align=2)
    t += S.define_edit_text(11, 0, 0, 600, 380, FONT, 14, (230, 240, 230), '', var='log', multiline=True)
    t += I.rect_shape(20, 40, 30, (240, 80, 60), (2, (255, 255, 255)))
    t += S.tag(39, struct.pack('<HH', 21, 1) + S.place(1, char=20) + S.tag(1, b'') + S.tag(0, b''))  # DefineSprite
    return t


def place_texts(t):
    t += S.place(1, char=10, mtx=S.matrix(ty=8 * 20))
    t += S.place(2, char=11, mtx=S.matrix(tx=16 * 20, ty=50 * 20))
    t += S.place(3, char=21, name='box', mtx=S.matrix(tx=560 * 20, ty=400 * 20))
    return t


def frames(t, total, scripts):
    t += S.tag(1, b'')
    for f in range(2, total + 1):
        if f in scripts:
            a = Asm()
            scripts[f](a)
            t += I.do_action(a)
        t += S.tag(1, b'')
    return t


def size_msg(label, clip):
    return msg(label, ' w=', path(clip, '_width'), ' h=', path(clip, '_height'))


def build_image():
    t = header('SWFii M91 lazy AVM2: images loaded by AVM1')
    a = Asm()
    a.push('log', '').setvar()
    emit(a, msg('START lazy_image'))
    for name, depth, x, y in (('h1', 10, 400, 60), ('h2', 11, 400, 200)):
        a.push(depth, name, 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
        setm(a, path(name), '_x', x)
        setm(a, path(name), '_y', y)
    new_obj(a, 'mcl', 'MovieClipLoader')
    new_obj(a, 'lis', 'Object')
    f = Asm()
    emit(f, msg('MCL init ', lambda b: b.push('mc').getvar().push('_name').getmember(),
                ' w=', lambda b: b.push('mc').getvar().push('_width').getmember(),
                ' h=', lambda b: b.push('mc').getvar().push('_height').getmember()))
    set_fn(a, 'lis', 'onLoadInit', ['mc'], f)
    f = Asm()
    emit(f, msg('MCL error ', arg('err')))
    set_fn(a, 'lis', 'onLoadError', ['mc', 'err'], f)
    # mcl.addListener(lis); mcl.loadClip("m91_assets/pic.png", h1); h2.loadMovie("m91_assets/pic.jpg")
    a.push('lis').getvar().push(1, 'mcl').getvar().push('addListener').callmethod().raw(0x17)
    a.push('h1').getvar().push('m91_assets/pic.png', 2, 'mcl').getvar().push('loadClip').callmethod().raw(0x17)
    callm(a, path('h2'), 'loadMovie', 'm91_assets/pic.jpg')
    t += I.do_action(a)
    t = place_texts(t)
    t = frames(t, 60, {
        30: lambda a: (emit(a, size_msg('F30 h1', 'h1')), emit(a, size_msg('F30 h2', 'h2'))),
        45: lambda a: (setm(a, path('h1'), '_rotation', 15), setm(a, path('h2'), '_alpha', 60),
                       emit(a, msg('F45 transformed'))),
        60: lambda a: (emit(a, size_msg('F60 h1', 'h1')), emit(a, msg('DONE')), a.stop()),
    })
    return S.swf(8, 640, 480, 30, 60, t)


def build_mixed():
    t = header('SWFii M91 lazy AVM2: AVM1 features without AVM2')
    a = Asm()
    a.push('log', '').setvar()
    emit(a, msg('START lazy_mixed'))
    a.push(10, 'h1', 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
    setm(a, path('h1'), '_x', 380)
    setm(a, path('h1'), '_y', 60)
    callm(a, path('h1'), 'loadMovie', 'm91_assets/as3child.swf')
    # BitmapData + attachBitmap + draw + getPixel
    new_flash(a, 'bmp', 'display', 'BitmapData', 64, 48, True, 0xFF2060C0 - (1 << 32))
    callm(a, path('bmp'), 'draw', path('box'))
    emit(a, msg('BMP w=', path('bmp', 'width'), ' h=', path('bmp', 'height')))
    a.push(11, 'hb', 2, '_root').getvar().push('createEmptyMovieClip').callmethod().raw(0x17)
    setm(a, path('hb'), '_x', 380)
    setm(a, path('hb'), '_y', 300)
    a.push(True, 'auto', 1, 'bmp').getvar().push(4, 'hb').getvar().push('attachBitmap').callmethod().raw(0x17)
    emit(a, msg('BMP pixel=', lambda b: (b.push(5, 5, 2, 'bmp').getvar().push('getPixel').callmethod())))
    # BlurFilter on the box
    new_flash(a, 'blur', 'filters', 'BlurFilter', 4, 4, 1)
    a.push('box').getvar().push('filters', 'blur').getvar().push(1).raw(0x42).setmember()  # [blur]
    emit(a, msg('FILTERS n=', lambda b: b.push('box').getvar().push('filters').getmember().push('length').getmember()))
    # SharedObject
    a.push('so', 'm91test', 1, 'SharedObject').getvar().push('getLocal').callmethod().setvar()
    a.push('so').getvar().push('data').getmember().push('x', 5).setmember()
    callm(a, path('so'), 'flush')
    emit(a, msg('SO x=', path('so', 'data', 'x')))
    # Stage listener + resize via scaleMode
    new_obj(a, 'sl', 'Object')
    f = Asm()
    emit(f, msg('STAGE onResize'))
    set_fn(a, 'sl', 'onResize', [], f)
    callm(a, path('Stage'), 'addListener', path('sl'))
    emit(a, msg('STAGE w=', path('Stage', 'width'), ' h=', path('Stage', 'height')))
    # Key, Sound, TextField, duplicateMovieClip
    emit(a, msg('KEY A=', lambda b: b.push(65, 1, 'Key').getvar().push('isDown').callmethod()))
    new_obj(a, 'snd', 'Sound')
    callm(a, path('snd'), 'setVolume', 40)
    emit(a, msg('SOUND vol=', lambda b: b.push(0, 'snd').getvar().push('getVolume').callmethod()))
    a.push(100, 20, 0, 0, 20, 'tf', 6, '_root').getvar().push('createTextField').callmethod().raw(0x17)
    setm(a, path('tf'), 'text', 'lazy')
    emit(a, msg('TF text=', path('tf', 'text'), ' len=', path('tf', 'length')))
    a.push(30, 'box2', 2, 'box').getvar().push('duplicateMovieClip').callmethod().raw(0x17)
    setm(a, path('box2'), '_x', 500)
    emit(a, msg('DUP x=', path('box2', '_x')))
    t += I.do_action(a)
    t = place_texts(t)
    t = frames(t, 60, {
        10: lambda a: (setm(a, path('Stage'), 'scaleMode', 'noScale'), emit(a, msg('F10 scaleMode=', path('Stage', 'scaleMode')))),
        20: lambda a: (setm(a, path('Stage'), 'scaleMode', 'showAll'), emit(a, msg('F20 scaleMode=', path('Stage', 'scaleMode')))),
        30: lambda a: (emit(a, msg('F30 child frames=', path('h1', '_totalframes'), ' w=', path('h1', '_width'))),
                       new_flash(a, 'r', 'geom', 'Rectangle', 0, 0, 16, 16),
                       callm(a, path('bmp'), 'fillRect', path('r'), 0xFF00FF00 - (1 << 32)),
                       emit(a, msg('F30 pixel=', lambda b: b.push(5, 5, 2, 'bmp').getvar().push('getPixel').callmethod()))),
        60: lambda a: (emit(a, msg('DONE')), a.stop()),
    })
    return S.swf(8, 640, 480, 30, 60, t)


def assets(out):
    from PIL import Image
    d = out / 'm91_assets'
    d.mkdir(parents=True, exist_ok=True)
    im = Image.new('RGBA', (64, 48))
    for y in range(48):
        for x in range(64):
            im.putpixel((x, y), (x * 4, y * 5, 255 - x * 3, 255 if (x // 8 + y // 8) % 2 else 160))
    im.save(d / 'pic.png', optimize=False)
    im2 = Image.new('RGB', (80, 60))
    for y in range(60):
        for x in range(80):
            im2.putpixel((x, y), ((x * 3) % 256, (y * 4) % 256, 128))
    b = io.BytesIO()
    im2.save(b, 'JPEG', quality=90, optimize=False, progressive=False)
    (d / 'pic.jpg').write_bytes(b.getvalue())
    shutil.copyfile(proj / 'games/draw_avm2.swf', d / 'as3child.swf')


if __name__ == '__main__':
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    assets(out)
    (out / 'lazy_image_m91.swf').write_bytes(build_image())
    (out / 'lazy_mixed_m91.swf').write_bytes(build_mixed())
    print('wrote', out)
