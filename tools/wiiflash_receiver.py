#!/usr/bin/env python3
"""WiiFlash Diagnostic Bridge receiver, Mission 28. Python 3 standard library only.

Receives finished diagnostic sessions from WiiFlash on the same home network and saves each one in its own folder.
It only ever writes files with fixed names inside its output folder. It has no commands, runs nothing it receives,
and never sends anything to the Wii except acknowledgements.

    python wiiflash_receiver.py                 listen on this PC's home network address, port 47128
    python wiiflash_receiver.py --bind 192.168.1.20    choose the address if the one it picked is wrong
    Ctrl+C stops it. A session in progress is kept in an "incomplete_" folder.

Protocol: see DIAGNOSTIC_FORMAT.md. All numbers are big-endian.
"""
import argparse
import datetime as dt
import ipaddress
import json
import os
import re
import socket
import struct
import sys
import time
import zlib
from pathlib import Path

MAGIC = b'WFDB'
VERSION = 1
HEADER = struct.Struct('>4sHH12sII')  # magic, version, type, session id, payload length, payload CRC-32
HELLO, FILE_BEGIN, FILE_DATA, FILE_END, SESSION_END, ACK = 1, 2, 3, 4, 5, 0x80
ST_OK, ST_DUPLICATE, ST_VERSION, ST_MALFORMED, ST_CHECKSUM, ST_TOO_LARGE, ST_BAD_FILE, ST_INCOMPLETE, ST_SERVER = 0, 1, 2, 3, 4, 5, 6, 7, 8
STATUS_NAMES = {0: 'ok', 1: 'already received', 2: 'unsupported protocol version', 3: 'malformed message', 4: 'checksum mismatch', 5: 'too large', 6: 'unknown file', 7: 'session incomplete', 8: 'receiver error'}
MAX_PAYLOAD = 32 << 10
MAX_SESSION = 3 << 20
# The only files that can exist. The Wii sends a number, never a name.
FILES = {1: ('manifest.json', 64 << 10), 2: ('performance.csv', 512 << 10), 3: ('audio.json', 64 << 10), 4: ('graphics.json', 64 << 10),
         5: ('framebuffer.wfb', (3 << 19)), 6: ('notes.txt', 16 << 10), 7: ('report.txt', 256 << 10)}
SESSION_ID = re.compile(rb'^[0-9a-f]{12}$')
FB_HEADER = struct.Struct('>4sHHIIII')  # "WFFB", version, format, width, height, stride bytes, reserved
FB_YUYV = 1
MAX_FB_DIM = 1024


class Reject(Exception):
    """The session cannot continue. The Wii is told why."""
    def __init__(self, status, text):
        super().__init__(text)
        self.status = status


class Dropped(Exception):
    """The connection ended or stalled."""


def log(text):
    print(f'[{dt.datetime.now().strftime("%H:%M:%S")}] {text}', flush=True)


# ------------------------------------------------------------ framebuffer conversion
def png_bytes(width, height, rgb):
    """Smallest valid 8-bit RGB PNG, standard library only."""
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    row = width * 3
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        raw += rgb[y * row:(y + 1) * row]
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(bytes(raw), 6)) + chunk(b'IEND', b'')


def parse_fb(data):
    """Returns (format, width, height, stride, pixel offset) or raises ValueError. Every length is checked before use."""
    if len(data) < FB_HEADER.size:
        raise ValueError('framebuffer header is short')
    magic, version, fmt, width, height, stride, _ = FB_HEADER.unpack_from(data)
    if magic != b'WFFB' or version != 1 or fmt != FB_YUYV:
        raise ValueError(f'unknown framebuffer type {magic!r} version {version} format {fmt}')
    if not (0 < width <= MAX_FB_DIM and 0 < height <= MAX_FB_DIM) or width % 2 or stride < width * 2 or stride > MAX_FB_DIM * 2:
        raise ValueError(f'framebuffer dimensions refused: {width}x{height} stride {stride}')
    if len(data) != FB_HEADER.size + stride * height:
        raise ValueError(f'framebuffer holds {len(data) - FB_HEADER.size} bytes, expected {stride * height}')
    return fmt, width, height, stride, FB_HEADER.size


def clamp_table():
    return bytes(max(0, min(255, i - 512)) for i in range(1536))


def yuyv_to_rgb(data, offset, width, height, stride):
    """GX display copy: Y0 Cb Y1 Cr per two pixels, ITU-R BT.601 limited range. Each pair shares its chroma, as the VI sees it."""
    clamp = clamp_table()
    out = bytearray(width * height * 3)
    o = 0
    for y in range(height):
        p = offset + y * stride
        for _ in range(width // 2):
            y0, cb, y1, cr = data[p], data[p + 1], data[p + 2], data[p + 3]
            p += 4
            cb -= 128
            cr -= 128
            r = 409 * cr + 128
            g = -100 * cb - 208 * cr + 128
            b = 516 * cb + 128
            for luma in (y0, y1):
                c = 298 * (luma - 16)
                out[o] = clamp[((c + r) >> 8) + 512]
                out[o + 1] = clamp[((c + g) >> 8) + 512]
                out[o + 2] = clamp[((c + b) >> 8) + 512]
                o += 3
    return out


# ------------------------------------------------------------ one connection
class Connection:
    def __init__(self, sock, args):
        self.sock = sock
        self.args = args
        self.deadline = time.monotonic() + args.total_timeout

    def recv_exact(self, n):
        buf = bytearray()
        while len(buf) < n:
            left = self.deadline - time.monotonic()
            if left <= 0:
                raise Dropped('session time limit reached')
            self.sock.settimeout(min(self.args.idle_timeout, left))
            try:
                part = self.sock.recv(min(n - len(buf), 65536))
            except socket.timeout:
                raise Dropped(f'nothing received for {self.args.idle_timeout:g} s, after {len(buf)} of {n} expected bytes') from None
            except OSError as e:
                raise Dropped(f'connection error: {e}') from None
            if not part:
                raise Dropped(f'the sender disconnected after {len(buf)} of {n} expected bytes')
            buf += part
        return bytes(buf)

    def read_message(self):
        self.messages = getattr(self, 'messages', 0) + 1
        head = self.recv_exact(HEADER.size)
        magic, version, kind, sid, length, crc = HEADER.unpack(head)
        if magic != MAGIC:
            raise Reject(ST_MALFORMED, 'bad magic: this is not WiiFlash')
        if version != VERSION:
            raise Reject(ST_VERSION, f'protocol version {version}, this receiver speaks {VERSION}')
        if length > MAX_PAYLOAD:
            raise Reject(ST_TOO_LARGE, f'message of {length} bytes refused before reading it')
        if not SESSION_ID.match(sid):
            raise Reject(ST_MALFORMED, 'bad session id')
        payload = self.recv_exact(length)
        actual = zlib.crc32(payload)
        if actual != crc:
            where = ''
            if kind == FILE_DATA and length >= 6:
                # These numbers come from the failed message, so they may be wrong too. Only numbers are logged, never the data.
                where = ', claims file %d offset %d' % struct.unpack_from('>HI', payload)
            e = Reject(ST_CHECKSUM, f'message type {kind} failed its checksum: message {self.messages} of this connection{where}, payload length {length}, '
                                    f'{len(payload)} bytes received (payload complete, header valid), expected CRC {crc:08x}, calculated {actual:08x}')
            e.raw = head + payload
            raise e
        return kind, sid.decode('ascii'), payload

    def ack(self, kind, sid, status, detail=0):
        body = struct.pack('>HHI', kind, status, detail)
        try:
            self.sock.settimeout(5)
            self.sock.sendall(HEADER.pack(MAGIC, VERSION, ACK, sid.encode('ascii') if sid else b'000000000000', len(body), zlib.crc32(body)) + body)
        except OSError as e:
            raise Dropped(f'could not send an acknowledgement: {e}') from None


def session_exists(out, sid):
    return next((d for d in out.glob(f'session_*_{sid}') if d.is_dir() and (d / 'receipt.json').exists()), None)


def folder_quota_used(out):
    total = 0
    for root, _, names in os.walk(out):
        for n in names:
            try:
                total += os.path.getsize(os.path.join(root, n))
            except OSError:
                pass
    return total


def unique_folder(out, prefix, sid):
    stamp = dt.datetime.now().strftime('%Y%m%d_%H%M%S')
    for n in range(1000):
        name = f'{prefix}_{stamp}_{sid}' if n == 0 else f'{prefix}_{stamp}_{n}_{sid}'
        if not (out / name).exists():
            return out / name
    raise Reject(ST_SERVER, 'no free folder name')


def receive_session(sock, peer, args, out):
    """Everything is written to a hidden working folder first. Only a complete, validated session gets its final name."""
    c = Connection(sock, args)
    sid = None
    work = None
    reason = None
    try:
        kind, sid, payload = c.read_message()
        if kind != HELLO or len(payload) < 6 or len(payload) > 6 + 80:
            raise Reject(ST_MALFORMED, 'the first message must be a valid HELLO')
        count, total = struct.unpack_from('>HI', payload)
        build = payload[6:].decode('ascii', 'replace')
        if not 1 <= count <= len(FILES):
            raise Reject(ST_MALFORMED, f'{count} files declared')
        if total > MAX_SESSION:
            raise Reject(ST_TOO_LARGE, f'session of {total} bytes refused')
        if folder_quota_used(out) + total > args.max_total_mb << 20:
            raise Reject(ST_TOO_LARGE, f'output folder has reached its {args.max_total_mb} MB limit')
        existing = session_exists(out, sid)
        if existing:
            log(f'session {sid} was already received in {existing.name}: nothing changed')
            c.ack(HELLO, sid, ST_DUPLICATE)
            return 'duplicate'
        log(f'session {sid} from {peer}: {count} files, {total} bytes, build {build!r}')
        work = out / f'.incoming_{sid}_{os.getpid()}_{time.monotonic_ns()}'
        work.mkdir()
        c.ack(HELLO, sid, ST_OK)
        done = {}
        current = None
        received = 0
        while True:
            kind, msg_sid, payload = c.read_message()
            if msg_sid != sid:
                raise Reject(ST_MALFORMED, 'session id changed during the session')
            if kind == FILE_BEGIN:
                if current or len(payload) != 10:
                    raise Reject(ST_MALFORMED, 'bad FILE_BEGIN')
                fid, size, crc = struct.unpack('>HII', payload)
                if fid not in FILES or fid in done:
                    raise Reject(ST_BAD_FILE, f'file number {fid} refused')
                name, limit = FILES[fid]
                if size > limit:
                    raise Reject(ST_TOO_LARGE, f'{name} of {size} bytes refused, limit {limit}')
                current = dict(id=fid, name=name, size=size, crc=crc, at=0, running=0, f=open(work / name, 'xb'))
            elif kind == FILE_DATA:
                if not current or len(payload) < 6:
                    raise Reject(ST_MALFORMED, 'FILE_DATA outside a file')
                fid, offset = struct.unpack_from('>HI', payload)
                data = payload[6:]
                if fid != current['id'] or offset != current['at'] or offset + len(data) > current['size']:
                    raise Reject(ST_MALFORMED, 'FILE_DATA out of order or past the declared size')
                received += len(data)
                if received > total:
                    raise Reject(ST_TOO_LARGE, 'more data than the session declared')
                current['f'].write(data)
                current['running'] = zlib.crc32(data, current['running'])
                current['at'] += len(data)
            elif kind == FILE_END:
                if not current or len(payload) != 2 or struct.unpack('>H', payload)[0] != current['id']:
                    raise Reject(ST_MALFORMED, 'bad FILE_END')
                current['f'].close()
                if current['at'] != current['size']:
                    raise Reject(ST_INCOMPLETE, f"{current['name']} ended early")
                if current['running'] != current['crc']:
                    raise Reject(ST_CHECKSUM, f"{current['name']} failed its checksum")
                done[current['id']] = current
                current = None
                c.ack(FILE_END, sid, ST_OK, len(done))
            elif kind == SESSION_END:
                if current or len(done) != count or received != total:
                    raise Reject(ST_INCOMPLETE, f'{len(done)} of {count} files, {received} of {total} bytes')
                if 1 not in done:
                    raise Reject(ST_INCOMPLETE, 'no manifest')
                try:
                    json.loads((work / 'manifest.json').read_text(encoding='utf8'))
                except (ValueError, UnicodeError) as e:
                    raise Reject(ST_MALFORMED, f'manifest is not valid JSON: {e}') from None
                break
            else:
                raise Reject(ST_MALFORMED, f'message type {kind} refused')
        receipt = dict(protocol=VERSION, session_id=sid, sender=str(peer), build=build, received_utc=dt.datetime.now(dt.timezone.utc).isoformat(timespec='seconds'),
                       note='received_utc is the PC clock. Wii timing is in monotonic microseconds in the session files.', files={d['name']: dict(bytes=d['size'], crc32=d['crc']) for d in done.values()})
        if 5 in done:
            receipt['framebuffer_png'] = convert_framebuffer(work)
        (work / 'receipt.json').write_text(json.dumps(receipt, indent=1), encoding='utf8')
        final = unique_folder(out, 'session', sid)
        os.replace(work, final)
        work = None
        c.ack(SESSION_END, sid, ST_OK)
        log(f'session {sid} complete and validated: {final}')
        return 'complete'
    except Reject as e:
        reason = f'refused: {e} ({STATUS_NAMES.get(e.status)})'
        log(f'session {sid or "unknown"} {reason}')
        raw = getattr(e, 'raw', None)
        if raw and args.keep_rejected and work is not None:
            # A fixed name inside this session's own folder. Header plus payload: at most 28 bytes + MAX_PAYLOAD.
            (work / 'rejected_message.bin').write_bytes(raw)
            log(f'kept the rejected message, {len(raw)} bytes, as rejected_message.bin')
        try:
            c.ack(0, sid, e.status)
        except Dropped:
            pass
        return 'refused'
    except Dropped as e:
        reason = f'interrupted: {e}'
        log(f'session {sid or "unknown"} {reason}')
        return 'interrupted'
    except OSError as e:
        reason = f'could not save: {e}'
        log(f'session {sid or "unknown"} {reason}')
        try:
            c.ack(0, sid, ST_SERVER)
        except Dropped:
            pass
        return 'refused'
    finally:
        if work is not None and work.exists():
            for fh in [v for v in locals().get('current', {}).values() if hasattr(v, 'close')] if locals().get('current') else []:
                fh.close()
            kept = unique_folder(out, 'incomplete', sid or 'unknown')
            os.replace(work, kept)
            (kept / 'why_incomplete.txt').write_text(str(reason or 'stopped by Ctrl+C') + '\n', encoding='utf8')
            log(f'partial data kept in {kept.name}; earlier sessions are not affected')


def convert_framebuffer(folder):
    """A bad image never fails an otherwise valid session: the raw file stays and the receipt says why."""
    data = (folder / 'framebuffer.wfb').read_bytes()
    try:
        _, width, height, stride, offset = parse_fb(data)
    except ValueError as e:
        return dict(written=False, reason=str(e))
    (folder / 'framebuffer.png').write_bytes(png_bytes(width, height, yuyv_to_rgb(data, offset, width, height, stride)))
    return dict(written=True, width=width, height=height, stride=stride, source='XFB, YUV 4:2:2')


# ------------------------------------------------------------ network setup
def local_addresses():
    found = []
    try:
        probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        probe.connect(('192.0.2.1', 9))  # no packet is sent: this only asks which address would be used
        found.append(probe.getsockname()[0])
        probe.close()
    except OSError:
        pass
    try:
        found += socket.gethostbyname_ex(socket.gethostname())[2]
    except OSError:
        pass
    out = []
    for a in found:
        ip = ipaddress.ip_address(a)
        if ip.is_private and not ip.is_loopback and a not in out:
            out.append(a)
    return out


def close_gently(sock, limit_s=2.0, limit_bytes=1 << 20):
    """A close with unread data makes TCP send a reset, which can destroy a refusal the sender has not read yet. So: say we are done sending, then discard
    what the sender still has in flight, for a short bounded time. Nothing read here is kept."""
    try:
        sock.shutdown(socket.SHUT_WR)
        sock.settimeout(0.25)
        end = time.monotonic() + limit_s
        while time.monotonic() < end and limit_bytes > 0:
            data = sock.recv(16384)
            if not data:
                break
            limit_bytes -= len(data)
    except OSError:
        pass


def local_peer(address, bound):
    ip = ipaddress.ip_address(address)
    if ip.is_loopback:
        return ipaddress.ip_address(bound).is_loopback
    return ip.is_private


def parse_args(argv):
    p = argparse.ArgumentParser(description='SWFii (WiiFlash) Diagnostic Bridge receiver')
    p.add_argument('--bind', help='address to listen on (default: this PC\'s home network address)')
    p.add_argument('--port', type=int, default=47128)
    p.add_argument('--out', default=str(Path(__file__).resolve().parent / 'sessions'), help='folder for received sessions')
    p.add_argument('--idle-timeout', type=float, default=20, help='seconds of silence before a session is dropped')
    p.add_argument('--total-timeout', type=float, default=180, help='seconds one session may take')
    p.add_argument('--max-total-mb', type=int, default=2048, help='stop accepting when the output folder reaches this size')
    p.add_argument('--once', action='store_true', help='stop after one connection (for tests)')
    p.add_argument('--keep-rejected', action='store_true', help='for debugging: save a message that fails its checksum into the session folder. Off by default')
    args = p.parse_args(argv)
    if not 1 <= args.port <= 65535:
        p.error('port must be 1 to 65535')
    return args


def main(argv=None):
    args = parse_args(argv)
    addresses = local_addresses()
    host = args.bind or (addresses[0] if addresses else None)
    if not host:
        print('No home network address found on this PC. Connect to your network, or choose one with --bind.')
        return 2
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        print(f'{host} is not an IPv4 address.')
        return 2
    if not (ip.is_private or ip.is_loopback) or ip.is_unspecified:
        print(f'{host} is not a private home network address. This receiver will not listen on it.')
        return 2
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        server.bind((host, args.port))
    except OSError as e:
        print(f'Cannot listen on {host}:{args.port}: {e}\nThe port may be in use, or the address may belong to a different adapter.')
        return 2
    server.listen(1)
    server.settimeout(0.5)
    print('SWFii (WiiFlash) Diagnostic Bridge receiver')
    print(f'  Listening on   {host}:{args.port}')
    if len(addresses) > 1 and not args.bind:
        print(f'  Other addresses on this PC: {", ".join(a for a in addresses if a != host)} (use --bind if the Wii is on one of those)')
    print(f'  Saving to      {out}')
    print('  In SD:/wiiflash/diagnostics/bridge.ini write these lines:')
    print(f'      host={host}\n      port={args.port}\n      enabled=1')
    print('  Waiting for the Wii. Press Ctrl+C to stop.', flush=True)
    try:
        while True:
            try:
                sock, peer = server.accept()
            except socket.timeout:
                continue
            with sock:
                if not local_peer(peer[0], host):
                    log(f'connection from {peer[0]} refused: not a local network address')
                else:
                    log(f'connected: {peer[0]}')
                    try:
                        result = receive_session(sock, peer[0], args, out)
                    except KeyboardInterrupt:
                        raise
                    log(f'connection closed ({result})')
                    close_gently(sock)
            if args.once:
                break
    except KeyboardInterrupt:
        print('\nStopped. Finished sessions are safe.')
    finally:
        server.close()
    return 0


if __name__ == '__main__':
    sys.exit(main())
