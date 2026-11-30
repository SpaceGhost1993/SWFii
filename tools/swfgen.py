"""Minimal, readable SWF writer used to build the WiiFlash visual AVM1 test.

Implements exactly the records needed (per the SWF 10 file format spec):
RECT, MATRIX, CXFORMWITHALPHA, DefineShape3 (solid/bitmap fills, line styles,
straight + quadratic edges), PlaceObject2 (character, matrix, colour transform,
name, clip depth), DefineBitsLossless2 (format 5, premultiplied ARGB, zlib),
DoAction, SetBackgroundColor, FileAttributes, ShowFrame, End.
"""
import struct, zlib


class Bits:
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


def sbits(*vals):
    """Bits needed for signed values."""
    return max(max((abs(v) if v >= 0 else abs(v) - 1).bit_length() for v in vals) + 1, 1)


def ubits(*vals):
    return max(max(v.bit_length() for v in vals), 1)


def rect(xmin, xmax, ymin, ymax):
    b = Bits()
    n = sbits(xmin, xmax, ymin, ymax)
    b.u(n, 5)
    for v in (xmin, xmax, ymin, ymax):
        b.s(v, n)
    return b.bytes()


def fixed16(v):
    return int(round(v * 65536))


def matrix(sx=1.0, sy=1.0, r0=0.0, r1=0.0, tx=0, ty=0):
    """SWF MATRIX: x' = sx*x + r1*y + tx ; y' = r0*x + sy*y + ty (tx/ty in twips)."""
    b = Bits()
    if (sx, sy) != (1.0, 1.0):
        a, d = fixed16(sx), fixed16(sy)
        n = sbits(a, d)
        b.u(1, 1); b.u(n, 5); b.s(a, n); b.s(d, n)
    else:
        b.u(0, 1)
    if (r0, r1) != (0.0, 0.0):
        p, q = fixed16(r0), fixed16(r1)
        n = sbits(p, q)
        b.u(1, 1); b.u(n, 5); b.s(p, n); b.s(q, n)
    else:
        b.u(0, 1)
    n = sbits(tx, ty) if (tx or ty) else 0
    b.u(n, 5)
    if n:
        b.s(tx, n); b.s(ty, n)
    return b.bytes()


def cxform(mult=None, add=None):
    """CXFORMWITHALPHA; mult/add are RGBA tuples in 8.8 (256 = 1.0) / -255..255."""
    b = Bits()
    vals = list(mult or []) + list(add or [])
    n = sbits(*vals) if vals else 1
    b.u(1 if add else 0, 1); b.u(1 if mult else 0, 1); b.u(n, 4)
    for v in (mult or []):
        b.s(v, n)
    for v in (add or []):
        b.s(v, n)
    return b.bytes()


def tag(code, body):
    if len(body) < 0x3F:
        return struct.pack('<H', (code << 6) | len(body)) + body
    return struct.pack('<HI', (code << 6) | 0x3F, len(body)) + body


def rgba(c):
    return bytes(c) if len(c) == 4 else bytes(c) + b'\xff'


class Shape:
    """Path builder in pixels (converted to twips). Each path: moveTo + edges, closed."""
    def __init__(self):
        self.fills, self.lines, self.paths = [], [], []

    def solid(self, c):
        self.fills.append(b'\x00' + rgba(c)); return len(self.fills)

    def bitmap(self, bitmap_id, mtx, smooth=True, repeat=False):
        t = {(True, True): 0x40, (True, False): 0x41, (False, True): 0x42, (False, False): 0x43}[(smooth, repeat)]
        self.fills.append(bytes([t]) + struct.pack('<H', bitmap_id) + mtx); return len(self.fills)

    def line(self, width_px, c):
        self.lines.append(struct.pack('<H', int(width_px * 20)) + rgba(c)); return len(self.lines)

    def path(self, fill, line, start, edges):
        """edges: list of ('L', x, y) or ('Q', cx, cy, x, y), absolute pixel coords."""
        self.paths.append((fill, line, start, edges))

    def encode(self, shape_id):
        pts = [p[2] for p in self.paths] + [(e[-2], e[-1]) for p in self.paths for e in p[3]] \
            + [(e[1], e[2]) for p in self.paths for e in p[3] if e[0] == 'Q']
        xs = [int(x * 20) for x, _ in pts]; ys = [int(y * 20) for _, y in pts]
        pad = 20 * 4
        bounds = rect(min(xs) - pad, max(xs) + pad, min(ys) - pad, max(ys) + pad)
        out = struct.pack('<H', shape_id) + bounds
        out += bytes([len(self.fills)]) + b''.join(self.fills)
        out += bytes([len(self.lines)]) + b''.join(self.lines)
        fb, lb = ubits(len(self.fills)), ubits(len(self.lines))
        out += bytes([(fb << 4) | lb])
        b = Bits()
        cur = (0, 0)
        for fill, line, (sx, sy), edges in self.paths:
            mx, my = int(sx * 20), int(sy * 20)
            b.u(0, 1)  # style change
            b.u(0, 1); b.u(1, 1); b.u(1, 1); b.u(0, 1); b.u(1, 1)  # newStyles, line, fill1, fill0, moveTo
            n = sbits(mx, my)
            b.u(n, 5); b.s(mx, n); b.s(my, n)
            b.u(fill, fb)
            b.u(line, lb)
            cur = (mx, my)
            for e in edges:
                if e[0] == 'L':
                    x, y = int(e[1] * 20), int(e[2] * 20)
                    dx, dy = x - cur[0], y - cur[1]
                    n = max(sbits(dx, dy), 2)
                    b.u(1, 1); b.u(1, 1); b.u(n - 2, 4); b.u(1, 1); b.s(dx, n); b.s(dy, n)
                    cur = (x, y)
                else:
                    cx, cy, x, y = (int(v * 20) for v in e[1:])
                    d = (cx - cur[0], cy - cur[1], x - cx, y - cy)
                    n = max(sbits(*d), 2)
                    b.u(1, 1); b.u(0, 1); b.u(n - 2, 4)
                    for v in d:
                        b.s(v, n)
                    cur = (x, y)
        b.u(0, 6)  # end record
        return tag(32, out + b.bytes())


def place(depth, char=None, mtx=None, cx=None, name=None, clip_depth=None, move=False):
    flags = (0x40 if clip_depth else 0) | (0x20 if name else 0) | (0x08 if cx else 0) \
        | (0x04 if mtx else 0) | (0x02 if char else 0) | (0x01 if move else 0)
    body = bytes([flags]) + struct.pack('<H', depth)
    if char:
        body += struct.pack('<H', char)
    if mtx:
        body += mtx
    if cx:
        body += cx
    if name:
        body += name.encode() + b'\x00'
    if clip_depth:
        body += struct.pack('<H', clip_depth)
    return tag(26, body)


def bits_lossless2(char_id, w, h, argb_premultiplied):
    return tag(36, struct.pack('<HBHH', char_id, 5, w, h) + zlib.compress(argb_premultiplied, 9))


def swf(version, w_px, h_px, fps, frames, body_tags):
    body = rect(0, w_px * 20, 0, h_px * 20) + struct.pack('<HH', int(fps) << 8, frames) + body_tags + tag(0, b'')
    return b'FWS' + bytes([version]) + struct.pack('<I', 8 + len(body)) + body


# ---------------------------------------------------------------- text / buttons
def define_font2_device(font_id, name, bold=False):
    """DefineFont2 with no glyphs = a reference to a device font (e.g. '_sans')."""
    flags = 0x01 if bold else 0x00
    n = name.encode()
    return tag(48, struct.pack('<HBB', font_id, flags, 0) + bytes([len(n)]) + n + struct.pack('<HH', 0, 0))


def define_edit_text(char_id, x0, y0, x1, y1, font_id, size_px, colour, text=None, var=None,
                     align=0, multiline=False, readonly=True, noselect=True, html=False, border=False):
    """DefineEditText (tag 37). Bounds/size in pixels. align: 0 left, 1 right, 2 centre."""
    f = 0x0001 | 0x0004 | 0x2000  # HasFont | HasTextColor | HasLayout
    if text is not None: f |= 0x0080
    if multiline: f |= 0x0020 | 0x0040
    if readonly: f |= 0x0008
    if noselect: f |= 0x1000
    if html: f |= 0x0200
    if border: f |= 0x0800
    body = struct.pack('<H', char_id) + rect(int(x0 * 20), int(x1 * 20), int(y0 * 20), int(y1 * 20))
    body += struct.pack('<H', f) + struct.pack('<HH', font_id, int(size_px * 20)) + rgba(colour)
    body += struct.pack('<BHHHh', align, 0, 0, 0, 0)
    body += (var or '').encode() + b'\x00'
    if text is not None:
        body += text.encode() + b'\x00'
    return tag(37, body)


def define_button2(button_id, records, actions):
    """records: [(states_mask, char_id, depth, matrix_bytes)], states: 1 up, 2 over, 4 down, 8 hit.
    actions: [(condition_u16, action_bytes)], e.g. 0x0008 = OverDownToOverUp (release)."""
    recs = b''
    for states, cid, depth, mtx in records:
        recs += bytes([states]) + struct.pack('<HH', cid, depth) + mtx + cxform()
    recs += b'\x00'
    conds = b''
    for i, (cond, code) in enumerate(actions):
        body = struct.pack('<H', cond) + code + b'\x00'
        size = 0 if i == len(actions) - 1 else 2 + len(body)
        conds += struct.pack('<H', size) + body
    action_offset = (2 + len(recs)) if actions else 0
    return tag(34, struct.pack('<HB', button_id, 0) + struct.pack('<H', action_offset) + recs + conds)
