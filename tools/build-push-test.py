"""Original CC0 AVM1 mixed-Push regression, no third-party game data."""
import struct, sys
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent))
import swfgen as s
def push(b):return b'\x96'+struct.pack('<H',len(b))+b
def string(v):return b'\0'+v.encode()+b'\0'
def trace(v):return push(string(v))+b'\x26'
a=trace('PUSH TEST START')
pool=struct.pack('<H',2)+b'alpha\0beta\0'
a+=b'\x88'+struct.pack('<H',len(pool))+pool
a+=push(b'\x07'+struct.pack('<i',42))+b'\x87\x01\0\x01\x17'
values=[b'\x08\x00',b'\x04\x01',b'\x07'+struct.pack('<i',-7),b'\x05\xff',
        b'\x02',b'\x03',b'\x01'+struct.pack('<f',1.5),string('last')]
a+=push(b''.join(values))+b'\x26'*8
# Nine values exercise the exact upstream fallback, including 16-bit pool index.
a+=push(b'\x09\x01\0'*9)+b'\x26'*9
# Double words in SWF are stored high 32-bit word first, each word little-endian.
bits=struct.unpack('<Q',struct.pack('<d',-3.25))[0]
a+=push(b'\x06'+struct.pack('<II',bits>>32,bits&0xffffffff))+b'\x26'
a+=push(b'\x08\xff')+b'\x26' # Out-of-range pool entry must still warn/return undefined.
a+=trace('PUSH TEST END')+b'\x07\0' # stop(), End
t=s.tag(9,b'\x40\x40\x40')+s.define_font2_device(1,'_sans')
t+=s.define_edit_text(2,0,0,600,80,1,24,(255,255,255),'Push decoder test: see trace on diagnostics page 1.')
t+=s.place(1,char=2,mtx=s.matrix(tx=20*20,ty=40*20))
t+=s.tag(12,a)+s.tag(1,b'')+s.tag(0,b'')
body=s.rect(0,640*20,0,480*20)+struct.pack('<HH',30*256,1)+t
out=Path(__file__).resolve().parents[1]/'games/push_regression.swf'
out.write_bytes(b'FWS\x08'+struct.pack('<I',len(body)+8)+body)
print(out,len(body)+8,'bytes')
