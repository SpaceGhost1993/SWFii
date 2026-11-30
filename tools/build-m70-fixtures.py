r"""Mission 70: original CC0 AVM1 probe for the number/boolean fast paths (traces behaviour; the regression compares frozen
M69, M70 and M70 with WIIFLASH_M70_OFF=1). Every binary fast-path op (Add2, Subtract, Multiply, Divide, Less2, Greater)
on every pair of 15 operand kinds (numbers incl. -0, NaN, +-Infinity, strings, booleans, undefined, null, object), the
unary ops (Not, Increment, Decrement) on each kind, and Pop/PushDuplicate on an empty stack. SWF 4 (Divide #ERROR#,
SWF<7 string truthiness), 6 and 8. Writes tests/m70/numops_m70_v4/v6/v8.swf."""
from pathlib import Path
import struct, sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import swfgen as s
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
src = (H / 'tools/build-avm1-workloads.py').read_text()
exec(src[:src.index('setup=SV(')], ns)
A, P, V, SV, NEW, TR = [ns[n] for n in ['A', 'P', 'V', 'SV', 'NEW', 'TR']]
TRACE, ADD2, STRING, TYPEOF = A(0x26), A(0x47), A(0x4b), A(0x44)
OPS = {'add2': A(0x47), 'sub': A(0x0b), 'mul': A(0x0c), 'div': A(0x0d), 'lt2': A(0x48), 'gt': A(0x67)}
UN = {'not': A(0x12), 'inc': A(0x50), 'dec': A(0x51)}


def D(x):
    bits = struct.unpack('<Q', struct.pack('<d', x))[0]
    return A(0x96, b'\6' + struct.pack('<II', bits >> 32, bits & 0xffffffff))


VALS = [('3', D(3.0)), ('-0', D(-0.0)), ('0', D(0.0)), ('nan', D(float('nan'))), ('inf', D(float('inf'))),
        ('-inf', D(float('-inf'))), ('1.5', D(1.5)), ('i7', P(7)), ("'5'", P('5')), ("'abc'", P('abc')), ("''", P('')),
        ('true', P(True)), ('false', P(False)), ('undef', A(0x96, b'\3')), ('null', P(None))]


def reg(r): return A(0x96, b'\4' + bytes([r]))
def store(r): return A(0x87, bytes([r]))


def emit_line(label, expr):
    # r1 = expr; trace(label + ":" + String(r1) + ":" + typeof r1 + ":" + String(1 / r1))
    return (expr + store(1) + A(0x17)
            + P(label + ':') + reg(1) + STRING + ADD2 + P(':') + ADD2 + reg(1) + TYPEOF + ADD2 + P(':') + ADD2
            + P(1) + reg(1) + A(0x0d) + STRING + ADD2 + TRACE)


def build(version):
    g = TR(f'START numops_m70 v{version}')
    g += A(0x17) + A(0x4c) + STRING + P('empty pop/dup:') + A(0x4d) + ADD2 + TRACE   # Pop and PushDuplicate on empty stack
    g += SV('obj', NEW('Object'))
    vals = VALS + [('obj', V('obj'))]
    for on, op in OPS.items():
        for an, a in vals:
            for bn, b in vals:
                g += emit_line(f'{an} {on} {bn}', a + b + op)
    for un, op in UN.items():
        for an, a in vals:
            g += emit_line(f'{un} {an}', a + op)
    g += TR('END numops_m70')
    tags = s.tag(9, b'\xff\xff\xff') + s.tag(12, g + b'\0') + s.tag(1, b'')
    out = H / 'tests/m70' / f'numops_m70_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 1, tags))
    print(out.name, out.stat().st_size)


for v in (4, 6, 8):
    build(v)
