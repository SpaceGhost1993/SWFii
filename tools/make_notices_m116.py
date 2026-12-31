"""THIRD-PARTY-NOTICES.txt for the Wii build (beta 1.16 licence work, 2026-11-29).

The crate list is cargo's own unit graph for the REAL Wii build (same command/features/env as build.py, `--lib`,
-Zbuild-std=std,panic_abort, `--unit-graph`: nothing is compiled). Included: every unit built for the Wii target (the
staticlib, all its dependencies and the build-std standard library crates) plus proc-macro crates (cautious).
Excluded: build scripts and their host-only dependencies, dev-dependencies (not in the unit graph).

Per crate: licence expression (Cargo.toml), chosen licence for OR expressions (MIT preferred), copyright lines taken
from the crate's own licence/copyright files (else Cargo.toml authors), upstream URL, Apache NOTICE files verbatim, and
the crate's own licence file VERBATIM whenever it is not the standard text (any non-MIT licence file is always copied).
Standard licence texts once at the end, copied verbatim from the Rust toolchain's licences folder and from Ruffle's
LICENSE.md (= RUFFLE-LICENSE.md). Fails loudly when a crate has no licence information.

Usage: python tools/make_notices_m116.py OUT.txt [--unit-graph saved.json] [--variant tester]
"""
import html, json, os, re, subprocess, sys, tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE / 'tools')); import buildenv   # SWFii repo: toolchain location (tools/buildenv.py)
TC = buildenv.rust_toolchain()
RUST_LIC = TC / 'share/doc/rust/licenses'
RUST_COPYRIGHT_LIB = TC / 'share/doc/rust/COPYRIGHT-library.html'
STD_ROOT = buildenv.std_overlay(TC)
RUFFLE_LICENSE = HERE / 'assets/RUFFLE-LICENSE.md'
FEATURES = ('offscreen-fast,bitmap-backing,borrowed-indices,button-atoms,lazy-clip-paths,cpu-profile,fast-push,'
            'single-lookup,clip-ref-reuse,handler-filter,fast-shift,clip-eq,proto-first,fast-dispatch,child-filter,m44-resolve')
# crates modified by this project (path [patch] / overlays): shown in the entry
MODIFIED = {
    'symphonia-core': 'MODIFIED by the SWFii project (Mission 102). MPL-2.0: the complete modified source is in '
                      'symphonia-core-m102-source.zip in this LICENSES folder.',
    'gc-arena': 'Modified by the SWFii project (memory accounting and collection order).',
    'jpeg-decoder': 'Modified by the SWFii project (Mission 47: no worker threads; Missions 49, 122, 133, 138, 142: RGBX '
                    'output, coefficient release, decoding by rows, component planes, buffer reuse, streamed baseline decoding). '
                    'The modified source is in the SWFii source repository (third_party/jpeg-decoder).',
    'lyon_tessellation': 'MODIFIED by the SWFii project (Mission 142: a refused event-queue allocation ends the '
                         'tessellation with an error instead of stopping the program). The modified source with its '
                         'CHANGES.txt is in lyon_tessellation-m142-source.zip in this LICENSES folder.',
    'libc': 'Modified by the SWFii project (Wii/newlib platform definitions).',
    'regress': 'Modified by the SWFii project (Mission 118: big-endian fix in the character-class search).',
}
OWN = {'wiiflash-memory-player', 'wiiflash_gx'}   # SWFii itself, not third-party
PREF = ['MIT', 'Apache-2.0', 'BSD-3-Clause', 'BSD-2-Clause', 'Zlib', 'ISC', '0BSD', 'Unlicense', 'CC0-1.0',
        'Unicode-3.0', 'BSL-1.0', 'MPL-2.0']


def unit_graph(variant):
    env = os.environ.copy()
    dkp = buildenv.devkitpro().as_posix()
    env = buildenv.rust_env(env, TC)
    env.update(CARGO_TARGET_DIR=str(HERE / ('target-' + variant if variant else 'target')), DEVKITPRO=dkp,
               DEVKITPPC=dkp + '/devkitPPC',
               __CARGO_TESTS_ONLY_SRC_ROOT=str(STD_ROOT), RUSTFLAGS='--cfg getrandom_backend="unsupported" ' + buildenv.remap_flags(TC))
    if variant in ('tester', 'public'):
        env['WIIFLASH_TESTER'] = '1'
    cmd = [buildenv.cargo(TC), '-Zbuild-std=std,panic_abort', '-Zunstable-options', '-Zjson-target-spec',
           'build', '--release', '--target', str(HERE / 'wii.json'), *buildenv.cargo_config_args(),
           '--lib', '--features', FEATURES, '--unit-graph']
    p = subprocess.run(cmd, cwd=HERE, env=env, capture_output=True, text=True, timeout=600)
    if p.returncode != 0:
        sys.exit('cargo --unit-graph failed:\n' + p.stderr[-3000:])
    return json.loads(p.stdout)


def crate_dirs(g):
    out = {}
    for u in g['units']:
        if u['mode'] != 'build':
            continue
        wii = u['platform'] is not None
        pm = 'proc-macro' in u['target']['kind']
        if not (wii or pm):
            continue
        p = Path(u['target']['src_path']).parent
        while not (p / 'Cargo.toml').exists():
            p = p.parent
        rec = out.setdefault(u['pkg_id'], {'dir': p, 'wii': False, 'pm': False})
        rec['wii'] |= wii
        rec['pm'] |= pm
    return out


def read(p):
    return Path(p).read_text(encoding='utf-8', errors='replace')


def licence_files(d):
    return sorted(f for f in d.iterdir() if f.is_file()
                  and re.match(r'(?i)(licen[cs]e|copying|copyright|notice|unlicense|apache|mit)', f.name)
                  and f.suffix.lower() not in ('.rs', '.toml', '.json'))


def classify(text):
    t = text
    if 'Mozilla Public License' in t: return 'MPL-2.0'
    if 'Apache License' in t and 'Version 2.0' in t: return 'Apache-2.0'
    if 'Permission is hereby granted, free of charge' in t: return 'MIT'
    if 'This is free and unencumbered software' in t: return 'Unlicense'
    if 'Creative Commons' in t and 'CC0' in t: return 'CC0-1.0'
    if "provided 'as-is'" in t or 'provided "as-is"' in t: return 'Zlib'
    if 'Permission to use, copy, modify, and/or distribute' in t:
        return '0BSD' if 'provided that the above copyright notice' not in t else 'ISC'
    if 'Boost Software License' in t: return 'BSL-1.0'
    if 'UNICODE' in t.upper() and 'Unicode' in t and 'DATA FILES' in t.upper(): return 'Unicode-3.0'
    if 'Redistribution and use in source and binary forms' in t:
        return 'BSD-3-Clause' if re.search(r'(?i)neither the name|names? of (its|the) contributors|may not be used to endorse', t) else 'BSD-2-Clause'
    return None


TEMPLATE = re.compile(r'(?i)\[yyyy\]|<year>|\{yyyy\}|\byyyy\b|\[name of copyright owner\]|<copyright holders>|<owner>')
NOT_A_NOTICE = re.compile(r'(?i)^copyright (notice|owner|holders?\b(?! of)|license|and related|statement|law|,? patent)|'
                          r'^copyright (to|in|of) (the|this|such)')


def copyright_lines(text):
    """Copyright statements: lines starting with Copyright/(c)/(C)/©, plus indented continuation lines."""
    lines = text.splitlines()
    got, i = [], 0
    while i < len(lines):
        s = lines[i].strip().lstrip('/*#;!-').strip()
        if re.match(r'(?i)^(copyright\b|\(c\)\s*\d|©)', s) and not TEMPLATE.search(s) and not NOT_A_NOTICE.match(s):
            cur = [s]
            j = i + 1
            while j < len(lines) and re.match(r'^\s{8,}\S', lines[j]) and len(lines[j].strip()) < 90 \
                    and (cur[-1].endswith((',', ' and', '&')) or re.match(r'^\s{12,}', lines[j])):
                cur.append(lines[j].strip()); j += 1
            got.append(' '.join(cur)); i = j
        else:
            i += 1
    out = []
    for g in got:
        if g not in out:
            out.append(g)
    return out


def norm(t):
    t = t.replace('\u201c', '"').replace('\u201d', '"').replace('\u2019', "'")
    return re.sub(r'\s+', ' ', t).strip()


def body_without_notices(text):
    keep = []
    for ln in text.splitlines():
        s = ln.strip()
        if re.match(r'(?i)^(the )?mit licen[cs]e( \(mit\))?:?$', s) or re.match(r'(?i)^(copyright\b|\(c\)\s*\d|©)', s.lstrip('/*#;!-').strip()):
            continue
        keep.append(ln)
    return norm('\n'.join(keep))


MIT_STD = None
RUFFLE_TABLE = {m.group(1): m.group(2).strip() for m in re.finditer(
    r'^\| \[?([A-Za-z0-9_.-]+)\]?(?:\([^)]*\))? \|[^|]*\| ([^|]*)\|', RUFFLE_LICENSE.read_text(encoding='utf-8'), re.M)}


def parse_expr(e):
    """'A OR B', 'A/B', '(A OR B) AND C', 'A WITH X' -> list of AND-components, each a list of OR-alternatives."""
    e = e.replace('/', ' OR ')
    comps, depth, cur = [], 0, ''
    for tok in re.split(r'(\(|\)|\s+AND\s+)', e):
        if tok == '(':
            depth += 1; cur += tok
        elif tok == ')':
            depth -= 1; cur += tok
        elif re.fullmatch(r'\s+AND\s+', tok or '') and depth == 0:
            comps.append(cur); cur = ''
        else:
            cur += tok or ''
    comps.append(cur)
    return [[a.strip() for a in c.strip().strip('()').split(' OR ')] for c in comps if c.strip()]


def choose(expr):
    chosen = []
    for alts in parse_expr(expr):
        best = sorted(alts, key=lambda a: PREF.index(a) if a in PREF else 99)[0]
        if best not in PREF and len(alts) == 1:
            best = alts[0]
        chosen.append(best)
    return chosen


def ruffle_lines(root):
    t = read(root / 'LICENSE.md')
    return [l for l in copyright_lines(t.split('## Apache License')[0])]


def std_notices():
    s = html.unescape(re.sub(r'<[^>]+>', '', read(RUST_COPYRIGHT_LIB)))
    a = re.search(r'In-tree files\s+The following', s).start()
    b = s.index('Out-of-tree dependencies', a)
    lines = [l.rstrip() for l in s[a:b].splitlines() if l.strip()]
    return '\n'.join(l.strip() if not l.strip().startswith(('License:', 'Copyright:', 'Exceptions:')) else '  ' + l.strip()
                     for l in lines if l.strip() != 'Exceptions:')


def std_texts():
    def ruffle_section(name):
        r = read(RUFFLE_LICENSE).split('\n')
        i = r.index('## ' + name)
        a = r.index('```', i) + 1
        b = r.index('```', a)
        return '\n'.join(r[a:b]).rstrip() + '\n', f'RUFFLE-LICENSE.md, section "{name}"'
    def rust(name):
        return read(RUST_LIC / f'{name}.txt').rstrip() + '\n', f'Rust toolchain licences folder ({name}.txt)'
    return {
        'MIT': rust('MIT'), 'Apache-2.0': rust('Apache-2.0'), 'BSD-2-Clause': rust('BSD-2-Clause'),
        'ISC': rust('ISC'), 'Unicode-3.0': rust('Unicode-3.0'), 'LLVM-exception': rust('LLVM-exception'),
        'BSD-3-Clause': ruffle_section('BSD-3-Clause'), 'Zlib': ruffle_section('Zlib'), '0BSD': ruffle_section('0BSD'),
        'Unlicense': ruffle_section('Unlicense'), 'CC0-1.0': ruffle_section('CC0-1.0'), 'MPL-2.0': ruffle_section('MPL-2.0'),
    }


def lock_names():
    names = set()
    for lk in (HERE / 'Cargo.lock', STD_ROOT / 'Cargo.lock'):
        for p in tomllib.load(open(lk, 'rb'))['package']:
            names.add((p['name'], p['version']))
    return names


def build(g):
    global MIT_STD
    texts = std_texts()
    MIT_STD = body_without_notices(texts['MIT'][0])
    locks = lock_names()
    dirs = crate_dirs(g)
    entries, std_crates, problems, used, from_authors, embedded = [], [], [], set(), [], []
    for pid, rec in sorted(dirs.items(), key=lambda x: (x[1]['dir'].name.lower())):
        d = rec['dir']
        pk = tomllib.load(open(d / 'Cargo.toml', 'rb')).get('package', {})
        name, ver = pk.get('name'), str(pk.get('version'))
        if isinstance(pk.get('version'), dict):
            ver = '(workspace)'
        if name in OWN:
            continue
        if STD_ROOT in d.parents:
            std_crates.append(f'{name} {ver if not ver.startswith("(") else ""}'.strip())
            if (name, ver) not in locks and not ver.startswith('('):
                problems.append(f'{name} {ver}: not in Cargo.lock')
            continue
        lic = pk.get('license')
        url = pk.get('repository') or pk.get('homepage')
        ruffle_root = next((p for p in [d] + list(d.parents) if p.name == 'ruffle' and p.parent.name == 'third_party'), None)
        if isinstance(lic, dict) or isinstance(ver, dict) or ver == '(workspace)' or isinstance(url, dict):
            ws = tomllib.load(open(ruffle_root / 'Cargo.toml', 'rb'))['workspace']['package']
            lic = ws['license'] if isinstance(lic, dict) else lic
            url = ws.get('repository') if isinstance(url, dict) or url is None else url
            if ver == '(workspace)':
                ver = ws['version']
        if (name, ver) not in locks:
            problems.append(f'{name} {ver}: not in Cargo.lock')
        if not lic and pk.get('license-file'):
            lic = classify(read(d / pk['license-file'])) or ''
        if not lic:
            problems.append(f'{name} {ver}: NO LICENCE INFORMATION ({d})')
            continue
        chosen = choose(lic)
        files = licence_files(d)
        by_kind = {}
        for f in files:
            k = classify(read(f))
            by_kind.setdefault(k, []).append(f)
        lines = []
        for f in files:
            lines += [l for l in copyright_lines(read(f)) if l not in lines]
        src_note = ''
        if ruffle_root is not None:
            lines = ruffle_lines(ruffle_root)
            src_note = ' (Ruffle LICENSE.md)'
            url = url or 'https://github.com/ruffle-rs/ruffle'
        authors = pk.get('authors')
        if lines and all(re.match(r'(?i)^copyright\s*(\(c\)|©)?\s*[\d\s,-]*$', l) for l in lines)                 and isinstance(authors, list) and authors:
            lines.append('Copyright (c) ' + ', '.join(authors) + ' (from Cargo.toml authors; the file names no holder)')
        if not lines:
            if isinstance(authors, list) and authors:
                lines = ['Copyright (c) ' + ', '.join(authors)]
                src_note = ' (from Cargo.toml authors; the crate has no copyright line)'
                from_authors.append(name)
            elif RUFFLE_TABLE.get(name, '').lower().startswith('copyright'):
                lines = [RUFFLE_TABLE[name]]
                src_note = ' (from the library list in RUFFLE-LICENSE.md; the crate has no copyright line or authors)'
                from_authors.append(name + ' (Ruffle list)')
            else:
                lines = [f'(no copyright line or author list in the crate; see its upstream repository)']
                from_authors.append(name + ' (no authors)')
        e = [f'{name} {ver}', f'  Licence: {lic}' + (f'   -> used under: {" AND ".join(chosen)}' if ' ' in lic or '/' in lic else ''),
             f'  Upstream: {url or "https://crates.io/crates/" + name}']
        e += [f'  {l}' + (src_note if k == 0 else '') for k, l in enumerate(lines)]
        if name in MODIFIED:
            e.append('  Note: ' + MODIFIED[name])
        if rec['pm'] and not rec['wii']:
            e.append('  Note: compile-time procedural macro (runs during the build; listed to be cautious).')
        for f in files:
            if re.match(r'(?i)notice', f.name):
                e += [f'  ----- {f.name} (verbatim) -----', read(f).rstrip(), '  ----- end -----']
        for c in chosen:
            base = c.split(' WITH ')[0]
            used.add(base)
            if ' WITH ' in c:
                used.add(c.split(' WITH ')[1])
            cand = by_kind.get(base, [])
            if base == 'MIT':
                cand = [f for f in cand if body_without_notices(read(f)) != MIT_STD]
            for f in cand:
                e += [f'  ----- {f.name} (verbatim, {base}) -----', read(f).rstrip(), '  ----- end -----']
                embedded.append(f'{name}/{f.name}')
        entries.append('\n'.join(e))
    return entries, std_crates, problems, used, texts, from_authors, embedded


def main():
    a = sys.argv[1:]
    if not a:
        sys.exit(__doc__)
    out = Path(a[0])
    g = json.load(open(a[a.index('--unit-graph') + 1], encoding='utf-8')) if '--unit-graph' in a else \
        unit_graph(a[a.index('--variant') + 1] if '--variant' in a else 'tester')
    entries, std_crates, problems, used, texts, from_authors, embedded = build(g)
    if problems:
        sys.exit('LICENCE PROBLEMS:\n' + '\n'.join(problems))
    used |= {'MIT', 'Apache-2.0', 'Unicode-3.0', 'BSD-2-Clause', 'LLVM-exception'}   # standard library (below)
    missing = sorted(u for u in used if u not in texts)
    if missing:
        sys.exit('no standard text for: ' + ', '.join(missing))
    W = '=' * 100
    parts = [
        'SWFii - THIRD-PARTY NOTICES: Rust crates compiled into boot.dol',
        W,
        'boot.dol contains the Rust crates listed below, built for the Wii from Ruffle (https://ruffle.rs) and the Rust',
        'ecosystem. The list is cargo\'s own unit graph of the real Wii build (all crates compiled for the Wii target,',
        'including the Rust standard library, plus compile-time procedural macros). Build-only helper crates are not',
        'part of boot.dol and are not listed. Generated by tools/make_notices_m116.py.',
        '',
        'For each crate: its licence expression, the licence it is used under when there is a choice (MIT where',
        'offered), its copyright line(s) and where its source is. When a crate\'s own licence file is not the standard',
        'text, it is copied in full below the entry. The standard licence texts are at the end of this file, each',
        'once. Ruffle\'s own licence (with Ruffle\'s list of libraries) is in RUFFLE-LICENSE.md; the Wii C libraries are',
        'in WII-LIBRARIES-NOTICES.txt; the modified MPL-2.0 Symphonia source is in symphonia-core-m102-source.zip.',
        '',
        f'Crates: {len(entries) + len(std_crates)} ({len(entries)} listed one by one + {len(std_crates)} standard library crates).',
        '', W, 'THE RUST STANDARD LIBRARY', W,
        'Crates: ' + ', '.join(sorted(std_crates)),
        'Licence: MIT OR Apache-2.0 (used under MIT), with the exceptions listed below.',
        'Upstream: https://github.com/rust-lang/rust (toolchain nightly-2026-11-01)',
        'Copyright notices (from the toolchain\'s COPYRIGHT-library file, in-tree section):',
        std_notices(),
        '',
        'compiler_builtins LICENSE.txt (verbatim):',
        '----- begin -----', read(STD_ROOT / 'compiler-builtins/LICENSE.txt').rstrip(), '----- end -----',
        '', W, 'CRATES', W, '']
    parts.append(('\n' + '-' * 100 + '\n').join(entries))
    parts += ['', W, 'LICENCE TEXTS (verbatim; each once)', W]
    for k in sorted(used):
        t, src = texts[k]
        parts += ['', '#' * 100, f'{k}   (source: {src})', '#' * 100, t]
    out.write_text('\n'.join(parts) + '\n', encoding='utf-8', newline='\n')
    print(json.dumps({'crates_listed': len(entries), 'std_crates': len(std_crates), 'licences': sorted(used),
                      'copyright_from_authors': from_authors, 'licence_files_embedded': len(embedded),
                      'bytes': out.stat().st_size}, indent=1))


if __name__ == '__main__':
    main()
