# SPDX-License-Identifier: MIT OR Apache-2.0
"""u1kit - tiny helper for building Snapmaker U1 multi-material project files.

Written from scratch. No slicer code or preset is copied: the installed Snapmaker
Orca is only *run* (CLI) and its installed profile JSON is only *read at run time*.
Name both on your own computer first:

    SNAPMAKER_ORCA           the slicer program
    SNAPMAKER_ORCA_PROFILES  its folder of Snapmaker presets (holds filament, machine and process)
"""
import json, os, sys, zipfile

ORCA = os.environ.get('SNAPMAKER_ORCA')
PROFILES = os.environ.get('SNAPMAKER_ORCA_PROFILES')
if not ORCA or not PROFILES:
    sys.exit('Set SNAPMAKER_ORCA and SNAPMAKER_ORCA_PROFILES first. See fixtures/accuracy/README.md.')
MACHINE = 'Snapmaker U1 (0.4 nozzle)'
PROCESS = '0.20mm Standard @Snapmaker U1 (0.4 nozzle)'

# keys that describe a preset file rather than a print setting
_META = {'name', 'type', 'from', 'setting_id', 'instantiation', 'filament_id', 'inherits',
         'compatible_printers', 'compatible_prints', 'compatible_printers_condition',
         'compatible_prints_condition', 'description', 'base_id', 'version'}


def flat(kind, name):
    """Resolve a system preset and everything it inherits into one dict."""
    chain = []
    while name:
        with open(f'{PROFILES}/{kind}/{name}.json', encoding='utf-8-sig') as f:
            d = json.load(f)
        chain.insert(0, d)
        name = d.get('inherits')
    out = {}
    for d in chain:
        out.update(d)
    out.pop('inherits', None)
    return out


def project_settings(filaments, colours, process_overrides=None, filament_overrides=None,
                     process=PROCESS, machine=MACHINE):
    """Build Metadata/project_settings.config for four toolheads.

    filaments: 4 filament preset names (toolhead 1..4)
    colours:   4 '#RRGGBB' strings
    filament_overrides: {key: value-or-list-of-4} applied after the presets
    """
    assert len(filaments) == 4 and len(colours) == 4
    mach = flat('machine', machine)
    proc = flat('process', process)
    fils = [flat('filament', f) for f in filaments]
    ps = {}
    ps.update(mach)
    ps.update(proc)
    keys = set()
    for f in fils:
        keys |= set(f)
    for k in sorted(keys - _META):
        vals = []
        for f in fils:
            v = f.get(k)
            if v is None:
                v = next((g[k] for g in fils if k in g), '')
            vals.append(v)
        if isinstance(vals[0], list):
            ps[k] = [(v[0] if isinstance(v, list) and v else (v if not isinstance(v, list) else '')) for v in vals]
        else:
            ps[k] = vals[0]
    for k, v in (filament_overrides or {}).items():
        ps[k] = list(v) if isinstance(v, (list, tuple)) else [v] * 4
    ps.update(process_overrides or {})
    ps.update({
        'filament_colour': list(colours),
        'filament_settings_id': list(filaments),
        'filament_ids': [f.get('filament_id', '') for f in fils],
        'printer_settings_id': machine,
        'print_settings_id': process,
        'from': 'project',
        'name': 'project_settings',
        'version': '2.4.3.0',
    })
    for k in ('type', 'instantiation', 'setting_id', 'inherits'):
        ps.pop(k, None)
    # Tell the Orca app which values differ from its stock presets. Without this
    # list the app reloads the stock preset by name and silently drops every
    # override (measured: flow caps, bed heat and first-layer width all reverted).
    # Order: process, toolhead 1..4, printer.
    pdiff = ';'.join(sorted(k for k, v in (process_overrides or {}).items()
                            if proc.get(k) != v and mach.get(k) != v))
    fdiff = []
    for i, f in enumerate(fils):
        ks = []
        for k, v in (filament_overrides or {}).items():
            want = (list(v)[i] if isinstance(v, (list, tuple)) else v)
            have = f.get(k)
            have = have[0] if isinstance(have, list) and have else have
            if str(have) != str(want):
                ks.append(k)
        fdiff.append(';'.join(sorted(ks)))
    ps['different_settings_to_system'] = [pdiff] + fdiff + ['']
    ps['inherits_group'] = [''] * 6
    return ps, mach, proc


def mesh_arrays(m):
    """Accept a manifold3d.Manifold or a (verts, tris) pair."""
    if hasattr(m, 'to_mesh'):
        mesh = m.to_mesh()
        v = [tuple(float(c) for c in row[:3]) for row in mesh.vert_properties]
        t = [tuple(int(i) for i in row) for row in mesh.tri_verts]
        return v, t
    return m


def write_3mf(path, parts, settings, place=(135.0, 135.0), object_name='part'):
    """parts: list of dict(name, mesh, extruder, [subtype], [settings dict])

    All parts share one object so their touching faces stay exactly where the
    generator put them. Geometry is written in generator coordinates and the
    whole object is translated by `place` onto the 270 mm bed.
    """
    objs, comps, cfg = [], [], []
    for n, p in enumerate(parts, 1):
        v, t = mesh_arrays(p['mesh'])
        vx = ''.join('<vertex x="%.5f" y="%.5f" z="%.5f"/>' % c for c in v)
        tx = ''.join('<triangle v1="%d" v2="%d" v3="%d"/>' % c for c in t)
        objs.append(f'<object id="{n}" type="model"><mesh><vertices>{vx}</vertices>'
                    f'<triangles>{tx}</triangles></mesh></object>')
        comps.append(f'<component objectid="{n}"/>')
        extra = ''.join(f'<metadata key="{k}" value="{val}"/>' for k, val in (p.get('settings') or {}).items())
        cfg.append(f'<part id="{n}" subtype="{p.get("subtype", "normal_part")}">'
                   f'<metadata key="name" value="{p["name"]}"/>'
                   f'<metadata key="extruder" value="{p["extruder"]}"/>{extra}</part>')
    top = len(parts) + 1
    model = ('<?xml version="1.0" encoding="UTF-8"?>'
             '<model unit="millimeter" xml:lang="en-US" '
             'xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" '
             'xmlns:BambuStudio="http://schemas.bambulab.com/package/2021">'
             '<metadata name="Application">BambuStudio-2.0.0</metadata>'
             '<metadata name="BambuStudio:3mfVersion">1</metadata>'
             f'<resources>{"".join(objs)}<object id="{top}" type="model"><components>{"".join(comps)}'
             f'</components></object></resources><build><item objectid="{top}" '
             f'transform="1 0 0 0 1 0 0 0 1 {place[0]} {place[1]} 0"/></build></model>')
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml',
                   '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/'
                   'package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.'
                   'openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType='
                   '"application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels',
                   '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.'
                   'org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel-1" '
                   'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model', model)
        z.writestr('Metadata/project_settings.config', json.dumps(settings, indent=1))
        z.writestr('Metadata/model_settings.config',
                   f'<?xml version="1.0" encoding="UTF-8"?><config><object id="{top}">'
                   f'<metadata key="name" value="{object_name}"/><metadata key="extruder" value="1"/>'
                   f'{"".join(cfg)}</object></config>')
