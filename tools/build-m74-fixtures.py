r"""Mission 74: original CC0 AVM1 probes for the interpreter loop (traces behaviour; compared frozen M73 vs M74 vs M74 with
WIIFLASH_M74_OFF=1). Writes tests/m74/loop_m74_v6.swf, loop_m74_v8.swf (4 frames each) and tests/m74-timeout/timeout_m74.swf.
loop_m74 covers: dispatch of every fast-path opcode family next to slow-path opcodes, While loops with If/Jump back edges
(50,000 iterations: the 2000-action timeout counter wraps many times), DefineFunction2 register loops, nested calls with
early returns from inside loops, recursion (fib), try/catch/finally with a throw three calls deep, a throw caught in the
caller of a function that has its own finally, Pop/Add2/Less2/Increment on an empty or short stack, an explicit End action
in the middle of a block, a Jump to the exact end of a block (implicit return) and past it, an unknown opcode with and
without payload, a truncated last action (declared length past the end of the action data), timeline jumps
(gotoAndPlay / gotoAndStop / nextFrame / stop / play) and code after them in the same block.
timeout_m74 runs an endless loop in frame 1 (the 15 s script limit stops it; the result must be the same in every build).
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
A, P, V, SV, SMEM, NEW, CALL, TR = [ns[n] for n in ['A', 'P', 'V', 'SV', 'SMEM', 'NEW', 'CALL', 'TR']]
GET, SET, POP, RET, TRACE = A(0x1c), A(0x1d), A(0x17), A(0x3e), A(0x26)
ADD2, LESS2, INC, DEC, NOT, EQ2, SEQ, MUL, SUB, DIV, GT = (A(o) for o in (0x47, 0x48, 0x50, 0x51, 0x12, 0x49, 0x66, 0x0c, 0x0b, 0x0d, 0x67))
DUP, SWAP, CALLFN, THROW, DEFL, GM, SM, STRING, TOINT, TYPEOF = (A(o) for o in (0x4c, 0x4d, 0x3d, 0x2a, 0x3c, 0x4e, 0x4f, 0x4b, 0x18, 0x44))


def asm(*items):
    """bytes, ('L', name) labels, ('J'|'I', name) Jump / If to a label (offset from the end of the 5-byte action)."""
    pos, labels, out = 0, {}, []
    for it in items:
        if isinstance(it, tuple) and it[0] == 'L':
            labels[it[1]] = pos
        else:
            pos += 5 if isinstance(it, tuple) else len(it)
    pos = 0
    for it in items:
        if isinstance(it, tuple) and it[0] == 'L':
            continue
        if isinstance(it, tuple):
            pos += 5
            out.append(bytes([0x99 if it[0] == 'J' else 0x9d, 2, 0]) + struct.pack('<h', labels[it[1]] - pos))
        else:
            pos += len(it)
            out.append(it)
    return b''.join(out)


def jump_raw(op, off): return bytes([op, 2, 0]) + struct.pack('<h', off)
def store(r): return A(0x87, bytes([r]))
def preg(r): return A(0x96, b'\x04' + bytes([r]))
def trv(label, value): return P(label + ': ') + value + ADD2 + TRACE


def fn2(name, params, regs, body, flags=0):
    """DefineFunction2 with params in registers 1..n."""
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + bytes([regs]) + struct.pack('<H', flags)
    head += b''.join(bytes([i + 1]) + p.encode() + b'\0' for i, p in enumerate(params))
    return A(0x8e, head + struct.pack('<H', len(body))) + body


def fn1(name, params, body):
    head = name.encode() + b'\0' + struct.pack('<H', len(params)) + b''.join(p.encode() + b'\0' for p in params)
    return A(0x9b, head + struct.pack('<H', len(body))) + body


def call(name, *args): return b''.join(reversed(args)) + P(len(args), name) + CALLFN


def try_(body, catch=None, var='e', finally_=None):
    flags = (1 if catch is not None else 0) | (2 if finally_ is not None else 0)
    c, f = catch or b'', finally_ or b''
    return A(0x8f, bytes([flags]) + struct.pack('<HHH', len(body), len(c), len(f)) + var.encode() + b'\0') + body + c + f


def frame1(version):
    g = TR(f'START loop_m74 v{version}')
    # counted While loop on variables: 50,000 iterations
    g += SV('i', P(0)) + SV('sum', P(0))
    g += asm(('L', 'top'), V('i'), P(50000), LESS2, NOT, ('I', 'done'),
             SV('sum', V('sum') + V('i') + ADD2), SV('i', V('i') + INC), ('J', 'top'), ('L', 'done'))
    g += trv('sum 0..49999', V('sum')) + trv('i after loop', V('i'))
    # DefineFunction2 register loop with an early return from inside the loop
    body = asm(P(0), store(2), POP, ('L', 'top'), preg(2), preg(1), LESS2, NOT, ('I', 'end'),
               preg(2), P(777), EQ2, NOT, ('I', 'skip'), P('early at 777'), RET, ('L', 'skip'),
               preg(2), INC, store(2), POP, ('J', 'top'), ('L', 'end'), preg(2), RET)
    g += fn2('upto', ['n'], 3, body)
    g += trv('upto(500)', call('upto', P(500))) + trv('upto(5000)', call('upto', P(5000)))
    # recursion
    fib = asm(preg(1), P(2), LESS2, NOT, ('I', 'rec'), preg(1), RET, ('L', 'rec'),
              call('fib', preg(1) + P(1) + SUB), call('fib', preg(1) + P(2) + SUB), ADD2, RET)
    g += fn2('fib', ['n'], 2, fib)
    g += trv('fib(15)', call('fib', P(15)))
    # nested calls three deep with a throw at the bottom; finally in the middle
    g += fn1('c3', ['x'], P('thrown at depth 3 with ') + V('x') + ADD2 + THROW + TR('NOT REACHED c3'))
    g += fn1('c2', ['x'], try_(call('c3', V('x') + P(1) + ADD2) + TR('NOT REACHED c2'), finally_=TR('c2 finally')) + TR('NOT REACHED after c2 try'))
    g += fn1('c1', ['x'], call('c2', V('x') + P(1) + ADD2) + RET)
    g += try_(call('c1', P(1)) + POP + TR('NOT REACHED try'), catch=trv('caught', V('e')), finally_=TR('outer finally'))
    g += try_(TR('try without throw') + P(5) + store(0) + POP, catch=TR('NOT REACHED catch'), finally_=trv('finally sees r0', preg(0)))
    # function returning from inside try/finally
    g += fn1('rf', [], try_(P('returned from try') + RET, finally_=TR('rf finally')) + P('NOT REACHED rf'))
    g += trv('rf()', call('rf'))
    # short/empty stack behaviour
    g += P('marker') + POP + POP + POP + TR('pops on empty stack ok')
    g += A(0x96, b'\x07' + struct.pack('<i', 3)) + INC + A(0x4c) + ADD2 + STRING + TRACE + TR('dup/inc done')
    g += ADD2 + STRING + TRACE
    g += LESS2 + TYPEOF + TRACE
    g += INC + STRING + TRACE
    g += NOT + STRING + TRACE
    # mixed fast/slow dispatch on objects and strings
    g += SV('o', NEW('Object')) + SMEM(V('o'), 'k', P(7)) + SMEM(V('o'), 'k', V('o') + P('k') + GM + P(3) + MUL)
    g += trv('o.k', V('o') + P('k') + GM)
    g += trv('str cmp', P('abc') + P('abd') + LESS2) + trv('div 0', P(1) + P(0) + DIV) + trv('gt', P(2) + P(1) + GT)
    g += trv('strict', P(1) + P('1') + SEQ) + trv('int', P(-3) + P(2) + DIV + TOINT)
    g += TR('END frame 1 main')
    return g


def frame_blocks(version):
    """extra DoAction blocks for frame 1 with odd endings"""
    b = []
    b.append(TR('block: End in the middle') + b'\0' + TR('NOT REACHED after End'))
    b.append(TR('block: jump to exact end') + jump_raw(0x99, len(TR('skipped'))) + TR('skipped'))
    b.append(TR('block: jump past end') + jump_raw(0x99, 200) + TR('skipped 2'))
    b.append(TR('block: unknown opcodes') + A(0x01) + A(0xa5, b'\1\2\3') + TR('after unknown opcodes'))
    b.append(TR('block: truncated last action') + bytes([0x96]) + struct.pack('<H', 30) + b'\x07\1\0')
    b.append(TR('block: jump before start') + jump_raw(0x99, -100) + TR('after jump before start'))
    return b


def build(version):
    f1 = [frame1(version)] + frame_blocks(version)
    f1.append(TR('frame 1: gotoAndPlay(3)') + A(0x81, struct.pack('<H', 2)) + A(0x06) + TR('frame 1 code after goto'))
    f2 = [TR('frame 2 runs') + SV('f2', V('f2') + INC) + trv('f2 count', V('f2'))
          + asm(V('f2'), P(3), LESS2, NOT, ('I', 'st'), TR('frame 2: play on'), ('J', 'end'), ('L', 'st'), TR('frame 2: stop'), A(0x07), ('L', 'end'))]
    f3 = [TR('frame 3 runs') + SV('f3', V('f3') + INC) + trv('f3 count', V('f3'))]
    f4 = [TR('frame 4: gotoAndStop(2) then code') + A(0x81, struct.pack('<H', 1)) + A(0x07) + TR('frame 4 code after gotoAndStop')
          + fn1('late', [], TR('late fn ran') + P(9) + RET) + trv('late()', call('late'))]
    tags = s.tag(9, b'\x30\x40\x50')
    for blocks in (f1, f2, f3, f4):
        tags += b''.join(s.tag(12, a + b'\0') for a in blocks) + s.tag(1, b'')
    out = H / 'tests/m74' / f'loop_m74_v{version}.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(version, 640, 480, 30, 4, tags))
    print(out.name, out.stat().st_size)


def build_timeout():
    g = TR('START timeout_m74') + SV('n', P(0))
    g += asm(('L', 'top'), SV('n', V('n') + INC), ('J', 'top'))
    g += TR('NOT REACHED after endless loop')
    tags = s.tag(9, b'\x30\x40\x50') + s.tag(12, g + b'\0') + s.tag(12, TR('second DoAction of frame 1') + b'\0') + s.tag(1, b'')
    tags += s.tag(12, TR('frame 2 runs') + b'\0') + s.tag(1, b'')
    out = H / 'tests/m74-timeout/timeout_m74.swf'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(s.swf(8, 640, 480, 30, 2, tags))
    print(out.name, out.stat().st_size)


for v in (6, 8):
    build(v)
build_timeout()
