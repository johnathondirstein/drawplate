# SPDX-License-Identifier: MIT OR Apache-2.0
"""Draw and slice the four sliced groups. Deterministic: candidate i of a group
depends only on SEED, the group and i. Candidates are accepted in list order; one
that Orca refuses (or whose feature did not come out) is logged and replaced by
the next. Resumable: a candidate with job.json is not sliced again.

E_mixed puts two materials on one plate, one part per head, 2 to 4 heads, in the two
ways that work on a U1:
  side by side  both materials touch the bed and share a bed temperature
  stacked       head 1 prints a 2 mm slab, the other heads print blocks on top of it.
                Only the slab's material touches the bed, the prime tower's layer 1 included
"Guided" plates give every head the same bed temperature; None leaves the stock one.
audit.py decides from the G-code whether each one is healthy.

cand_clash draws the plates for the defect "impossible_bed_mix". bad.py slices them.

ACCURACY_SMOKE=1 draws a small rehearsal set: every recipe and feature once.

    python draw.py            # writes files/, jobs.json, dropped.json
"""
import collections, json, os, queue, random, re, shutil, sys
from concurrent.futures import ThreadPoolExecutor
sys.dont_write_bytecode = True
from lib import *

QUOTA = {'E_stock': 2, 'E_multi': 1} if SMOKE else {'E_stock': 200, 'E_multi': 60}
FEATURES = ['supports', 'brim', 'skirt', 'raft', 'ironing', 'vase', 'fuzzy', 'wallgen', 'infill', 'walls']
PER_FEATURE = 1 if SMOKE else 6
SIDE = {  # recipe: (filament types, taken in turn head by head; bed temperatures to draw from, None = stock)
    'pla-tpu': (['PLA', 'TPU'], [55, 60]), 'pla-pva-stock': (['PLA', 'PVA'], [None, 60]),
    'petg-petgcf': (['PETG', 'PETG-CF'], [75, 80]), 'abs-asa-stock': (['ABS', 'ASA'], [None]),
}
STACKED = {  # recipe: (type of the slab, type of every block on it; bed temperatures for the slab)
    'pla-base-petg-top': (['PLA', 'PETG'], [60, 65]), 'pla-base-petgcf-top': (['PLA', 'PETG-CF'], [60, 65]),
    'petg-base-tpu-top': (['PETG', 'TPU'], [70, 75]),
}
MIXES = {**SIDE, **STACKED}
SLAB = 2.0                                     # mm
CLASHES = [['PETG-CF', 'PLA'], ['PETG-CF', 'TPU']]      # side by side: no bed temperature suits both
PER_MIX = 1 if SMOKE else 12
PATTERNS = ['zig-zag', 'grid', 'line', 'cubic', 'triangles', 'tri-hexagon', 'gyroid', 'honeycomb',
            'adaptivecubic', 'alignedrectilinear', 'concentric', 'hilbertcurve', 'archimedeanchords',
            'octagramspiral', 'supportcubic', 'lightning', 'crosshatch', '3dhoneycomb']

NOZ = {n: (filaments(n), processes(n)) for n in NOZZLES}
TYPE = {f: one(u1kit.flat('filament', f)['filament_type']) for n in NOZZLES for f in NOZ[n][0]}


def base_draw(group, i, r):
    noz = r.choice(NOZZLES)
    fils, procs = NOZ[noz]
    return dict(id=f'{group}_{i:03d}', group=group, noz=noz, seed_key=f'{SEED}:{group}:{i}',
                filaments=[r.choice(fils)], process=r.choice(procs))


def cand_stock(i):
    r = random.Random(f'{SEED}:E_stock:{i}')
    j = base_draw('E_stock', i, r)
    j['shape'] = r.choice(SHAPES)
    j['params'] = draw_shape(j['shape'], r)
    return j


def cand_multi(i):
    r = random.Random(f'{SEED}:E_multi:{i}')
    j = base_draw('E_multi', i, r)
    first = j['filaments'][0]
    family = [f for f in NOZ[j['noz']][0] if TYPE[f] == TYPE[first]]
    n = r.randint(2, 4)
    j['filaments'] = [first] + [r.choice(family) for _ in range(n - 1)]
    j['family'] = TYPE[first]
    j['blocks'] = [[round(r.uniform(8, 30), 1), round(r.uniform(10, 60), 1), round(r.uniform(4, 30), 1)]
                   for _ in range(n)]
    return j


def two_materials(group, key, types, beds, r, stacked=False):
    """A plate with 2 to 4 heads and one part per head."""
    j = base_draw(group, 0, r)
    n = r.randint(2, 4)
    j['seed_key'] = key
    order = [types[0]] + [types[1]] * (n - 1) if stacked else [types[k % 2] for k in range(n)]
    # "Support For PLA" presets have the type PLA, but nobody prints a part or a slab from them
    j['filaments'] = [r.choice([f for f in NOZ[j['noz']][0] if TYPE[f] == t and 'Support' not in f]) for t in order]
    bed = r.choice(beds)
    if bed:
        j['shared_bed'] = bed
    j['blocks'] = [[round(r.uniform(8, 30), 1), round(r.uniform(10, 60), 1), round(r.uniform(4, 30), 1)]
                   for _ in range(n - 1 if stacked else n)]
    if stacked:
        # two unlike materials bond weakly, so no block is taller than its footprint is wide
        j['blocks'] = [[w, d, min(w, d, h)] for w, d, h in j['blocks']]
        j['slab'] = SLAB
        j['overrides'] = dict(wipe_tower_filament='1', prime_tower_wall_extruder='1')
    return j


def cand_mixed(mix, i):
    key = f'{SEED}:E_mixed:{mix}:{i}'
    j = two_materials('E_mixed', key, *MIXES[mix], random.Random(key), mix in STACKED)
    return dict(j, id=f'E_mixed_{mix}_{i:02d}', mix=mix)


def cand_clash(i):
    """Two materials side by side on layer 1 that share no bed temperature, at a bed that suits one of them."""
    key = f'{SEED}:E_bad:{i}'
    types = CLASHES[i % 2]
    j = two_materials('E_bad', key, types, [60, 65, 75, 80], random.Random(key))
    return dict(j, id=f'bedmix_{i:02d}', mix='-'.join(types).lower())


def cand_feature(feat, i):
    r = random.Random(f'{SEED}:E_feature:{feat}:{i}')
    j = base_draw('E_feature', i, r)
    j['id'] = f'E_feature_{feat}_{i:02d}'
    j['seed_key'] = f'{SEED}:E_feature:{feat}:{i}'
    j['feature'] = feat
    if feat == 'supports':
        j['shape'] = r.choice(['cantilever', 'mushroom'])
        o = dict(enable_support='1')
    elif feat == 'vase':
        j['shape'] = r.choice(['cylinder', 'box', 'frustum'])
        o = dict(spiral_mode='1', wall_loops='1', top_shell_layers='0', sparse_infill_density='0%',
                 enable_support='0')
    else:
        j['shape'] = r.choice(SHAPES)
        if feat == 'brim':
            o = dict(brim_type='outer_only', brim_width=str(r.randint(3, 10)))
        elif feat == 'skirt':
            o = dict(skirt_loops=str(r.randint(1, 3)), skirt_height='1')
        elif feat == 'raft':
            o = dict(raft_layers=str(r.randint(1, 3)))
        elif feat == 'ironing':
            o = dict(ironing_type='top')
        elif feat == 'fuzzy':
            o = dict(fuzzy_skin='external')
        elif feat == 'wallgen':
            o = dict(wall_generator=r.choice(['arachne', 'classic']))
        elif feat == 'infill':
            o = dict(sparse_infill_pattern=r.choice(PATTERNS), sparse_infill_density=f'{r.randint(5, 60)}%')
        elif feat == 'walls':
            o = dict(wall_loops=str(r.randint(1, 5)))
    j['params'] = draw_shape(j['shape'], r)
    j['overrides'] = o
    return j


def again(j):
    """The same candidate, drawn again from the seed alone."""
    i = int(j['seed_key'].rsplit(':', 1)[1])
    if j['group'] == 'E_feature':
        return cand_feature(j['feature'], i)
    if j['group'] == 'E_mixed':
        return cand_mixed(j['mix'], i)
    return {'E_stock': cand_stock, 'E_multi': cand_multi, 'E_bad': cand_clash}[j['group']](i)


def feature_missing(job, g):
    """Why the asked-for feature is not really in the output, or ''."""
    cfg = config_of(g)
    for k, v in job['overrides'].items():
        if cfg.get(k) != v:
            return f'config block has {k}={cfg.get(k)!r}, asked {v!r}'
    types = set(re.findall(r'^;TYPE:(.*)$', g, re.M))
    feat = job['feature']
    need = {'supports': 'Support', 'brim': 'Brim', 'skirt': 'Skirt', 'raft': 'Support', 'ironing': 'Ironing',
            'infill': 'Sparse infill'}.get(feat)
    if need and need not in types:
        return f'no ";TYPE:{need}" in the output'
    if feat == 'vase':
        spiral = len(re.findall(r'^G1 (?=[^;\n]*X)(?=[^;\n]*Z)(?=[^;\n]*E)', g, re.M))
        if spiral < 50:
            return f'only {spiral} spiral (XY+Z+E) moves'
    return ''


def config_of(g):
    out = {}
    for l in g.split('\n'):
        if l.startswith('; ') and ' = ' in l:
            k, v = l[2:].split(' = ', 1)
            out[k] = v
    return out


DATADIRS = queue.Queue()
for _i in range(3):
    DATADIRS.put(f'{BASE}/orca-data/{_i}')


def run(job):
    job['dir'] = f'files/{job["group"]}/{job["id"]}'
    jf = full(job['dir']) + '/job.json'
    if os.path.exists(jf):
        old = json.load(open(jf))
        assert old['seed_key'] == job['seed_key']
        return old
    if shutil.disk_usage(BASE).free < MIN_FREE_BYTES:
        raise SystemExit(f'STOP: less than {MIN_FREE_BYTES / 1e9:g} GB free. Run draw.py again to go on.')
    d = DATADIRS.get()
    try:
        ok = slice_job(job, d)
    finally:
        DATADIRS.put(d)
    job['path'] = job['dir'] + '/out.gcode.3mf'
    reason = ''
    if not ok:
        tail = open(full(job['dir']) + '/slice.log', errors='replace').read()
        errs = [l for l in tail.splitlines() if re.search(r'error|fail|invalid', l, re.I)]
        reason = f'Orca refused: rc={job["rc"]} ' + ' | '.join(errs[-4:])[-400:]
    elif job['group'] == 'E_feature':
        reason = feature_missing(job, gcode_of(full(job['path'])))
    job['dropped'] = reason
    with open(jf, 'w') as f:
        json.dump(job, f, indent=1)
    print(job['id'], 'DROP ' + reason if reason else 'ok', flush=True)
    return job


def take(pool, make, quota, limit=2000, may_fall_short=False):
    """First `quota` usable candidates in index order."""
    got, dropped, i = [], [], 0
    while len(got) < quota:
        if i >= limit and may_fall_short:      # Orca refuses this mix: a finding, not a crash
            print('SHORT', dropped[0]['id'], f'{len(got)} of {quota}', flush=True)
            break
        assert i < limit, 'too many drops'
        if set_bytes() > MAX_SET_BYTES:
            raise SystemExit(f'STOP: the set is over {MAX_SET_BYTES / 1e9:g} GB')
        n = min(9, quota - len(got))
        for job in pool.map(run, [make(k) for k in range(i, i + n)]):
            (dropped if job['dropped'] else got).append(job)
        i += n
    return got, dropped


def main():
    for noz in NOZZLES:
        print('presets', noz, dict(collections.Counter(TYPE[f] for f in NOZ[noz][0])), flush=True)
    accepted, dropped = [], []
    with ThreadPoolExecutor(3) as pool:
        for group, make in (('E_stock', cand_stock), ('E_multi', cand_multi)):
            a, d = take(pool, make, QUOTA[group])
            accepted += a
            dropped += d
        for feat in FEATURES:
            a, d = take(pool, lambda k, feat=feat: cand_feature(feat, k), PER_FEATURE, limit=200)
            accepted += a
            dropped += d
        for mix in MIXES:
            a, d = take(pool, lambda k, mix=mix: cand_mixed(mix, k), PER_MIX, limit=36, may_fall_short=True)
            accepted += a
            dropped += d
    json.dump(accepted, open(f'{BASE}/jobs.json', 'w'), indent=1)
    json.dump(dropped, open(f'{BASE}/dropped.json', 'w'), indent=1)
    shutil.rmtree(f'{BASE}/orca-data', ignore_errors=True)       # Orca's own settings folders, not part of the set
    print('DONE', collections.Counter(j['group'] for j in accepted), 'dropped', len(dropped))


if __name__ == '__main__':
    main()
