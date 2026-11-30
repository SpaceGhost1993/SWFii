"""Build the original WiiFlash test games into games/ (copied to sd:/wiiflash/games/).

  target_practice.swf     games-src/avm2/TargetPractice.as   (AS3, Ruffle's bundled asc.jar)
  avm1_interactive.swf    games-src/avm1/gen_avm1_interactive.py (AVM1 / SWF 8 generator)
  sound_a_avm1_pcm_adpcm.swf  games-src/avm1/gen_sound_avm1.py   (TEST A: AVM1 PCM/ADPCM sounds, stereo)
  sound_b_avm2_mp3.swf        games-src/avm2/build_sound_avm2.py (TEST B: AS3 + MP3)
  sound_c_anim_stream.swf     games-src/avm1/gen_sound_anim.py   (TEST C: MP3 stream + animation + button sounds)
  lzma_target_practice.swf    Target Practice as an LZMA (ZWS) SWF
Also copies the three Mission #3 graphics tests (gfx_*.swf) as extra selector content.
"""
import glob, shutil, subprocess, sys
from pathlib import Path

here = Path(__file__).resolve().parent.parent
out = here / 'games'
out.mkdir(exist_ok=True)
overlay = here / 'third_party/ruffle'

subprocess.run([sys.executable, str(here / 'games-src/avm1/gen_avm1_interactive.py'), str(out / 'avm1_interactive.swf')], check=True)

pg = sorted(glob.glob(str(here / 'target*/**/ruffle_core/*/out/playerglobal_import.abc'), recursive=True))
if not pg:
    sys.exit('playerglobal_import.abc not found: build the experiment first (host-build.py)')
src = here / 'games-src/avm2'
subprocess.run(['java', '-classpath', str(overlay / 'tools/asc/asc.jar'), 'macromedia.asc.embedding.Main', '-AS3',
                '-strict', '-optimize', '-import', pg[0], '-swf', 'TargetPractice,640,480,30', 'TargetPractice.as'],
               cwd=src, check=True)
data = (src / 'TargetPractice.swf').read_bytes()
assert data[:3] == b'FWS'
(out / 'target_practice.swf').write_bytes(data)
print(out / 'target_practice.swf', len(data), 'bytes, SWF version', data[3])

# ---- Mission #5 audio tests (original, CC0; sounds synthesised by tools/audiogen.py)
subprocess.run([sys.executable, str(here / 'games-src/avm1/gen_sound_avm1.py'), str(out / 'sound_a_avm1_pcm_adpcm.swf')], check=True)
subprocess.run([sys.executable, str(here / 'games-src/avm2/build_sound_avm2.py'), str(Path(pg[0]).resolve()),
                str(overlay / 'tools/asc/asc.jar'), str(out / 'sound_b_avm2_mp3.swf')], check=True)
subprocess.run([sys.executable, str(here / 'games-src/avm1/gen_sound_anim.py'), str(out / 'sound_c_anim_stream.swf')], check=True)

# ---- Mission #5 LZMA test: Target Practice re-packed as an LZMA SWF (ZWS, version 13)
import lzma, struct  # noqa: E402
d = (out / 'target_practice.swf').read_bytes()
raw = lzma.compress(d[8:], format=lzma.FORMAT_ALONE, filters=[{'id': lzma.FILTER_LZMA1, 'dict_size': 1 << 20}])
(out / 'lzma_target_practice.swf').write_bytes(b'ZWS' + bytes([max(13, d[3])]) + struct.pack('<II', len(d), len(raw) - 13)
                                              + raw[:5] + raw[13:])

gfx = here.parent / 'ruffle-wii-graphics/testswf/out'
for f, n in [('01_gfx_avm1.swf', 'gfx_avm1_shapes.swf'), ('02_gfx_avm2_basic.swf', 'gfx_avm2_basic.swf'),
             ('03_gfx_avm2_features.swf', 'gfx_avm2_features.swf')]:
    shutil.copyfile(gfx / f, out / n)
for f in sorted(out.glob('*.swf')):
    print(f'{f.stat().st_size:>8}  {f.name}')

# Flash-authored samples from the pinned Ruffle checkout's test corpus (MIT/Apache-2.0,
# see apps/wiiflash-player/RUFFLE-LICENSE.md), copied read-only, for on-Wii comparison.
corpus = here.parents[1] / 'research/ruffle/tests/tests/swfs/visual'
for t, n in [('drawing_api/fills_and_lines', 'ruffle_sample_fills_and_lines.swf'),
             ('gradient_issue_9892', 'ruffle_sample_gradients.swf'),
             ('text/String_path_variable_button', 'ruffle_sample_text_button.swf')]:
    shutil.copyfile(corpus / t / 'test.swf', out / n)
    print('copied', n)

# Mission #6 compatibility tests (original, CC0):
#   loader_avm1.swf + loader_test/   AVM1 loadMovie/LoadVars/XML/MovieClipLoader/sandbox  (generator)
#   loader_avm2.swf                  AS3 Loader/URLLoader/loadBytes/sandbox                (LoaderTest.as)
#   draw_avm2.swf                    BitmapData.draw (CPU offscreen path)                   (DrawTest.as)
#   filter_avm2.swf                  blur/glow/drop shadow/colour matrix/cacheAsBitmap/applyFilter
#   noscale_avm2.swf                 920x320 StageScaleMode.NO_SCALE stage (fit-to-screen zoom)
subprocess.run([sys.executable, str(here / 'games-src/avm1/gen_loader_avm1.py'), str(out)], check=True)
for cls, name, size in (('LoaderTest', 'loader_avm2.swf', '640,480'), ('DrawTest', 'draw_avm2.swf', '640,480'),
                        ('FilterTest', 'filter_avm2.swf', '640,480'), ('NoScaleTest', 'noscale_avm2.swf', '920,320')):
    subprocess.run(['java', '-classpath', str(overlay / 'tools/asc/asc.jar'), 'macromedia.asc.embedding.Main', '-AS3',
                    '-strict', '-optimize', '-import', pg[0], '-swf', f'{cls},{size},30', f'{cls}.as'],
                   cwd=src, check=True)
    shutil.move(str(src / f'{cls}.swf'), str(out / name))
    print('built', name, (out / name).stat().st_size, 'bytes')
