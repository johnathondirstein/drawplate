import assert from 'node:assert/strict';
import { test } from 'node:test';
import { deflateRawSync } from 'node:zlib';
import { diagnosticHead, orcaFixRecipe, safeNozzleTarget } from '../src/lib/drawplate.ts';
import { createOpenedFiles } from '../src/lib/openedFiles.ts';
import { readU1ProjectNozzle } from '../src/lib/projectNozzle.ts';
import { sentinelBarState } from '../src/lib/sentinelState.ts';

/* W01: two files that look alike are still two files */

test('files with identical metadata and different bytes stay separate', () => {
  const files = createOpenedFiles('s');
  const meta = { lastModified: 1 };
  const first = new File([new Uint8Array([1])], 'part.3mf', meta);
  const second = new File([new Uint8Array([2])], 'part.3mf', meta);
  const a = files.remember(first),
    b = files.remember(second);
  assert.notEqual(a, b);
  assert.equal(files.recall(a), first);
  assert.equal(files.recall(b), second);
  assert.ok(files.find(second).version > files.find(first).version);
  assert.equal(files.remember(first), a);
  assert.equal(files.list().length, 2);
});

/* W02: a suggested nozzle temperature is always one the filament and the U1 allow */

const WINDOWS = {
  PLA: [185, 245],
  PETG: [220, 270],
  'PETG-CF': [230, 280],
  TPU: [200, 255],
  ASA: [235, 285],
  ABS: [230, 280],
};

test('safe nozzle targets stay inside each filament window', () => {
  for (const [filament, [low, high]] of Object.entries(WINDOWS))
    for (const asked of [undefined, 0, 100, 230, 300, 999]) {
      const target = safeNozzleTarget(filament, asked);
      assert.ok(target >= low && target <= high, `${filament} ${asked} gave ${target}`);
    }
  assert.equal(safeNozzleTarget('PLA', 230), 230);
  assert.equal(safeNozzleTarget('Mystery', 230), null);
  assert.equal(safeNozzleTarget('PLA', 200, undefined, 260), null);
});

const report = (headPolymers) => ({
  headPolymers,
  headFlowCapsMm3S: [20, 20, 20, 20],
  heads: [1, 2, 3, 4].map(() => ({ peakFlowMm3S: 1, maxTempTargetC: 0 })),
});
const cold = (detail) => ({
  code: 'COLD_EXTRUSION',
  head: 1,
  detail,
  line: 9,
  layer: 1,
  xMm: 0,
  yMm: 0,
  zMm: 0,
  snippet: '',
});

test('a cold start names the affected tool and never an out of window heat', () => {
  const marker = cold('Head 3 extrudes while cold; target=350 min=170');
  assert.equal(diagnosticHead(marker), 3);
  const { copyValue } = orcaFixRecipe(marker, report(['PLA', 'PLA', 'PETG', 'TPU']));
  const [, temp, toolIndex] = /^M109 S(\d+) T(\d)$/.exec(copyValue);
  assert.equal(toolIndex, '2');
  assert.ok(Number(temp) >= 220 && Number(temp) <= 270);
});

test('a cold start with an unknown filament offers no G-code to copy', () => {
  const marker = cold('Head 2 extrudes while cold');
  assert.equal(orcaFixRecipe(marker, report(['PLA', 'Mystery', 'PLA', 'PLA'])).copyValue, '');
});

/* W03: a U1 project keeps the nozzle it was saved with */

/** A one-entry zip, stored or deflated. CRCs are left at zero, which this reader does not check. */
function zip(name, text, deflate = false) {
  const data = deflate ? deflateRawSync(Buffer.from(text)) : Buffer.from(text);
  const path = Buffer.from(name);
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0);
  local.writeUInt16LE(deflate ? 8 : 0, 8);
  local.writeUInt32LE(data.length, 18);
  local.writeUInt32LE(Buffer.byteLength(text), 22);
  local.writeUInt16LE(path.length, 26);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0);
  central.writeUInt16LE(deflate ? 8 : 0, 10);
  central.writeUInt32LE(data.length, 20);
  central.writeUInt32LE(Buffer.byteLength(text), 24);
  central.writeUInt16LE(path.length, 28);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(central.length + path.length, 12);
  end.writeUInt32LE(local.length + path.length + data.length, 16);
  return new Uint8Array(Buffer.concat([local, path, data, central, path, end]));
}

const project = (settings, deflate) =>
  zip('Metadata/project_settings.config', JSON.stringify(settings), deflate);

test('a 0.6 mm U1 project is read as 0.6', async () => {
  const settings = { printer_model: 'Snapmaker U1', nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'] };
  assert.equal(await readU1ProjectNozzle(project(settings)), 0.6);
  assert.equal(await readU1ProjectNozzle(project(settings, true)), 0.6);
});

test('another printer or mixed sizes claim no nozzle', async () => {
  const other = { printer_model: 'Bambu Lab X1', nozzle_diameter: ['0.6'] };
  const mixed = { printer_model: 'Snapmaker U1', nozzle_diameter: ['0.4', '0.6'] };
  assert.equal(await readU1ProjectNozzle(project(other)), null);
  assert.equal(await readU1ProjectNozzle(project(mixed)), null);
  assert.equal(await readU1ProjectNozzle(new Uint8Array([1, 2, 3])), null);
});

/* C01: a reason to cancel outranks a sealed receipt */

test('cancel reasons beat a passing sealed receipt', () => {
  const sealed = {
    state: 'pass',
    bedMeshOk: true,
    registrationAlert: null,
    sealedReceipt: { passed: true },
  };
  assert.equal(sentinelBarState(sealed), 'sealed');
  assert.equal(
    sentinelBarState({ ...sealed, registrationAlert: { action: 'CANCEL_DO_NOT_RESUME' } }),
    'stop',
  );
  assert.equal(sentinelBarState({ ...sealed, bedMeshOk: false }), 'stop');
  assert.equal(sentinelBarState({ ...sealed, bedMeshOk: null, sealedReceipt: null }), 'pass');
  const receipt = (verdict) => ({ ...sealed, sealedReceipt: { passed: false, verdict } });
  assert.equal(sentinelBarState(receipt('FAILED')), 'stop');
  assert.equal(sentinelBarState(receipt('INCOMPLETE')), 'partial', 'missing evidence is no seal');
});
