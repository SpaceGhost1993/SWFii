"""Builds the release package "SWFii beta <version>" (folder + zip) from the packaged app out/sd-<variant>/apps/SWFii
(WIIFLASH_VARIANT=public for a public release, the default here; tester for a tester build). Output: out/release/.

    apps/SWFii/        boot.dol, meta.xml, icon.png, themes/, mapping/ pictures, LICENSES/ (the only licence folder:
                       notices of every crate and Wii library in the build, sources of the modified crates)
    wiiflash/          README.txt, CHANGES.txt, empty games/, music/, fonts/

Files that are built into boot.dol byte for byte are left out. The tool stops on: an app file it does not know, a crate
without licence information, GPL/LGPL code without a linking exception, a modified copyleft crate without a CHANGES
description, a drive path in boot.dol, a version text that is not VERSION.toml's, games/saves/logs. It never deletes and
refuses an existing output. The two forwarder channel zips are separate downloads (forwarder/) and are not made here.

Usage: python tools/make_release_package.py [--out DIR] [--unit-graph saved.json]
"""
import hashlib, os, re, subprocess, sys, tomllib, zipfile
from pathlib import Path

H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
import make_notices_m116 as notices   # noqa: E402
import swfii_version                    # noqa: E402  (Mission 116.1 H9: VERSION.toml)
VARIANT = os.environ.get('WIIFLASH_VARIANT') or 'public'
if VARIANT not in ('public', 'tester'):
    sys.exit('WIIFLASH_VARIANT must be public or tester')
REL = swfii_version.version(VARIANT)
VER = REL['meta_version'].replace('beta ', '')   # e.g. 1.16.1

APP = H / 'out' / ('sd-' + VARIANT) / 'apps' / 'SWFii'
import os, tarfile, urllib.request   # noqa: E402
# SWFii repo: crates downloaded by Cargo live in CARGO_HOME (registry / git checkouts); the upstream copy of a modified
# copyleft crate (for the source zip's diff) is fetched from crates.io once into build/upstream/ and checked by SHA-256.
CARGO_HOME = Path(os.environ.get('CARGO_HOME') or Path.home() / '.cargo').resolve()
UPSTREAM_SHA256 = {('symphonia-core', '0.5.5'): 'ea00cc4f79b7f6bb7ff87eddc065a1066f3a43fe1875979056672c9ef948c2af',
    ('symphonia-bundle-mp3', '0.5.5'): '4872dd6bb56bf5eac799e3e957aa1981086c3e613b27e0ac23b176054f7c57ed',
    ('lyon_tessellation', '1.0.15'): '579d42360a4b09846eff2feef28f538696c7d6c7439bfa65874ff3cbe0951b2c',
    ('jpeg-decoder', '0.3.2'): '00810f1d8b74be64b13dbf3db89ac67740615d6c891f0e7b6179326533011a07'}


def upstream_dir(name, ver):
    d = H / 'build' / 'upstream' / f'{name}-{ver}'
    if d.is_dir():
        return d
    want = UPSTREAM_SHA256[(name, ver)]
    data = urllib.request.urlopen(f'https://static.crates.io/crates/{name}/{name}-{ver}.crate', timeout=120).read()
    if hashlib.sha256(data).hexdigest() != want:
        sys.exit(f'{name} {ver}: downloaded crate does not match its crates.io checksum')
    d.parent.mkdir(parents=True, exist_ok=True)
    import io
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as t:
        t.extractall(d.parent, filter='data')
    return d
NAME = f'SWFii-{VER}-tester'
DOCS = ['README.txt', 'CHANGES.txt']   # Mission 116.2 (R1): assets/release/<name> -> wiiflash/<name>
DOC_PATHS = ['wiiflash/' + n for n in DOCS]
ZIP_TIME = (2026, 11, 29, 0, 0, 0)   # fixed entry time: the same input gives the same zip bytes
LICENCE_ASSETS = ['RUFFLE-LICENSE.md', 'AUDIO-THIRD-PARTY.txt', 'FONT-LICENSE-NotoSans-OFL.txt']
# 2026-11-30: version placeholder of the README/CHANGES masters and the boot.dol path scan (see the docstring)
PLACEHOLDER = '@SWFII_VERSION@'
VER_RX = re.compile(r'(?<![\d.])(\d+\.\d+(?:\.\d+)*)(?![\d.])')
DRIVE_RX = re.compile(rb'[A-Z]:\\[A-Za-z0-9_.$ -]{2,}\\'            # strings are packed: may follow another string's letter
                      rb'|(?<![A-Za-z])[a-z]:\\[A-Za-z0-9_.$ -]{2,}\\'
                      rb'|(?<![A-Za-z])[A-Za-z]:/(?!/)[A-Za-z0-9_.$ -]{2,}/'   # not sd:/ usb:/ http://
                      rb'|(?i:[A-Z]:[\\/]+Users[\\/])')
LAST_PATH_TOLERATED = (1, 18)   # beta 1.18 was tested and released with build paths inside; later versions must have none


def vtuple(v):
    return tuple(int(x) for x in v.split('.'))


def render_doc(name):
    """assets/release/<name> with @SWFII_VERSION@ -> VERSION.toml [release] meta_version; underlines resized."""
    lines = (H / 'assets' / 'release' / name).read_text(encoding='utf-8').replace('\r\n', '\n').split('\n')
    if not any(PLACEHOLDER in l for l in lines):
        sys.exit(f'assets/release/{name} has no {PLACEHOLDER}: version texts must come from VERSION.toml, not be typed by hand')
    for i, l in enumerate(lines):
        if PLACEHOLDER in l:
            lines[i] = l.replace(PLACEHOLDER, REL['meta_version'])
            nxt = lines[i + 1] if i + 1 < len(lines) else ''
            if len(nxt) >= 3 and set(nxt) <= {'='} | {'-'} and len(set(nxt)) == 1:
                lines[i + 1] = nxt[0] * len(lines[i])
    t = '\n'.join(lines)
    if '@SWFII' in t:
        sys.exit(f'assets/release/{name}: unreplaced placeholder')
    return t


def title_problems(name, text):
    """A shipped text file may name only the current SWFii version in its title (first non-empty line)."""
    out = []
    title = next((l.strip() for l in text.replace('\r\n', '\n').split('\n') if l.strip()), '')
    if re.search(r'(?i)swfii|\bbeta\b', title):
        for v in VER_RX.findall(title):
            if v != VER:
                out.append(f'{name}: title "{title}" names version {v}, VERSION.toml [release] is {VER}')
    return out


def changes_head_problems(text):
    """The newest section heading of CHANGES.txt must be the current version."""
    ls = text.replace('\r\n', '\n').split('\n')
    heads = [ls[i].strip() for i in range(len(ls) - 1) if ls[i].strip() and set(ls[i + 1].strip()) == {'-'}]
    if not heads or heads[0] != REL['meta_version']:
        return [f'CHANGES.txt: newest heading is {heads[0] if heads else None!r}, expected {REL["meta_version"]!r}']
    return []


def dol_path_check(dol):
    hits = [m.group(0) for m in DRIVE_RX.finditer(dol)]
    if not hits:
        print('boot.dol path scan: no absolute drive paths')
        return
    roots = sorted({h[:16].decode('latin-1') for h in hits})
    msg = f'boot.dol contains {len(hits)} absolute drive paths (e.g. {", ".join(roots[:3])})'
    if vtuple(VER) <= LAST_PATH_TOLERATED:
        print(f'WARNING: {msg}; tolerated for {VER} (already tested/released); later versions fail')
    else:
        sys.exit(f'{msg}: build with build.py --remap-path-prefix (versions after '
                 f'{".".join(map(str, LAST_PATH_TOLERATED))} must not ship build paths)')


# app files that are deliberately not shipped (documents, notes, licence files replaced by LICENSES/)
SKIP = re.compile(r'(?i)(readme|guide|mission\d+_readme|_license\.txt$|-license|licen[cs]es?/|\.example$|\.md$)')
COPYLEFT = re.compile(r'(MPL|LGPL|GPL|EPL|CDDL|EUPL|OSL)-')
# what was changed in each modified copyleft crate (written into the source zip's CHANGES.txt)
CHANGES = {
    'symphonia-core': ('symphonia-core-m102', 'WiiFlash Mission 102, 2026-11-24',
        'src/dsp/fft.rs - the FFT twiddle-factor tables are built on the heap at first use (Box<[Complex]>) instead of\n'
        '  being stored inline in the lazy statics. The values and the algorithm are unchanged. This removes 512 KiB of\n'
        '  permanent .data from the Wii program; the tables are used only by AAC decoding.\n'
        'src/io/media_source_stream.rs (WiiFlash Mission 141, 2026-12-18) - new MediaSourceStream::try_new: the same\n'
        '  stream as new(), but its read buffer is reserved fallibly and None is returned when the memory is not\n'
        '  available (the Wii has no spare memory to stop on). new() is unchanged.\n'
        'src/audio.rs (WiiFlash Mission 153, 2026-12-25) - new AudioBuffer::wiiflash_try_new: the same buffer as new(),\n'
        '  or None when the memory is not available. new() is unchanged.',
        'symphonia-bundle-mp3 0.5.5 is also modified (symphonia-bundle-mp3-m139-source.zip). The other Symphonia\n'
        'crates used by SWFii (symphonia, symphonia-codec-aac, symphonia-metadata 0.5.5) are unmodified.',
        'https://github.com/pdeljanov/Symphonia', 'Copyright (c) 2019-2022 The Project Symphonia Developers'),
    'symphonia-bundle-mp3': ('symphonia-bundle-mp3-m139', 'WiiFlash Mission 139, 2026-12-17',
        'src/layer3/mod.rs, src/decoder.rs - the decoder\'s reset() writes the initial Layer 3 state into the existing\n'
        '  state (Layer3::reset_in_place: the same zero values State::new gives) instead of allocating a new 22 KB\n'
        '  state and a 2 KB bit reservoir. Ruffle resets the decoder on every loop of a looping MP3 sound; on the Wii\n'
        '  each reset was a heap allocation (fragmentation, and an out-of-memory failure point). Decoding is unchanged.\n'
        'src/decoder.rs (WiiFlash Mission 141, 2026-12-18) - the Layer 3 state is held in a one-element boxed array\n'
        '  (State::Layer3(Box<[Layer3; 1]>)); try_new allocates it fallibly and returns Error::LimitError("mpa: decoder\n'
        '  state memory refused (WiiFlash M141)") when the 22 KB are not available, instead of stopping the program.\n'
        '  Decoding is unchanged.\n'
        'src/decoder.rs (WiiFlash Mission 153, 2026-12-25) - the buffer for one decoded frame is made in try_new,\n'
        '  fallibly, with the same error; made again if the first frame has another specification. Decoding is unchanged.',
        'symphonia-core 0.5.5 is also modified (symphonia-core-m102-source.zip). The other Symphonia crates used by\n'
        'SWFii (symphonia, symphonia-codec-aac, symphonia-metadata 0.5.5) are unmodified.',
        'https://github.com/pdeljanov/Symphonia', 'Copyright (c) 2019-2022 The Project Symphonia Developers'),
}


def sha(b):
    return hashlib.sha256(b).hexdigest()


def zinfo(name):
    zi = zipfile.ZipInfo(name, ZIP_TIME)
    zi.compress_type = zipfile.ZIP_DEFLATED
    zi.external_attr = (0o40755 << 16) | 0x10 if name.endswith('/') else 0o644 << 16
    return zi


REPO_ONLY = {'SWFII-CHANGES.md'}   # repo-only note; the zip gets its own CHANGES.txt


def source_zip(crate, d, out_dir):
    """<top>-source.zip of a modified copyleft crate: its files (no target/), LICENSE (MPL text verbatim from
    RUFFLE-LICENSE.md when the crate has none) and CHANGES.txt with the diff against the vendored upstream crate."""
    if crate['name'] not in CHANGES:
        sys.exit(f"modified copyleft crate {crate['name']} has no CHANGES description in {Path(__file__).name}")
    top, when, what, others, url, holder = CHANGES[crate['name']]
    up = upstream_dir(crate['name'], crate['version'])
    files = sorted(p for p in d.rglob('*') if p.is_file() and 'target' not in p.relative_to(d).parts and p.name not in REPO_ONLY)
    rd = lambda p: p.read_bytes().replace(b'\r\n', b'\n')
    changed = [p.relative_to(d).as_posix() for p in files if not (up / p.relative_to(d)).is_file() or rd(up / p.relative_to(d)) != rd(p)]
    changed = [r for r in changed if r != 'LICENSE' or (up / r).is_file()]   # licence text added to the copy: not a code change
    if not changed:
        sys.exit(f"{crate['name']}: no difference to {up}; it should not be listed as modified")
    diff = ''
    for rel in changed:
        r = subprocess.run(['diff', '-u', '-N', '--strip-trailing-cr', str(up / rel), str(d / rel)], capture_output=True, text=True)
        lines = r.stdout.split('\n')
        lines[0] = f"--- {crate['name']}-{crate['version']}/{rel} (upstream, crates.io)"
        lines[1] = f'+++ {top}/{rel} (as built into SWFii {VER})'
        diff += '\n'.join(lines)
    lic = None
    if not any(re.match(r'(?i)licen[cs]e', p.name) for p in files):
        r = (H / 'assets' / 'RUFFLE-LICENSE.md').read_text(encoding='utf-8').split('\n')
        i = r.index('## MPL-2.0'); a = r.index('```', i) + 1; b = r.index('```', a)
        lic = '\n'.join(r[a:b]) + '\n'
        assert lic.startswith('Mozilla Public License Version 2.0')
    title = f"{top}: modified copy of {crate['name']} {crate['version']} used in SWFii {VER}"
    changes = f"""{title}
{'=' * len(title)}

Upstream: {crate['name']} {crate['version']} (crates.io; {url}), MPL-2.0,
{holder}.

Modified by the SWFii project ({when}):
  {what}

No other file was changed. The other files are identical to the upstream {crate['version']} crate, apart from Windows line endings
in some copies. All MPL-2.0 file headers are kept. {others}

LICENSE in this archive: the MPL-2.0 text. The upstream crate does not include a licence file; this text is copied
verbatim from RUFFLE-LICENSE.md in SWFii's LICENSES folder.

The complete change (unified diff, line endings ignored):

{diff}"""
    out = out_dir / f'{top}-source.zip'
    with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for p in files:
            z.writestr(zinfo(f'{top}/{p.relative_to(d).as_posix()}'), p.read_bytes(), compresslevel=9)
        if lic:
            z.writestr(zinfo(f'{top}/LICENSE'), lic, compresslevel=9)
        z.writestr(zinfo(f'{top}/CHANGES.txt'), changes, compresslevel=9)
    with zipfile.ZipFile(out) as z:
        assert z.testzip() is None
    return out.name, changed


# Mission 142: modified PERMISSIVE crates whose source ships anyway (owner requirement: the lyon fork's source, notice
# and licence travel with the package). Their own LICENSE files and CHANGES.txt are kept; a CHANGES-DIFF.txt with the
# complete change against the vendored upstream crate is added.
PERMISSIVE_SRC = {'lyon_tessellation': 'lyon_tessellation-m142', 'jpeg-decoder': 'jpeg-decoder-wii'}  # M143: + the jpeg-decoder fork


def permissive_source_zip(name, version, d, out_dir):
    top = PERMISSIVE_SRC[name]
    up = upstream_dir(name, version)
    files = sorted(p for p in d.rglob('*') if p.is_file() and 'target' not in p.relative_to(d).parts and p.name not in REPO_ONLY)
    if not (d / 'CHANGES.txt').is_file() or not any(re.match(r'(?i)licen[cs]e', p.name) for p in files):
        sys.exit(f'{top}: CHANGES.txt and the licence files must be in the crate folder')
    rd = lambda p: p.read_bytes().replace(b'\r\n', b'\n')
    ours = {'CHANGES.txt', 'LICENSE-MIT', 'LICENSE-APACHE'}
    changed = [p.relative_to(d).as_posix() for p in files if p.name not in ours
               and (not (up / p.relative_to(d)).is_file() or rd(up / p.relative_to(d)) != rd(p))]
    if not any(c.startswith('src/') for c in changed):
        sys.exit(f'{name}: no source difference to {up}; it should not be listed as modified')
    diff = ''
    for rel in changed:
        r = subprocess.run(['diff', '-u', '-N', '--strip-trailing-cr', str(up / rel), str(d / rel)], capture_output=True, text=True)
        lines = r.stdout.split('\n')
        if len(lines) > 1 and lines[0].startswith('---'):
            lines[0] = f'--- {name}-{version}/{rel} (upstream, crates.io)'
            lines[1] = f'+++ {top}/{rel} (as built into SWFii {VER})'
        diff += '\n'.join(lines)
    out = out_dir / f'{top}-source.zip'
    with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for p in files:
            z.writestr(zinfo(f'{top}/{p.relative_to(d).as_posix()}'), p.read_bytes(), compresslevel=9)
        z.writestr(zinfo(f'{top}/CHANGES-DIFF.txt'), f'Complete change of {top} against {name} {version} '
                   f'(crates.io), line endings ignored:\n\n{diff}', compresslevel=9)
    with zipfile.ZipFile(out) as z:
        assert z.testzip() is None
    return out.name, changed


def main():
    a = sys.argv[1:]
    # Mission 116.2 (R2): only this experiment's out/release/ ("SWFii beta <version>"); an existing output is refused
    dst = Path(a[a.index('--out') + 1]) if '--out' in a else H / 'out' / 'release' / ('SWFii beta ' + VER)
    assert 'desktop' not in str(dst.resolve()).lower(), 'releases are not written to the Desktop (Mission 116.2)'
    zpath = dst.with_name(dst.name + '.zip')
    (H / 'out' / 'release').mkdir(parents=True, exist_ok=True)
    contents = H / 'out' / 'release' / (dst.name + '-CONTENTS.txt')
    for p in (dst, zpath, contents):
        if p.exists():
            sys.exit(f'{p} exists already: choose a new --out (nothing is deleted by this tool)')
    dol = (APP / 'boot.dol').read_bytes()
    # Mission 116.1 (H9): the release build of VERSION.toml [release], no dev app-folder name, no H7 test hook
    assert REL['build_id'].encode() in dol and REL['title'].encode() in dol, 'boot.dol is not the release (tester) build of VERSION.toml'
    assert b'SWFii-avm1-m' not in dol and b'm1161-test-stall' not in dol and b'm117-test-kbd' not in dol, 'boot.dol contains dev-build strings'
    meta = (APP / 'meta.xml').read_text(encoding='utf-8')
    assert f"<version>{REL['meta_version']}</version>" in meta, 'meta.xml version is not VERSION.toml [release]'
    dol_path_check(dol)
    docs = {n: render_doc(n) for n in DOCS}   # 2026-11-30: versions from VERSION.toml only
    doc_problems = changes_head_problems(docs['CHANGES.txt']) + [p for n, t in docs.items() for p in title_problems(n, t)]
    if doc_problems:
        sys.exit('VERSION TEXT PROBLEMS:\n' + '\n'.join(doc_problems))

    # 1. decide every app file
    keep, left_out = [], []
    for f in sorted(p for p in APP.rglob('*') if p.is_file()):
        rel = f.relative_to(APP).as_posix()
        top = rel.split('/')[0]
        if rel in ('boot.dol', 'meta.xml', 'icon.png'):
            keep.append(rel)
        elif top in ('browser', 'mapping') and f.suffix.lower() in ('.json', '.png') and \
                (H / 'assets' / rel).is_file() and (H / 'assets' / rel).read_bytes() == f.read_bytes() and f.read_bytes() in dol:
            left_out.append((rel, 'built into boot.dol (identical bytes)'))
        elif top in ('themes', 'mapping') and f.suffix.lower() == '.png':
            keep.append(rel)
        elif SKIP.search(rel) or rel in LICENCE_ASSETS:
            left_out.append((rel, 'document / template / licence file (licences are regenerated in LICENSES/)'))
        else:
            sys.exit(f'unknown app file {rel}: decide whether it is needed at runtime and update this tool')
    dst.mkdir(parents=True)
    app_out = dst / 'apps' / 'SWFii'
    for rel in keep:
        t = app_out / rel
        t.parent.mkdir(parents=True, exist_ok=True)
        t.write_bytes((APP / rel).read_bytes())
    (dst / 'wiiflash' / 'games').mkdir(parents=True)
    (dst / 'wiiflash' / 'music').mkdir(parents=True)   # Mission 116.1 (P2): empty, for menu MP3s
    (dst / 'wiiflash' / 'fonts').mkdir(parents=True)   # Mission 118 (N1): empty, for an optional CJK font
    for n in DOCS:                                       # Mission 116.2 (R1): in wiiflash/, CRLF for Windows Notepad
        t = docs[n].replace('\r\n', '\n').replace('\n', '\r\n')
        (dst / 'wiiflash' / n).write_bytes(t.encode('utf-8'))

    # 2. licences: one folder
    lic = app_out / 'LICENSES'
    lic.mkdir()
    for n in LICENCE_ASSETS:
        (lic / n).write_bytes((H / 'assets' / n).read_bytes())
    g = notices.unit_graph(VARIANT) if '--unit-graph' not in a else \
        __import__('json').load(open(a[a.index('--unit-graph') + 1], encoding='utf-8'))
    entries, std_crates, problems, used, texts, from_authors, embedded = notices.build(g)
    if problems:
        sys.exit('LICENCE PROBLEMS:\n' + '\n'.join(problems))
    sys.argv = ['make_notices_m116.py', str(lic / 'THIRD-PARTY-NOTICES.txt')] + (['--unit-graph', a[a.index('--unit-graph') + 1]] if '--unit-graph' in a else [])
    notices.main()
    r = subprocess.run([sys.executable, '-I', str(H / 'tools' / 'make_wii_lib_notices_m116.py'), str(lic / 'WII-LIBRARIES-NOTICES.txt')],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit('WII-LIBRARIES-NOTICES failed: ' + r.stdout + r.stderr)
    print(r.stdout.strip())
    # modified copyleft crates -> source zips
    srcs = []
    for pid, rec in notices.crate_dirs(g).items():
        d = rec['dir']
        pk = tomllib.load(open(d / 'Cargo.toml', 'rb')).get('package', {})
        licence = pk.get('license') if isinstance(pk.get('license'), str) else ''
        if not COPYLEFT.search(' AND '.join(notices.choose(licence)) + '-' if licence else ''):
            if pk.get('name') in PERMISSIVE_SRC and CARGO_HOME not in d.resolve().parents:
                srcs.append(permissive_source_zip(pk['name'], str(pk['version']), d, lic))
            continue
        if CARGO_HOME in d.resolve().parents:
            continue   # unmodified vendored crate (cargo verifies its checksums)
        srcs.append(source_zip({'name': pk['name'], 'version': str(pk['version'])}, d, lic))
    for want in ('symphonia-core-m102-source.zip', 'symphonia-bundle-mp3-m139-source.zip', 'lyon_tessellation-m142-source.zip', 'jpeg-decoder-wii-source.zip'):
        if not any(n == want for n, _ in srcs):
            sys.exit(f'expected {want} (is that crate still patched?)')

    # 3. forbidden content (as before)
    BAD = [(re.compile(r'\.(swf|sol|flv|rec|wav|bmp|raw|bin|elf|mp3)$', re.I), 'game/save/recording/dump/music file'),
           (re.compile(r'^m\d+.*-(off|on)\.txt$|^m\d+-.*\.txt$', re.I), 'rollback/test switch file'),
           (re.compile(r'(profil|recorder|replay|inputrec|measure|export|bridge\.ini|flight|readme|\.example$)', re.I), 'diagnostic/doc file'),
           (re.compile(r'^(browser|settings|controls|audio|player2|session)\.txt$', re.I), 'owner settings file')]
    problems = [f'{f.relative_to(dst)}: {why}' for f in dst.rglob('*') if f.is_file() for rx, why in BAD if rx.search(f.name)
                and f.relative_to(dst).as_posix() not in DOC_PATHS]
    # Mission 116.2 (R1): the package root holds only apps/ and wiiflash/
    top = sorted(p.name for p in dst.iterdir())
    if top != ['apps', 'wiiflash']:
        problems.append(f'package root must hold only apps/ and wiiflash/, found {top}')
    # Mission 116.1 (P4): exactly one licence folder; no licence-like file outside it
    stray = [f.relative_to(dst).as_posix() for f in dst.rglob('*') if f.is_file() and re.search(r'(?i)licen[cs]e|notice', f.name)
             and 'apps/SWFii/LICENSES/' not in f.relative_to(dst).as_posix()]
    lic_dirs = [d.relative_to(dst).as_posix() for d in dst.rglob('*') if d.is_dir() and re.match(r'(?i)licen[cs]es?$', d.name)]
    if stray or lic_dirs != ['apps/SWFii/LICENSES']:
        problems.append(f'licence files outside apps/SWFii/LICENSES: {stray}; licence folders {lic_dirs}')
    # 2026-11-30: every shipped text file may name only the current version in its title
    for f in dst.rglob('*'):
        if f.is_file() and f.suffix.lower() in ('.txt', '.md', '.xml'):
            problems += title_problems(f.relative_to(dst).as_posix(), f.read_text(encoding='utf-8', errors='replace'))
    if problems:
        sys.exit('FORBIDDEN CONTENT:\n' + '\n'.join(problems))

    # 4. contents list + zip (fixed entry times)
    files = sorted(p for p in dst.rglob('*') if p.is_file())
    rows = [f'{sha(p.read_bytes())}  {p.stat().st_size:>10}  {p.relative_to(dst).as_posix()}' for p in files]
    total = sum(p.stat().st_size for p in files)
    with zipfile.ZipFile(zpath, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for p in sorted(dst.rglob('*')):
            rel = p.relative_to(dst).as_posix()
            if p.is_dir() and not any(p.iterdir()):
                z.writestr(zinfo(rel + '/'), b'')
            elif p.is_file():
                z.writestr(zinfo(rel), p.read_bytes(), compresslevel=9)
    with zipfile.ZipFile(zpath) as z:
        assert z.testzip() is None
    zh = sha(zpath.read_bytes())
    contents.write_text(f'{dst.name}: {len(rows)} files, {total} bytes (SHA-256, size, path)\n' + '\n'.join(rows)
                        + f'\n\nzip: {zpath.name} {zpath.stat().st_size} bytes sha256 {zh}\n', encoding='utf-8')
    print(f'{len(rows)} files, {total} bytes; left out {len(left_out)} app files; source zips {srcs}; '
          f'zip {zpath.stat().st_size} bytes sha256 {zh}; scan clean')
    for rel, why in left_out:
        print(f'  left out: {rel} - {why}')


if __name__ == '__main__':
    main()
