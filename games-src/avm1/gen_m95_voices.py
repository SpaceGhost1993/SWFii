"""Mission 95 audio fixture (original, CC0): the event-sound voice limit, its saturation and its recovery.

voices_m95.swf  SWF 8, 100x100, 30 fps, 200 frames. One exported uncompressed 16-bit mono 22,050 Hz sound "blip":
                0.1 s of a 880 Hz tone, then 2.7 s of silence (2.8 s in all; the shape of a typical game "coin" sound
                with a long silent tail). Uses only Sound objects (no timeline sounds):
                  frame 1      40 Sound objects s0..s39 attach "blip"; all 40 call start() in the same frame
                  frame 10     trace each object's position (a started voice has moved, a refused one is still 0)
                  frames 100.. (all first voices have ended) one more start per frame: t0..t39 on frames 100..139
                  frame 150    trace the positions of t0..t39
                  frame 199    trace the positions of s0..s39 and t0..t39 (duration reached or 0)
                trace lines: "V1 <i> <position>", "V2 <i> <position>", "V3 s|t <i> <position>", "VDONE".
Runs unchanged in Adobe's standalone Flash Player (reference) and in SWFii (harness trace output).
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

_spec = importlib.util.spec_from_file_location('avm1i', here / 'gen_avm1_interactive.py')
I = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(I)
Asm = I.Asm

RATE = 22050
SND = 7


def blip():
    n_tone, n_all = int(RATE * 0.1), int(RATE * 2.8)
    s = bytearray()
    for i in range(n_all):
        v = 0
        if i < n_tone:
            env = min(1.0, i / 200) * min(1.0, (n_tone - i) / 400)
            v = int(12000 * env * math.sin(2 * math.pi * 880 * i / RATE))
        s += struct.pack('<h', v)
    flags = (3 << 4) | (2 << 2) | (1 << 1) | 0  # uncompressed little-endian, 22 kHz, 16-bit, mono
    return S.tag(14, struct.pack('<HBI', SND, flags, n_all) + bytes(s))


def export(cid, name):
    return S.tag(56, struct.pack('<HH', 1, cid) + name.encode() + b'\x00')


def trace_pos(a, label, var):
    # trace(label + var.position)
    a.push(label).push(var).getvar().push('position').getmember().raw(0x21).raw(0x26)


def build():
    t = blip() + export(SND, 'blip')
    a = Asm()
    for i in range(40):
        v = 's%d' % i
        a.push(v, 0, 'Sound').raw(0x40).setvar()
        a.push('blip', 1, v).getvar().push('attachSound').callmethod().raw(0x17)
    for i in range(40):
        a.push(0, 's%d' % i).getvar().push('start').callmethod().raw(0x17)
    t += I.do_action(a) + S.tag(1, b'')
    for fr in range(1, 200):
        a = Asm()
        if fr == 9:
            for i in range(40):
                trace_pos(a, 'V1 %d ' % i, 's%d' % i)
        if 99 <= fr < 139:
            i = fr - 99
            v = 't%d' % i
            a.push(v, 0, 'Sound').raw(0x40).setvar()
            a.push('blip', 1, v).getvar().push('attachSound').callmethod().raw(0x17)
            a.push(0, v).getvar().push('start').callmethod().raw(0x17)
        if fr == 149:
            for i in range(40):
                trace_pos(a, 'V2 %d ' % i, 't%d' % i)
        if fr == 198:
            for i in range(40):
                trace_pos(a, 'V3 s %d ' % i, 's%d' % i)
                trace_pos(a, 'V3 t %d ' % i, 't%d' % i)
            a.push('VDONE').raw(0x26)
            a.raw(0x07)  # stop
        t += (I.do_action(a) if a.assemble() else b'') + S.tag(1, b'')
    return S.swf(8, 100, 100, 30, 200, t)


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else proj / 'tests' / 'm95'
    out.mkdir(parents=True, exist_ok=True)
    (out / 'voices_m95.swf').write_bytes(build())
    print('voices_m95.swf', (out / 'voices_m95.swf').stat().st_size)
