#!/usr/bin/env python3
"""A pretend Wii for trying the receiver without a Wii. It proves nothing about real Wi-Fi or real framebuffer capture.
    python mock_wii_sender.py --host 127.0.0.1           send one valid test session with a colour-bar frame
"""
import argparse
import json
import socket
import struct
import sys
import time
import zlib

MAGIC = b'WFDB'
HEADER = struct.Struct('>4sHH12sII')
FB_HEADER = struct.Struct('>4sHHIIII')
HELLO, FILE_BEGIN, FILE_DATA, FILE_END, SESSION_END, ACK = 1, 2, 3, 4, 5, 0x80
CHUNK = 16 << 10


def rgb_to_ycbcr(r, g, b):
    y = (66 * r + 129 * g + 25 * b + 128 >> 8) + 16
    cb = (-38 * r - 74 * g + 112 * b + 128 >> 8) + 128
    cr = (112 * r - 94 * g - 18 * b + 128 >> 8) + 128
    return y, cb, cr


BARS = [(255, 255, 255), (255, 255, 0), (0, 255, 255), (0, 255, 0), (255, 0, 255), (255, 0, 0), (0, 0, 255), (0, 0, 0)]


def color_bars(width=640, height=480, stride=None):
    """Top half colour bars. Bottom half keeps a line pattern, so a swapped or half-only frame is visible."""
    stride = stride or width * 2
    out = bytearray(FB_HEADER.pack(b'WFFB', 1, 1, width, height, stride, 0))
    for y in range(height):
        row = bytearray()
        for x in range(0, width, 2):
            if y < height // 2:
                c = BARS[x * len(BARS) // width]
            else:
                c = (255, 255, 255) if y % 4 < 2 else (0, 0, 0)
            yy, cb, cr = rgb_to_ycbcr(*c)
            row += bytes((yy, cb, yy, cr))
        out += row + bytes(stride - len(row))
    return bytes(out)


def sample_files(frame=True):
    manifest = dict(format='wiiflash-diagnostic-session', format_version=1, protocol_version=1, build='mock sender, not a Wii', session_id=None, game='mock.swf', data_source='mock', missing=['all measurements: this is a test session'])
    files = {1: json.dumps(manifest).encode(), 2: b't_us,loop_us\n0,16000\n16000,16000\n', 3: b'{"source":"mock"}', 4: b'{"source":"mock"}', 6: b'mock session\n'}
    if frame:
        files[5] = color_bars()
    return files


def message(kind, sid, payload, version=1, crc=None):
    return HEADER.pack(MAGIC, version, kind, sid.encode(), len(payload), zlib.crc32(payload) if crc is None else crc) + payload


def recv_exact(s, n):
    buf = b''
    while len(buf) < n:
        p = s.recv(n - len(buf))
        if not p:
            raise ConnectionError('receiver closed the connection')
        buf += p
    return buf


def read_ack(s):
    magic, version, kind, _, length, crc = HEADER.unpack(recv_exact(s, HEADER.size))
    body = recv_exact(s, length)
    assert magic == MAGIC and kind == ACK and zlib.crc32(body) == crc and length == 8
    return struct.unpack('>HHI', body)


def send_session(host, port, sid, files=None, chunk=CHUNK, delay=0, timeout=30):
    """Returns the status of the final acknowledgement: 0 complete, 1 already received, anything else a refusal."""
    files = sample_files() if files is None else files
    with socket.create_connection((host, port), timeout=timeout) as s:
        s.settimeout(timeout)
        s.sendall(message(HELLO, sid, struct.pack('>HI', len(files), sum(map(len, files.values()))) + b'mock'))
        _, st, _ = read_ack(s)
        if st:
            return st
        for fid, data in files.items():
            s.sendall(message(FILE_BEGIN, sid, struct.pack('>HII', fid, len(data), zlib.crc32(data))))
            for off in range(0, len(data), chunk):
                s.sendall(message(FILE_DATA, sid, struct.pack('>HI', fid, off) + data[off:off + chunk]))
                if delay:
                    time.sleep(delay)
            s.sendall(message(FILE_END, sid, struct.pack('>H', fid)))
            _, st, _ = read_ack(s)
            if st:
                return st
        s.sendall(message(SESSION_END, sid, b''))
        return read_ack(s)[1]


if __name__ == '__main__':
    a = argparse.ArgumentParser(description=__doc__)
    a.add_argument('--host', default='127.0.0.1')
    a.add_argument('--port', type=int, default=47128)
    a.add_argument('--session', default=f'{int(time.time()) & 0xffffffffffff:012x}')
    args = a.parse_args()
    status = send_session(args.host, args.port, args.session)
    print('receiver answered', status, '(0 complete, 1 already received)')
    sys.exit(0 if status in (0, 1) else 1)
