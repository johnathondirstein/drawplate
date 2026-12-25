import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { engineDirectory } from '../engine-directory.mjs';
import { createCockpitServer, OPENAPI_SPEC } from '../server.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..', '..');

async function withServer(opts, fn) {
  const server = createCockpitServer(opts);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  const base = `http://127.0.0.1:${port}`;
  try {
    await fn(base, server);
  } finally {
    server.closeAllConnections?.();
    await new Promise((resolve) => server.close(resolve));
  }
}

test('demo server refuses every mutating HTTP method with 405', async () => {
  await withServer({ demo: true }, async (base) => {
    for (const method of ['POST', 'PUT', 'PATCH', 'DELETE']) {
      const res = await fetch(`${base}/api/status`, { method });
      assert.equal(res.status, 405, `${method} must be refused`);
    }
    const gcodePost = await fetch(`${base}/printer/gcode/script`, { method: 'POST' });
    assert.equal(gcodePost.status, 405);
  });
});

test('a forged Host header gets 403 on GET and HEAD when no PIN is set (DNS rebinding)', async () => {
  // fetch() will not override Host, so send the request with node:http.
  const status = (base, method, host) =>
    new Promise((resolve, reject) => {
      const options = { method, headers: { Host: host }, agent: false };
      http
        .request(`${base}/api/status`, options, (res) => {
          res.resume();
          res.on('end', () => resolve(res.statusCode));
        })
        .on('error', reject)
        .end();
    });

  await withServer({ demo: true }, async (base) => {
    assert.equal(await status(base, 'GET', 'evil.example'), 403);
    assert.equal(await status(base, 'HEAD', 'evil.example'), 403);
    assert.equal(await status(base, 'GET', 'localhost:7894'), 200);
  });
  // With a PIN, LAN hostnames must still reach the PIN check.
  await withServer({ demo: true, pin: '4829' }, async (base) => {
    assert.equal(await status(base, 'GET', '192.168.1.20:7894'), 401);
  });
});

test('demo mode explicitly reports RECORDED_DEMO, 4 heads, and strict CSP headers', async () => {
  await withServer({ demo: true }, async (base) => {
    const res = await fetch(`${base}/api/status`);
    assert.equal(res.status, 200);
    const csp = res.headers.get('content-security-policy') || '';
    assert.ok(csp.includes("wasm-unsafe-eval"), 'CSP must allow WASM execution');
    assert.ok(csp.includes("frame-ancestors 'none'"), 'CSP must block clickjacking');
    const body = await res.json();
    assert.equal(body.mode, 'RECORDED_DEMO');
    assert.equal(body.heads.length, 4);
    assert.ok(body.observedAtIso);
    assert.ok(/synthetic/i.test(body.disclaimer));
  });
});

test('malformed URI encoding returns 400 cleanly instead of crashing', async () => {
  await withServer({ demo: true }, async (base) => {
    const res = await fetch(`${base}/%E0%A4%A`);
    assert.equal(res.status, 400);
  });
});

test('PIN lock enforces string PIN, 1024B cap (413), 401 -> 200 cookie auth', async () => {
  await withServer({ demo: true, pin: '4829' }, async (base) => {
    const unauth = await fetch(`${base}/api/status`);
    assert.equal(unauth.status, 401);

    // Non-string PIN must fail with 400
    const nonString = await fetch(`${base}/auth`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ pin: 4829 }),
    });
    assert.equal(nonString.status, 400);

    // Oversized body (> 1024 B) must fail with 413
    const huge = await fetch(`${base}/auth`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ pin: 'x'.repeat(2048) }),
    });
    assert.equal(huge.status, 413);

    const bad = await fetch(`${base}/auth`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ pin: '0000' }),
    });
    assert.equal(bad.status, 401);

    const ok = await fetch(`${base}/auth`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ pin: '4829' }),
    });
    assert.equal(ok.status, 200);
    const cookie = ok.headers.get('set-cookie');
    assert.ok(cookie && cookie.includes('drawplate_ro_auth='));

    const authed = await fetch(`${base}/api/status`, {
      headers: { Cookie: cookie.split(';')[0] },
    });
    assert.equal(authed.status, 200);
  });
});

test('path traversal and sibling prefix attempts are rejected with 404; /app serves SPA HTML', async () => {
  await withServer({ demo: true }, async (base) => {
    const res1 = await fetch(`${base}/..%2Fpackage.json`);
    assert.equal(res1.status, 404);
    const res2 = await fetch(`${base}/..%2Fcockpit/server.mjs`);
    assert.equal(res2.status, 404);
    const appRes = await fetch(`${base}/app`);
    assert.equal(appRes.status, 200);
    assert.ok((appRes.headers.get('content-type') || '').includes('text/html'));
    const csp = appRes.headers.get('content-security-policy') || '';
    assert.ok(csp.includes("font-src 'self'"), 'CSP must permit self-hosted fonts');
    assert.ok(csp.includes("style-src 'self'"), 'CSP must disallow unsafe inline styles');
  });
});

test('non-loopback host without PIN and invalid printer options are rejected', () => {
  assert.throws(() => createCockpitServer({ demo: true, host: '0.0.0.0' }), /without a PIN/i);
  assert.throws(
    () => createCockpitServer({ demo: false, printer: '192.168.1.50/evil' }),
    /Invalid --printer/i
  );
  assert.throws(
    () => createCockpitServer({ demo: false, printer: '127.0.0.1', moonrakerPort: 99999 }),
    /Invalid --moonraker-port/i
  );
});

test('live Moonraker poll transitions LIVE -> DISCONNECTED cleanly without substituting demo data', async () => {
  let mode = 'valid';
  const mockMoonraker = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    if (mode === 'valid') {
      res.end(
        JSON.stringify({
          result: {
            status: {
              print_stats: {
                state: 'printing',
                filename: '/gcodes/bracket.gcode',
                info: { current_layer: 12, total_layer: 100 },
              },
              virtual_sdcard: { progress: 0.12 },
              heater_bed: { temperature: 64.9, target: 65.0 },
              toolhead: { extruder: 'extruder1' },
              extruder: { temperature: 190.0, target: 190.0 },
              extruder1: { temperature: 252.8, target: 253.0 },
              extruder2: { temperature: 25.0, target: 0.0 },
              extruder3: { temperature: 180.0, target: 180.0 },
            },
          },
        })
      );
    } else {
      res.end(JSON.stringify({ result: { status: {} } }));
    }
  });
  await new Promise((resolve) => mockMoonraker.listen(0, '127.0.0.1', resolve));
  const mrPort = mockMoonraker.address().port;

  try {
    await withServer(
      { demo: false, printer: '127.0.0.1', moonrakerPort: mrPort, pollIntervalMs: 60000 },
      async (base, srv) => {
        await srv.pollMoonrakerOnce();
        const r1 = await (await fetch(`${base}/api/status`)).json();
        assert.equal(r1.mode, 'LIVE');
        assert.equal(r1.stale, false);
        assert.equal(r1.jobName, 'bracket.gcode');
        assert.equal(r1.activeHead, 2);
        assert.equal(r1.bedTempC, 64.9);

        // Malformed Moonraker payload must transition to DISCONNECTED + stale
        mode = 'malformed';
        await srv.pollMoonrakerOnce();
        const r2 = await (await fetch(`${base}/api/status`)).json();
        assert.equal(r2.mode, 'DISCONNECTED');
        assert.equal(r2.stale, true);
        assert.notEqual(r2.mode, 'RECORDED_DEMO');

        // Shut down Moonraker completely -> stays DISCONNECTED + stale
        mockMoonraker.closeAllConnections?.();
        await new Promise((resolve) => mockMoonraker.close(resolve));
        await srv.pollMoonrakerOnce();
        const r3 = await (await fetch(`${base}/api/status`)).json();
        assert.equal(r3.mode, 'DISCONNECTED');
        assert.equal(r3.stale, true);
      }
    );
  } finally {
    if (mockMoonraker.listening) {
      mockMoonraker.closeAllConnections?.();
      await new Promise((resolve) => mockMoonraker.close(resolve));
    }
  }
});

test('/v1/openapi.json matches router and /v1/verify + /v1/patch + /v1/convert + /v1/proofs match direct WASM receiptId', async () => {
  const wasmMod = await localEngine();
  const sampleGcode = wasmMod.generate_showcase_gcode('tpu-spike');
  const directEnv = JSON.parse(
    wasmMod.verify_gcode_receipt_json(new TextEncoder().encode(sampleGcode), '{}')
  );

  await withServer({ demo: true }, async (base) => {
    const specRes = await fetch(`${base}/v1/openapi.json`);
    assert.equal(specRes.status, 200);
    const spec = await specRes.json();
    assert.deepEqual(Object.keys(spec.paths).sort(), Object.keys(OPENAPI_SPEC.paths).sort());

    // Cross-origin POST must be rejected with 403
    const evilOrigin = await fetch(`${base}/v1/verify`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/octet-stream',
        Origin: 'https://evil.example',
      },
      body: sampleGcode,
    });
    assert.equal(evilOrigin.status, 403);

    // POST /v1/verify returns EXACT same deterministic receiptId as direct WASM
    const verifyRes = await fetch(
      `${base}/v1/verify?expect=${encodeURIComponent(directEnv.receipt.receiptId)}`,
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/octet-stream' },
        body: sampleGcode,
      }
    );
    assert.equal(verifyRes.status, 200);
    const verified = await verifyRes.json();
    assert.equal(verified.receipt.schema, 'drawplate.receipt/v1');
    assert.equal(verified.receipt.receiptId, directEnv.receipt.receiptId);
    assert.equal(verified.matched, true);
    assert.equal(verified.report.verdict, 'FAIL');

    // POST /v1/patch flips verdict to PASS and emits new PASS receiptId
    const patchRes = await fetch(`${base}/v1/patch`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: sampleGcode,
    });
    assert.equal(patchRes.status, 200);
    const patched = await patchRes.json();
    assert.equal(patched.changed, true);
    assert.equal(patched.afterReport.verdict, 'PASS');
    assert.ok(patched.afterReceipt.receiptId.startsWith('sha256:'));
    assert.notEqual(patched.afterReceipt.receiptId, verified.receipt.receiptId);

    // POST /v1/convert?sample=nozzle-caddy converts 4-head caddy & emits valid X-ray
    const convRes = await fetch(`${base}/v1/convert?sample=nozzle-caddy&nozzle=0.6`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
    });
    assert.equal(convRes.status, 200);
    const conv = await convRes.json();
    assert.equal(conv.report.fidelityDiff.outputObjects, 4);
    assert.ok(conv.output3mfBytes > 10000);
    assert.ok(conv.xrayPngBytes > 10000);

    // GET /v1/proofs runs all 18 offline proofs cleanly
    const proofsRes = await fetch(`${base}/v1/proofs`);
    assert.equal(proofsRes.status, 200);
    const proofs = await proofsRes.json();
    assert.equal(proofs.passed, true);
    assert.equal(proofs.totalCases, 18);
  });
});

test('cockpit/mcp.mjs stdio JSON-RPC server exposes read-only tools and matches exact receiptId', async () => {
  const wasmMod = await localEngine();
  const sampleGcode = wasmMod.generate_showcase_gcode('tpu-spike');
  const directEnv = JSON.parse(
    wasmMod.verify_gcode_receipt_json(new TextEncoder().encode(sampleGcode), '{}')
  );

  const child = spawn(process.execPath, [path.join(REPO_ROOT, 'cockpit', 'mcp.mjs')], {
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const lines = [];
  let buf = '';
  child.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    let nl;
    while ((nl = buf.indexOf('\n')) !== -1) {
      lines.push(JSON.parse(buf.slice(0, nl)));
      buf = buf.slice(nl + 1);
    }
  });
  const waitForCount = (n) =>
    new Promise((resolve, reject) => {
      const deadline = Date.now() + 10000;
      const tick = () => {
        if (lines.length >= n) resolve();
        else if (Date.now() > deadline) reject(new Error('MCP response timeout'));
        else setTimeout(tick, 20);
      };
      tick();
    });

  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: {} }) + '\n');
  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} }) + '\n');
  child.stdin.write(
    JSON.stringify({
      jsonrpc: '2.0',
      id: 3,
      method: 'tools/call',
      params: { name: 'drawplate_verify_gcode', arguments: { sample: 'tpu-spike' } },
    }) + '\n'
  );
  await waitForCount(3);
  child.stdin.end();
  await new Promise((resolve) => child.on('close', resolve));

  assert.equal(lines[0].result.serverInfo.name, 'drawplate-u1-mcp');
  const toolNames = lines[1].result.tools.map((t) => t.name);
  assert.deepEqual(toolNames, [
    'drawplate_verify_gcode',
    'drawplate_patch_gcode',
    'drawplate_convert_3mf',
    'drawplate_run_proofs',
    'drawplate_analyze_bed_topography',
    'drawplate_translate_3mf_xy',
    'drawplate_evaluate_head_contract',
    'drawplate_audit_run',
    'drawplate_live_snapshot',
    'drawplate_surface_promise',
    'drawplate_swap_bill',
    'drawplate_passport',
    'drawplate_asked_vs_got',
    'drawplate_fit_check',
    'drawplate_my_u1_fit',
    'drawplate_shrink',
    'drawplate_finish_part',
  ]);
  const mcpPayload = JSON.parse(lines[2].result.content[0].text);
  assert.equal(mcpPayload.receipt.receiptId, directEnv.receipt.receiptId);
});

test('Native Rust CLI vs WASM vs HTTP parity, receipt tamper rejection, and MCP edge safety', async () => {
  const wasmMod = await localEngine();
  const sampleGcode = wasmMod.generate_showcase_gcode('tpu-spike');
  const directEnv = JSON.parse(
    wasmMod.verify_gcode_receipt_json(new TextEncoder().encode(sampleGcode), '{}')
  );

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-parity-'));
  const gcodeFile = path.join(tmpDir, 'part.gcode');
  const receiptFile = path.join(tmpDir, 'receipt.json');
  const tamperedFile = path.join(tmpDir, 'tampered.json');
  fs.writeFileSync(gcodeFile, sampleGcode, 'utf8');

  const cliBin = path.join(REPO_ROOT, 'target', 'debug', 'drawplate');
  const runCli = (args) =>
    new Promise((resolve) => {
      const p = spawn(cliBin, args, { stdio: ['ignore', 'pipe', 'pipe'] });
      let out = '', err = '';
      p.stdout.on('data', (c) => (out += c.toString('utf8')));
      p.stderr.on('data', (c) => (err += c.toString('utf8')));
      p.on('close', (code) => resolve({ code, out, err }));
    });

  // 1. Native CLI verify matches WASM receiptId bit-for-bit
  const cliVer = await runCli(['verify', gcodeFile, '--json', '--receipt', receiptFile]);
  assert.equal(cliVer.code, 1); // FAIL verdict exits 1
  const cliEnv = JSON.parse(cliVer.out);
  assert.equal(cliEnv.receipt.receiptId, directEnv.receipt.receiptId);
  assert.deepEqual(cliEnv.receipt.claim, directEnv.receipt.claim);

  // 2. CLI receipt verify passes untampered receipt & rejects tampered claim
  const okCheck = await runCli(['receipt', 'verify', gcodeFile, receiptFile]);
  assert.equal(okCheck.code, 0);
  const tampered = JSON.parse(fs.readFileSync(receiptFile, 'utf8'));
  tampered.claim.verdict = 'PASS';
  fs.writeFileSync(tamperedFile, JSON.stringify(tampered), 'utf8');
  const badCheck = await runCli(['receipt', 'verify', gcodeFile, tamperedFile]);
  assert.equal(badCheck.code, 1);

  // 3. No-trailing-newline stamp round-trip via CLI
  const shortFile = path.join(tmpDir, 'short.gcode');
  const shortReceipt = path.join(tmpDir, 'short.json');
  fs.writeFileSync(shortFile, 'G28', 'utf8');
  await runCli(['verify', shortFile, '--receipt', shortReceipt, '--stamp']);
  const shortCheck = await runCli(['receipt', 'verify', shortFile, shortReceipt]);
  assert.equal(shortCheck.code, 0);

  // A failed check must leave the source untouched. Exercise the actual footer on a PASS.
  assert.equal((await runCli(['verify', gcodeFile, '--stamp'])).code, 1);
  assert.equal(fs.readFileSync(gcodeFile, 'utf8'), sampleGcode);
  const pass = wasmMod.generate_showcase_gcode('clean-four-head').trimEnd();
  fs.writeFileSync(shortFile, pass);
  assert.equal((await runCli(['verify', shortFile, '--receipt', shortReceipt, '--stamp'])).code, 0);
  const passStamp = fs.readFileSync(shortFile, 'utf8');
  assert.equal(passStamp, pass + '\n; drawplate-receipt: ' + JSON.parse(fs.readFileSync(shortReceipt)).receiptId + ' nl=0\n');
  assert.equal((await runCli(['receipt', 'verify', shortFile, shortReceipt])).code, 0);
  // The fixture declares 20 layers and holds 2, so it fails closed, and --orca does not wave it through.
  const truncated = fs.readFileSync(path.join(REPO_ROOT, 'fixtures', 'gcode', 'petg-06.gcode'));
  for (const flags of [['--stamp'], ['--stamp', '--orca']]) {
    fs.writeFileSync(shortFile, truncated);
    assert.equal((await runCli(['verify', shortFile, ...flags])).code, 1, flags.join(' '));
    assert.deepEqual(fs.readFileSync(shortFile), truncated);
  }
  // The same excerpt declaring the layers it holds is whole, and only lacks its materials and nozzle.
  const incomplete = Buffer.from(
    truncated
      .toString('utf8')
      .replace('; total layer number: 20\n', '; total layer number: 2\n')
      .replace('TOTAL_LAYER=20 ', 'TOTAL_LAYER=2 ')
  );
  fs.writeFileSync(shortFile, incomplete);
  assert.equal((await runCli(['verify', shortFile, '--stamp'])).code, 2);
  assert.deepEqual(fs.readFileSync(shortFile), incomplete);
  const allowed = await runCli(['verify', shortFile, '--stamp', '--orca']);
  assert.equal(allowed.code, 0);
  assert.match(allowed.err, /INCOMPLETE/);
  assert.deepEqual(fs.readFileSync(shortFile), incomplete);

  // 4. MCP survives null\n, rejects empty gcode with isError, and drains on immediate EOF
  const mcpChild = spawn(process.execPath, [path.join(REPO_ROOT, 'cockpit', 'mcp.mjs')], {
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const mcpLines = [];
  let mcpBuf = '';
  mcpChild.stdout.on('data', (chunk) => {
    mcpBuf += chunk.toString('utf8');
    let nl;
    while ((nl = mcpBuf.indexOf('\n')) !== -1) {
      mcpLines.push(JSON.parse(mcpBuf.slice(0, nl)));
      mcpBuf = mcpBuf.slice(nl + 1);
    }
  });
  mcpChild.stdin.write('null\n');
  mcpChild.stdin.write(
    JSON.stringify({
      jsonrpc: '2.0',
      id: 10,
      method: 'tools/call',
      params: { name: 'drawplate_verify_gcode', arguments: { gcode: '' } },
    }) + '\n'
  );
  mcpChild.stdin.write(
    JSON.stringify({
      jsonrpc: '2.0',
      id: 11,
      method: 'tools/call',
      params: { name: 'drawplate_verify_gcode', arguments: { sample: 'tpu-spike' } },
    }) + '\n'
  );
  mcpChild.stdin.end(); // Close immediately to prove in-flight drain works!
  const exitCode = await new Promise((resolve) => mcpChild.on('close', resolve));
  assert.equal(exitCode, 0);
  assert.equal(mcpLines.length, 3);
  assert.equal(mcpLines[0].error.code, -32600);
  assert.equal(mcpLines[1].result.isError, true);
  assert.equal(JSON.parse(mcpLines[2].result.content[0].text).receipt.receiptId, directEnv.receipt.receiptId);

  fs.rmSync(tmpDir, { recursive: true, force: true });
});

test('developers, watch, and their trailing slashes serve the SPA', async () => {
  await withServer({ demo: true }, async (base) => {
    const html = await (await fetch(base + '/app')).text();
    for (const route of ['/developers', '/developers/', '/watch', '/watch/']) {
      const res = await fetch(base + route);
      assert.equal(res.status, 200);
      assert.match(res.headers.get('content-type'), /text\/html/);
      assert.equal(await res.text(), html);
    }
  });
});

async function localEngine() {
  const mod = await import(pathToFileURL(path.join(engineDirectory(), 'drawplate_wasm.js')).href);
  await mod.default({ module_or_path: fs.readFileSync(path.join(engineDirectory(), 'drawplate_wasm_bg.wasm')) });
  return mod;
}

test('inspect_upload_kind detects sliced .gcode.3mf by entry name before conversion', async () => {
  const wasm = await localEngine();
  const inspect = bytes => wasm.inspect_upload_kind(bytes);
  assert.equal(inspect(Buffer.from('; sample\nG28\n')), 'gcode');
  assert.equal(inspect(Buffer.from('not a toolpath')), 'unknown');
  assert.equal(inspect(Buffer.from('PK\x03\x04')), 'unknown');
  const project = Buffer.from(wasm.generate_showcase_3mf());
  assert.equal(inspect(project), 'project_3mf');
  // Rename an entry in both ZIP headers without changing offsets or payload CRC.
  const old = 'Metadata/model_settings.config';
  const name = 'Metadata/plate_' + '1'.repeat(old.length - 'Metadata/plate_.gcode'.length) + '.gcode';
  const sliced = Buffer.from(project.toString('latin1').replaceAll(old, name), 'latin1');
  assert.equal(inspect(sliced), 'sliced_3mf');
});

test('mesh arrays move once, agree with output triangle count and use physical heads', async () => {
  const wasm = await localEngine();
  const handle = wasm.convert_and_inspect_3mf(wasm.generate_showcase_3mf(),
    JSON.stringify({ polymers: ['PLA','PETG','PLA','TPU'], renderXray: false }));
  try {
    const positions = handle.takeMeshPositions();
    const heads = handle.takeMeshExtruders();
    assert.ok(positions instanceof Float32Array && heads instanceof Uint8Array);
    assert.equal(heads.length, JSON.parse(handle.reportJson()).fidelityDiff.outputTriangles);
    assert.equal(positions.length, heads.length * 9);
    assert.ok(positions.length <= 600000 && positions.every(n => n >= 0 && n <= 270));
    assert.deepEqual(new Set(heads), new Set([1,2,3,4]));
    assert.equal(handle.takeMeshPositions().length + handle.takeMeshExtruders().length, 0);
  } finally { handle.free(); }
});

async function artifactCall(root, name, args) {
  const child = spawn(process.execPath, [path.join(REPO_ROOT, 'cockpit/mcp.mjs'),
    ...(root ? ['--workspace', root] : [])], { env: { ...process.env, DRAWPLATE_MCP_OUT_DIR: '' } });
  const output = [];
  child.stdout.on('data', bytes => output.push(bytes));
  child.stdin.end(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call',
    params: { name: 'drawplate_' + name, arguments: args } }) + '\n');
  assert.equal(await new Promise(resolve => child.on('close', resolve)), 0);
  return JSON.parse(Buffer.concat(output).toString()).result;
}

test('MCP returns real artifacts and refuses overwrite, traversal, symlinks and implicit workspaces', async t => {
  const root = fs.mkdtempSync(path.join(__dirname, 'workspace-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const wasm = await localEngine();
  fs.writeFileSync(path.join(root,'input.3mf'), wasm.generate_showcase_3mf());
  fs.mkdirSync(path.join(root, 'out'));
  const conversion = { inputPath:'input.3mf', outputPath:'out/converted.3mf' };
  const converted = JSON.parse((await artifactCall(root, 'convert_3mf', conversion)).content[0].text);
  const bytes = fs.readFileSync(converted.outputPath);
  assert.equal(bytes.length, converted.output3mfBytes);
  assert.equal(wasm.inspect_upload_kind(bytes), 'project_3mf');
  assert.equal(converted.report.receipt.mappedSlots.find(m => m.assignedToolhead === 3).u1Material, 'TPU');
  assert.equal((await artifactCall(root, 'convert_3mf', conversion)).isError, true);
  assert.deepEqual(fs.readFileSync(converted.outputPath), bytes);
  const patch = { inputPath:'input.gcode', outputPath:'patched.gcode' };
  fs.writeFileSync(path.join(root, patch.inputPath), wasm.generate_showcase_gcode('tpu-spike'));
  const result = JSON.parse((await artifactCall(root, 'patch_gcode', patch)).content[0].text);
  assert.equal(JSON.parse(wasm.verify_gcode_bytes(fs.readFileSync(result.outputPath), '{}')).verdict, 'PASS');
  fs.symlinkSync(root, path.join(root, 'link'));
  fs.symlinkSync(result.outputPath, path.join(root, 'file.gcode'));
  for (const opts of [patch, {inputPath:'../input.gcode'}, {inputPath:'file.gcode'},
    {sample:'tpu-spike',outputPath:'link/out.gcode'}, {sample:'tpu-spike',outputPath:'../out.gcode'}]) {
    assert.equal((await artifactCall(root, 'patch_gcode', opts)).isError, true);
  }
  assert.equal((await artifactCall(null, 'patch_gcode', patch)).isError, true);
});

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function makeStoredZip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const [name, data] of entries) {
    const nameBuf = Buffer.from(name, 'utf8');
    const body = Buffer.isBuffer(data) ? data : Buffer.from(data, 'utf8');
    const crc = crc32(body);
    const local = Buffer.alloc(30 + nameBuf.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(body.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    nameBuf.copy(local, 30);
    locals.push(local, body);

    const central = Buffer.alloc(46 + nameBuf.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(body.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt32LE(offset, 42);
    nameBuf.copy(central, 46);
    centrals.push(central);
    offset += local.length + body.length;
  }
  const centralBuf = Buffer.concat(centrals);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, centralBuf, eocd]);
}

/** The browser SDK under Node. Node's fetch does not open files, and the SDK asks for its engine that way. */
async function browserSdk(t) {
  const realFetch = globalThis.fetch;
  t.after(() => (globalThis.fetch = realFetch));
  globalThis.fetch = async (url, init) =>
    String(url).startsWith('file:')
      ? new Response(fs.readFileSync(fileURLToPath(url)), { headers: { 'Content-Type': 'application/wasm' } })
      : realFetch(url, init);
  return import('../../web/public/sdk/drawplate.js');
}

test('CRP-E02: a patched plate keeps what only its archive said, and its receipt fits the bytes', async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-archive-patch-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const wasm = await localEngine();
  const check = (gcode) => JSON.parse(wasm.verify_gcode_receipt_json(Buffer.from(gcode), '{}'));
  const sdk = await browserSdk(t);
  const spike = wasm.generate_showcase_gcode('tpu-spike')
    .replace(/^;[ \t]*(filament_type|filament_settings_id|nozzle_diameter|filament_max_volumetric_speed)\b.*\n/gim, '');
  const settings = {
    printer_model: 'Snapmaker U1',
    nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'],
    filament_type: ['PLA', 'PETG', 'PLA', 'TPU'],
    filament_max_volumetric_speed: ['16', '12', '16', '4.2'],
  };
  const named = '; filament_type = PLA;PETG;PLA;TPU\n; nozzle_diameter = 0.6,0.6,0.6,0.6\n';
  const MATERIAL = ['filament_type', 'nozzle_diameter'];
  const FLOW = 'filament_max_volumetric_speed';
  let nth = 0;
  for (const [plate, limits, added] of [
    // Snapmaker Orca #1068: its command line writes the limit of the first head only.
    [`${named}; ${FLOW} = 16\n${spike}`, undefined, [FLOW]],
    [`${named}${spike}`.replaceAll('\n', '\r\n'), undefined, [FLOW]],
    [spike, undefined, [...MATERIAL, FLOW]],
    // An archive of another slice: its limits contradict the G-code, so they are not written in.
    [`${named}; ${FLOW} = 16,12,16,4.2\n${spike}`, ['9', '9', '9', '9'], []],
  ]) {
    const archive = makeStoredZip([
      ['Metadata/plate_1.gcode', plate],
      ['Metadata/project_settings.config', JSON.stringify({ ...settings, ...(limits ? { [FLOW]: limits } : {}) })],
    ]);
    const viaSdk = await sdk.patch(archive);
    assert.deepEqual(viaSdk.archiveSettingsAdded, added);
    assert.equal(viaSdk.afterReport.verdict, 'PASS', JSON.stringify(viaSdk.afterReport.violations));
    const alone = check(viaSdk.patchedGcode);
    assert.equal(alone.receipt.receiptId, viaSdk.afterReceipt.receiptId, 'the receipt is for these bytes');
    assert.deepEqual(alone.report, JSON.parse(JSON.stringify(viaSdk.afterReport, (key, value) =>
      ['plateIndex', 'plateCount', 'checkedScope'].includes(key) ? undefined : value)));
    if (added.includes(FLOW)) {
      assert.match(viaSdk.patchedGcode, /^; filament_max_volumetric_speed = 16,12,16,4\.2\r?$/m);
      assert.equal(viaSdk.patchedGcode.match(/filament_max_volumetric_speed/g).length, 1);
    }
    // Changes are listed by line, so nothing may move the lines they name.
    const lines = viaSdk.patchedGcode.split(/\r?\n/);
    for (const change of viaSdk.changes) assert.equal(lines[change.line - 1], change.after);

    fs.writeFileSync(path.join(root, `in${(nth += 1)}.gcode.3mf`), archive);
    const mcp = await artifactCall(root, 'patch_gcode', { inputPath: `in${nth}.gcode.3mf`, outputPath: `out${nth}.gcode` });
    const viaMcp = JSON.parse(mcp.content[0].text);
    assert.equal(viaMcp.afterReceipt.receiptId, alone.receipt.receiptId);
    assert.equal(fs.readFileSync(viaMcp.outputPath, 'utf8'), viaSdk.patchedGcode, 'SDK and MCP write the same file');

    await withServer({ demo: true }, async (base) => {
      const send = (route, body) =>
        fetch(base + route, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body });
      const fixed = await send('/v1/patch?emit=gcode', archive);
      assert.equal(fixed.status, 200);
      const bytes = Buffer.from(await fixed.arrayBuffer());
      assert.equal(bytes.toString('utf8'), viaSdk.patchedGcode, 'SDK and HTTP give the same file');
      const again = await (await send(`/v1/verify?expect=${fixed.headers.get('x-drawplate-receipt-id')}`, bytes)).json();
      assert.deepEqual([again.matched, again.report.verdict], [true, 'PASS']);
    });

    // Put back into its archive, the same G-code still passes there.
    const { archiveBytes } = await sdk.repackSlicedPlate(archive, 'Metadata/plate_1.gcode', viaSdk.patchedGcode);
    assert.equal((await sdk.verify(archiveBytes)).report.verdict, 'PASS');
  }
});

const ASCII_STL_TETRA = [
  'solid block',
  'facet normal 0 0 -1',
  '  outer loop',
  '    vertex 0 0 0',
  '    vertex 0 1 0',
  '    vertex 1 0 0',
  '  endloop',
  'endfacet',
  'facet normal 0 -1 0',
  '  outer loop',
  '    vertex 0 0 0',
  '    vertex 1 0 0',
  '    vertex 0 0 1',
  '  endloop',
  'endfacet',
  'facet normal -1 0 0',
  '  outer loop',
  '    vertex 0 0 0',
  '    vertex 0 0 1',
  '    vertex 0 1 0',
  '  endloop',
  'endfacet',
  'facet normal 0.577 0.577 0.577',
  '  outer loop',
  '    vertex 1 0 0',
  '    vertex 0 1 0',
  '    vertex 0 0 1',
  '  endloop',
  'endfacet',
  'endsolid block',
].join('\n');

test('MCP returns visual X-ray PNG image block and supports .stl + .gcode.3mf parity with HTTP', async () => {
  const wasm = await localEngine();
  const sampleGcode = wasm.generate_showcase_gcode('tpu-spike');
  const directEnv = JSON.parse(
    wasm.verify_gcode_receipt_json(new TextEncoder().encode(sampleGcode), '{}')
  );
  const sliced3mf = makeStoredZip([
    ['Metadata/plate_1.gcode', sampleGcode],
    ['Metadata/project_settings.config', JSON.stringify({ printer_model: 'Snapmaker U1' })],
  ]);
  const foreignSliced3mf = makeStoredZip([
    ['Metadata/plate_1.gcode', sampleGcode],
    ['Metadata/project_settings.config', JSON.stringify({ printer_model: 'Bambu Lab X1 Carbon' })],
  ]);

  // 1. MCP drawplate_convert_3mf emits both JSON text AND a valid PNG image block
  const conv3mf = await artifactCall(null, 'convert_3mf', { useShowcase: true });
  assert.equal(conv3mf.isError, undefined);
  assert.equal(conv3mf.content.length, 2);
  assert.equal(conv3mf.content[0].type, 'text');
  assert.equal(conv3mf.content[1].type, 'image');
  assert.equal(conv3mf.content[1].mimeType, 'image/png');
  const pngBytes = Buffer.from(conv3mf.content[1].data, 'base64');
  assert.deepEqual(pngBytes.subarray(0, 8), Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));

  // 2. MCP drawplate_convert_3mf accepts .stl (base64_stl + targetHead + unitScale)
  const stlRes = await artifactCall(null, 'convert_3mf', {
    base64_stl: Buffer.from(ASCII_STL_TETRA, 'utf8').toString('base64'),
    targetHead: 2,
    unitScale: 25.4,
  });
  assert.equal(stlRes.isError, undefined);
  const stlPayload = JSON.parse(stlRes.content[0].text);
  assert.equal(stlPayload.report.receipt.mappedSlots[0].assignedToolhead, 1); // 0-based Head 2
  assert.ok(stlPayload.xrayPngBytes > 1000);
  assert.equal(stlRes.content[1].type, 'image');

  // 3. MCP drawplate_verify_gcode & drawplate_patch_gcode accept U1 .gcode.3mf and refuse foreign-printer .gcode.3mf
  const foreignRes = await artifactCall(null, 'verify_gcode', {
    base64_file: foreignSliced3mf.toString('base64'),
  });
  assert.equal(foreignRes.isError, true);

  const verify3mf = await artifactCall(null, 'verify_gcode', {
    base64_file: sliced3mf.toString('base64'),
    plate: 1,
  });
  assert.equal(verify3mf.isError, undefined);
  const verifyPayload = JSON.parse(verify3mf.content[0].text);
  assert.equal(verifyPayload.report.verdict, 'FAIL');
  assert.equal(verifyPayload.receipt.receiptId, directEnv.receipt.receiptId);

  const patch3mf = await artifactCall(null, 'patch_gcode', {
    base64_file: sliced3mf.toString('base64'),
  });
  assert.equal(patch3mf.isError, undefined);
  const patchPayload = JSON.parse(patch3mf.content[0].text);
  assert.equal(patchPayload.changed, true);
  assert.equal(patchPayload.afterReport.verdict, 'PASS');

  // 4. HTTP /v1/verify, /v1/patch (.gcode.3mf) and /v1/convert (.stl) match parity
  await withServer({ demo: true }, async (base) => {
    const httpVer = await fetch(`${base}/v1/verify?plate=1`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: sliced3mf,
    });
    assert.equal(httpVer.status, 200);
    const httpVerJson = await httpVer.json();
    assert.equal(httpVerJson.receipt.receiptId, directEnv.receipt.receiptId);

    const httpPatch = await fetch(`${base}/v1/patch?plate=1`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: sliced3mf,
    });
    assert.equal(httpPatch.status, 200);
    const httpPatchJson = await httpPatch.json();
    assert.equal(httpPatchJson.afterReport.verdict, 'PASS');

    const httpStl = await fetch(`${base}/v1/convert?head=3&scale=25.4`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: Buffer.from(ASCII_STL_TETRA, 'utf8'),
    });
    assert.equal(httpStl.status, 200);
    const httpStlJson = await httpStl.json();
    assert.equal(httpStlJson.report.receipt.mappedSlots[0].assignedToolhead, 2); // 0-based Head 3
    assert.ok(httpStlJson.output3mfBytes > 500);
  });
});
