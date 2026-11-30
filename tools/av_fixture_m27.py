"""Mission 27: builds games/av_check_m27.swf. 800x600, the same stage as Chronotron, so it has the same scale and the same pillarboxes in 16:9.
Picture: black bars on white whose left and right edges step through fractions of a pixel, horizontal bars the same way, hairlines and 1 and 2 px strokes.
Sound: every 6 s, two quiet tones that fit together, then two loud tones whose sum goes beyond full scale. M25 and M26 wrap on the loud pair, M27 saturates."""
import sys
from pathlib import Path

H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
import audiogen as AU  # noqa: E402
import cull_fixture_m26 as C  # noqa: E402

s, B, call, poly = C.s, C.B, C.call, C.poly
VBARS = [(40 + i * 44, 40 + i * 0.1) for i in range(16)]  # (slot x, left edge x with a growing fraction)
HBARS = [(40, 300 + i * 18 + i * 0.1) for i in range(8)]


def build():
    b = B()
    # Tall black bars: the edge's fraction of a pixel changes from bar to bar.
    for i, (_, x) in enumerate(VBARS):
        b.box(round(x + i * 44 - i * 0.1 * 0, 3), 40, round(x + i * 44 + 22, 3), 280, 0x000000)
    # Wide black bars: the same for horizontal edges.
    for _, y in HBARS:
        b.box(40, round(y, 3), 360, round(y + 8, 3), 0x000000)
    # Strokes, thin to thick, straight and sloped, like an outline around a figure.
    for i, w in enumerate((0, 1, 2, 3)):
        o = b.clip()
        b.c += call(o, 'lineStyle', w, 0x000000, 100)
        y = 310 + i * 40
        b.c += poly(o, [(400, y), (760, y)]) + poly(o, [(400, y + 8), (760, y + 30)]) + poly(o, [(420 + i * 90, 305), (432 + i * 90, 470)])
    # A filled red figure with a black outline at a fractional place.
    o = b.clip()
    b.c += call(o, 'lineStyle', 2, 0x000000, 100) + call(o, 'beginFill', 0xC02020, 100)
    b.c += poly(o, [(200.3, 480.2), (300.7, 480.2), (320.4, 560.6), (180.1, 560.6), (200.3, 480.2)]) + call(o, 'endFill')
    rate = 44100
    quiet = AU.tone(440, 2.5, rate, amp=0.35)
    quiet2 = AU.tone(660, 2.5, rate, amp=0.35)
    loud = AU.tone(440, 2.5, rate, amp=0.75)
    loud2 = AU.tone(660, 2.5, rate, amp=0.75)
    tags = s.tag(9, bytes((255, 255, 255)))
    for sid, t in ((1, quiet), (2, quiet2), (3, loud), (4, loud2)):
        tags += AU.define_sound(sid, 3, rate, False, len(t), AU.pcm16le(t))
    tags += s.tag(12, b.c + b'\0')
    frames = 180
    for f in range(frames):
        if f == 0:
            tags += AU.start_sound(1) + AU.start_sound(2)
        if f == 90:
            tags += AU.start_sound(3) + AU.start_sound(4)
        tags += s.tag(1, b'')
    p = H / 'games/av_check_m27.swf'
    p.write_bytes(s.swf(8, 800, 600, 30, frames, tags))
    return p


if __name__ == '__main__':
    print(build())
