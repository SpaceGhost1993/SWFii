from pathlib import Path
import subprocess,sys,shutil
H=Path(__file__).resolve().parents[1]
common=['--perf','--profile','--offscreen-fast','--bitmap-backing','--fast-push','--single-lookup','--button-atoms','--lazy-clip-paths']
def run(args,log):
 print('START',log,flush=True)
 with (H/'logs'/log).open('w',encoding='utf8')as f:p=subprocess.run(args,cwd=H,stdout=f,stderr=subprocess.STDOUT)
 print('END',log,p.returncode,flush=True);assert p.returncode==0,log
for mode,flag in [('reference',[]),('candidate',['--borrowed-indices'])]:
 run([sys.executable,'host-build.py','final-'+mode,*common,*flag,*(['--test']if flag else []),'--bin','player-performance'],'final-'+mode+'-driver.txt')
 shutil.copy2(H/'target-host-perf/release/player-performance.exe',H/'out'/f'{mode}.exe')
# The integration test builds all normal binaries, including the current stress host.
run([sys.executable,'host-build.py','final-gc',*common,'--borrowed-indices','--gc-test'],'final-gc-driver.txt')
print('NORMAL HOST BUILDS COMPLETE',flush=True)
