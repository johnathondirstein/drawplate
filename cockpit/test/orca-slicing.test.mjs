// P1-08 / P1-09: U1 profile resolution, the effective-settings audit, prime tower placement,
// opening a checked output by reference, and cancelling a slice.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../engine-runner.mjs';
import { CHECKED_TTL_MS, createOrcaBridge, defaultExecFileAsync } from '../orca-bridge.mjs';
import {
  HEATED_CORE,
  TOWER_AREA,
  auditEffectiveSettings,
  coreOverflow,
  findTowerSpot,
  flattenProfile,
  moveTowers,
  projectSettings,
  readSlicedPlate,
  readZip,
  replaceZipEntry,
  resolveSliceProfiles,
  SETTINGS_ENTRY,
} from '../orca-slicing.mjs';
import { createCockpitServer } from '../server.mjs';
import { fakeOrca, fakeProfiles, projectArchive, zipOf } from './orca-fixture.mjs';

const PROJECT = {
  nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'],
  filament_type: ['PLA', 'PETG', 'PLA', 'TPU'],
  prime_tower_brim_width: '8',
};

function makeBridge(t, { orca = {}, verified = {}, ...options } = {}) {
  const handoffDir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-handoff-'));
  t.after(() => fs.rmSync(handoffDir, { recursive: true, force: true }));
  const profiles = fakeProfiles(t);
  const calls = [];
  const bridge = createOrcaBridge({
    handoffDir,
    platform: 'linux',
    discoverFn: () => ({ available: true, binaryPath: '/opt/orca', appBundlePath: null }),
    pairFn: () => ({ paired: true }),
    profilesDirFn: () => profiles,
    runEngine: async (action, payload) => {
      if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
      return { result: { verdict: 'PASS', output3mf: Buffer.from('checked'), ...verified } };
    },
    execFileFn: fakeOrca({ calls, ...orca }),
    launchFn: async () => {},
    ...options,
  });
  t.after(() => bridge.close());
  return { bridge, calls, profiles, handoffDir };
}

test('P1-08: profiles are flattened along their inheritance chain, the child winning', (t) => {
  const dir = fakeProfiles(t);
  const before = fs.readFileSync(path.join(dir, 'machine', 'Snapmaker U1 (0.6 nozzle).json'), 'utf8');
  const { machine, process } = resolveSliceProfiles(dir, 0.6, { prime_tower_brim_width: '8', unrelated: 'x' });
  assert.equal(machine.name, 'Snapmaker U1 (0.6 nozzle)');
  assert.equal(machine.inherits, undefined);
  assert.equal(machine.change_filament_gcode, 'T[next]');
  assert.equal(process.name, '0.24mm Standard @Snapmaker U1 (0.6 nozzle)');
  assert.deepEqual([process.layer_height, process.prime_tower_brim_width, process.unrelated], ['0.24', '8', undefined]);
  assert.equal(resolveSliceProfiles(dir, 0.4).process.name, '0.20mm Standard @Snapmaker U1 (0.4 nozzle)');
  assert.equal(fs.readFileSync(path.join(dir, 'machine', 'Snapmaker U1 (0.6 nozzle).json'), 'utf8'), before);
  assert.throws(() => flattenProfile(path.join(dir, 'machine'), '../process/fdm_process_U1_common'), { code: 'SLICE_PROFILES_INCOMPLETE' });
  assert.throws(() => resolveSliceProfiles(null, 0.6), { code: 'SLICE_PROFILES_NOT_FOUND' });
});

test('P1-08: the slice loads both U1 profiles for the project nozzle and audits what came out', async (t) => {
  const { bridge, calls } = makeBridge(t);
  const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  const { args, machine, process } = calls[0];
  assert.deepEqual([args[0], args[2]], ['--datadir', '--load-settings']);
  assert.deepEqual([machine.name, process.name], ['Snapmaker U1 (0.6 nozzle)', '0.24mm Standard @Snapmaker U1 (0.6 nozzle)']);
  assert.equal(args[args.indexOf('--prime-tower-brim-width') + 1], '8');
  assert.equal(args[args.indexOf('--arrange') + 1], '0');
  assert.equal(out.verdict, 'PASS');
  assert.equal(out.effectiveSettingsAudit.ok, true);
  assert.deepEqual(out.effectiveSettingsAudit.profiles, { machine: machine.name, process: process.name });
  assert.deepEqual(
    out.effectiveSettingsAudit.checks.map((c) => c.id),
    [
      'printableArea',
      'nozzleDiameter',
      'heatingBeforeExtrusion',
      'currBedType',
      'layerHeight',
      'firstLayerHeight',
      'enablePrimeTower',
      'supportTopZDistance',
      'filamentMapping',
    ]
  );
});

const PRINT_REQUESTS = [
  ['supportInterfaceSpeed', 'support_interface_speed', '45', '80'],
  ['supportInterfaceTopLayers', 'support_interface_top_layers', '0', '2'],
  ['supportInterfaceBottomLayers', 'support_interface_bottom_layers', '-1', '2'],
  ['topShellLayers', 'top_shell_layers', '9', '3'],
  ['supportInterfacePattern', 'support_interface_pattern', 'rectilinear_interlaced', 'auto'],
  ['supportInterfaceLoopPattern', 'support_interface_loop_pattern', '1', '0'],
  ['supportAngle', 'support_angle', '45', '0'],
  ['supportInterfaceSpacing', 'support_interface_spacing', '0', '0.5'],
  ['supportBottomInterfaceSpacing', 'support_bottom_interface_spacing', '0.35', '0.5'],
  ['supportTopZDistance', 'support_top_z_distance', '0', '0.2'],
  ['supportBottomZDistance', 'support_bottom_z_distance', '0.3', '0.2'],
  ['printSequence', 'print_sequence', 'by object', 'by layer'],
];
const printSettings = Object.fromEntries(PRINT_REQUESTS.map(([, key, request]) => [key, request]));

test('explicit print settings survive the U1 profile and a second slice after the tower moves', async (t) => {
  const { bridge, calls } = makeBridge(t, { orca: { tower: [30, 30] } });
  const bytes = projectArchive({ ...PROJECT, ...printSettings, wipe_tower_x: ['10'], wipe_tower_y: ['240'] });
  const result = await bridge.sliceVerify({ bytes });
  assert.equal(calls.length, 2);
  assert.equal(result.verdict, 'PASS');
  for (const [id, key, request] of PRINT_REQUESTS) {
    for (const call of calls) assert.equal(call.process[key], request, key);
    const check = result.effectiveSettingsAudit.checks.find((c) => c.id === id);
    assert.deepEqual(check, { id, plate: 1, requested: request, effective: request, critical: true, ok: true });
  }
});

test('preserves decimal speed, zero layer counts and inherited defaults without inventing a request', async (t) => {
  const { bridge, calls } = makeBridge(t, { orca: { effective: { support_interface_speed: '37.500' } } });
  const settings = { support_interface_speed: [37.5], support_interface_bottom_layers: 0, top_shell_layers: '0' };
  const out = await bridge.sliceVerify({ bytes: projectArchive({ ...PROJECT, ...settings }), nozzleMm: 0.4 });
  assert.equal(out.verdict, 'PASS');
  const { process } = calls[0];
  assert.deepEqual(PRINT_REQUESTS.map(([, key]) => process[key]), [
    '37.5', '2', '0', '0', 'auto', '0', '0', '0.5', '0.5', '0.2', '0.2', 'by layer',
  ]);
  assert.equal(out.effectiveSettingsAudit.checks.some((c) => c.id === 'supportInterfaceTopLayers'), false);
  const imported = await bridge.sliceVerify({
    bytes: projectArchive({ ...PROJECT, support_interface_speed: ['37.50', 37.5] }),
  });
  assert.equal(calls[1].process.support_interface_speed, '37.5');
  assert.equal(imported.verdict, 'PASS');
  const profiles = fakeProfiles(t);
  for (const pattern of ['auto', 'rectilinear', 'rectilinear_interlaced', 'grid', 'concentric']) {
    const input = { support_interface_pattern: pattern, support_angle: '37.5' };
    assert.deepEqual(resolveSliceProfiles(profiles, 0.6, input).asked, input);
  }
  const defaults = resolveSliceProfiles(profiles, 0.6);
  for (const [, key, , inherited] of PRINT_REQUESTS) {
    assert.equal(defaults.process[key], inherited);
    assert.equal(defaults.asked[key], undefined);
  }
});

test('rejects malformed print settings and unknown interface patterns before launching the slicer', async (t) => {
  const { bridge, calls } = makeBridge(t);
  for (const [, key] of PRINT_REQUESTS) {
    const bad = [true, {}, [['2']], ['2', '3'], '2;3', '2e2', '0x10', '2\nG1 X42', '2147483648'];
    if (key === 'support_interface_speed') {
      bad.push('0', '-1', '0.99', '35%', '45 mm/s', '500.01', ['45', '70'], ['45', '45%'], ['45', ''], ['45', null]);
    } else if (key === 'support_interface_pattern') bad.push('unknown_pattern', 'honeycomb', 'zig-zag', 'lines', 'auto,grid', ['auto', 'auto']);
    else if (key === 'support_interface_loop_pattern') bad.push('2', '-1', 'yes');
    else if (key === 'print_sequence') bad.push('sequential', 'by layer\nG1 X42', ['by object', 'by layer']);
    else if (key === 'support_angle') bad.push('-1', '359.01', '360');
    else if (key.endsWith('_layers')) bad.push('1.5', key === 'support_interface_bottom_layers' ? '-2' : '-1');
    else bad.push('-2', '1 mm', '35%');
    for (const value of bad) {
      const bytes = projectArchive({ ...PROJECT, [key]: value });
      await assert.rejects(bridge.sliceVerify({ bytes }), { statusCode: 422, code: 'INVALID_PRINT_SETTING' }, key);
    }
  }
  assert.equal(calls.length, 0);
});

test('a changed, unreadable or missing explicit print setting withholds the file and its reference', async (t) => {
  const bytes = projectArchive({ ...PROJECT, ...printSettings });
  for (const [id, key, requested, inherited] of PRINT_REQUESTS) {
    for (const effective of [inherited, undefined, '', '0x' + Number(requested).toString(16)]) {
      const { bridge } = makeBridge(t, { orca: { effective: { [key]: effective } } });
      const out = await bridge.sliceVerify({ bytes });
      assert.deepEqual(out.effectiveSettingsAudit.blocking, [id]);
      assert.deepEqual([out.verdict, out.output3mfBase64, out.checkedRefId], ['INCOMPLETE', null, null]);
      const check = out.effectiveSettingsAudit.checks.find((c) => c.id === id);
      assert.deepEqual([check.requested, check.effective, check.critical], [requested, effective ?? null, true]);
    }
  }
});

test('each plate is checked against the original request even when the merged process already drifted', (t) => {
  const profiles = resolveSliceProfiles(fakeProfiles(t), 0.6);
  const fixture = (plate, entries) => ({
    plate,
    ...readSlicedPlate(['; CONFIG_BLOCK_START', ...entries.map(([k, v]) => `; ${k} = ${v}`), '; CONFIG_BLOCK_END'].join('\n')),
  });
  const exact = [...Object.entries(printSettings), ['support_interface_speed', '45.0']];
  const changed = PRINT_REQUESTS.map(([, key, , inherited]) => [key, inherited]);
  // A real U1 export repeats its tower coordinates, once with trailing zeroes and once without.
  const tower = [['wipe_tower_x', '15.000'], ['wipe_tower_x', '15'], ['wipe_tower_y', '220.000'], ['wipe_tower_y', '220']];
  const plates = [fixture(1, [...exact, ...tower]), fixture(2, changed), fixture(3, [...exact, ...changed])];
  assert.deepEqual(moveTowers({}, [plates[0]], new Map([[1, [21.7, -25.2]]])), {
    wipe_tower_x: ['36.700'], wipe_tower_y: ['194.800'],
  });
  const audit = auditEffectiveSettings({ plates, settings: printSettings, profiles, nozzleMm: 0.6 });
  for (const [id, , requested] of PRINT_REQUESTS) {
    const checks = audit.checks.filter((c) => c.id === id);
    assert.deepEqual(checks.map((c) => [c.plate, c.requested, c.ok]), [
      [1, requested, true], [2, requested, false], [3, requested, false],
    ]);
    assert.ok(audit.blocking.includes(id), id);
  }
});

test('slice-verify distinguishes automatic and explicit spools without changing the chosen nozzle', async (t) => {
  const printer = http.createServer((_req, res) => res.writeHead(503).end());
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => printer.close());
  const profiles = fakeProfiles(t);
  const sent = [];
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.address().port,
    orcaOptions: {
      discoverFn: () => ({ available: true, binaryPath: '/opt/orca' }),
      profilesDirFn: () => profiles,
      getLiveContext: () => ({ polymers: PROJECT.filament_type }),
      execFileFn: fakeOrca(),
      runEngine: async (action, payload) => {
        if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
        sent.push([payload.nozzleMm, payload.polymers, payload.inferredMaterials]);
        return { result: { verdict: 'PASS', output3mf: payload.bytes } };
      },
    },
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const base = `http://127.0.0.1:${server.address().port}/v1/orca/slice-verify?nozzle=0.4`;
  const post = async (query) => {
    const res = await fetch(base + query, {
      method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: projectArchive(PROJECT),
    });
    await res.json();
    return res.status;
  };
  const spools = '&polymers=' + PROJECT.filament_type.join(',');
  assert.equal(await post(''), 200);
  assert.equal(await post(spools), 200);
  assert.equal(await post(spools + '&inferredMaterials=archive'), 200);
  assert.equal(await post(spools + '&inferredMaterials=live'), 200);
  assert.equal(await post(spools + '&inferredMaterials=unknown'), 400);
  assert.equal(await post('&inferredMaterials=archive'), 400);
  assert.deepEqual(sent, ['live', undefined, 'archive', 'live'].map((source) => [0.4, PROJECT.filament_type, source]));
});

test('the real worker holds conflicts from automatic spool readings and reports explicit overrides', async (t) => {
  const runner = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)), keepAlive: true });
  t.after(() => runner.terminate());
  const body = 'G28\nM83\nM109 S215\nG1 X50 Y50 Z0.24 F1200\nG1 X100 E2\n';
  const conflict = '; nozzle_diameter = 0.6\n; filament_type = PLA\n; filament_settings_id = Generic TPU\n' + body;
  const archive = (gcode) => zipOf({
    [SETTINGS_ENTRY]: JSON.stringify({ ...PROJECT, printer_model: 'Snapmaker U1' }),
    'Metadata/plate_1.gcode': gcode,
  });
  const payload = { bytes: archive(conflict), nozzleMm: 0.6, polymers: PROJECT.filament_type };
  for (const source of ['live', 'archive', undefined]) {
    const { result } = await runner.run('verify-slice', { ...payload, inferredMaterials: source });
    assert.equal(result.verdict, source ? 'INCOMPLETE' : 'PASS');
    assert.equal(result.receipt.claim.verdict, result.verdict);
    assert.equal(result.report.materialSources[0], source ?? 'user-confirmed');
    assert.equal(!!result.output3mf, !source);
    const code = source ? 'MATERIAL_HEADER_CONFLICT' : 'MATERIAL_OVERRIDE';
    assert.ok(result.report.advisories.some((a) => a.code === code));
  }
  const { result: live } = await runner.run('verify-live', payload);
  assert.deepEqual([live.staticVerdict, live.report.materialSources[0]], ['INCOMPLETE', 'live']);
  const { result: fromArchive } = await runner.run('verify-slice', { bytes: archive(body) });
  assert.deepEqual([fromArchive.verdict, fromArchive.report.materialSources[0]], ['PASS', 'archive']);
  // The support switch has no entry in the exported settings. The actual paths on each plate count.
  const pair = zipOf({
    [SETTINGS_ENTRY]: JSON.stringify({ ...PROJECT, printer_model: 'Snapmaker U1' }),
    'Metadata/plate_1.gcode': body + ';TYPE:Support interface\nG1 X115\n',
    'Metadata/plate_2.gcode': body + ';TYPE:Support interface\nG1 X115 E0.8\n',
  });
  const { result } = await runner.run('verify-slice', { bytes: pair });
  assert.deepEqual(result.interfacePlates, [2]);
});

test('a connected slice compares the heads actually used and rechecks after Orca and verification', async (t) => {
  const runner = createEngineRunner({ workerPath: fileURLToPath(new URL('../wasm-worker.mjs', import.meta.url)) });
  t.after(() => runner.terminate());
  const machine = (head) => ({
    linkSession: 1,
    liveHeads: PROJECT.filament_type.map((material, i) => ({
      head: i + 1, material, nozzleMm: i === 0 ? 0.6 : 0.4,
      feedState: i ? 'empty' : 'loaded', filamentDetected: !i, ...(i ? {} : head),
    })),
  });
  const good = machine({});
  const run = async (start, sliced = start, checked = sliced) => {
    let live = start;
    const orca = fakeOrca();
    const { bridge } = makeBridge(t, {
      getLiveContext: () => live,
      execFileFn: async (bin, args, opts) => {
        const result = await orca(bin, args, opts);
        const file = path.join(opts.cwd, 'output.gcode.3mf');
        const settings = JSON.stringify({ ...PROJECT, printer_model: 'Snapmaker U1' });
        // fakeOrca normally only feeds the settings audit. Supply the homing
        // and first-layer height the real motion checker requires as well.
        const plate = 'Metadata/plate_1.gcode';
        const body = readZip(fs.readFileSync(file)).get(plate).data.toString('utf8');
        fs.writeFileSync(file, zipOf({ [SETTINGS_ENTRY]: settings, [plate]: 'G28\nG1 Z0.24 F1200\n' + body }));
        live = sliced;
        return result;
      },
      runEngine: async (action, payload) => {
        if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
        const result = await runner.run(action, payload);
        live = checked;
        return result;
      },
    });
    return bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  };
  const standalone = await run({});
  assert.equal(standalone.verdict, 'PASS', JSON.stringify(standalone.report?.violations));
  assert.equal((await run(good)).verdict, 'PASS', 'unused empty heads have different nozzles');
  for (const [during, after, reason] of [
    [machine({ nozzleMm: 0.4 }), good, /Head 1 needs a 0.6 mm nozzle/],
    [machine({ nozzleMm: null }), good, /Head 1.*not reported/],
    [good, machine({ material: 'PETG' }), /Head 1 needs PLA.*PETG/],
    [good, machine({ filamentDetected: null }), /filament at Head 1/],
    [good, {}, /U1 connection/],
    [{}, {}, /U1 connection/],
    [good, { ...good, linkSession: 2 }, /U1 connection/],
  ]) {
    const out = await run(good, during, after);
    assert.deepEqual([out.verdict, out.checkedRefId, out.output3mfBase64], ['INCOMPLETE', null, null]);
    assert.deepEqual(out.receipt, standalone.receipt, 'the signed file check stays intact');
    assert.ok(out.effectiveSettingsAudit.blocking.length);
    assert.match(out.setupIssue, reason);
  }
});

test('P1-08: an output that is not what a U1 should be sent is never handed back as passed', async (t) => {
  for (const [orca, id] of [
    [{ heat: false }, 'heatingBeforeExtrusion'],
    [{ effective: { printable_area: '0x0,200x0,200x200,0x200' } }, 'printableArea'],
    [{ effective: { nozzle_diameter: '0.4,0.4,0.4,0.4' } }, 'nozzleDiameter'],
  ]) {
    const { bridge } = makeBridge(t, { orca });
    const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
    assert.equal(out.verdict, 'INCOMPLETE', id);
    assert.deepEqual(out.effectiveSettingsAudit.blocking, [id]);
    assert.equal(out.output3mfBase64, null, id);
    assert.equal(out.checkedRefId, null, id);
  }
  // An explicitly requested zero gap is essential to the contact surface.
  const { bridge } = makeBridge(t, { orca: { effective: { support_top_z_distance: '0.3' } } });
  const drifted = await bridge.sliceVerify({ bytes: projectArchive({ ...PROJECT, support_top_z_distance: '0' }) });
  assert.deepEqual([drifted.verdict, drifted.output3mfBase64, drifted.checkedRefId], ['INCOMPLETE', null, null]);
  assert.deepEqual(drifted.effectiveSettingsAudit.drift, ['supportTopZDistance']);
  assert.deepEqual(drifted.effectiveSettingsAudit.blocking, ['supportTopZDistance']);
  const inherited = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  assert.equal(inherited.verdict, 'PASS');
  assert.deepEqual(inherited.effectiveSettingsAudit.drift, ['supportTopZDistance']);
  assert.deepEqual(inherited.effectiveSettingsAudit.blocking, []);
  for (const [flag, interfacePlates, expected] of [
    ['0', [1], 'INCOMPLETE'], [0, [1], 'INCOMPLETE'], [false, [1], 'INCOMPLETE'],
    ['1', [1], 'PASS'], [undefined, [1], 'PASS'], ['0', [], 'PASS'], ['0', [2], 'PASS'],
  ]) {
    const slot = makeBridge(t, { verified: { interfacePlates } });
    const bytes = projectArchive({ ...PROJECT, enable_support_interface: flag });
    const result = await slot.bridge.sliceVerify({ bytes });
    assert.equal(result.verdict, expected);
    assert.deepEqual(result.effectiveSettingsAudit.blocking, expected === 'PASS' ? [] : ['enableSupportInterface']);
    if (expected === 'INCOMPLETE') assert.deepEqual([result.output3mfBase64, result.checkedRefId], [null, null]);
  }
});

test('P1-08: a prime tower outside the heated area is moved clear of the parts and sliced again', async (t) => {
  const { bridge, calls } = makeBridge(t, { orca: { tower: [30, 30] } });
  const out = await bridge.sliceVerify({ bytes: projectArchive({ ...PROJECT, wipe_tower_x: ['10'], wipe_tower_y: ['240'] }) });
  assert.equal(calls.length, 2);
  const [x, y] = [Number(calls[1].settings.wipe_tower_x[0]), Number(calls[1].settings.wipe_tower_y[0])];
  assert.ok(x >= TOWER_AREA[0] && x + 30 <= TOWER_AREA[2], `x ${x}`);
  assert.ok(y >= TOWER_AREA[1] && y + 30 <= TOWER_AREA[3], `y ${y}`);
  assert.deepEqual([out.verdict, out.movedPrimeTowers, out.placementBlockers], ['PASS', [1], []]);
});

test('an in-bounds tower crosses the actual wall or support path, in either order', () => {
  const tower = ';TYPE:Prime tower\nG1 X149.247 Y134.251\nG1 X121.497 E2.373';
  const part = ';TYPE:Inner wall\nG1 X122.771 Y139.949\nG1 Y130.051 E.6859';
  const hit = (...paths) => readSlicedPlate(['M83', ';LAYER_CHANGE', ...paths].join('\n')).towerConflict;
  assert.equal(hit(tower, part), true);
  assert.equal(hit(part.replace('Inner wall', 'Support'), tower), true);
  assert.equal(hit(tower, ';LAYER_CHANGE', part), false);
  assert.equal(hit(tower, part.replace(' E.6859', '')), false);
  // A part inside the tower's rectangular bounds can clear its actual diagonal.
  const diagonal = '; FEATURE: Prime tower\nG1 X100 Y90\nG1 X130 Y120 E1';
  assert.equal(hit(diagonal, ';TYPE:Support interface\nG1 X121 Y93\nG1 X129 E1'), false);
});

test('move a crossing tower once and withhold both outputs if the second slice still crosses', async (t) => {
  const bytes = projectArchive({ ...PROJECT, wipe_tower_x: ['100'], wipe_tower_y: ['90'] });
  const { bridge, calls } = makeBridge(t, { orca: { tower: [30, 30] } });
  const moved = await bridge.sliceVerify({ bytes });
  assert.deepEqual([calls.length, moved.movedPrimeTowers, moved.verdict], [2, [1], 'PASS']);
  const fake = fakeOrca({ tower: [30, 30] });
  let first;
  const stubborn = makeBridge(t, { execFileFn: async (...args) => {
    await fake(...args);
    const file = path.join(args[2].cwd, 'output.gcode.3mf');
    if (first) fs.writeFileSync(file, first);
    else first = fs.readFileSync(file);
  } });
  const held = await stubborn.bridge.sliceVerify({ bytes });
  assert.deepEqual([held.verdict, held.movedPrimeTowers, held.output3mfBase64, held.checkedRefId], ['FAIL', [1], null, null]);
  assert.match(held.placementBlockers[0].message, /plate 1.*too close.*Move it/);
});

test('Orca tower conflicts on stdout take priority over unrelated stderr', async (t) => {
  for (const message of ['WipeTower and STL model', 'STL model and WipeTower']) {
    const { bridge } = makeBridge(t, { execFileFn: async () => {
      throw Object.assign(new Error('exit 1'), {
        stdout: '[error] gcode path conflicts found between ' + message,
        stderr: 'FATAL close_stdio.cc:38',
      });
    } });
    await assert.rejects(bridge.sliceVerify({ bytes: projectArchive(PROJECT) }), {
      code: 'TOWER_CONFLICT', statusCode: 422, message: /prime tower\. Move the tower/,
    });
  }
});

test('P1-08: a tower with nowhere to go is a blocker that names the bounds and the overflow', async (t) => {
  const { bridge, calls } = makeBridge(t, { orca: { tower: [230, 30], towerAt: [10, 250] } });
  const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  assert.equal(calls.length, 1);
  assert.equal(out.verdict, 'FAIL');
  assert.equal(out.output3mfBase64, null);
  const [blocker] = out.placementBlockers;
  // A 0.6 mm bead reaches 0.55 mm past its centre line.
  assert.deepEqual(blocker.bounds, [9.4, 249.4, 240.6, 280.6]);
  assert.deepEqual(blocker.overflowMm, { left: 12.6, front: 0, right: 0, back: 32.6 });
  assert.match(blocker.message, /32\.6 mm past the back edge/);
  assert.match(blocker.message, new RegExp(`Y ${HEATED_CORE[1]} to ${HEATED_CORE[3]}`));
});

test('P1-08: a tower spot keeps its distance from everything already laid down', () => {
  assert.equal(coreOverflow([30, 30, 60, 60]), null);
  const occupied = new Set();
  for (let x = 28; x <= 140; x += 1) for (let y = 150; y <= 242; y += 1) occupied.add(`${x},${y}`);
  const box = [10, 240, 40, 270];
  const [dx, dy] = findTowerSpot(box, occupied);
  const moved = [box[0] + dx, box[1] + dy, box[2] + dx, box[3] + dy];
  assert.equal(coreOverflow(moved), null);
  assert.ok(![...occupied].some((cell) => {
    const [x, y] = cell.split(',').map(Number);
    return x >= moved[0] && x <= moved[2] && y >= moved[1] && y <= moved[3];
  }));
});

test('P1-08: replacing the settings leaves every other archive entry as it was', () => {
  const zip = projectArchive(PROJECT);
  const next = replaceZipEntry(zip, SETTINGS_ENTRY, Buffer.from('{"a":"1"}'));
  assert.deepEqual([...readZip(next).keys()], [...readZip(zip).keys()]);
  assert.deepEqual(projectSettings(next), { a: '1' });
});

test('S-09: a checked output opens by reference, over the upload cap, until it expires', async (t) => {
  let clock = 1_000;
  const big = Buffer.alloc(33 * 1024 * 1024, 7);
  const { bridge, handoffDir } = makeBridge(t, { verified: { output3mf: big }, now: () => clock });
  const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
  assert.match(out.checkedRefId, /^[0-9a-f]{32}$/);
  await assert.rejects(bridge.open({ bytes: big }), { statusCode: 413 });
  const opened = await bridge.open({ bytes: Buffer.alloc(0), ref: out.checkedRefId, name: 'part.gcode.3mf' });
  assert.equal(fs.statSync(path.join(handoffDir, opened.filename)).size, big.length);
  clock += CHECKED_TTL_MS + 1;
  await assert.rejects(bridge.open({ ref: out.checkedRefId }), { statusCode: 410, code: 'CHECKED_OUTPUT_EXPIRED' });
  await assert.rejects(bridge.open({ ref: 'nothing' }), { statusCode: 410 });
});

/** A slicer that never finishes on its own, and records its working folder. */
function hangingOrca(seen) {
  return (_bin, _args, { cwd, signal }) =>
    new Promise((_resolve, reject) => {
      seen.push(cwd);
      signal.addEventListener('abort', () => reject(Object.assign(new Error('killed'), { killed: true })), { once: true });
    });
}

const until = async (predicate) => {
  for (let i = 0; i < 500 && !predicate(); i += 1) await new Promise((resolve) => setTimeout(resolve, 5));
  assert.ok(predicate());
};

test('P1-09: cancelling a slice frees the lock at once and removes its folder', async (t) => {
  const seen = [];
  const { bridge } = makeBridge(t, { execFileFn: hangingOrca(seen) });
  const gone = new AbortController();
  const first = bridge.sliceVerify({ bytes: projectArchive(PROJECT), signal: gone.signal });
  const firstRejected = assert.rejects(first, { statusCode: 409, code: 'ORCA_CANCELLED' });
  await until(() => seen.length === 1);
  gone.abort();
  assert.equal(bridge.status().sliceBusy, false);
  await firstRejected;
  assert.equal(fs.existsSync(seen[0]), false);
});

test('P1-09: a browser that drops slice-verify cancels it, so a retry is not refused', async (t) => {
  const seen = [];
  const profiles = fakeProfiles(t);
  const printer = http.createServer((_req, res) => res.end('{"result":{"status":{"print_stats":{"state":"standby"}}}}'));
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => printer.close());
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.address().port,
    pollIntervalMs: 60_000,
    orcaOptions: {
      discoverFn: () => ({ available: true, binaryPath: '/opt/orca', appBundlePath: null }),
      pairFn: () => ({ paired: true }),
      profilesDirFn: () => profiles,
      runEngine: async (_action, payload) => ({ result: { kind: 'project_3mf', sanitized: payload.bytes } }),
      execFileFn: hangingOrca(seen),
    },
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const base = `http://127.0.0.1:${server.address().port}`;
  const post = (signal) =>
    fetch(`${base}/v1/orca/slice-verify`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: projectArchive(PROJECT),
      signal,
    });
  const link = async () => (await (await fetch(`${base}/v1/link`)).json()).orca;

  const browser = new AbortController();
  const dropped = post(browser.signal).catch(() => null);
  await until(() => seen.length === 1);
  assert.equal((await link()).sliceBusy, true);
  browser.abort();
  await dropped;
  await until(() => !fs.existsSync(seen[0]));
  assert.equal((await link()).sliceBusy, false);
  // The retry gets the slicer instead of a 409.
  const again = new AbortController();
  const retry = post(again.signal).catch(() => null);
  await until(() => seen.length === 2);
  again.abort();
  await retry;
});

test('P1-09: a slicer that ignores the first signal is killed within the grace period', async () => {
  const gone = new AbortController();
  const started = Date.now();
  const run = defaultExecFileAsync(process.execPath, ['-e', "process.on('SIGTERM',()=>{});setInterval(()=>{},1000)"], {
    signal: gone.signal,
  });
  setTimeout(() => gone.abort(), 400);
  await assert.rejects(run);
  assert.ok(Date.now() - started < 9_000);
});

test('a reading that ages out during a slice is read again, never accepted stale', async (t) => {
  const bay = (material) => ({
    linkSession: 1,
    polymers: PROJECT.filament_type,
    liveHeads: [{ head: 1, material, nozzleMm: 0.6, feedState: 'loaded', filamentDetected: true }],
  });
  const gone = { polymers: undefined };
  const run = async (next) => {
    let live = bay('PLA');
    let refreshes = 0;
    const orca = fakeOrca();
    const { bridge } = makeBridge(t, {
      getLiveContext: () => live,
      refreshLiveContext: async () => {
        refreshes += 1;
        live = next(refreshes) ?? live;
      },
      // The long parse: the reading is past its limit by the time it is asked for.
      execFileFn: async (...args) => {
        const out = await orca(...args);
        live = gone;
        return out;
      },
      verified: { requirements: [{ plate: 1, head: 1, material: 'PLA', nozzleMm: 0.6 }] },
    });
    const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
    return [out.verdict, refreshes];
  };
  assert.deepEqual(await run(() => bay('PLA')), ['PASS', 1]);
  assert.deepEqual(await run((n) => (n === 2 ? bay('PLA') : null)), ['PASS', 2], 'one missed poll is retried');
  assert.deepEqual(await run(() => null), ['INCOMPLETE', 2], 'no fresh reading, no pass, and no further polls');
  assert.equal((await run(() => bay('PETG')))[0], 'INCOMPLETE', 'a swapped spool is caught');
  assert.equal((await run(() => ({ ...bay('PLA'), linkSession: 2 })))[0], 'INCOMPLETE', 'a new connection is not the same one');
});

test('a connected U1 whose reading is already stale cannot pass without a fresh one', async (t) => {
  const fresh = {
    u1Connected: true,
    linkSession: 1,
    liveHeads: [{ head: 1, material: 'PLA', nozzleMm: 0.6, feedState: 'loaded', filamentDetected: true }],
  };
  const run = async (first, next) => {
    let live = first;
    let refreshes = 0;
    const { bridge } = makeBridge(t, {
      getLiveContext: () => live,
      refreshLiveContext: async () => {
        refreshes += 1;
        live = next ?? live;
      },
      verified: { requirements: [{ plate: 1, head: 1, material: 'PLA', nozzleMm: 0.6 }] },
    });
    const out = await bridge.sliceVerify({ bytes: projectArchive(PROJECT) });
    return [out.verdict, refreshes, out.effectiveSettingsAudit.blocking.includes('printerReading')];
  };
  assert.deepEqual(await run({ u1Connected: true }), ['INCOMPLETE', 2, true], 'no reading, no pass, two polls');
  assert.deepEqual(await run({ u1Connected: true }, fresh), ['PASS', 1, false], 'a fresh reading is used');
  assert.deepEqual(await run({ u1Connected: false }), ['PASS', 0, false], 'no U1, the file check stands alone');
});

test('the server holds a slice when the connected U1 has no fresh reading', async (t) => {
  const printer = http.createServer((_req, res) => {
    res.statusCode = 503;
    res.end();
  });
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => { printer.closeAllConnections(); printer.close(); });
  const profiles = fakeProfiles(t);
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.address().port,
    pollIntervalMs: 60_000,
    orcaOptions: {
      discoverFn: () => ({ available: true, binaryPath: '/opt/orca' }),
      profilesDirFn: () => profiles,
      execFileFn: fakeOrca(),
      runEngine: async (action, payload) => {
        if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
        return { result: { verdict: 'PASS', output3mf: payload.bytes } };
      },
    },
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const res = await fetch(`http://127.0.0.1:${server.address().port}/v1/orca/slice-verify?nozzle=0.4`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: projectArchive(PROJECT),
  });
  const body = await res.json();
  assert.equal(res.status, 200, JSON.stringify(body));
  assert.equal(body.verdict, 'INCOMPLETE');
  assert.equal(body.output3mfBase64, null);
});

test('a reading that first appears mid-slice and then ages out is read again', async (t) => {
  const good = {
    linkSession: 1,
    liveHeads: [{ head: 1, material: 'PLA', nozzleMm: 0.6, feedState: 'loaded', filamentDetected: true }],
  };
  let live = {};
  const orca = fakeOrca();
  const { bridge } = makeBridge(t, {
    getLiveContext: () => live,
    refreshLiveContext: async () => { live = good; },
    execFileFn: async (...args) => {
      const out = await orca(...args);
      live = good;
      return out;
    },
    runEngine: async (action, payload) => {
      if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
      live = {};
      const requirements = [{ plate: 1, head: 1, material: 'PLA', nozzleMm: 0.6 }];
      return { result: { verdict: 'PASS', output3mf: Buffer.from('checked'), requirements } };
    },
  });
  assert.equal((await bridge.sliceVerify({ bytes: projectArchive(PROJECT) })).verdict, 'PASS');
});

test('an engine timeout keeps its status, and a refused file stays 422', async (t) => {
  for (const [statusCode, expected] of [[504, 504], [500, 500], [400, 422], [undefined, 422]]) {
    const { bridge } = makeBridge(t, {
      runEngine: async (action, payload) => {
        if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
        throw Object.assign(new Error('Engine request timed out.'), { statusCode });
      },
    });
    await assert.rejects(bridge.sliceVerify({ bytes: projectArchive(PROJECT) }), { statusCode: expected });
  }
});

test('the server reads the printer again when a slice outlasts the reading', async (t) => {
  const printer = http.createServer((_req, res) => {
    res.end(JSON.stringify({ result: { eventtime: performance.now(), status: { print_stats: { state: 'standby' } } } }));
  });
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => { printer.closeAllConnections(); printer.close(); });
  const profiles = fakeProfiles(t);
  const orca = fakeOrca();
  const realNow = Date.now;
  t.after(() => { Date.now = realNow; });
  const seen = [];
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.address().port,
    pollIntervalMs: 60_000,
    orcaOptions: {
      discoverFn: () => ({ available: true, binaryPath: '/opt/orca' }),
      profilesDirFn: () => profiles,
      execFileFn: async (...args) => {
        const out = await orca(...args);
        Date.now = () => realNow() + 6000;
        return out;
      },
      runEngine: async (action, payload) => {
        if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
        seen.push(Array.isArray(payload.liveHeads));
        return { result: { verdict: 'PASS', output3mf: payload.bytes } };
      },
    },
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  await server.pollMoonrakerOnce();
  const res = await fetch(`http://127.0.0.1:${server.address().port}/v1/orca/slice-verify?nozzle=0.4`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: projectArchive(PROJECT),
  });
  const body = await res.json();
  assert.equal(res.status, 200, JSON.stringify(body));
  assert.deepEqual(seen, [true], 'the engine compared against a fresh reading');
  assert.equal(body.verdict, 'PASS');
});

/** A slicer that notes a SIGTERM and carries on. */
const STUBBORN = "process.on('SIGTERM', () => require('fs').writeFileSync(process.argv[1] + '.term', ''));" +
  "require('fs').writeFileSync(process.argv[1], String(process.pid)); setTimeout(() => {}, 20000)";
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
const eventually = async (ready) => {
  for (let i = 0; i < 1000 && !ready(); i += 1) await new Promise((resolve) => setTimeout(resolve, 5));
  assert.ok(ready());
};

test('shutting down kills a slicer that ignores SIGTERM and removes its folder', async (t) => {
  for (const cancelFirst of [false, true]) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-stubborn-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const ready = path.join(dir, 'ready');
    let workDir;
    let pid;
    t.after(() => { if (pid && alive(pid)) process.kill(pid, 'SIGKILL'); });
    const { bridge } = makeBridge(t, {
      execFileFn: (_bin, _args, opts) => {
        workDir = opts.cwd;
        return defaultExecFileAsync(process.execPath, ['-e', STUBBORN, ready], opts);
      },
    });
    const caller = new AbortController();
    const done = bridge.sliceVerify({ bytes: projectArchive(PROJECT), signal: caller.signal }).catch((e) => e.code);
    await eventually(() => fs.existsSync(ready) && fs.readFileSync(ready, 'utf8'));
    pid = Number(fs.readFileSync(ready, 'utf8'));
    if (cancelFirst) {
      caller.abort();
      await eventually(() => fs.existsSync(ready + '.term'));
      assert.ok(alive(pid), 'an ordinary cancel still asks first');
    }
    const t0 = performance.now();
    await bridge.close();
    assert.ok(performance.now() - t0 < 900, 'killed without waiting out the grace period');
    assert.equal(alive(pid), false);
    assert.equal(fs.existsSync(workDir), false);
    await done;
  }
});

test('server.close() reports done only after a stubborn slicer and its folder are gone', async (t) => {
  const printer = http.createServer((_req, res) => {
    res.end(JSON.stringify({ result: { eventtime: performance.now(), status: { print_stats: { state: 'standby' } } } }));
  });
  await new Promise((resolve) => printer.listen(0, '127.0.0.1', resolve));
  t.after(() => { printer.closeAllConnections(); printer.close(); });
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-stubborn-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const ready = path.join(dir, 'ready');
  const profiles = fakeProfiles(t);
  let workDir;
  let pid;
  t.after(() => { if (pid && alive(pid)) process.kill(pid, 'SIGKILL'); });
  const server = createCockpitServer({
    printer: '127.0.0.1',
    moonrakerPort: printer.address().port,
    pollIntervalMs: 60_000,
    orcaOptions: {
      discoverFn: () => ({ available: true, binaryPath: '/opt/orca' }),
      profilesDirFn: () => profiles,
      runEngine: async (_action, payload) => ({ result: { kind: 'project_3mf', sanitized: payload.bytes } }),
      execFileFn: (_bin, _args, opts) => {
        workDir = opts.cwd;
        return defaultExecFileAsync(process.execPath, ['-e', STUBBORN, ready], opts);
      },
    },
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const browser = new AbortController();
  const posted = fetch(`http://127.0.0.1:${server.address().port}/v1/orca/slice-verify?nozzle=0.4`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: projectArchive(PROJECT),
    signal: browser.signal,
  }).catch(() => null);
  await eventually(() => fs.existsSync(ready) && fs.readFileSync(ready, 'utf8'));
  pid = Number(fs.readFileSync(ready, 'utf8'));
  browser.abort();
  await posted;
  await eventually(() => fs.existsSync(ready + '.term'));
  // The command line exits from this callback, so everything must already be finished here.
  const left = await new Promise((resolve) => server.close(() => resolve([alive(pid), fs.existsSync(workDir)])));
  assert.deepEqual(left, [false, false]);
});
