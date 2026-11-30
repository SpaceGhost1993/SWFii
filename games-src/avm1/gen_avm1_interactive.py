"""Source of 02_avm1_interactive.swf — original AVM1 (SWF 8) interactive test.

Frame 1 (title, stop()): static device-font texts (DefineEditText, read-only,
  font "_sans" via a glyph-less DefineFont2, centre/left alignment, 3 sizes,
  3 colours) and a START button (DefineButton2: up / over / down / hit states,
  on(release) -> gotoAndPlay(2)).
Frames 2-3 (game loop; frame 3 jumps back to 2):
  - CLICK ME button: on(release) increments `clicks`, updates the text field
    bound to the AVM1 variable `status`, and saves `clicks` with
    SharedObject.getLocal("wiiflash_avm1").flush().
  - green box MovieClip `box` moved by the arrow keys (Key.isDown 37-40, which
    the Wii D-pad sends by default); text variable `keys` shows its position.
trace(): "AVM1I START" (frame 1), "AVM1I CLICK n" (each click).
"""
import importlib.util, struct, sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402

_spec = importlib.util.spec_from_file_location(
    'headless_swf', proj / 'tools/build-test-swfs.py')
_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_mod)
Asm = _mod.Asm

W, H, FPS = 640, 480, 30
FONT = 1


def do_action(asm):
    return S.tag(12, asm.assemble() + b'\x00')


def rect_shape(sid, w, h, fill, line=None):
    s = S.Shape()
    f = s.solid(fill)
    l = s.line(*line) if line else 0
    s.path(f, l, (0, 0), [('L', w, 0), ('L', w, h), ('L', 0, h), ('L', 0, 0)])
    return s.encode(sid)


def push_undefined(a):
    return a.raw(0x96, b'\x03')


def save_clicks(a):
    # so = SharedObject.getLocal("wiiflash_avm1"); so.data.clicks = clicks; so.flush();
    a.push('so', 'wiiflash_avm1', 1, 'SharedObject').getvar().push('getLocal').callmethod().setvar()
    a.push('so').getvar().push('data').getmember().push('clicks', 'clicks').getvar().setmember()
    a.push(0, 'so').getvar().push('flush').callmethod().raw(0x17)  # Pop
    return a


def button(bid, base_id, label_id, w, h, colours, cond_code):
    up, over, down = colours
    tags = rect_shape(base_id, w, h, up, (3, (255, 255, 255)))
    tags += rect_shape(base_id + 1, w, h, over, (3, (255, 255, 128)))
    tags += rect_shape(base_id + 2, w, h, down, (3, (255, 255, 255)))
    recs = [(1, base_id, 1, S.matrix()), (2, base_id + 1, 1, S.matrix()), (4, base_id + 2, 1, S.matrix()),
            (8, base_id, 1, S.matrix()), (7, label_id, 2, S.matrix())]
    return tags + S.define_button2(bid, recs, [(0x0008, cond_code)])


def build():
    t = b''
    t += S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes([0x18, 0x18, 0x30]))
    t += S.define_font2_device(FONT, '_sans')
    # texts
    t += S.define_edit_text(10, 0, 0, 640, 60, FONT, 36, (255, 210, 64), 'WiiFlash AVM1 Interactive Test', align=2)
    t += S.define_edit_text(11, 40, 0, 600, 90, FONT, 18, (220, 230, 240),
                            'ActionScript 2 / AVM1. Press START with the pointer and A.\r'
                            'Then click the blue button and move the box with the D-pad.', align=2, multiline=True)
    t += S.define_edit_text(12, 0, 0, 200, 40, FONT, 24, (255, 255, 255), 'START', align=2)
    t += S.define_edit_text(13, 0, 0, 220, 40, FONT, 22, (255, 255, 255), 'CLICK ME', align=2)
    t += S.define_edit_text(14, 0, 0, 600, 40, FONT, 24, (160, 255, 160), '', var='status')
    t += S.define_edit_text(15, 0, 0, 600, 40, FONT, 18, (255, 255, 255), '', var='keys')
    # START button -> gotoAndPlay(2)
    start = Asm().raw(0x81, struct.pack('<H', 1)).raw(0x06).assemble()  # GotoFrame(1) + Play
    t += button(20, 30, 12, 200, 56, ((42, 110, 42), (64, 160, 64), (20, 70, 20)), start)
    # CLICK ME button
    a = Asm()
    a.push('clicks', 'clicks').getvar().increment().setvar()
    a.push('status', 'Clicks: ', 'clicks').getvar().add2().push(' (saved)').add2().setvar()
    a.push('AVM1I CLICK ', 'clicks').getvar().add2().trace()
    save_clicks(a)
    t += button(21, 40, 13, 220, 56, ((40, 70, 200), (80, 120, 255), (20, 40, 140)), a.assemble())
    # box clip
    t += rect_shape(50, 40, 40, (40, 220, 90))
    t += S.tag(39, struct.pack('<HH', 51, 1) + S.place(1, char=50) + S.tag(1, b'') + S.tag(0, b''))

    # ---- frame 1: title
    a = Asm()
    a.push('AVM1I START').trace()
    # so = SharedObject.getLocal(...); clicks = so.data.clicks; if (clicks == undefined) clicks = 0;
    a.push('so', 'wiiflash_avm1', 1, 'SharedObject').getvar().push('getLocal').callmethod().setvar()
    a.push('clicks', 'so').getvar().push('data').getmember().push('clicks').getmember().setvar()
    a.push('clicks').getvar()
    push_undefined(a)
    a.raw(0x49).not_().if_('loaded')  # Equals2; if (!(clicks == undefined)) goto loaded
    a.push('clicks', 0).setvar()
    a.label('loaded')
    a.push('status', 'Saved clicks: ', 'clicks').getvar().add2().setvar()
    a.stop()
    t += do_action(a)
    t += S.place(1, char=10, mtx=S.matrix(tx=0, ty=40 * 20))
    t += S.place(2, char=11, mtx=S.matrix(tx=0, ty=110 * 20))
    t += S.place(3, char=20, mtx=S.matrix(tx=220 * 20, ty=240 * 20))
    t += S.tag(1, b'')
    # ---- frame 2: game screen (remove title objects, add game objects)
    for d in (2, 3):
        t += S.tag(28, struct.pack('<H', d))  # RemoveObject2
    a = Asm()
    # arrow keys -> box position (GetProperty/SetProperty: _x = 0, _y = 1)
    for key, prop, delta in ((37, 0, -6), (39, 0, 6), (38, 1, -6), (40, 1, 6)):
        lbl = f'k{key}'
        a.push(key, 1, 'Key').getvar().push('isDown').callmethod().not_().if_(lbl)
        a.push('box', prop, 'box', prop).raw(0x22).push(delta).add2().raw(0x23)
        a.label(lbl)
    a.push('keys', 'Box: ', 'box', 0).raw(0x22).add2().push(', ').add2().push('box', 1).raw(0x22).add2()
    a.push('   (D-pad = arrow keys)').add2().setvar()
    t += do_action(a)
    return t


def build_full():
    t = build()
    # frame 2 placements; frame 3 jumps back to frame 2, where these depths already exist
    t += S.place(2, char=21, mtx=S.matrix(tx=210 * 20, ty=120 * 20))
    t += S.place(3, char=14, mtx=S.matrix(tx=20 * 20, ty=200 * 20))
    t += S.place(4, char=15, mtx=S.matrix(tx=20 * 20, ty=440 * 20))
    t += S.place(5, char=51, mtx=S.matrix(tx=300 * 20, ty=300 * 20), name='box')
    t += S.tag(1, b'')
    # frame 3: loop back to frame 2 (index 1)
    a = Asm()
    a.raw(0x81, struct.pack('<H', 1)).raw(0x06)
    t += do_action(a)
    t += S.tag(1, b'')
    return S.swf(8, W, H, FPS, 3, t)


if __name__ == '__main__':
    out = Path(sys.argv[1])
    out.write_bytes(build_full())
    print(out, out.stat().st_size, 'bytes')
