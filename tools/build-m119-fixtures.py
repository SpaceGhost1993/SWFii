r"""Mission 119 (S6): original CC0 fixtures for external MP3 streaming, written by this project's own tools
(audiogen.py constructed MP3 frames, abcgen_m119.py for AS3, AVM1 bytecode for AS2).

  python -I tools\build-m119-fixtures.py [--out <new folder>]     (default games-m119; never overwrites)

  m119_as3\main.swf + music.mp3   AS3 Sound.load: open/progress/id3/complete events, length, bytesLoaded/Total, two
                                  channels (play(0) and play(2000,1)), position, SoundTransform, stop, play(5000,2),
                                  extract, SoundMixer.stopAll, a missing file (ioError) - every result traced
  m119_as2\main.swf + music.mp3   AS2 loadSound (event and streaming flag): onLoad/onID3, duration, position, start(2,2),
                                  setVolume/setPan, stop, a missing file (onLoad false) - every result traced
  m119_bytes\main.swf + music.mp3 AS3 URLLoader (binary) + Sound.loadCompressedDataFromByteArray, play(1000), stop
  m119_many\main.swf + 10 MP3s    AS3: ten different files loaded and played at once (the stream limit is 8)

music.mp3: a 20 s constructed melody (MPEG-1 Layer III, 44.1 kHz mono, 128 kbit/s) with an ID3v2.3 title tag.
The traces are compared between streaming on and off (WIIFLASH_M119_MP3STREAM_OFF=1) by tools/check-m119-stream.py.
"""
import struct
import sys
from pathlib import Path

H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
import audiogen as AG  # noqa: E402
import swfgen as S  # noqa: E402
from abcgen_m119 import Abc  # noqa: E402

OUT = Path(sys.argv[sys.argv.index('--out') + 1]).resolve() if '--out' in sys.argv else H / 'games-m119'


def id3v23(title):
    body = b'\x00' + title.encode('latin-1')
    frame = b'TIT2' + struct.pack('>I', len(body)) + b'\x00\x00' + body
    size = len(frame)
    syn = bytes([(size >> 21) & 0x7F, (size >> 14) & 0x7F, (size >> 7) & 0x7F, size & 0x7F])
    return b'ID3\x03\x00\x00' + syn + frame


def melody_mp3(title, secs=20.0, base=9):
    notes = []
    lines = [base, base + 2, base + 4, base + 5, base + 7, base + 5, base + 4, base + 2]
    t = 0.0
    i = 0
    while t < secs:
        notes.append((lines[i % len(lines)], 0.25, 210))
        t += 0.25
        i += 1
    return id3v23(title) + AG.mp3_frames(AG.mp3_melody(notes))


def swf(body_tags, as3):
    t = S.tag(69, struct.pack('<I', 0x08 if as3 else 0))     # FileAttributes (ActionScript 3 flag)
    t += S.tag(9, bytes((30, 40, 70)))
    t += body_tags
    t += S.tag(1, b'')                                         # ShowFrame
    return S.swf(13 if as3 else 8, 640, 480, 30, 1, t)   # 13 = Flash Player 11 APIs (loadCompressedDataFromByteArray)


# ------------------------------------------------------------------ AS3
def as3_main():
    a = Abc()
    for v in ('snd', 'bad', 'ch1', 'ch2', 'ch3', 'ba'):
        a.slot(v)
    snd = a.get('snd')

    def listener(code):
        return a.newfunction(code, params=1)

    steps = []

    def timer(ms, code):
        # one step at the frame of `ms` (30 fps), run by the enterFrame listener below
        steps.append(a.at('n', ms * 30 // 1000, code))
        return b''

    def pos(ch):
        return a.int_(a.getprop('position') if ch is None else a.get(ch) + a.getprop('position'), 100)

    def on(obj, ev, code):
        return a.callvoid(obj, 'addEventListener', a.str_(ev), listener(code))

    complete = (
        a.trace_(a.str_('complete length='), a.int_(snd + a.getprop('length')),
                 a.str_(' bytes='), snd + a.getprop('bytesLoaded'), a.str_('/'), snd + a.getprop('bytesTotal'))
        + a.set('ch1', a.callprop(snd, 'play', a.num(0)))
        + a.set('ch2', a.callprop(snd, 'play', a.num(2000), a.num(1)))
        + a.trace_(a.str_('playing ch1='), pos('ch1'), a.str_(' ch2='), pos('ch2'))
    )
    code = a.set('snd', a.construct('Sound', 'flash.media'))
    code += on(snd, 'open', a.trace_(a.str_('open')))
    code += on(snd, 'progress', a.trace_(a.str_('progress '), a.getlocal1() + a.getprop('bytesLoaded'), a.str_('/'),
                                         a.getlocal1() + a.getprop('bytesTotal')))
    code += on(snd, 'id3', a.trace_(a.str_('id3 songName='), snd + a.getprop('id3') + a.getprop('songName')))
    code += on(snd, 'complete', complete)
    code += a.callvoid(snd, 'load', a.construct('URLRequest', 'flash.net', a.str_('music.mp3')))
    code += a.set('bad', a.construct('Sound', 'flash.media'))
    code += on(a.get('bad'), 'ioError', a.trace_(a.str_('missing: ioError')))
    code += on(a.get('bad'), 'complete', a.trace_(a.str_('missing: complete?!')))
    code += a.callvoid(a.get('bad'), 'load', a.construct('URLRequest', 'flash.net', a.str_('missing.mp3')))
    code += timer(1000, a.trace_(a.str_('t1 ch1='), pos('ch1'), a.str_(' ch2='), pos('ch2')))
    code += timer(1500, a.setmember(a.get('ch1'), 'soundTransform', a.construct('SoundTransform', 'flash.media', a.num(0.5), a.num(-1)))
                  + a.callvoid(a.get('ch2'), 'stop')
                  + a.trace_(a.str_('t2 ch2 stopped at '), pos('ch2'), a.str_(' ch1 volume='),
                             a.get('ch1') + a.getprop('soundTransform') + a.getprop('volume')))
    code += timer(2500, a.set('ch3', a.callprop(snd, 'play', a.num(5000), a.num(2)))
                  + a.set('ba', a.construct('ByteArray', 'flash.utils'))
                  + a.callvoid(snd, 'extract', a.get('ba'), a.num(100))
                  + a.trace_(a.str_('t3 ch3='), pos('ch3'), a.str_(' extract bytes='), a.get('ba') + a.getprop('length')))
    code += timer(4000, a.trace_(a.str_('t4 ch1='), pos('ch1'), a.str_(' ch3='), pos('ch3'))
                  + a.callvoid(a.getlex('SoundMixer', 'flash.media'), 'stopAll')
                  + a.trace_(a.str_('t4 stopAll')))
    a.slot('n')
    a.slot('ef')
    tickf = a.set('n', a.get('n') + a.num(1) + a.add()) + b''.join(steps)
    code += a.set('n', a.num(0))
    code += a.set('ef', a.construct('Shape', 'flash.display'))
    code += a.callvoid(a.get('ef'), 'addEventListener', a.str_('enterFrame'), a.newfunction(tickf, params=1))
    code += a.trace_(a.str_('M119 AS3 fixture started'))
    a.script(code)
    return swf(a.doabc_tag(), True)


def as3_bytes():
    """URLLoader (binary) -> Sound.loadCompressedDataFromByteArray -> play; length, position, stop."""
    a = Abc()
    for v in ('ld', 'snd', 'ch', 'n', 'ef'):
        a.slot(v)
    steps = []
    done = (a.set('snd', a.construct('Sound', 'flash.media'))
            + a.callvoid(a.get('snd'), 'loadCompressedDataFromByteArray', a.get('ld') + a.getprop('data'),
                         a.get('ld') + a.getprop('data') + a.getprop('length'))
            + a.trace_(a.str_('bytes loaded '), a.get('ld') + a.getprop('data') + a.getprop('length'),
                       a.str_(' length='), a.int_(a.get('snd') + a.getprop('length')))
            + a.set('ch', a.callprop(a.get('snd'), 'play', a.num(1000))))
    steps.append(a.at('n', 45, a.trace_(a.str_('f45 position='), a.int_(a.get('ch') + a.getprop('position'), 100))))
    steps.append(a.at('n', 90, a.callvoid(a.get('ch'), 'stop')
                      + a.trace_(a.str_('f90 stopped at '), a.int_(a.get('ch') + a.getprop('position'), 100))))
    code = a.set('ld', a.construct('URLLoader', 'flash.net'))
    code += a.setmember(a.get('ld'), 'dataFormat', a.str_('binary'))
    code += a.callvoid(a.get('ld'), 'addEventListener', a.str_('complete'), a.newfunction(done, params=1))
    code += a.callvoid(a.get('ld'), 'load', a.construct('URLRequest', 'flash.net', a.str_('music.mp3')))
    code += a.set('n', a.num(0))
    code += a.set('ef', a.construct('Shape', 'flash.display'))
    code += a.callvoid(a.get('ef'), 'addEventListener', a.str_('enterFrame'),
                       a.newfunction(a.set('n', a.get('n') + a.num(1) + a.add()) + b''.join(steps), params=1))
    code += a.trace_(a.str_('M119 AS3 ByteArray fixture started'))
    a.script(code)
    return swf(a.doabc_tag(), True)


def as3_many(n):
    a = Abc()
    code = b''
    for i in range(n):
        v = f's{i}'
        a.slot(v)
        a.slot(f'c{i}')
        done = (a.set(f'c{i}', a.callprop(a.get(v), 'play', a.num(0)))
                + a.trace_(a.str_(f'loaded {i} length='), a.int_(a.get(v) + a.getprop('length'), 100),
                           a.str_(' channel='), a.get(f'c{i}')))
        code += a.set(v, a.construct('Sound', 'flash.media'))
        code += a.callvoid(a.get(v), 'addEventListener', a.str_('complete'), a.newfunction(done, params=1))
        code += a.callvoid(a.get(v), 'load', a.construct('URLRequest', 'flash.net', a.str_(f'm{i}.mp3')))
    a.script(code)
    return swf(a.doabc_tag(), True)


# ------------------------------------------------------------------ AS2
def A(op, b=b''):
    return bytes([op]) + (struct.pack('<H', len(b)) + b if op >= 128 else b'')


def P(*args):
    b = b''
    for v in args:
        if isinstance(v, bool):
            b += b'\5' + bytes([v])
        elif isinstance(v, int):
            b += b'\7' + struct.pack('<i', v)
        elif v is None:
            b += b'\2'
        else:
            b += b'\0' + v.encode() + b'\0'
    return A(0x96, b)


GET, SET, GM, SM, POP, TRACE, ADD2, DIV, EQ2, NOT = map(A, [0x1c, 0x1d, 0x4e, 0x4f, 0x17, 0x26, 0x47, 0x0d, 0x49, 0x12])


def V(n):
    return P(n) + GET


def M(o, n):
    return o + P(n) + GM


def SV(n, v):
    return P(n) + v + SET


def SMEM(o, n, v):
    return o + P(n) + v + SM


def NEW(n):
    return P(0, n) + A(0x40)


def CALL(o, n, *args):
    return b''.join(reversed(args)) + P(len(args)) + o + P(n) + A(0x52)


def CALLV(o, n, *args):
    return CALL(o, n, *args) + POP


def CALLF(n, *args):
    return b''.join(reversed(args)) + P(len(args), n) + A(0x3d)


def FN(code, *params):
    b = b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return A(0x9b, b + struct.pack('<H', len(code))) + code


def TR(*parts):
    e = parts[0]
    for p in parts[1:]:
        e += p + ADD2
    return e + TRACE


def S_(t):
    return P(t)


def FLOOR100(x):
    return CALL(V('Math'), 'floor', x + P(100) + DIV)


def as2_main():
    s = V('s')
    code = SV('s', NEW('Sound'))
    code += SMEM(s, 'onLoad', FN(TR(S_('onLoad '), V('ok'), S_(' duration='), M(V('s'), 'duration'),
                                    S_(' bytesTotal='), CALL(V('s'), 'getBytesTotal'))
                                 + TR(S_('id3 songname='), M(M(V('s'), 'id3'), 'songname'))
                                 + CALLV(V('s'), 'start', P(0), P(1)), 'ok'))
    code += SMEM(s, 'onID3', FN(TR(S_('onID3 songname='), M(M(V('s'), 'id3'), 'songname'))))
    code += SMEM(s, 'onSoundComplete', FN(TR(S_('onSoundComplete'))))
    code += CALLV(s, 'loadSound', P('music.mp3'), P(False))
    code += SV('m', NEW('Sound'))
    code += SMEM(V('m'), 'onLoad', FN(TR(S_('missing onLoad '), V('ok')), 'ok'))
    code += CALLV(V('m'), 'loadSound', P('missing.mp3'), P(False))
    code += SV('st', NEW('Sound'))
    code += SMEM(V('st'), 'onLoad', FN(TR(S_('streaming-flag onLoad '), V('ok'), S_(' duration='), M(V('st'), 'duration')), 'ok'))
    code += CALLV(V('st'), 'loadSound', P('music.mp3'), P(True))

    steps = []

    def after(ms, body):
        # one step at the frame of `ms` (30 fps), run by _root.onEnterFrame below
        steps.append(V('n') + P(ms * 30 // 1000) + EQ2 + NOT + A(0x9d, struct.pack('<h', len(body))) + body)
        return b''

    code += after(1000, TR(S_('t1 position='), FLOOR100(M(V('s'), 'position')), S_(' st='), FLOOR100(M(V('st'), 'position'))))
    code += after(1500, CALLV(V('s'), 'setVolume', P(50)) + CALLV(V('s'), 'setPan', P(-100))
                  + TR(S_('t2 volume='), CALL(V('s'), 'getVolume'), S_(' pan='), CALL(V('s'), 'getPan')))
    code += after(2000, CALLV(V('s'), 'stop') + CALLV(V('st'), 'stop') + TR(S_('t3 stopped position='), FLOOR100(M(V('s'), 'position'))))
    code += after(2500, CALLV(V('s'), 'start', P(2), P(2)) + TR(S_('t4 start(2,2)')))
    code += after(3500, TR(S_('t5 position='), FLOOR100(M(V('s'), 'position'))))
    code += SV('n', P(0))
    code += SMEM(V('_root'), 'onEnterFrame', FN(SV('n', V('n') + P(1) + ADD2) + b''.join(steps)))
    code += TR(S_('M119 AS2 fixture started'))
    return swf(S.tag(12, code + b'\0'), False)


def main():
    if OUT.exists():
        sys.exit(f'{OUT} exists; give a new --out folder')
    music = melody_mp3('M119 CC0 tune')
    for name, data, extra in (('m119_as3', as3_main(), {}), ('m119_as2', as2_main(), {}), ('m119_bytes', as3_bytes(), {}),
                              ('m119_many', as3_many(10), {f'm{i}.mp3': melody_mp3(f'tune {i}', 12.0, 5 + i) for i in range(10)})):
        d = OUT / name
        d.mkdir(parents=True)
        (d / 'main.swf').write_bytes(data)
        if name != 'm119_many':
            (d / 'music.mp3').write_bytes(music)
        for k, v in extra.items():
            (d / k).write_bytes(v)
        print(name, len(data), 'bytes', sorted(p.name for p in d.iterdir()))
    (OUT / 'FIXTURES_LICENSE.txt').write_text('Mission 119 fixtures: original works made by this project\'s tools; CC0 1.0 (public domain).\n')


if __name__ == '__main__':
    main()
