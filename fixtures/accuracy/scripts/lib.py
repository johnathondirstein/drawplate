# SPDX-License-Identifier: MIT OR Apache-2.0
"""Shared code for the sealed exam set. No checker is referenced or run here.

Stock presets are flattened through `inherits` and handed to the installed
Snapmaker Orca CLI. The only setting changed from stock is curr_bed_type
(plus, in E_feature, the one feature named in how_made and, in the guided
E_mixed plates, one shared bed temperature; stacked ones also pin the prime
tower to the head that prints the base slab).

Paths kept in job.json, jobs.json, bad.json and results.csv are relative to the
set, so no folder name from this computer reaches a published file.
"""
import glob, hashlib, json, math, os, random, shutil, subprocess, sys, zipfile
sys.dont_write_bytecode = True
import u1kit
from manifold3d import Manifold, CrossSection

# No default: a forgotten seed would silently draw the first exam again.
SEED = os.environ.get('ACCURACY_SEED')
if not SEED or not os.environ.get('ACCURACY_SET'):
    sys.exit('Set ACCURACY_SEED, and ACCURACY_SET to a new empty folder. See fixtures/accuracy/README.md.')
SMOKE = os.environ.get('ACCURACY_SMOKE') == '1'    # a small rehearsal set: every step, recipe, feature and defect once
BASE = os.path.abspath(os.environ['ACCURACY_SET'])
os.makedirs(BASE, exist_ok=True)
MAX_SET_BYTES = 3.0e9          # the whole set, print files and tables
MIN_FREE_BYTES = 6.0e9         # stop slicing before the disk gets this full
GCODE = 'Metadata/plate_1.gcode'
BED = 'Textured PEI Plate'
BED_KEYS = ('textured_plate_temp', 'textured_plate_temp_initial_layer')
NOZZLES = ['0.4', '0.6']
COL = ['#E02020', '#2060E0', '#20A040', '#F0C000']


def one(v):
    return v[0] if isinstance(v, list) and v else v


def full(rel):
    """Absolute path of a file named relative to the set."""
    return os.path.join(BASE, rel)


def scrub(text):
    """Take this computer's folder names out of a log."""
    return text.replace(BASE, '<set>').replace(os.path.expanduser('~'), '~')


def set_bytes():
    return sum(os.lstat(os.path.join(d, f)).st_size for d, _, fs in os.walk(BASE) for f in fs)


def preset_num(job, head, key):
    """One number from the stock preset of one head (the G-code config block drops heads 2-4), or None."""
    v = one(u1kit.flat('filament', job['filaments'][head]).get(key))
    return None if v in (None, '', 'nil') else float(v)


def repack(src, dst, text):
    """The archive `src` with only its plate G-code (and that file's MD5) replaced."""
    data = text.encode('utf8', 'surrogateescape')
    with zipfile.ZipFile(src) as a, zipfile.ZipFile(dst, 'w', zipfile.ZIP_DEFLATED) as b:
        for n in a.namelist():
            body = a.read(n)
            if n == GCODE:
                body = data
            elif n == GCODE + '.md5':
                body = hashlib.md5(data).hexdigest().upper().encode()
            info = zipfile.ZipInfo(n, (1980, 1, 1, 0, 0, 0))
            info.external_attr = 0o644 << 16
            b.writestr(info, body, zipfile.ZIP_DEFLATED)


def machine_name(noz):
    return f'Snapmaker U1 ({noz} nozzle)'


def filaments(noz):
    """Every Snapmaker and Generic U1 filament preset for this nozzle, sorted."""
    out = []
    for f in sorted(glob.glob(f'{u1kit.PROFILES}/filament/*@U1 {noz} nozzle.json')):
        n = os.path.basename(f)[:-5]
        if not n.startswith(('Snapmaker ', 'Generic ')):
            continue
        d = u1kit.flat('filament', n)
        if d.get('instantiation') == 'true' and machine_name(noz) in d.get('compatible_printers', []):
            out.append(n)
    return out


def processes(noz):
    out = []
    for f in sorted(glob.glob(f'{u1kit.PROFILES}/process/* @Snapmaker U1 ({noz} nozzle).json')):
        n = os.path.basename(f)[:-5]
        d = u1kit.flat('process', n)
        if d.get('instantiation') == 'true':
            out.append(n)
    return out


# ------------------------------------------------------------------ shapes
def _centre(m):
    x0, y0, z0, x1, y1, z1 = m.bounding_box()
    return m.translate((-(x0 + x1) / 2, -(y0 + y1) / 2, -z0))


def _extrude_xz(poly, depth):
    """2-D profile given in (x, z), extruded along Y."""
    return _centre(Manifold.extrude(CrossSection([poly]), depth).rotate((90, 0, 0)))


def draw_shape(name, rng):
    """-> (params dict). Sizes are random between 8 and 120 mm. Every one of the
    12 basic shapes is printable without support."""
    U = lambda a, b: round(rng.uniform(a, b), 1)
    if name == 'box':
        return dict(a=U(8, 120), b=U(8, 120), h=U(8, 120))
    if name == 'cylinder':
        return dict(d=U(8, 120), h=U(8, 120))
    if name == 'sphere':
        return dict(d=U(8, 120))
    if name == 'cone':
        return dict(d=U(8, 120), h=U(8, 120))
    if name == 'arch':
        return dict(w=U(20, 120), h=U(12, 120), depth=U(8, 40))
    if name == 'comb':
        return dict(length=U(20, 120), width=U(8, 60), t=U(1.6, 3.0), gap=U(3, 8), h=U(8, 80))
    if name == 'tube':
        d = U(10, 120)
        return dict(d=d, wall=U(1.6, min(5.0, d / 4)), h=U(8, 120))
    if name == 'pyramid':
        n = rng.randint(3, 6)
        return dict(base=U(20, 120), steps=n, step_h=U(2, min(20.0, 120 / n)))
    if name == 'holeplate':
        return dict(a=U(20, 120), b=U(20, 120), t=U(3, 12), d=U(4, 10))
    if name == 'pin':
        d = U(8, 14)
        return dict(d=d, h=U(30, min(120.0, 10 * d)))
    if name == 'sheet':
        return dict(a=U(60, 120), b=U(60, 120), t=U(1.2, 2.4))
    if name == 'lbracket':
        return dict(length=U(20, 120), width=U(8, 60), h=U(20, 120), t=U(3, 8))
    # ---- only used by E_feature "supports" (these have a real overhang)
    if name == 'cantilever':
        return dict(post=U(8, 20), arm=U(15, 60), width=U(8, 30), h=U(15, 60))
    if name == 'mushroom':
        d = U(8, 20)
        return dict(d=d, cap=round(d + U(16, 60), 1), h=U(10, 60), cap_t=U(3, 8))
    if name == 'frustum':                                  # only used by vase mode
        d = U(20, 100)
        return dict(d=d, top=round(d * rng.uniform(0.6, 1.0), 1), h=U(15, 100))
    raise ValueError(name)


SHAPES = ['box', 'cylinder', 'sphere', 'cone', 'arch', 'comb', 'tube', 'pyramid',
          'holeplate', 'pin', 'sheet', 'lbracket']


def build_shape(name, p):
    if name == 'box':
        return _centre(Manifold.cube((p['a'], p['b'], p['h'])))
    if name == 'cylinder':
        return _centre(Manifold.cylinder(p['h'], p['d'] / 2, p['d'] / 2, 96))
    if name == 'sphere':                       # bottom cut where the overhang is 45 degrees
        r = p['d'] / 2
        k = r * math.sin(math.radians(45))
        s = Manifold.sphere(r, 96) ^ Manifold.cube((3 * r, 3 * r, r + k)).translate((-1.5 * r, -1.5 * r, -k))
        return _centre(s)
    if name == 'cone':
        return _centre(Manifold.cylinder(p['h'], p['d'] / 2, 0.01, 96))
    if name == 'arch':                         # opening with a 45 degree pointed roof
        w, h = p['w'], p['h']
        leg = max(4.0, 0.15 * w)
        ow = min(w - 2 * leg, 2 * (h - 4.0))
        h0 = 0.7 * max(0.0, h - 3.0 - ow / 2)
        x0, x1 = (w - ow) / 2, (w + ow) / 2
        return _extrude_xz([(0, 0), (x0, 0), (x0, h0), (w / 2, h0 + ow / 2), (x1, h0),
                            (x1, 0), (w, 0), (w, h), (0, h)], p['depth'])
    if name == 'comb':
        m = Manifold.cube((p['length'], p['width'], 2.0))
        x = 0.0
        while x + p['t'] <= p['length'] + 1e-9:
            m += Manifold.cube((p['t'], p['width'], p['h'])).translate((x, 0, 0))
            x += p['t'] + p['gap']
        return _centre(m)
    if name == 'tube':
        r = p['d'] / 2
        return _centre(Manifold.cylinder(p['h'], r, r, 96) -
                       Manifold.cylinder(p['h'], r - p['wall'], r - p['wall'], 96))
    if name == 'pyramid':
        m, n = None, p['steps']
        for i in range(n):
            s = p['base'] * (1 - i / (n + 0.5))
            c = Manifold.cube((s, s, p['step_h'])).translate((-s / 2, -s / 2, i * p['step_h']))
            m = c if m is None else m + c
        return _centre(m)
    if name == 'holeplate':
        a, b, t, d = p['a'], p['b'], p['t'], p['d']
        m = Manifold.cube((a, b, t))
        pitch = d + 5
        nx, ny = max(1, int((a - 4) // pitch)), max(1, int((b - 4) // pitch))
        for i in range(nx):
            for j in range(ny):
                m -= Manifold.cylinder(t, d / 2, d / 2, 48).translate(
                    (a / 2 + (i - (nx - 1) / 2) * pitch, b / 2 + (j - (ny - 1) / 2) * pitch, 0))
        return _centre(m)
    if name == 'pin':
        return _centre(Manifold.cylinder(p['h'], p['d'] / 2, p['d'] / 2, 64))
    if name == 'sheet':
        return _centre(Manifold.cube((p['a'], p['b'], p['t'])))
    if name == 'lbracket':
        return _centre(Manifold.cube((p['length'], p['width'], p['t'])) +
                       Manifold.cube((p['t'], p['width'], p['h'])))
    if name == 'cantilever':
        post, arm, wid, h = p['post'], p['arm'], p['width'], p['h']
        return _centre(Manifold.cube((post, wid, h)) +
                       Manifold.cube((post + arm, wid, 4.0)).translate((0, 0, h - 4.0)))
    if name == 'mushroom':
        return _centre(Manifold.cylinder(p['h'], p['d'] / 2, p['d'] / 2, 64) +
                       Manifold.cylinder(p['cap_t'], p['cap'] / 2, p['cap'] / 2, 96).translate((0, 0, p['h'])))
    if name == 'frustum':
        return _centre(Manifold.cylinder(p['h'], p['d'] / 2, p['top'] / 2, 96))
    raise ValueError(name)


def write_stl(path, m):
    v, t = u1kit.mesh_arrays(m)
    with open(path, 'w') as f:
        f.write('solid c\n')
        for tri in t:
            f.write('facet normal 0 0 0\nouter loop\n' +
                    ''.join('vertex %f %f %f\n' % v[i] for i in tri) + 'endloop\nendfacet\n')
        f.write('endsolid c\n')


# ------------------------------------------------------------------ slicing
def preset_json(wd, kind, name, fname, extra=None):
    d = u1kit.flat(kind, name)
    d.update(name=name, type=kind, instantiation='true')
    d['from'] = 'system'
    if kind == 'process':
        d['curr_bed_type'] = BED
    d.update(extra or {})
    p = f'{wd}/{fname}.json'
    with open(p, 'w') as f:
        json.dump(d, f)
    return p


def slice_job(job, datadir):
    """Slice one planned job in job['dir']. Returns True when a .gcode.3mf came out.
    Everything but the archive and the log is deleted again."""
    wd = full(job['dir'])
    os.makedirs(wd, exist_ok=True)
    noz = job['noz']
    mp = preset_json(wd, 'machine', machine_name(noz), 'machine')
    pp = preset_json(wd, 'process', job['process'], 'process', job.get('overrides'))
    names = list(job['filaments']) + [job['filaments'][0]] * (4 - len(job['filaments']))
    if len(job['filaments']) > 1:
        bed = {k: [str(job['shared_bed'])] for k in BED_KEYS} if job.get('shared_bed') else {}
        fps = [preset_json(wd, 'filament', names[k], f'filament{k + 1}',
                           {'filament_colour': [COL[k]], 'default_filament_colour': [COL[k]], **bed}) for k in range(4)]
        total = sum(b[0] for b in job['blocks']) + 3 * (len(job['blocks']) - 1)
        x, parts, slab = -total / 2, [], job.get('slab', 0)
        if slab:                               # head 1 prints a slab, the other heads print on top of it
            deep = max(b[1] for b in job['blocks'])
            parts.append(dict(name='p1', mesh=Manifold.cube((total, deep, slab)).translate((x, -deep / 2, 0)), extruder=1))
        for k, (w, d, h) in enumerate(job['blocks'], len(parts) + 1):
            parts.append(dict(name=f'p{k}', mesh=Manifold.cube((w, d, h)).translate((x, -d / 2, slab)), extruder=k))
            x += w + 3
        assert len(parts) == len(job['filaments'])
        ps, _, _ = u1kit.project_settings(names, COL, {'curr_bed_type': BED, **(job.get('overrides') or {})},
                                          {k: v * 4 for k, v in bed.items()},
                                          process=job['process'], machine=machine_name(noz))
        inp = f'{wd}/in.3mf'
        u1kit.write_3mf(inp, parts, ps)
    else:
        fp = preset_json(wd, 'filament', names[0], 'filament')
        fps = [fp] * 4
        inp = f'{wd}/{job["shape"]}.stl'
        write_stl(inp, build_shape(job['shape'], job['params']))
    out = f'{wd}/out.gcode.3mf'
    if os.path.exists(out):
        os.remove(out)
    os.makedirs(datadir, exist_ok=True)
    cmd = [u1kit.ORCA, '--datadir', datadir, '--load-settings', f'{mp};{pp}',
           '--load-filaments', ';'.join(fps), '--curr-bed-type', BED, '--slice', '0',
           '--arrange', '1', '--outputdir', wd, '--export-3mf', 'out.gcode.3mf', inp]
    try:
        r = subprocess.run(cmd, cwd=wd, capture_output=True, text=True, errors='replace', timeout=900)
        rc, log = r.returncode, r.stdout + r.stderr
    except subprocess.TimeoutExpired:
        rc, log = -9, 'TIMEOUT'
    with open(f'{wd}/slice.log', 'w') as f:
        f.write(scrub(' '.join(cmd) + f'\nrc={rc}\n' + log))
    job['rc'] = rc
    ok = False
    if rc == 0 and os.path.exists(out):
        try:
            with zipfile.ZipFile(out) as z:
                ok = z.getinfo(GCODE).file_size > 0
        except (KeyError, zipfile.BadZipFile):
            pass
    keep = {'slice.log', 'job.json'} | ({'out.gcode.3mf'} if ok else set())
    for n in os.listdir(wd):                   # the archive already holds the G-code
        if n not in keep and os.path.isfile(f'{wd}/{n}'):
            os.remove(f'{wd}/{n}')
    return ok


def gcode_of(path):
    """Text of a .gcode or .gcode.3mf file (bytes preserved through surrogateescape)."""
    if path.endswith('.3mf'):
        with zipfile.ZipFile(path) as z:
            return z.read(GCODE).decode('utf8', 'surrogateescape')
    with open(path, 'rb') as f:
        return f.read().decode('utf8', 'surrogateescape')
