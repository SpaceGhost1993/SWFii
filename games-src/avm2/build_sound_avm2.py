"""Build sound_avm2_mp3.swf - TEST B (AS3 + MP3), public domain / CC0.

1. Compile SoundTestMP3.as (+ Tone440.as, Tone660.as, MusicLoop.as) with
   Ruffle's bundled asc.jar against Ruffle's playerglobal (same as Target Practice).
2. Insert three DefineSound tags (constructed MP3, tools/audiogen.py) before
   the DoABC tag and replace SymbolClass so the Sound subclasses are bound to
   them (this is what Flash/Flex [Embed] produces).
Usage: build_sound_avm2.py <playerglobal_import.abc> <asc.jar> <out.swf>
"""
import struct
import subprocess
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parents[1] / 'tools'))
import audiogen as A  # noqa: E402

pg, asc, out = sys.argv[1:4]
subprocess.run(['java', '-classpath', asc, 'macromedia.asc.embedding.Main', '-AS3', '-strict', '-optimize',
                '-import', pg, '-in', 'Tone440.as', '-in', 'Tone660.as', '-in', 'MusicLoop.as',
                '-swf', 'SoundTestMP3,640,480,30', 'SoundTestMP3.as'], cwd=here, check=True)
d = (here / 'SoundTestMP3.swf').read_bytes()
assert d[:3] == b'FWS'
nbits = d[8] >> 3
hdr_end = 8 + (5 + 4 * nbits + 7) // 8 + 4
tags = []
off = hdr_end
while off < len(d):
    start = off
    h = struct.unpack('<H', d[off:off + 2])[0]
    code, ln = h >> 6, h & 0x3F
    off += 2
    if ln == 0x3F:
        ln = struct.unpack('<I', d[off:off + 4])[0]
        off += 4
    tags.append((code, d[start:off + ln]))
    off += ln
assert [c for c, _ in tags] == [69, 72, 76, 1], [c for c, _ in tags]

low, n_low = A.mp3_tone(0.6, line=11, gain=206, fade=0.05)
high, n_high = A.mp3_tone(0.6, line=17, gain=206, fade=0.05)
melody = A.mp3_melody([(11, 0.2, 206), (14, 0.2, 206), (17, 0.2, 206), (22, 0.3, 206), (None, 0.1, 0),
                       (17, 0.2, 206), (14, 0.2, 206), (11, 0.4, 206), (None, 0.2, 0)])
mus = A.mp3_frames(melody)
n_mus = len(melody) + (len(melody) % 2)
sounds = (A.define_mp3_sound(200, low, n_low) + A.define_mp3_sound(201, high, n_high) +
          A.define_mp3_sound(202, mus, n_mus * 576))
sym = A.symbol_class([(200, 'Tone440'), (201, 'Tone660'), (202, 'MusicLoop'), (0, 'SoundTestMP3')])
body = tags[0][1] + sounds + tags[1][1] + sym + tags[3][1]
swf = bytearray(d[:hdr_end] + body)
struct.pack_into('<I', swf, 4, len(swf))
Path(out).write_bytes(swf)
print(out, len(swf), 'bytes; MP3 sounds', len(low), len(high), len(mus), 'bytes')
