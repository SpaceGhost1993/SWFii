"""Mission 116.1 (H9): reads VERSION.toml (the one source of SWFii's version strings).
version(variant) -> dict(build_id, title, meta_version, banner); variant 'tester' = the release build, anything else
(including '' and comparison variants) = dev. env(variant) -> the compile-time environment variables."""
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def version(variant=''):
    v = tomllib.loads((ROOT / 'VERSION.toml').read_text(encoding='utf-8'))
    d = dict(v['release' if variant in ('tester', 'public') else 'dev'])
    for k in ('build_id', 'title', 'meta_version', 'tag'):
        if not d.get(k) or any(c in d[k] for c in ('"', '\\', '\n')):
            raise SystemExit(f'VERSION.toml: bad {k!r}')
    d['banner'] = d['build_id']
    return d


def env(variant='', stamp='pc'):
    d = version(variant)
    return {'SWFII_BUILD_ID': d['build_id'], 'SWFII_BANNER': d['banner'], 'SWFII_TITLE': d['title'], 'SWFII_TAG': d['tag'],
            'SWFII_STAMP': stamp}


# Mission 133 (P0 build identity): every Wii build gets a short build stamp (UTC "MMDD.HHMM"), written by build.py to
# out[/<variant>]/build-stamp.txt BEFORE cargo runs. The Rust code shows it after the version tag on FATAL/OOM lines
# ("b1.33 #1210.0412 OOM ...") and on every "Build:" line; link.py puts it in the C boot banner and FAILS when boot.dol
# does not contain it (a stale staticlib from an earlier build cannot be linked under a new stamp); the release package
# tool records it with the boot.dol SHA-256 in the package CONTENTS.
def stamp_path(variant=''):
    return ROOT / 'out' / variant / 'build-stamp.txt' if variant else ROOT / 'out' / 'build-stamp.txt'


def new_stamp(variant=''):
    import datetime, os
    # SWFII_STAMP=MMDD.HHMM repeats the stamp of an earlier build (to compare two builds byte for byte)
    s = os.environ.get('SWFII_STAMP') or datetime.datetime.now(datetime.timezone.utc).strftime('%m%d.%H%M')
    p = stamp_path(variant); p.parent.mkdir(parents=True, exist_ok=True); p.write_text(s + chr(10), encoding='ascii')
    return s


def read_stamp(variant=''):
    s = stamp_path(variant).read_text(encoding='ascii').strip()
    if not s or len(s) > 16 or any(c in s for c in ('"', chr(92), ' ')):
        raise SystemExit(f'bad build stamp {s!r}')
    return s
