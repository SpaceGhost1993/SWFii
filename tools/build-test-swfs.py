"""Build the WiiFlash test SWFs reproducibly.

AVM1 (testswf/out/wiiflash_avm1.swf)
  No ActionScript 1/2 compiler is available offline, so the program is written
  below as an explicit AVM1 assembly listing (one line per bytecode action, with
  the equivalent ActionScript in comments) and assembled into DoAction tags of an
  uncompressed SWF version 8 file with three timeline frames. The equivalent
  ActionScript 2 source is in testswf/avm1/wiiflash_avm1.as (documentation only).

AVM2 (testswf/out/wiiflash_avm2.swf)
  testswf/avm2/WiiFlashAvm2Test.as is compiled by Ruffle's bundled asc.jar
  (tools/asc/asc.jar of the pinned Ruffle 7a5f3a15 overlay) against the
  playerglobal_import.abc produced by Ruffle's own build script, using
  `-swf WiiFlashAvm2Test,550,400,30`, which emits a SWF with a DoABC +
  SymbolClass document class. The header version is then set to 13 (see build_avm2).

Usage: python tools/build-test-swfs.py   (requires `java` on PATH and a prior build.py)
"""
import glob, shutil, struct, subprocess, sys
from pathlib import Path

here = Path(__file__).resolve().parent.parent
out = here / 'testswf' / 'out'
out.mkdir(parents=True, exist_ok=True)

# ----------------------------------------------------------------------------- AVM1
class Asm:
    """Minimal AVM1 assembler (SWF 4-8 actions) with labels for If/Jump."""
    def __init__(self):
        self.items = []  # (kind, payload)

    def raw(self, code, body=b''):
        if code >= 0x80:
            self.items.append(('op', bytes([code]) + struct.pack('<H', len(body)) + body))
        else:
            assert not body
            self.items.append(('op', bytes([code])))
        return self

    def push(self, *vals):
        body = b''
        for v in vals:
            if isinstance(v, bool):
                body += b'\x05' + bytes([int(v)])
            elif isinstance(v, int):
                body += b'\x07' + struct.pack('<i', v)
            elif isinstance(v, float):
                # AVM1 double: two little-endian 32-bit words, high word first.
                lo_hi = struct.pack('<d', v)
                body += b'\x06' + lo_hi[4:] + lo_hi[:4]
            elif isinstance(v, str):
                body += b'\x00' + v.encode('utf-8') + b'\x00'
            else:
                raise TypeError(v)
        return self.raw(0x96, body)

    def label(self, name):
        self.items.append(('label', name)); return self

    def branch(self, code, target):
        self.items.append(('branch', (code, target))); return self

    def if_(self, target): return self.branch(0x9D, target)
    def jump(self, target): return self.branch(0x99, target)

    def function(self, name, params, body):
        code = body.assemble()
        b = name.encode() + b'\x00' + struct.pack('<H', len(params))
        b += b''.join(p.encode() + b'\x00' for p in params) + struct.pack('<H', len(code))
        self.raw(0x9B, b)
        self.items.append(('op', code))
        return self

    # named actions
    def getvar(self): return self.raw(0x1C)
    def setvar(self): return self.raw(0x1D)
    def add2(self): return self.raw(0x47)
    def sub(self): return self.raw(0x0B)
    def mul(self): return self.raw(0x0C)
    def less2(self): return self.raw(0x48)
    def not_(self): return self.raw(0x12)
    def trace(self): return self.raw(0x26)
    def call(self): return self.raw(0x3D)
    def callmethod(self): return self.raw(0x52)
    def ret(self): return self.raw(0x3E)
    def new_object(self): return self.raw(0x40)
    def setmember(self): return self.raw(0x4F)
    def getmember(self): return self.raw(0x4E)
    def increment(self): return self.raw(0x50)
    def stop(self): return self.raw(0x07)

    def assemble(self):
        # Branch actions are always 5 bytes, so offsets resolve in one pass.
        size = lambda it: 5 if it[0] == 'branch' else (0 if it[0] == 'label' else len(it[1]))
        pos, labels = 0, {}
        for it in self.items:
            if it[0] == 'label':
                labels[it[1]] = pos
            pos += size(it)
        pos, outb = 0, b''
        for it in self.items:
            pos += size(it)
            if it[0] == 'op':
                outb += it[1]
            elif it[0] == 'branch':
                code, tgt = it[1]
                outb += bytes([code]) + struct.pack('<Hh', 2, labels[tgt] - pos)
        return outb


def frame1():
    a = Asm()
    a.push('WIIFLASH AVM1 START').trace()                               # trace("WIIFLASH AVM1 START");
    a.push('a', 6, 7).mul().setvar()                                     # a = 6 * 7;
    a.push('AVM1 mul=', 'a').getvar().add2().trace()                     # trace("AVM1 mul=" + a);
    a.push('sum', 0).setvar()                                            # sum = 0;
    a.push('i', 1).setvar()                                              # for (i = 1; i <= 100; i++)
    a.label('top')
    a.push('i').getvar().push(101).less2().not_().if_('end')             #   if (!(i < 101)) break;
    a.push('sum', 'sum').getvar().push('i').getvar().add2().setvar()     #   sum = sum + i;
    a.push('i', 'i').getvar().increment().setvar()                       #   i = i + 1;
    a.jump('top')
    a.label('end')
    a.push('AVM1 sum=', 'sum').getvar().add2().trace()                   # trace("AVM1 sum=" + sum);
    fib = Asm()                                                          # function fib(n) {
    fib.push('n').getvar().push(2).less2().not_().if_('rec')             #   if (n < 2)
    fib.push('n').getvar().ret()                                         #     return n;
    fib.label('rec')
    fib.push('n').getvar().push(1).sub().push(1, 'fib').call()           #   return fib(n - 1)
    fib.push('n').getvar().push(2).sub().push(1, 'fib').call()           #        + fib(n - 2);
    fib.add2().ret()                                                     # }
    a.function('fib', ['n'], fib)
    a.push('AVM1 fib15=', 15, 1, 'fib').call().add2().trace()            # trace("AVM1 fib15=" + fib(15));
    a.push('AVM1 float=', 1.5, 2.25).mul().add2().trace()                # trace("AVM1 float=" + 1.5 * 2.25);
    a.push('AVM1 str=', 0, 'Wii', 'toUpperCase').callmethod().add2().trace()  # "Wii".toUpperCase()
    a.push('o', 0, 'Object').new_object().setvar()                       # o = new Object();
    a.push('o').getvar().push('x', 5).setmember()                        # o.x = 5;
    a.push('AVM1 obj=', 'o').getvar().push('x').getmember().add2().trace()  # trace("AVM1 obj=" + o.x);
    a.push('counter', 1).setvar()                                        # counter = 1;
    a.push('AVM1 frame=', 'counter').getvar().add2().trace()             # trace("AVM1 frame=" + counter);
    return a.assemble() + b'\x00'


def frame_n(last):
    a = Asm()
    a.push('counter', 'counter').getvar().increment().setvar()           # counter++;
    a.push('AVM1 frame=', 'counter').getvar().add2().trace()             # trace("AVM1 frame=" + counter);
    if last:
        a.push('WIIFLASH AVM1 DONE').trace()                             # trace("WIIFLASH AVM1 DONE");
        a.stop()                                                         # stop();
    return a.assemble() + b'\x00'


def tag(code, body):
    if len(body) < 0x3F:
        return struct.pack('<H', (code << 6) | len(body)) + body
    return struct.pack('<HI', (code << 6) | 0x3F, len(body)) + body


def rect(xmin, xmax, ymin, ymax):
    vals = [xmin, xmax, ymin, ymax]
    nbits = max(v.bit_length() for v in vals) + 1
    bits = format(nbits, '05b') + ''.join(format(v & ((1 << nbits) - 1), f'0{nbits}b') for v in vals)
    bits += '0' * (-len(bits) % 8)
    return bytes(int(bits[i:i + 8], 2) for i in range(0, len(bits), 8))


def build_avm1(path):
    body = rect(0, 550 * 20, 0, 400 * 20) + struct.pack('<HH', 30 << 8, 3)
    body += tag(69, struct.pack('<I', 0))                  # FileAttributes: no AS3, no network
    body += tag(9, b'\x20\x20\x40')                        # SetBackgroundColor
    body += tag(12, frame1()) + tag(1, b'')                # DoAction + ShowFrame (frame 1)
    body += tag(12, frame_n(False)) + tag(1, b'')          # frame 2
    body += tag(12, frame_n(True)) + tag(1, b'')           # frame 3
    body += tag(0, b'')                                    # End
    data = b'FWS' + bytes([8]) + struct.pack('<I', 8 + len(body)) + body
    path.write_bytes(data)
    return len(data)

# ----------------------------------------------------------------------------- AVM2
def build_avm2(path):
    pg = glob.glob(str(here / 'target/wii/release/build/ruffle_core/*/out/playerglobal_import.abc'))
    if not pg:
        sys.exit('playerglobal_import.abc not found: run build.py first')
    asc = here / 'third_party/ruffle/tools/asc/asc.jar'
    src = here / 'testswf/avm2'
    subprocess.run(['java', '-classpath', str(asc), 'macromedia.asc.embedding.Main', '-AS3', '-strict',
                    '-optimize', '-import', pg[0], '-swf', 'WiiFlashAvm2Test,550,400,30',
                    'WiiFlashAvm2Test.as'], cwd=src, check=True)
    data = bytearray((src / 'WiiFlashAvm2Test.swf').read_bytes())
    # asc.jar always writes SWF version 10. The test uses Flash Player 11 APIs
    # (JSON, flash.crypto, [API("674")]), so stamp the header version as 13
    # (Flash Player 11.0). Only header byte 3 of the uncompressed 'FWS' file changes.
    assert data[:3] == b'FWS' and data[3] == 10, data[:4]
    data[3] = 13
    path.write_bytes(bytes(data))
    return path.stat().st_size


if __name__ == '__main__':
    print('avm1', build_avm1(out / 'wiiflash_avm1.swf'), 'bytes')
    print('avm2', build_avm2(out / 'wiiflash_avm2.swf'), 'bytes')
    for n in ['avm1', 'avm2']:
        shutil.copyfile(here / f'testswf/{n}/wiiflash_{n}.expected.txt', out / f'wiiflash_{n}.expected.txt')
