r"""Mission 118 (F7): original CC0 automatic-game-folder fixtures, written by this project's own tools.

  python -I tools\build-m118-fixtures.py [--out <new folder>]     (default games-m118; never overwrites)

The output folder plays the role of SD:/wiiflash/games. Every SWF is a tiny AVM1 movie (SWF 8, 640x480) that shows its
own name in large text on a coloured background, so a screenshot proves which file started.

  f118_plain.swf                 a plain SWF directly in games\ (the list must look the same as before)
  f118_one\      game.swf, data\level1.swf                  one top-level .swf -> ONE entry "f118_one" (game.swf)
  f118_multi\    alpha.swf, beta.swf, gamma.swf, assets\    several .swf + game files -> ONE entry, start file picked
  f118_cat\      cat_one.swf, cat_two.swf, cat_one.png      only .swf (+ their previews) -> category: two entries
  f118_wrap\     F118 Inner\main.swf, F118 Inner\music\x.txt   wrapper folder -> ONE entry "f118_wrap" (main.swf)
  f118_swfii\    x.swf, y.swf, data\, swfii.txt (main = y.swf, title = F118 Swfii Title)   swfii.txt wins
  f118_badswfii\ game.swf, swfii.txt (main = missing.swf)   invalid swfii.txt -> automatic rules (one entry), logged
  f118_empty\    .keep only                                 not listed
  f118_onlydata\ readme.txt                                 not listed (logged)
  f118_deep\     a\b\game.swf                               not listed (nested more than one folder deep; logged)
"""
import struct
import sys
from pathlib import Path

H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
import swfgen as S  # noqa: E402

OUT = Path(sys.argv[sys.argv.index('--out') + 1]).resolve() if '--out' in sys.argv else H / 'games-m118'
COLOURS = [(40, 90, 160), (150, 50, 50), (40, 130, 70), (120, 70, 150), (150, 110, 30), (30, 120, 130)]
_n = [0]


def label_swf(text):
    """SWF 8: background colour + the text in 40 px yellow, centred."""
    c = COLOURS[_n[0] % len(COLOURS)]
    _n[0] += 1
    t = S.tag(69, struct.pack('<I', 0))
    t += S.tag(9, bytes(c))
    t += S.define_font2_device(1, '_sans')
    t += S.define_edit_text(2, 0, 180, 640, 260, 1, 40, (255, 230, 80), text, align=2)
    t += S.define_edit_text(3, 0, 300, 640, 340, 1, 18, (255, 255, 255), 'Mission 118 folder fixture (CC0)', align=2)
    t += S.place(1, 2) + S.place(2, 3)
    t += S.tag(1, b'')
    return S.swf(8, 640, 480, 30, 1, t)


def put(rel, data):
    p = OUT / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        data = data.encode('utf-8')
    p.write_bytes(data)


def swf(rel):
    put(rel, label_swf(rel.replace('\\', '/')))


def main():
    if OUT.exists():
        sys.exit(f'{OUT} exists; choose a new folder with --out')
    swf('f118_plain.swf')
    swf('f118_one/game.swf')
    swf('f118_one/data/level1.swf')
    for n in ('alpha', 'beta', 'gamma'):
        swf(f'f118_multi/{n}.swf')
    put('f118_multi/assets/readme.txt', 'game data\n')
    swf('f118_cat/cat_one.swf')
    swf('f118_cat/cat_two.swf')
    from PIL import Image
    (OUT / 'f118_cat').mkdir(parents=True, exist_ok=True)
    Image.new('RGB', (64, 48), (200, 60, 60)).save(OUT / 'f118_cat/cat_one.png')
    swf('f118_wrap/F118 Inner/main.swf')
    put('f118_wrap/F118 Inner/music/x.txt', 'companion file\n')
    swf('f118_swfii/x.swf')
    swf('f118_swfii/y.swf')
    put('f118_swfii/data/d.txt', 'data\n')
    put('f118_swfii/swfii.txt', 'main = y.swf\ntitle = F118 Swfii Title\n')
    swf('f118_badswfii/game.swf')
    put('f118_badswfii/swfii.txt', 'main = missing.swf\n')
    put('f118_empty/.keep', '')
    put('f118_onlydata/readme.txt', 'no game here\n')
    swf('f118_deep/a/b/game.swf')
    n = sum(1 for p in OUT.rglob('*') if p.is_file())
    print(f'wrote {n} files to {OUT}')


main()
