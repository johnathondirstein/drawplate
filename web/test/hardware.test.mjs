import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { U1_REAL_BED_MESH } from '../src/data/u1RealBedMesh.ts';
import { archiveSettings } from '../src/lib/archiveSettings.ts';
import { analyzeBedTopography, footprintOfTriangles, isSafeSpot } from '../src/lib/bedTopography.ts';
import { solveHeads } from '../src/lib/headSolver.ts';

const snapshot = JSON.parse(
  readFileSync(new URL('../../fixtures/u1/u1_hardware_snapshot_real.json', import.meta.url), 'utf8'),
);

test('the bundled bed mesh is the captured one', () => {
  const stored = snapshot.status.bed_mesh.profiles.default;
  assert.deepEqual(U1_REAL_BED_MESH.points, stored.points);
});

/* The span figures are the ones the Rust tests pin in bed_topography.rs. */
test('a centered bracket has a much flatter spot to move to', () => {
  const part = { minX: 101, maxX: 169, minY: 120, maxY: 150 };
  const report = analyzeBedTopography(U1_REAL_BED_MESH, part);
  assert.ok(Math.abs(report.currentWarpUm - 161.677) < 0.001);
  assert.ok(report.optimalPlacement.optimalWarpUm < 30);
  assert.ok(isSafeSpot(report.optimalPlacement, part), 'it stays off the edge of the safe zone');
  assert.ok(Math.abs(report.bedSpanUm - 438.75) < 0.1);
  assert.equal(report.fadeDisabled, true);
  assert.equal(report.adaptiveFeasibility.fitsCurrent, true);
  assert.equal(report.heatmapGrid.zUm.length, 25);
});

test('the footprint leaves out parts on other plates', () => {
  const near = [10, 20, 0, 30, 20, 0, 10, 40, 0],
    far = [400, 20, 0, 420, 20, 0, 400, 40, 0];
  assert.deepEqual(footprintOfTriangles([...near, ...far]), {
    minX: 10,
    maxX: 30,
    minY: 20,
    maxY: 40,
  });
});

const head = (n, material, min, max, extra = {}) => ({
  head: n,
  material,
  nozzleMm: 0.6,
  feedState: 'loaded',
  filamentDetected: true,
  disableAuto: false,
  rfidPresent: true,
  rfidHotendMinC: min,
  rfidHotendMaxC: max,
  ...extra,
});
const LOADOUT = [
  head(1, 'PETG-CF', 240, 270),
  head(2, 'PETG HF', 240, 260),
  head(3, 'PLA Matte', 190, 230),
  // Fed by hand: the feeder is empty and the sensor at the nozzle sees filament.
  head(4, 'TPU 95A HF', 200, 250, { feedState: 'empty', disableAuto: true }),
];
const job = (...materials) =>
  materials.map((material, toolIndex) => ({
    toolIndex,
    used: true,
    material,
    nozzleMm: 0.6,
    firstLayerTempC: { PLA: 220, PETG: 245, TPU: 230 }[material],
  }));

test('two PLA heads cannot be arranged out of one PLA spool', () => {
  const solved = solveHeads(job('PLA', 'PETG', 'PLA', 'TPU'), LOADOUT);
  assert.equal(solved.totalPermutations, 24);
  assert.equal(solved.feasibleCount, 0);
  assert.deepEqual(solved.missingMaterials, ['PLA']);
  assert.match(solved.summary, /PLA \(2 needed, 1 loaded\)/);
});

test('a PLA and PETG job needs exactly one swap', () => {
  const solved = solveHeads(job('PLA', 'PETG'), LOADOUT);
  assert.deepEqual(solved.bestMapping, [3, 2, 1, 4]);
  assert.match(solved.summary, /^Swap T0 and T2/);
});

/* The same rule as LiveHeadState::loaded in head_contract.rs */
test('preloaded or unseen filament never counts as loaded', () => {
  const fits = (material, extra) =>
    solveHeads(job(material), [head(1, material, 190, 260, extra), ...LOADOUT.slice(1)])
      .currentIdentityValid;

  assert.equal(fits('PLA', {}), true);
  for (const disableAuto of [false, true]) {
    assert.equal(fits('PLA', { feedState: 'preloaded', disableAuto }), false);
    assert.equal(fits('TPU', { feedState: 'preloaded', disableAuto }), false);
  }
  assert.equal(fits('PLA', { filamentDetected: false }), false);
  assert.equal(fits('PLA', { filamentDetected: null }), false);
  // Direct-fed spools (past the feeder) count as loaded when the toolhead sees filament,
  // unless the channel is preloaded, moving, or in error.
  assert.equal(fits('TPU', { feedState: 'empty', disableAuto: true }), true);
  assert.equal(fits('PLA', { feedState: 'empty', disableAuto: true }), true);
  assert.equal(fits('TPU', { feedState: 'error', disableAuto: true }), false);
  assert.equal(fits('TPU', { feedState: 'moving', disableAuto: true }), false);
});

test('an archive fills only what its plate leaves out', async () => {
  const engine = await import('../public/pkg/drawplate_wasm.js');
  engine.initSync({ module: readFileSync(new URL('../public/pkg/drawplate_wasm_bg.wasm', import.meta.url)) });
  const info = { archiveNozzlesMm: [0.6], archivePolymers: ['PETG', 'PLA', 'TPU', 'PLA'] };
  const plate = (...lines) => new TextEncoder().encode(lines.join('\r\n'));
  const nozzle = '; nozzle_diameter = 0.6,0.6,0.6,0.6';
  const named = '; filament_settings_id = "Snapmaker PETG HF";"Snapmaker PLA Matte"';
  const check = (data, from = info) =>
    JSON.parse(engine.verify_gcode_bytes(data, JSON.stringify(archiveSettings(from))));
  const padding = '; a line\n'.repeat(70000);
  for (const complete of [plate('G28', nozzle, named), plate(padding, nozzle, named, padding)]) {
    const actual = check(complete);
    assert.deepEqual(actual, JSON.parse(engine.verify_gcode_bytes(complete, '{}')));
    assert.equal(actual.overrideActive, false);
    assert.deepEqual(actual.materialSources, ['detected', 'detected', 'missing', 'missing']);
  }
  const partial = plate(nozzle, '; filament_type = ;PLA;;');
  assert.deepEqual(check(partial), JSON.parse(engine.verify_gcode_bytes(partial, '{}')));
  const namedOnly = check(plate(named));
  assert.equal(namedOnly.nozzleSource, 'archive');
  assert.deepEqual(namedOnly.headNozzleMm, Array(4).fill(0.6));
  assert.deepEqual(namedOnly.materialSources, ['detected', 'detected', 'missing', 'missing']);
  for (const bare of [plate('G28'), plate(nozzle, '; filament_type = ;;;')]) {
    const read = check(bare);
    assert.deepEqual(read.headNozzleMm, Array(4).fill(0.6));
    assert.deepEqual(read.headPolymers, info.archivePolymers);
    assert.deepEqual(read.materialSources, Array(4).fill('archive'));
    assert.equal(read.overrideActive, false);
  }
  const missing = check(plate('G28'), { ...info, archiveNozzlesMm: [] });
  assert.deepEqual(missing.headNozzleMm, Array(4).fill(null));
  assert.equal(missing.nozzleSource, 'missing');
  const mixed = [0.4, 0.6, 0.4, 0.6];
  assert.deepEqual(check(plate('G28'), { ...info, archiveNozzlesMm: mixed }).headNozzleMm, mixed);
});
