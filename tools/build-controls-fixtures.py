"""Original CC0 keyboard/mouse/drag fixtures. No third-party SWFs read."""
from pathlib import Path
import subprocess,sys,shutil,importlib.util
H=Path(__file__).resolve().parents[1];sys.path.insert(0,str(H/'tools'))
spec=importlib.util.spec_from_file_location('w',H/'tools/build-avm1-workloads.py');w=importlib.util.module_from_spec(spec);spec.loader.exec_module(w)
P,V,M,A,CALL,SV,SMEM,FN,TR,POP=w.P,w.V,w.M,w.A,w.CALL,w.SV,w.SMEM,w.FN,w.TR,w.POP
root=V('_root');clip=V('box');key=V('Key')
setup=SV('box',CALL(root,'createEmptyMovieClip',P('box'),P(10)))
setup+=CALL(clip,'beginFill',P(0x30a060))+POP+CALL(clip,'moveTo',P(0),P(0))+POP
for x,y in [(50,0),(50,50),(0,50),(0,0)]:setup+=CALL(clip,'lineTo',P(x),P(y))+POP
setup+=CALL(clip,'endFill')+POP+SMEM(clip,'_x',P(300))+SMEM(clip,'_y',P(250))
setup+=CALL(root,'createTextField',P('title'),P(2),P(10),P(10),P(620),P(55))+POP
setup+=SMEM(M(root,'title'),'text',P('Original AVM1 controls test: arrows/WASD move box. Click/drag. HOME > RIGHT settings.'))
setup+=CALL(root,'createTextField',P('field'),P(3),P(30),P(80),P(560),P(65))+POP
setup+=SMEM(M(root,'field'),'type',P('input'))+SMEM(M(root,'field'),'border',P(True))+SMEM(M(root,'field'),'background',P(True))+SMEM(M(root,'field'),'backgroundColor',P(0xffffff))
for event,label in [('onKeyDown','KD:'),('onKeyUp','KU:')]:setup+=SMEM(root,event,FN(P(label)+CALL(key,'getCode')+A(0x47)+A(0x26)+b'\0'))
setup+=CALL(key,'addListener',root)+POP
for event,label in [('onMouseDown','MOUSE:down'),('onMouseUp','MOUSE:up')]:setup+=SMEM(root,event,FN(TR(label)+b'\0'))
# MovieClip onMouseDown/onMouseUp already receive broadcast events; no second Mouse listener.
setup+=SMEM(clip,'onPress',FN(CALL(V('this'),'startDrag')+POP+TR('DRAG:start')+b'\0'))
for event in ['onRelease','onReleaseOutside']:setup+=SMEM(clip,event,FN(CALL(V('this'),'stopDrag')+POP+TR('DRAG:stop')+b'\0'))
body=b''
for axis,positive,negative in [('_x',[39,68],[37,65]),('_y',[40,83],[38,87])]:
 value=M(clip,axis)
 for sign,codes in [(1,positive),(-1,negative)]:
  for code in codes:value+=CALL(key,'isDown',P(code))+P(3)+A(0x0c)+A(0x0a if sign==1 else 0x0b)
 body+=SMEM(clip,axis,value)
body+=P('POS:')+M(clip,'_x')+A(0x47)+P(',')+A(0x47)+M(clip,'_y')+A(0x47)+A(0x26)
w.EMIT('controls_avm1',setup+TR('CONTROLS AVM1 READY'),body,8)
pg=sorted((H/'target-host-perf').rglob('playerglobal_import.abc'))[0]
asc=H/'third_party/ruffle/tools/asc/asc.jar'
subprocess.run(['java','-classpath',str(asc),'macromedia.asc.embedding.Main','-AS3','-strict','-optimize','-import',str(pg),'-swf','ControlsTest,640,480,30','ControlsTest.as'],cwd=H/'games-src/avm2',check=True)
shutil.copy2(H/'games-src/avm2/ControlsTest.swf',H/'games/controls_avm2.swf')
