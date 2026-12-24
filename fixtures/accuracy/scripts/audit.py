# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check every sliced file independently of any checker and set its label.

A row is downgraded to "unsure" when the slice itself does something that stops
it being a plain fact that it must pass. A plate is "must fail" when two materials
that touch the bed share no bed temperature.
Writes audit.json. The rules below were written before any checker saw a file.

Tool-change ramming over a head's flow limit is a note, not a doubt: it is the
slicer's own stock purge on the prime tower. The first exam ruled the same way,
but only after its bases for the planted defects had been picked.
"""
import collections, json, re, sys, zipfile
from concurrent.futures import ProcessPoolExecutor
sys.dont_write_bytecode = True
from lib import *
from gparse import *

# Bed temperatures (C) at which a material holds on layer 1 of the U1's Textured PEI plate. They were set by hand for
# this printer on 24 December 2026, before the seal but with the checker's own bed rule already known. The numbers that
# decide a clash (top of PLA and TPU 65, bottom of PETG and PETG-CF 70) are the same in both. So a right answer on a
# clash shows that the checker reads the plate correctly. It is no independent proof of these temperatures: presets of
# other makers that ship with Orca print PETG and PETG-CF at 60 and 65.
BED_HOLDS = {'PLA': (45, 65), 'TPU': (35, 65), 'PVA': (45, 70), 'PETG': (70, 85), 'PETG-CF': (70, 85),
             'ABS': (85, 100), 'ASA': (85, 100)}


def layer1_heads(p, skip=('Custom', 'Prime tower', 'Skirt')):
    """Heads that lay part material (brim and support included) on layer 1."""
    return {m['tool'] for m in p.ext_moves(1) if m['typ'] not in skip}


def bed_rule(types, p):
    """-> (reasons it must fail, doubts) for a plate with two materials. types: filament type per head.
    Only heads with part material on layer 1 count. No common temperature is a failure; a common one that
    the file does not use is a doubt."""
    cut = p.layer_start[1] if p.nlayers() > 1 else len(p.L)
    cmds = [(i, words(p.L[i])['S']) for i in p.bed_lines()]
    first = [s for i, s in cmds if i < cut][-1:]
    if not first:
        return [], ['no bed temperature command before layer 2']
    seen = first + [s for i, s in cmds if i >= cut]
    down = [(h, types[h]) for h in sorted(layer1_heads(p))]
    unknown = sorted({t for _, t in down if t not in BED_HOLDS})
    if unknown or not down:
        return [], [f'no bed range noted for {", ".join(unknown) or "an empty layer 1"}']
    lo, hi = max(BED_HOLDS[t][0] for _, t in down), min(BED_HOLDS[t][1] for _, t in down)
    said = 'on layer 1: ' + ', '.join(f'T{h} {t} {BED_HOLDS[t][0]}-{BED_HOLDS[t][1]} C' for h, t in down)
    if lo > hi:
        return [f'{said}; no bed temperature suits them all (the file uses {first[0]:g} C)'], []
    if first[0] < lo or max(seen) > hi:
        return [], [f'{said}; the bed is at {first[0]:g} C, later up to {max(seen):g} C']
    return [], []


def cold_heads(p, lows):
    """Heads that print the part while their last commanded target is under their preset's lowest temperature."""
    target, tool, typ, out = {}, p.first_tool, '', {}
    ext = {m['i'] for m in p.moves if m['ext']}
    for i, l in enumerate(p.L):
        if l.startswith(';TYPE:'):
            typ = l[6:].strip()
        elif re.fullmatch(r'T[0-3]', l.strip()):
            tool = int(l.strip()[1])
        elif re.match(r'M10[49](?= )', l):
            w = words(l)
            target[int(w.get('T', tool))] = w.get('S', 0)
        elif i in ext and typ not in ('Custom', 'Prime tower'):
            low = lows.get(tool)
            if low is not None and target.get(tool, 0) < low:
                out[tool] = min(out.get(tool, 999), target.get(tool, 0))
    return out


def bbox(ms):
    if not ms:
        return None
    xs = [v for m in ms for v in (m['x0'], m['x'])]
    ys = [v for m in ms for v in (m['y0'], m['y'])]
    return [min(xs), min(ys), max(xs), max(ys)]


def audit(job):
    g = gcode_of(full(job['path']))
    p = Parsed(g)
    why, notes, fail = [], [], []
    heads = job['filaments']
    presets = [u1kit.flat('filament', f) for f in heads]
    cfg = p.cfg

    # the slice is what the plan says it is
    if cfg.get('curr_bed_type') != BED:
        why.append(f'curr_bed_type={cfg.get("curr_bed_type")}')
    if cfg.get('print_settings_id') != job['process']:
        why.append(f'print_settings_id={cfg.get("print_settings_id")}')
    got = [s.strip('"') for s in cfg.get('filament_settings_id', '').split(';')]
    if got[:len(heads)] != heads:
        why.append(f'filament_settings_id={got}')
    if set(cfg.get('nozzle_diameter', '').split(',')) != {job['noz']}:
        why.append(f'nozzle_diameter={cfg.get("nozzle_diameter")}')
    if not p.e_rel:
        why.append('extrusion is not relative (M83 missing)')
    ext = p.ext_moves()
    if any(m['cmd'] in ('G2', 'G3') for m in ext):
        notes.append('has extruding arcs')

    # temperatures against the presets
    beds = sorted({words(p.L[i])['S'] for i in p.bed_lines()})
    if not beds:
        why.append('no bed temperature command above 0')
    elif max(beds) > 100:
        why.append(f'bed command S{max(beds):g} is over the U1 limit of 100 C')
    used = sorted({m['tool'] for m in ext if m['typ'] != 'Custom' and m['tool'] is not None})
    if used != list(range(len(heads))):
        why.append(f'heads that extrude {used}, expected {len(heads)}')
    noz_t = {}
    for h in used:
        ss = [words(p.L[i])['S'] for i in p.nozzle_lines(h)]
        noz_t[h] = max(ss) if ss else None
        hi = one(presets[h].get('nozzle_temperature_range_high'))
        if hi and ss and max(ss) > float(hi):
            why.append(f'T{h} nozzle S{max(ss):g} is over its preset range high {hi}')
    for h, s in cold_heads(p, {h: preset_num(job, h, 'nozzle_temperature_range_low') for h in used}).items():
        why.append(f'T{h} prints the part at a target of {s:g} C, under its preset range low')
    types = [one(f['filament_type']) for f in presets]
    if len(set(types)) > 1:
        fail, doubt = bed_rule(types, p)
        why += doubt
        # the plate is built the way its recipe says: side by side, or everything on layer 1 from the slab's head
        down = layer1_heads(p, ('Custom',)) if job.get('slab') else layer1_heads(p)
        want = {0} if job.get('slab') else set(range(len(heads)))
        if down != want:
            why.append(f'layer 1 is printed by heads {sorted(down)}, expected {sorted(want)}')
    if job.get('shared_bed') and beds != [float(job['shared_bed'])]:
        why.append(f'asked for one bed temperature of {job["shared_bed"]} C, the file has {beds}')

    # flow per head against that head's own preset limit (lower bound, moves >= 1 mm)
    flows = {}
    unload, inside = set(), False          # tool-change "ramming" blocks of the prime tower
    for i, l in enumerate(p.L):
        if l.startswith('; CP TOOLCHANGE UNLOAD'):
            inside = True
        elif l.startswith(('; CP TOOLCHANGE WIPE', '; CP TOOLCHANGE END', '; WIPE_TOWER_END')):
            inside = False
        elif inside:
            unload.add(i)
    for h in used:
        cap = float(one(presets[h]['filament_max_volumetric_speed']))
        rec = dict(cap=cap)
        for key, keep in (('ramming', lambda m: m['typ'] == 'Prime tower' and m['i'] in unload),
                          ('tower', lambda m: m['typ'] == 'Prime tower' and m['i'] not in unload),
                          ('other', lambda m: m['typ'] not in ('Prime tower', 'Custom'))):
            ms = [m for m in ext if m['tool'] == h and keep(m) and m['d'] >= 1.0]
            if ms:
                q = max(ms, key=flow_low)
                rec[key] = round(flow_low(q), 3)
                rec[key + '_line'] = q['i'] + 1
                if flow_low(q) > 1.10 * cap:
                    (notes if key == 'ramming' else why).append(
                        f'T{h} {key} flow {flow_low(q):.2f} mm3/s at L{q["i"] + 1} is more than 10% over '
                        f'its preset limit {cap:g}')
        flows[h] = rec

    # everything extruded lies on the printable area (printable_area 0.5..270.5 x 1..271)
    bb = bbox(ext)
    if bb and (bb[0] < 0.5 or bb[1] < 1 or bb[2] > 270.5 or bb[3] > 271):
        why.append('extrusion leaves the printable area: x %.1f..%.1f y %.1f..%.1f' % (bb[0], bb[2], bb[1], bb[3]))
    zmax = max((m['z'] for m in ext), default=0)
    tower = bbox([m for m in ext if m['typ'] == 'Prime tower'])
    parts = bbox([m for m in ext if m['typ'] not in ('Prime tower', 'Custom')])
    if tower and parts and not (tower[2] < parts[0] or parts[2] < tower[0] or
                                tower[3] < parts[1] or parts[3] < tower[1]):
        why.append(f'prime tower box {tower} overlaps the part box {parts}')

    with zipfile.ZipFile(full(job['path'])) as z:
        si = z.read('Metadata/slice_info.config').decode()
    warns = sorted(set(re.findall(r'<warning msg="([^"]+)"', si)))
    if 'key="outside" value="true"' in si:
        why.append('slice_info says outside=true')
    log = open(full(job['dir']) + '/slice.log', errors='replace').read()
    logw = sorted({l.strip()[-160:] for l in log.split('\n')[1:]              # line 1 is the command
                   if re.search(r'float|overhang|unsupported|empty layer|collision|outside', l, re.I)})[:4]
    return dict(id=job['id'], label='must fail' if fail else 'unsure' if why else 'must pass',
                kind='impossible_bed_mix' if fail else '', why=fail + why, notes=notes,
                warnings=warns, log_warnings=logw, flows=flows, beds=beds, nozzle_max=noz_t,
                layers=p.nlayers(), zmax=round(zmax, 2), extrusion_box=bb, tower_box=tower, parts_box=parts)


if __name__ == '__main__':
    jobs = json.load(open(f'{BASE}/jobs.json'))
    with ProcessPoolExecutor(3) as ex:
        rows = list(ex.map(audit, jobs))
    json.dump(rows, open(f'{BASE}/audit.json', 'w'), indent=1)
    print(collections.Counter((j['group'], r['label']) for j, r in zip(jobs, rows)))
    print('warnings', collections.Counter(w for r in rows for w in r['warnings']))
    print('log', collections.Counter(w for r in rows for w in r['log_warnings']))
    print('notes', collections.Counter(re.sub(r'[\d.]+', '#', w) for r in rows for w in r['notes']))
    for r in rows:
        if r['why']:
            print(r['id'], '|', '; '.join(r['why']))
