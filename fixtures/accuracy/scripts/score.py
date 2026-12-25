# SPDX-License-Identifier: MIT OR Apache-2.0
"""Measure a sealed set once, or count the published table again.

  score.py <drawplate-binary> <out.json>   measures the set in $ACCURACY_SET
  score.py --recount <table.csv>           needs no print file: counts a saved table

The first exam (seed exam-20261224) was measured with this script. It was edited afterwards for this folder:
paths come from $ACCURACY_SET, ruling 2 applies only to the exam's own seed, --recount was added and the
heading reads RIGHT. Its rulings and the way its answers are scored are unchanged.

Label rulings for the first exam, made BEFORE any measurement (24 Dec, 01:55 EST), recorded so they cannot drift:
  1. The 41 multi-head rows tagged [RAMMING-ONLY] count as "must pass". They are untouched stock slices;
     the only thing over a head's flow limit is the slicer's own stock tool-change ramming on the prime
     tower, at the preset's own ramming flow. Every other set treats an untouched stock slice as healthy.
  2. E_bad_078_bed becomes "unsure" (label checker: a TPU bed at 75 C is inside what other published TPU
     presets use, so it is not an unambiguous defect).
  3. The other 7 "unsure" multi-head rows stay unsure (prime tower leaves the printable area, or an
     ordinary tower line runs over its limit) and are not counted.

Sets with a "kind" column (the second exam on) need no rulings: audit.py and bad.py apply them before the seal.
For those sets
  - the manifest is checked first, so a file changed after the seal stops the measurement;
  - "failed for the right reason" is stricter: an exact code from EXACT, reported as a failure and not as a
    note, that the healthy base file did not already have;
  - "unsure" rows are not counted, but each is printed with its verdict.
"""
import csv, hashlib, json, os, re, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.abspath(os.environ.get('ACCURACY_SET', '.'))
EXAM = os.environ.get('ACCURACY_SEED', 'exam-20261224') == 'exam-20261224'   # ruling 2 names one row of that set
EXPECT = {  # defect kind in the row id -> violation codes that count as "right for the right reason"
    'nozzle': ['TEMPERATURE'], 'bed': ['TEMPERATURE', 'BED'], 'flow': ['VOLUMETRIC', 'FLOW'],
    'offbed': ['BOUND', 'BED', 'RANGE', 'TRAVEL', 'LIMIT', 'ENVELOPE'], 'plunge': ['TRAVEL', 'COLLISION', 'PLUNGE', 'DEPOSITED'],
    'e5': ['VOLUMETRIC', 'FLOW', 'AMOUNT', 'CROSS_SECTION', 'BLOB'], 'lowfirst': ['NOZZLE_ON_BED', 'BED', 'Z'],
    'truncate': ['TRUNCAT', 'INCOMPLETE', 'LAYER', 'END'],
}
EXACT = {  # "kind" column -> the codes that name this defect
    'nozzle': {'EXCESSIVE_TEMPERATURE'}, 'bed': {'EXCESSIVE_TEMPERATURE'}, 'cold': {'COLD_EXTRUSION'},
    'impossible_bed_mix': {'IMPOSSIBLE_BED_WINDOW'},
    'flow': {'VOLUMETRIC_OVERFLOW'}, 'flowmild': {'VOLUMETRIC_OVERFLOW'}, 'e5': {'LAYER_FLOW_EXCESS'},
    'offbed': {'OUT_OF_ENVELOPE'}, 'plunge': {'TRAVEL_THROUGH_DEPOSITED_PART'}, 'lowfirst': {'NOZZLE_ON_BED'},
    'inair': {'PRINTS_IN_AIR'}, 'blob': {'BLOB_ON_PART'}, 'afterend': {'PRINTS_AFTER_JOB_END'},
    'truncate': {'PROGRAM_TRUNCATED'},
}


def rows():
    out = []
    for r in csv.DictReader(open(os.path.join(HERE, 'results.csv'))):
        label = r['label']
        if 'kind' not in r:
            if 'RAMMING-ONLY' in r['how_made']:
                label = 'must pass'
            if EXAM and r['id'] == 'E_bad_078_bed':
                label = 'unsure'
        row = dict(id=r['id'], group=r['group'], label=label, path=r['path'], flags=r['flags'].split() if r['flags'] else [])
        if 'kind' in r:
            row.update(kind=r['kind'], base=r['base'])
        out.append(row)
    return out


def sha(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def check_seal(folder):
    """Every file in the manifest is still the sealed one."""
    with open(os.path.join(folder, 'manifest.sha256')) as f:
        for want, name in (l.rstrip('\n').split('  ', 1) for l in f):
            if sha(os.path.join(folder, name)) != want:
                sys.exit(f'{name} changed after the seal. Nothing was measured.')


def answer(binary, path, flags=()):
    """What the checker says about one file."""
    p = subprocess.run([binary, 'verify', path, *flags], capture_output=True, text=True, timeout=600)
    text = p.stdout + p.stderr
    m = re.search(r'^\[(PASS|FAIL|INCOMPLETE)\]', text, re.M)
    codes = sorted(set(re.findall(r'\[([A-Z][A-Z0-9_]{3,})\]:', text)))
    total = re.search(r'^\s*Violation totals: \{(.*)\}', text, re.M)      # has every code; the list below it stops at 10
    adv = re.search(r'^\s*Advisory totals: \{(.*)\}', text, re.M)
    failures = sorted(set(re.findall(r'"([A-Z][A-Z0-9_]+)"', total.group(1)))) if total else []
    advisories = sorted(set(re.findall(r'"([A-Z][A-Z0-9_]+)"', adv.group(1)))) if adv else []
    codes = sorted(set(codes) | set(failures) | set(advisories))
    return dict(verdict=m.group(1) if m else 'ERROR', exit=p.returncode, codes=codes, failures=failures)


def run(binary, r):
    return dict(r, **answer(binary, os.path.join(HERE, r['path']), r['flags']))


def recount(table):
    out = []
    for r in csv.DictReader(open(table)):
        r['codes'] = r['codes'].split()
        r['failures'] = (r.get('failures') or '').split()
        out.append(r)
    return out


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    if sys.argv[1] == '--recount':
        return report(recount(sys.argv[2]))
    binary, out = os.path.abspath(sys.argv[1]), sys.argv[2]
    if os.path.exists(out):
        sys.exit('refusing to overwrite %s: the exam is measured once' % out)
    todo = rows()
    if 'kind' in todo[0]:
        check_seal(HERE)
        print('seal checked; checker sha256', sha(binary))
    with ThreadPoolExecutor(6) as ex:
        res = list(ex.map(lambda r: run(binary, r), todo))
    json.dump(res, open(out, 'w'), indent=0)
    report(res)


def right_reason(r, by_id):
    if 'kind' not in r:
        kind = r['id'].rsplit('_', 1)[-1]
        return any(any(k in c for k in EXPECT.get(kind, [])) for c in r['codes'])
    base = by_id.get(r['base'])
    fresh = set(r['failures']) - set(base['failures'] if base else [])
    return bool(fresh & EXACT.get(r['kind'], set()))


def report(res):
    counted = [r for r in res if r['label'] in ('must pass', 'must fail')]
    right = [r for r in counted if (r['label'] == 'must pass') == (r['verdict'] == 'PASS') and r['verdict'] in ('PASS', 'FAIL')]
    good = {r['id'] for r in right}
    print('RIGHT: %d/%d = %.2f%%   (unsure, not counted: %d)' % (len(right), len(counted), 100.0 * len(right) / len(counted), len(res) - len(counted)))
    for g in sorted(set(r['group'] for r in counted)):
        rs = [r for r in counted if r['group'] == g]
        print('  %-10s %d/%d' % (g, sum(r['id'] in good for r in rs), len(rs)))
    by_id = {r['id']: r for r in res}
    bad = [r for r in counted if r['label'] == 'must fail' and r['verdict'] == 'FAIL']
    print('  defect files failed for a matching reason: %d/%d' % (sum(right_reason(r, by_id) for r in bad), len(bad)))
    if 'kind' in res[0]:
        for k in sorted({r['kind'] for r in counted if r['label'] == 'must fail'}):
            rs = [r for r in counted if r['kind'] == k and r['label'] == 'must fail']
            print('    %-18s failed %d/%d, for this reason %d' % (
                k, sum(r['id'] in good for r in rs), len(rs), sum(r in bad and right_reason(r, by_id) for r in rs)))
        for r in res:
            if r['label'] == 'unsure':
                print('  UNSURE %s -> %s %s' % (r['id'], r['verdict'], ','.join(r['failures'])[:90]))
    for r in counted:
        if r['id'] not in good:
            print('  WRONG %s [%s] -> %s %s' % (r['id'], r['label'], r['verdict'], ','.join(r['codes'])[:90]))


if __name__ == '__main__':
    main()
