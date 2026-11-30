"""Mission 23 display fixtures, extended from Mission 22. Original CC0 SWFs with various stage sizes.

The expected geometry is plain arithmetic in this file (show-all fit, centred), independent of Ruffle and the renderer.
Measured: stage rectangle, centring, clipping, thin lines, circle shape and pointer mapping, on the 16:9 and 4:3 paths.
Displayed shape is that measurement passed through a VI model, since a PC cannot run the real VI:
  640 of 704 active samples per scan line for the unmodified libogc modes (table read from the M21 ELF).

With "adaptive" as the last argument, the harness models the adaptive frame on 16:9. Its expected size is hand arithmetic in FRAMES below.

usage: display_fixtures_m23.py <tag> <exe> <vi width in 16:9> [adaptive]     Writes logs/display/<tag>.json. Exit 1 on any failure."""
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path
from PIL import Image

H = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(H / 'tools'))
src = (H / 'tools/build-avm1-workloads.py').read_text()
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
exec(src[:src.index('setup=SV(')], ns)
s, A, P, V, M, SV, SMEM, CALL, FN, TRACE = [ns[n] for n in ['s', 'A', 'P', 'V', 'M', 'SV', 'SMEM', 'CALL', 'FN', 'TRACE']]
POP, ADD = A(0x17), A(0x47)
FIX = H / 'logs/display/fixtures'
BG = (232, 232, 232)


def call(o, f, *a):
    return CALL(V(o), f, *[P(x) for x in a]) + POP


def poly(o, pts):
    return call(o, 'moveTo', *pts[0]) + b''.join(call(o, 'lineTo', *q) for q in pts[1:])


def circle(o, cx, cy, r):
    k, t = r * 0.70710678, r * 0.41421356
    c = call(o, 'moveTo', cx + r, cy)
    for a, b, x, y in [(r, t, k, k), (t, r, 0, r), (-t, r, -k, k), (-r, t, -r, 0), (-r, -t, -k, -k), (-t, -r, 0, -r), (t, -r, k, -k), (r, -t, r, 0)]:
        c += CALL(V(o), 'curveTo', P(str(round(cx + a, 2))), P(str(round(cy + b, 2))), P(str(round(cx + x, 2))), P(str(round(cy + y, 2)))) + POP
    return c


def build_mode(name, w, h, member, value):
    """A stage that changes alignment or scale mode from frame 8 on: the frame must go back to normal."""
    c = SV('a', CALL(V('_root'), 'createEmptyMovieClip', P('a'), P(10)))
    c += call('a', 'beginFill', 0xDD0000) + circle('a', w // 2, h // 2, h // 4) + call('a', 'endFill')
    tags = s.tag(9, bytes(BG)) + s.tag(12, c + b'\0') + s.tag(1, b'') * 7 + s.tag(12, SMEM(V('Stage'), member, P(value)) + b'\0') + s.tag(1, b'')
    f = FIX / f'{name}.swf'
    FIX.mkdir(parents=True, exist_ok=True)
    f.write_bytes(s.swf(8, w, h, 30, 9, tags))
    return f


def build_bars():
    """1-unit black bars, 3 units apart, on 800x600. Counts how many survive sampling: single-sample rendering drops the rest."""
    w, h, n = 800, 600, 0
    c = SV('a', CALL(V('_root'), 'createEmptyMovieClip', P('a'), P(10))) + call('a', 'beginFill', 0)
    for x in range(100, 700, 3):
        c += poly('a', [(x, 200), (x + 1, 200), (x + 1, 400), (x, 400), (x, 200)])
        n += 1
    c += call('a', 'endFill')
    f = FIX / 'd_bars.swf'
    f.write_bytes(s.swf(8, w, h, 30, 1, s.tag(9, bytes(BG)) + s.tag(12, c + b'\0') + s.tag(1, b'')))
    return f, n


def build(name, w, h, noscale=False):
    c = b''
    if noscale:
        c += SMEM(V('Stage'), 'scaleMode', P('noScale'))
    c += SV('a', CALL(V('_root'), 'createEmptyMovieClip', P('a'), P(10)))
    # Green bar reaching well past the stage on both sides: the letterbox must clip it.
    c += call('a', 'beginFill', 0x00AA00) + poly('a', [(-200, 2), (w + 200, 2), (w + 200, 6), (-200, 6), (-200, 2)]) + call('a', 'endFill')
    d = min(w, h) * 3 // 5
    c += call('a', 'beginFill', 0xDD0000) + circle('a', w // 2, h // 2, d // 2) + call('a', 'endFill')
    # Thin lines: horizontal, vertical and diagonal, at whole and fractional positions, in the lower right quarter.
    c += call('a', 'lineStyle', 1, 0)
    c += poly('a', [(w * 3 // 4, h * 3 // 4), (w - 8, h * 3 // 4)])
    c += poly('a', [(w * 3 // 4, h * 3 // 4), (w * 3 // 4, h - 8)])
    c += poly('a', [(w * 3 // 4, h * 3 // 4), (w - 8, h - 8)])
    # Pointer target in the upper right.
    tx, ty, ts = w * 3 // 4, h // 8, max(8, min(w, h) // 10)
    c += SV('t', CALL(V('_root'), 'createEmptyMovieClip', P('t'), P(20)))
    c += call('t', 'lineStyle') + call('t', 'beginFill', 0x0000CC) + poly('t', [(tx, ty), (tx + ts, ty), (tx + ts, ty + ts), (tx, ty + ts), (tx, ty)]) + call('t', 'endFill')
    body = P('P,') + M(V('_root'), '_xmouse') + ADD + P(',') + ADD + M(V('_root'), '_ymouse') + ADD + P(',') + ADD
    body += CALL(V('t'), 'hitTest', M(V('_root'), '_xmouse'), M(V('_root'), '_ymouse'), P(True)) + ADD + TRACE
    c += SMEM(V('_root'), 'onEnterFrame', FN(body + b'\0'))
    tags = s.tag(9, bytes(BG)) + s.tag(12, c + b'\0') + s.tag(1, b'')
    FIX.mkdir(parents=True, exist_ok=True)
    f = FIX / f'{name}.swf'
    f.write_bytes(s.swf(8, w, h, 30, 1, tags))
    return f, (tx, ty, ts, d)


def expected(w, h, vw, vh=480):
    """Show-all fit, centred, by arithmetic. Returns logical rectangle and scale."""
    k = min(vw / w, vh / h)
    return (vw - w * k) / 2, (vh - h * k) / 2, w * k, h * k, k


# Hand arithmetic, 16:9: stage logical width L = 480 * w / h, capped at 854. VI samples = L * 704 / 854.
# Frame = that rounded up to 16, at least 320. Over 640 samples, or a size-aware stage: the normal frame (None).
FRAMES = {'800x600': 528, '640x480': 528, '320x240': 528, '550x400': 560, '800x500': 640, '500x480': 416, '300x600': 320, '333x777': 320,
          '800x450': None, '640x360': None, '1000x200': None, '780x480': None, '920x320-noscale': None, '800x600-TL': None, '800x600-exact': None}


def run(exe, swf, out, script, wide):
    shutil.rmtree(out, ignore_errors=True)
    (out / 'saves').mkdir(parents=True)
    e = {k: v for k, v in os.environ.items() if not k.startswith('WIIFLASH_')}
    e.update(WIIFLASH_NO_AUDIO='1', WIIFLASH_BENCH_CLOCK='1', WIIFLASH_FIXED_UTC_MICROS='1700000000000001')
    if wide:
        e['WIIFLASH_WIDESCREEN'] = '1'
        if ADAPTIVE:
            e['WIIFLASH_ADAPTIVE'] = '1'
    r = subprocess.run([str(exe), str(swf), '40', str(out), str(out / 'saves'), script], env=e, stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding='utf8', errors='replace', timeout=60)
    return r.returncode, r.stdout + r.stderr


def bbox(img, test):
    px = img.load()
    xs, ys = [], []
    for y in range(img.height):
        for x in range(img.width):
            if test(px[x, y]):
                xs.append(x)
                ys.append(y)
    return (min(xs), min(ys), max(xs) + 1, max(ys) + 1) if xs else None


CASES = [('800x600', 800, 600, False), ('550x400', 550, 400, False), ('640x480', 640, 480, False), ('320x240', 320, 240, False),
         ('800x450', 800, 450, False), ('640x360', 640, 360, False), ('300x600', 300, 600, False), ('1000x200', 1000, 200, False),
         ('333x777', 333, 777, False), ('920x320-noscale', 920, 320, True), ('800x500', 800, 500, False), ('500x480', 500, 480, False), ('780x480', 780, 480, False)]


ADAPTIVE = False


def build_check():
    """A circle and a square for measuring the real display with a ruler, plus stage corners and a centre mark."""
    w, h = 800, 600
    c = SV('a', CALL(V('_root'), 'createEmptyMovieClip', P('a'), P(10)))
    c += call('a', 'beginFill', 0xDD0000) + circle('a', 230, 300, 170) + call('a', 'endFill')
    c += call('a', 'beginFill', 0x0044CC) + poly('a', [(430, 130), (770, 130), (770, 470), (430, 470), (430, 130)]) + call('a', 'endFill')
    c += call('a', 'lineStyle', 2, 0)
    for x, y, dx, dy in [(1, 1, 40, 40), (w - 1, 1, -40, 40), (1, h - 1, 40, -40), (w - 1, h - 1, -40, -40)]:
        c += poly('a', [(x + dx, y), (x, y), (x, y + dy)])
    c += poly('a', [(w // 2 - 20, h // 2), (w // 2 + 20, h // 2)]) + poly('a', [(w // 2, h // 2 - 20), (w // 2, h // 2 + 20)])
    out = H / 'games/display_check_m22.swf'
    out.write_bytes(s.swf(8, w, h, 30, 1, s.tag(9, bytes(BG)) + s.tag(12, c + b'\0') + s.tag(1, b'')))


def main():
    global ADAPTIVE
    tag, exe, vi = sys.argv[1], Path(sys.argv[2]).resolve(), int(sys.argv[3])
    ADAPTIVE = len(sys.argv) > 4 and sys.argv[4] == 'adaptive'
    rows, fails = [], 0
    for name, w, h, noscale in CASES:
        swf, (tx, ty, ts, d) = build('d_' + name.replace('-', '_'), w, h, noscale)
        for wide in (True, False):
            vw = 854 if wide else 640
            x0, y0, sw, sh, k = expected(w, h, vw)
            # Pointer: centre of the target, then a point clearly outside it.
            inx, iny = x0 + (tx + ts / 2) * k, y0 + (ty + ts / 2) * k
            outx, outy = x0 + (w * 0.25) * k, y0 + (h * 0.9) * k
            script = f'5:snap;10:move:{inx:.0f},{iny:.0f};20:move:{outx:.0f},{outy:.0f}'
            out = H / 'logs/display' / tag / f'{name}-{"wide" if wide else "4x3"}'
            code, log = run(exe, swf, out, script, wide)
            problems = []
            if code:
                problems.append(f'exit {code}')
            png = next(iter(sorted(out.glob('*.png'))), None)
            r = {'case': name, 'output': '16:9' if wide else '4:3'}
            if png is None:
                problems.append('no image')
            else:
                img = Image.open(png).convert('RGB')
                fb = FRAMES[name] if wide and ADAPTIVE else None
                if fb:
                    # 704/854 EFB samples per logical pixel, frame centred on the viewport.
                    sx = 704 / 854
                    frame_left = (704 - fb) / 2 / sx
                    if img.width != fb:
                        problems.append(f'frame width {img.width}, expected {fb}')
                    # Independent check: the same logical point lands on the same VI sample as the normal 704 frame.
                    a = (720 - fb) / 2 + (x0 - frame_left) * sx
                    b = 8 + x0 * 704 / 854
                    if abs(a - b) > 0.01:
                        problems.append(f'stage moved on screen: {a} vs {b}')
                else:
                    sx = img.width / vw
                    frame_left = 0
                    if wide and ADAPTIVE and img.width != 640:
                        problems.append(f'frame width {img.width}, expected the normal 640')
                got = bbox(img, lambda c: c != (0, 0, 0))
                # NO_SCALE is not letterboxed: the stage is the whole viewport. Content keeps the fit scale.
                want = (0, 0, img.width, img.height) if noscale else ((x0 - frame_left) * sx, y0, (x0 + sw - frame_left) * sx, y0 + sh)
                err = max(abs(a - b) for a, b in zip(got, want)) if got else 999
                if err > 1.5:
                    problems.append(f'stage rectangle {got} expected {[round(v, 1) for v in want]}')
                if got and abs((got[0] - 0) - (img.width - got[2])) > 2:
                    problems.append(f'not centred horizontally {got}')
                if got and abs(got[1] - (img.height - got[3])) > 2:
                    problems.append(f'not centred vertically {got}')
                c = bbox(img, lambda p: p[0] > 150 and p[1] < 80 and p[2] < 80)
                vi_w = (fb if fb else vi) if wide else 640
                efb_w = fb if fb else 640
                shown = None
                if c:
                    ew, eh = c[2] - c[0], c[3] - c[1]
                    # Screen width units: 16 or 4 across 704 samples; height: 9 or 3 across 480 lines.
                    shown = ((ew * vi_w / efb_w) / 704 * (16 if wide else 4)) / (eh / 480 * (9 if wide else 3))
                    want_w, want_h = d * k * sx, d * k
                    if abs(ew - want_w) > 2 or abs(eh - want_h) > 2:
                        problems.append(f'circle {ew}x{eh} expected {want_w:.1f}x{want_h:.1f}')
                else:
                    problems.append('circle missing')
                # The bar reaches past the stage; if it escapes, green shows in the black area.
                green = bbox(img, lambda p: p[1] > 120 and p[0] < 80 and p[2] < 80)
                if green and got and (green[0] < got[0] or green[2] > got[2]):
                    problems.append('content escapes the stage')
                dark = bbox(img, lambda p: sum(p) < 200 and p != (0, 0, 0))
                r.update(frame=img.width, stage=got, sample_width=round(sw * sx, 1), shape=round(shown, 4) if shown else None, thin_lines_seen=bool(dark))
            tr = re.findall(r'P,(-?[\d.]+),(-?[\d.]+),(true|false)', log)
            if len(tr) >= 30:
                a, b = tr[15], tr[25]
                wantin = ((inx - x0) / k, (iny - y0) / k)
                # The pointer position is rounded to a whole logical pixel, so allow that in stage units.
                tol = 1.5 + 1 / k
                if abs(float(a[0]) - wantin[0]) > tol or abs(float(a[1]) - wantin[1]) > tol:
                    problems.append(f'pointer {a[:2]} expected {wantin}')
                if a[2] != 'true':
                    problems.append(f'target not hit: {a}')
                if b[2] != 'false':
                    problems.append(f'hit outside the target: {b}')
                r['pointer'] = [float(a[0]), float(a[1]), a[2], b[2]]
            else:
                problems.append(f'only {len(tr)} pointer traces')
            r['problems'] = problems
            fails += bool(problems)
            rows.append(r)
            print(f'{"PASS" if not problems else "FAIL"} {name:17s} {r["output"]:4s} frame {r.get("frame")} stage {r.get("stage")} samples {r.get("sample_width")} shape {r.get("shape")} pointer {r.get("pointer")}' + (' | ' + '; '.join(problems) if problems else ''), flush=True)
    # Size-aware stages that change at run time: the normal frame must return while the game runs.
    for name, member, value in [('800x600-TL', 'align', 'TL'), ('800x600-exact', 'scaleMode', 'exactFit')]:
        swf = build_mode('d_' + name.replace('-', '_'), 800, 600, member, value)
        out = H / 'logs/display' / tag / f'{name}-wide'
        code, log = run(exe, swf, out, '4:snap;30:snap', True)
        pngs = sorted(out.glob('*.png'), key=lambda p: p.stat().st_mtime)
        widths = [Image.open(p).width for p in pngs]
        want = [528, 640] if ADAPTIVE else [640, 640]
        ok = code == 0 and widths == want
        fails += not ok
        rows.append({'case': name, 'output': '16:9', 'frame_widths': widths, 'problems': [] if ok else [f'widths {widths}, expected {want}']})
        print(f'{"PASS" if ok else "FAIL"} {name:17s} 16:9 changes at run time, frame widths {widths} expected {want}', flush=True)
    # How many thin bars survive. The count is of dark runs across one line of the EFB.
    swf, n = build_bars()
    out = H / 'logs/display' / tag / 'bars-wide'
    code, log = run(exe, swf, out, '4:snap', True)
    png = next(iter(sorted(out.glob('*.png'))))
    img = Image.open(png).convert('L')
    runs, dark = 0, False
    for x in range(img.width):
        d = img.getpixel((x, 240)) < 128
        runs += d and not dark
        dark = d
    print(f'INFO bars: {runs} of {n} thin bars visible in {img.width} EFB samples', flush=True)
    rows.append({'case': 'bars', 'visible': runs, 'total': n, 'frame': img.width})
    (H / 'logs/display' / f'{tag}.json').write_text(json.dumps(rows, indent=1))
    print(f'{tag}: {len(rows) - fails}/{len(rows)} passed')
    sys.exit(1 if fails else 0)


main()
