import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { createOpenedFiles, openedLine } from '../src/lib/openedFiles.ts';
import {
  advisoryText,
  plateBook,
  plateLabel,
  nextPlate,
  plateOutcome,
  plateSummary,
  reviewNotes,
  verifiedRepair,
} from '../src/lib/plateChecks.ts';
import { reportFile } from '../src/lib/reportFile.ts';

const plates = [1, 2].map((index) => ({ index, entryName: `Metadata/plate_${index}.gcode` }));
const files = () => {
  const opened = createOpenedFiles('test');
  const put = (bytes) => {
    const file = new File([bytes], 'same.gcode.3mf');
    opened.remember(file);
    return opened.find(file);
  };
  return { opened, first: put('first'), next: put('next') };
};

test('manual settings belong only to the selected plate of the exact open file', () => {
  const { first, next } = files();
  const settings = { nozzleMm: 0.6, polymers: ['TPU', 'PETG', 'PLA', 'PLA'] };
  const entry = plates[0].entryName;
  plateBook(first).choices.set(entry, settings);
  plateBook(first).selected = plates[1].entryName;
  assert.equal(plateBook(next).selected, undefined);
  assert.equal(plateBook(first).selected, plates[1].entryName);
  assert.equal(plateBook(first).choices.get(plates[1].entryName), undefined);
  assert.equal(plateBook(next).choices.get(entry), undefined);
  assert.deepEqual(plateBook(first).choices.get(entry), settings);
  assert.equal(plateOutcome({ verdict: 'PASS' }, true), 'custom');
  assert.equal(plateOutcome({ verdict: 'PASS' }, true, { verdict: 'FAIL' }), 'failed');
  assert.equal(plateOutcome({ verdict: 'FAIL' }, true), 'failed');
  assert.equal(plateOutcome({ verdict: 'PASS', layer1BoundsMm: [5, 30, 100, 100] }, false), 'failed');
});

test('switching plates retains failures and unreadable siblings in the open file list', () => {
  const { first, opened } = files();
  const marks = plateBook(first).outcomes;
  assert.equal(plateLabel(plates[1], marks), 'Plate 2 unchecked');
  assert.equal(nextPlate(plates, plates[0], marks).label, 'Check Plate 2');
  marks.set(plates[0].entryName, 'passed');
  for (const [state, words] of [
    ['unchecked', 'unchecked'], ['failed', 'needs attention'], ['unreadable', 'could not be read'],
    ['incomplete', 'not fully checked'], ['custom', 'checked with your settings'], ['notes', 'passed with notes'],
  ]) {
    marks.set(plates[1].entryName, state);
    const label = plateSummary(plates, marks);
    assert.equal(label, `Plate 1 passed, Plate 2 ${words}`);
    opened.note(first.file, { label });
    const display = openedLine(opened.find(first.file));
    assert.ok(display.endsWith(label));
    assert.doesNotMatch(display, /Ready to print|receipt/);
  }
  const third = { index: 3, entryName: 'Metadata/plate_3.gcode' };
  marks.set(third.entryName, 'failed');
  marks.delete(plates[1].entryName);
  assert.equal(nextPlate([...plates, third], plates[0], marks).label, 'Review Plate 3');
  const advisory = { code: 'PRIME_TOWER_MIXED_MATERIAL_RISK' };
  const withNotes = { verdict: 'PASS', advisories: [advisory, advisory] };
  assert.equal(plateOutcome(withNotes, false), 'notes');
  assert.equal(reviewNotes(withNotes).length, 1);
  assert.match(reviewNotes(withNotes)[0], /prime tower/);
  marks.set(plates[1].entryName, 'notes');
  assert.equal(nextPlate(plates, plates[0], marks), undefined);
});

test('a proposed patch stays unavailable until its own preview passes on the same bytes and policy', () => {
  const report = { verdict: 'PASS' };
  const receipt = {
    receiptId: 'copy',
    claim: { verdict: 'PASS', input: { sha256: 'abc' }, policySha256: 'policy', incompleteCoverage: false },
  };
  const patch = { changed: true, afterReport: report, afterReceipt: receipt };
  const preview = { meta: { report }, receipt };
  assert.equal(verifiedRepair(patch), false);
  assert.equal(verifiedRepair(patch, preview), true);
  assert.equal(verifiedRepair({ ...patch, changed: false }, preview), false);
  for (const change of [
    (p) => { p.meta.report.verdict = 'FAIL'; },
    (p) => { p.meta.report.layer1BoundsMm = [15, 25, 30, 35]; },
    (p) => { p.receipt.claim.verdict = 'INCOMPLETE'; },
    (p) => { p.receipt.claim.incompleteCoverage = true; },
    (p) => { p.receipt.claim.input.sha256 = 'other'; },
    (p) => { p.receipt.claim.policySha256 = 'other'; },
    (p) => { p.receipt.receiptId = 'other'; },
  ]) {
    const changed = structuredClone(preview);
    change(changed);
    assert.equal(verifiedRepair(patch, changed), false, String(change));
  }
});

test('plate receipt exports name the checked member while keeping the original receipt intact', () => {
  const receipt = { receiptId: 'plate-one', claim: { input: { sha256: 'plate-sha' } } };
  const plate = { number: 1, total: 2, entryName: plates[0].entryName };
  const output = reportFile({
    role: 'original', file: 'Test.gcode.3mf', receipt, report: { verdict: 'PASS' },
    plate, customSettings: true,
  });
  assert.equal(output.name, 'Test-plate-1.original.receipt.json');
  const saved = JSON.parse(output.text);
  assert.deepEqual(saved.artifact.plate, plate);
  assert.equal(saved.artifact.customSettings, true);
  assert.deepEqual(saved.claim, receipt.claim);
  assert.equal(saved.receiptId, receipt.receiptId);
});

test('every note the engine can send has its own plain words', () => {
  const src = new URL('../../crates/drawplate-u1-core/src/gcode_verify/', import.meta.url);
  const codes = new Set(
    fs.readdirSync(src, { recursive: true })
      .filter((name) => name.endsWith('.rs'))
      .flatMap((name) => [...fs.readFileSync(new URL(name, src), 'utf8').matchAll(/&mut self\.advisories,[^"]*"([A-Z][A-Z0-9_]+)"/g)])
      .map((m) => m[1]),
  );
  assert.ok(codes.has('HEAT_TIMED_NOT_WAITED') && codes.has('SWAP_TRAVEL_NOT_LIFTED'), [...codes].join());
  const fallback = advisoryText('NOT_A_REAL_CODE');
  assert.deepEqual([...codes].filter((code) => advisoryText(code) === fallback), []);
});
