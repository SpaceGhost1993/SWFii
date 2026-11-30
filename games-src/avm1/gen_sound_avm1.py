"""Source of sound_avm1_pcm_adpcm.swf - TEST A: original AVM1 (SWF 8) sound test.

All sounds are synthesised by tools/audiogen.py (public domain / CC0):
  pcm440     440 Hz, 0.5 s, uncompressed 16-bit PCM, 44.1 kHz mono   (SoundFormat 3)
  adpcm550   550 Hz, 0.5 s, 4-bit SWF ADPCM, 22.05 kHz mono           (SoundFormat 1)
  stereo_lr  0.6 s 440 Hz LEFT only, 0.2 s gap, 0.6 s 660 Hz RIGHT only,
             16-bit PCM 44.1 kHz STEREO: the channel-order test
  chime      timeline StartSound on frame 1 (two short notes, ADPCM 22.05 kHz)
Buttons (ActionScript 2 Sound objects, attachSound via ExportAssets):
  PCM        s1.start()            ADPCM     s2.start()
  LOOP x3    s1.start(0, 3)        STOP      stopAllSounds()
  STEREO     s3.start()            VOLUME    s1.setVolume(25 / 100) toggle, then start
  PAN L / PAN R  s2.setPan(-100 / 100), then start
trace(): "SNDA <action>" for every button; the text field `status` shows it.
Note (Flash semantics, reproduced by Ruffle): `new Sound()` without a target
clip controls the GLOBAL sound transform, so setPan/setVolume affect every
sound; the buttons therefore reset the pan before playing.
"""
import importlib.util
import struct
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
proj = here.parents[1]
sys.path.insert(0, str(proj / 'tools'))
import swfgen as S  # noqa: E402
import audiogen as A  # noqa: E402

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm

W, H, FPS = 640, 480, 30
FONT = 1


def sounds():
    t = b''
    a = A.tone(440, 0.5, 44100, amp=0.5)
    t += A.define_sound(100, 3, 44100, False, len(a), A.pcm16le(a))
    b = A.tone(550, 0.5, 22050, amp=0.5, harmonics=(1.0, 0.3))
    data, _ = A.adpcm(b)
    t += A.define_sound(101, 1, 22050, False, len(b), data)
    left = A.concat(A.tone(440, 0.6, 44100, amp=0.5), A.silence(0.8, 44100))
    right = A.concat(A.silence(0.8, 44100), A.tone(660, 0.6, 44100, amp=0.5))
    t += A.define_sound(102, 3, 44100, True, len(left), A.pcm16le(left, right))
    c = A.concat(A.tone(880, 0.12, 22050, amp=0.35), A.tone(1320, 0.2, 22050, amp=0.35))
    data, _ = A.adpcm(c)
    t += A.define_sound(103, 1, 22050, False, len(c), data)
    t += A.export_assets([(100, 'pcm440'), (101, 'adpcm550'), (102, 'stereo_lr')])
    return t


def make_sound(a, var, linkage):
    # var = new Sound(); var.attachSound(linkage);
    a.push(var, 0, 'Sound').new_object().setvar()
    a.push(linkage, 1, var).getvar().push('attachSound').callmethod().raw(0x17)


def call(a, var, method, *args):
    a.push(*reversed(args), len(args), var).getvar().push(method).callmethod().raw(0x17)


def status(a, text):
    a.push('status', text).setvar()
    a.push('SNDA ' + text).trace()


def build():
    t = S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes([0x14, 0x1c, 0x30]))
    t += S.define_font2_device(FONT, '_sans')
    t += sounds()
    t += S.define_edit_text(10, 0, 0, 640, 50, FONT, 32, (255, 210, 64), 'WiiFlash Sound Test A (AVM1)', align=2)
    t += S.define_edit_text(11, 20, 0, 620, 70, FONT, 14, (220, 230, 240),
                            'ActionScript 2 Sound objects: PCM + ADPCM event sounds. A chime plays on load.\r'
                            'STEREO: 440 Hz must come from the LEFT speaker, then 660 Hz from the RIGHT.',
                            align=2, multiline=True)
    t += S.define_edit_text(12, 0, 0, 600, 36, FONT, 22, (160, 255, 160), '', var='status')
    buttons = [  # (label, action builder)
        ('PCM 440', lambda a: (call(a, 's1', 'setPan', 0), call(a, 's1', 'start'), status(a, 'PCM 440 Hz'))),
        ('ADPCM 550', lambda a: (call(a, 's2', 'setPan', 0), call(a, 's2', 'start'), status(a, 'ADPCM 550 Hz'))),
        ('LOOP x3', lambda a: (call(a, 's1', 'setPan', 0), call(a, 's1', 'start', 0, 3), status(a, 'PCM loop x3'))),
        ('STOP', lambda a: (a.raw(0x09), status(a, 'stopAllSounds'))),
        ('STEREO', lambda a: (call(a, 's3', 'setPan', 0), call(a, 's3', 'start'), status(a, 'STEREO: left 440, then right 660'))),
        ('VOLUME', None),
        ('PAN L', lambda a: (call(a, 's2', 'setPan', -100), call(a, 's2', 'start'), status(a, 'ADPCM pan LEFT'))),
        ('PAN R', lambda a: (call(a, 's2', 'setPan', 100), call(a, 's2', 'start'), status(a, 'ADPCM pan RIGHT'))),
    ]
    bid = 20
    for i, (label, fn) in enumerate(buttons):
        t += S.define_edit_text(200 + i, 0, 0, 180, 36, FONT, 20, (255, 255, 255), label, align=2)
        a = Asm()
        if fn is None:
            # vol = (vol == 100) ? 25 : 100; s1.setVolume(vol); s1.start();
            a.push('vol').getvar().push(100).raw(0x49).not_().if_('to100')
            a.push('vol', 25).setvar().jump('set')
            a.label('to100')
            a.push('vol', 100).setvar()
            a.label('set')
            a.push('vol').getvar().push(1, 's1').getvar().push('setVolume').callmethod().raw(0x17)
            call(a, 's1', 'setPan', 0)
            call(a, 's1', 'start')
            a.push('status', 'PCM volume ', 'vol').getvar().add2().push('%').add2().setvar()
            a.push('SNDA volume ', 'vol').getvar().add2().trace()
        else:
            fn(a)
        t += I.button(bid + i, 40 + 3 * i, 200 + i, 180, 50, ((40, 70, 160), (70, 110, 230), (20, 40, 110)),
                      a.assemble())
    # frame 1
    a = Asm()
    make_sound(a, 's1', 'pcm440')
    make_sound(a, 's2', 'adpcm550')
    make_sound(a, 's3', 'stereo_lr')
    a.push('vol', 100).setvar()
    a.push('status', 'Ready - chime played on load').setvar()
    a.push('SNDA READY').trace()
    a.stop()
    t += I.do_action(a)
    t += A.start_sound(103)
    t += S.place(1, char=10, mtx=S.matrix(tx=0, ty=24 * 20))
    t += S.place(2, char=11, mtx=S.matrix(tx=0, ty=74 * 20))
    t += S.place(3, char=12, mtx=S.matrix(tx=20 * 20, ty=420 * 20))
    for i in range(len(buttons)):
        x = 60 + (i % 3) * 190
        y = 170 + (i // 3) * 75
        t += S.place(10 + i, char=bid + i, mtx=S.matrix(tx=x * 20, ty=y * 20))
    t += S.tag(1, b'')
    return S.swf(8, W, H, FPS, 1, t)


if __name__ == '__main__':
    out = Path(sys.argv[1])
    out.write_bytes(build())
    print(out, out.stat().st_size, 'bytes')
