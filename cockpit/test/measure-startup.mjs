/**
 * Cold start and idle memory of cockpit/server.mjs. Prints the median of fresh processes.
 *
 *   node cockpit/test/measure-startup.mjs [runs] [folder of another cockpit to compare]
 *
 * Demo mode runs alone. Live mode reads a stand-in Moonraker on 127.0.0.1, never a real printer. The
 * stand-in has a thread of its own, so its work is not counted as the server's. "ready" is from starting
 * the process to the port taking a connection. The routes are timed in the order listed, each on its first
 * request ever. MB means 1,000,000 bytes.
 */
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { Worker, isMainThread, parentPort } from 'node:worker_threads';

const SELF = fileURLToPath(import.meta.url);
const ROUTES = ['/v1/health', '/v1/link', '/watch'];
const G28 = 'G28\nG1 X10 Y10 E1 F600\n';

const freePort = () => new Promise((resolve) => {
  const probe = net.createServer().listen(0, '127.0.0.1', () => {
    const { port } = probe.address();
    probe.close(() => resolve(port));
  });
});

const connects = (port) => new Promise((resolve) => {
  const socket = net.connect(port, '127.0.0.1');
  socket.on('connect', () => {
    socket.destroy();
    resolve(true);
  });
  socket.on('error', () => resolve(false));
});

function timed(port, route, { method = 'GET', body } = {}) {
  return new Promise((resolve, reject) => {
    const t0 = performance.now();
    const headers = body ? { 'Content-Type': 'application/octet-stream', 'Content-Length': body.length } : {};
    const req = http.request({ host: '127.0.0.1', port, path: route, method, headers, agent: false }, (res) => {
      res.resume();
      res.on('end', () => (res.statusCode === 200 ? resolve(performance.now() - t0) : reject(new Error(`${route}: HTTP ${res.statusCode}`))));
    });
    req.on('error', reject);
    req.end(body);
  });
}

const rssOf = (pid) => Number(spawnSync('ps', ['-o', 'rss=', '-p', String(pid)], { encoding: 'utf8' }).stdout) * 1024;

async function sample(script, printerPort) {
  const port = await freePort();
  const mode = printerPort ? ['--printer', '127.0.0.1', '--moonraker-port', String(printerPort), '--camera-port', String(printerPort)] : ['--demo'];
  const env = { PATH: process.env.PATH, HOME: process.env.HOME, TMPDIR: os.tmpdir() };
  const t0 = performance.now();
  const child = spawn(process.execPath, [script, ...mode, '--port', String(port)], { env, stdio: ['ignore', 'ignore', 'pipe'] });
  let problem = '';
  child.stderr.on('data', (chunk) => (problem += chunk));
  try {
    while (!(await connects(port))) {
      if (child.exitCode !== null) throw new Error(`The server stopped: ${problem}`);
      await sleep(1);
    }
    const taken = { ready: performance.now() - t0 };
    for (const route of ROUTES) taken[route] = await timed(port, route);
    await sleep(700);
    taken.idle = rssOf(child.pid);
    // The first check starts the worker and compiles the engine. Nothing else may wait for that.
    const check = timed(port, '/v1/verify', { method: 'POST', body: G28 });
    let slowest = 0;
    let checking = true;
    const done = check.finally(() => (checking = false));
    while (checking) slowest = Math.max(slowest, await timed(port, '/v1/health'));
    taken.firstCheck = await done;
    taken.healthDuring = slowest;
    return taken;
  } finally {
    child.kill('SIGKILL');
  }
}

function printerThread() {
  const nozzles = Object.fromEntries(['extruder', 'extruder1', 'extruder2', 'extruder3'].map((key) => [key, { nozzle_diameter: 0.4 }]));
  let ticks = 0;
  const printer = http.createServer((_req, res) => {
    res.end(JSON.stringify({ result: { eventtime: (ticks += 1), status: { print_stats: { state: 'standby' }, configfile: { settings: nozzles } } } }));
  });
  printer.listen(0, '127.0.0.1', () => parentPort.postMessage(printer.address().port));
}

async function main([runs = '7', folder = path.join(path.dirname(SELF), '..')]) {
  const script = path.resolve(folder, 'server.mjs');
  if (!fs.existsSync(script)) throw new Error(`No server.mjs in ${folder}`);
  const printer = new Worker(SELF);
  const printerPort = await new Promise((resolve) => printer.once('message', resolve));
  for (const [mode, upstream] of [['demo', 0], ['live', printerPort]]) {
    const taken = [];
    for (let i = 0; i < Number(runs); i += 1) taken.push(await sample(script, upstream));
    const median = (key) => taken.map((s) => s[key]).sort((a, b) => a - b)[Math.floor(taken.length / 2)];
    const ms = (key) => `${median(key).toFixed(1)} ms`;
    console.log(
      `${mode}: ready ${ms('ready')}, ${ROUTES.map((route) => `${route} ${ms(route)}`).join(', ')}, idle ${(median('idle') / 1e6).toFixed(1)} MB, ` +
        `first check ${ms('firstCheck')}, slowest /v1/health during it ${ms('healthDuring')}`
    );
  }
  await printer.terminate();
}

if (isMainThread) await main(process.argv.slice(2));
else printerThread();
