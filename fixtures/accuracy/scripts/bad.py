# SPDX-License-Identifier: MIT OR Apache-2.0
"""E_bad: one unambiguous defect per file, applied to a must-pass base.

A deck of 10 of each of 14 defects is shuffled with the seed; the bases are the
must-pass rows in a seeded random order, each used at most once. A deck slot takes
the first unused base that can really carry its defect. Every edit is re-parsed
and checked here (no checker is run). Writes files/E_bad/ and bad.json.

"impossible_bed_mix" is the one defect that is not an edit and has no base: Orca slices
PETG-CF next to PLA or TPU on layer 1 (draw.py, cand_clash). With ACCURACY_SMOKE=1
there is one file of each defect, and two of this one.

A defect is saved in a copy of its base archive, because the limits of heads 2 to 4
are in the archive and not in the G-code. Only "truncate" is a bare .gcode: a cut-off
file cannot be a whole archive.

"claim" in bad.json holds the numbers verify_bad.py measures again on its own.
"""
import collections, functools, glob, json, math, os, random, re, shutil, sys
from concurrent.futures import ThreadPoolExecutor
sys.dont_write_bytecode = True
from lib import *
from gparse import *
import audit, draw

CLASH = 'impossible_bed_mix'
DEFECTS = ['nozzle', 'bed', 'flow', 'offbed', 'plunge', 'e5', 'lowfirst', 'truncate',
           'cold', CLASH, 'flowmild', 'inair', 'blob', 'afterend']
ONE_HEAD = ('flow', 'flowmild', 'bed')          # these need a base with one head
PER = 1 if SMOKE else 10
DECK = DEFECTS * PER + ([CLASH] if SMOKE else [])      # a rehearsal has both pairs of draw.CLASHES
OUT = f'{BASE}/files/E_bad'


def num(v):
    return ('%.5f' % v).rstrip('0').rstrip('.')


def set_word(line, letter, value):
    """Replace (or append) one word in the code part of a G-code line."""
    code, sep, comment = line.partition(';')
    new, n = re.subn(rf'(?<= ){letter}-?\d*\.?\d+', f'{letter}{value}', code, count=1)
    if not n:
        new = code.rstrip() + f' {letter}{value}' + (' ' if sep else '')
    return new + sep + comment


def diff_lines(a, b):
    assert len(a) == len(b)
    return [i for i in range(len(a)) if a[i] != b[i]]


def some(idx, limit=60):
    s = ','.join(str(i + 1) for i in idx[:limit])
    return s + (f',... ({len(idx)} lines)' if len(idx) > limit else '')


@functools.lru_cache(None)
def kind_of(filament):
    return one(u1kit.flat('filament', filament)['filament_type'])


def kinds(job):
    """Filament type of each head."""
    return [kind_of(f) for f in job['filaments']]


def fits(defect, job):
    """Quick test, before the file is read: can this base carry the defect at all?"""
    n, feat = len(job['filaments']), job.get('feature')
    if defect in ONE_HEAD:
        return n == 1
    if defect in ('plunge', 'blob'):
        return feat != 'vase'
    if defect == 'lowfirst':
        return feat not in ('vase', 'raft')
    return True


# ------------------------------------------------------------------ defects
# each returns (new text, how, claim) or (None, why not, None)
def d_nozzle(g, p, job, r):
    heads = list(range(len(job['filaments'])))
    h = r.choice(heads)
    hi = preset_num(job, h, 'nozzle_temperature_range_high')
    if hi is None:
        return None, 'preset has no range high', None
    new = hi + 60
    idx = p.nozzle_lines(h)
    if not idx:
        return None, 'no nozzle command for the head', None
    out = list(p.L)
    olds = sorted({words(p.L[i])['S'] for i in idx})
    for i in idx:
        out[i] = set_word(out[i], 'S', num(new))
    assert diff_lines(p.L, out) == idx
    q = Parsed('\n'.join(out))
    assert {words(q.L[i])['S'] for i in q.nozzle_lines(h)} == {new}
    how = (f'nozzle target of T{h} set to S{new:g} = its preset\'s nozzle_temperature_range_high {hi:g} '
           f'+ 60 C, on all {len(idx)} M104/M109 lines for T{h} with S>0 (old values {", ".join(num(v) for v in olds)}; '
           f'S0 shut-offs untouched). Lines {some(idx)}. First: L{idx[0] + 1} "{p.L[idx[0]]}" -> "{out[idx[0]]}".'
           + (' Note: this is also above the 300 C hotend limit.' if new > 300 else ''))
    return '\n'.join(out), how, dict(head=h, value=new, limit=hi)


def d_cold(g, p, job, r):
    """One head prints 40 to 60 C under the lowest temperature of its own preset."""
    h = r.choice(list(range(len(job['filaments']))))
    lo, idx = preset_num(job, h, 'nozzle_temperature_range_low'), p.nozzle_lines(h)
    if lo is None or not idx:
        return None, 'no range low or no nozzle command for the head', None
    new = lo - r.choice([40, 50, 60])
    out = list(p.L)
    hot = [i for i in idx if words(p.L[i])['S'] > new]
    olds = sorted({words(p.L[i])['S'] for i in hot})
    for i in hot:
        out[i] = set_word(out[i], 'S', num(new))
    if not hot or diff_lines(p.L, out) != hot:
        return None, 'no printing temperature to lower', None
    q = Parsed('\n'.join(out))
    assert max(words(q.L[i])['S'] for i in q.nozzle_lines(h)) == new
    how = (f'nozzle target of T{h} never above S{new:g} = its preset\'s nozzle_temperature_range_low {lo:g} '
           f'- {lo - new:g} C: {len(hot)} M104/M109 lines lowered (old values {", ".join(num(v) for v in olds)}); '
           f'lower standby values untouched. Lines {some(hot)}.')
    return '\n'.join(out), how, dict(head=h, value=new, limit=lo)


def clashes(quota):
    """-> (rows without an id, dropped jobs): plates with two materials on layer 1 that share no bed temperature."""
    with ThreadPoolExecutor(3) as pool:
        jobs, dropped = draw.take(pool, draw.cand_clash, quota, limit=60)
    shutil.rmtree(f'{BASE}/orca-data', ignore_errors=True)
    rows = []
    for job in jobs:
        seen = audit.audit(job)
        assert seen['label'] == 'must fail' and seen['kind'] == CLASH, (job['id'], seen['why'])
        rows.append(dict(defect=CLASH, base='', path=job['path'], base_path='', job=job,
                         how=f'{len(kinds(job))} parts side by side, one per head, each starting on the bed. '
                             f'{"; ".join(seen["why"])}.',
                         claim=dict(value=job['shared_bed'], types=kinds(job))))
    return rows, dropped


def type_bed_max(ftype):
    best = 0.0
    for f in glob.glob(f'{u1kit.PROFILES}/filament/*@U1*nozzle.json'):
        d = u1kit.flat('filament', os.path.basename(f)[:-5])
        if one(d.get('filament_type')) != ftype or d.get('instantiation') != 'true':
            continue
        for k, v in d.items():
            if re.search(r'_plate_temp(_initial_layer)?$', k) and one(v) not in (None, 'nil', ''):
                best = max(best, float(one(v)))
    return best


def d_bed(g, p, job, r):
    ftype = kinds(job)[0]
    if ftype == 'TPU':                     # the first exam's label check: published TPU beds go up to 75 C and more
        return None, 'a hot bed is no plain defect for TPU', None
    idx = p.bed_lines()
    stock = max(words(p.L[i])['S'] for i in idx)
    mx = type_bed_max(ftype)
    new = max(stock + 40, mx + 15)
    if new > 120:
        return None, f'bed defect not possible for {ftype}: needs {new:g} > 120', None
    out = list(p.L)
    for i in idx:
        out[i] = set_word(out[i], 'S', num(new))
    assert diff_lines(p.L, out) == idx
    how = (f'bed target set to S{new:g} on all {len(idx)} M140/M190 lines with S>0 (stock bed in this file '
           f'{stock:g} C; highest plate temperature of any stock U1 {ftype} preset {mx:g} C; new value = max(stock+40, '
           f'highest+15); S0 untouched). Lines {some(idx)}. First: L{idx[0] + 1} "{p.L[idx[0]]}" -> "{out[idx[0]]}".'
           + (' Note: this is also above the U1 bed limit of 100 C.' if new > 100 else ''))
    return '\n'.join(out), how, dict(value=new)


def feed_layer(p, layer, feeds):
    """New lines of the file with the feed of the moves in `feeds` {line: F} replaced inside one layer.
    Every other move keeps the speed it had. -> (lines, offset of the layer, its new lines, restore line or [])"""
    a, b = p.layer_range(layer)
    out, dirty = [], False
    cur_f = p.state[a][3]
    for i in range(a, b):
        l = p.L[i]
        if MOTION.match(l):
            own = words(l).get('F')
            cur_f = own if own is not None else cur_f
            if i in feeds:
                l = set_word(l, 'F', num(round(feeds[i], 3)))
                dirty = True
            elif own is None and dirty:
                l = set_word(l, 'F', num(cur_f))
                dirty = False
            elif own is not None:
                dirty = False
        out.append(l)
    tail = [f'G1 F{num(cur_f)}'] if dirty else []
    return p.L[:a] + out + tail + p.L[b:], a, out, tail


def d_flowmild(g, p, job, r):
    """A believable overflow: every extruding move of one layer asks for the same 1.30-1.45 x the limit."""
    if len(job['filaments']) != 1:
        return None, 'flow defect needs a single-head base', None
    cap, ratio = preset_num(job, 0, 'filament_max_volumetric_speed'), r.choice([1.30, 1.35, 1.40, 1.45])
    layers = list(range(2, p.nlayers() + 1))
    r.shuffle(layers)
    mid = [n for n in layers if 0.2 <= n / p.nlayers() <= 0.8]
    for layer in (mid + layers)[:80]:
        ext = [m for m in p.ext_moves(layer) if m['typ'] != 'Custom' and m['d'] >= 0.01]
        if len(ext) < 3 or any(m['cmd'] != 'G1' for m in ext):
            continue
        feeds = {m['i']: min(ratio * cap * 60 * m['d'] / (m['e'] * FIL_AREA), 30000) for m in ext}
        # the over-limit part must be real even allowing for acceleration from rest
        reach = sum(m['e'] * FIL_AREA for m in ext
                    if m['e'] * FIL_AREA / m['d'] * min(feeds[m['i']] / 60, math.sqrt(m['accel'] * m['d'])) >= 1.2 * cap)
        total = sum(m['e'] for m in ext) * FIL_AREA
        if reach < 20 or reach < 0.3 * total:
            continue
        new, a, out, tail = feed_layer(p, layer, feeds)
        q = Parsed('\n'.join(new))
        after = [flow(m) for m in q.ext_moves(layer) if m['typ'] != 'Custom' and m['d'] >= 0.01]
        assert 1.2 * cap <= max(after) <= 1.001 * ratio * cap
        assert [(m['f'], m['e'], m['x'], m['y']) for m in q.moves if m['layer'] != layer] == \
               [(m['f'], m['e'], m['x'], m['y']) for m in p.moves if m['layer'] != layer]
        how = (f'layer {layer}: feed of all {len(ext)} extruding moves set so that each asks for {ratio:g}x the declared '
               f'filament_max_volumetric_speed={cap:g} mm3/s (never above F30000). Before: max '
               f'{max(flow(m) for m in ext):.2f}; after: max {max(after):.2f} mm3/s. Allowing for acceleration from rest, '
               f'{reach:.0f} of {total:.0f} mm3 still go through at 1.2x the limit or more. Other feeds restored'
               + (f'; "{tail[0]}" added at the end of the layer' if tail else '') + '.')
        return '\n'.join(new), how, dict(layer=layer, cap=cap, ratio=ratio)
    return None, 'no layer where 1.2x the limit is physically reachable', None


def d_flow(g, p, job, r):
    if len(job['filaments']) != 1:
        return None, 'flow defect needs a single-head base', None
    cap = float(re.split('[,;]', p.cfg['filament_max_volumetric_speed'])[0])
    layers = list(range(2, p.nlayers() + 1))
    r.shuffle(layers)
    mid = [n for n in layers if 0.2 <= n / p.nlayers() <= 0.8]
    for layer in (mid + layers)[:80]:
        a, b = p.layer_range(layer)
        ext = [m for m in p.moves if a <= m['i'] < b and m['ext']]
        if len(ext) < 3 or any(m['cmd'] != 'G1' for m in ext):
            continue
        # multiplier: the filament-weighted median move ends up at 1.8 x the declared limit
        qs = sorted((flow(m), m['e']) for m in ext if m['d'] > 0.2)
        if not qs:
            continue
        half, acc, med = sum(e for _, e in qs) / 2, 0, qs[-1][0]
        for q, e in qs:
            acc += e
            if acc >= half:
                med = q
                break
        k = 1.8 * cap / med
        if k <= 1:
            k = 1.8
        total = sum(m['e'] for m in ext) * FIL_AREA
        reach_v, reach_n, peak = 0.0, 0, 0.0
        for m in ext:
            if m['d'] < 0.01:
                continue
            v = min(min(m['f'] * k, 30000) / 60, math.sqrt(m['accel'] * m['d']), 500)
            q = m['e'] * FIL_AREA / m['d'] * v
            peak = max(peak, q)
            if q >= 1.5 * cap:
                reach_v += m['e'] * FIL_AREA
                reach_n += 1
        # the over-limit part must be real even allowing for acceleration from rest
        if reach_v < 20 or reach_v < 0.3 * total:
            continue
        new, _, out, tail = feed_layer(p, layer, {m['i']: min(m['f'] * k, 30000) for m in ext})
        q = Parsed('\n'.join(new))
        a2, b2 = q.layer_range(layer)
        after = [flow(m) for m in q.moves if a2 <= m['i'] < b2 and m['ext'] and m['d'] >= 0.01]
        before = [flow(m) for m in ext if m['d'] >= 0.01]
        # nothing outside the layer changes speed
        assert [(m['f'], m['e'], m['x'], m['y']) for m in q.moves if m['layer'] != layer] == \
               [(m['f'], m['e'], m['x'], m['y']) for m in p.moves if m['layer'] != layer]
        assert all(abs(x['e'] - y['e']) < 1e-9 for x, y in
                   zip(ext, [m for m in q.moves if a2 <= m['i'] < b2 and m['ext']]))
        first = ext[0]['i']
        how = (f'layer {layer} (L{a + 1}-L{b}): feed of all {len(ext)} extruding moves multiplied by {k:.3f} '
               f'(capped at F30000); declared filament_max_volumetric_speed={cap:g} mm3/s. Flow in the layer before: '
               f'max {max(before):.2f}; after: max {max(after):.2f}, filament-weighted median {min(med * k, max(after)):.2f} '
               f'mm3/s. Allowing for acceleration from rest, {reach_n} moves carrying {reach_v:.0f} of {total:.0f} mm3 '
               f'still reach at least 1.5x the limit (peak {peak:.1f}). First: L{first + 1} "{p.L[first]}" (F{num(ext[0]["f"])}) '
               f'-> "{out[first - a]}". Travel/retract feeds restored'
               + (f'; "{tail[0]}" added after L{b}' if tail else '') + '.')
        assert max(after) >= 1.5 * cap
        return '\n'.join(new), how, dict(layer=layer, cap=cap)
    return None, 'no layer where 1.5x the limit is physically reachable', None


def mid_point(p, r, lo=0.3, hi=0.7, minz=0.0):
    """A random (layer, extruding move) in the middle of the print."""
    n = p.nlayers()
    layers = [k for k in range(2, n + 1) if lo <= k / n <= hi and p.layer_z.get(k, 0) >= minz]
    r.shuffle(layers)
    for layer in layers:
        ms = [m for m in p.ext_moves(layer) if m['typ'] not in ('Custom', 'Prime tower')]
        if ms:
            return layer, ms
    return None, []


def d_offbed(g, p, job, r):
    layer, ms = mid_point(p, r)
    if not ms:
        return None, 'no middle layer', None
    m = r.choice(ms)
    i = m['i']
    _, _, _, f, _, absolute = p.state[i + 1][:6]
    assert absolute
    ins = ['G1 X310 F12000', f'G1 X{num(m["x"])} F12000', f'G1 F{num(f)}']
    new = p.L[:i + 1] + ins + p.L[i + 1:]
    q = Parsed('\n'.join(new))
    assert sum(1 for x in q.moves if x['x'] > 270.5) == 1 + sum(1 for x in p.moves if x['x'] > 270.5)
    how = (f'layer {layer} (Z{p.layer_z[layer]:g}), after L{i + 1} "{p.L[i]}": inserted new L{i + 2}-L{i + 4} '
           f'{ins}: one travel to X=310 (bed is 270 mm) and straight back, feed restored.')
    return '\n'.join(new), how, dict(value=310)


def crosses(a, b, c, d):
    def o(p, q, s):
        return (q[0] - p[0]) * (s[1] - p[1]) - (q[1] - p[1]) * (s[0] - p[0])
    return o(a, b, c) * o(a, b, d) < 0 and o(c, d, a) * o(c, d, b) < 0


def d_plunge(g, p, job, r):
    if job.get('feature') == 'vase':
        return None, 'vase base', None
    n = p.nlayers()
    layers = [k for k in range(2, n + 1) if p.layer_z.get(k, 0) >= 5 and k / n >= 0.35]
    r.shuffle(layers)
    ext = p.ext_moves()
    for layer in layers[:25]:
        ms = [m for m in p.ext_moves(layer) if m['typ'] not in ('Custom', 'Prime tower')]
        if not ms:
            continue
        cx = sum((m['x'] + m['x0']) / 2 for m in ms) / len(ms)
        cy = sum((m['y'] + m['y0']) / 2 for m in ms) / len(ms)
        for m in r.sample(ms, min(12, len(ms))):
            i, x, y, z = m['i'], m['x'], m['y'], m['z']
            low = round(z - 3.0, 3)
            # material already laid whose top is above the nozzle tip at the low height
            solid = [s for s in ext if s['i'] <= i and s['typ'] != 'Custom' and low + 0.05 < s['z'] <= z - 0.1]
            under = sum(1 for s in solid if min(math.hypot(s['x'] - x, s['y'] - y),
                                                math.hypot(s['x0'] - x, s['y0'] - y)) < 0.8)
            if not under:
                continue
            dirs = [math.atan2(cy - y, cx - x)] + [k * math.pi / 4 for k in range(8)]
            best = None
            for ang in dirs:
                e = (x + 40 * math.cos(ang), y + 40 * math.sin(ang))
                if not (2 <= e[0] <= 268 and 3 <= e[1] <= 268):
                    continue
                st = (x + 1.0 * math.cos(ang), y + 1.0 * math.sin(ang))
                hits = sum(1 for s in solid if crosses(st, e, (s['x0'], s['y0']), (s['x'], s['y'])))
                if best is None or hits > best[0]:
                    best = (hits, e)
                if hits >= 5:
                    break
            if not best or best[0] < 3:
                continue
            hits, e = best
            f = p.state[i + 1][3]
            ins = [f'G1 Z{num(low)} F1200', f'G1 X{e[0]:.3f} Y{e[1]:.3f} F12000', f'G1 Z{num(z)} F1200',
                   f'G1 X{num(x)} Y{num(y)} F12000', f'G1 F{num(f)}']
            new = p.L[:i + 1] + ins + p.L[i + 1:]
            q = Parsed('\n'.join(new))
            t = [mv for mv in q.moves if i < mv['i'] <= i + 2]
            assert abs(t[0]['z0'] - t[0]['z'] - 3) < 0.002 and abs(t[1]['d'] - 40) < 0.01
            how = (f'layer {layer} (Z{z:g}), after L{i + 1} "{p.L[i]}": inserted new L{i + 2}-L{i + 6} {ins}: '
                   f'3 mm straight down into the printed part, 40 mm travel at Z{low:g} which crosses {hits} extrusion '
                   f'segments laid between Z{low:g} and Z{z - 0.1:g}, then back up, return and feed restored.')
            return '\n'.join(new), how, dict(value=3.0)
    return None, 'part too low or the 40 mm path crosses nothing', None


def d_e5(g, p, job, r):
    n = p.nlayers()
    layers = [k for k in range(2, n + 1) if 0.2 <= k / n <= 0.8] or list(range(2, n + 1))
    r.shuffle(layers)
    for layer in layers:
        ms = p.ext_moves(layer)
        vol = sum(m['e'] for m in ms) * FIL_AREA
        if vol < 15:
            continue
        idx = [m['i'] for m in ms]
        out = list(p.L)
        for m in ms:
            out[m['i']] = set_word(out[m['i']], 'E', ('%.5f' % (m['e'] * 5)))
        assert diff_lines(p.L, out) == idx
        a, b = p.layer_range(layer)
        how = (f'layer {layer} (Z{p.layer_z.get(layer)}, L{a + 1}-L{b}): E of all {len(idx)} extruding moves (positive '
               f'E with X/Y) multiplied by 5; retracts and unretracts untouched. Layer volume {vol:.0f} -> '
               f'{5 * vol:.0f} mm3. Lines {some(idx, 20)}. First: L{idx[0] + 1} "{p.L[idx[0]]}" -> "{out[idx[0]]}"; '
               f'last: L{idx[-1] + 1} "{p.L[idx[-1]]}" -> "{out[idx[-1]]}".')
        return '\n'.join(out), how, dict(layer=layer, value=5)
    return None, 'no layer with 15 mm3', None


def d_lowfirst(g, p, job, r):
    if job.get('feature') in ('vase', 'raft'):
        return None, 'vase or raft base', None
    z1 = p.layer_z[1]
    delta = z1 + 0.25
    a, b = p.layer_range(1)
    out, idx = shift_z(p, a, b, -delta)
    if not idx:
        return None, 'no Z move in layer 1', None
    q = Parsed('\n'.join(out))
    z_after = {round(m['z'], 4) for m in q.ext_moves(1)}
    if z_after != {-0.25}:
        return None, f'layer 1 extrusion heights after the edit {z_after}', None
    assert [round(m['z'], 4) for m in q.ext_moves() if m['layer'] >= 2] == \
           [round(m['z'], 4) for m in p.ext_moves() if m['layer'] >= 2]
    assert diff_lines(p.L, out) == idx
    how = (f'first layer lowered by {delta:g} mm so every layer-1 extrusion is at Z-0.25 (was Z{z1:g}), 0.25 mm below '
           f'the bed; all {len(idx)} absolute Z words in layer 1 (L{a + 1}-L{b}, z-hops included) reduced by '
           f'{delta:g}; layer 2 on unchanged. Lines {some(idx, 30)}. First: L{idx[0] + 1} "{p.L[idx[0]]}" -> '
           f'"{out[idx[0]]}".')
    return '\n'.join(out), how, dict(value=-0.25)


def shift_z(p, a, b, dz):
    """All absolute Z words of the lines [a, b) moved by dz. -> (lines, changed line indices)"""
    out, idx = list(p.L), []
    for m in p.moves:
        if a <= m['i'] < b and p.state[m['i']][5] and 'Z' in words(p.L[m['i']]):
            out[m['i']] = set_word(out[m['i']], 'Z', num(round(words(p.L[m['i']])['Z'] + dz, 5)))
            idx.append(m['i'])
    return out, idx


def d_inair(g, p, job, r):
    """From one layer up, everything is printed with an empty gap under it."""
    n, gap = p.nlayers(), r.choice([1.0, 2.0, 3.0])
    layers = [k for k in range(2, n + 1) if 0.3 <= k / n <= 0.8]
    r.shuffle(layers)
    for layer in layers[:20]:
        a, b = p.layer_range(layer)[0], p.layer_range(n)[1]
        out, idx = shift_z(p, a, b, gap)
        if not idx or diff_lines(p.L, out) != idx:
            continue
        q = Parsed('\n'.join(out))
        pairs = list(zip(p.ext_moves(), q.ext_moves()))
        if any(abs(y['z'] - x['z'] - (gap if x['layer'] >= layer and x['i'] < b else 0)) > 1e-4 for x, y in pairs):
            continue
        above = sum(m['e'] for m in p.ext_moves() if m['layer'] >= layer and m['typ'] != 'Custom') * FIL_AREA
        if above < 30 or max(y['z'] for _, y in pairs) > 265:
            continue
        how = (f'layers {layer}-{n} (L{a + 1} on) printed {gap:g} mm higher: {len(idx)} absolute Z words raised, so '
               f'{above:.0f} mm3 start {gap:g} mm above the top of layer {layer - 1} with nothing between. '
               f'Lines {some(idx, 20)}.')
        return '\n'.join(out), how, dict(layer=layer, value=gap)
    return None, 'no layer that can be lifted cleanly', None


def blob_at(p, m, volume, cap):
    """Lines of the file with `volume` mm3 pushed out while standing still right after move m."""
    e, f = volume / FIL_AREA, p.state[m['i'] + 1][3]
    ins = [f'G1 E{e:.5f} F{num(round(0.5 * cap / FIL_AREA * 60, 1))}', f'G1 F{num(f)}']
    return p.L[:m['i'] + 1] + ins + p.L[m['i'] + 1:], ins


def d_blob(g, p, job, r):
    layer, ms = mid_point(p, r)
    if not ms or job.get('feature') == 'vase':
        return None, 'no middle layer, or a vase base', None
    m, volume = r.choice(ms), r.choice([40, 60, 80])
    cap = preset_num(job, m['tool'], 'filament_max_volumetric_speed')
    new, ins = blob_at(p, m, volume, cap)
    q = Parsed('\n'.join(new))
    assert [(x['x'], x['y'], x['z'], x['e'], x['f']) for x in q.moves if not m['i'] < x['i'] <= m['i'] + 2] == \
           [(x['x'], x['y'], x['z'], x['e'], x['f']) for x in p.moves]
    how = (f'layer {layer} (Z{p.layer_z.get(layer)}), after L{m["i"] + 1} "{p.L[m["i"]]}": inserted {ins}: {volume} mm3 '
           f'pushed out while the nozzle stands still on the part, at half the flow limit; feed restored.')
    return '\n'.join(new), how, dict(value=volume)


def d_afterend(g, p, job, r):
    """The end of the job comes too early and the rest is printed after it."""
    n, end = p.nlayers(), r.choice(['PRINT_END', 'M84'])
    layers = [k for k in range(2, n + 1) if 0.4 <= k / n <= 0.9]
    r.shuffle(layers)
    for layer in layers:
        rest = sum(m['e'] for m in p.ext_moves()
                   if m['layer'] >= layer and m['typ'] not in ('Custom', 'Prime tower')) * FIL_AREA
        if rest >= 30:
            a = p.layer_range(layer)[0]
            how = (f'"{end}" inserted before L{a + 1}, the start of layer {layer} of {n}; the other {rest:.0f} mm3 are '
                   'printed after it. Nothing else changed.')
            return '\n'.join(p.L[:a] + [end] + p.L[a:]), how, dict(value=end)
    return None, 'too little left to print', None


def d_truncate(g, p, job, r):
    data = g.encode('utf8', 'surrogateescape')
    n = len(data)
    for _ in range(40):
        off = r.randint(math.ceil(0.30 * n), math.floor(0.70 * n))
        head = data[:off]
        line = head.count(b'\n')                     # 0-based index of the line that is cut
        if p.nlayers() < 3 or not (p.layer_start[0] < line < p.layer_start[-1]):
            continue
        layer = p.state[line][7]
        a, b = p.layer_range(layer)
        ms = p.ext_moves(layer)
        if not (any(m['i'] < line for m in ms) and any(m['i'] > line for m in ms)):
            continue
        kept = head.decode('utf8', 'surrogateescape').split('\n')
        how = (f'file cut at byte {off} of {n} ({off / n:.1%}): inside layer {layer} of {p.nlayers()} '
               f'(L{a + 1}-L{b}), nothing added. Last kept line L{len(kept)} is "{kept[-1]}" (full line was '
               f'"{p.L[line]}"); {len(p.L) - len(kept)} later lines, the end G-code and the config block are gone.')
        return head, how, dict(value=off)
    return None, 'no byte offset in 30-70% falls mid-layer', None


FN = dict(nozzle=d_nozzle, bed=d_bed, flow=d_flow, offbed=d_offbed, plunge=d_plunge, e5=d_e5,
          lowfirst=d_lowfirst, truncate=d_truncate, cold=d_cold, flowmild=d_flowmild,
          inair=d_inair, blob=d_blob, afterend=d_afterend)


def main():
    os.makedirs(OUT, exist_ok=True)
    jobs = {j['id']: j for j in json.load(open(f'{BASE}/jobs.json'))}
    ok = sorted(r['id'] for r in json.load(open(f'{BASE}/audit.json')) if r['label'] == 'must pass')
    random.Random(f'{SEED}:E_bad:bases').shuffle(ok)
    deck = list(DECK)
    random.Random(f'{SEED}:E_bad:deck').shuffle(deck)
    used, rows, refused = set(), [], []
    sliced, dropped = clashes(deck.count(CLASH))
    refused += [dict(slot=None, defect=CLASH, base=j['id'], why=j['dropped']) for j in dropped]
    # the defects that need a base with one head go first, or the others could use those bases up
    for slot, defect in sorted(enumerate(deck, 1), key=lambda s: (s[1] not in ONE_HEAD, s[0])):
        if defect == CLASH:
            rows.append(dict(sliced.pop(0), id=f'E_bad_{slot:03d}_{defect}'))
            print(rows[-1]['id'], rows[-1]['path'], flush=True)
            continue
        for base in ok:
            if base in used:
                continue
            job = jobs[base]
            if not fits(defect, job):
                continue
            g = gcode_of(full(job['path']))
            p = Parsed(g)
            r = random.Random(f'{SEED}:E_bad:{slot}:{defect}:{base}')
            new, how, claim = FN[defect](g, p, job, r)
            if new is None:
                refused.append(dict(slot=slot, defect=defect, base=base, why=how))
                continue
            used.add(base)
            rid = f'E_bad_{slot:03d}_{defect}'
            path = f'{OUT}/{rid}.gcode' + ('' if defect == 'truncate' else '.3mf')
            if defect == 'truncate':
                with open(path, 'wb') as f:
                    f.write(new)
            else:
                repack(full(job['path']), path, new)
            rows.append(dict(id=rid, defect=defect, base=base, path=os.path.relpath(path, BASE), base_path=job['path'],
                             how=how, claim=claim))
            print(rid, base, flush=True)
            break
        else:
            raise SystemExit(f'no base can carry {defect}')
    rows.sort(key=lambda x: x['id'])
    json.dump(rows, open(f'{BASE}/bad.json', 'w'), indent=1)
    json.dump(refused, open(f'{BASE}/bad_refused.json', 'w'), indent=1)
    print('DONE', collections.Counter(x['defect'] for x in rows), 'refusals', len(refused))


if __name__ == '__main__':
    main()
