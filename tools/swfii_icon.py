"""SWFii Homebrew Channel icon: shared by every mission's package.py (since Mission 66).

Master artwork (authoritative, user-approved, never modified here):
    assets/branding/SWFii icon.png
Derived HBC icon (what packaging copies):
    assets/branding/icon.png
Manifest tying the two together:
    assets/branding/icon_manifest.json  {source_sha256, derived_sha256, method, size}

Commands:
    python -I swfii_icon.py derive   create icon.png from the master (once, or after the master changes). If the master is
                                     already 128x48, icon.png is a byte-identical copy (no resampling). Otherwise the
                                     master is scaled with Lanczos, aspect ratio preserved, centred on a transparent
                                     128x48 RGBA canvas (needs Pillow; only this command needs it).
    python -I swfii_icon.py check    validate without writing anything.

Library use (package.py):
    sys.path.insert(0, 'tools'); import swfii_icon; swfii_icon.install(app_dir)
install() validates (valid PNG, IHDR 128x48, colour type RGB/RGBA, 8-bit; derived file hash = manifest; master hash =
manifest, so an edited master with a stale icon.png is refused) and then copies icon.png into app_dir and checks the
copy byte for byte. Any problem raises SystemExit with a clear message: a build never silently ships a missing,
wrong-size or outdated logo. No image processing happens during packaging.
"""
import hashlib, json, os, shutil, struct, sys, zlib
from pathlib import Path

# SWFII_BRAND_DIR is for tests only (tools\test_icon_packaging_m66.py runs failure cases against a scratch copy).
BRAND = Path(os.environ.get('SWFII_BRAND_DIR', Path(__file__).resolve().parents[1] / 'assets' / 'branding'))
MASTER = BRAND / 'SWFii icon.png'
DERIVED = BRAND / 'icon.png'
MANIFEST = BRAND / 'icon_manifest.json'
W, H = 128, 48


def sha(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def png_info(p):
    """Pure-Python PNG check: signature, IHDR, chunk CRCs, IEND. Returns (w, h, bit_depth, colour_type)."""
    b = Path(p).read_bytes()
    if b[:8] != b'\x89PNG\r\n\x1a\n':
        raise SystemExit(f'SWFii icon: {p} is not a PNG file')
    i, info, seen_iend = 8, None, False
    while i < len(b):
        n, = struct.unpack('>I', b[i:i + 4]); t = b[i + 4:i + 8]; data = b[i + 8:i + 8 + n]
        crc, = struct.unpack('>I', b[i + 8 + n:i + 12 + n])
        if zlib.crc32(t + data) & 0xffffffff != crc:
            raise SystemExit(f'SWFii icon: {p} has a corrupt {t!r} chunk (CRC mismatch)')
        if t == b'IHDR':
            w, h, bd, ct = struct.unpack('>IIBB', data[:10]); info = (w, h, bd, ct)
        if t == b'IEND':
            seen_iend = True; break
        i += 12 + n
    if info is None or not seen_iend:
        raise SystemExit(f'SWFii icon: {p} is truncated (no IHDR or IEND)')
    return info


def validate():
    for p in (MASTER, DERIVED, MANIFEST):
        if not p.is_file():
            raise SystemExit(f'SWFii icon: missing {p}. Run: python -I tools/swfii_icon.py derive')
    m = json.loads(MANIFEST.read_text(encoding='utf-8'))
    if sha(MASTER) != m['source_sha256']:
        raise SystemExit('SWFii icon: the master "SWFii icon.png" changed since icon.png was derived; refusing to package '
                         'an outdated logo. Run: python -I tools/swfii_icon.py derive')
    if sha(DERIVED) != m['derived_sha256']:
        raise SystemExit('SWFii icon: icon.png does not match icon_manifest.json (edited or replaced?). Re-run derive.')
    w, h, bd, ct = png_info(DERIVED)
    if (w, h) != (W, H) or bd != 8 or ct not in (2, 6):
        raise SystemExit(f'SWFii icon: icon.png is {w}x{h}, depth {bd}, colour type {ct}; need 128x48 8-bit RGB/RGBA')
    return m


def install(app_dir):
    m = validate()
    dst = Path(app_dir) / 'icon.png'
    shutil.copyfile(DERIVED, dst)
    if dst.read_bytes() != DERIVED.read_bytes():
        raise SystemExit(f'SWFii icon: copy to {dst} is not byte-identical')
    print(f'SWFii icon: installed {dst} ({W}x{H}, sha256 {m["derived_sha256"][:16]})')
    return dst


def derive():
    src = MASTER.read_bytes()
    w, h, bd, ct = png_info(MASTER)
    if (w, h) == (W, H) and bd == 8 and ct in (2, 6):
        out, method = src, 'byte-identical copy (master is already 128x48 8-bit RGB/RGBA; no resampling)'
    else:
        from PIL import Image  # only needed when the master is not already HBC-sized
        import io
        im = Image.open(MASTER).convert('RGBA')
        s = min(W / im.width, H / im.height)
        nw, nh = max(1, round(im.width * s)), max(1, round(im.height * s))
        canvas = Image.new('RGBA', (W, H), (0, 0, 0, 0))
        canvas.paste(im.resize((nw, nh), Image.LANCZOS), ((W - nw) // 2, (H - nh) // 2))
        buf = io.BytesIO(); canvas.save(buf, 'PNG', optimize=True); out = buf.getvalue()
        method = f'Lanczos {im.width}x{im.height} -> {nw}x{nh}, centred on transparent 128x48 RGBA'
    tmp = DERIVED.with_suffix('.png.tmp'); tmp.write_bytes(out); tmp.replace(DERIVED)
    m = {'source': MASTER.name, 'source_sha256': sha(MASTER), 'source_size': [w, h], 'derived': DERIVED.name,
         'derived_sha256': sha(DERIVED), 'derived_size': [W, H], 'method': method}
    tmp = MANIFEST.with_suffix('.json.tmp'); tmp.write_text(json.dumps(m, indent=1), encoding='utf-8'); tmp.replace(MANIFEST)
    if MASTER.read_bytes() != src:
        raise SystemExit('SWFii icon: master changed during derive (should never happen)')
    print(json.dumps(m, indent=1))


if __name__ == '__main__':
    cmd = sys.argv[1] if len(sys.argv) > 1 else 'check'
    if cmd == 'derive':
        derive()
    validate(); print('SWFii icon: OK', json.loads(MANIFEST.read_text(encoding='utf-8'))['derived_sha256'])
