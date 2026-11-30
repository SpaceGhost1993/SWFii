r"""Mission 117 (A5): builds the original CC0 multi-file fixtures into games-m117\ (that folder = SD:/wiiflash/games).

  python -I tools\build-m117-fixtures.py [--no-swfii] [--out <new folder>]   (default games-m117; never overwrites)

  mf117_as2\   main_as2.swf, levels\child_as2.swf, data\*            AS2 test (games-src\avm1\gen_m117_multifile.py)
  mf117_as3\   main_as3.swf, levels\child_as3.swf, data\*            AS3 test (games-src\avm2\MF117Main.as / MF117Child.as)
  mf117_site\  main_site.swf, data\*                                  AS2 sitelock test (_url / absolute URL from _url)
  mf117_shared\shared.txt                                             target of the "../" tests
  mf117_bad\   plain_bad.swf + an invalid swfii.txt (main file missing) -> must behave as a plain folder
  data\: vars.txt, data.xml, pic.png (16x12), pic.jpg (32x24), tone.mp3 (tests\m88-music, made by
         tools\make_music_fixtures_m88.py), 数据.txt (non-ASCII name), "with space.txt"
  swfii.txt (Mission 117 M5) in mf117_as2, mf117_as3, mf117_site (base_url) unless --no-swfii (the A6 baseline layout).
The AS3 part needs playerglobal_import.abc from a host build (target-host-perf) and Java (asc.jar of the base overlay).
"""
import glob
import shutil
import subprocess
import sys
from pathlib import Path

from PIL import Image

H = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[sys.argv.index('--out') + 1]).resolve() if '--out' in sys.argv else H / 'games-m117'
ASC = H / 'third_party/ruffle/tools/asc/asc.jar'
VARS = 'greeting=hello+from+vars&n=42'


def data(folder):
    d = folder / 'data'
    d.mkdir(parents=True, exist_ok=True)
    (d / 'vars.txt').write_text(VARS, encoding='ascii')
    (d / 'data.xml').write_text('<wiiflash>\n  <item id="1">xml ok</item>\n</wiiflash>\n', encoding='ascii')
    (d / '数据.txt').write_text(VARS, encoding='ascii')
    (d / 'with space.txt').write_text(VARS, encoding='ascii')
    Image.new('RGB', (16, 12), (40, 200, 90)).save(d / 'pic.png')
    Image.new('RGB', (32, 24), (220, 120, 40)).save(d / 'pic.jpg', quality=90)
    shutil.copyfile(H / 'tests/m88-music/tone_44100_mono.mp3', d / 'tone.mp3')


def main():
    if OUT.exists():
        sys.exit(f'{OUT} exists: choose a fresh folder (this tool never deletes)')
    OUT.mkdir()
    subprocess.run([sys.executable, '-I', str(H / 'games-src/avm1/gen_m117_multifile.py'), str(OUT)], check=True)
    pg = sorted(glob.glob(str(H / 'target*/**/ruffle_core/*/out/playerglobal_import.abc'), recursive=True))
    if not pg:
        sys.exit('playerglobal_import.abc not found: build the host harness first')
    src = H / 'games-src/avm2'
    (OUT / 'mf117_as3/levels').mkdir(parents=True)
    for cls, dst, size in (('MF117Main', OUT / 'mf117_as3/main_as3.swf', '640,480'),
                           ('MF117Child', OUT / 'mf117_as3/levels/child_as3.swf', '40,30')):
        subprocess.run(['java', '-classpath', str(ASC), 'macromedia.asc.embedding.Main', '-AS3', '-strict', '-optimize',
                        '-import', pg[0], '-swf', f'{cls},{size},30', f'{cls}.as'], cwd=src, check=True)
        shutil.move(str(src / f'{cls}.swf'), str(dst))
        for x in src.glob(f'{cls}.abc'):
            x.unlink()          # the compiler's intermediate file of this run only
    for f in ('mf117_as2', 'mf117_as3', 'mf117_site'):
        data(OUT / f)
    (OUT / 'mf117_shared').mkdir()
    (OUT / 'mf117_shared/shared.txt').write_text(VARS, encoding='ascii')
    (OUT / 'mf117_bad').mkdir()
    shutil.copyfile(OUT / 'mf117_as2/levels/child_as2.swf', OUT / 'mf117_bad/plain_bad.swf')
    (OUT / 'mf117_bad/swfii.txt').write_text('# invalid on purpose: the main file does not exist\nmain = nothere.swf\n',
                                             encoding='utf-8')
    if '--no-swfii' not in sys.argv:
        (OUT / 'mf117_as2/swfii.txt').write_text('main = main_as2.swf\ntitle = M117 multi-file test (AS2)\n', encoding='utf-8')
        (OUT / 'mf117_as3/swfii.txt').write_text('main = main_as3.swf\ntitle = M117 multi-file test (AS3)\n', encoding='utf-8')
        (OUT / 'mf117_site/swfii.txt').write_text('# a sitelocked game: SWFii reports this address as the movie URL\n'
                                                  'main = main_site.swf\ntitle = M117 sitelock test\n'
                                                  'base_url = http://www.example.com/games/site/\n', encoding='utf-8')
    for p in sorted(OUT.rglob('*')):
        if p.is_file():
            print(f'{p.stat().st_size:>8}  {p.relative_to(OUT).as_posix()}'.encode('ascii', 'backslashreplace').decode())


if __name__ == '__main__':
    main()
