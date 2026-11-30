"""Original CC0 AVM1 benchmarks for Mission 20: best and worst cases of the child-name filter."""
from pathlib import Path
H = Path(__file__).resolve().parents[1]
ns = {'__file__': str(H / 'tools/build-avm1-workloads.py')}
source = (H / 'tools/build-avm1-workloads.py').read_text()
exec(source[:source.index('setup=SV(')], ns)
A, P, V, M, SV, SMEM, CALL, EMIT = [ns[n] for n in ['A', 'P', 'V', 'M', 'SV', 'SMEM', 'CALL', 'EMIT']]
POP = A(0x17)
parent = SV('p', CALL(V('_root'), 'createEmptyMovieClip', P('list'), P(5000)))
setup = parent + b''.join(CALL(V('p'), 'createEmptyMovieClip', P(f'c{i}'), P(i + 1)) + POP for i in range(120))
EMIT('bench_child_miss_m20', setup, (M(V('p'), 'absentName') + POP) * 200)
EMIT('bench_child_hit_early_m20', setup, (M(V('p'), 'c0') + POP) * 200)
EMIT('bench_child_hit_late_m20', setup, (M(V('p'), 'c110') + POP) * 200)
# Worst case for the filter: a rename before every lookup forces a rebuild every time.
EMIT('bench_child_rename_m20', setup, b''.join(SMEM(M(V('p'), 'c5' if i % 2 == 0 else 'renamedChild'), '_name', P('renamedChild' if i % 2 == 0 else 'c5')) + M(V('p'), 'absentName') + POP for i in range(100)))
# A list that changes before every lookup.
EMIT('bench_child_churn_m20', setup, (CALL(V('p'), 'createEmptyMovieClip', P('temp'), P(4000)) + POP + M(V('p'), 'absentName') + POP + CALL(M(V('p'), 'temp'), 'removeMovieClip') + POP + M(V('p'), 'absentName') + POP) * 30)
# Short list, below the threshold: pays nothing but the size check.
small = parent + b''.join(CALL(V('p'), 'createEmptyMovieClip', P(f'c{i}'), P(i + 1)) + POP for i in range(6))
EMIT('bench_child_small_m20', small, (M(V('p'), 'absentName') + POP) * 200)
