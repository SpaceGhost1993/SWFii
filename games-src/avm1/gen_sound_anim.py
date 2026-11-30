"""Source of sound_anim_stream.swf - TEST C: audio + animation (AVM1, SWF 8), CC0.

* A 60-frame (2 s at 30 fps) looping timeline with an MP3 STREAM sound
  (SoundStreamHead2 + one SoundStreamBlock per frame, as the Flash IDE exports
  timeline music): a 10-note melody, one note every 6 frames.
* A BEAT box changes colour exactly on the frames where a note starts, so
  audio/video sync can be judged by eye and ear.
* Animated shapes (moving balls, rotating bar) driven by the timeline.
* Two moving target buttons with DefineButtonSound: rollover plays a soft
  tick (ADPCM), pressing plays a "pop" (PCM). on(release) counts hits and
  updates the text; trace "SNDC HIT n".
"""
import importlib.util
import math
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

W, H, FPS, FRAMES = 640, 480, 30, 60
FONT = 1
NOTE_FRAMES = 6
MELODY = [11, 14, 17, 14, 22, 17, 14, 11, 9, 11]


def circle_shape(sid, r, colour):
    s = S.Shape()
    f = s.solid(colour)
    k = 0.4142 * r
    # 8 quadratic segments approximating a circle, starting at (r, 0)
    pts = []
    for i in range(8):
        a0 = i * math.pi / 4
        a1 = (i + 1) * math.pi / 4
        am = (a0 + a1) / 2
        cr = r / math.cos(math.pi / 8)
        pts.append(('Q', round(cr * math.cos(am)), round(cr * math.sin(am)), round(r * math.cos(a1)), round(r * math.sin(a1))))
    del k
    s.path(f, 0, (r, 0), pts)
    return s.encode(sid)


def build():
    t = S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes([0x10, 0x18, 0x28]))
    t += S.define_font2_device(FONT, '_sans')
    # ---- sounds: pop (PCM) and tick (ADPCM) for the buttons
    pop = A.concat(A.tone(1200, 0.08, 44100, amp=0.6, attack=0.002, release=0.06),
                   A.tone(900, 0.06, 44100, amp=0.4, attack=0.002, release=0.05))
    t += A.define_sound(100, 3, 44100, False, len(pop), A.pcm16le(pop))
    tick = A.tone(2000, 0.03, 22050, amp=0.25, attack=0.002, release=0.02)
    data, _ = A.adpcm(tick)
    t += A.define_sound(101, 1, 22050, False, len(tick), data)
    # ---- texts and shapes
    t += S.define_edit_text(10, 0, 0, 640, 44, FONT, 28, (255, 210, 64), 'WiiFlash Sound Test C - audio + animation', align=2)
    t += S.define_edit_text(11, 20, 0, 620, 60, FONT, 14, (220, 230, 240),
                            'Timeline MP3 stream music (2 s loop). The BEAT box changes colour on every note.\r'
                            'Click the moving targets: rollover = tick, press = pop.', align=2, multiline=True)
    t += S.define_edit_text(12, 0, 0, 600, 34, FONT, 22, (160, 255, 160), '', var='status')
    t += S.define_edit_text(13, 0, 0, 90, 30, FONT, 18, (0, 0, 0), 'BEAT', align=2)
    t += I.rect_shape(20, 90, 60, (255, 80, 80), (3, (255, 255, 255)))
    t += I.rect_shape(21, 90, 60, (80, 160, 255), (3, (255, 255, 255)))
    t += I.rect_shape(22, 160, 14, (255, 220, 60))
    for i, c in enumerate([(255, 120, 40), (60, 220, 120), (200, 80, 255)]):
        t += circle_shape(30 + i, 18, c)
    # targets: buttons with sounds
    t += S.define_edit_text(14, 0, 0, 100, 30, FONT, 18, (255, 255, 255), 'HIT', align=2)
    for k, base in enumerate((40, 50)):
        a = Asm()
        a.push('hits', 'hits').getvar().increment().setvar()
        a.push('status', 'Hits: ', 'hits').getvar().add2().setvar()
        a.push('SNDC HIT ', 'hits').getvar().add2().trace()
        t += I.button(60 + k, base, 14, 100, 50, ((180, 40, 40), (240, 80, 80), (120, 20, 20)), a.assemble())
        t += A.define_button_sound(60 + k, idle_to_over_up=101, over_up_to_over_down=100)
    # ---- MP3 stream
    # note i starts at granule round(i * G): note starts land on frames 0, 6, 12, ...
    G = NOTE_FRAMES / FPS * 44100 / 576
    gran = lambda i: round(i * G)  # noqa: E731
    notes = [(MELODY[i], (gran(i + 1) - gran(i)) * 576 / 44100, 206) for i in range(len(MELODY))]
    total = FRAMES / FPS * 44100 / 576
    notes.append((None, (math.ceil(total) + 2 - gran(len(MELODY))) * 576 / 44100, 0))
    blocks, spf = A.mp3_stream_blocks(A.mp3_melody(notes), FPS)
    assert len(blocks) >= FRAMES - 1, len(blocks)
    t += A.sound_stream_head2(2, 44100, False, spf)
    # ---- frames
    for f in range(FRAMES):
        if f == 0:
            a = Asm()
            a.push('hits').getvar()
            I.push_undefined(a)
            a.raw(0x49).not_().if_('ok')
            a.push('hits', 0).setvar()
            a.push('status', 'Hits: 0').setvar()
            a.push('SNDC START').trace()
            a.label('ok')
            t += I.do_action(a)
            t += S.place(1, char=10, mtx=S.matrix(tx=0, ty=14 * 20))
            t += S.place(2, char=11, mtx=S.matrix(tx=0, ty=56 * 20))
            t += S.place(3, char=12, mtx=S.matrix(tx=20 * 20, ty=440 * 20))
        if f < len(blocks) and blocks[f]:
            t += A.sound_stream_block(blocks[f])
        # beat box: colour flips at each note start
        beat = (f // NOTE_FRAMES) % 2
        bm = S.matrix(tx=530 * 20, ty=110 * 20)
        if f % NOTE_FRAMES == 0:
            if f > 0:
                t += S.tag(28, struct.pack('<H', 10))
            t += S.place(10, char=20 + beat, mtx=bm)
            if f == 0:
                t += S.place(11, char=13, mtx=S.matrix(tx=530 * 20, ty=125 * 20))
        # rotating bar
        ang = 2 * math.pi * f / FRAMES
        c, s_ = math.cos(ang), math.sin(ang)
        bar = S.matrix(sx=c, sy=c, r0=s_, r1=-s_, tx=int((110 + -80 * c + 7 * s_) * 20), ty=int((200 + -80 * s_ - 7 * c) * 20))
        t += S.place(12, char=22 if f == 0 else None, mtx=bar, move=f > 0)
        # balls
        for i in range(3):
            x = 120 + 400 * (0.5 + 0.5 * math.sin(2 * math.pi * (f / FRAMES) * (i + 1) + i))
            y = 260 + 40 * math.cos(2 * math.pi * f / FRAMES * 2 + i)
            t += S.place(20 + i, char=30 + i if f == 0 else None, mtx=S.matrix(tx=int(x * 20), ty=int(y * 20)), move=f > 0)
        # moving targets
        for k in range(2):
            x = 60 + 420 * (0.5 + 0.5 * math.sin(2 * math.pi * f / FRAMES + k * math.pi))
            y = 330 + k * 0
            t += S.place(30 + k, char=60 + k if f == 0 else None, mtx=S.matrix(tx=int((x + k * 30) * 20), ty=int(y * 20)), move=f > 0)
        if f == FRAMES - 1:
            a = Asm()
            a.raw(0x81, struct.pack('<H', 0)).raw(0x06)  # gotoAndPlay(1)
            t += I.do_action(a)
        t += S.tag(1, b'')
    return S.swf(8, W, H, FPS, FRAMES, t)


if __name__ == '__main__':
    out = Path(sys.argv[1])
    out.write_bytes(build())
    print(out, out.stat().st_size, 'bytes')
