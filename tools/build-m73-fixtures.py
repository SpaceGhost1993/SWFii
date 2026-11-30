r"""Mission 73: original CC0 AVM1 probe for the single-pass Push (traces behaviour; compared frozen M72 vs M73 vs M73 with
WIIFLASH_M73_OFF=1). Writes tests/m73/push_m73_v5.swf, _v6.swf and _v8.swf.
Covers: every Push value type (string, float, null, undefined, register, bool, double, int, constant u8, constant u16)
alone and mixed, records of 0, 1, 7, 8 (fast-path limit) and 9 values (original decoder), constant pools replaced
between pushes, an out-of-range constant index (original warning, Undefined) at the start, middle and end of a record,
global registers and DefineFunction2 registers holding numbers, strings, objects and a movie clip (clip reference),
a non-ASCII string literal (SWF 5 locale encoding vs UTF-8), stack order checks, and malformed records in separate
DoAction tags (string without terminator, unknown type, truncated int/double/u16 constant, declared length past the end
of the action data), each followed by a trace from the next DoAction."""
from pathlib import Path
import struct
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
src = (H / 'tools/build-avm1-workloads.py').read_text()
exec(src[:src.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, NEW, CALL, TR = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'NEW', 'CALL', 'TR']]
POP, ADD2, STRING, TRACE, STRADD, RET, CALLFN = A(0x17), A(0x47), A(0x4b), A(0x26), A(0x21), A(0x3e), A(0x3d)


def push(*items):
    """items: (tag, payload bytes)"""
    return A(0x96, b''.join(bytes([t]) + p for t, p in items))


def T_STR(x, enc='utf-8'): return (0, x.encode(enc) + b'\0')
def T_F32(x): return (1, struct.pack('<f', x))
T_NULL, T_UNDEF = (2, b''), (3, b'')
def T_REG(r): return (4, bytes([r]))
def T_BOOL(b): return (5, bytes([b]))
def T_F64(x):
    b = struct.unpack('<Q', struct.pack('<d', x))[0]
    return (6, struct.pack('<II', b >> 32, b & 0xffffffff))
def T_INT(i): return (7, struct.pack('<i', i))
def T_C8(i): return (8, bytes([i]))
def T_C16(i): return (9, struct.pack('<H', i))


def pool(*strs): return A(0x88, struct.pack('<H', len(strs)) + b''.join(x.encode() + b'\0' for x in strs))
def store(r): return A(0x87, bytes([r]))
def trace_top(label):
    """trace(label + String(top)) and pop it"""
    return P(label + ':') + A(0x4d) + STRING + ADD2 + TRACE  # StackSwap so label comes first
def trace_n(label, n):
    return b''.join(trace_top(f'{label} #{n - i}') for i in range(n))


def build(version):
    acts = []
    g = TR(f'START push_m73 v{version}')
    g += pool('alpha', 'beta', 'gamma', 'delta')
    g += push(T_STR('lit'), T_F32(1.5), T_NULL, T_UNDEF, T_BOOL(1), T_F64(-2.25), T_INT(-7), T_C8(2)) + trace_n('eight', 8)
    g += push(T_C8(0), T_C8(1), T_C8(3), T_C16(2), T_INT(2147483647), T_F64(1e300), T_BOOL(0), T_F32(-0.0), T_INT(5)) + trace_n('nine', 9)
    g += push() + TR('empty push ok')
    g += push(T_C8(3)) + trace_n('one', 1)
    g += push(T_F64(float('nan')), T_F64(float('-inf')), T_F32(3.4e38), T_INT(0), T_INT(-2147483648), T_F64(0.1), T_F64(-0.0)) + trace_n('seven', 7)
    # out-of-range constants
    g += push(T_C8(9), T_INT(1), T_INT(2)) + trace_n('oor start', 3)
    g += push(T_INT(1), T_C8(200), T_INT(2)) + trace_n('oor middle', 3)
    g += push(T_INT(1), T_INT(2), T_C16(4)) + trace_n('oor end', 3)
    # a new pool between pushes
    g += pool('one', 'two') + push(T_C8(0), T_C8(1), T_C8(2)) + trace_n('new pool', 3)
    g += pool('x0', 'x1', 'x2', 'x3', 'x4')
    # global registers
    g += push(T_INT(42)) + store(0) + POP + push(T_STR('reg1')) + store(1) + POP
    g += NEW('Object') + store(2) + POP + SMEM(P('_root') + A(0x1c), 'tag', P('root!'))
    g += P('_root') + A(0x1c) + store(3) + POP
    g += push(T_REG(0), T_REG(1), T_REG(3), T_REG(7), T_C8(4)) + trace_n('regs', 5)
    g += push(T_REG(3), T_STR('tag')) + A(0x4e) + trace_top('clip via register')
    g += push(T_REG(2)) + A(0x44) + trace_top('typeof obj register')
    # DefineFunction2 with registers: f(a, b) -> a, b in registers 1, 2
    body = push(T_REG(1), T_REG(2), T_C8(0)) + ADD2 + ADD2 + RET
    head = b'f\0' + struct.pack('<H', 2) + bytes([3]) + struct.pack('<H', 0) + b'\x01a\0' + b'\x02b\0'
    g += A(0x8e, head + struct.pack('<H', len(body))) + body
    g += push(T_STR('B'), T_STR('A'), T_INT(2), T_STR('f')) + CALLFN + trace_top('f(A,B)')
    # non-ASCII literal (SWF 5: locale code page; SWF 6+: UTF-8)
    g += push(T_STR('café', 'latin-1' if version < 6 else 'utf-8')) + A(0x14) + trace_top('length of cafe')
    g += TR('END main')
    acts.append(g)
    # malformed records, each in its own DoAction, each followed by a marker DoAction
    bad = [
        ('string without terminator', A(0x96, b'\0abc')),
        ('unknown type 10', A(0x96, b'\x07\1\0\0\0\x0a\0')),
        ('truncated int', A(0x96, b'\x07\1\0')),
        ('truncated double', A(0x96, b'\x06\0\0\0\0')),
        ('truncated u16 constant', A(0x96, b'\x09\1')),
        ('length past end', bytes([0x96]) + struct.pack('<H', 40) + b'\x07\1\0\0\0'),
    ]
    for name, rec in bad:
        acts.append(TR('before ' + name) + rec + TR('after ' + name + ' (same action)'))
        acts.append(TR('next action after ' + name))
    tags = s.tag(9, b'\xff\xff\xff') + b''.join(s.tag(12, a + A(0x07) + b'\0') for a in acts) + s.tag(1, b'')
    out = H / 'tests/m73' / f'push_m73_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


for v in (5, 6, 8):
    build(v)
