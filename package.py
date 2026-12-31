r"""Package the independent Mission 116 SWFii app (app folder SWFii-avm1-m116; Mission 89 renamed the app folder from
wiiflash-avm1-mNN to SWFii-avm1-mNN, SD:/wiiflash/ is unchanged) locally; no SD/NAND writes.
The Homebrew Channel icon comes from assets/branding/icon.png via tools/swfii_icon.py
(validated 128x48 PNG matching the approved master; packaging stops if it is missing or outdated)."""
from pathlib import Path
import shutil, hashlib, sys
sys.path.insert(0, str(Path(__file__).resolve().parent / 'tools'))
import swfii_icon  # shared SWFii HBC icon (Mission 66)
here = Path(__file__).resolve().parent
vendor = here / 'assets' / 'crate-licenses'   # licence files of five crates (copied from the crates)
import buildenv
DKP = buildenv.devkitpro()
import os
# Mission 99: WIIFLASH_VARIANT=lto packages out/lto/boot.dol as SD:/apps/SWFii-avm1-m116-lto in out/sd-lto.
VAR = os.environ.get('WIIFLASH_VARIANT', '')
sd = here / 'out' / ('sd-' + VAR if VAR else 'sd')
app = sd / 'apps' / ('SWFii' if VAR in ('tester', 'public', 'compact') else 'SWFii-avm1-m156-' + VAR if VAR else 'SWFii-avm1-m156')  # M116 P1: tester = SWFii
APPNAME = app.name
import sys as _sys
_sys.path.insert(0, str(here / 'tools'))  # Mission 116.1 (H9): meta.xml version from VERSION.toml
import swfii_version as _sv
_VERSION = _sv.version(VAR)
assert _VERSION['build_id'].encode() in (here / 'out' / VAR / 'boot.dol' if VAR else here / 'out' / 'boot.dol').read_bytes(), 'boot.dol is not built from this VERSION.toml'
# Mission 111: the app folder name compiled into boot.dol (src/appdir.rs APP_FOLDER, the fallback when the loader gives
# no argv[0]) must be this build's folder. Until M110 the theme/browser/mapping folders were hard-coded and drifted.
import re as _re
_af = _re.search(r'pub const APP_FOLDER: &str = "([^"]+)";', (here / 'src' / 'appdir.rs').read_text(encoding='utf-8'))
assert _af and _af.group(1) == 'SWFii-avm1-m156', f'src/appdir.rs APP_FOLDER {_af and _af.group(1)} != SWFii-avm1-m156'
wf = sd / 'wiiflash'
for d in (app, wf):
    assert d.resolve().is_relative_to(sd.resolve()) and d.resolve() != sd.resolve()
    if d.exists():
        shutil.rmtree(d)
(app / 'licenses').mkdir(parents=True)
shutil.copy2(here / 'assets/LIBWIIKEYBOARD-NOTICES.txt', app / 'licenses/LIBWIIKEYBOARD-NOTICES.txt')
shutil.copy2(DKP / 'libogc/LICENSE', app / 'licenses/libogc-LICENSE.txt')
for license in (here/'third_party'/'gc-arena').glob('LICENSE*'):
    shutil.copy2(license,app/'licenses'/('gc-arena-'+license.name))
(wf / 'games').mkdir(parents=True)
# Mission 88: the menu-music folder (SWFii also creates it at startup). A README keeps it from being dropped by tools that
# skip empty folders; it is not an MP3, so it is ignored by the player. No music is shipped.
(wf / 'music').mkdir(parents=True)
(wf / 'music' / 'README.txt').write_text(
    'SWFii menu music (Missions 88-89)\n'
    '=================================\n'
    'Put MP3 files in this folder (SD:/wiiflash/music/). SWFii plays them in its own menus. Music stops as soon as you\n'
    'choose a game and never plays during a game.\n'
    'Settings (game list > Settings): Music On / Off and Music Volume (0-100 %). Defaults: On, 50 %.\n'
    'Settings > Music Player: Shuffle (On: every track once in a random order, then a new random order; Off: alphabetical\n'
    'order; default On), Play / Pause, Previous Track, Next Track, and Choose Track (a list of the files here; the chosen\n'
    'track starts at once and, with Shuffle on, the rest of the shuffled order continues after it).\n'
    'Supported: MP3 (MPEG audio layer III), mono or stereo, 8 to 48 kHz; any bit rate, including VBR. Files that are not\n'
    'MP3 (like this README), sub-folders and files that cannot be decoded are skipped. New files are found when SWFii\n'
    'starts or when you press 2 (Rescan) in the game list. No music is included with SWFii.\n', encoding='utf-8')
shutil.copy2(here / 'out' / VAR / 'boot.dol' if VAR else here / 'out' / 'boot.dol', app / 'boot.dol')
swfii_icon.install(app)  # icon.png beside boot.dol and meta.xml
# Mission 77-81: game-browser layouts for both designs (read from SD:/apps/SWFii-avm1-m116/browser/; the same
# layouts are built into boot.dol). Mission 79: the artwork is a theme in themes/ (the Red theme ships; more themes
# can be added as PNG pairs without rebuilding). Only the design matching the Wii's 4:3 / 16:9 setting is loaded.
(app / 'browser').mkdir()
for f in ('swfii_game_browser_4x3_layout.json', 'swfii_game_browser_16x9_BASE_layout.json',
          'JSON_FORMAT_GUIDE.txt', 'BROWSER_README.txt'):
    shutil.copy2(here / 'assets' / 'browser' / f, app / 'browser' / f)
# Mission 80: every theme pair in assets/themes is packaged as is (read only; never renamed,
# converted or modified; the app copy is byte-identical). The README is the app's own (paths updated for M80).
THEMES = here / 'assets' / 'themes'
(app / 'themes').mkdir()
pairs = sorted(THEMES.glob('swfii_game_browser_*_BASE_*.png'))
names = {p.name.rsplit('_BASE_', 1)[1] for p in pairs}
for n in sorted(names):
    if not ((THEMES / f'swfii_game_browser_4x3_BASE_{n}').exists() and (THEMES / f'swfii_game_browser_16x9_BASE_{n}').exists()):
        sys.exit(f'theme {n}: one of the two images is missing in {THEMES}')
for p in pairs:
    shutil.copy2(p, app / 'themes' / p.name)
shutil.copy2(here / 'assets' / 'themes' / 'THEMES_README.txt', app / 'themes' / 'THEMES_README.txt')
print(f'themes: {len(pairs)} images ({", ".join(sorted(n[:-4] for n in names))}) from {THEMES}')
# Mission 80: horizontal Wii Remote button-mapping screen: the user's artwork (theme independent; stays in
# assets/mapping/art) and the 57-element layout exported from the Coordinate Editor project.
# Mission 82: the user renamed the Horizontal artwork; same bytes, still packaged under the M80/M81 name that
# boot.dol looks for. Plus the 16:9 Horizontal, both Vertical + Nunchuk designs and the Nunchuk pop-up (all from
# assets/mapping/art, read only; SD-relative names in mapping/).
ART_DIR = here / 'assets' / 'mapping' / 'art'
MAPPING_FILES = [  # (source in ART_DIR, packaged name)
    ('SWFii 4x3 Button mapping Horizontal.png', 'SWFii 4x3 Button mapping BASE.png'),
    ('SWFii 16x9 Button mapping Horizontal.png', 'SWFii 16x9 Button mapping Horizontal.png'),
    ('SWFii 4x3 Button mapping Vertical+Nun_Chuck.png', 'SWFii 4x3 Button mapping Vertical+Nun_Chuck.png'),
    ('SWFii 16x9 Button mapping Vertical+Nun_Chuck.png', 'SWFii 16x9 Button mapping Vertical+Nun_Chuck.png'),
    ('Nunchuk_Mapping_Transparent.png', 'Nunchuk_Mapping_Transparent.png'),
    # Mission 83: the generated silver capsule button masters (tools/make_buttons_m83.py; kept for reuse in
    # assets/mapping; also built into boot.dol).
    ('../SWFii Silver Capsule Button 48px.png', 'SWFii Silver Capsule Button 48px.png'),
    ('../SWFii Silver Capsule Button 28px.png', 'SWFii Silver Capsule Button 28px.png'),
    # Mission 85: the USB keyboard mapping screen (4:3 owner artwork, 16:9 pillarboxed copy made by the Coordinate
    # Editor tools; packaged under their own names, which the M85 layouts and boot.dol use).
    ('SWFii_4x3_Button_mapping_USB_Keyboard_layout.png', 'SWFii_4x3_Button_mapping_USB_Keyboard_layout.png'),
    ('SWFii_16x9_Button_mapping_USB_Keyboard_layout.png', 'SWFii_16x9_Button_mapping_USB_Keyboard_layout.png'),
    # Mission 86: the Classic Controller Pro mapping screen (4:3 owner artwork, 16:9 pillarboxed copy made by the
    # Coordinate Editor tools) and its Analog Mapping / Shoulder Mapping pop-up artwork (unchanged, with transparency).
    ('SWFii_4x3_Button_mapping_WiiProController.png', 'SWFii_4x3_Button_mapping_WiiProController.png'),
    ('SWFii_16x9_Button_mapping_WiiProController_layout.png', 'SWFii_16x9_Button_mapping_WiiProController_layout.png'),
    ('analog mapping.png', 'analog mapping.png'),
    ('shoulder mapping.png', 'shoulder mapping.png'),
    # Mission 87: the GameCube Controller mapping screen (owner artwork, one 4:3 design, pillarboxed on 16:9) and its
    # Shoulder Mapping pop-up (L, R, Z). The Analog Mapping pop-up is the one above.
    ('SWFii_4x3_Button_mapping_GC_Controller.png', 'SWFii_4x3_Button_mapping_GC_Controller.png'),
    ('Shoulder_Mapping_GC_400x330.png', 'Shoulder_Mapping_GC_400x330.png'),
]
(app / 'mapping').mkdir()
for src, dst in MAPPING_FILES:
    if not (ART_DIR / src).exists():
        sys.exit(f'missing {ART_DIR / src}')
    shutil.copy2(ART_DIR / src, app / 'mapping' / dst)
for f in ('SWFii_4x3_Button_mapping_BASE_layout.json', 'SWFii_16x9_Button_mapping_Horizontal_layout.json',
          'SWFii_4x3_Button_mapping_Vertical_Nunchuk_layout.json', 'SWFii_16x9_Button_mapping_Vertical_Nunchuk_layout.json',
          'SWFii_Nunchuk_Mapping_Popup_layout.json', 'MAPPING_README.txt',
          'SWFii_4x3_Button_mapping_USB_Keyboard_layout.json', 'SWFii_16x9_Button_mapping_USB_Keyboard_layout.json',
          'SWFii_4x3_Button_mapping_WiiProController_layout.json', 'SWFii_16x9_Button_mapping_WiiProController_layout.json',
          'analog_mapping_layout.json', 'shoulder_mapping_layout.json',
          'SWFii_4x3_Button_mapping_GC_Controller_layout.json', 'Shoulder_Mapping_GC_400x330_layout.json'):
    shutil.copy2(here / 'assets' / 'mapping' / f, app / 'mapping' / f)
shutil.copy2(here / 'README.md', app / 'MISSION118_README.txt')
(app / 'FIXTURES_LICENSE.txt').write_text('semantics_m17_v*.swf, indices_m17_v*.swf, exceptions_indices_m17.swf and bench_*_m17.swf are original Mission17 CC0 1.0 fixtures. offscreen_bounded_avm2.swf is an original Mission16 CC0 1.0 fixture. audio_lowrate_adpcm.swf, keyboard_avm1.swf, keyboard_avm2.swf, bench_*.swf, button_semantics_*.swf and mc_reference_*.swf are original Mission13/14 fixtures; gx_thin_glyphs.swf and gx_particles.swf are original Mission12 diagnostic works, dedicated under CC0 1.0. No commercial game assets are included.\n', encoding='utf-8')
(app / 'CONTROLS_LICENSE.txt').write_text('av_check_m27.swf (Mission 27), gx_cull_m26.swf (Mission 26), gx_aa_m25.swf (Mission 25), bars_predict_m24.swf and geometry_m24.swf (Mission 24), thin_bars_m23.swf (Mission 23), display_check_m22.swf (Mission 22), *_m19_v*.swf, *_m20_v*.swf and bench_*_m19.swf (Missions 19-20), controls_avm1.swf and controls_avm2.swf, and their original test artwork/source, are dedicated under CC0 1.0. No third-party game assets.\n', encoding='utf-8')
for f in ('FONT-LICENSE-NotoSans-OFL.txt', 'RUFFLE-LICENSE.md', 'AUDIO-THIRD-PARTY.txt'):
    shutil.copy2(here / 'assets' / f, app / f)
for crate in ('nellymoser-rs-0.1.2', 'lzma-rs-0.3.0', 'rustdct-0.7.1', 'lazy_static-1.5.1', 'bitflags-1.3.2'):
    for lf in sorted((vendor / crate).glob('LICENSE*')):
        shutil.copy2(lf, app / 'licenses' / f'{crate}-{lf.name}')
for f in ('controls.txt.example', 'audio.txt.example'):
    shutil.copy2(here / 'assets' / f, wf / f)
for f in (sorted((here / 'games').rglob('*')) if (here / 'games').is_dir() else []):  # fixtures made by tools/build-*.py
    if f.is_file() and not f.name.startswith('ruffle_sample_'):
        dst = wf / 'games' / f.relative_to(here / 'games')
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(f, dst)
# Mission 28: an example only. Without a real bridge.ini the bridge stays off. The PC tools go along on the card and also in out/pc-tools.
(wf / 'diagnostics').mkdir(parents=True)
shutil.copy2(here / 'assets/bridge.ini.example', wf / 'diagnostics/bridge.ini.example')
pc = here / 'out' / 'pc-tools'
assert pc.resolve().is_relative_to((here / 'out').resolve())
pc.mkdir(exist_ok=True)
for f in ('tools/wiiflash_receiver.py', 'tools/mock_wii_sender.py', 'tools/wfb_to_png.py', 'docs/diagnostics/SETUP_GUIDE.txt', 'docs/diagnostics/RECEIVER_README.txt', 'docs/diagnostics/DIAGNOSTIC_FORMAT.md', 'docs/diagnostics/FUTURE_CONTROLS.md'):
    shutil.copy2(here / f, pc / Path(f).name)
    (wf / 'diagnostics/pc-tools').mkdir(exist_ok=True)
    shutil.copy2(here / f, wf / 'diagnostics/pc-tools' / Path(f).name)
(app / 'meta.xml').write_text('''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<app version="1">
  <name>SWFii''' + ({'lto': ' (LTO test)', 'cgu1': ' M106 cgu1', 'cgu16': ' M107 cgu16', 'tester': '', 'public': '', 'compact': ' (compact test)'}.get(VAR, '') if VAR else '') + '''</name>
  <coder>SWFii project</coder>
  <version>''' + _VERSION['meta_version'] + '''</version>
  <short_description>SWFii is a Flash player for the Nintendo Wii. Play your favorite Flash games using Wii Remotes, Classic Controllers, GameCube controllers, or a USB keyboard.</short_description>
  <long_description>SWFii is a Flash player for the Nintendo Wii. Play your favorite Flash games using Wii Remotes, Classic Controllers, GameCube controllers, or a USB keyboard.</long_description>
</app>
''', encoding='utf-8')
# Mission 111: every UI asset the menus load must be in the packaged app folder (themes, mapping art + layouts,
# browser layouts). Missing or empty files stop packaging.
_ui = {'themes': ['swfii_game_browser_4x3_BASE_*.png', 'swfii_game_browser_16x9_BASE_*.png'],
       'mapping': ['*.png', '*_layout.json'], 'browser': ['*.json']}
for _d, _pats in _ui.items():
    for _pat in _pats:
        _found = sorted((app / _d).glob(_pat))
        assert _found, f'UI assets missing: {app.name}/{_d}/{_pat}'
        for _f in _found:
            assert _f.stat().st_size > 0, f'empty UI asset {_f}'
            print(f'M111 UI asset {_f.stat().st_size:>9}  {_d}/{_f.name}')
for f in sorted(p for p in sd.rglob('*') if p.is_file() and (APPNAME in p.parts or 'wiiflash' in p.parts[len(sd.parts):len(sd.parts)+1])):
    print(f'{hashlib.sha256(f.read_bytes()).hexdigest()[:16]}  {f.stat().st_size:>9}  {f.relative_to(sd)}')
