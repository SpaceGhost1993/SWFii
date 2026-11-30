"""Original sound material for the WiiFlash audio tests (public domain / CC0).

Everything here is synthesised from first principles; no recordings and no
third-party audio. Provides:
  * tone/chime synthesis (pure Python),
  * SWF sound encoders: uncompressed 16-bit LE PCM (SoundFormat 3), SWF ADPCM
    (SoundFormat 1, encoder simulates Ruffle's decoder so the round trip is
    exact by construction) and MPEG-1 Layer III (SoundFormat 2),
  * SWF sound tags: DefineSound, StartSound, SoundStreamHead2/Block,
    DefineButtonSound, ExportAssets, SymbolClass.

MP3: no MP3 encoder is installed on the build PC, so the MP3 frames are
constructed directly in the frequency domain: valid MPEG-1 Layer III frames
(44.1 kHz, 128 kbit/s, mono, no CRC, no bit reservoir) whose long-block
spectrum has one Huffman-coded line per granule. A line k in subband 0 decodes
to a tone of about (k + 0.5) * 22050 / 576 Hz (k = 11 -> ~440 Hz); global_gain
sets the level per granule (envelopes). Decoding is done by Ruffle's MP3
decoder (symphonia) - see tools/audio-check.py for the PC verification.
"""
import math
import struct

# ---------------------------------------------------------------- synthesis

def tone(freq, secs, rate, amp=0.5, attack=0.01, release=0.05, harmonics=(1.0,)):
    n = int(secs * rate)
    out = []
    for i in range(n):
        t = i / rate
        env = min(1.0, t / attack if attack else 1.0, (secs - t) / release if release else 1.0)
        v = sum(h * math.sin(2 * math.pi * freq * (k + 1) * t) for k, h in enumerate(harmonics))
        out.append(amp * env * v / sum(abs(h) for h in harmonics))
    return out


def concat(*parts):
    r = []
    for p in parts:
        r += p
    return r


def silence(secs, rate):
    return [0.0] * int(secs * rate)


def to_i16(samples):
    return [max(-32768, min(32767, int(round(s * 32767)))) for s in samples]


# ---------------------------------------------------------------- PCM / ADPCM

RATE_CODE = {5512: 0, 11025: 1, 22050: 2, 44100: 3}


def pcm16le(left, right=None):
    if right is None:
        return b''.join(struct.pack('<h', s) for s in to_i16(left))
    return b''.join(struct.pack('<hh', l, r) for l, r in zip(to_i16(left), to_i16(right)))


INDEX_TABLE = {2: [-1, 2], 3: [-1, -1, 2, 4], 4: [-1, -1, -1, -1, 2, 4, 6, 8],
               5: [-1, -1, -1, -1, -1, -1, -1, -1, 1, 2, 4, 6, 8, 10, 13, 16]}
STEP_TABLE = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767]


def _delta(bits, step, mag):
    d = step >> (bits - 1)
    for b in range(bits - 1):
        if mag & (1 << b):
            d += step >> (bits - 2 - b)
    return d


class BitWriter:
    def __init__(self):
        self.bits = []

    def u(self, v, n):
        for i in range(n - 1, -1, -1):
            self.bits.append((v >> i) & 1)

    def s(self, v, n):
        self.u(v & ((1 << n) - 1), n)

    def bytes(self):
        b = self.bits + [0] * (-len(self.bits) % 8)
        return bytes(int(''.join(map(str, b[i:i + 8])), 2) for i in range(0, len(b), 8))


def adpcm(left, right=None, bits=4, state=None):
    """SWF ADPCM (Ruffle's packet layout: header, then 4095 codes per channel).
    `state` ([[sample, index], ...] per channel) carries the decoder state across
    independently-encoded chunks (stream blocks); it is updated in place."""
    chans = [to_i16(left)] + ([to_i16(right)] if right is not None else [])
    n = len(chans[0])
    w = BitWriter()
    w.u(bits - 2, 2)
    if state is None:
        state = [[0, 0] for _ in chans]  # sample, index
    sign = 1 << (bits - 1)
    decoded = [[] for _ in chans]
    for i in range(n):
        if i % 4095 == 0:
            for st in state:
                w.s(st[0], 16)
                w.u(st[1], 6)
        for c, st in enumerate(state):
            target = chans[c][i]
            step = STEP_TABLE[st[1]]
            best = None
            for code in range(1 << bits):
                mag = code & ~sign
                d = _delta(bits, step, mag)
                v = max(-32768, st[0] - d) if code & sign else min(32767, st[0] + d)
                err = abs(v - target)
                if best is None or err < best[0]:
                    best = (err, code, v, mag)
            _, code, v, mag = best
            w.u(code, bits)
            st[0] = v
            st[1] = max(0, min(88, st[1] + INDEX_TABLE[bits][mag]))
            decoded[c].append(v)
    return w.bytes(), decoded


# ---------------------------------------------------------------- MP3 (constructed)

MP3_RATE = 44100
MP3_KBPS = 128
MP3_FRAME_SAMPLES = 1152


def mp3_frames(granules):
    """granules: list of (line, global_gain) per granule (2 granules per frame);
    line None = silent granule. Returns MP3 bytes (MPEG-1 L3, mono, 44.1 kHz)."""
    if len(granules) % 2:
        granules = granules + [(None, 0)]
    out = bytearray()
    rest = 0
    for f in range(0, len(granules), 2):
        rest += 144 * MP3_KBPS * 1000 % MP3_RATE
        pad = 0
        if rest >= MP3_RATE:
            rest -= MP3_RATE
            pad = 1
        size = 144 * MP3_KBPS * 1000 // MP3_RATE + pad
        h = BitWriter()
        h.u(0xFFF, 12); h.u(1, 1); h.u(1, 2); h.u(1, 1)       # sync, MPEG-1, Layer III, no CRC
        h.u(9, 4); h.u(0, 2); h.u(pad, 1); h.u(0, 1)          # 128 kbit/s, 44.1 kHz, padding, private
        h.u(3, 2); h.u(0, 2); h.u(0, 1); h.u(0, 1); h.u(0, 2) # mono
        main = BitWriter()
        side = BitWriter()
        side.u(0, 9); side.u(0, 5); side.u(0, 4)              # main_data_begin, private, scfsi
        for line, gain in granules[f:f + 2]:
            start = len(main.bits)
            if line is None:
                big_values = 0
            else:
                pairs = line // 2
                for _ in range(pairs):
                    main.u(1, 1)                              # table 1: (0,0) -> '1'
                if line % 2 == 0:
                    main.u(0b01, 2)                           # (1,0) -> '01'
                else:
                    main.u(0b001, 3)                          # (0,1) -> '001'
                main.u(0, 1)                                  # sign +
                big_values = pairs + 1
            p23 = len(main.bits) - start
            side.u(p23, 12); side.u(big_values, 9); side.u(gain if line is not None else 0, 8)
            side.u(0, 4); side.u(0, 1)                        # scalefac_compress, window_switching
            side.u(1, 5); side.u(1, 5); side.u(1, 5)          # table_select x3 = table 1
            side.u(7, 4); side.u(7, 3)                        # region0/1 counts (sfb 8, 16)
            side.u(0, 1); side.u(0, 1); side.u(0, 1)          # preflag, scalefac_scale, count1table
        frame = h.bytes() + side.bytes() + main.bytes()
        assert len(frame) <= size, (len(frame), size)
        out += frame + bytes(size - len(frame))
    return bytes(out)


def mp3_tone(secs, line=11, gain=200, fade=0.1):
    """Constructed MP3 'tone' with a linear fade in/out in the global_gain domain."""
    n = int(secs * MP3_RATE / 576)
    fade_g = max(1, int(fade * MP3_RATE / 576))
    gr = []
    for i in range(n):
        g = gain - max(0, fade_g - i, i - (n - 1 - fade_g)) * 4
        gr.append((line, max(150, g)))
    return mp3_frames(gr), n * 576


# ---------------------------------------------------------------- SWF tags

def tag(code, body):
    if len(body) < 0x3F and code not in (19, 14):
        return struct.pack('<H', (code << 6) | len(body)) + body
    return struct.pack('<HI', (code << 6) | 0x3F, len(body)) + body


def sound_flags(fmt, rate, is16, stereo):
    return bytes([(fmt << 4) | (RATE_CODE[rate] << 2) | (int(is16) << 1) | int(stereo)])


def define_sound(sid, fmt, rate, stereo, sample_count, data, is16=True):
    """fmt: 1 ADPCM, 2 MP3 (data must start with SeekSamples SI16), 3 PCM LE."""
    return tag(14, struct.pack('<H', sid) + sound_flags(fmt, rate, is16, stereo) +
               struct.pack('<I', sample_count) + data)


def define_mp3_sound(sid, mp3, sample_count):
    return define_sound(sid, 2, 44100, False, sample_count, struct.pack('<h', 0) + mp3)


def sound_info(stop=False, no_multiple=False, loops=None):
    flags = (int(stop) << 5) | (int(no_multiple) << 4) | ((loops is not None) << 2)
    b = bytes([flags])
    if loops is not None:
        b += struct.pack('<H', loops)
    return b


def start_sound(sid, **kw):
    return tag(15, struct.pack('<H', sid) + sound_info(**kw))


def sound_stream_head2(fmt, rate, stereo, samples_per_frame, is16=True):
    f = sound_flags(fmt, rate, is16, stereo)
    body = f + f + struct.pack('<H', samples_per_frame)
    return tag(45, body)


def sound_stream_block(data):
    return tag(19, data)


def define_button_sound(button_id, over_up_to_idle=0, idle_to_over_up=0, over_up_to_over_down=0,
                        over_down_to_over_up=0):
    b = struct.pack('<H', button_id)
    for s in (over_up_to_idle, idle_to_over_up, over_up_to_over_down, over_down_to_over_up):
        b += struct.pack('<H', s) + (sound_info() if s else b'')
    return tag(17, b)


def export_assets(pairs):
    b = struct.pack('<H', len(pairs))
    for cid, name in pairs:
        b += struct.pack('<H', cid) + name.encode() + b'\0'
    return tag(56, b)


def symbol_class(pairs):
    b = struct.pack('<H', len(pairs))
    for cid, name in pairs:
        b += struct.pack('<H', cid) + name.encode() + b'\0'
    return tag(76, b)


def mp3_melody(notes, rate=MP3_RATE):
    """notes: list of (line or None, seconds, gain). Granule-level note changes."""
    gr = []
    for line, secs, gain in notes:
        n = max(1, round(secs * rate / 576))
        for i in range(n):
            # short decay envelope per note (gain steps of 1.5 dB)
            g = gain - min(24, i // 2) if line is not None else 0
            gr.append((line, g))
    return gr


def mp3_stream_blocks(granules, fps, rate=MP3_RATE):
    """Split constructed MP3 frames into per-SWF-frame SoundStreamBlock payloads
    (SampleCount UI16, SeekSamples SI16, MP3 frames), as the Flash IDE does.
    Returns (blocks, samples_per_frame)."""
    data = mp3_frames(granules)
    frames = []
    off = 0
    while off < len(data):
        b1, b2 = data[off + 1], data[off + 2]
        pad = (b2 >> 1) & 1
        size = 144 * MP3_KBPS * 1000 // MP3_RATE + pad
        frames.append(data[off:off + size])
        off += size
    spf = round(rate / fps)
    blocks = []
    fi = 0
    swf_frame = 0
    while fi < len(frames):
        end = (swf_frame + 1) * rate / fps
        chunk = b''
        count = 0
        while fi < len(frames) and fi * MP3_FRAME_SAMPLES < end:
            chunk += frames[fi]
            fi += 1
            count += MP3_FRAME_SAMPLES
        blocks.append(struct.pack('<Hh', count, 0) + chunk if count else None)
        swf_frame += 1
    return blocks, spf
