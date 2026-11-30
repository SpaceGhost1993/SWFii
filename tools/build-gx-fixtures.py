"""Original CC0 glyph and particle-workload diagnostics; no game assets."""
from pathlib import Path
import math,struct
import swfgen as s
HERE=Path(__file__).resolve().parents[1]
# Original embedded lowercase i: separate rectangular dot and thin vertical stem.
b=s.Bits();b.u(1,4);b.u(0,4)
for x,y,w,h in [(64,-500,40,390),(64,-650,40,70)]:
    b.u(0,1);b.u(0b00101,5);n=s.sbits(x,y);b.u(n,5);b.s(x,n);b.s(y,n);b.u(1,1)
    for dx,dy in [(w,0),(0,h),(-w,0),(0,-h)]:
        n=max(2,s.sbits(dx,dy));b.u(1,1);b.u(1,1);b.u(n-2,4);b.u(1,1);b.s(dx,n);b.s(dy,n)
b.u(0,6)
t=s.tag(9,b'\x30\x30\x30')+s.tag(10,struct.pack('<HH',1,2)+b.bytes())
name=b'OriginalThinI';t+=s.tag(13,struct.pack('<HB',1,len(name))+name+b'\0i')
t+=s.define_font2_device(2,'_sans')
depth=1;cid=10
for row,scale in enumerate([0.5,0.75,1.0,1.25,1.5]):
    for phase in range(8):
        entry=s.Bits();entry.u(0,1);entry.s(100,12)
        text=struct.pack('<H',cid)+s.rect(0,400, -1000,400)+s.matrix()+bytes([1,12,0x8f])+struct.pack('<H',1)+b'\xff\xff\xff\xff'+struct.pack('<hhH',0,0,12*20)+b'\x01'+entry.bytes()+b'\0'
        t+=s.tag(33,text)+s.place(depth,char=cid,mtx=s.matrix(sx=scale,sy=1,tx=int((30+phase*25+phase/8)*20),ty=(50+row*70)*20))
        cid+=1;depth+=1
    t+=s.define_edit_text(cid,0,0,380,22,2,12,(255,255,255,255),f'Explosives i ilt1 | horizontal scale {scale}')
    t+=s.place(depth,char=cid,mtx=s.matrix(tx=240*20,ty=(30+row*70)*20));cid+=1;depth+=1
t+=s.tag(1,b'')
(HERE/'games/gx_thin_glyphs.swf').write_bytes(s.swf(8,640,480,30,1,t))
# Many original translucent particles, with changing affine matrices. Does not
# claim to reproduce the game's grenade, but exercises the actual submit path.
t=s.tag(9,b'\x18\x20\x28')
for shape in range(1,5):
    sh=s.Shape();f=sh.solid((255,180-shape*25,30+shape*30,96))
    sh.path(f,0,(-4,-4),[('L',4,-4),('L',4,4),('L',-4,4),('L',-4,-4)])
    t+=sh.encode(shape)
for frame in range(36):
    for i in range(180):
        angle=i*2.39996;radius=(frame*5+i%24)%210
        x=320+math.cos(angle)*radius;y=240+math.sin(angle)*radius
        a=frame*.04+i*.2;scale=.5+(i%9)*.15
        m=s.matrix(sx=math.cos(a)*scale,sy=math.cos(a)*scale,r0=math.sin(a)*scale,r1=-math.sin(a)*scale,tx=int(x*20),ty=int(y*20))
        t+=s.place(i+1,char=(i%4)+1 if frame==0 else None,mtx=m,move=frame!=0)
    t+=s.tag(1,b'')
(HERE/'games/gx_particles.swf').write_bytes(s.swf(8,640,480,30,36,t))
print('Created original embedded thin-glyph and 180-particle fixtures')
