r"""Mission 113: original CC0 synthetic SWFs for the SM63 "render cliff" (glyph coverage rebuilt every frame for text that
moves by sub-pixel amounts, e.g. text placed in a scrolling level). Writes tests/m113/:
  cliff_text_m113.swf  450x300 @ 32 fps (as SM63), AVM1 v8. Frame 1 makes a clip 'w' with 6 text fields (about 130
                       glyphs, device font = the embedded default font, so glyph shapes) and a still HUD text field at the
                       root. Frames 2..3 loop: w moves by (-0.35, +0.15) px per frame and wraps (sub-pixel phases change
                       every frame, as a scrolling camera does); every 40 frames w stops for 8 frames (camera still: cache
                       hits); a third clip 's' is scaled a little every frame (matrix change other than translation).
  cliff_many_m113.swf  same, 14 moving text fields (about 400 glyphs; more glyph instances than the 256-entry cache).
No game content is used.
"""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
src = (H / 'tools/build-avm1-workloads.py').read_text()
exec(src[:src.index('setup=SV(')], ns)
A, P, V, SV, SMEM, NEW, CALL, TR, M = [ns[n] for n in ['A', 'P', 'V', 'SV', 'SMEM', 'NEW', 'CALL', 'TR', 'M']]
POP, TRACE, GET, SET = A(0x17), A(0x26), A(0x1c), A(0x1d)
_P = P


def P(*args):
    # + doubles (push type 6: the two 32-bit halves swapped)
    out = b''
    for v in args:
        if isinstance(v, float):
            d = struct.pack('<d', v)
            out += A(0x96, bytes([6]) + d[4:] + d[:4])
        else:
            out += _P(v)
    return out
ADD2, SUB, MUL, LESS2, NOT, MOD, INC = A(0x47), A(0x0b), A(0x0c), A(0x48), A(0x12), A(0x3f), A(0x50)
LINES = ['The quick brown fox jumps over', 'the lazy dog 0123456789 coins',
         'Hint: press A to jump, B to run', 'Welcome to the test level here',
         'abcdefghijklmnopqrstuvwxyz ABC', 'DEFGHIJKLMNOPQRSTUVWXYZ !?.,;:']


def IF(cond, body):
    # if (cond) body  ==  cond NOT If(skip body)
    return cond + NOT + A(0x9d, struct.pack('<h', len(body))) + body


def frame1(n):
    g = SV('w', CALL(V('_root'), 'createEmptyMovieClip', P('w'), P(10)))
    g += SV('s', CALL(V('_root'), 'createEmptyMovieClip', P('s'), P(11)))
    g += SMEM(V('w'), '_x', P(20.0)) + SMEM(V('w'), '_y', P(20.0)) + SMEM(V('s'), '_x', P(30.0)) + SMEM(V('s'), '_y', P(240.0))
    for i in range(n):
        name = f't{i}'
        g += CALL(V('w'), 'createTextField', P(name), P(i + 1), P(0), P(i * 16), P(420), P(18)) + POP
        g += SMEM(M(V('w'), name), 'text', P(LINES[i % len(LINES)]))
    g += CALL(V('s'), 'createTextField', P('st'), P(1), P(0), P(0), P(300), P(20)) + POP
    g += SMEM(M(V('s'), 'st'), 'text', P('Scaled text 1234'))
    g += CALL(V('_root'), 'createTextField', P('hud'), P(20), P(300), P(4), P(140), P(20)) + POP
    g += SMEM(V('hud'), 'text', P('= 17 still HUD'))
    g += SV('f', P(0)) + TR('cliff_m113 start')
    return g


def frame2():
    g = SV('f', V('f') + INC)
    # move except during the "camera still" window (f mod 40 < 8)
    mv = SMEM(V('w'), '_x', M(V('w'), '_x') + P(0.35) + SUB) + SMEM(V('w'), '_y', M(V('w'), '_y') + P(0.15) + ADD2)
    g += IF(V('f') + P(40) + MOD + P(8) + LESS2 + NOT, mv)
    g += IF(M(V('w'), '_x') + P(-60) + LESS2, SMEM(V('w'), '_x', P(20.0)) + SMEM(V('w'), '_y', P(20.0)))
    g += SMEM(V('s'), '_xscale', P(100) + V('f') + P(10) + MOD + P(0.7) + MUL + ADD2)
    return g


def frame3():
    return A(0x81, struct.pack('<H', 1)) + A(0x06)  # GotoFrame(index 1 = frame 2), Play


def build(name, n):
    tags = s.tag(9, b'\x20\x30\x40')
    tags += s.tag(12, frame1(n) + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame2() + b'\0') + s.tag(1, b'')
    tags += s.tag(12, frame3() + b'\0') + s.tag(1, b'')
    out = H / 'tests/m113' / name
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(8, 450, 300, 32, 3, tags))
    print(out, out.stat().st_size)


build('cliff_text_m113.swf', 6)
build('cliff_many_m113.swf', 14)
