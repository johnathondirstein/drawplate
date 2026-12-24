/** P0-05: the SDK, the cockpit worker and the browser workbench answer the same archive the same way. */
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { createEngineRunner } from '../../cockpit/engine-runner.mjs';
import { zipOf } from '../../cockpit/test/orca-fixture.mjs';
import { archiveSettings } from '../src/lib/archiveSettings.ts';

// Node's fetch does not open files, and the engine loader asks for its .wasm that way.
const realFetch = globalThis.fetch;
let sdk;
let engine;
let runner;
before(async () => {
  globalThis.fetch = async (url, init) =>
    String(url).startsWith('file:')
      ? new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } })
      : realFetch(url, init);
  sdk = await import('../public/sdk/drawplate.js');
  engine = await import('../public/pkg/drawplate_wasm.js');
  await engine.default({ module_or_path: fs.readFileSync(new URL('../public/pkg/drawplate_wasm_bg.wasm', import.meta.url)) });
  runner = createEngineRunner({ workerPath: fileURLToPath(new URL('../../cockpit/wasm-worker.mjs', import.meta.url)) });
});
after(async () => {
  globalThis.fetch = realFetch;
  await runner.terminate();
});

// The fixture is an excerpt, so it is made to declare the 2 layers it holds and not read as cut off.
const PART = fs
  .readFileSync(new URL('../../fixtures/gcode/pla-06.gcode', import.meta.url), 'utf8')
  .replace('; total layer number: 20\n', '; total layer number: 2\n')
  .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ')
  .replace(/^;[ \t]*(filament_type|filament_settings_id|nozzle_diameter).*\n/gim, '');

const four = (value) => Array(4).fill(value);
const archive = ({ nozzle, material, filamentHeader, nozzleHeader, headerNozzle = nozzle, plates = 1 }) => {
  const gcode = [
    ...(filamentHeader ? [`; filament_type = ${four(material).join(';')}`] : []),
    ...(nozzleHeader ? [`; nozzle_diameter = ${four(headerNozzle).join(',')}`] : []),
    PART,
  ].join('\n');
  return zipOf({
    'Metadata/project_settings.config': JSON.stringify({
      printer_model: 'Snapmaker U1',
      nozzle_diameter: four(nozzle),
      filament_type: four(material),
    }),
    ...Object.fromEntries(Array.from({ length: plates }, (_, i) => [`Metadata/plate_${i + 1}.gcode`, gcode])),
  });
};

/** What the workbench does with an archive: unpack a plate, add what the plate leaves out, check it. */
function browser(bytes) {
  const info = JSON.parse(engine.inspect_sliced_3mf(bytes));
  const gcode = engine.extract_sliced_plate(bytes, info.plates[0].entryName);
  return JSON.parse(engine.verify_gcode_receipt_json(gcode, JSON.stringify(archiveSettings(info))));
}

const answer = ({ receipt, report }) => ({
  verdict: report.verdict,
  nozzle: report.headNozzleMm,
  polymers: report.headPolymers,
  receiptId: receipt.receiptId,
});

async function threeWays(bytes) {
  const viaSdk = answer(await sdk.verify(bytes));
  const viaHttp = answer((await runner.run('verify', { bytes })).result);
  assert.deepEqual(viaSdk, viaHttp, 'SDK and HTTP');
  const packed = JSON.parse(engine.verify_gcode_receipt_json(bytes, '{}'));
  assert.deepEqual(answer(packed), viaHttp, 'packed Rust and HTTP');
  assert.equal(packed.report.overrideActive, false);
  assert.deepEqual(answer(browser(bytes)), viaHttp, 'browser and HTTP');
  return viaHttp;
}

test('P0-05: all 24 combinations of nozzle, material and headers agree, receipt ids included', async () => {
  let cases = 0;
  for (const nozzle of ['0.4', '0.6']) {
    for (const material of ['PLA', 'PETG', 'TPU']) {
      for (const filamentHeader of [true, false]) {
        for (const nozzleHeader of [true, false]) {
          const read = await threeWays(archive({ nozzle, material, filamentHeader, nozzleHeader }));
          const label = `${nozzle} ${material} filament=${filamentHeader} nozzle=${nozzleHeader}`;
          assert.deepEqual(read.nozzle, four(Number(nozzle)), label);
          assert.deepEqual(read.polymers, four(material), label);
          cases += 1;
        }
      }
    }
  }
  assert.equal(cases, 24);
});

test('P0-05: a header nozzle that differs from the archive wins on every surface', async () => {
  for (const filamentHeader of [true, false]) {
    const read = await threeWays(
      archive({ nozzle: '0.6', material: 'PLA', filamentHeader, nozzleHeader: true, headerNozzle: '0.4' }),
    );
    assert.deepEqual(read.nozzle, four(0.4));
  }
});

test('a head limit only the archive gives counts the same on every surface', async () => {
  // Orca's command line writes the first head's limit into the G-code and leaves the others to the archive.
  const pack = (limits) => zipOf({
    'Metadata/project_settings.config': JSON.stringify({
      printer_model: 'Snapmaker U1', nozzle_diameter: four('0.6'), filament_type: four('PLA'),
      filament_max_volumetric_speed: limits,
    }),
    'Metadata/plate_1.gcode':
      `; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n; filament_max_volumetric_speed = 16\n${PART}`,
  });
  for (const limits of [['16', '12', '16', '14'], ['16', '20', '21', '22']]) {
    const bytes = pack(limits);
    await threeWays(bytes);
    for (const [name, report] of [
      ['page', browser(bytes).report],
      ['cockpit', (await runner.run('verify', { bytes })).result.report],
    ]) assert.deepEqual(report.headFlowCapsMm3S, limits.map(Number), name);
  }
});

test('a missing size cannot shift the other heads or turn into a shared nozzle', async () => {
  const options = { polymers: four('PLA') };
  const info = { archiveNozzlesMm: [0.6], archivePolymers: four('PLA') };
  for (const header of ['0.4,,0.6,0.4', '0.6;"";0.6;0.6']) {
    const raw = Buffer.from(`; nozzle_diameter = ${header}\n${PART}`);
    const archived = zipOf({
      'Metadata/project_settings.config': JSON.stringify({
        printer_model: 'Snapmaker U1', nozzle_diameter: four('0.6'), filament_type: four('PLA'),
      }),
      'Metadata/plate_1.gcode': raw,
    });
    const actual = JSON.parse(engine.verify_gcode_bytes(raw, JSON.stringify(archiveSettings(info))));
    assert.deepEqual(actual.headNozzleMm, [header[2] === '4' ? 0.4 : 0.6, null, 0.6, header.endsWith('4') ? 0.4 : 0.6]);
    assert.equal(actual.overrideActive, false);
    assert.deepEqual(actual, browser(archived).report);
    const warning = /Head 2 unknown, Head 3 0\.6 mm, Head 4 0\.[46] mm/;
    for (const bytes of [raw, archived]) {
      await assert.rejects(sdk.verify(bytes, options), warning);
      for (const method of ['verify', 'verify-live', 'audit-run'])
        await assert.rejects(runner.run(method, { bytes, ...options }), warning);
    }
    await assert.rejects(runner.run('verify-slice', { bytes: archived, ...options }), warning);
  }
  const named = Buffer.from('; nozzle_diameter = 0.4,0.6,0.4,0.6\n; filament_type = PLA;PLA;PLA;PLA\n' + PART);
  assert.deepEqual((await sdk.verify(named)).report.headNozzleMm, [0.4, 0.6, 0.4, 0.6]);
});

test('P0-05: the SDK names the plate it checked, and takes a chosen nozzle over the file', async () => {
  const bytes = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: false, nozzleHeader: false, plates: 3 });
  const second = await sdk.verify(bytes, { plate: 2 });
  assert.deepEqual(
    [second.plateIndex, second.plateCount, second.checkedScope, second.plateScope],
    [2, 3, 'single_plate', 'partial'],
  );
  await assert.rejects(sdk.verify(bytes, { plate: 4 }), /Plate 4 not found/);
  const chosen = await sdk.verify(bytes, { nozzleMm: 0.4 });
  assert.deepEqual(chosen.report.headNozzleMm, four(0.4));
});

test('S-21: the SDK wraps split, move and run audit', async () => {
  const project = await sdk.sample('support-bridge-3mf');
  const split = await sdk.split(project, { nozzleMm: 0.6 });
  assert.ok(split.report && split.plates.every((p) => p instanceof Uint8Array && p.length > 0));
  const { output3mf } = await sdk.move(project, 1, -1);
  assert.equal((await sdk.inspectUpload(output3mf)).kind, 'project_3mf');
  await assert.rejects(sdk.move(await sdk.sample('tpu-spike'), 1, 1), /unsliced/);
  const row = JSON.stringify({ timestamp: '2026-01-01T00:00:00Z', state: 'printing', filename: 'part.gcode' });
  const audit = await sdk.auditRun(await sdk.sample('tpu-spike'), `${row}\n`);
  assert.equal(audit.passed, false);
});

// The printer reports the size of the file it was sent. For a plate taken out of a .gcode.3mf
// that is the archive's size, so the SDK has to carry it across the extraction.
const sizedTrace = (size) =>
  ['printing', 'complete']
    .map((state, i) =>
      JSON.stringify({
        state, filename: 'job.gcode.3mf', layer: 2, total_layer: 2, print_duration: 5 * (i + 1),
        filament_used: 33, bedC: 65, corexyDriftMm: 0, fileSize: size,
        e0: { error_count: 0, retry_count: 0 },
      }),
    )
    .join('\n') + '\n';
const JOB = { expectedFilename: 'job.gcode.3mf' };
const sizeCheck = (audit) => audit.checks.find((c) => c.id === 'job_file_identity');
const sha256 = (bytes) => `sha256:${createHash('sha256').update(bytes).digest('hex')}`;
const plateOf = (bytes, entry) => engine.extract_sliced_plate(bytes, entry);

/** Two plates that differ, so a wrong plate cannot pass for the chosen one. */
function twoPlates() {
  const gcode = (note) => `; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${PART}${note}`;
  return zipOf({
    'Metadata/project_settings.config': JSON.stringify({ printer_model: 'Snapmaker U1' }),
    'Metadata/plate_1.gcode': gcode(''),
    'Metadata/plate_2.gcode': gcode('; plate two\n'),
  });
}

test('auditRun: a real archive size is accepted and matches the engine reading the archive itself', async () => {
  const bytes = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: true, nozzleHeader: true });
  const inner = plateOf(bytes, 'Metadata/plate_1.gcode');
  assert.notEqual(inner.byteLength, bytes.length);
  const trace = sizedTrace(bytes.length);
  const audit = await sdk.auditRun(bytes, trace, JOB);
  assert.equal(sizeCheck(audit).passed, true, sizeCheck(audit).detail);
  assert.match(sizeCheck(audit).detail, new RegExp(`audited archive both have ${bytes.length} bytes`));
  assert.equal(audit.verdict, 'VERIFIED', JSON.stringify(audit.findings));
  // The engine given the whole archive is the reference answer.
  const whole = JSON.parse(
    engine.audit_print_run_json(bytes, new TextEncoder().encode(trace), undefined, JSON.stringify(JOB)),
  );
  assert.equal(audit.chainSha256, whole.chainSha256);
  assert.equal(audit.verdict, whole.verdict);
});

test('auditRun: the size of the plate inside an archive is rejected', async () => {
  const bytes = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: true, nozzleHeader: true });
  const inner = plateOf(bytes, 'Metadata/plate_1.gcode').byteLength;
  const audit = await sdk.auditRun(bytes, sizedTrace(inner), JOB);
  assert.equal(audit.passed, false);
  assert.equal(audit.verdict, 'FAILED');
  assert.equal(sizeCheck(audit).passed, false);
  assert.equal(
    sizeCheck(audit).detail,
    `The printer ran a file of ${inner} bytes, but the audited archive has ${bytes.length} bytes.`,
  );
});

test('auditRun: raw G-code is still compared with its own size, both ways', async () => {
  const raw = Buffer.from(`; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${PART}`);
  const right = await sdk.auditRun(raw, sizedTrace(raw.length), JOB);
  assert.equal(right.verdict, 'VERIFIED', JSON.stringify(right.findings));
  assert.match(sizeCheck(right).detail, new RegExp(`audited G-code both have ${raw.length} bytes`));
  const wrong = await sdk.auditRun(raw, sizedTrace(raw.length + 1), JOB);
  assert.equal(wrong.verdict, 'FAILED');
  assert.equal(
    sizeCheck(wrong).detail,
    `The printer ran a file of ${raw.length + 1} bytes, but the audited G-code has ${raw.length} bytes.`,
  );
});

test('auditRun: the chosen plate is audited and the whole archive is what gets sized', async () => {
  const bytes = twoPlates();
  const audit = await sdk.auditRun(bytes, sizedTrace(bytes.length), { ...JOB, plate: 2 });
  assert.equal(audit.verdict, 'VERIFIED', JSON.stringify(audit.findings));
  assert.equal(audit.gcodeSha256, sha256(plateOf(bytes, 'Metadata/plate_2.gcode')));
  assert.notEqual(audit.gcodeSha256, sha256(plateOf(bytes, 'Metadata/plate_1.gcode')));
  assert.deepEqual(
    [audit.plateIndex, audit.plateCount, audit.checkedScope, audit.plateScope],
    [2, 2, 'single_plate', 'partial'],
  );
  await assert.rejects(sdk.auditRun(bytes, sizedTrace(bytes.length), { ...JOB, plate: 3 }), /Plate 3 not found/);
});

test('auditRun: inputs are snapshotted, so later changes by the caller cannot alter the audit', async () => {
  const source = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: true, nozzleHeader: true });
  const trace = sizedTrace(source.length);
  const expected = await sdk.auditRun(source, trace, JOB);
  assert.equal(expected.verdict, 'VERIFIED', JSON.stringify(expected.findings));
  const copies = {
    'Node Buffer': (b) => Buffer.from(b),
    Uint8Array: (b) => new Uint8Array(b),
    ArrayBuffer: (b) => new Uint8Array(b).buffer,
  };
  for (const [label, make] of Object.entries(copies)) {
    const file = make(source);
    const log = make(Buffer.from(trace));
    const options = { ...JOB };
    const pending = sdk.auditRun(file, log, options);
    new Uint8Array(file.buffer ?? file, file.byteOffset ?? 0, file.byteLength).fill(0);
    new Uint8Array(log.buffer ?? log, log.byteOffset ?? 0, log.byteLength).fill(0);
    options.expectedFilename = 'other.gcode.3mf';
    const audit = await pending;
    assert.equal(audit.chainSha256, expected.chainSha256, label);
    assert.equal(audit.verdict, 'VERIFIED', label);
  }
});

test('auditRun: a telemetry record with dropped rows is INCOMPLETE, never VERIFIED', async () => {
  const bytes = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: true, nozzleHeader: true });
  const trace = sizedTrace(bytes.length);
  assert.equal((await sdk.auditRun(bytes, trace, JOB)).verdict, 'VERIFIED');
  const audit = await sdk.auditRun(bytes, trace, { ...JOB, coverage: { capturedRows: 2, omittedRows: 500 } });
  assert.equal(audit.verdict, 'INCOMPLETE', JSON.stringify(audit.findings));
  assert.equal(audit.passed, false);
  assert.match(JSON.stringify(audit.findings), /TELEMETRY_COVERAGE_TRUNCATED/);
});

test('auditRun: a caller who extracted the plate can name the size of the archive that was sent', async () => {
  const bytes = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: true, nozzleHeader: true });
  const { gcode } = await sdk.extractSlicedPlate(bytes, 'Metadata/plate_1.gcode');
  const trace = sizedTrace(bytes.length);
  const audit = await sdk.auditRun(gcode, trace, { ...JOB, containerBytes: bytes.length });
  assert.equal(audit.verdict, 'VERIFIED', JSON.stringify(audit.findings));
  // A whole archive is always sized from its own bytes, whatever the caller says.
  const whole = await sdk.auditRun(bytes, trace, { ...JOB, containerBytes: bytes.length + 1 });
  assert.equal(whole.verdict, 'VERIFIED', JSON.stringify(whole.findings));
});

test('the SDK rejects input types it cannot read instead of checking their names', async () => {
  const raw = await sdk.sample('tpu-spike');
  for (const bad of [new Blob([raw]), new DataView(new ArrayBuffer(8)), { gcode: 'G28' }, 42]) {
    await assert.rejects(sdk.verify(bad), { name: 'TypeError', message: /string, Uint8Array or ArrayBuffer/ });
    await assert.rejects(sdk.auditRun(raw, bad), { name: 'TypeError' });
  }
  // A refused input leaves the engine usable.
  assert.equal((await sdk.verify(raw)).report.verdict, 'FAIL');
});

/** The browser's own client over the real worker.js, with no thread between them. */
async function browserClient() {
  globalThis.window = {};
  const { drawplateWorker } = await import('../src/lib/drawplate.ts?client');
  const api = globalThis.window.Drawplate;
  delete globalThis.window;
  const scope = globalThis.self;
  const inside = {
    postMessage: (reply) => {
      const call = drawplateWorker.pending.get(reply.id);
      if (!call) return;
      drawplateWorker.pending.delete(reply.id);
      if (reply.ok) call.resolve(reply);
      else call.reject(new Error(reply.error));
    },
  };
  globalThis.self = inside;
  await import('../public/worker.js');
  drawplateWorker.worker = { postMessage: (data) => void inside.onmessage({ data }) };
  return { drawplateWorker, api, restore: () => (globalThis.self = scope) };
}

test('auditRun: the browser client and worker.js carry coverage, archive size and material source', async (t) => {
  const { drawplateWorker, api, restore } = await browserClient();
  t.after(restore);
  const bytes = archive({ nozzle: '0.6', material: 'PLA', filamentHeader: true, nozzleHeader: true });
  const plate = (await sdk.extractSlicedPlate(bytes, 'Metadata/plate_1.gcode')).gcode;
  const gcode = typeof plate === 'string' ? new TextEncoder().encode(plate) : plate;
  const trace = new TextEncoder().encode(sizedTrace(bytes.length));
  const coverage = { capturedRows: 2, omittedRows: 500 };
  // A plate that says nothing about its heads, and one whose type and preset disagree.
  const bare = new TextEncoder().encode(PART);
  const split = new TextEncoder().encode(
    `; filament_type = PLA;PLA;PLA;PLA\n; filament_settings_id = ${four('"Generic PETG"').join(';')}\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${PART}`,
  );
  const sourceArchive = { nozzlesMm: four(0.6), polymers: four('PLA') };
  for (const [label, run] of [
    ['client', async (file, extra) => (await drawplateWorker.auditPrintRun({ gcodeBytes: file, telemetryBytes: trace, ...JOB, ...extra })).audit],
    ['window.Drawplate', async (file, extra) => (await api.auditRun({ gcodeBytes: file, telemetryBytes: trace, ...JOB, ...extra })).audit],
  ]) {
    const cut = await run(bytes, { coverage });
    assert.equal(cut.verdict, 'INCOMPLETE', `${label}: ${cut.verdict}`);
    assert.match(JSON.stringify(cut.findings), /TELEMETRY_COVERAGE_TRUNCATED/, label);
    assert.equal(cut.chainSha256, (await sdk.auditRun(bytes, trace, { ...JOB, coverage })).chainSha256, label);

    const extracted = await run(gcode, { containerBytes: bytes.length });
    assert.equal(extracted.verdict, 'VERIFIED', `${label}: ${JSON.stringify(extracted.findings)}`);
    assert.equal(extracted.chainSha256, (await sdk.auditRun(gcode, trace, { ...JOB, containerBytes: bytes.length })).chainSha256, label);

    const fromArchive = await run(bare, { sourceArchive, containerBytes: bytes.length });
    assert.equal(fromArchive.verdict, 'VERIFIED', `${label}: ${JSON.stringify(fromArchive.findings)}`);

    // A named profile reaches the engine from every entry point.
    const preset = { ...JOB, preset: 'u1-0.4-stock' };
    const named = await run(bytes, preset);
    assert.equal(named.chainSha256, (await sdk.auditRun(bytes, trace, preset)).chainSha256, label);
    assert.notEqual(named.chainSha256, (await run(bytes, {})).chainSha256, label);

    // Filaments read from a printer leave a file's own conflict open. A person's choice settles it.
    const chosen = { polymers: four('PLA'), nozzleMm: 0.6, containerBytes: bytes.length };
    assert.equal((await run(split, chosen)).verdict, 'VERIFIED', label);
    const read = await run(split, { ...chosen, inferredMaterials: 'live' });
    assert.equal(read.verdict, 'FAILED', label);
    assert.match(JSON.stringify(read.findings), /did not pass Drawplate verification \(INCOMPLETE/, label);
  }
});

test('a blank or quoted nozzle header gives way to the next one, in the SDK as in the server', async () => {
  const options = { polymers: four('PLA') };
  for (const blank of [';;;', '"";"";"";""', ',,,', '']) {
    const bytes = Buffer.from(`; nozzle_diameter = ${blank}\n${PART}; nozzle_diameter = 0.6,0.6,0.6,0.6\n`);
    const viaSdk = answer(await sdk.verify(bytes, options));
    assert.deepEqual(viaSdk, answer((await runner.run('verify', { bytes, ...options })).result), JSON.stringify(blank));
  }
});

test('Carbon M2: corrupt ZIP64 archive fails closed instead of silently assuming 0.4 mm', async () => {
  // Craft a minimal archive whose EOCD declares ZIP64 (0xFFFF / 0xFFFFFFFF) without a valid locator.
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0xffff, 10);
  eocd.writeUInt32LE(0xffffffff, 16);
  const { convertNozzle } = await import('../src/lib/projectNozzle.ts');
  await assert.rejects(() => convertNozzle(eocd), /unreadable settings/);
  await assert.rejects(() => sdk.convert(eocd, {}), /unreadable settings/);
});
