# SPDX-License-Identifier: MIT OR Apache-2.0
"""How big must a fault be before the checker says so? Graded faults on three healthy files.

  sensitivity.py --build [folder]              slices the bases, plants every step, seals it. Runs no checker.
  sensitivity.py --score <checker> [folder]    checks the seal, then asks the checker about every step.

--build needs what draw.py needs (SNAPMAKER_ORCA, SNAPMAKER_ORCA_PROFILES, manifold3d). --score needs only
Python. The folder is drawplate-sensitivity in the system's temporary folder unless you name another. --score
also writes sensitivity-results.csv in the current folder.

Nothing is random: the same presets give the same steps. Each step changes one thing in one base:
  flow    every part move of one head in the middle layer asks for N x that head's flow limit
  nozzle  the head's printing temperature: below 0 counts from its preset's range low, 0 and up from the range high
  rear_y  the whole print moved back until its rearmost printed line is N mm past Y 271. On the 4-head plate
          that line should be the prime tower; index.json names it. The EXCLUDE_OBJECT outlines stay where they were
  first_z every move of layer 1 raised or lowered by N mm
  blob    N mm3 pushed out while standing still on the part in the middle layer
"""
import csv, json, math, os, shutil, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
sys.dont_write_bytecode = True
from score import answer, check_seal, sha

HERE = os.path.dirname(os.path.abspath(__file__))
FOLDER = os.path.join(tempfile.gettempdir(), 'drawplate-sensitivity')
REAR = 271.0                                                   # the back edge of the U1's printable area, mm
STEPS = {  # axis: (unit, steps)
    'flow': ('x limit', [0.95, 1.00, 1.02, 1.05, 1.10, 1.25, 1.50]),
    'nozzle': ('C', [-25, -15, -5, 0, 5, 15, 30]),
    'rear_y': ('mm', [0.0, 0.5, 1.5, 2.4, 2.6, 5.0]),
    'first_z': ('mm', [-0.25, -0.15, -0.05, 0.01, 0.05, 0.20]),
    'blob': ('mm3', [0.5, 2.0, 5.0, 15.0, 30.0]),
}
if os.environ.get('ACCURACY_SMOKE') == '1':                    # rehearsal: the smallest and largest step of each axis
    STEPS = {axis: (unit, [steps[0], steps[-1]]) for axis, (unit, steps) in STEPS.items()}
PLA, PETG, PETG_CF = (f'Snapmaker {t} @U1 0.4 nozzle' for t in ('PLA Basic', 'PETG', 'PETG-CF'))
BASES = {  # `head` carries the flow and nozzle steps
    'pla04': dict(noz='0.4', filaments=[PLA], process='0.20mm Standard @Snapmaker U1 (0.4 nozzle)',
                  shape='box', params=dict(a=30, b=30, h=6), head=0),
    'tpu06': dict(noz='0.6', filaments=['Snapmaker TPU 95A HF @U1 0.6 nozzle'],
                  process='0.30mm Standard @Snapmaker U1 (0.6 nozzle)',
                  shape='box', params=dict(a=30, b=30, h=6), head=0),
    'mix04': dict(noz='0.4', filaments=[PETG_CF, PETG, PETG_CF, PETG], process='0.20mm Standard @Snapmaker U1 (0.4 nozzle)',
                  shared_bed=75, blocks=[[20, 20, 5]] * 4, head=1),
}


def build(folder):
    folder = os.path.abspath(folder)
    if os.path.exists(f'{folder}/manifest.sha256'):
        sys.exit('This folder is already sealed. Use a new one.')
    os.environ['ACCURACY_SET'] = folder
    os.environ.setdefault('ACCURACY_SEED', 'sensitivity')      # lib.py asks for one; nothing here is random
    import audit, bad, gparse, lib

    def near(a, b, tol=1e-3):
        return abs(a - b) <= tol

    def part_moves(p, layer, head=None):
        return [m for m in p.ext_moves(layer) if m['typ'] not in ('Custom', 'Prime tower') and m['cmd'] == 'G1'
                and m['d'] >= 0.01 and head in (None, m['tool'])]

    def middle(p, head=None):
        """The layer nearest the middle that has moves of this head."""
        n = p.nlayers()
        return min((k for k in range(2, n + 1) if part_moves(p, k, head)), key=lambda k: (abs(k - n / 2), k))

    # each returns (lines, what was done) and checks its own edit on the re-read file
    def flow(p, job, v):
        cap, layer = lib.preset_num(job, job['head'], 'filament_max_volumetric_speed'), middle(p, job['head'])
        # rounded down, so a step never asks for more than it says
        feeds = {m['i']: math.floor(min(v * cap * 60 * m['d'] / (m['e'] * gparse.FIL_AREA), 30000) * 1000) / 1000
                 for m in part_moves(p, layer, job['head'])}
        new = bad.feed_layer(p, layer, feeds)[0]
        top = max(gparse.flow(m) for m in part_moves(gparse.Parsed('\n'.join(new)), layer, job['head'])) / cap
        assert near(top, v), (top, v)
        return new, f'T{job["head"]} layer {layer}: {len(feeds)} moves at {v:g} x {cap:g} mm3/s'

    def nozzle(p, job, v):
        lo, hi = (lib.preset_num(job, job['head'], f'nozzle_temperature_range_{k}') for k in ('low', 'high'))
        new, out = (lo if v < 0 else hi) + v, list(p.L)
        idx = [i for i in p.nozzle_lines(job['head']) if gparse.words(p.L[i])['S'] >= lo]     # not the standby values
        assert idx
        for i in idx:
            out[i] = bad.set_word(out[i], 'S', bad.num(new))
        q = gparse.Parsed('\n'.join(out))
        assert {gparse.words(q.L[i])['S'] for i in idx} == {new}
        return out, f'T{job["head"]} prints at {new:g} C; its preset allows {lo:g}-{hi:g} C'

    def rear_y(p, job, v):
        def rearmost(q):
            return max((m for m in q.ext_moves() if m['layer'] >= 1 and m['typ'] != 'Custom'),
                       key=lambda m: max(m['y'], m['y0']))
        a, b, last = p.layer_start[0], p.layer_range(p.nlayers())[1], rearmost(p)
        dy, out = REAR + v - max(last['y'], last['y0']), list(p.L)
        for m in p.moves:
            w = gparse.words(p.L[m['i']])
            if a <= m['i'] < b and p.state[m['i']][5] and 'Y' in w:
                out[m['i']] = bad.set_word(out[m['i']], 'Y', bad.num(round(w['Y'] + dy, 3)))
        m = rearmost(gparse.Parsed('\n'.join(out)))
        assert near(max(m['y'], m['y0']), REAR + v, 2e-3), (m, v)
        return out, f'print moved {dy:.3f} mm in Y; rearmost line is "{m["typ"]}" at Y {max(m["y"], m["y0"]):.3f}'

    def first_z(p, job, v):
        out, idx = bad.shift_z(p, *p.layer_range(1), v)
        q = gparse.Parsed('\n'.join(out))
        assert idx and all(near(n['z'] - o['z'], v if o['layer'] == 1 else 0, 1e-4)
                           for o, n in zip(p.ext_moves(), q.ext_moves()) if o['layer'] >= 1)
        return out, f'layer 1 printed at Z {sorted({round(m["z"], 3) for m in q.ext_moves(1)})}, declared {p.layer_z[1]:g}'

    def blob(p, job, v):
        layer = middle(p)
        m = max(part_moves(p, layer), key=lambda m: (m['d'], -m['i']))
        out, ins = bad.blob_at(p, m, v, lib.preset_num(job, m['tool'], 'filament_max_volumetric_speed'))
        return out, f'T{m["tool"]} layer {layer}, after L{m["i"] + 1}: {ins}'

    plant = dict(flow=flow, nozzle=nozzle, rear_y=rear_y, first_z=first_z, blob=blob)
    os.makedirs(f'{folder}/files', exist_ok=True)
    index = []
    for name, spec in BASES.items():
        job = dict(spec, id=name, group='E_sens', dir=f'bases/{name}', path=f'bases/{name}/out.gcode.3mf')
        if not lib.slice_job(job, f'{folder}/orca-data'):
            sys.exit(f'Orca did not slice {name}: see {folder}/bases/{name}/slice.log')
        seen = audit.audit(job)
        if seen['label'] != 'must pass':
            sys.exit(f'{name} is not a healthy base: {seen["why"]}')
        src = lib.full(job['path'])
        p = gparse.Parsed(lib.gcode_of(src))

        def save(axis, value, lines, how):
            tag = 'control' if axis == 'control' else f'{axis}_{value:+g}'
            rel = f'files/{name}_{tag}.gcode.3mf'
            lib.repack(src, f'{folder}/{rel}', '\n'.join(lines))
            index.append(dict(base=name, axis=axis, value=value, unit=STEPS[axis][0] if value is not None else '',
                              file=rel, how=how))
        save('control', None, p.L, f'untouched slice of {" + ".join(job["filaments"])}')
        for axis, (_, steps) in STEPS.items():
            for v in steps:
                save(axis, v, *plant[axis](p, job, v))
        print(name, 'done', flush=True)
    shutil.rmtree(f'{folder}/orca-data', ignore_errors=True)
    shutil.rmtree(f'{folder}/bases')                           # the control file is the same G-code
    text = json.dumps(index, indent=1)
    assert '/Users/' not in text and os.path.expanduser('~') not in text
    with open(f'{folder}/index.json', 'w') as f:
        f.write(text)
    with open(f'{folder}/manifest.sha256', 'w') as f:
        for rel in [r['file'] for r in index] + ['index.json']:
            f.write(f'{sha(f"{folder}/{rel}")}  {rel}\n')
    print(len(index), 'files:', len(index) - len(BASES), 'steps and', len(BASES), 'controls')
    print('manifest.sha256 sha256', sha(f'{folder}/manifest.sha256'))


def score(binary, folder, out_csv='sensitivity-results.csv'):
    if os.path.exists(out_csv):
        sys.exit(f'refusing to overwrite existing {out_csv}; pass a new output CSV path')
    check_seal(folder)
    with open(f'{folder}/index.json', encoding='utf-8') as f:
        index = json.load(f)
    t = time.time()
    with ThreadPoolExecutor(min(4, os.cpu_count() or 2)) as ex:
        got = list(ex.map(lambda r: answer(os.path.abspath(binary), f'{folder}/{r["file"]}'), index))
    took = time.time() - t
    control = {r['base']: a for r, a in zip(index, got) if r['axis'] == 'control'}
    for name, a in control.items():
        print(f'control {name}: {a["verdict"]} {" ".join(a["codes"])}')
        if a['verdict'] != 'PASS':
            print('  The healthy file does not pass, so the steps of this base show nothing about the fault.')
    for r, a in zip(index, got):
        r['new_codes'] = ' '.join(c for c in a['codes'] if c not in control[r['base']]['codes'])
        r['answer'] = 'Warning' if a['verdict'] == 'PASS' and r['new_codes'] else a['verdict']
    for axis, (unit, steps) in STEPS.items():
        for name in BASES:
            row = {r['value']: r for r in index if r['base'] == name and r['axis'] == axis}
            print(f'\n{axis} ({unit}), {name}')
            print('  ' + '  '.join(f'{v:g} {row[v]["answer"]}' for v in steps))
            for v, w in zip(steps, steps[1:]):
                if row[v]['answer'] != row[w]['answer']:
                    print(f'  {row[v]["answer"]} -> {row[w]["answer"]} between {v:g} and {w:g}'
                          f'  [{row[v]["new_codes"]} -> {row[w]["new_codes"]}]')
    with open(out_csv, 'w', newline='', encoding='utf-8') as f:
        w = csv.DictWriter(f, ['base', 'axis', 'value', 'unit', 'answer', 'new_codes', 'file', 'how'])
        w.writeheader()
        w.writerows(index)
    print(f'\n{len(index)} files in {took:.1f} s -> {out_csv}. Checker sha256 {sha(binary)}')


if __name__ == '__main__':
    if sys.argv[1:2] == ['--build'] and len(sys.argv) <= 3:
        build(*(sys.argv[2:] or [FOLDER]))
    elif sys.argv[1:2] == ['--score'] and 3 <= len(sys.argv) <= 5:
        score(sys.argv[2], (sys.argv[3:4] or [FOLDER])[0], (sys.argv[4:5] or ['sensitivity-results.csv'])[0])
    else:
        sys.exit(__doc__)
