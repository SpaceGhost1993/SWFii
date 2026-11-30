"""Original CC0 AVM1 workloads, generated without a game-specific patch."""
import struct
from pathlib import Path
import swfgen as s
H=Path(__file__).resolve().parents[1]
def A(op,b=b''):return bytes([op])+(struct.pack('<H',len(b))+b if op>=128 else b'')
def P(*args):
    b=b''
    for v in args:
        if isinstance(v,bool):b+=b'\5'+bytes([v])
        elif isinstance(v,int):b+=b'\7'+struct.pack('<i',v)
        elif v is None:b+=b'\2'
        else:b+=b'\0'+v.encode()+b'\0'
    return A(0x96,b)
GET,SET,GM,SM,POP,RET,TRACE=map(A,[0x1c,0x1d,0x4e,0x4f,0x17,0x3e,0x26])
def V(n):return P(n)+GET
def M(o,n):return o+P(n)+GM
def SV(n,v):return P(n)+v+SET
def SMEM(o,n,v):return o+P(n)+v+SM
def NEW(n):return P(0,n)+A(0x40)
def CALL(o,n,*args):return b''.join(reversed(args))+P(len(args))+o+P(n)+A(0x52)
def FN(code):return A(0x9b,b'\0\0\0'+struct.pack('<H',len(code)))+code
def TR(text):return P(text)+TRACE
def EMIT(name,setup,body,version=7):
    init=TR('START '+name)+setup+SMEM(V('_root'),'onEnterFrame',FN(body+b'\0'))
    tags=s.tag(9,b'\x30\x40\x50')+s.tag(12,init+b'\0')+s.tag(1,b'')
    out=H/'games'/f'{name}.swf';out.write_bytes(s.swf(version,640,480,40,1,tags))
    print(out.name,out.stat().st_size)

setup=SV('o',NEW('Object'))+SMEM(V('o'),'x',P(7))
EMIT('bench_property',setup,(M(V('o'),'x')+POP)*240)
setup=SV('p0',NEW('Object'))+SMEM(V('p0'),'x',P(7))
for i in range(1,8):setup+=SV('p'+str(i),NEW('Object'))+SMEM(V('p'+str(i)),'__proto__',V('p'+str(i-1)))
EMIT('bench_proto',setup,(M(V('p7'),'x')+POP)*120)
EMIT('bench_allocation',b'',(NEW('Object')+POP+NEW('Array')+POP)*100)
EMIT('bench_gc',SV('live',NEW('Array'))+b''.join(SMEM(V('live'),str(i),NEW('Object')) for i in range(300)),(NEW('Object')+POP)*250)
for name,count in [('bench_hover',180),('bench_clips',64),('bench_hit',64)]:
    setup=b''.join(SV('c'+str(i),CALL(V('_root'),'createEmptyMovieClip',P('c'+str(i)),P(10+i))) for i in range(count))
    if name=='bench_hover':body=b''
    elif name=='bench_clips':body=b''.join(SMEM(V('c'+str(i)),'_x',P(i*3))+SMEM(V('c'+str(i)),'_rotation',P(i)) for i in range(count))
    else:body=b''.join(CALL(V('c'+str(i)),'hitTest',P(320),P(240),P(True))+POP for i in range(count))
    EMIT(name,setup,body)
EMIT('bench_native',SV('str',P('abcdefghijklmnopqrstuvwxyz')),(CALL(V('str'),'substring',P(3),P(10))+POP+CALL(V('Math'),'sqrt',P(12345))+POP)*100)
# No static handler-result cache is permitted: mutate handlers and prototypes
# every frame, including case differences and a getter-valued membership entry.
for version in [6,7]:
    setup=SV('c',CALL(V('_root'),'createEmptyMovieClip',P('c'),P(50)))
    body=SMEM(V('c'),'onRollOver',FN(TR('rollover')+b'\0'))
    body+=V('c')+P('onRollOver')+A(0x3a)+POP
    body+=SMEM(M(V('MovieClip'),'prototype'),'onRelease',FN(TR('release')+b'\0'))
    body+=M(V('MovieClip'),'prototype')+P('onRelease')+A(0x3a)+POP
    body+=SMEM(V('c'),'ONPRESS',P(1))+V('c')+P('ONPRESS')+A(0x3a)+POP
    EMIT('button_semantics_v'+str(version),setup,body,version)

# A repeatable synthetic before/during/after allocation-pressure scene. This
# changes the number of ordinary clips, not game physics or interpreter timing.
tags=s.tag(9,b'\x30\x40\x50')
for frame in range(1,241):
    code=b''
    if frame==1:
        code=TR('PHASE baseline')+b''.join(SV('c'+str(i),CALL(V('_root'),'createEmptyMovieClip',P('c'+str(i)),P(i+10))) for i in range(20))
    if frame==61:
        code=TR('PHASE heavy')+b''.join(SV('c'+str(i),CALL(V('_root'),'createEmptyMovieClip',P('c'+str(i)),P(i+10))) for i in range(20,200))
    if frame==181:
        code=TR('PHASE cleanup')+b''.join(CALL(V('c'+str(i)),'removeMovieClip')+POP+SV('c'+str(i),P(None)) for i in range(20,200))
    if code:tags+=s.tag(12,code+b'\0')
    tags+=s.tag(1,b'')
(H/'games/bench_lifetime.swf').write_bytes(s.swf(7,640,480,40,240,tags))
# Visible, timeline-driven handler mutation across separate hover updates.
for version in [6,7]:
    root=V('_root');clip=V('c');proto=M(V('MovieClip'),'prototype')
    setup=SV('c',CALL(root,'createEmptyMovieClip',P('c'),P(100)))
    setup+=CALL(clip,'beginFill',P(0x30a060))+POP+CALL(clip,'moveTo',P(0),P(0))+POP
    for x,y in [(150,0),(150,150),(0,150),(0,0)]:setup+=CALL(clip,'lineTo',P(x),P(y))+POP
    setup+=CALL(clip,'endFill')+POP
    callback=FN(TR('handler')+b'\0')
    phases=[setup,SMEM(clip,'onPress',callback),clip+P('onPress')+A(0x3a)+POP,
      SMEM(proto,'onRollOver',callback),proto+P('onRollOver')+A(0x3a)+POP,
      SMEM(clip,'ONPRESS',P(1)),clip+P('ONPRESS')+A(0x3a)+POP,
      CALL(clip,'addProperty',P('onRelease'),FN(TR('getter')+callback+RET),P(None))+POP]
    tags=s.tag(9,b'\x30\x40\x50')
    for code in phases:tags+=s.tag(12,code+b'\0')+s.tag(1,b'')
    (H/'games'/f'button_semantics_v{version}.swf').write_bytes(s.swf(version,640,480,40,len(phases),tags))

# References must retain Flash's original-path/rename/recreation behaviour.
for version in [5,6,7,8]:
    setup=SV('c',CALL(V('_root'),'createEmptyMovieClip',P('original'),P(300)))
    setup+=SV('ref',M(V('_root'),'original'))
    def value_trace(label,expr):return P(label)+expr+A(0x47)+TRACE
    setup+=value_trace('before:',V('ref'))
    setup+=SMEM(V('c'),'_name',P('renamed'))+value_trace('renamed:',V('ref'))
    setup+=CALL(V('c'),'removeMovieClip')+POP
    setup+=SV('newc',CALL(V('_root'),'createEmptyMovieClip',P('original'),P(300)))+SMEM(V('newc'),'marker',P(77))
    setup+=value_trace('recreated:',M(V('ref'),'marker'))+value_trace('stored-path:',V('ref'))
    setup+=CALL(V('newc'),'removeMovieClip')+POP
    setup+=value_trace('missing:',M(V('ref'),'marker'))
    # Nested names and empty components must keep exact splitting semantics.
    setup+=SV('parent',CALL(V('_root'),'createEmptyMovieClip',P('parent'),P(310)))
    setup+=SV('child',CALL(V('parent'),'createEmptyMovieClip',P('child'),P(1)))
    setup+=SV('nested',M(V('parent'),'child'))+value_trace('nested:',V('nested'))
    if version>=7:
        setup+=SV('wide',CALL(V('_root'),'createEmptyMovieClip',P('caf'+chr(233)),P(320)))+value_trace('wide:',V('wide'))
    EMIT('mc_reference_v'+str(version),setup,b'',version)
setup=SV('c',CALL(V('_root'),'createEmptyMovieClip',P('c'),P(1)))
EMIT('bench_mc_reference',setup,(M(V('_root'),'c')+POP)*240)
setup+=SV('saved',M(V('_root'),'c'))+CALL(V('c'),'removeMovieClip')+POP
setup+=SV('c',CALL(V('_root'),'createEmptyMovieClip',P('c'),P(1)))+SMEM(V('c'),'marker',P(5))
EMIT('bench_mc_stale',setup,(M(V('saved'),'marker')+POP)*240)

# Flash 5 has no createEmptyMovieClip API: use original timeline sprites so
# this case genuinely exercises references instead of tracing undefined.
setup=SV('c',M(V('_root'),'original'))+SV('ref',V('c'))
setup+=P('before:')+V('ref')+A(0x47)+TRACE
setup+=SMEM(V('c'),'_name',P('renamed'))+P('renamed:')+V('ref')+A(0x47)+TRACE
setup+=CALL(V('c'),'removeMovieClip')+POP+P('missing:')+M(V('ref'),'marker')+A(0x47)+TRACE
sprite=s.tag(39,struct.pack('<HH',1,1)+s.tag(1,b'')+s.tag(0,b''))
tags=s.tag(9,b'\x30\x40\x50')+sprite+s.place(1,char=1,name='original')+s.tag(12,setup+b'\0')+s.tag(1,b'')
(H/'games/mc_reference_v5.swf').write_bytes(s.swf(5,640,480,40,1,tags))
