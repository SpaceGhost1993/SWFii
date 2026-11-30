"""Original CC0 AVM1 semantics probes; baseline output is preserved verbatim."""
from pathlib import Path
import struct
import swfgen as s
H=Path(__file__).resolve().parents[1]
ns={'__file__':str(H/'tools/build-avm1-workloads.py')}
source=(H/'tools/build-avm1-workloads.py').read_text();exec(source[:source.index('setup=SV(')],ns)
for n in ['A','P','V','M','SV','SMEM','NEW','CALL','FN','TR']:globals()[n]=ns[n]
def fun(n,*args):return b''.join(reversed(args))+P(len(args),n)+A(0x3d)
def trace(v):return v+A(0x26)
def string(v):return v+A(0x4b)
def plus(a,b):return a+b+A(0x47)
for version in [5,6,7,8]:
 code=TR('SEMANTICS v'+str(version))
 for label,value in [('integer',P(123)),('boolean',P(True)),('false',P(False)),('null',P(None)),('undefined',A(0x96,b'\x03'))]:
  code+=trace(plus(P(label+':'),string(value)))
 code+=trace(plus(P('concat:'),plus(P('ab'),P('cd'))))
 code+=SV('dyn',plus(P('pro'),P('p')))+SV('proto',NEW('Object'))+SMEM(V('proto'),'prop',P(42))+SV('obj',NEW('Object'))+SMEM(V('obj'),'__proto__',V('proto'))
 code+=trace(V('obj')+V('dyn')+A(0x4e))+SMEM(V('obj'),'PrOp',P(99))+trace(M(V('obj'),'prop'))+trace(M(V('obj'),'PrOp'))
 code+=trace(V('obj')+V('obj')+A(0x49))+trace(V('obj')+NEW('Object')+A(0x49))
 code+=SV('scoped',P('outer'))+SMEM(V('_root'),'f',FN(SV('local',P('inner'))+trace(M(V('arguments'),'0'))+trace(V('scoped'))+V('local')+A(0x3e)))+trace(CALL(V('_root'),'f',P('argument')))
 maker=FN(P('capturedLocal','closure')+A(0x3c)+FN(V('capturedLocal')+A(0x3e))+A(0x3e))
 code+=SMEM(V('_root'),'maker',maker)+SV('closureFn',CALL(V('_root'),'maker'))+SV('capturedLocal',P('globalChanged'))+trace(fun('closureFn'))
 with_body=trace(V('scopeGlobal'))+b'\0'
 code+=SV('scopeGlobal',P('global'))+SV('scopeObj',NEW('Object'))+SMEM(V('scopeObj'),'scopeGlobal',P('with'))+V('scopeObj')+A(0x94,struct.pack('<H',len(with_body)))+with_body+trace(V('scopeGlobal'))
 # Build wide strings through UTF-16 codes, independent of SWF byte encoding.
 code+=trace(CALL(V('String'),'fromCharCode',P(65),P(0x03bb),P(0x4e2d)))
 create_first=(CALL(V('template'),'duplicateMovieClip',P('first'),P(10))+A(0x17)+SV('c',M(V('_root'),'first'))) if version==5 else SV('c',CALL(V('_root'),'createEmptyMovieClip',P('first'),P(10)))
 code+=create_first+SV('captured',V('c'))+trace(string(V('captured')))
 code+=trace(V('captured')+V('c')+A(0x49))
 code+=SMEM(V('c'),'_name',P('renamed'))+trace(string(V('captured')))+SMEM(V('c'),'marker',P('old'))
 code+=trace(V('captured')+V('c')+A(0x49))
 recreate=(CALL(V('template'),'duplicateMovieClip',P('first'),P(11))+A(0x17)+SV('replacement',M(V('_root'),'first'))) if version==5 else SV('replacement',CALL(V('_root'),'createEmptyMovieClip',P('first'),P(11)))
 code+=CALL(V('c'),'removeMovieClip')+A(0x17)+recreate+SMEM(V('replacement'),'marker',P('new'))
 code+=trace(string(V('captured')))+trace(M(V('captured'),'marker'))
 code+=trace(V('captured')+V('replacement')+A(0x49))
 code+=SMEM(V('replacement'),'_name',P('again'))+trace(string(V('captured')))
 code+=trace(V('captured')+V('replacement')+A(0x49))
 code+=SMEM(V('_root'),'pass',FN(M(V('arguments'),'0')+A(0x3e)))+trace(string(CALL(V('_root'),'pass',V('captured'))))
 # Captured reference crosses ShowFrame and timeline name changes.
 sprite=(s.tag(39,struct.pack('<HH',1,1)+s.tag(1,b'')+s.tag(0,b''))+s.place(1,char=1,name='template')) if version==5 else b''
 tags=s.tag(9,b'\x20\x30\x40')+sprite+s.tag(12,code+b'\0')+s.tag(1,b'')
 tags+=s.tag(12,TR('NEXT TIMELINE')+trace(string(V('captured')))+A(0x07)+b'\0')+s.tag(1,b'')
 (H/'games'/f'semantics_m17_v{version}.swf').write_bytes(s.swf(version,640,480,40,2,tags))
# Repeated string coercion of the same live MovieClip, interleaved with renaming.
setup=SV('c',CALL(V('_root'),'createEmptyMovieClip',P('child'),P(10)))+SV('held',V('c'))
body=(string(V('held'))+A(0x17))*200
ns['EMIT']('bench_string_paths_m17',setup,body)
for version in [5,6,7,8]:
 code=TR('ARRAY v'+str(version))+SV('a',NEW('Array'))
 for key,value in [('0',3),('1',1),('2',2),('9',9),('10',10),('-1',-1),('01',101)]:code+=SMEM(V('a'),key,P(value))
 code+=trace(CALL(V('a'),'join',P('|')))+trace(CALL(V('a'),'pop'))+trace(CALL(V('a'),'shift'))
 code+=trace(CALL(V('a'),'unshift',P(7),P(8)))+trace(CALL(V('a'),'splice',P(1),P(2),P(6),P(5)))+trace(CALL(V('a'),'reverse'))+trace(CALL(V('a'),'sort'))
 code+=trace(M(V('a'),'-1'))+trace(M(V('a'),'01'))+trace(M(V('a'),'length'))
 code+=SV('hits',P(0))+SV('special',NEW('Array'))+SMEM(V('special'),'length',P(3))+SMEM(V('special'),'0',P(1))+SMEM(V('special'),'2',P(3))
 getter=FN(SV('hits',plus(V('hits'),P(1)))+P(2)+A(0x3e))
 setter=FN(trace(M(V('arguments'),'0'))+b'\0')
 code+=CALL(V('special'),'addProperty',P('1'),getter,setter)+A(0x17)+trace(CALL(V('special'),'join',P(',')))+trace(CALL(V('special'),'reverse'))+trace(V('hits'))+trace(CALL(V('special'),'pop'))+trace(CALL(V('special'),'shift'))+trace(V('hits'))
 # Native data operations intentionally ignore virtual properties/read-only,
 # but delete must honor DONT_DELETE and preserve enumeration order.
 code+=SV('flags',NEW('Array'))+b''.join(SMEM(V('flags'),str(i),P(i+10))for i in range(3))
 code+=fun('ASSetPropFlags',V('flags'),P('1'),P(6),P(0))+A(0x17)+trace(CALL(V('flags'),'shift'))+trace(M(V('flags'),'1'))
 code+=SMEM(V('flags'),'1',P(99))+trace(M(V('flags'),'1'))+trace(V('flags')+P('1')+A(0x3a))
 code+=V('flags')+A(0x55)+A(0x26)+A(0x26)+A(0x17)
 code+=SMEM(M(V('Array'),'prototype'),'1',P(88))+SV('holes',NEW('Array'))+SMEM(V('holes'),'length',P(2))+SMEM(V('holes'),'0',P(1))+trace(CALL(V('holes'),'join',P('|')))
 code+=SV('generic',NEW('Object'))+SMEM(V('generic'),'length',P(-1))+trace(CALL(M(M(V('Array'),'prototype'),'push'),'call',V('generic'),P(77)))+trace(M(V('generic'),'-1'))
 wide=CALL(CALL(V('String'),'fromCharCode',P(0x03bb),P(49),P(50)),'substring',P(1))
 code+=SV('wideName',wide)+SV('wideArray',NEW('Array'))+V('wideArray')+V('wideName')+P(77)+A(0x4f)+CALL(V('wideArray'),'shift')+A(0x17)+trace(M(V('wideArray'),'11'))
 tags=s.tag(9,b'\x20\x30\x40')+s.tag(12,code+b'\0')+s.tag(1,b'')
 (H/'games'/f'indices_m17_v{version}.swf').write_bytes(s.swf(version,640,480,40,1,tags))
print('8 versioned semantics fixtures and path-coercion benchmark generated')
code=SV('a',NEW('Array'))+SMEM(V('a'),'length',P(1))
getter=FN(P('getter-sentinel')+A(0x2a))
code+=CALL(V('a'),'addProperty',P('0'),getter,FN(b'\0'))+A(0x17)
attempt=trace(CALL(V('a'),'join',P(',')))+b'\0'
catch=TR('caught')+trace(V('err'))+b'\0';finally_body=TR('finally')+b'\0'
code+=A(0x8f,bytes([3])+struct.pack('<HHH',len(attempt),len(catch),len(finally_body))+b'err\0')+attempt+catch+finally_body
attempt=trace(M(V('a'),'0'))+b'\0'
code+=A(0x8f,bytes([3])+struct.pack('<HHH',len(attempt),len(catch),len(finally_body))+b'err\0')+attempt+catch+finally_body
tags=s.tag(9,b'\x20\x30\x40')+s.tag(12,code+b'\0')+s.tag(1,b'')
(H/'games/exceptions_indices_m17.swf').write_bytes(s.swf(7,640,480,40,1,tags))
setup=SV('a',NEW('Array'))+b''.join(SMEM(V('a'),str(i),P(i))for i in range(64))
body=(CALL(V('a'),'shift')+A(0x17)+CALL(V('a'),'push',P(7))+A(0x17))*16
ns['EMIT']('bench_shift_m17',setup,body)
