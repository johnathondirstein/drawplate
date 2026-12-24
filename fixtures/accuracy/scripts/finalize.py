# SPDX-License-Identifier: MIT OR Apache-2.0
"""Write results.csv, seal.json and the seal (manifest.sha256). No checker is run.

Every path is relative to the set. The script stops before writing anything when a table would
hold a folder name from this computer.
"""
import collections, csv, hashlib, io, json, os, sys, zipfile
sys.dont_write_bytecode = True
from lib import *
import draw
import bad as planted

HERE = os.path.dirname(os.path.abspath(__file__))
TABLES = ['jobs.json', 'dropped.json', 'audit.json', 'bad.json', 'bad_refused.json']

if os.path.exists(f'{BASE}/manifest.sha256'):
    sys.exit('This set is already sealed. Use a new folder.')

jobs = json.load(open(f'{BASE}/jobs.json'))
aud = {r['id']: r for r in json.load(open(f'{BASE}/audit.json'))}
bad = json.load(open(f'{BASE}/bad.json'))
J = {j['id']: j for j in jobs}

# the plan can be rebuilt from the seed alone
for j in jobs + [x['job'] for x in bad if 'job' in x]:
    again = draw.again(j)
    for k in ('id', 'noz', 'filaments', 'process', 'shape', 'params', 'overrides', 'blocks', 'slab', 'mix', 'shared_bed'):
        assert again.get(k) == j.get(k), (j['id'], k)

# every group, feature, recipe and defect has its full number of files (Orca may refuse a recipe)
want = {**draw.QUOTA, **{f: draw.PER_FEATURE for f in draw.FEATURES}, **{m: draw.PER_MIX for m in draw.MIXES},
        **collections.Counter(planted.DECK)}
have = collections.Counter([j.get('feature') or j.get('mix') or j['group'] for j in jobs] + [x['defect'] for x in bad])
short = {k: f'{have[k]} of {n}' for k, n in want.items() if have[k] != n}
print('SHORT' if short else 'nothing is short', short or '')
if short and SMOKE:
    sys.exit('The rehearsal did not cover everything. Nothing was sealed.')


def sha(p):
    h = hashlib.sha256()
    with open(p, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def personal(text):
    """Does the text name a folder of this computer?"""
    return any(s in text for s in ('/Users/', '/home/', os.path.expanduser('~'), BASE))


def presets(j):
    return (f'machine "{machine_name(j["noz"])}", process "{j["process"]}", filament '
            + ' | '.join(f'T{k} "{f}"' for k, f in enumerate(j['filaments'])))


def how_sliced(j):
    a = aud[j['id']]
    s = f'Snapmaker Orca headless slice. Stock presets: {presets(j)}. Set from stock: curr_bed_type={BED}. '
    if len(j['filaments']) > 1:
        if j.get('shared_bed'):
            s += f'Guided: bed set to {j["shared_bed"]} C for every head. '
        s += (f'T0 prints a {j["slab"]:g} mm slab under everything and layer 1 of the prime tower; on the slab one block '
              f'per other head, with 3 mm gaps: ' if j.get('slab') else 'One part per head, side by side with 3 mm gaps: ')
        if j.get('overrides'):
            s += f'process keys changed: {j["overrides"]}; '
        s += (f'blocks (w,d,h mm) {j["blocks"]}; auto-arrange. Flow per head in mm3/s, lower bound on moves >= 1 mm (limit = that head\'s own preset): ')
        s += '; '.join(f'T{h} limit {f["cap"]:g}, tool-change ramming {f.get("ramming", "-")}, rest of tower '
                       f'{f.get("tower", "-")}, parts {f.get("other", "-")}' for h, f in sorted(a['flows'].items())) + '. '
    else:
        s += f'Model: {j["shape"]} {j["params"]} (mm). '
        if j.get('overrides'):
            s += f'Feature "{j["feature"]}", process keys changed: {j["overrides"]}. '
            if j['feature'] == 'wallgen' and j['overrides']['wall_generator'] == 'classic':
                s += '(classic is also the stock value, so this file is stock.) '
        else:
            s += 'Nothing else changed. '
        f = next(iter(a['flows'].values()))
        s += f'Max flow {f.get("other")} mm3/s against preset limit {f["cap"]:g}. '
    s += f'Bed commands {a["beds"]} C. '
    if a['why']:
        s += f'{a["label"].upper()} because: ' + '; '.join(a['why']) + '. '
    return s.strip()


rows = []
for j in jobs:
    a = aud[j['id']]
    rows.append([j['id'], j['group'], a['label'], a['kind'], '', '', j['path'], how_sliced(j)])
for x in bad:
    j = x.get('job') or J[x['base']]
    what = f'{j["shape"]} {j["params"]}' if 'shape' in j else f'blocks {j["blocks"]}'
    extra = f', process keys changed {j["overrides"]}' if j.get('overrides') else ''
    if 'job' in x:
        made = f'No base: Orca sliced it this way ({presets(j)}; bed set to {j["shared_bed"]} C for every head; {what}).'
    else:
        made = f'Base: {x["base_path"]} (row {x["base"]}; {presets(j)}; {what}{extra}).'
    how = f'DEFECT {x["defect"]}. {made} {x["how"]}'
    rows.append([x['id'], 'E_bad', 'must fail', x['defect'], x['base'], '', x['path'], how])
assert len({r[0] for r in rows}) == len(rows)

table = io.StringIO()
w = csv.writer(table)
w.writerow('id,group,label,kind,base,flags,path,how_made'.split(','))
w.writerows(rows)
assert not any(os.path.isabs(r[6]) or '..' in r[6] for r in rows), 'a path is not relative to the set'
assert not personal(table.getvalue()), 'results.csv would name a folder of this computer'
for n in TABLES:
    assert not personal(open(f'{BASE}/{n}').read()), f'{n} names a folder of this computer'

named = []
for r in rows:                                          # the print files themselves
    if r[6].endswith('.3mf'):
        with zipfile.ZipFile(full(r[6])) as z:
            texts = [z.read(n).decode('utf8', 'replace') for n in z.namelist() if not n.endswith('.png')]
    else:
        texts = [gcode_of(full(r[6]))]
    if any(personal(t) for t in texts):
        named.append(r[0])

scripts = hashlib.sha256()
for n in sorted(os.listdir(HERE)):
    if n.endswith(('.py', '.sh')):
        scripts.update(f'{sha(f"{HERE}/{n}")}  {n}\n'.encode())

with open(f'{BASE}/results.csv', 'w', newline='') as f:
    f.write(table.getvalue())
with open(f'{BASE}/seal.json', 'w') as f:
    json.dump(dict(seed=SEED, smoke=SMOKE, scripts_sha256=scripts.hexdigest(), files=len(rows)), f, indent=1)
with open(f'{BASE}/manifest.sha256', 'w') as f:
    for n in [r[6] for r in rows] + ['results.csv', 'seal.json'] + TABLES:
        f.write(f'{sha(full(n))}  {n}\n')

print(len(rows), 'print files')
for (group, label), n in sorted(collections.Counter((r[1], r[2]) for r in rows).items()):
    print(f'  {group:<10} {label:<10} {n}')
for (mix, label), n in sorted(collections.Counter((j['mix'], aud[j['id']]['label']) for j in jobs if 'mix' in j).items()):
    print(f'    {mix:<20} {label:<10} {n}')
if SMOKE:
    print('THIS IS A REHEARSAL SET (ACCURACY_SMOKE=1), not an exam')
print('set size',round(set_bytes() / 1e9, 2), 'GB')
print('print files that name a folder of this computer:', len(named), named[:10])
print('manifest.sha256 sha256', sha(f'{BASE}/manifest.sha256'))
