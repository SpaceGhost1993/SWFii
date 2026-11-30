"""Original CC0 low-rate ADPCM fixture. Two 660Hz tones; no game assets."""
from pathlib import Path
import swfgen as s,audiogen as a
H=Path(__file__).resolve().parents[1]
tone=a.tone(660,0.5,5512,amp=0.4);data,_=a.adpcm(tone)
body=s.tag(9,bytes([24,32,48]))+a.define_sound(1,1,5512,False,len(tone),data)
shape=s.Shape();fill=shape.solid((40,220,100,255));shape.path(fill,0,(80,180),[('L',560,180),('L',560,280),('L',80,280),('L',80,180)]);body+=shape.encode(2)
for f in range(90):
 if f in [0,45]:body+=a.start_sound(1)+s.place(1,char=2)
 if f in [15,60]:body+=s.tag(28,bytes([1,0]))
 body+=s.tag(1,b'')
(H/'games/audio_lowrate_adpcm.swf').write_bytes(s.swf(8,640,480,30,90,body))
