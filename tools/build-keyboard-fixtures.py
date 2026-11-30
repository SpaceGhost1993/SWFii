from pathlib import Path
import subprocess,sys,shutil,glob
H=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(H/'tools'))
import importlib.util
spec=importlib.util.spec_from_file_location('workloads',H/'tools/build-avm1-workloads.py');w=importlib.util.module_from_spec(spec);spec.loader.exec_module(w)
P,V,M,A,CALL,SV,SMEM,FN,TR,POP,RET=w.P,w.V,w.M,w.A,w.CALL,w.SV,w.SMEM,w.FN,w.TR,w.POP,w.RET
setup=CALL(V('_root'),'createTextField',P('field'),P(1),P(30),P(70),P(560),P(80))+POP
setup+=SV('field',M(V('_root'),'field'))+SMEM(V('field'),'type',P('input'))+SMEM(V('field'),'text',P(''))
setup+=SMEM(V('field'),'border',P(True))+SMEM(V('field'),'background',P(True))+SMEM(V('field'),'backgroundColor',P(0xffffff))
setup+=SMEM(V('field'),'onChanged',FN(P('TEXT:')+M(V('field'),'text')+A(0x47)+A(0x26)+b'\0'))
setup+=SMEM(V('_root'),'onKeyDown',FN(P('KD:')+CALL(V('Key'),'getCode')+A(0x47)+A(0x26)+b'\0'))
setup+=SMEM(V('_root'),'onKeyUp',FN(P('KU:')+CALL(V('Key'),'getCode')+A(0x47)+A(0x26)+b'\0'))
setup+=CALL(V('Key'),'addListener',V('_root'))+POP+CALL(V('Selection'),'setFocus',V('field'))+POP+TR('KEYBOARD AVM1 READY')
w.EMIT('keyboard_avm1',setup,b'',8)
pg=sorted((H/'target-host-perf').rglob('playerglobal_import.abc'))[0]
asc=H/'third_party/ruffle/tools/asc/asc.jar'
subprocess.run(['java','-classpath',str(asc),'macromedia.asc.embedding.Main','-AS3','-strict','-optimize','-import',str(pg),'-swf','KeyboardTest,640,480,30','KeyboardTest.as'],cwd=H/'games-src/avm2',check=True)
shutil.copy2(H/'games-src/avm2/KeyboardTest.swf',H/'games/keyboard_avm2.swf')

