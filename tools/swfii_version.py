"""Mission 116.1 (H9): reads VERSION.toml (the one source of SWFii's version strings).
version(variant) -> dict(build_id, title, meta_version, banner); variant 'tester' = the release build, anything else
(including '' and comparison variants) = dev. env(variant) -> the compile-time environment variables."""
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def version(variant=''):
    v = tomllib.loads((ROOT / 'VERSION.toml').read_text(encoding='utf-8'))
    d = dict(v['release' if variant == 'tester' else 'dev'])
    for k in ('build_id', 'title', 'meta_version', 'tag'):
        if not d.get(k) or any(c in d[k] for c in ('"', '\\', '\n')):
            raise SystemExit(f'VERSION.toml: bad {k!r}')
    d['banner'] = d['build_id']
    return d


def env(variant=''):
    d = version(variant)
    return {'SWFII_BUILD_ID': d['build_id'], 'SWFII_BANNER': d['banner'], 'SWFII_TITLE': d['title'], 'SWFII_TAG': d['tag']}
