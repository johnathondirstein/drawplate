# SPDX-License-Identifier: MIT OR Apache-2.0
"""Small independent G-code reader used only to check labels (not the checker)."""
import math, re, sys
sys.dont_write_bytecode = True

WORD = re.compile(r'([XYZEFSIJPRT])(-?\d*\.?\d+)')
MOTION = re.compile(r'G[0-3](?= |$)')
FIL_AREA = math.pi * (1.75 / 2) ** 2


def words(l):
    return {k: float(v) for k, v in WORD.findall(l.split(';')[0])}


class Parsed:
    """lines, plus the machine state for every line and a list of motion records."""

    def __init__(self, text):
        self.L = text.split('\n')
        self.cfg = {}
        x = y = z = 0.0
        f, tool, absolute, typ, layer, accel = 1500.0, None, True, '', 0, 10000.0
        e_rel = False
        self.moves = []               # one record per motion line
        self.state = []               # (x, y, z, f, tool, absolute, typ, layer) BEFORE the line
        self.layer_start = []         # line index of each ;LAYER_CHANGE
        self.layer_z = {}
        for i, l in enumerate(self.L):
            self.state.append((x, y, z, f, tool, absolute, typ, layer))
            m = MOTION.match(l)
            if m:
                w = words(l)
                f = w.get('F', f)
                if absolute:
                    nx, ny, nz = w.get('X', x), w.get('Y', y), w.get('Z', z)
                else:
                    nx, ny, nz = x + w.get('X', 0), y + w.get('Y', 0), z + w.get('Z', 0)
                e = w.get('E', 0.0)
                xy = 'X' in w or 'Y' in w
                if m.group(0) in ('G2', 'G3'):
                    cx, cy = x + w.get('I', 0), y + w.get('J', 0)
                    r = math.hypot(x - cx, y - cy)
                    a = math.atan2(ny - cy, nx - cx) - math.atan2(y - cy, x - cx)
                    if m.group(0) == 'G2':
                        a = -a
                    a %= 2 * math.pi
                    d = r * (a or 2 * math.pi)
                else:
                    d = math.hypot(nx - x, ny - y)
                self.moves.append(dict(i=i, cmd=m.group(0), x0=x, y0=y, z0=z, x=nx, y=ny, z=nz,
                                       d=math.hypot(d, nz - z), e=e, f=f, tool=tool, typ=typ, layer=layer,
                                       accel=accel, ext=e > 0 and xy))
                x, y, z = nx, ny, nz
            elif l.startswith(';'):
                if l.startswith(';TYPE:'):
                    typ = l[6:].strip()
                elif l.startswith(';LAYER_CHANGE'):
                    layer += 1
                    self.layer_start.append(i)
                elif l.startswith(';Z:') and layer not in self.layer_z:
                    self.layer_z[layer] = float(l[3:])
                elif l.startswith('; ') and ' = ' in l:
                    k, v = l[2:].split(' = ', 1)
                    self.cfg[k] = v
            elif re.fullmatch(r'T[0-3]', l.strip()):
                tool = int(l.strip()[1])
            elif l.startswith('G90'):
                absolute = True
            elif l.startswith('G91'):
                absolute = False
            elif l.startswith('M83'):
                e_rel = True
            elif l.startswith('M82'):
                e_rel = False
            elif l.startswith('SET_VELOCITY_LIMIT'):
                a = re.search(r'ACCEL=(\d+)', l)
                if a:
                    accel = float(a.group(1))
        self.e_rel = e_rel
        self.first_tool = next((int(l.strip()[1]) for l in self.L if re.fullmatch(r'T[0-3]', l.strip())), 0)

    def nlayers(self):
        return len(self.layer_start)

    def layer_range(self, layer):
        """[start, end) line indices of print layer `layer` (1-based)."""
        a = self.layer_start[layer - 1]
        if layer < len(self.layer_start):
            return a, self.layer_start[layer]
        end = next((i for i in range(a, len(self.L)) if self.L[i].startswith('; EXECUTABLE_BLOCK_END')
                    or self.L[i].startswith('PRINT_END')), len(self.L))
        return a, end

    def ext_moves(self, layer=None):
        return [m for m in self.moves if m['ext'] and (layer is None or m['layer'] == layer)]

    def nozzle_lines(self, head):
        """line indices of M104/M109 with S>0 that address `head`."""
        out = []
        for i, l in enumerate(self.L):
            if re.match(r'M10[49](?= )', l):
                w = words(l)
                t = w.get('T', self.state[i][4] if self.state[i][4] is not None else self.first_tool)
                if int(t) == head and w.get('S', 0) > 0:
                    out.append(i)
        return out

    def bed_lines(self):
        return [i for i, l in enumerate(self.L) if re.match(r'M1[49]0(?= )', l) and words(l).get('S', 0) > 0]


def flow_low(m):
    """Lower bound of a move's volumetric flow (mm3/s), allowing for printed rounding."""
    e, d = m['e'] - 0.000005, m['d'] + 0.0015
    return max(0.0, e * FIL_AREA / d * m['f'] / 60.0)


def flow(m):
    return m['e'] * FIL_AREA / m['d'] * m['f'] / 60.0
