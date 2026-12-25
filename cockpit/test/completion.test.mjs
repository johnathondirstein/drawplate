/** A person gets a plain, true answer: start-up mistakes, demo labels, and patch and convert results. */
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { findProgram } from '../cli-tools.mjs';
import { BADGE_KINDS, buildBadge, buildTotem, buildWled } from '../ecosystem.mjs';
import { createCockpitServer, listenUrls } from '../server.mjs';
import { statusQuery } from '../u1-telemetry.mjs';
import { crc32 } from '../zip.mjs';

const COCKPIT_DIR = fileURLToPath(new URL('..', import.meta.url));
const fixture = (...name) => fs.readFileSync(path.join(COCKPIT_DIR, '..', 'fixtures', ...name));
const QUIET_ENV = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('DRAWPLATE_')));

/** Runs the server program until it exits. One that starts serving is stopped after the time limit. */
function startCli(args, script = path.join(COCKPIT_DIR, 'server.mjs')) {
  return new Promise((resolve) => {
    execFile(process.execPath, [script, ...args], { env: QUIET_ENV, timeout: 10_000 }, (err, stdout, stderr) => {
      resolve({ code: err ? (err.code ?? err.signal) : 0, stdout, stderr });
    });
  });
}

/** One plain message on stderr, no stack trace, and a failing exit code. */
function assertPlainRefusal({ code, stderr }, ...says) {
  assert.equal(code, 1, stderr);
  assert.doesNotMatch(stderr, /^\s+at |node:events|Node\.js v|EADDRINUSE|throw /m, stderr);
  assert.ok(stderr.trim().split('\n').length <= 2, stderr);
  for (const pattern of says) assert.match(stderr, pattern);
}

test('start-up: a busy port is named, with another one to try', async (t) => {
  const other = http.createServer();
  await new Promise((resolve) => other.listen(0, '127.0.0.1', resolve));
  t.after(() => other.close());
  const { port } = other.address();
  assertPlainRefusal(await startCli(['--demo', '--port', String(port)]), new RegExp(`Port ${port} is already in use`), /--port \d+/);
});

test('start-up: a mistyped flag, a missing value and a bad value are each said in plain words', async () => {
  assertPlainRefusal(await startCli(['--demo', '--prot', '7894']), /"--prot" is not a flag/, /Usage: node cockpit\/server\.mjs/);
  assertPlainRefusal(await startCli(['--demo', '--port']), /--port needs a value/);
  assertPlainRefusal(await startCli(['--demo', '--port', 'abc']), /whole number from 1 to 65535, not "abc"/);
  assertPlainRefusal(await startCli(['--demo', '--pin=4829']), /--pin .*space/);
  assert.doesNotMatch((await startCli(['--demo', '--pin=4829'])).stderr, /4829/);
  assertPlainRefusal(await startCli(['--demo', '--host', '0.0.0.0']), /without --pin/);
});

async function freePort() {
  const server = http.createServer();
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return String(port);
}

/** The cockpit as a fresh clone has it: the source is there, nothing is built. */
function freshClone(t) {
  // The real path, or the program would not see that it is the one being run (macOS temp is a link).
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'drawplate-clone-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.cpSync(COCKPIT_DIR, path.join(root, 'cockpit'), { recursive: true, filter: (from) => path.basename(from) !== 'test' });
  fs.mkdirSync(path.join(root, 'web'));
  fs.writeFileSync(path.join(root, 'web', 'index.html'), '<!doctype html>');
  return root;
}

/** Stands in for a build output. The start-up check only looks for the files. */
function built(root, ...names) {
  for (const name of names) {
    fs.mkdirSync(path.dirname(path.join(root, 'web', name)), { recursive: true });
    fs.writeFileSync(path.join(root, 'web', name), '');
  }
}

const ENGINE_BUILD = /cargo build --locked --target wasm32-unknown-unknown[\s\S]*wasm-bindgen --target web/;
const APP_BUILD = /npm ci && npm run build/;

test('start-up: a clone that is not built says which build step is missing', async (t) => {
  const port = await freePort();
  const run = (root) => startCli(['--demo', '--port', port], path.join(root, 'cockpit', 'server.mjs'));
  const refusal = async (root) => {
    const { code, stdout, stderr } = await run(root);
    assert.equal(code, 1, stdout + stderr);
    assert.equal(stdout, '', 'it must not announce a page it cannot serve');
    assert.doesNotMatch(stderr, /ENOENT|^\s+at /m);
    assert.ok(!stderr.includes(root), stderr);
    return stderr;
  };

  const bare = freshClone(t);
  const both = await run(bare);
  assert.equal(both.code, 1, both.stdout);
  assert.match(both.stderr, ENGINE_BUILD);
  assert.match(both.stderr, APP_BUILD);

  const noApp = freshClone(t);
  built(noApp, 'public/pkg/drawplate_wasm.js', 'public/pkg/drawplate_wasm_bg.wasm');
  const app = await refusal(noApp);
  assert.match(app, APP_BUILD);
  assert.doesNotMatch(app, ENGINE_BUILD);

  const noEngine = freshClone(t);
  built(noEngine, 'dist/index.html');
  const engine = await refusal(noEngine);
  assert.match(engine, ENGINE_BUILD);
  assert.doesNotMatch(engine, APP_BUILD);
});

test('engine not built: MCP says so without a file path', async (t) => {
  const root = freshClone(t);
  const request = {
    jsonrpc: '2.0', id: 1, method: 'tools/call',
    params: { name: 'drawplate_verify_gcode', arguments: { gcode: 'G28\n' } },
  };
  const out = await new Promise((resolve) => {
    const child = execFile(
      process.execPath,
      [path.join(root, 'cockpit', 'mcp.mjs')],
      { env: QUIET_ENV, timeout: 10_000 },
      (_err, stdout) => resolve(stdout),
    );
    child.stdin.end(`${JSON.stringify(request)}\n`);
  });
  assert.match(out, /engine is not built yet/);
  assert.match(out, /wasm-bindgen/);
  assert.ok(!out.includes('ENOENT') && !out.includes(root), out);
});

// ---- Demo data is labelled as demo -----------------------------------------------------------

async function demoServer(t) {
  const server = createCockpitServer({ demo: true });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  return `http://127.0.0.1:${server.address().port}`;
}

test('demo: every badge says demo where a person can see and hear it', async (t) => {
  const base = await demoServer(t);
  for (const kind of BADGE_KINDS) {
    const svg = await (await fetch(`${base}/v1/badge/${kind}.svg`)).text();
    assert.match(svg, /aria-label="[^"]*Demo/, kind);
    assert.match(svg, /<title>[^<]*Demo/, kind);
    assert.match(svg, /<text [^>]*>Demo /, `${kind}: the words drawn on the badge`);
    assert.doesNotMatch(svg, />Snapmaker U1</, `${kind}: demo must not pass for a printer`);
  }
});

test('demo: every answer about the printer says it is demo data', async (t) => {
  const base = await demoServer(t);
  const json = async (route) => (await fetch(`${base}${route}`)).json();
  assert.equal((await json('/v1/printer/totem')).demo, true);
  assert.equal((await json('/v1/printer/totem?format=wled')).demo, true);
  for (const route of [
    '/api/status', '/v1/health', '/v1/integrations/homeassistant', '/v1/link', '/api/recorder', '/api/u1/files',
    '/api/u1/topography', '/api/u1/hardware-health',
  ]) {
    assert.equal((await json(route)).mode, 'RECORDED_DEMO', route);
  }

  const stop = new AbortController();
  t.after(() => stop.abort());
  const events = await fetch(`${base}/v1/printer/events`, { signal: stop.signal });
  let seen = '';
  for await (const chunk of events.body) {
    seen += Buffer.from(chunk).toString('utf8');
    if (/event: status\ndata: .*\n\n/.test(seen)) break;
  }
  const data = [...seen.matchAll(/^data: (.*)$/gm)].map((m) => JSON.parse(m[1]));
  assert.ok(data.length > 0, seen);
  for (const event of data) assert.equal(event.demo, true, seen);
});

test('a live printer is never labelled demo', () => {
  const live = { mode: 'LIVE', stale: false, state: 'printing', progressPct: 40 };
  const totem = buildTotem(live, { state: 'pass' });
  assert.equal('demo' in totem, false);
  assert.equal('demo' in buildWled(totem), false);
  for (const kind of BADGE_KINDS) assert.doesNotMatch(buildBadge(kind, live, { state: 'pass' }), /demo/i, kind);
  assert.match(buildBadge('status', live, {}), /aria-label="Snapmaker U1: printing 40%"/);
});

// ---- A file that was not fixed is not handed out as fixed -----------------------------------

const post = (base, route, body) =>
  fetch(`${base}${route}`, { method: 'POST', headers: { 'content-type': 'application/octet-stream' }, body });

/** A short print that passes as it stands: the two-layer excerpt, declared as two layers. */
const CLEAN = `; filament_type = PLA;PLA;PLA;PLA\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n${fixture('gcode', 'pla-06.gcode')
  .toString('utf8')
  .replace('; total layer number: 20\n', '; total layer number: 2\n')
  .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ')
  .replace(/^;[ \t]*(filament_type|filament_settings_id|nozzle_diameter).*\n/gim, '')}`;
/** The flow spike can be fixed here. A layer count that does not match the file cannot. */
const HALF_FIXABLE = fixture('gcode', 'tpu-spike-06.gcode')
  .toString('utf8')
  .replace('; total layer number: 52\n', '; total layer number: 90\n');

test('patch emit=gcode: a file that still does not pass is not sent back as a patched file', async (t) => {
  const base = await demoServer(t);
  for (const [body, changed, says] of [
    [fixture('gcode', 'pla-06.gcode'), false, /Nothing could be fixed automatically/],
    [HALF_FIXABLE, true, /still does not pass/],
  ]) {
    const res = await post(base, '/v1/patch?emit=gcode', body);
    assert.equal(res.status, 422);
    assert.match(res.headers.get('content-type'), /^application\/json/);
    const json = await res.json();
    assert.match(json.error, says);
    assert.deepEqual([json.ok, json.code, json.changed, json.verdict], [false, 'NOT_FIXED', changed, 'FAIL']);
  }

  const fixed = await post(base, '/v1/patch?emit=gcode', fixture('gcode', 'tpu-spike-06.gcode'));
  assert.deepEqual([fixed.status, fixed.headers.get('x-drawplate-changed'), fixed.headers.get('x-drawplate-verdict')], [200, 'true', 'PASS']);
  const clean = await post(base, '/v1/patch?emit=gcode', CLEAN);
  assert.deepEqual([clean.status, clean.headers.get('x-drawplate-changed')], [200, 'false']);
  assert.equal(await clean.text(), CLEAN);
});

test('mcp patch_gcode writes no file when the result still does not pass', async (t) => {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'drawplate-unfixed-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'job.gcode'), fixture('gcode', 'pla-06.gcode'));
  const [answer] = await mcp(root, [['patch_gcode', { inputPath: 'job.gcode', outputPath: 'fixed.gcode' }]]);
  const json = JSON.parse(answer.content[0].text);
  assert.match(json.notFixed, /Nothing could be fixed automatically/);
  assert.equal(json.outputPath, null);
  assert.equal('patchedGcode' in json, false);
  assert.equal(fs.existsSync(path.join(root, 'fixed.gcode')), false);
});

// ---- A check that could not be finished is not called a failed one ---------------------------

const SPIKE = fixture('gcode', 'tpu-spike-06.gcode').toString('utf8');
const noNozzle = (gcode) => gcode.replace(/^;[ \t]*nozzle_diameter.*\n/gim, '');
const unknownMacro = (gcode) => gcode.replace(/\nG1 /, '\nMYSTERY_MACRO\nG1 ');
const unknownMaterial = (gcode) => gcode.replace(/^; filament_type = .*$/m, '; filament_type = XYZ;XYZ;XYZ;XYZ');

const NO_NOZZLE_SAYS = /does not say which nozzle it is for.*Send it again with the nozzle size, 0\.4 or 0\.6 mm\./;
const MACRO_SAYS = /a command Drawplate does not know \(MYSTERY_MACRO\)/;
const FAILED_CHECK_WORDS = /flagged|highlighted|Nothing could be fixed|does not pass|remaining issue/i;

test('patch: a check that could not be finished says why, not that a setting is wrong', async (t) => {
  const base = await demoServer(t);
  for (const [name, body, changed, says] of [
    ['fixed, no nozzle', noNozzle(SPIKE), true, [NO_NOZZLE_SAYS]],
    ['fixed, unknown macro', unknownMacro(SPIKE), true, [MACRO_SAYS]],
    ['clean, no nozzle', noNozzle(CLEAN), false, [NO_NOZZLE_SAYS]],
    ['clean, unknown macro', unknownMacro(CLEAN), false, [MACRO_SAYS]],
    ['both at once', unknownMacro(noNozzle(CLEAN)), false, [NO_NOZZLE_SAYS, MACRO_SAYS]],
  ]) {
    const res = await post(base, '/v1/patch?emit=gcode', body);
    assert.equal(res.status, 422, name);
    const json = await res.json();
    assert.deepEqual([json.ok, json.code, json.changed, json.verdict], [false, 'NOT_CHECKED', changed, 'INCOMPLETE'], name);
    for (const pattern of says) assert.match(json.error, pattern, name);
    assert.match(json.error, /^No patched file was made\. /, name);
    assert.doesNotMatch(json.error, FAILED_CHECK_WORDS, name);

    const answer = await (await post(base, '/v1/patch', body)).json();
    for (const pattern of says) assert.match(answer.note, pattern, name);
    assert.doesNotMatch(answer.note, FAILED_CHECK_WORDS, name);
  }

  // Another reason gives its own words, not the macro or nozzle ones.
  const other = await (await post(base, '/v1/patch?emit=gcode&nozzle=0.6', unknownMaterial(CLEAN))).json();
  assert.equal(other.code, 'NOT_CHECKED', JSON.stringify(other));
  assert.match(other.error, /Head 1 material XYZ/);
  assert.doesNotMatch(other.error, /command Drawplate does not know|which nozzle/);

  const again = await post(base, '/v1/patch?emit=gcode&nozzle=0.6', noNozzle(SPIKE));
  assert.deepEqual([again.status, again.headers.get('x-drawplate-verdict')], [200, 'PASS'], 'the advice works');
});

test('mcp patch_gcode says why a result could not be checked, and writes no file', async (t) => {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'drawplate-unchecked-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'nozzle.gcode'), noNozzle(SPIKE));
  fs.writeFileSync(path.join(root, 'macro.gcode'), unknownMacro(CLEAN));
  const answers = await mcp(root, [
    ['patch_gcode', { inputPath: 'nozzle.gcode', outputPath: 'fixed-nozzle.gcode' }],
    ['patch_gcode', { inputPath: 'macro.gcode', outputPath: 'fixed-macro.gcode' }],
  ]);
  for (const [i, says, file] of [[0, NO_NOZZLE_SAYS, 'fixed-nozzle.gcode'], [1, MACRO_SAYS, 'fixed-macro.gcode']]) {
    const json = JSON.parse(answers[i].content[0].text);
    for (const text of [json.notFixed, json.note]) {
      assert.match(text, says);
      assert.doesNotMatch(text, FAILED_CHECK_WORDS);
    }
    assert.equal(json.outputPath, null);
    assert.equal('patchedGcode' in json, false);
    assert.equal(fs.existsSync(path.join(root, file)), false);
  }
});

/** Runs one MCP process and returns the result of each call, in order. */
function mcp(workspace, calls) {
  return new Promise((resolve) => {
    const child = execFile(
      process.execPath,
      [path.join(COCKPIT_DIR, 'mcp.mjs'), '--workspace', workspace],
      { env: QUIET_ENV, timeout: 30_000, maxBuffer: 16 * 1024 * 1024 },
      (_err, stdout) => resolve(stdout.trim().split('\n').map((line) => JSON.parse(line)).sort((a, b) => a.id - b.id).map((r) => r.result)),
    );
    child.stdin.end(calls.map(([name, args], id) =>
      `${JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/call', params: { name: `drawplate_${name}`, arguments: args } })}\n`,
    ).join(''));
  });
}

// ---- Convert says what is wrong with the model or the request -------------------------------

const STL = fixture('peel_test', 'peel_test_model.stl');

test('convert: a file answer says when the model does not fit the U1', async (t) => {
  const base = await demoServer(t);
  for (const emit of ['3mf', 'xray']) {
    const big = await post(base, `/v1/convert?emit=${emit}&scale=25.4`, STL);
    assert.equal(big.status, 200, emit);
    assert.equal(big.headers.get('x-drawplate-fits-bed'), 'false', emit);
    assert.match(big.headers.get('x-drawplate-fit-warning'), /does not fit .*270 x 270 x 270 mm/, emit);
    const fits = await post(base, `/v1/convert?emit=${emit}`, STL);
    assert.deepEqual([fits.headers.get('x-drawplate-fits-bed'), fits.headers.get('x-drawplate-fit-warning')], ['true', null], emit);
  }
});

test('convert: a broken STL is called a broken STL, not a ZIP', async (t) => {
  const base = await demoServer(t);
  const huge = Buffer.concat([Buffer.alloc(80), Buffer.from([0xff, 0xff, 0xff, 0xff])]);
  for (const [name, body, says] of [
    ['a text STL with no facets', Buffer.from('solid a\nendsolid a\n'), /text STL with no complete triangles/],
    ['84 zero bytes', Buffer.alloc(84), /not a readable \.3mf project or a complete STL/],
    ['a header claiming 4 billion triangles', huge, /not a readable \.3mf project or a complete STL/],
  ]) {
    const res = await post(base, '/v1/convert', body);
    const { error } = await res.json();
    assert.equal(res.status, 400, name);
    assert.match(error, says, name);
    assert.doesNotMatch(error, /PKZIP|central directory/, name);
  }
  // A cut-off .3mf is still an archive problem.
  const cut = await (await post(base, '/v1/convert', Buffer.from('PK\x03\x04cut off'))).json();
  assert.doesNotMatch(cut.error, /STL/);
});

/** The clean print with one first-layer line close to the edge of the plate. */
const NEAR_EDGE = CLEAN.replace(
  'G1 X144.463 Y144.873 E.83872\n',
  'G1 X144.463 Y144.873 E.83872\nG1 X1.5 Y144.873 F27000\nG1 X1.5 Y127.037 E.84296 F2100\nG1 X144.463 Y144.873 F27000\nG1 F2100\n',
);

test('patch accepts the same allow flags as verify, with the same result', async (t) => {
  const base = await demoServer(t);
  const answer = async (route) => {
    const res = await post(base, route, NEAR_EDGE);
    const json = await res.json();
    assert.equal(res.status, 200, JSON.stringify(json));
    return json;
  };
  const advised = (report) => (report.advisories ?? []).some((a) => a.code === 'COLD_CORE_INTRUSION');

  assert.equal(advised((await answer('/v1/patch')).afterReport), true);
  for (const flags of ['allowFullBed=true', 'allowFullBed=1&allowHighSwaps=true']) {
    const patched = await answer(`/v1/patch?${flags}`);
    const verified = await answer(`/v1/verify?${flags}`);
    assert.equal(advised(patched.afterReport), false, flags);
    assert.equal(patched.afterReceipt.receiptId, verified.receipt.receiptId, flags);
  }
  for (const flag of ['allowFullBed', 'allowHighSwaps']) {
    assert.equal((await post(base, `/v1/patch?${flag}=maybe`, NEAR_EDGE)).status, 400, flag);
  }
});

test('convert: an option it does not know is refused with the list of ones it does', async (t) => {
  const base = await demoServer(t);
  const refused = async (query, body = STL) => {
    const res = await post(base, `/v1/convert?${query}`, body);
    assert.equal(res.status, 400, query);
    return (await res.json()).error;
  };
  assert.match(await refused('nozle=0.6'), /"nozle".*Allowed: .*nozzle.*enableSupports/);
  assert.match(await refused('enableSupports=yes'), /enableSupports must be true or false/);
  assert.match(await refused('zeroScar=on'), /zeroScar must be true or false/);
  assert.match(await refused('preserveSource='), /preserveSource must be true or false/);
  assert.match(await refused('emit=stl'), /emit must be one of json, 3mf, xray/);
  assert.match(await refused('sample=caddy', ''), /sample must be one of nozzle-caddy/);
  for (const query of ['head=2', 'scale=2']) {
    assert.match(await refused(`sample=nozzle-caddy&${query}`, ''), /only work(s)? for .*\.stl/, query);
  }
  assert.match(await refused('preserveSource=true'), /only works for .*\.3mf/);
  assert.equal((await post(base, '/v1/convert?preserveSource=false', STL)).status, 200);
  const patch = await post(base, '/v1/patch?emit=zip', CLEAN);
  assert.equal(patch.status, 400);

  // 1 means yes here too, as it does on the other routes.
  const on = await (await post(base, '/v1/convert?enableSupports=1&head=2&scale=1&emit=json', STL)).json();
  const off = await (await post(base, '/v1/convert', STL)).json();
  assert.equal(on.report.receipt.supportStatus.eligible, true, JSON.stringify(on.report.receipt.supportStatus));
  assert.equal(off.report.receipt.supportStatus.eligible, false);
});

// ---- Round 2: start-up through a link, and one patch behaviour on three surfaces -------------

test('start-up: a folder reached through a symlink starts the same program', async (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-link-'));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const link = path.join(tmp, 'drawplate');
  // A junction needs no special right on Windows. Other systems ignore the type.
  fs.symlinkSync(path.join(COCKPIT_DIR, '..'), link, 'junction');
  const script = path.join(link, 'cockpit', 'server.mjs');
  const help = await startCli(['--help'], script);
  assert.equal(help.code, 0, help.stderr);
  assert.match(help.stdout, /node cockpit\/server\.mjs/);
  // Silence with exit 0 was the fault, so a mistake must still be answered through the link too.
  assertPlainRefusal(await startCli(['--prot'], script), /"--prot" is not a flag/);
});

test('patch: MCP takes the same allow flags as verify', async (t) => {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'drawplate-allow-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'edge.gcode'), NEAR_EDGE);
  const allow = { inputPath: 'edge.gcode', allowFullBed: true, allowHighSwaps: true };
  const [plain, patched, verified] = await mcp(root, [
    ['patch_gcode', { inputPath: 'edge.gcode' }],
    ['patch_gcode', allow],
    ['verify_gcode', allow],
  ]);
  const read = (answer) => JSON.parse(answer.content[0].text);
  const advised = (report) => (report.advisories ?? []).some((a) => a.code === 'COLD_CORE_INTRUSION');
  assert.equal(advised(read(plain).afterReport), true);
  assert.equal(advised(read(patched).afterReport), false);
  assert.equal(read(patched).afterReceipt.receiptId, read(verified).receipt.receiptId);

  const listed = await mcpTools();
  const properties = (name) => Object.keys(listed.find((tool) => tool.name === name).inputSchema.properties);
  for (const flag of ['allowFullBed', 'allowHighSwaps']) {
    assert.ok(properties('drawplate_verify_gcode').includes(flag), flag);
    assert.ok(properties('drawplate_patch_gcode').includes(flag), `patch_gcode does not list ${flag}`);
  }
});

test('patch: the JSON answer says why there is no fixed file, in the words MCP uses', async (t) => {
  const base = await demoServer(t);
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'drawplate-same-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const cases = [
    ['cut off', fixture('gcode', 'pla-06.gcode')],
    ['half fixable', HALF_FIXABLE],
    ['not checkable', noNozzle(SPIKE)],
    ['fixable', SPIKE],
  ];
  cases.forEach(([, body], i) => fs.writeFileSync(path.join(root, `${i}.gcode`), body));
  const answers = await mcp(root, cases.map((_, i) => ['patch_gcode', { inputPath: `${i}.gcode` }]));
  for (const [i, [name, body]] of cases.entries()) {
    const json = await (await post(base, '/v1/patch', body)).json();
    const fromMcp = JSON.parse(answers[i].content[0].text);
    assert.equal(json.notFixed, fromMcp.notFixed, name);
    assert.equal('notFixed' in json, name !== 'fixable', name);
    assert.equal('patchedGcode' in json, false, name);
    if (name === 'fixable') continue;
    const file = await (await post(base, '/v1/patch?emit=gcode', body)).json();
    assert.equal(json.notFixed, file.error, name);
  }
});

test('convert: the refusal for an .stl names no option that only one surface has', async (t) => {
  const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'drawplate-stlname-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'part.stl'), STL);
  const [answer] = await mcp(root, [['convert_3mf', { inputPath: 'part.stl', outputPath: 'out.3mf', preserveSourceLoadout: true }]]);
  const text = answer.content[0].text;
  assert.equal(answer.isError, true, text);
  assert.match(text, /only works for \.3mf projects\. An \.stl file has none, so leave that option out\./);
  assert.equal(fs.existsSync(path.join(root, 'out.3mf')), false);
});

/** The tools the MCP server offers, as a client would list them. */
function mcpTools() {
  return new Promise((resolve) => {
    const child = execFile(
      process.execPath,
      [path.join(COCKPIT_DIR, 'mcp.mjs')],
      { env: QUIET_ENV, timeout: 30_000 },
      (_err, stdout) => resolve(JSON.parse(stdout.trim().split('\n')[0]).result.tools),
    );
    child.stdin.end(`${JSON.stringify({ jsonrpc: '2.0', id: 0, method: 'tools/list' })}\n`);
  });
}

// ---- The first files a person tries ---------------------------------------------------------

const REPO = path.join(COCKPIT_DIR, '..');
const repoText = (rel) => fs.readFileSync(path.join(REPO, rel), 'utf8');

test('the bundled passing slice passes with nothing named on the command', async (t) => {
  const base = await demoServer(t);
  const res = await post(base, '/v1/verify', fixture('gcode', 'stock-pla-cube-pass.gcode'));
  const { receipt, report } = await res.json();
  assert.equal(receipt.claim.verdict, 'PASS');
  assert.equal(report.violationCountsByCode && Object.keys(report.violationCountsByCode).length, 0);
  assert.match(repoText('README.md'), /verify fixtures\/gcode\/stock-pla-cube-pass\.gcode\n/);
});

/** Input files named by the commands in a document's shell blocks. Outputs are left out. */
function commandInputs(markdown) {
  const commands = [...markdown.matchAll(/```bash\n([\s\S]*?)```/g)].flatMap(([, block]) =>
    block.replace(/\\\n/g, ' ').split('\n').filter((line) => !line.trimStart().startsWith('#')));
  return commands.flatMap((line) => {
    const words = line.split(/\s+/);
    return words.filter((word, i) => /\.(gcode|3mf|stl|jsonl|json)$/.test(word)
      && !['--out', '--receipt', '--fix', '>'].includes(words[i - 1])
      && !/^(scratch|\/tmp)\//.test(word.replace(/^@/, ''))).map((word) => word.replace(/^@/, ''));
  });
}

test('every input file in a pasted command is in the repository', () => {
  for (const doc of ['README.md', 'JUDGE_60S_PROOF.md']) {
    const inputs = commandInputs(repoText(doc));
    assert.ok(inputs.length > 0, `${doc} has no command that reads a file`);
    const missing = inputs.filter((file) => !fs.existsSync(path.join(REPO, file)));
    assert.deepEqual(missing, [], `${doc} names files that are not in the repository`);
  }
});

test('the licence notice is true of every bundled G-code file', () => {
  const paragraphs = repoText('THIRD_PARTY_NOTICES.md').split(/\n\s*\n/);
  const provenance = repoText('docs/provenance.md');
  const files = fs.readdirSync(path.join(REPO, 'fixtures', 'gcode')).filter((name) => name.endsWith('.gcode'));
  assert.ok(files.length > 0);
  for (const name of files) {
    const stem = name.slice(0, -'.gcode'.length);
    const naming = paragraphs.filter((p) => p.includes(`\`${stem}\``) || p.includes(`\`fixtures/gcode/${name}\``));
    assert.ok(naming.length > 0, `THIRD_PARTY_NOTICES.md does not name ${name}`);
    assert.ok(provenance.includes(stem), `docs/provenance.md does not name ${name}`);
    if (stem === 'tpu-spike-06') continue; // Drawplate wrote this one.
    assert.ok(naming.some((p) => /stripped\s+and\s+replaced\s+by\s+minimal\s+neutral\s+commands/.test(p)),
      `THIRD_PARTY_NOTICES.md must say the macro blocks in ${name} were replaced`);
  }
  // The passing slice was changed after slicing, so no document may call it an original export.
  for (const doc of ['THIRD_PARTY_NOTICES.md', 'README.md', 'JUDGE_60S_PROOF.md', 'docs/provenance.md', 'fixtures/gcode/README.md']) {
    const about = repoText(doc).split(/\n\s*\n|\n(?=- )/).filter((p) => /stock-pla-cube-pass|sliced in Snapmaker Orca 2\.4\.3 with stock/.test(p));
    assert.ok(about.length > 0, `${doc} does not name the passing slice`);
    for (const p of about) assert.doesNotMatch(p, /unmodified|untouched|unchanged|byte for byte|stock export|a real Snapmaker/i, doc);
  }
  const sum = createHash('sha256').update(fixture('gcode', 'stock-pla-cube-pass.gcode')).digest('hex');
  assert.ok(repoText('fixtures/gcode/README.md').includes(sum), 'the fixtures README shows the hash of the file as it is');
  assert.match(provenance, /Zero AGPL[^\n]*Drawplate's own source/);
});

test('the wire schema lists every printer object the cockpit asks for', () => {
  const read = repoText('docs/u1-wire-schema.md').split('## Every Field the Cockpit Reads')[1].split('\n## ')[0];
  const rows = read.split('\n').filter((line) => line.startsWith('| `')).map((line) => line.split('|')[1]).join('\n');
  const asked = decodeURIComponent(statusQuery({ includeConfig: true })).split('&').map((part) => part.split('=')[0]);
  assert.ok(asked.length >= 20);
  // The numbered objects share a row that names the first and the last of them.
  const inRange = (name) => /^extruder\d$/.test(name) || /^filament_motion_sensor e\d_filament$/.test(name);
  assert.deepEqual(asked.filter((name) => !rows.includes(`\`${name}\``) && !inRange(name)), []);
});

test('patch: a file for an 0.8 mm nozzle says it was not checked, and why', async (t) => {
  const base = await demoServer(t);
  const wide = fixture('gcode', 'stock-pla-cube-pass.gcode').toString()
    .replace(/^; nozzle_diameter = .*$/m, '; nozzle_diameter = 0.8,0.8,0.8,0.8');
  const body = await (await post(base, '/v1/patch', wide)).json();
  assert.match(body.notFixed, /Drawplate checks 0\.4 and 0\.6 mm nozzles.*0\.8 mm nozzle, so it was not checked/);
});

test('findProgram falls back to a pre-built root binary beside cockpit/ when target/ is absent', (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-find-cli-'));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const exe = process.platform === 'win32' ? 'drawplate.exe' : 'drawplate';
  const rootBin = path.join(tmp, exe);
  fs.writeFileSync(rootBin, '#!/bin/sh\n', { mode: 0o755 });
  assert.equal(findProgram({ env: {}, repo: tmp }), rootBin);

  const targetBin = path.join(tmp, 'target', 'release', exe);
  fs.mkdirSync(path.dirname(targetBin), { recursive: true });
  fs.writeFileSync(targetBin, '#!/bin/sh\n', { mode: 0o755 });
  assert.equal(findProgram({ env: {}, repo: tmp }), targetBin);
});

test('start-up: non-loopback --host enforces 8-character PIN floor, prints phone LAN URLs, and crc32 matches IEEE 802.3', async () => {
  assertPlainRefusal(await startCli(['--demo', '--host', '0.0.0.0', '--pin', 'short77']), /shorter than 8 characters/);
  assert.throws(() => createCockpitServer({ demo: true, host: '0.0.0.0', pin: '1234567' }), /shorter than 8 characters/);
  const urls = listenUrls('0.0.0.0', 7894, {
    lo0: [{ family: 'IPv4', internal: true, address: '127.0.0.1' }],
    en0: [
      { family: 'IPv4', internal: false, address: '192.168.1.42' },
      { family: 'IPv6', internal: false, address: 'fe80::1' },
    ],
  });
  assert.equal(urls.primary, 'http://127.0.0.1:7894/watch');
  assert.deepEqual(urls.lan, ['http://192.168.1.42:7894/watch']);
  assert.deepEqual(listenUrls('127.0.0.1', 7894, {}), { primary: 'http://127.0.0.1:7894/watch', lan: [] });
  assert.equal(crc32(Buffer.from('123456789', 'ascii')), 0xcbf43926);
});
