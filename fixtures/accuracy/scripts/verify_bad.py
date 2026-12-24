# SPDX-License-Identifier: MIT OR Apache-2.0
"""Second, separate pass over every planted defect: compare it with its base and measure the defect again.

It has its own line reader and shares no parsing with bad.py or gparse.py, so one parsing mistake cannot
plant a wrong defect and also confirm it. No checker is run. Stops at the first defect that is not as claimed.
"""
import collections, json, math, re, sys
sys.dont_write_bytecode = True
from lib import BASE, full, gcode_of

AREA = math.pi * 0.875 ** 2                                    # 1.75 mm filament, mm2
INSERTED = {'offbed': 3, 'plunge': 5, 'blob': 2, 'afterend': 1}   # new lines in one block, nothing else changed
STOPS = ('PRINT_END', '; EXECUTABLE_BLOCK_END')


def word(line, key):
    m = re.search(rf'\s{key}(-?\d*\.?\d+)', line.split(';')[0])
    return float(m.group(1)) if m else None


def walk(lines):
    """One record per G0-G3 line: end point, start point, feed, filament, tool, layer and feature type."""
    x = y = z = f = 0.0
    tool, layer, typ, absolute, out = 0, 0, '', True, []
    for i, l in enumerate(lines):
        if l.startswith(';LAYER_CHANGE'):
            layer += 1
        elif l.startswith(';TYPE:'):
            typ = l[6:].strip()
        elif re.fullmatch(r'T[0-3]\s*', l):
            tool = int(l[1])
        elif re.match(r'G9[01]\b', l):
            absolute = l[2] == '0'
        elif re.match(r'G[0-3]\s', l):
            at = (x, y, z)
            new = [word(l, k) for k in 'XYZ']
            x, y, z = (old if v is None else v if absolute else old + v for v, old in zip(new, at))
            f = f if word(l, 'F') is None else word(l, 'F')
            e = word(l, 'E') or 0.0
            lays = e > 0 and (new[0] is not None or new[1] is not None)
            out.append(dict(i=i, at=at, x=x, y=y, z=z, f=f, e=e, lays=lays, tool=tool, layer=layer, typ=typ,
                            d=math.dist(at, (x, y, z))))
    return out


def part(moves):
    return [m for m in moves if m['lays'] and m['typ'] not in ('Custom', 'Prime tower')]


def heater(lines, codes, head=None):
    """{line index: S} of the heater commands with S above 0, for one head when `head` is given."""
    out, tool = {}, 0
    for i, l in enumerate(lines):
        if re.fullmatch(r'T[0-3]\s*', l):
            tool = int(l[1])
        elif re.match(rf'M({codes})\s', l) and (word(l, 'S') or 0) > 0:
            t = word(l, 'T')
            if head is None or int(tool if t is None else t) == head:
                out[i] = word(l, 'S')
    return out


def check(r):
    """-> the measured size of the defect. Raises AssertionError when it is not the claimed one."""
    d, claim = r['defect'], r['claim']
    if d == 'impossible_bed_mix':                              # sliced this way, so there is no base to compare with
        b = gcode_of(full(r['path'])).split('\n')
        named = next(l for l in b if l.startswith('; filament_type = ')).split(' = ')[1].strip().split(';')
        first = [m for m in part(walk(b)) if m['layer'] == 1]
        heads = {m['tool'] for m in first}
        on_bed = {named[h] for h in heads}
        assert heads == set(range(len(claim['types']))) and [named[h] for h in sorted(heads)] == claim['types']
        assert 'PETG-CF' in on_bed and on_bed & {'PLA', 'TPU'} and max(m['z'] for m in first) <= 0.6
        assert set(heater(b, '140|190').values()) == {claim['value']}
        return f'{" + ".join(sorted(on_bed))} at {claim["value"]} C'
    A, B = gcode_of(full(r['base_path'])), gcode_of(full(r['path']))
    if d == 'truncate':
        A, B = (t.encode('utf8', 'surrogateescape') for t in (A, B))
        assert A.startswith(B) and len(B) == claim['value'] and 0.29 < len(B) / len(A) < 0.71
        return round(len(B) / len(A), 3)
    a, b = A.split('\n'), B.split('\n')
    grown = len(b) - len(a)
    k = next(i for i in range(len(a)) if a[i] != b[i])

    if d in INSERTED:
        assert grown == INSERTED[d] and b[:k] == a[:k] and b[k + grown:] == a[k:]
        new = b[k:k + grown]
        if d == 'offbed':
            assert max(word(l, 'X') or 0 for l in new) == claim['value'] > 270.5
            return claim['value']
        if d == 'afterend':
            stop = next(i for i in range(k, len(a)) if a[i].startswith(STOPS))
            left = sum(m['e'] for m in part(walk(b[:stop + 1])) if m['i'] > k) * AREA
            assert new == [claim['value']] and left >= 10
            return f'{new[0]} then {left:.0f} mm3'
        before = walk(b[:k])[-1]
        assert before['lays'] and before['typ'] not in ('Custom', 'Prime tower')
        if d == 'plunge':
            t = walk(b[:k + 2])[-1]
            assert abs(before['z'] - t['z'] - claim['value']) < 0.002 and t['z'] > 0 and abs(t['d'] - 40) < 0.01
            return round(t['z'], 2)
        assert all(word(new[0], c) is None for c in 'XYZ') and not re.search(r'\s[XYZE]', new[1])       # blob
        volume = word(new[0], 'E') * AREA
        assert abs(volume - claim['value']) < 0.01 and word(new[1], 'F') == before['f']
        return round(volume, 1)

    assert grown == 0 or (d in ('flow', 'flowmild') and grown == 1)
    if d in ('flow', 'flowmild'):
        P, Q, n = walk(a), walk(b), claim['layer']
        same = [[(m['x'], m['y'], m['z'], m['e'], m['f']) for m in s if m['layer'] != n] for s in (P, Q)]
        path = [[(m['x'], m['y'], m['z'], m['e']) for m in s if m['layer'] == n and m['lays']] for s in (P, Q)]
        assert same[0] == same[1] and path[0] == path[1]
        qs = [(m['e'] * AREA / m['d'] * m['f'] / 60 / claim['cap'], m['e']) for m in Q
              if m['layer'] == n and m['lays'] and m['typ'] != 'Custom' and m['d'] >= 0.01]
        top, floor = max(q for q, _ in qs), 1.5 if d == 'flow' else 1.2
        share = sum(e for q, e in qs if q >= floor) / sum(e for _, e in qs)
        assert top >= floor and share >= 0.25
        assert d == 'flow' or (1.30 <= claim['ratio'] <= 1.45 and top <= claim['ratio'] * 1.001)
        return round(top, 2), round(share, 2)

    changed = [i for i in range(len(a)) if a[i] != b[i]]
    if d in ('nozzle', 'cold'):
        old, new = heater(a, '104|109', claim['head']), heater(b, '104|109', claim['head'])
        assert set(changed) <= set(old) and set(old) == set(new) and max(new.values()) == claim['value']
        assert any(m['tool'] == claim['head'] for m in part(walk(b)))
        if d == 'nozzle':
            assert set(new.values()) == {claim['value']} and claim['value'] == claim['limit'] + 60
        else:
            assert claim['value'] <= claim['limit'] - 40 and max(old.values()) >= claim['limit']
        return claim['value']
    if d == 'bed':
        old, new = heater(a, '140|190'), heater(b, '140|190')
        assert set(changed) == set(old) == set(new) and set(new.values()) == {claim['value']}
        assert claim['value'] >= max(old.values()) + 40
        return claim['value']
    if d == 'e5':
        assert changed == [m['i'] for m in walk(a) if m['lays'] and m['layer'] == claim['layer']]
        assert all(abs(word(b[i], 'E') - 5 * word(a[i], 'E')) < 1e-4 for i in changed)
        return len(changed)

    P, Q = [m for m in walk(a) if m['lays']], [m for m in walk(b) if m['lays']]     # lowfirst, inair
    assert len(P) == len(Q) and all((m['x'], m['y'], m['e']) == (q['x'], q['y'], q['e']) for m, q in zip(P, Q))
    assert all(re.search(r'\sZ', a[i]) for i in changed)
    if d == 'lowfirst':
        assert {round(q['z'], 3) for q in Q if q['layer'] == 1} == {claim['value']}
        assert all(m['z'] == q['z'] for m, q in zip(P, Q) if m['layer'] != 1)
    else:
        assert d == 'inair', f'no check for {d}'
        assert all(abs(q['z'] - m['z'] - (claim['value'] if m['layer'] >= claim['layer'] else 0)) < 1e-3
                   for m, q in zip(P, Q))
    return claim['value']


if __name__ == '__main__':
    with open(f'{BASE}/bad.json') as fh:
        rows = json.load(fh)
    seen = collections.defaultdict(list)
    for row in rows:
        try:
            seen[row['defect']].append(check(row))
        except AssertionError as why:
            raise SystemExit(f'NOT AS CLAIMED: {row["id"]} {why} (line {why.__traceback__.tb_next.tb_lineno})')
    for kind, sizes in seen.items():
        print(kind, len(sizes), sizes)
    print('all', len(rows), 'planted defects confirmed')
