"""Mission 51: original CC0 AVM1 probe for onClipEvent(load) after unloadMovie(). Writes games/unload_load_m51_v6.swf
and _v8.swf (8 frames). Frame 1 places two timeline clips with onClipEvent(load/unload/enterFrame) handlers that count
into _root variables: 'kid' is unloaded with kid.unloadMovie() on frame 2, 'kid2' with the global unloadMovie (GetURL2
with an empty URL) on frame 3. Every frame traces the counters, typeof and _currentframe. The pattern is the one Stick
Madness 2 uses (an enemy registers itself in onClipEvent(load) and unregisters after unloadMovie()). A second 'load'
after the unload is what M50 did; the M51 regression compares M51, M51 with WIIFLASH_M51_OFF and frozen M50/M49."""
from pathlib import Path
import struct
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
source = (H / 'tools/build-avm1-workloads.py').read_text()
exec(source[:source.index('setup=SV(')], ns)
A, P, V, M, SV, CALL, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'CALL', 'TR']]
POP = A(0x17)


def trace(v): return v + A(0x26)
def string(v): return v + A(0x4b)
def plus(a, b): return a + b + A(0x47)
def label(text, v): return trace(plus(P(text + ':'), string(v)))
def inc(n): return SV(n, plus(V(n), P(1)))


LOAD, ENTER, UNLOAD = 1 << 0, 1 << 1, 1 << 2


def clip_actions(version, events):
    wide = version >= 6
    allf = 0
    recs = b''
    for flags, code in events:
        allf |= flags
        code += b'\0'
        recs += (struct.pack('<I', flags) if wide else struct.pack('<H', flags)) + struct.pack('<I', len(code)) + code
    head = struct.pack('<H', 0) + (struct.pack('<I', allf) if wide else struct.pack('<H', allf))
    return head + recs + (struct.pack('<I', 0) if wide else struct.pack('<H', 0))


def place_with_actions(version, depth, char, name, events):
    body = bytes([0x80 | 0x20 | 0x02]) + struct.pack('<HH', depth, char) + name.encode() + b'\0'
    return s.tag(26, body + clip_actions(version, events))


def report(n):
    c = TR(f'--- m51 frame {n}')
    for k in ('kid', 'kid2'):
        c += label(f'{n} {k} loads', V(k + 'Loads')) + label(f'{n} {k} unloads', V(k + 'Unloads'))
        c += label(f'{n} {k} enterFrames', V(k + 'Enters'))
        c += label(f'{n} {k} typeof', V(k) + A(0x44)) + label(f'{n} {k} frame', M(V(k), '_currentframe'))
    return c


def build(version):
    sq = s.Shape()
    f = sq.solid((40, 160, 220))
    sq.path(f, 0, (0, 0), [('L', 30, 0), ('L', 30, 30), ('L', 0, 30), ('L', 0, 0)])
    tags = s.tag(9, b'\x20\x30\x40') + sq.encode(1)
    sprite = s.place(1, char=1, mtx=s.matrix()) + s.tag(1, b'') + s.tag(1, b'') + s.tag(1, b'')
    tags += s.tag(39, struct.pack('<HH', 2, 3) + sprite + s.tag(0, b''))
    init = b''.join(SV(k + x, P(0)) for k in ('kid', 'kid2') for x in ('Loads', 'Unloads', 'Enters'))
    tags += s.tag(12, TR(f'--- m51 unload/load probe v{version}') + init + b'\0')
    for depth, k in ((1, 'kid'), (2, 'kid2')):
        tags += place_with_actions(version, depth, 2, k, [
            (LOAD, inc('_root.' + k + 'Loads') + trace(P(k + ' onClipEvent(load)'))),
            (UNLOAD, inc('_root.' + k + 'Unloads') + trace(P(k + ' onClipEvent(unload)'))),
            (ENTER, inc('_root.' + k + 'Enters'))])
    tags += s.tag(12, report(1) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, report(2) + CALL(V('kid'), 'unloadMovie') + POP + TR('2 kid.unloadMovie() done') + b'\0') + s.tag(1, b'')
    get_url2_unload = P('', 'kid2') + A(0x9a, b'\x40')  # unloadMovie("kid2"): GetURL2 url "", target = sprite kid2
    tags += s.tag(12, report(3) + get_url2_unload + TR('3 unloadMovie(kid2) done') + b'\0') + s.tag(1, b'')
    for n in range(4, 9):
        tags += s.tag(12, report(n) + (A(0x07) if n == 8 else b'') + b'\0') + s.tag(1, b'')
    return s.swf(version, 640, 480, 30, 8, tags)


for v in (6, 8):
    (H / 'games' / f'unload_load_m51_v{v}.swf').write_bytes(build(v))
print('m51 fixtures built')
