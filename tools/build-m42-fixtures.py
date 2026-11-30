"""Mission 42: original CC0 AVM1 probe for the M42 change (children's bounds computed once per clip shape hit test,
first 32 children stored). Built from tools/build-m37-fixtures.py (read, not modified) with one addition: frame 1
duplicates the platform sprite `s1` 40 times (depths 100-139, offsets on a 1-twip-odd grid), so the level platform
has more than 32 children and hits occur on children after index 32 in render order. Frame 2 removes s1 itself, as
in M37 (its duplicates stay). Writes games/hittest_m42_many.swf (SWF 6)."""
from pathlib import Path

H = Path(__file__).resolve().parents[1]
src = (H / 'tools/build-m37-fixtures.py').read_text(encoding='utf8')
old_loop = """for v in (6, 8):
    tags = s.tag(9, b'\\x30\\x40\\x50') + chars + roots"""
assert src.count(old_loop) == 1
src = src.replace(old_loop, """for v in (6,):
    tags = s.tag(9, b'\\x30\\x40\\x50') + chars + roots""")
old_f1 = """    f1 += scan('f1', v)"""
assert src.count(old_f1) == 1
dups = []
for k in range(40):
    dups.append(f"""    f1 += CALL(M(pl, 's1'), 'duplicateMovieClip', P('d{k}'), P({100 + k})) + POP
    f1 += SMEM(M(pl, 'd{k}'), '_x', tw({801 + (k % 8) * 1403})) + SMEM(M(pl, 'd{k}'), '_y', tw({203 + (k // 8) * 1201}))""")
src = src.replace(old_f1, '\n'.join(dups) + '\n' + old_f1)
old_out = """    out = H / 'games' / f'hittest_m37_v{v}.swf'"""
assert src.count(old_out) == 1
src = src.replace(old_out, """    out = H / 'games' / 'hittest_m42_many.swf'""")
src = src.replace("TR(f'--- m37 hittest v{v}')", "TR(f'--- m42 hittest many children v{v}')")
exec(compile(src, str(H / 'tools/build-m37-fixtures.py'), 'exec'), {'__file__': str(H / 'tools/build-m37-fixtures.py'), '__name__': '__main__'})
