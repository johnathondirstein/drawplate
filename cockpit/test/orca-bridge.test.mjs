import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {
  createOrcaBridge,
  discoverOrca,
  inspectOrcaPairing,
  sanitizeHandoffBase,
} from '../orca-bridge.mjs';
import { createCockpitServer } from '../server.mjs';
import { fakeOrca, fakeProfiles, projectArchive, zipOf } from './orca-fixture.mjs';

function makeTmpDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-orca-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

async function withServer(t, opts) {
  const server = createCockpitServer(opts);
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections?.();
    return new Promise((resolve) => server.close(resolve));
  });
  return { server, base: `http://127.0.0.1:${server.address().port}` };
}

test('discoverOrca resolves macOS, Windows, Linux, and env override cleanly', () => {
  const mac = discoverOrca({
    platform: 'darwin',
    env: {},
    isFile: (p) => p === '/Applications/Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca',
    isDir: (p) => p === '/Applications/Snapmaker Orca.app',
  });
  assert.equal(mac.available, true);
  assert.equal(mac.appBundlePath, '/Applications/Snapmaker Orca.app');

  const win = discoverOrca({
    platform: 'win32',
    env: { ProgramFiles: 'C:\\Program Files' },
    isFile: (p) => p.endsWith('snapmaker-orca.exe'),
    isDir: () => false,
  });
  assert.equal(win.available, true);
  assert.equal(win.appBundlePath, null);

  const lin = discoverOrca({
    platform: 'linux',
    env: { PATH: '/usr/local/bin:/usr/bin' },
    isFile: (p) => p === '/usr/local/bin/snapmaker-orca',
    isDir: () => false,
  });
  assert.equal(lin.available, true);
  assert.equal(lin.binaryPath, '/usr/local/bin/snapmaker-orca');
});

test('inspectOrcaPairing verifies pair-orca manifest map hashes and rejects tampered presets', (t) => {
  const dir = makeTmpDir(t);
  const p06 = Buffer.from('{"name":"Drawplate Safe 0.6mm U1"}\n', 'utf8');
  const p04 = Buffer.from('{"name":"Drawplate Safe 0.4mm U1"}\n', 'utf8');
  const p06Path = path.join(dir, 'Drawplate Safe 0.6mm U1.json');
  const p04Path = path.join(dir, 'Drawplate Safe 0.4mm U1.json');
  const hookPath = path.join(dir, 'orca-postprocess.sh');
  fs.writeFileSync(p06Path, p06);
  fs.writeFileSync(p04Path, p04);
  fs.writeFileSync(hookPath, '#!/bin/sh\n', { mode: 0o755 });
  const verifier = path.join(dir, 'verifier');
  fs.writeFileSync(verifier, '#!/bin/sh\n', { mode: 0o755 });
  const sha06 = createHash('sha256').update(p06).digest('hex');
  const sha04 = createHash('sha256').update(p04).digest('hex');
  fs.writeFileSync(
    path.join(dir, '.drawplate-pair.json'),
    JSON.stringify({
      schema: 'drawplate.orca-pair/v1',
      hookPath,
      files: {
        'Drawplate Safe 0.6mm U1.json': `sha256:${sha06}`,
        'Drawplate Safe 0.4mm U1.json': `sha256:${sha04}`,
      },
    })
  );

  const env = { DRAWPLATE_ORCA_PROFILE_DIR: dir, DRAWPLATE_BIN: verifier };
  const valid = inspectOrcaPairing({ env });
  assert.equal(valid.paired, true);
  assert.equal(valid.hookReady, true);

  fs.writeFileSync(p06Path, '{"tampered":true}\n');
  const tampered = inspectOrcaPairing({ env });
  assert.equal(tampered.paired, false);
});

test('P1-09: pairing is not ready on a broken hook or without a runnable verifier', (t) => {
  const dir = makeTmpDir(t);
  const hookPath = path.join(dir, 'orca-postprocess.sh');
  const files = {};
  for (const name of ['Drawplate Safe 0.6mm U1.json', 'Drawplate Safe 0.4mm U1.json']) {
    fs.writeFileSync(path.join(dir, name), '{}\n');
    files[name] = `sha256:${createHash('sha256').update('{}\n').digest('hex')}`;
  }
  fs.writeFileSync(path.join(dir, '.drawplate-pair.json'), JSON.stringify({ schema: 'drawplate.orca-pair/v1', hookPath, files }));
  const verifier = path.join(dir, 'verifier');
  fs.writeFileSync(verifier, '#!/bin/sh\n', { mode: 0o755 });
  const inspect = (env = {}) => inspectOrcaPairing({ env: { DRAWPLATE_ORCA_PROFILE_DIR: dir, ...env } });
  const ready = () => inspect({ DRAWPLATE_BIN: verifier });

  const missing = ready();
  assert.deepEqual([missing.pairedReady, missing.hookExecutable, missing.presetsInstalled], [false, false, true]);
  fs.mkdirSync(hookPath);
  assert.equal(ready().pairedReady, false, 'a folder is not a hook');
  fs.rmdirSync(hookPath);
  fs.symlinkSync(path.join(dir, 'gone'), hookPath);
  assert.equal(ready().pairedReady, false, 'a dangling link is not a hook');
  fs.rmSync(hookPath);
  fs.writeFileSync(hookPath, '#!/bin/sh\n', { mode: 0o644 });
  assert.equal(ready().pairedReady, false, 'a file that cannot run is not a hook');
  fs.chmodSync(hookPath, 0o755);
  assert.equal(ready().pairedReady, true);
  assert.equal(ready().verifierPath, verifier);

  const noVerifier = inspect();
  assert.deepEqual(
    [noVerifier.pairedReady, noVerifier.paired, noVerifier.hookExecutable, noVerifier.verifierReady],
    [false, false, true, false]
  );
  assert.match(noVerifier.problem, /verifier|drawplate/i);
  fs.chmodSync(verifier, 0o644);
  assert.equal(ready().verifierReady, false);
});

test('sanitizeHandoffBase strips traversal, backslashes, and weird characters', () => {
  assert.equal(sanitizeHandoffBase('../../evil\\..\\my part #1.3mf'), 'my-part-1');
  assert.equal(sanitizeHandoffBase('plate.gcode.3mf'), 'plate');
  assert.equal(sanitizeHandoffBase('...'), 'drawplate-project');
});

test('orcaBridge open writes sanitized handoff, enforces macOS open -a, and rejects demo/paused', async (t) => {
  const handoffDir = makeTmpDir(t);
  const calls = [];
  const bridge = createOrcaBridge({
    enabled: true,
    demo: false,
    handoffDir,
    platform: 'darwin',
    discoverFn: () => ({
      available: true,
      binaryPath: '/Applications/Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca',
      appBundlePath: '/Applications/Snapmaker Orca.app',
    }),
    pairFn: () => ({ paired: true }),
    runEngine: async (action, payload) => {
      assert.equal(action, 'sanitize-3mf');
      return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
    },
    execFileFn: async (bin, args) => {
      calls.push({ bin, args });
      return { stdout: '', stderr: '' };
    },
  });

  const out = await bridge.open({ bytes: Buffer.from('PK\x03\x04dummy'), name: '../bracket.3mf' });
  assert.equal(out.ok, true);
  assert.equal(out.launched, true);
  assert.match(out.filename, /^drawplate-bracket-[0-9a-f]{6}\.3mf$/);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].bin, '/usr/bin/open');
  assert.deepEqual(calls[0].args.slice(0, 2), ['-a', '/Applications/Snapmaker Orca.app']);
  assert.ok(fs.existsSync(calls[0].args[2]));

  // Pause prevents handoff before touching disk
  bridge.setEnabled(false);
  await assert.rejects(() => bridge.open({ bytes: Buffer.from('PK\x03\x04x'), name: 'a.3mf' }), (e) => e.statusCode === 409);
});

test('orcaBridge sliceVerify enforces single-flight lock (409), temp cleanup, and exact argv', async (t) => {
  let releaseFirst;
  const firstEntered = new Promise((resolve) => {
    releaseFirst = resolve;
  });
  let finishSlice;
  const sliceGate = new Promise((resolve) => {
    finishSlice = resolve;
  });
  let seenWorkDir = null;
  let seenArgv = null;
  const profiles = fakeProfiles(t);
  const slicer = fakeOrca();

  const bridge = createOrcaBridge({
    enabled: true,
    demo: false,
    discoverFn: () => ({ available: true, binaryPath: '/fake/Snapmaker_Orca', appBundlePath: null }),
    pairFn: () => ({ paired: true }),
    profilesDirFn: () => profiles,
    getLiveContext: () => ({ bedMesh: { min: [22, 24], max: [248, 248], profileName: 'default' }, sentinelEnabled: true }),
    runEngine: async (action, payload) => {
      if (action === 'sanitize-3mf') return { result: { kind: 'project_3mf', sanitized: payload.bytes } };
      if (action === 'verify-slice') {
        return {
          result: {
            verdict: 'PASS',
            receipt: { schema: 'drawplate.receipt/v1', receiptId: 'sha256:abc' },
            report: { verdict: 'PASS', totalViolationCount: 0 },
            bedMeshCheck: { ok: true, reason: 'inside', layer1: { min: [80, 80], max: [120, 120] }, mesh: payload.bedMesh, pei: { min: [22, 24], max: [248, 248] } },
            patched: false,
            output3mf: Uint8Array.from([0x50, 0x4b, 0x03, 0x04]),
          },
        };
      }
      throw new Error(`unexpected ${action}`);
    },
    execFileFn: async (bin, args, opts) => {
      seenWorkDir = opts.cwd;
      seenArgv = args;
      releaseFirst();
      await sliceGate;
      return slicer(bin, args, opts);
    },
  });

  const input = projectArchive({ nozzle_diameter: ['0.6', '0.6', '0.6', '0.6'] });
  const p1 = bridge.sliceVerify({ bytes: input });
  await firstEntered;
  assert.equal(bridge.status().sliceBusy, true);
  await assert.rejects(() => bridge.sliceVerify({ bytes: input }), (e) => e.statusCode === 409 && e.code === 'SLICE_BUSY');
  finishSlice();
  const res = await p1;
  assert.equal(res.verdict, 'PASS');
  assert.equal(res.output3mfBase64, Buffer.from([0x50, 0x4b, 0x03, 0x04]).toString('base64'));
  assert.deepEqual(seenArgv, [
    '--datadir', path.join(seenWorkDir, 'orca-data'),
    '--load-settings', `${path.join(seenWorkDir, 'machine.json')};${path.join(seenWorkDir, 'process.json')}`,
    '--slice', '0', '--arrange', '0', '--outputdir', seenWorkDir,
    '--export-3mf', 'output.gcode.3mf', path.join(seenWorkDir, 'input.3mf'),
  ]);
  assert.equal(bridge.status().sliceBusy, false);
  assert.equal(fs.existsSync(seenWorkDir), false, 'temporary workDir must be cleaned in finally');
});

test('HTTP routes enforce demo isolation, --no-orca hard disable, origin/PIN guards, and /v1/link disconnect', async (t) => {
  // 1. Demo mode isolates Orca and Sentinel completely
  const { base: demoBase } = await withServer(t, { demo: true });
  const linkDemo = await (await fetch(`${demoBase}/v1/link`)).json();
  assert.equal(linkDemo.demoMode, true);
  assert.equal(linkDemo.u1Connected, false);
  assert.equal(linkDemo.orca.disabledBy, 'demo');
  assert.equal(linkDemo.sentinel.disabledBy, 'demo');

  const demoOpen = await fetch(`${demoBase}/v1/orca/open`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: Buffer.from('PK\x03\x04test'),
  });
  assert.equal(demoOpen.status, 409);

  // 2. Cross-origin POST is rejected with 403
  const evil = await fetch(`${demoBase}/v1/link`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Origin: 'https://evil.example' },
    body: JSON.stringify({ orcaEnabled: false }),
  });
  assert.equal(evil.status, 403);

  // 3. --no-orca cannot be re-enabled via POST /v1/orca/config, and /v1/link disconnect stops polling & camera
  const mr = http.createServer((_req, res) => {
    res.end(JSON.stringify({ result: { status: { print_stats: { state: 'standby' } } } }));
  });
  await new Promise((resolve) => mr.listen(0, '127.0.0.1', resolve));
  t.after(() => mr.close());

  const { base: liveBase, server } = await withServer(t, {
    printer: '127.0.0.1',
    moonrakerPort: mr.address().port,
    pollIntervalMs: 60_000,
    orca: false,
    sentinel: true,
    pin: '7744',
  });

  // Unauthenticated -> 401
  assert.equal((await fetch(`${liveBase}/v1/link`)).status, 401);

  const authRes = await fetch(`${liveBase}/auth`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ pin: '7744' }),
  });
  const cookie = authRes.headers.get('set-cookie').split(';')[0];

  const enableDenied = await fetch(`${liveBase}/v1/orca/config`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Cookie: cookie },
    body: JSON.stringify({ enabled: true }),
  });
  assert.equal(enableDenied.status, 409);

  await server.pollMoonrakerOnce();
  const discRes = await fetch(`${liveBase}/v1/link`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Cookie: cookie },
    body: JSON.stringify({ u1Connected: false }),
  });
  assert.equal(discRes.status, 200);
  const discBody = await discRes.json();
  assert.equal(discBody.u1Connected, false);
  assert.equal(discBody.mode, 'DISCONNECTED');
  assert.equal(discBody.sentinel.disabledBy, 'disconnected');

  // Reconnect works cleanly
  const reconnRes = await fetch(`${liveBase}/v1/link`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Cookie: cookie },
    body: JSON.stringify({ u1Connected: true }),
  });
  assert.equal(reconnRes.status, 200);
  assert.equal((await reconnRes.json()).u1Connected, true);
});
