#!/usr/bin/env node
/**
 * Drawplate Zero-Drift Truth Gate (Ratchet Enforcer)
 *
 * Single machine-checked authority proving that code, fixtures, docs, UI copy,
 * CSP, read-only printer boundaries, and tests all agree with `spec/facts.json`.
 *
 * Usage:
 *   node scripts/drawplate-truth-gate.mjs              # Fast static + parity checks
 *   node scripts/drawplate-truth-gate.mjs --artifacts  # Static checks + the built web app and its offline copy (build both first)
 *   node scripts/drawplate-truth-gate.mjs --full       # Static checks + Rust, proofs, a fresh browser engine, web build, offline copy, all tests
 *   node scripts/drawplate-truth-gate.mjs --links      # Static checks + every public project link opens signed out (needs the network)
 *   node scripts/drawplate-truth-gate.mjs --counted <fact> <file>
 *                                                      # Only compares the test count in saved test output with spec/facts.json
 *
 * Ratchet Law: every issue caught by an audit or live U1 run MUST become a
 * permanent assertion in this file so that class of bug can never recur.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { gunzipSync, inflateRawSync } from 'node:zlib';
import { compressOffline, packOffline, withoutHomeFolder } from './build-offline.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const FULL = process.argv.includes('--full');
const ARTIFACTS = FULL || process.argv.includes('--artifacts');
const LINKS = process.argv.includes('--links');

const failures = [];
const checks = [];

function check(name, fn) {
  try {
    fn();
    checks.push({ name, ok: true });
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    checks.push({ name, ok: false, msg });
    failures.push(`[FAIL] ${name}: ${msg}`);
  }
}

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

function read(rel) {
  return fs.readFileSync(path.join(ROOT, rel), 'utf8');
}

function walkFiles(dirRel, exts, out = []) {
  const abs = path.join(ROOT, dirRel);
  if (!fs.existsSync(abs)) return out;
  for (const ent of fs.readdirSync(abs, { withFileTypes: true })) {
    if (ent.name === 'node_modules' || ent.name === 'dist' || ent.name === 'pkg' || ent.name === 'target') {
      continue;
    }
    const rel = path.join(dirRel, ent.name);
    if (ent.isDirectory()) {
      walkFiles(rel, exts, out);
    } else if (exts.some((ext) => ent.name.endsWith(ext))) {
      out.push(rel);
    }
  }
  return out;
}

const git = (args, env = {}) =>
  execFileSync('git', args, { cwd: ROOT, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, ...env } });

/** How many tests passed, from what `cargo test` or `node --test` printed. */
function passedIn(out) {
  const rust = [...out.matchAll(/(\d+)\s+passed;\s+0\s+failed/g)];
  if (rust.length) return rust.reduce((sum, m) => sum + Number(m[1]), 0);
  return Number(out.match(/[#ℹ]\s*pass\s+(\d+)/)?.[1] ?? 0);
}

const facts = JSON.parse(read('spec/facts.json'));

// CI runs each test suite once and saves what it printed. This holds that against the published count.
if (process.argv.includes('--counted')) {
  const [fact, file] = process.argv.slice(process.argv.indexOf('--counted') + 1);
  const want = facts.verification[fact];
  const got = passedIn(fs.readFileSync(file, 'utf8'));
  if (!Number.isInteger(want) || got !== want) {
    console.error(`[FAIL] ${got} tests passed, and spec/facts.json ${fact} says ${want}. Update spec/facts.json and JUDGE_60S_PROOF.md together.`);
    process.exit(1);
  }
  console.log(`[PASS] ${got} tests passed, as spec/facts.json ${fact} says`);
  process.exit(0);
}

const orcaProofJson = JSON.parse(read('fixtures/peel_test/orca_2_4_2_verify_proof.json'));

// 1. Facts <-> Fixture Proof JSON parity
check('facts.json matches fixtures/peel_test/orca_2_4_2_verify_proof.json', () => {
  const a = orcaProofJson.partA_plaSupports;
  const b = orcaProofJson.partB_petgRelease;
  assert(Math.abs(a.totalEstimatedGrams - facts.peelProof.partAGrams) < 0.02, `Part A grams mismatch`);
  assert(a.layerCount === facts.peelProof.partAArchivedReportedLayers, `Part A archived layer count mismatch`);
  assert(facts.peelProof.partALayers === 120, `Part A actual layer count must be 120`);
  assert(Math.abs(b.totalEstimatedGrams - facts.peelProof.partBGrams) < 0.02, `Part B grams mismatch`);
  assert(b.layerCount === facts.peelProof.partBArchivedReportedLayers, `Part B archived layer count mismatch`);
  assert(facts.peelProof.partBLayers === 120, `Part B actual layer count must be 120`);
  assert(b.toolchangeCount === facts.peelProof.partBSwaps, `Part B swaps mismatch`);
  const h2 = b.featureExtrusion.heads.find((h) => h.head === 2);
  assert(h2 && h2.modelMm3 === facts.peelProof.partBHead2ModelMm3, `Part B Head 2 model mm3 mismatch`);
  assert(
    Math.abs(h2.supportInterfaceMm3 - facts.peelProof.partBHead2SupportInterfaceMm3) < 0.1,
    `Part B Head 2 interface mm3 mismatch`
  );
  assert(
    Math.abs(h2.primeTowerMm3 - facts.peelProof.partBHead2PrimeTowerMm3) < 0.1,
    `Part B Head 2 prime tower mm3 mismatch`
  );
  assert(
    Math.abs(h2.otherMm3 - facts.peelProof.partBHead2OtherMm3) < 0.1,
    `Part B Head 2 other mm3 mismatch`
  );
});

// 2. Docs parity against facts.json (prevent stale counts, layer heights, & overclaims)
check('README.md agrees with facts.json (layer height, weight causes, PETG routing)', () => {
  const readme = read('README.md');
  assert(readme.includes('0.20 mm'), 'README.md must disclose effective 0.20 mm layer height');
  assert(readme.includes('5,809'), 'README.md must disclose Part B larger support body alongside prime tower');
  assert(readme.includes('144.9 mm³'), 'README.md must disclose Head 2 PETG prime tower extrusion');
  assert(!/exclusively to support/i.test(readme), 'README.md must not claim PETG goes exclusively to support interface');
});

check('JUDGE_60S_PROOF.md test count and layer height agree with facts.json', () => {
  const proof = read('JUDGE_60S_PROOF.md');
  const expectedTests = `\`${facts.verification.workspacePassingTests}\` tests`;
  assert(
    proof.includes(expectedTests),
    `JUDGE_60S_PROOF.md must report ${expectedTests} (matches spec/facts.json)`
  );
  assert(proof.includes('0.20 mm'), 'JUDGE_60S_PROOF.md must disclose 0.20 mm effective layer height');
  assert(
    proof.includes(`\`${facts.verification.cockpitTestCount}/${facts.verification.cockpitTestCount}\``),
    `JUDGE_60S_PROOF.md must report ${facts.verification.cockpitTestCount}/${facts.verification.cockpitTestCount} cockpit tests`
  );
  assert(
    proof.includes(`\`${facts.verification.webTestCount}/${facts.verification.webTestCount}\``),
    `JUDGE_60S_PROOF.md must report ${facts.verification.webTestCount}/${facts.verification.webTestCount} web tests`
  );
  for (const [, n] of proof.matchAll(/`(\d+)`\s+Cockpit\b/g)) {
    assert(Number(n) === facts.verification.cockpitTestCount, `JUDGE_60S_PROOF.md has stale Cockpit test count ${n} != ${facts.verification.cockpitTestCount}`);
  }
  for (const [, n] of proof.matchAll(/`(\d+)`\s+Web\b/g)) {
    assert(Number(n) === facts.verification.webTestCount, `JUDGE_60S_PROOF.md has stale Web test count ${n} != ${facts.verification.webTestCount}`);
  }
  for (const [, n] of proof.matchAll(/`(\d+)`\s+Rust\b/g)) {
    assert(Number(n) === facts.verification.workspacePassingTests, `JUDGE_60S_PROOF.md has stale Rust test count ${n} != ${facts.verification.workspacePassingTests}`);
  }
  // Receipts: the engine's ruleset, the live TPU receipt and the label on the archived ones.
  const { ruleset, tpuSpikeReceiptId, archivedPeelTestRuleset } = facts.receipts;
  const engineRuleset = Number(read('crates/drawplate-u1-core/src/receipt.rs').match(/RECEIPT_RULESET: u32 = (\d+);/)?.[1]);
  assert(engineRuleset === ruleset, `receipt.rs ruleset ${engineRuleset} != spec/facts.json receipts.ruleset ${ruleset}`);
  assert(proof.includes(tpuSpikeReceiptId), `JUDGE_60S_PROOF.md must show ${tpuSpikeReceiptId}`);
  for (const id of ['aac34bd7', '055ff149']) {
    assert(
      proof.includes(`historical ruleset ${archivedPeelTestRuleset} receipt \`sha256:${id}`),
      `JUDGE_60S_PROOF.md must label archived receipt ${id} as historical ruleset ${archivedPeelTestRuleset}`
    );
  }
  assert(
    read('web/src/data/orcaProof.ts').includes(`receiptRuleset: ${archivedPeelTestRuleset},`),
    'orcaProof.ts must label the archived receipts with their ruleset'
  );
  // A software proof must never read as a printed part.
  if (!facts.finishThePart.physicallyPrintTested) {
    for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', 'docs/api.md']) {
      assert(/software-proven, NOT yet physically print-tested/i.test(read(rel)), `${rel} must say Finish the Part is not print-tested`);
    }
  }
});

check('docs/limitations.md discloses non-model PETG routing and SM_PRINT_AUTO_FEED preload_finish caveat', () => {
  const lim = read('docs/limitations.md');
  assert(!/exclusively to support/i.test(lim), 'docs/limitations.md must not claim PETG goes exclusively to support');
  assert(lim.includes('0.0 mm³'), 'docs/limitations.md must state 0.0 mm³ model extrusion');
  assert(lim.includes('SM_PRINT_AUTO_FEED'), 'docs/limitations.md must disclose SM_PRINT_AUTO_FEED caveat');
  assert(lim.includes('preload_finish'), 'docs/limitations.md must document preload_finish vs load_finish');
  for (const stale of [
    'awaiting physical print photos',
    'No swap duration has been measured',
    'mock U1 only',
  ]) {
    assert(!lim.includes(stale), `Stale contradiction "${stale}" found in docs/limitations.md`);
  }
  for (const rel of [
    'README.md',
    'docs/api.md',
    'cockpit/server.mjs',
    'cockpit/mcp.mjs',
    '.github/workflows/ci.yml',
    '.agents/skills/drawplate-zero-drift/SKILL.md',
  ]) {
    const txt = read(rel);
    assert(!/16-case|16 offline proofs|16\/16 offline/i.test(txt), `Stale 16-proof string found in ${rel}`);
  }
});

check('Demo telemetry disclosure matches docs/provenance.md (Synthetic vs Recorded)', () => {
  const demo = JSON.parse(read(facts.demoTelemetry.path));
  const prov = read('docs/provenance.md');
  if (facts.demoTelemetry.isSynthetic) {
    assert(
      /synthetic/i.test(demo.disclaimer),
      `${facts.demoTelemetry.path} disclaimer must explicitly say "Synthetic"`
    );
    assert(/synthetic/i.test(prov), 'docs/provenance.md must explicitly say "Synthetic"');
  }
});

check('No unmeasured "5s swap" hardware claim in code or docs', () => {
  const targets = [
    'README.md',
    'JUDGE_60S_PROOF.md',
    'docs/limitations.md',
    'docs/provenance.md',
    ...walkFiles('crates', ['.rs']),
    ...walkFiles('web/src', ['.ts', '.tsx']),
  ];
  for (const rel of targets) {
    const txt = read(rel);
    assert(!/\b5s swap\b/i.test(txt), `Unmeasured "5s swap" claim found in ${rel}`);
    // It was also written into every exported project as a setting, where no reader would see it.
    assert(!/swap_time_sec\\?"\s+value=/.test(txt), `${rel} writes an unmeasured swap_time_sec into a project`);
  }
});

check('web/src/data/orcaProof.ts matches facts.json and discloses 0.20 mm layer height', () => {
  const ts = read('web/src/data/orcaProof.ts');
  assert(ts.includes('0.20 mm'), 'web/src/data/orcaProof.ts comment must note 0.20 mm layer height');
  assert(ts.includes(`totalGrams: ${facts.peelProof.partAGrams}`), 'orcaProof.ts Part A grams mismatch');
  assert(ts.includes(`totalGrams: ${facts.peelProof.partBGrams}`), 'orcaProof.ts Part B grams mismatch');
  assert(
    ts.includes(`head2SupportInterfaceMm3: ${facts.peelProof.partBHead2SupportInterfaceMm3}`),
    'orcaProof.ts Head 2 interface mm3 mismatch'
  );
});

// The sealed exam is one published number in five places. It may only say what the result table adds up to.
function readCsv(text) {
  const rows = [];
  let row = [''];
  let quoted = false;
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i];
    if (quoted && c === '"' && text[i + 1] === '"') row[row.length - 1] += text[(i += 1)];
    else if (c === '"') quoted = !quoted;
    else if (!quoted && c === ',') row.push('');
    else if (!quoted && c === '\n') {
      rows.push(row);
      row = [''];
    } else row[row.length - 1] += c;
  }
  const [names, ...data] = rows;
  return data.map((cells) => {
    assert(cells.length === names.length, `Broken row in the result table: ${cells[0]}`);
    return Object.fromEntries(names.map((name, i) => [name, cells[i]]));
  });
}

check('Accuracy: the result table in fixtures/accuracy adds up to spec/facts.json', () => {
  const a = facts.accuracy;
  const same = (got, want, what) => assert(got === want, `${what}: the table gives ${got}, spec/facts.json says ${want}`);
  const table = readCsv(read(a.tablePath));
  const count = (test) => table.filter(test).length;
  const isRight = (label, r) => (label === 'must pass' && r.verdict === 'PASS') || (label === 'must fail' && r.verdict === 'FAIL');
  const unsure = table.filter((r) => r.label === 'unsure');
  same(new Set(table.map((r) => r.id)).size, a.files, 'files');
  same(table.length, a.files, 'rows');
  same(count((r) => r.label === 'must pass'), a.mustPass, 'mustPass');
  same(count((r) => r.label === 'must pass' && isRight(r.label, r)), a.mustPassRight, 'mustPassRight');
  same(count((r) => r.label === 'must fail'), a.mustFail, 'mustFail');
  same(count((r) => r.label === 'must fail' && isRight(r.label, r)), a.mustFailRight, 'mustFailRight');
  same(unsure.length, a.unsure, 'unsure');
  same(unsure.filter((r) => r.verdict === 'FAIL').length, a.unsureFailed, 'unsureFailed');
  same(a.mustPass + a.mustFail, a.counted, 'counted');
  same(a.counted + a.unsure, a.files, 'counted and unsure');
  same(count((r) => isRight(r.label, r)), a.right, 'right');
  same(`${((100 * a.right) / a.counted).toFixed(2)}%`, a.pct, 'pct');
  same(count((r) => isRight(r.group === 'E_bad' ? 'must fail' : 'must pass', r)), a.rightIfNothingLeftOut, 'rightIfNothingLeftOut');
  same(count((r) => !['PASS', 'FAIL'].includes(r.verdict)), 0, 'rows without an answer');
  // The published reason for the wrong answers: good mixed-material plates (stacked travel past Y=271, and side-by-side PLA+TPU prime-tower ramming flow).
  const failed = (r) => r.failures.split(' ').filter(Boolean);
  for (const r of table) assert((r.verdict === 'FAIL') === failed(r).length > 0, `${r.id} says ${r.verdict} with the failures "${r.failures}"`);
  const missed = table.filter((r) => r.label !== 'unsure' && !isRight(r.label, r));
  const stacked = (r) => /^E_mixed_\w+-base-\w+-top_\d\d$/.test(r.id);
  const sidePlaTpu = (r) => /^E_mixed_pla-tpu_\d\d$/.test(r.id);
  const missedStacked = a.missedStacked ?? a.missed;
  const missedStackedFlow = a.missedStackedOverFlowLimit ?? a.missedOverFlowLimit;
  const missedSideFlow = a.missedSideBySideFlow ?? 0;
  same(missed.length, a.missed, 'missed');
  same(missedStacked + missedSideFlow, a.missed, 'missedStacked + missedSideBySideFlow');
  same(missedStackedFlow + missedSideFlow, a.missedOverFlowLimit, 'missedStackedOverFlowLimit + missedSideBySideFlow');
  const gotStacked = missed.filter(stacked);
  const gotSide = missed.filter((r) => !stacked(r));
  same(gotStacked.length, missedStacked, 'missedStacked');
  same(gotSide.length, missedSideFlow, 'missedSideBySideFlow');
  for (const r of gotStacked) assert(r.label === 'must pass' && failed(r).includes('OUT_OF_ENVELOPE'), `${r.id} is a stacked wrong answer of another kind than ${a.docPath} describes`);
  for (const r of gotSide) assert(r.label === 'must pass' && sidePlaTpu(r) && failed(r).join(' ') === 'VOLUMETRIC_OVERFLOW', `${r.id} is a side-by-side wrong answer of another kind than ${a.docPath} describes`);
  same(gotStacked.filter((r) => failed(r).includes('VOLUMETRIC_OVERFLOW')).length, missedStackedFlow, 'missedStackedOverFlowLimit');
  same(missed.filter((r) => failed(r).includes('VOLUMETRIC_OVERFLOW')).length, a.missedOverFlowLimit, 'missedOverFlowLimit');
  assert(missed.every((r) => failed(r).every((c) => ['OUT_OF_ENVELOPE', 'VOLUMETRIC_OVERFLOW'].includes(c))), 'A wrong answer has a reason nobody described');
  same(count((r) => stacked(r) && r.label !== 'unsure'), a.stackedCounted, 'stackedCounted');
  same(count((r) => stacked(r) && r.label !== 'unsure' && isRight(r.label, r)), a.stackedRight, 'stackedRight');
  // Every planted defect was found for what it is: one exact code, as a failure, that its healthy base did not have.
  const codeFor = {
    nozzle: 'EXCESSIVE_TEMPERATURE', bed: 'EXCESSIVE_TEMPERATURE', cold: 'COLD_EXTRUSION', impossible_bed_mix: 'IMPOSSIBLE_BED_WINDOW',
    flow: 'VOLUMETRIC_OVERFLOW', flowmild: 'VOLUMETRIC_OVERFLOW', e5: 'LAYER_FLOW_EXCESS', blob: 'BLOB_ON_PART',
    offbed: 'OUT_OF_ENVELOPE', plunge: 'TRAVEL_THROUGH_DEPOSITED_PART', lowfirst: 'NOZZLE_ON_BED', inair: 'PRINTS_IN_AIR',
    afterend: 'PRINTS_AFTER_JOB_END', truncate: 'PROGRAM_TRUNCATED',
  };
  const row = new Map(table.map((r) => [r.id, r]));
  const defects = table.filter((r) => r.group === 'E_bad');
  let freshReasons = 0;
  for (const r of defects) {
    const code = codeFor[r.kind];
    assert(code && r.id.endsWith(`_${r.kind}`), `${r.id} has the unknown kind "${r.kind}"`);
    assert(failed(r).includes(code), `${r.id} did not fail with ${code}`);
    if (r.kind === 'impossible_bed_mix') {
      assert(!r.base, `${r.id} has a base row`);
      freshReasons += 1;
    } else {
      const base = row.get(r.base);
      assert(base?.label === 'must pass', `${r.id} has no healthy base`);
      if (!failed(base).includes(code)) freshReasons += 1;
      else assert(stacked(base) && code === 'OUT_OF_ENVELOPE', `${r.id} shares ${code} with non-stacked base ${r.base}`);
    }
  }
  same(freshReasons, a.mustFailFreshReason ?? a.mustFail, 'mustFailFreshReason');
  assert([...new Set(defects.map((r) => r.kind))].sort().join() === Object.keys(codeFor).sort().join(), 'The planted kinds are not the ones this gate knows');
  same(Object.keys(codeFor).length, a.defectKinds, 'defectKinds');
  assert(table.every((r) => (r.group === 'E_bad') === Boolean(r.kind)), 'Only a planted defect has a kind');
  // No label was changed after the seal.
  for (const r of table) assert(r.label === r.sealed_label, `${r.id} changed label after the seal`);
  const four = table.filter((r) => r.group === 'E_multi' && r.heads === '4');
  same(four.length, a.fourHeadTowerPastPrintableArea.examSlices, 'examSlices');
  same(four.filter((r) => r.prime_tower === 'past').length, a.fourHeadTowerPastPrintableArea.examPast, 'examPast');
  // The hash list names exactly the files in the table, and the set's own records. A cut-off file is loose G-code,
  // the plates that were sliced with a defect have a folder of their own, and every other file is an archive.
  const shape = (r) => {
    if (r.group !== 'E_bad') return `files/${r.group}/${r.id}/out.gcode.3mf`;
    if (r.kind === 'impossible_bed_mix') return /^files\/E_bad\/bedmix_\d\d\/out\.gcode\.3mf$/;
    return `files/E_bad/${r.id}${r.kind === 'truncate' ? '.gcode' : '.gcode.3mf'}`;
  };
  for (const r of table) {
    const want = shape(r);
    assert(want instanceof RegExp ? want.test(r.path) : r.path === want, `${r.id} has the path ${r.path}`);
  }
  const hashed = read('fixtures/accuracy/manifest.sha256').trim().split('\n').map((l) => l.match(/^[0-9a-f]{64} {2}(\S+)$/)?.[1]);
  const records = ['results.csv', 'seal.json', 'jobs.json', 'dropped.json', 'audit.json', 'bad.json', 'bad_refused.json'];
  assert(hashed.sort().join() === [...table.map((r) => r.path), ...records].sort().join(), 'manifest.sha256 does not name the files in the result table');
  // Nothing in the folder says whose computer it came from, and no print file is in it.
  const files = walkFiles('fixtures/accuracy', ['']);
  assert(files.length >= 12, `Expected >= 12 files in fixtures/accuracy, got ${files.length}`);
  // A root with no name after it passes: the exam's own scripts look for such roots to find leaks.
  for (const rel of files) {
    const baseName = path.basename(rel);
    const text = read(rel);
    const folder = text.match(/(?:^|[^\w.$])((?:~|\/(?:Users|home|root|Applications|Library|Volumes|private|tmp|var|opt|usr|etc|mnt))\/(?=[\p{L}\p{N}_.$@{<%*-])|[A-Za-z]:\\\w)/mu);
    assert(!folder, `${baseName} holds the absolute path ${folder?.[1]}`);
    assert(!/\.(?:gcode|3mf|stl)$/i.test(baseName), `${baseName} is a print file`);
  }
});

check('Accuracy: docs/accuracy.md shows the answers of the graded faults as they were measured', () => {
  const a = facts.accuracy;
  const table = readCsv(read(a.sensitivity.tablePath));
  const controls = table.filter((r) => r.axis === 'control');
  assert(table.length === a.sensitivity.files && controls.length === a.sensitivity.controls && table.length - controls.length === a.sensitivity.steps,
    `${a.sensitivity.tablePath} has ${table.length} rows, ${controls.length} of them untouched, and spec/facts.json says otherwise`);
  assert(controls.every((r) => r.answer === 'PASS'), 'A healthy slice under the graded faults does not pass');
  const doc = read(a.docPath).split('## How small a fault can be')[1]?.split('\n## ')[0] ?? '';
  const names = { pla04: 'PLA', tpu06: 'TPU', mix04: 'PETG-CF and PETG' };
  const heads = { flow: 'Speed of one layer', nozzle: 'Nozzle,', rear_y: 'Rearmost printed line', first_z: 'First layer', blob: 'Filament pushed out' };
  assert([...new Set(table.map((r) => r.axis))].sort().join() === ['control', ...Object.keys(heads)].sort().join(), 'The graded faults are not the ones this gate knows');
  for (const [axis, head] of Object.entries(heads)) {
    const shown = doc.split('\n\n').find((part) => part.startsWith(`| ${head}`))?.split('\n') ?? [];
    for (const [i, [base, name]] of Object.entries(names).entries()) {
      const steps = table.filter((r) => r.axis === axis && r.base === base);
      const values = steps.map((r) => String(Number(r.value))).join(' | ');
      const answers = steps.map((r) => (r.answer === 'Warning' ? 'note' : r.answer)).join(' | ');
      assert(steps.length && shown[0]?.endsWith(` | ${values} |`), `${a.docPath}: the ${axis} table must have the steps ${values}`);
      assert(shown[2 + i] === `| ${name} | ${answers} |`, `${a.docPath}: the ${axis} row of ${name} must read ${answers}`);
    }
  }
});

/**
 * The tree `crates/` will have in the next commit: what is on disk now, without ignored files. A commit
 * cannot name itself, but this hash is the same before and after it, because spec/facts.json and the docs
 * are outside `crates/`. Everything is written to a temporary folder, so the repository is not touched.
 */
function cratesTreeOnDisk() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-tree-'));
  try {
    const env = {
      GIT_INDEX_FILE: path.join(tmp, 'index'),
      GIT_OBJECT_DIRECTORY: path.join(tmp, 'objects'),
      GIT_ALTERNATE_OBJECT_DIRECTORIES: path.resolve(ROOT, git(['rev-parse', '--git-path', 'objects']).trim()),
    };
    fs.mkdirSync(env.GIT_OBJECT_DIRECTORY);
    git(['read-tree', 'HEAD'], env);
    git(['add', '-A', '--', 'crates'], env);
    return git(['write-tree', '--prefix=crates/'], env).trim();
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

check('Accuracy: the engine on disk is the engine that was measured', () => {
  const a = facts.accuracy;
  const now = cratesTreeOnDisk();
  assert(
    now === a.engineSourceTree,
    `crates/ is tree ${now}, but the published score was measured on ${a.engineSourceTree}. Measure a new sealed set on this engine, then update spec/facts.json accuracy and ${a.docPath}.`
  );
  // A commit is optional. When one is named, anyone with a clone has to be able to find it.
  if (a.engineCommit && a.engineCommit !== 'HEAD') {
    const shallow = git(['rev-parse', '--is-shallow-repository']).trim() === 'true';
    let tree = null;
    try {
      git(['merge-base', '--is-ancestor', a.engineCommit, 'HEAD']);
      tree = git(['rev-parse', `${a.engineCommit}:crates`]).trim();
    } catch {
      assert(shallow, `spec/facts.json accuracy.engineCommit ${a.engineCommit} is not in the history of HEAD, so nobody with a clone can find it. Remove it: engineSourceTree names the engine.`);
    }
    assert(!tree || tree === a.engineSourceTree, `commit ${a.engineCommit} holds crates/ tree ${tree}, not the measured ${a.engineSourceTree}`);
  }
});

check('Accuracy: README, judge guide, docs and page say what spec/facts.json says', () => {
  const a = facts.accuracy;
  const score = `${a.right} of ${a.counted}`;
  const says = (rel, ...parts) => {
    const text = read(rel);
    for (const part of parts) assert(text.includes(part), `${rel} must say "${part}" (spec/facts.json accuracy)`);
  };
  const { examPast, examSlices, practicePast, practiceSlices } = a.fourHeadTowerPastPrintableArea;
  const missedStacked = a.missedStacked ?? a.missed;
  const missedStackedFlow = a.missedStackedOverFlowLimit ?? a.missedOverFlowLimit;
  const missedSideFlow = a.missedSideBySideFlow ?? 0;
  says(
    'README.md',
    `\`${score}\``,
    `${a.files} sealed test files`,
    `${a.mustPassRight} of ${a.mustPass} healthy`,
    `all ${a.mustFail} files with a planted defect`,
    `The ${a.missed} it got wrong`,
    ...(missedSideFlow > 0
      ? [
          `${missedStacked} with one material stacked on another`,
          `${missedStackedFlow} of those also ${missedStackedFlow === 1 ? 'goes' : 'go'} over a flow limit`,
          `and ${missedSideFlow} with PLA beside TPU`,
        ]
      : [`${a.missedOverFlowLimit} of them also ${a.missedOverFlowLimit === 1 ? 'goes' : 'go'} over a flow limit`]),
    `The other ${a.unsure} were left out`,
    `](${a.docPath})`,
  );
  says('JUDGE_60S_PROOF.md', `\`${score}\``, `${a.mustPass} healthy, ${a.mustFail} with a planted defect`, `${a.unsure} unclear files left out`, `The ${a.missed} wrong answers`, `](${a.docPath})`);
  says('CHANGELOG.md', `right on ${score} counted`);
  says('docs/limitations.md', `${examPast} of ${examSlices} four-head slices`, `${practicePast} of ${practiceSlices}`, `${missedStacked} of ${a.stackedCounted} such plates`, `In ${missedStackedFlow} of the ${missedStacked}`);
  // The sentences below are about a set with wrong answers and all defects found. Another result needs other words.
  assert(a.mustFailRight === a.mustFail && a.missed === a.mustPass - a.mustPassRight, 'The accuracy texts say that every defect was found and every wrong answer is a false alarm');
  says(
    a.docPath, `**${score}**`, a.pct, `\`${a.engineSourceTree}\``, `\`${a.checkerSha256}\``, `\`${a.seed}\``, `**${a.mustPass} files had to pass, and ${a.mustPassRight} passed.**`,
    `**${a.mustFail} files had to fail, and all ${a.mustFail} failed.**`, `**${a.unsure} more files were not counted.**`,
    `## The ${a.missed} wrong answers`,
    ...(missedSideFlow > 0
      ? [
          `**${missedStacked} of the ${a.missed} failed with \`OUT_OF_ENVELOPE\``,
          `**${missedStackedFlow} of the ${missedStacked} stacked misses also failed with \`VOLUMETRIC_OVERFLOW\`.**`,
          `**The other ${missedSideFlow} wrong answers are side-by-side plates of PLA with TPU`,
        ]
      : [
          `**All ${a.missed} failed with \`OUT_OF_ENVELOPE\``,
          `**${a.missedOverFlowLimit} of the ${a.missed} also failed with \`VOLUMETRIC_OVERFLOW\`.**`,
        ]),
    `${a.stackedRight} of ${a.stackedCounted}`,
    `Drawplate said \`FAIL\` to ${a.unsureFailed} and \`PASS\` to ${a.unsure - a.unsureFailed}.`, `**${a.rightIfNothingLeftOut} of ${a.files}**`,
    `**${a.defectKinds} kinds of defect`, `**${examPast} of them are untouched four-head slices**`, a.slicerVersion,
    ...((a.mustFailFreshReason ?? a.mustFail) < a.mustFail ? [`${a.mustFailFreshReason} of ${a.mustFail}`] : []),
  );
  // Every other score in the document is one of the recorded ones.
  const table = readCsv(read(a.tablePath));
  const tpuRammingPhrase = (filterFn) => {
    const rates = [];
    for (const r of table.filter((row) => row.label === 'must pass' && row.failures.split(' ').includes('VOLUMETRIC_OVERFLOW') && filterFn(row))) {
      const tpuHeads = new Set([...r.how_made.matchAll(/\b(T\d) "[^"]*TPU[^"]*"/g)].map((m) => m[1]));
      for (const [, head, rateStr] of r.how_made.matchAll(/\b(T\d) limit [\d.]+, tool-change ramming ([\d.]+)/g)) {
        const rate = Number(rateStr);
        if (tpuHeads.has(head) && rate > 15.001) rates.push(Math.round(rate));
      }
    }
    if (!rates.length) return null;
    const lo = Math.min(...rates);
    const hi = Math.max(...rates);
    return lo === hi ? `at ${lo} mm³/s` : `at ${lo} to ${hi} mm³/s`;
  };
  const stackedTpuSpan = tpuRammingPhrase((r) => /-base-.*tpu/.test(r.id));
  const sideTpuSpan = tpuRammingPhrase((r) => !/-base-/.test(r.id) && /tpu/.test(r.id));
  if (stackedTpuSpan) says(a.docPath, `pushes TPU out ${stackedTpuSpan} on the prime tower`);
  if (sideTpuSpan) says(a.docPath, `${sideTpuSpan} (its preset's stock ramming speed)`);
  const group = (test) => {
    const rows = table.filter((r) => r.label !== 'unsure' && test(r));
    return `${rows.filter((r) => (r.label === 'must pass') === (r.verdict === 'PASS')).length} of ${rows.length}`;
  };
  const parts = ['E_stock', 'E_feature', 'E_multi', 'E_bad'].map((g) => group((r) => r.group === g));
  says(a.docPath, ...parts, group((r) => r.group === 'E_mixed' && !/-base-/.test(r.id)));
  const recorded = [score, `${a.rightIfNothingLeftOut} of ${a.files}`, ...a.practiceSetFirstScores.map((s) => `${s.right} of ${s.counted}`)];
  says(a.docPath, ...recorded);
  const historicalPass = a.practiceSetFirstScores
    .filter((s) => Number.isInteger(s.mustPassRight) && Number.isInteger(s.mustPass))
    .map((s) => `${s.mustPassRight} of ${s.mustPass}`);
  const known = [...recorded, ...historicalPass, ...parts, `${a.mustPassRight} of ${a.mustPass}`, `${a.mustFailFreshReason ?? a.mustFail} of ${a.mustFail}`];
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', 'CHANGELOG.md', a.docPath]) {
    for (const [found] of read(rel).matchAll(/\b\d{3} of \d{3}\b/g)) assert(known.includes(found), `${rel} says "${found}", which is not a recorded score`);
  }
  // The page takes its numbers from one file, and that file holds what spec/facts.json holds.
  const data = read('web/src/data/accuracy.ts');
  const shown = [...data.matchAll(/^ {2}(\w+): (?:(\d+)|'([^']*)')/gm)].map(([, key, number, words]) => [key, number ? Number(number) : words]);
  assert(shown.length >= 10, `Could not read web/src/data/accuracy.ts (${shown.length} values)`);
  for (const [key, value] of shown) assert(a[key] === value, `web/src/data/accuracy.ts ${key} is ${value}, spec/facts.json says ${a[key]}`);
  // The speed test is told in docs/limitations.md with its method, and the page shows the same numbers.
  const p = facts.performance;
  says('docs/limitations.md', `${p.cliFileMb} MB of loose G-code`, `${p.cliMs} ms (${p.cliMbPerS} MB/s) | ${p.cliPeakMemoryMb} MB |`);
  const speed = read('web/src/data/measured.ts').split('export const SPEED = {')[1].split('}')[0];
  const measured = [...speed.matchAll(/^ {2}(\w+): ([\d.]+),/gm)];
  assert(measured.length === 4, 'Could not read SPEED in web/src/data/measured.ts');
  for (const [, key, value] of measured) assert(p[key] === Number(value), `web/src/data/measured.ts ${key} is ${value}, spec/facts.json says ${p[key]}`);
  // Every file was sealed but not every file was counted, so the score is never "of the sealed files".
  says('web/src/pages/LandingPage.tsx', '<Measured />');
  says('web/src/components/landing/Measured.tsx', '{ACCURACY.right} of {ACCURACY.counted} test files right', 'Another {ACCURACY.unsure} had no clear', 'The {ACCURACY.missed} it got wrong were good files that it failed', "developers + '#accuracy'");
  says('web/src/pages/DevelopersPage.tsx', 'id="accuracy"', 'ACCURACY.docPath', '{right} of {counted} counted test files right');
  for (const rel of ['pages/LandingPage.tsx', 'components/landing/Measured.tsx', 'pages/DevelopersPage.tsx'].map((f) => `web/src/${f}`)) {
    assert(!/counted\}\s+sealed/.test(read(rel)), `${rel} says every sealed file was right, but ${a.unsure} of ${a.files} were left out`);
  }
  const typed = new RegExp(`\\b(?:${[a.right, a.mustPass, a.mustPassRight, a.rightIfNothingLeftOut].join('|')}) (?:of|healthy|files)\\b`);
  for (const rel of walkFiles('web/src', ['.ts', '.tsx'])) assert(!typed.test(read(rel)), `${rel} types an exam number by hand`);
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', 'CHANGELOG.md', ...walkFiles('docs', ['.md']), ...walkFiles('fixtures/accuracy', ['.md']), ...walkFiles('web/src', ['.ts', '.tsx'])]) {
    const boast = read(rel).match(/100\s*%\s*accura\w*|\d%\s+accura\w*|(?:never|cannot be) wrong|always right/i);
    assert(!boast, `${rel} says "${boast?.[0]}", which one set of test files cannot show`);
  }
});

check('Real hardware proof assets and facts.json physicalPrintStatus agree', () => {
  const ps = facts.physicalPrintStatus;
  assert(ps.undersidePhotosAttached === true, 'physicalPrintStatus.undersidePhotosAttached must be true');
  assert(ps.measuredSwapSeconds && ps.measuredSwapSeconds.median === 11.3, 'measuredSwapSeconds.median must be 11.3');
  const peelTs = read('web/src/data/peelProof.ts');
  assert(!peelTs.includes('= null'), 'web/src/data/peelProof.ts REAL_PEEL_PROOF must be populated');
  for (const rel of [
    'web/public/media/peel-real-ab-underside.jpg',
    'web/public/media/fail-cold-edge.webp',
    'web/public/media/bed-mesh-plate1a.webp',
    'web/public/media/fail-phantom-orange.webp',
    'web/public/media/fail-layer14-shift.webp',
    'web/public/media/peel-u1-timelapse.mp4',
    'web/public/media/peel-u1-timelapse-poster.webp',
    'docs/media/peel-gcode-macro.jpg',
    'fixtures/hardware_proof/print1_closed_loop_receipt.json',
    ps.print2FitAtlas.path,
    ps.print2FitAtlas.summaryPath,
  ]) {
    assert(fs.existsSync(path.join(ROOT, rel)), `Missing real hardware media asset: ${rel}`);
  }
  for (const staleMedia of [
    'web/public/media/peel-hero-astra.jpg',
    'web/public/media/fail-cold-edge.jpg',
    'web/public/media/fail-layer14-shift.jpg',
    'web/public/media/fail-phantom-orange.jpg',
    'web/public/media/peel-u1-timelapse-poster.jpg',
    'web/public/media/bed-mesh-plate1a.png',
  ]) {
    assert(
      !fs.existsSync(path.join(ROOT, staleMedia)),
      `Duplicate or unreferenced raster ${staleMedia} must not bloat web/public/media`,
    );
  }
  const serverMjs = read('cockpit/server.mjs');
  for (const ext of ['.webp', '.jpg', '.png', '.svg', '.mp4', '.woff2', '.wasm']) {
    assert(serverMjs.includes(`'${ext}':`), `cockpit/server.mjs MIME_TYPES must map ${ext} under nosniff`);
  }
  const empTs = read('web/src/data/empiricalProof.ts');
  assert(
    empTs.includes('mean: 5.79') && empTs.includes('mean: 3.22') && empTs.includes("resVal: '1.80x'"),
    'web/src/data/empiricalProof.ts optical contrast metrics must match verified 5.79% / 3.22% / 1.80x values'
  );
  assert(
    empTs.includes('70 to 85') && empTs.includes('40 to 65'),
    'web/src/data/empiricalProof.ts bed-temperature windows must match Rust FilamentKind::bed_window_c() (70 to 85 / 40 to 65)'
  );
  const cl = JSON.parse(read('fixtures/hardware_proof/print1_closed_loop_receipt.json'));
  assert(cl.verdict === 'VERIFIED' && cl.passed === true, 'Closed-loop Print #1 receipt must be VERIFIED');
  assert(cl.telemetry.rowCount === ps.closedLoopReceipt.telemetryRows, 'Closed-loop telemetry row count mismatch');
  assert(cl.swapCalibration.medianSwapS === ps.closedLoopReceipt.medianSwapSeconds, 'Closed-loop median swap mismatch');
  assert(cl.chainSha256 === ps.closedLoopReceipt.chainSha256, 'Closed-loop chainSha256 mismatch with spec/facts.json');
  // Print #2: the receipt, its summary, spec/facts.json and the pages tell one story, wrong prediction included.
  const p2 = ps.print2FitAtlas;
  const bytes = read(p2.path);
  const receipt = JSON.parse(bytes);
  const summary = JSON.parse(read(p2.summaryPath));
  const same = (got, want, what) => assert(got === want, `Print #2 ${what}: the file says ${got}, spec/facts.json says ${want}`);
  same(receipt.verdict, p2.verdict, 'verdict');
  same(receipt.chainSha256, p2.chainSha256, 'chainSha256');
  same(receipt.telemetry.rowCount, p2.telemetryRows, 'telemetryRows');
  same(receipt.telemetry.maxLayerReached, p2.layersCompleted, 'layersCompleted');
  same(receipt.telemetry.totalLayersReported, p2.totalLayers, 'totalLayers');
  same(receipt.telemetry.errorCount, p2.errors, 'errors');
  same(receipt.telemetry.retryCount, p2.retries, 'retries');
  same(receipt.telemetry.registrationDriftMm, null, 'registrationDriftMm');
  same(receipt.swapCalibration.measuredSwaps, p2.measuredSwaps, 'measuredSwaps');
  same(receipt.swapCalibration.medianSwapS, p2.medianSwapSeconds, 'medianSwapSeconds');
  same(Number((receipt.telemetry.printDurationS / 60).toFixed(1)), p2.printMinutes, 'printMinutes');
  same(createHash('sha256').update(bytes).digest('hex'), summary.receipt.fileSha256, 'receipt file hash');
  same(summary.receipt.checksPassed, p2.checksPassed, 'checksPassed');
  same(summary.receipt.checksTotal, p2.checksTotal, 'checksTotal');
  same(summary.receipt.unconfirmed.join(), p2.unconfirmed.join(), 'unconfirmed');
  const guess = (who) => summary.preRegisteredPrediction.results.find((r) => r.item === `print minutes, ${who}`)?.predicted;
  same(guess('slicer estimate'), p2.slicerPredictedMinutes, 'slicerPredictedMinutes');
  same(guess('Drawplate swap bill'), p2.drawplatePredictedMinutes, 'drawplatePredictedMinutes');
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md']) {
    const text = read(rel);
    for (const part of [`${p2.layersCompleted}/${p2.totalLayers}`, `\`${p2.measuredSwaps}\` head changes`, `\`${p2.medianSwapSeconds} s\``, p2.telemetryRows.toLocaleString('en'),
      `\`${p2.printMinutes.toFixed(1)}\``, `\`${p2.slicerPredictedMinutes}\``, `\`${p2.drawplatePredictedMinutes}\``, `\`${p2.verdict}\``])
      assert(text.includes(part), `${rel} must say "${part}" about Print #2 (spec/facts.json physicalPrintStatus.print2FitAtlas)`);
    if (!p2.physicallyInspected) assert(/(?:parts have not been inspected yet|Nobody has inspected the parts yet)/.test(text), `${rel} must say that the parts of Print #2 were not inspected`);
  }
});

check('A moved prime tower is never called print-tested', () => {
  assert(facts.towerSurgeon.printedOnHardware === false, 'spec/facts.json towerSurgeon.printedOnHardware may only change together with a receipt of that print and this check');
  for (const rel of ['web/src/lib/surgeonCardModel.ts', 'docs/limitations.md', 'CHANGELOG.md'])
    assert(/not yet physically print-tested/i.test(read(rel).split(rel.endsWith('.md') ? /prime tower in a separate copy/ : /HONESTY_NOTE =/)[1]?.slice(0, 400) ?? ''), `${rel} must say that a moved prime tower is not yet physically print-tested`);
  // One sentence that speaks of a moved tower and of a real print has to be a denial.
  const moved = /(?:\b(?:mov(?:e|es|ed|ing)|relocat\w*|surgeon|repaired)\b.*\btower\b|\btower\b.*\b(?:moved|relocat\w*|surgeon|repaired)\b)/i;
  const real = /print-(?:tested|proven)|\b(?:tested|proven|verified|confirmed|validated|measured)\b.*\b(?:real|live|physical)(?:ly)?\b|\bprinted (?:it |this |one )?on (?:a|our|the)\b.*\b(?:U1|printer|hardware)\b/i;
  const denial = /\b(?:not|never|no one|nobody|cannot|untested)\b|\bno\s+(?:physical|real|live|hardware|printer|print|test|moved)\b/i;
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', 'CHANGELOG.md', ...walkFiles('docs', ['.md']), ...walkFiles('web/src', ['.ts', '.tsx'])]) {
    for (const said of read(rel).split(/(?<=[.!?])\s|\n/))
      assert(!(moved.test(said) && real.test(said) && !denial.test(said)), `${rel} says a moved prime tower was tested on a printer: "${said.trim().slice(0, 120)}"`);
  }
});

// 3. Strict CSP & zero-inline-style invariant in web/src
check('Strict CSP: zero inline JSX styles, zero .style.* mutations, zero external CDNs in web/src', () => {
  const files = walkFiles('web/src', ['.ts', '.tsx', '.css']);
  for (const rel of files) {
    const txt = read(rel);
    assert(!/style=\{\{/.test(txt), `Inline JSX style={{}} found in ${rel}`);
    assert(!/\.style\.[a-zA-Z]+\s*=/.test(txt), `DOM .style.* mutation found in ${rel}`);
    assert(
      !/https?:\/\/(fonts\.googleapis|cdn\.|unpkg\.com|cdnjs\.)/i.test(txt),
      `External CDN reference found in ${rel}`
    );
  }
});

// 4. Copy & visual-craft hygiene (no "coupon", no oversized underlines on .text-link, no AI-slop hero eyebrows)
check('Copy hygiene: zero "coupon" anywhere in repo code/docs/fixtures', () => {
  const files = [
    'README.md',
    'JUDGE_60S_PROOF.md',
    ...walkFiles('docs', ['.md']),
    ...walkFiles('web/src', ['.ts', '.tsx']),
    ...walkFiles('cockpit', ['.mjs']).filter((f) => !f.includes(`test${path.sep}`)),
    ...walkFiles('crates', ['.rs']),
    ...walkFiles('scripts', ['.mjs', '.sh', '.cmd']).filter((f) => f !== path.join('scripts', 'drawplate-truth-gate.mjs')),
  ];
  for (const rel of files) {
    const txt = read(rel);
    assert(!/\bcoupon\b/i.test(txt), `Banned term "coupon" found in ${rel}`);
  }
  const indexCss = read('web/src/index.css');
  const landingCss = read('web/src/pages/landing.css');
  assert(!/\.hero-eyebrow\b/.test(landingCss), 'AI-slop .hero-eyebrow class forbidden in landing.css');
  assert(
    !/\.text-link\s*\{[^}]*text-decoration\s*:\s*underline/i.test(indexCss),
    'Oversized underline on .text-link forbidden in index.css'
  );
});

check('Privacy: no tracked text file names a person, their folders or their computer', () => {
  // Made-up names that tests use on purpose.
  const invented = ['me', 'someone', 'some', 'jane', 'ab', 'you', 'user', 'name'];
  const testHosts = ['device', 'printer', 'drawplate-test', 'self'];
  // The account and computer this runs on, unless the name is a common one that means nothing.
  const common = ['root', 'admin', 'user', 'runner', 'builder', 'drawplate', 'snapmaker', 'localhost'];
  const own = process.env.CI ? [] : [os.userInfo().username, os.hostname().split('.')[0]]
    .filter((name) => name.length >= 5 && !common.includes(name.toLowerCase()));
  const ownName = own.length ? new RegExp(`(?<![\\w-])(?:${own.map((n) => n.replace(/[^\w]/g, '\\$&')).join('|')})(?![\\w-])`, 'i') : null;
  const files = git(['ls-files', '-z', '--cached', '--others', '--exclude-standard']).split('\0').filter(Boolean);
  assert(files.length > 200, `Only ${files.length} files were listed`);
  for (const rel of files) {
    const abs = path.join(ROOT, rel);
    if (!fs.existsSync(abs)) continue;
    const bytes = fs.readFileSync(abs);
    if (bytes.includes(0)) continue;
    const text = bytes.toString('utf8');
    for (const [found, name] of text.matchAll(/(?:\/|\b[A-Za-z]:\\+)(?:Users|home)[/\\]+([a-zA-Z0-9_-]+)/g))
      assert(invented.includes(name.toLowerCase()), `${rel} holds the personal folder path ${found}`);
    for (const [found, host] of text.matchAll(/([a-zA-Z0-9-]+)\.local\b(?![(\w])/g))
      assert(testHosts.includes(host), `${rel} names the computer ${found}`);
    assert(!/\.gemini[/]/.test(text), `${rel} points into a private settings folder`);
    const mine = ownName?.exec(text)?.[0];
    assert(!mine, `${rel} holds the name of this account or computer`);
  }
});

check('Links: every link inside the docs lands, and the license texts on the site are the real ones', () => {
  // The copy of the notices on the site is shown as plain text. It is held against the original below.
  const docs = git(['ls-files', '-z', '--', '*.md']).split('\0').filter((rel) => rel && !rel.startsWith('web/public/') && fs.existsSync(path.join(ROOT, rel)));
  const slug = (title) => title.toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, '').trim().replace(/\s/g, '-');
  const headings = (rel) => {
    const seen = new Map();
    return read(rel).replace(/^```[\s\S]*?^```/gm, '').split('\n').filter((l) => /^#{1,6} /.test(l)).map((l) => {
      const base = slug(l.replace(/^#+ /, ''));
      const again = seen.get(base) ?? 0;
      seen.set(base, again + 1);
      return again ? `${base}-${again}` : base;
    });
  };
  for (const rel of docs) {
    for (const [, target] of read(rel).replace(/^```[\s\S]*?^```/gm, '').matchAll(/\]\((?!https?:|mailto:)([^)\s]+)\)/g)) {
      const [file, anchor] = target.split('#');
      const to = file ? path.join(path.dirname(rel), file) : rel;
      assert(fs.existsSync(path.join(ROOT, to)), `${rel} links to ${target}, which does not exist`);
      if (anchor && to.endsWith('.md')) assert(headings(to).includes(anchor), `${rel} links to ${target}, and ${to} has no such heading`);
    }
  }
  for (const name of ['LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md'])
    assert(read(`web/public/${name}`) === read(name), `web/public/${name} differs from ${name}. Copy it again.`);
  // One switch opens every link into the source code, so none may be written past it.
  assert(/export const REPO_PUBLIC = (?:true|false);/.test(read('web/src/lib/basics.ts')), 'basics.ts must say whether the repository is public');
  for (const rel of walkFiles('web/src', ['.tsx'])) {
    if (rel.endsWith('Navigation.tsx')) continue;
    assert(!/REPO_URL|https:\/\/github\.com/.test(read(rel)), `${rel} must link to the source through RepoLink`);
    // A link into the repository opens only for a file that is in it.
    for (const [, kind, target] of read(rel).matchAll(/<RepoLink\b[^>]*?\bpath=[{"`]+\/(blob|tree)\/main\/([^"`]+)/g)) {
      const at = target === '${ACCURACY.docPath}' ? facts.accuracy.docPath : target;
      const tracked = git(['ls-files', '--', at]).split('\n').filter(Boolean);
      assert(kind === 'tree' ? tracked.length : tracked.includes(at), `${rel} links to ${at}, which is not a tracked file`);
    }
  }
  // One address for the public copy, so a guide never sends a reader to an old one.
  const [, site] = read('web/src/lib/basics.ts').match(/SITE_URL = '([^']+)'/);
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md']) {
    assert(read(rel).includes(`](${site})`), `${rel} must link to ${site}`);
    assert(!/github\.io/.test(read(rel)), `${rel} links to the old address`);
  }
});

check('Archive limits: SECURITY.md and docs/limitations.md say what the code enforces', () => {
  const zip = read('crates/drawplate-3mf/src/zip.rs');
  const number = (text, pattern, what) => {
    const found = text.match(pattern)?.[1];
    assert(found, `Could not read ${what}`);
    return Number(found.replaceAll('_', ''));
  };
  const entries = number(zip, /MAX_ZIP_ENTRIES: usize = ([\d_]+);/, 'the entry limit');
  const always = number(zip, /ALWAYS_UNPACKED: usize = (\d+) \* MB;/, 'the size every archive may have');
  const times = number(zip, /MOST_TIMES_PACKED: usize = (\d+);/, 'the packing limit');
  const browser = number(zip, /MOST_IN_BROWSER: usize = (\d+) \* MB;/, 'the browser limit');
  const native = number(zip, /MOST_IN_BROWSER\s*\} else \{\s*(\d+) \* MB/, 'the command line limit');
  // The same number in the three places that refuse a file before the engine sees it.
  for (const [rel, name] of [['web/public/sdk/drawplate.js', 'MOST_FILE_BYTES'], ['web/src/lib/drawplate.ts', 'MOST_FILE_BYTES'], ['cockpit/cli-tools.mjs', 'MAX_UNPACKED_BYTES']])
    assert(number(read(rel), new RegExp(`${name} = (\\d+) \\* 1024 \\* 1024;`), `${name} in ${rel}`) === browser, `${rel} ${name} must be ${browser} MB, as in zip.rs`);
  const says = (rel, ...parts) => {
    const text = read(rel).replace(/\s+/g, ' ');
    for (const part of parts) assert(text.includes(part), `${rel} must say "${part}" (crates/drawplate-3mf/src/zip.rs)`);
  };
  const [small, page, disk] = [`${always} MB`, `${browser} MB`, `${native / 1024} GB`];
  says('SECURITY.md', `at most ${entries.toLocaleString('en')} entries`, `up to ${small}`, `${times} times its own size`, `${page} of G-code in one plate`, `${disk} in all on the command line`, `${page} in all in the eight assistant file tools`);
  says('docs/limitations.md', `at most ${disk}`, `Above ${small}`, `${times} times its own size`, `stops at ${page}`, `refuse an archive whose files together unpack to more than ${page}`);
});

/** The argument list that starts at an opening parenthesis. */
function argumentsAt(code, at) {
  let depth = 0;
  let quoted = false;
  for (let i = at; i < code.length; i += 1) {
    if (code[i] === '\\') i += 1;
    else if (code[i] === '"') quoted = !quoted;
    else if (!quoted && code[i] === '(') depth += 1;
    else if (!quoted && code[i] === ')' && !(depth -= 1)) return code.slice(at, i + 1);
  }
  throw new Error('unbalanced call');
}

check('Every code the engine, the spool check and Sentinel can report has words on the page', () => {
  const CODE = /"([A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+)"/;
  const core = 'crates/drawplate-u1-core/src';
  const engine = new Set();
  const files = [`${core}/gcode_verify.rs`, ...walkFiles(`${core}/gcode_verify`, ['.rs']).filter((f) => !/gcode_verify[/\\](?:tests|regressions)\b/.test(f))];
  for (const rel of files) {
    const rust = read(rel).split('#[cfg(test)]')[0];
    for (const call of rust.matchAll(/(?<!fn )\b(?:push_violation|push_repeated|invalid_input_report)\(/g)) {
      const code = CODE.exec(argumentsAt(rust, call.index + call[0].length - 1))?.[1];
      if (code) engine.add(code);
    }
    for (const [, code] of rust.matchAll(/\bcode: "([A-Z][A-Z0-9_]+)"/g)) engine.add(code);
  }
  const spools = new Set([...read(`${core}/head_contract.rs`).split('#[cfg(test)]')[0].matchAll(/\.finding\(\s*[^,]+,\s*"([A-Z][A-Z0-9_]+)"/g)].map((m) => m[1]));
  // Answers to a request that was refused. They are never shown as a finding.
  const refusals = ['DEMO_MODE', 'CLI_DISABLED', 'SENTINEL_OFF', 'PRINTER_UNREACHABLE', 'NO_ACTIVE_JOB', 'AUDIT_IN_PROGRESS', 'NO_RECEIPT', 'CANCEL_DO_NOT_RESUME'];
  const cockpit = new Set(['cockpit/sentinel.mjs', 'cockpit/u1-telemetry.mjs'].flatMap((rel) =>
    [...read(rel).matchAll(/'([A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+|VIOLATION)'/g)].map((m) => m[1])).filter((c) => !refusals.includes(c)));
  assert(engine.size >= 50 && spools.size >= 10 && cockpit.size >= 10, `Too few codes were read: ${engine.size}, ${spools.size}, ${cockpit.size}`);
  const block = (rel, start) => read(rel).split(start)[1]?.split('\n};')[0] ?? '';
  const keys = (text) => [...text.matchAll(/^ {2}([A-Z][A-Z0-9_]+):/gm)].map((m) => m[1]);
  const problems = keys(block('web/src/lib/drawplate.ts', 'export const CODE_HELP'));
  const notes = keys(block('web/src/lib/plateChecks.ts', 'const reviewSteps'));
  const labels = keys(block('web/src/lib/sentinelState.ts', 'export const SPOOL_LABELS'));
  const missing = (codes, ...known) => [...codes].filter((c) => !known.flat().includes(c));
  const unnamed = [
    ...missing(engine, problems, notes).map((c) => `${c} (CODE_HELP in drawplate.ts, or reviewSteps in plateChecks.ts)`),
    ...missing(spools, labels).map((c) => `${c} (SPOOL_LABELS in sentinelState.ts)`),
    ...missing(cockpit, problems, labels).map((c) => `${c} (SPOOL_LABELS in sentinelState.ts)`),
  ];
  assert(!unnamed.length, `No words for ${unnamed.join(', ')}`);
  assert(!/\?\?\s*top\.code/.test(read('web/src/components/link/SentinelBar.tsx')), 'SentinelBar.tsx must never fall back to a raw code');
});

check('Ratchets: WASM_CACHE_KEY parity, optical/privacy honesty, sample cap, and provenance flags', () => {
  // M-08: WASM_CACHE_KEY must match identically across SDK and worker.
  const sdkKey = read('web/public/sdk/drawplate.js').match(/WASM_CACHE_KEY\s*=\s*['"]([^'"]+)['"]/)?.[1];
  const workerKey = read('web/public/worker.js').match(/WASM_CACHE_KEY\s*=\s*['"]([^'"]+)['"]/)?.[1];
  assert(sdkKey && sdkKey === workerKey, `WASM_CACHE_KEY mismatch: sdk=${sdkKey} worker=${workerKey}`);

  // M-07: No browser-only privacy overclaim while optional local Orca bridge exists.
  for (const rel of walkFiles('web/src', ['.ts', '.tsx'])) {
    assert(!/Files stay in your browser\./i.test(read(rel)), `Stale browser-only privacy copy in ${rel}`);
  }

  // CG-07 / S-07: Never claim downloaded receipt has "the full report" when findings are capped.
  assert(
    !/downloaded receipt has the full report/i.test(read('web/src/components/studio/TechnicalDrawer.tsx')),
    'TechnicalDrawer.tsx must disclose finding sample cap (8/code, 48 total)'
  );
  const lim = read('docs/limitations.md');
  assert(!/\bat 60 FPS\b/i.test(lim), 'docs/limitations.md must not claim unmeasured 60 FPS');
  assert(
    !/always preserving 100% of violation segments/i.test(lim),
    'docs/limitations.md must not contradict the 180,000 preview segment hard cap'
  );

  // Ban "240 °C PETG minimum" conflation across docs and web UI.
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', ...walkFiles('docs', ['.md']), ...walkFiles('web/src', ['.ts', '.tsx'])]) {
    assert(!/240\s*°?C\s+PETG\s+minimum/i.test(read(rel)), `Conflated "240 °C PETG minimum" in ${rel}`);
  }

  // Every direct Rust dependency is credited, and every assistant tool and engine note is documented.
  const manifests = ['Cargo.toml', ...fs.readdirSync(path.join(ROOT, 'crates')).map((c) => `crates/${c}/Cargo.toml`)];
  const sections = manifests.filter((f) => fs.existsSync(path.join(ROOT, f)))
    .flatMap((f) => [...read(f).matchAll(/^\[(?:workspace\.)?dependencies\]\n((?:(?!\[).*\n?)*)/gm)].map((m) => m[1]));
  const crates = [...new Set(sections.flatMap((s) => [...s.matchAll(/^([\w-]+)[\w.]*\s*=/gm)].map((m) => m[1])))].filter((n) => !n.startsWith('drawplate-'));
  assert(['serde', 'sha2', 'wasm-bindgen'].every((c) => crates.includes(c)), `Could not read Rust dependencies: ${crates}`);
  for (const rel of ['THIRD_PARTY_NOTICES.md', 'docs/provenance.md']) {
    for (const crate of crates) assert(read(rel).includes(`\`${crate}\``), `${rel} does not list the Rust dependency ${crate}`);
  }
  // The bundled G-code files hold no vendor macro. Only these commands, which the slicer writes itself, may
  // stand beside G, M and T numbers, in the commands and in the G-code settings at the end of a file.
  const slicerWords = /^(?:[GMT]\d+|EXCLUDE_OBJECT_(?:DEFINE|START|END)|SET_PRINT_STATS_INFO|SET_VELOCITY_LIMIT|T\[next_extruder\])$/;
  const bundled = walkFiles('fixtures/gcode', ['.gcode']);
  assert(bundled.length >= 6, `Expected >= 6 bundled G-code files, got ${bundled.length}`);
  // The slice behind the front page's plate is packed, so it is opened first and held to the same rule.
  const own = facts.towerSurgeon.ownFirstSlice;
  const gauge = gunzipSync(fs.readFileSync(path.join(ROOT, own.path)));
  const gaugeSha = createHash('sha256').update(gauge).digest('hex');
  assert(gaugeSha === own.gcodeSha256, `${own.path} holds ${gaugeSha}, not the slice spec/facts.json names`);
  assert(read('fixtures/gcode/README.md').includes(gaugeSha), 'fixtures/gcode/README.md does not name the bundled fit gauge');
  assert(read('docs/provenance.md').includes(own.path), `docs/provenance.md does not say where ${own.path} comes from`);
  for (const rel of [...bundled, own.path]) {
    const text = rel === own.path ? gauge.toString('utf8') : read(rel);
    const settings = [...text.matchAll(/^; (?!emit_)\w*_gcode = (.*)$/gm)].flatMap((m) => m[1].split(/\\n|"/));
    const words = [...text.split('\n'), ...settings].map((l) => l.trim()).filter((l) => /^[^;"]/.test(l)).map((l) => l.split(/\s/)[0]);
    // docs/provenance.md names this one line: the excerpt around a head change kept it.
    // The fit gauge keeps Klipper's own probe command, because where the printer probes is what it shows.
    const kept = rel.endsWith('mixed-06.gcode') ? 'SM_PRINT_PREEXTRUDE_FILAMENT' : rel === own.path ? 'BED_MESH_CALIBRATE' : '';
    const vendor = [...new Set(words)].filter((w) => !slicerWords.test(w) && w !== kept);
    assert(!vendor.length, `${rel} holds vendor macros: ${vendor.slice(0, 5).join(', ')}`);
    const named = text.match(/\b(?:DEFECT_DETECT\w*|PRINT_START|PRINT_END|TIMELAPSE_\w+|SM_PRINT_\w+)/g)?.find((w) => w !== kept);
    assert(!named, `${rel} names the vendor macro ${named}`);
    assert(!/[\u3000-\u9fff\uff00-\uffef]/.test(text), `${rel} holds vendor comment text`);
  }

  const api = read('docs/api.md');
  const tools = [...(read('cockpit/mcp.mjs') + read('cockpit/cli-tools.mjs')).matchAll(/^\s*(?:name: '|)(drawplate_[a-z0-9_]+)(?:',|: \{)$/gm)].map((m) => m[1]);
  assert(new Set(tools).size >= 16, `Expected >= 16 assistant tools, got ${new Set(tools).size}`);
  for (const tool of tools) assert(api.includes(`\`${tool}\``), `docs/api.md does not document ${tool}`);
  for (const code of ['PA_SENT_WHILE_OFF', 'FLOW_AT_LIMIT', 'FLOW_LIMIT_NOT_IN_FILE', 'BED_HOT_FOR_LATER_MATERIAL', 'TOOL_HEAD_NOT_KNOWN', 'UNSUPPORTED_NOZZLE_DIAMETER', 'STRAY_SETTING_LINE']) {
    assert(api.includes(`\`${code}\``), `docs/api.md does not explain ${code}`);
  }

  for (const code of ['NO_BED_HEAT', 'FILAMENT_AMOUNT_MISMATCH', 'NOZZLE_ON_BED', 'PRINTS_IN_AIR', 'BLOB_ON_PART', 'PRINTS_AFTER_JOB_END', 'LAYER_FLOW_EXCESS',
    'PRIME_TOWER_OUTSIDE_MESH', 'PRIME_TOWER_PAST_EDGE', 'MANY_SMALL_PARTS_NO_BRIM', 'RFID_FIRST_LAYER_TEMP_UNDERSHOOT']) {
    assert(api.includes(`\`${code}\``), `docs/api.md does not explain ${code}`);
  }

  // The published filament limits are the engine's own. PEBA once said 65 C here while the code allowed 100 C.
  const contracts = read('crates/drawplate-contracts/src/lib.rs');
  const physics = read('docs/physics.md');
  const rules = read('web/src/components/EngineRules.tsx');
  const bedArms = contracts.match(/fn bed_softening_ceiling_c\(self\)[\s\S]*?\n    }\n/)?.[0] ?? '';
  const beds = [...bedArms.matchAll(/((?:Self::\w+(?: \| )?)+) => (\d+),/g)]
    .flatMap(([, kinds, limit]) => kinds.split(' | ').map((kind) => [kind.replace('Self::', '').replace('PETGCF', 'PETG-CF'), limit]));
  assert(beds.length === 10, `Expected 10 bed limits in drawplate-contracts, read ${beds.length}`);
  for (const [name, limit] of beds) {
    assert(new RegExp(`^\\| ${name} \\|.*\\| ${limit} \\|$`, 'm').test(physics), `docs/physics.md bed limit of ${name} must be ${limit}`);
    assert(new RegExp(`\\['${name}',.* ${limit}\\]`).test(rules), `EngineRules.tsx bed limit of ${name} must be ${limit}`);
  }
  // Every preset name with its own flow limit is in the published table.
  const plain = (text) => text.toUpperCase().replace(/[ _-]/g, '');
  const presetArms = ['named_preset_flow_limit', 'is_high_flow_tpu_preset']
    .map((fn) => contracts.match(new RegExp(`fn ${fn}\\([\\s\\S]*?\\n    }\\n`))?.[0] ?? '').join('');
  const presets = [...presetArms.matchAll(/"([A-Z][A-Z0-9]{3,})"/g)].map((m) => m[1]).filter((n) => !['SNAPMAKER', 'GENERIC'].includes(n));
  assert(presets.length >= 30, `Expected >= 30 named presets in drawplate-contracts, read ${presets.length}`);
  const named = plain(physics.split('### Named preset limits')[1]?.split('\n### ')[0] ?? '');
  for (const preset of presets) {
    assert(named.includes(preset.replace(/^GENERIC(?!TPU)/, '')), `docs/physics.md does not list the preset ${preset}`);
  }

  // The rules and the provenance page tell one story about the project Drawplate shares history with.
  assert(read('docs/provenance.md').includes('`caliber-forge` during Phase 2'), 'docs/provenance.md must name the shared Phase 2 history');
  for (const rel of ['AGENTS.md', 'CLAUDE.md']) {
    const text = read(rel);
    assert(text.includes('`caliber-forge`') && text.includes('docs/provenance.md'), `${rel} must name the shared history as docs/provenance.md does`);
    assert(!/(?:copied|code) from [^.]*caliber/i.test(text), `${rel} claims no code is shared with caliber-forge, and docs/provenance.md says some is`);
  }

  // Commands people paste: rustup's Rust first, and never into the archived peel-test files.
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', 'CONTRIBUTING.md']) {
    assert(read(rel).includes('export PATH="$HOME/.cargo/bin:$PATH"'), `${rel} must put rustup's Rust first on PATH`);
  }
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', ...walkFiles('docs', ['.md'])]) {
    assert(!/--out-dir\s+fixtures\/peel_test/.test(read(rel)), `${rel} tells people to overwrite the archived peel-test files`);
  }

  // Require explicit evidenceClass on physicalPrintStatus sections.
  const ps = facts.physicalPrintStatus;
  for (const key of ['measuredSwapSeconds', 'liveShowdownPrint', 'livePreflightCatch', 'closedLoopReceipt', 'print2FitAtlas', 'miniU1SwapCatch', 'firstLayerGrip', 'resumeShiftReplay']) {
    assert(typeof ps[key]?.evidenceClass === 'string' && ps[key].evidenceClass.length > 0, `spec/facts.json physicalPrintStatus.${key}.evidenceClass missing`);
  }
  assert(ps.liveShowdownPrint.peelLabRealPhoto.measurementType === 'optical-pixel-contrast', 'peelLabRealPhoto must declare optical-pixel-contrast');
  assert(ps.liveShowdownPrint.peelLabRealPhoto.physicalRoughnessMeasured === false, 'physicalRoughnessMeasured must be false');
  assert(ps.liveShowdownPrint.peelLabRealPhoto.peelForceMeasured === false, 'peelForceMeasured must be false');
  assert(ps.closedLoopReceipt.replayableFromCheckout === false, 'closedLoopReceipt must disclose replayableFromCheckout: false');
  assert(ps.print2FitAtlas.replayableFromCheckout === false, 'print2FitAtlas must disclose replayableFromCheckout: false');

  // Unregistered empiricalProof.ts claims locked to spec/facts.json.
  const emp = read('web/src/data/empiricalProof.ts');
  assert(emp.includes(`val: ${ps.miniU1SwapCatch.beforeSwaps}`), 'empiricalProof.ts miniU1SwapCatch.beforeSwaps mismatch');
  assert(emp.includes(`val: ${ps.miniU1SwapCatch.strayOrangePlateSwaps}`), 'empiricalProof.ts strayOrangePlateSwaps mismatch');
  assert(emp.includes(`val: ${ps.miniU1SwapCatch.afterSwaps}`), 'empiricalProof.ts afterSwaps mismatch');
  assert(emp.includes(`val: ${ps.resumeShiftReplay.run3DetachShiftMm}`), 'empiricalProof.ts run3DetachShiftMm mismatch');
  assert(emp.includes(`y: ${ps.firstLayerGrip.frontLeftNotchMm}`), 'empiricalProof.ts frontLeftNotchMm mismatch');
});

// 5. Read-only printer safety boundary in every production cockpit module
check('Read-only printer contract: cockpit modules make zero mutating calls to the printer', () => {
  const prodCockpit = walkFiles('cockpit', ['.mjs']).filter((f) => !f.includes(`test${path.sep}`));
  assert(prodCockpit.length >= 6, `Expected >= 6 cockpit production modules, got ${prodCockpit.length}`);
  for (const rel of prodCockpit) {
    const src = read(rel);
    assert(
      !/(fetch|http\.request)\([^)]*method\s*:\s*['"](POST|PUT|PATCH|DELETE)['"]/i.test(src),
      `Mutating upstream HTTP method detected in ${rel}`
    );
    assert(
      !/\/printer\/(gcode\/script|print\/|emergency_stop)/i.test(src),
      `Mutating Moonraker endpoint reference detected in ${rel}`
    );
    assert(
      !/shell\s*:\s*true|\bexecSync\s*\(|(?:import\s*\{[^}]*\bexec\b[^}]*\}\s*from\s*['"]node:child_process['"])/i.test(src),
      `Unsafe shell execution pattern detected in ${rel}`
    );
  }
});

check('Cockpit modules stay zero-dependency and CI runs every cockpit test file', () => {
  for (const rel of [...walkFiles('cockpit', ['.mjs']).filter((f) => !f.includes(`test${path.sep}`)), 'scripts/build-offline.mjs', 'scripts/package-cockpit.mjs']) {
    for (const [, spec] of read(rel).matchAll(/^import\s[^;]*?from\s+['"]([^'"]+)['"]/gm)) {
      assert(
        spec.startsWith('node:') || spec.startsWith('./') || (rel === 'scripts/package-cockpit.mjs' && spec.startsWith('../cockpit/')),
        `${rel} imports non-built-in "${spec}"`
      );
    }
  }
  const ci = read('.github/workflows/ci.yml');
  assert(ci.includes('node --test cockpit/test/*.test.mjs'), 'CI must run node --test cockpit/test/*.test.mjs');
  // CI builds the engine itself, then holds the page, the offline copy, the counts and the table against it.
  for (const step of ['drawplate-truth-gate.mjs --artifacts', '--counted workspacePassingTests', '--counted cockpitTestCount', '--counted webTestCount', 'score.py --recount'])
    assert(ci.includes(step), `CI must run ${step}`);
  // 2026-12-24: a new stable Rust brought a new lint, and the public release went red with no code change.
  const lintJob = ci.slice(0, ci.indexOf('Strict Clippy'));
  assert(/toolchain: "\d+\.\d+\.\d+"/.test(lintJob) && !lintJob.includes('rust-toolchain@stable'), 'The CI lint job must name an exact Rust version');
});

check('No three.js: the page draws its own 3D views, and nothing says otherwise', () => {
  const { dependencies = {}, devDependencies = {} } = JSON.parse(read('web/package.json'));
  const wanted = Object.keys(dependencies).sort().join(', ');
  assert(wanted === 'react, react-dom', `web/package.json needs ${wanted} at run time, docs/provenance.md names react and react-dom`);
  const locked = Object.keys(JSON.parse(read('web/package-lock.json')).packages).map((p) => p.split('node_modules/').at(-1));
  const found = [...Object.keys(devDependencies), ...locked].filter((name) => /^(?:@types\/)?three$/.test(name));
  assert(!found.length, `web/ still installs ${found.join(', ')}`);
  for (const rel of walkFiles('web/src', ['.ts', '.tsx'])) assert(!/from\s+['"]three(?:\/|['"])|import\(['"]three/.test(read(rel)), `${rel} imports three`);
  for (const rel of ['THIRD_PARTY_NOTICES.md', 'web/public/THIRD_PARTY_NOTICES.md']) assert(!/`three`/.test(read(rel)), `${rel} still lists three`);
  // CHANGELOG.md is left out: 0.1.0 did ship with it.
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', ...walkFiles('docs', ['.md']), ...walkFiles('.github', ['.yml', '.md'])])
    assert(!/three\.js/i.test(read(rel)), `${rel} still names Three.js`);
});

check('README and judge guide still work for a reader whose browser page does not open', () => {
  const guide = read('JUDGE_60S_PROOF.md');
  const anchors = [...guide.matchAll(/^## (.+)$/gm)].map(([, title]) =>
    '#' + title.toLowerCase().replace(/[^\w\s-]/g, '').trim().replace(/\s/g, '-'));
  const step = (n) => anchors.find((a) => a.startsWith(`#${n}-`));
  assert(guide.split('## Step 0')[0].includes(`](${step(3)})`) && guide.split('## Step 0')[0].includes(`](${step(5)})`),
    'The judge guide must point to steps 3 and 5 right under the hosted page link');
  assert(read('README.md').includes(`](JUDGE_60S_PROOF.md${step(5)})`), 'README.md must point to the local app beside the hosted page link');
});

check('Fit-check contract, CLI docs and honest scope boundaries agree', () => {
  const fitTypes = read('crates/drawplate-3mf/src/fit_check/types.rs');
  assert(fitTypes.includes('SCREAMING_SNAKE_CASE'), 'fit_check/types.rs must serialize FitCode as SCREAMING_SNAKE_CASE');
  for (const [variant, code] of [
    ['OpeningTight', 'OPENING_TIGHT'],
    ['ThinWallOverfilled', 'THIN_WALL_OVERFILLED'],
    ['DetailLost', 'DETAIL_LOST'],
    ['BrimInOpening', 'BRIM_IN_OPENING'],
  ]) {
    assert(
      fitTypes.includes(variant) && fitTypes.includes(code),
      `crates/drawplate-3mf/src/fit_check/types.rs must define ${variant} (${code})`
    );
  }
  const api = read('docs/api.md');
  assert(api.includes('drawplate.fit-check/v1'), 'docs/api.md must document drawplate.fit-check/v1');
  assert(api.includes('fit-check'), 'docs/api.md must document fit-check');
  for (const code of ['OPENING_TIGHT', 'THIN_WALL_OVERFILLED', 'DETAIL_LOST', 'BRIM_IN_OPENING']) {
    assert(api.includes(`\`${code}\``), `docs/api.md must document fit-check code ${code}`);
  }
  const lim = read('docs/limitations.md');
  assert(lim.includes('fit-check'), 'docs/limitations.md must document drawplate fit-check limitations');
  assert(
    /not (?:yet )?(?:physically )?print-tested/i.test(lim)
      && /does not promise physical fit|never promises physical fit/i.test(lim),
    'docs/limitations.md must state that fit-check is not print-tested and does not promise physical fit'
  );
  const readme = read('README.md');
  assert(readme.includes('drawplate fit-check'), 'README.md must document drawplate fit-check');
});

function readZipEntries(buf) {
  const out = new Map();
  let eocd = buf.length - 22;
  while (eocd >= 0 && buf.readUInt32LE(eocd) !== 0x06054b50) eocd -= 1;
  assert(eocd >= 0, 'Not a valid PKZIP archive (missing EOCD)');
  const count = buf.readUInt16LE(eocd + 10);
  let pos = buf.readUInt32LE(eocd + 16);
  for (let i = 0; i < count; i += 1) {
    assert(buf.readUInt32LE(pos) === 0x02014b50, 'Corrupt central directory entry');
    const method = buf.readUInt16LE(pos + 10);
    const compLen = buf.readUInt32LE(pos + 20);
    const nameLen = buf.readUInt16LE(pos + 28);
    const extraLen = buf.readUInt16LE(pos + 30);
    const commentLen = buf.readUInt16LE(pos + 32);
    const localPos = buf.readUInt32LE(pos + 42);
    const name = buf.subarray(pos + 46, pos + 46 + nameLen).toString('utf8');
    const localNameLen = buf.readUInt16LE(localPos + 26);
    const localExtraLen = buf.readUInt16LE(localPos + 28);
    const dataStart = localPos + 30 + localNameLen + localExtraLen;
    const comp = buf.subarray(dataStart, dataStart + compLen);
    out.set(name, method === 0 ? comp : inflateRawSync(comp));
    pos += 46 + nameLen + extraLen + commentLen;
  }
  return out;
}

check('Judge kit & cross-platform pairing: clean-room .3mf/.gcode.3mf fixtures and Mac/Windows/Linux setup match', () => {
  const kitReadme = read('fixtures/judge_kit/README.md');
  const prov = read('docs/provenance.md');
  assert(prov.includes('fixtures/judge_kit/'), 'docs/provenance.md must document fixtures/judge_kit/');
  const slicerWords = /^(?:[GMT]\d+|EXCLUDE_OBJECT_(?:DEFINE|START|END)|SET_PRINT_STATS_INFO|SET_VELOCITY_LIMIT|T\[next_extruder\])$/;
  for (const name of ['bushing_plate.3mf', 'bushing_clean.gcode.3mf', 'bushing_tight_hole.gcode.3mf']) {
    const rel = path.join('fixtures', 'judge_kit', name);
    const abs = path.join(ROOT, rel);
    assert(fs.existsSync(abs), `Missing judge_kit fixture: ${rel}`);
    const bytes = fs.readFileSync(abs);
    const sha = createHash('sha256').update(bytes).digest('hex');
    assert(kitReadme.includes(sha), `fixtures/judge_kit/README.md must list SHA-256 ${sha} for ${name}`);
    const entries = readZipEntries(bytes);
    let gcodeMm = null;
    let sliceMeters = null;
    for (const [entryName, entryBuf] of entries) {
      if (entryName.endsWith('.png')) continue;
      const text = entryBuf.toString('utf8');
      assert(!/\/Users\/|\/home\/|:\\Users\\/i.test(text), `${rel}:${entryName} contains a personal path`);
      if (entryName.endsWith('.gcode')) {
        const words = text.split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith(';')).map((l) => l.split(/\s+/)[0]);
        const vendor = [...new Set(words)].filter((w) => !slicerWords.test(w));
        assert(!vendor.length, `${rel}:${entryName} holds vendor macros: ${vendor.join(', ')}`);
        const mmMatch = text.match(/^; filament used \[mm\] = ([\d.]+)/m);
        if (mmMatch) gcodeMm = Number(mmMatch[1]);
      }
      if (entryName === 'Metadata/slice_info.config') {
        const mMatch = text.match(/used_m="([\d.]+)"/);
        if (mMatch) sliceMeters = Number(mMatch[1]);
      }
    }
    if (gcodeMm !== null && sliceMeters !== null) {
      assert(Math.abs(gcodeMm / 1000 - sliceMeters) <= 0.02, `${rel} slice_info used_m=${sliceMeters} disagrees with G-code ${gcodeMm} mm`);
    }
  }
  // Pre-built CLI docs unpack into gitignored scratch/bin (never overwriting tracked files in repo root) and cover all 3 OSes.
  const basics = read('web/src/lib/basics.ts');
  const cockpitRel = basics.match(/export const COCKPIT_RELEASE = '(v\d+\.\d+\.\d+)';/)?.[1];
  assert(cockpitRel, 'basics.ts must export COCKPIT_RELEASE');
  const cockpitMarker = `web/dist/.cockpit-${cockpitRel}`;
  const cockpitMarkerWin = `web\\dist\\.cockpit-${cockpitRel}`;
  const repoUrl = basics.match(/REPO_URL = '([^']+)'/)?.[1];
  const expectedTarUrl = `${repoUrl}/releases/download/${cockpitRel}/drawplate-cockpit.tar.gz`;
  const expectedZipUrl = `${repoUrl}/releases/download/${cockpitRel}/drawplate-cockpit.zip`;

  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md']) {
    const doc = read(rel);
    for (const required of [
      'drawplate-windows-x86_64.zip',
      'drawplate-macos-arm64.tar.gz',
      'drawplate-linux-x86_64.tar.gz',
      'scratch/bin',
      'scratch\\bin',
      cockpitMarker,
      cockpitMarkerWin,
      expectedTarUrl,
      expectedZipUrl,
    ]) {
      assert(doc.includes(required), `${rel} must include ${required}`);
    }
    assert(!/Expand-Archive\s+-Force\s+drawplate\.zip\s+\./.test(doc), `${rel} must not unpack release ZIP over tracked files in repo root`);
    assert(!/\bcurl\b[^|;\n]*\|\s*tar\b/.test(doc), `${rel} must not pipe curl directly into tar (macOS bsdtar exits 0 on 0-byte stdin)`);
    for (const line of doc.split('\n')) {
      if (/Expand-Archive\s+-Force\s+drawplate-cockpit\.zip\s+\./.test(line)) {
        assert(line.includes('"$HOME\\drawplate"'), `${rel} must only unpack drawplate-cockpit.zip inside "$HOME\\drawplate"`);
      }
    }
  }
  for (const pinDoc of ['README.md', 'docs/api.md']) {
    assert(!/DRAWPLATE_PIN=['"](?!\$DRAWPLATE_PIN\b)[^'"]+['"]/.test(read(pinDoc)), `${pinDoc} must not put an inline DRAWPLATE_PIN secret in shell history`);
  }
  assert(!/\bcurl\b[^|;\n]*\|\s*tar\b/.test(basics), 'basics.ts must not pipe curl directly into tar (macOS bsdtar exits 0 on 0-byte stdin)');
  assert(/PAIR_ON_A_MAC = `[^`]*curl -fLo drawplate\.tgz [^`]*\/releases\/latest\/download\/drawplate-macos-arm64\.tar\.gz && tar -xzf drawplate\.tgz && rm -f drawplate\.tgz && \.\/drawplate pair-orca`/.test(basics), 'PAIR_ON_A_MAC mismatch');
  assert(/PAIR_ON_WINDOWS = `[^`]*\/releases\/latest\/download\/drawplate-windows-x86_64\.zip; if \(\$LASTEXITCODE -eq 0\) \{[^`]*pair-orca \}`/.test(basics), 'PAIR_ON_WINDOWS mismatch');
  assert(/PAIR_ON_LINUX = `[^`]*curl -fLo drawplate\.tgz [^`]*\/releases\/latest\/download\/drawplate-linux-x86_64\.tar\.gz && tar -xzf drawplate\.tgz && rm -f drawplate\.tgz && \.\/drawplate pair-orca`/.test(basics), 'PAIR_ON_LINUX mismatch');
  assert(basics.includes('drawplate-cockpit.tar.gz') && basics.includes('drawplate-cockpit.zip'), 'basics.ts must export drawplate-cockpit archive URLs');
  assert(
    basics.includes("$ProgressPreference = 'SilentlyContinue'") &&
      read('scripts/package-cockpit.mjs').includes("$ProgressPreference = 'SilentlyContinue'") &&
      read('scripts/package-cockpit.mjs').includes("$ErrorActionPreference = 'Stop'") &&
      read('scripts/package-cockpit.mjs').includes('psEnv.PSModulePath') &&
      read('scripts/package-cockpit.mjs').includes('SystemRoot: sysRoot'),
    'package-cockpit.mjs must disable Write-Progress, isolate Windows PowerShell 5.1 PSModulePath from pwsh 7, and pass SystemRoot for Winsock',
  );
  assert(/export function watchCommand\(/.test(basics) && /export function isPrinterAddress\(/.test(basics), 'basics.ts must export watchCommand and isPrinterAddress');
  assert(!read('web/src/pages/Tools.tsx').includes('Build Drawplate once'), 'Tools.tsx must not require compiling Drawplate for /watch');
  const indexHtml = read('web/index.html');
  for (const directive of ["object-src 'none'", "base-uri 'self'", "form-action 'self'"]) {
    assert(indexHtml.includes(directive), `web/index.html CSP must include ${directive}`);
  }
  for (const rel of walkFiles('cockpit', ['.mjs'])) {
    assert(!/import\s*\{[^}]*\bcrc32\b[^}]*\}\s*from\s*['"]node:zlib['"]/.test(read(rel)), `${rel} must import crc32 from zip.mjs rather than node:zlib (Node 20.0+ compatibility)`);
  }
  assert(
    read('cockpit/server.mjs').includes('!isAuthOriginAllowed(req)') &&
      !read('cockpit/sentinel.mjs').includes("if (restarted && sample.state === 'printing')"),
    'cockpit must enforce Origin checks on POST /auth and start Sentinel runs even when first observed paused',
  );
  const relYml = read('.github/workflows/release.yml');
  assert(
    relYml.includes('Tag must equal COCKPIT_RELEASE') &&
      relYml.includes('scripts/package-cockpit.mjs --out-dir dist --verify') &&
      relYml.includes('verify-cockpit-compat:') &&
      relYml.includes('node: "20.11.0"') &&
      relYml.includes('windows-latest') &&
      /needs:\s*\[build,\s*build-cockpit,\s*verify-cockpit-compat\]/.test(relYml) &&
      relYml.includes('drawplate-cockpit.tar.gz') &&
      relYml.includes('drawplate-cockpit.zip'),
    'release.yml must build, Node-20.11/Windows-PS5.1 smoke-verify, and require verify-cockpit-compat before publish',
  );
  for (const wf of ['.github/workflows/ci.yml', '.github/workflows/release.yml', '.github/workflows/pages.yml']) {
    assert(!read(wf).includes('dtolnay/rust-toolchain@stable'), `${wf} must pin rust-toolchain (1.100.1) rather than floating @stable`);
  }
});

// 5b. The public links, asked for the way a judge's browser asks: signed out. Run it after publishing (optional --links)
if (LINKS) {
  const basics = read('web/src/lib/basics.ts');
  const repo = basics.match(/REPO_URL = '([^']+)'/)[1];
  const open = /REPO_PUBLIC = true;/.test(basics);
  const site = basics.match(/SITE_URL = '([^']+)'/)[1] + '/';
  const wanted = new Set([site, ...['LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md'].map((f) => site + f)]);
  // The site shows no link into a private repository, so those are only asked for once it is open.
  const ours = (url) => url.startsWith(site.slice(0, -1)) || (open && url.startsWith(repo));
  for (const rel of ['README.md', 'JUDGE_60S_PROOF.md', 'SECURITY.md', 'CHANGELOG.md', 'CONTRIBUTING.md', ...walkFiles('docs', ['.md'])]) {
    const content = read(rel);
    for (const [, url] of content.matchAll(/\]\((https:\/\/[^)\s]+)\)/g)) if (ours(url)) wanted.add(url);
    for (const [url] of content.matchAll(/https:\/\/github\.com\/[^\s`"')>;|]+\/releases\/(?:latest\/download|download\/v\d+\.\d+\.\d+)\/[^\s`"')>;|]+/g)) {
      if (ours(url)) wanted.add(url);
    }
  }
  if (open) {
    wanted.add(repo).add(`${repo}/blob/main/${facts.accuracy.docPath}`);
    const cockpitRel = basics.match(/export const COCKPIT_RELEASE = '(v\d+\.\d+\.\d+)';/)?.[1];
    if (cockpitRel) {
      wanted.add(`${repo}/releases/download/${cockpitRel}/drawplate-cockpit.tar.gz`);
      wanted.add(`${repo}/releases/download/${cockpitRel}/drawplate-cockpit.zip`);
    }
    for (const asset of ['drawplate-macos-arm64.tar.gz', 'drawplate-windows-x86_64.zip', 'drawplate-linux-x86_64.tar.gz']) {
      wanted.add(`${repo}/releases/latest/download/${asset}`);
    }
    for (const rel of walkFiles('web/src', ['.tsx']))
      for (const [, at] of read(rel).matchAll(/<RepoLink\b[^>]*\bpath="([^"]+)"/g)) wanted.add(repo + at);
  }
  for (const url of wanted) {
    const isBinary = /\.(?:tar\.gz|zip)$/.test(url);
    const status = await fetch(url, {
      method: isBinary ? 'HEAD' : 'GET',
      signal: AbortSignal.timeout(20000),
    }).then((r) => r.status, (e) => String(e.cause?.code ?? e.name));
    check(`Public link opens signed out: ${url}`, () => assert(status === 200, `got ${status}, a judge would see an error page`));
  }
}

// 6. Full empirical build/test gate (optional --full)
if (FULL) {
  const env = {
    ...process.env,
    PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH || ''}`,
    CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || '4',
  };

  check('Rust clippy (-D warnings)', () => {
    execFileSync('cargo', ['clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings'], {
      cwd: ROOT,
      env,
      stdio: 'pipe',
    });
  });

  check('Rust workspace tests match spec/facts.json exact count', () => {
    const out = execFileSync('cargo', ['test', '--workspace', '--locked', '--quiet'], {
      cwd: ROOT,
      env,
      encoding: 'utf8',
    });
    const passed = passedIn(out);
    let ignored = 0;
    for (const m of out.matchAll(/passed;\s+0\s+failed;\s+(\d+)\s+ignored/g)) ignored += Number(m[1]);
    assert(
      passed === facts.verification.workspacePassingTests,
      `cargo test passed=${passed} != spec/facts.json workspacePassingTests=${facts.verification.workspacePassingTests} (update spec/facts.json and JUDGE_60S_PROOF.md together)`
    );
    assert(
      ignored === facts.verification.workspaceIgnoredTests,
      `cargo test ignored=${ignored} != spec/facts.json workspaceIgnoredTests=${facts.verification.workspaceIgnoredTests}`
    );
  });

  check(
    `Offline deterministic proofs (${facts.verification.offlineProofCount}/${facts.verification.offlineProofCount})`,
    () => {
    const out = execFileSync('cargo', ['run', '--locked', '-p', 'drawplate-cli', '--', 'prove', '--offline'], {
      cwd: ROOT,
      env,
      encoding: 'utf8',
    });
    const expected = `${facts.verification.offlineProofCount}/${facts.verification.offlineProofCount} passed`;
    assert(out.includes(expected), `Expected "${expected}" in offline proof output`);
  });

  // Rebuilt here, or a page built from last week's engine would agree with itself and pass.
  check('Browser engine is built from the crates on disk', () => {
    const home = process.env.HOME;
    const remap = [[home, '/build'], [process.env.CARGO_HOME || path.join(home, '.cargo'), '/cargo'], [ROOT, '/src']];
    execFileSync('cargo', ['build', '--locked', '--target', 'wasm32-unknown-unknown', '--profile', 'wasm-release', '-p', 'drawplate-wasm'], {
      cwd: ROOT,
      // One flag to an item, so a folder name with a space in it stays whole.
      env: { ...env, CARGO_ENCODED_RUSTFLAGS: remap.map(([from, to]) => `--remap-path-prefix=${from}=${to}`).join('\x1f') },
      stdio: 'pipe',
    });
    const built = path.join(process.env.CARGO_TARGET_DIR || path.join(ROOT, 'target'), 'wasm32-unknown-unknown/wasm-release/drawplate_wasm.wasm');
    execFileSync('wasm-bindgen', ['--target', 'web', '--out-dir', 'web/public/pkg', built], { cwd: ROOT, env, stdio: 'pipe' });
  });

  check('Web build (npm --prefix web run build)', () => {
    execFileSync('npm', ['--prefix', 'web', 'run', 'build'], {
      cwd: ROOT,
      env,
      stdio: 'pipe',
    });
  });

  check('The published result table counts to the same score with its own script', () => {
    const out = execFileSync('python3', ['fixtures/accuracy/scripts/score.py', '--recount', facts.accuracy.tablePath], { cwd: ROOT, env, encoding: 'utf8' });
    assert(out.includes(`RIGHT: ${facts.accuracy.right}/${facts.accuracy.counted} `), `score.py says: ${out.split('\n')[0]}`);
  });

  check('Judge kit CLI walkthrough: passport 21/21, verify PASS, and fit-check CLEAR vs OPENING_TIGHT', () => {
    const pass = execFileSync('cargo', ['run', '--locked', '-p', 'drawplate-cli', '--', 'passport', 'fixtures/judge_kit/bushing_clean.gcode.3mf'], { cwd: ROOT, env, encoding: 'utf8' });
    assert(pass.includes('rules=21 passed=21 failed=0 warnings=0'), `passport unexpected output: ${pass.split('\n')[0]}`);
    const verifyTight = execFileSync('cargo', ['run', '--locked', '-p', 'drawplate-cli', '--', 'verify', 'fixtures/judge_kit/bushing_tight_hole.gcode.3mf'], { cwd: ROOT, env, encoding: 'utf8' });
    assert(verifyTight.startsWith('[PASS]') && verifyTight.includes('violations=0'), `verify tight unexpected output: ${verifyTight.split('\n')[0]}`);
    const fitClean = execFileSync('cargo', ['run', '--locked', '-p', 'drawplate-cli', '--', 'fit-check', 'fixtures/judge_kit/bushing_clean.gcode.3mf', '--project', 'fixtures/judge_kit/bushing_plate.3mf'], { cwd: ROOT, env, encoding: 'utf8' });
    assert(fitClean.includes('No problem found'), `fit-check clean unexpected output: ${fitClean.split('\n')[0]}`);
    let tightCode = 0;
    let tightOut = '';
    try {
      execFileSync('cargo', ['run', '--locked', '-p', 'drawplate-cli', '--', 'fit-check', 'fixtures/judge_kit/bushing_tight_hole.gcode.3mf', '--project', 'fixtures/judge_kit/bushing_plate.3mf'], { cwd: ROOT, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    } catch (err) {
      tightCode = err.status ?? 0;
      tightOut = String(err.stdout ?? '');
    }
    assert(tightCode === 1 && tightOut.includes('drawn 6.00 mm wide, but the paths leave 5.20 mm'), `fit-check tight expected exit 1 with 5.20 mm socket, got exit=${tightCode}`);
  });
  check('Standalone pre-packaged cockpit archives build deterministically and boot cleanly (--verify)', () => {
    execFileSync('node', ['scripts/package-cockpit.mjs', '--verify'], { cwd: ROOT, env, stdio: 'pipe' });
  });
}

// 7. What was built: the page, the worker, the SDK and the offline copy (--artifacts and --full)
if (ARTIFACTS) {
  check('Built page, worker, SDK and local API share one verifier', () => {
    const loaders = ['worker.js', 'sdk/drawplate.js'];
    const runtime = ['drawplate_wasm.js', 'drawplate_wasm_bg.wasm'];
    const hash = createHash('sha256');
    const bytes = (rel) => fs.readFileSync(path.join(ROOT, 'web', rel));
    for (const name of [...loaders, ...runtime.map((r) => 'pkg/' + r)]) hash.update(bytes('public/' + name));
    const api = read('web/public/worker.js').match(/WASM_CACHE_KEY = '([^']+)'/)?.[1];
    const id = api + '-' + hash.digest('hex').slice(0, 16);
    for (const name of loaders) {
      const source = read('web/dist/' + name);
      assert(source.includes(`WASM_CACHE_KEY = '${id}'`), 'Stale engine key in ' + name);
      for (const entry of runtime)
        assert(source.includes('/pkg/' + id + '/' + entry), 'Unpinned runtime in ' + name);
    }
    const scripts = walkFiles('web/dist/assets', ['.js']);
    assert(scripts.some((file) => read(file).includes(id)), 'Studio engine key is stale');
    for (const entry of runtime) {
      const built = bytes('dist/pkg/' + id + '/' + entry);
      for (const dir of ['public', 'dist'])
        assert(bytes(dir + '/pkg/' + entry).equals(built), 'Mismatched engine bytes for ' + entry);
    }
  });

  check('The offline copy packs from this build and holds the same engine', () => {
    const { html, engine } = packOffline(path.join(ROOT, 'web/dist'));
    const stored = JSON.parse(html.match(/id="dp-files">([\s\S]*?)<\/script>/)[1]);
    const packed = Buffer.from(stored['/engine.wasm'].base64, 'base64');
    const current = fs.readFileSync(path.join(ROOT, 'web/public/pkg/drawplate_wasm_bg.wasm'));
    assert(packed.equals(withoutHomeFolder(current)), `The offline copy holds another engine than web/public/pkg (${engine})`);
    const size = Buffer.byteLength(compressOffline(html)) / 1e6;
    for (const rel of ['README.md', 'docs/limitations.md', 'JUDGE_60S_PROOF.md']) {
      const said = Number(read(rel).match(/about ([\d.]+) (?:MB\. |million bytes)/)?.[1]);
      assert(Math.abs(said - size) <= 0.2, `${rel} says the offline copy is ${said} MB, and it is ${size.toFixed(1)} MB`);
    }
  });

  // The guide once showed a receipt that no engine gave, because it was only held against spec/facts.json.
  const engine = await import('../web/public/pkg/drawplate_wasm.js').catch((err) => ({ err }));
  check('The published TPU receipt is the one the built engine gives', () => {
    assert(!engine.err, `Build the browser engine first: ${engine.err?.message}`);
    engine.initSync({ module: fs.readFileSync(path.join(ROOT, 'web/public/pkg/drawplate_wasm_bg.wasm')) });
    const file = fs.readFileSync(path.join(ROOT, 'fixtures/gcode/tpu-spike-06.gcode'));
    const { receipt, report } = JSON.parse(engine.verify_gcode_receipt_json(file, '{}'));
    const want = facts.receipts.tpuSpikeReceiptId;
    assert(receipt.receiptId === want, `the engine gives ${receipt.receiptId}, spec/facts.json says ${want}. Update spec/facts.json and JUDGE_60S_PROOF.md together.`);
    assert(report.verdict === 'FAIL', `tpu-spike-06.gcode must fail, got ${report.verdict}`);
  });
}

if (FULL) {
  const env = { ...process.env, PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH || ''}` };

  check('Cockpit security, HTTP, MCP & native parity tests', () => {
    const testFiles = walkFiles('cockpit/test', ['.test.mjs']);
    const out = execFileSync('node', ['--test', ...testFiles], {
      cwd: ROOT,
      env,
      encoding: 'utf8',
    });
    const m = out.match(/[#ℹ]\s*pass\s+(\d+)/);
    const passCount = m ? Number(m[1]) : 0;
    assert(
      passCount === facts.verification.cockpitTestCount,
      `cockpit tests passed=${passCount} != spec/facts.json cockpitTestCount=${facts.verification.cockpitTestCount}`
    );
  });

  check('Web pre-flight, Peel Lab & receipt unit tests', () => {
    const testFiles = walkFiles('web/test', ['.test.mjs']);
    const out = execFileSync('node', ['--experimental-strip-types', '--test', ...testFiles], {
      cwd: ROOT,
      env,
      encoding: 'utf8',
    });
    const m = out.match(/[#ℹ]\s*pass\s+(\d+)/);
    const passCount = m ? Number(m[1]) : 0;
    assert(
      passCount === facts.verification.webTestCount,
      `web tests passed=${passCount} != spec/facts.json webTestCount=${facts.verification.webTestCount}`
    );
  });
}

console.log(`Drawplate Truth Gate (${FULL ? 'FULL' : 'FAST'}): ${checks.filter((c) => c.ok).length}/${checks.length} passed`);
for (const c of checks) {
  console.log(`  ${c.ok ? '[PASS]' : '[FAIL]'} ${c.name}${c.ok ? '' : ' -> ' + c.msg}`);
}

if (failures.length > 0) {
  process.exit(1);
}
