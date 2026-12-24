/** What the stress tests share: waiting, temp folders, and connections that can be counted. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export async function until(predicate, what, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  while (!(await predicate())) {
    if (Date.now() > deadline) assert.fail(`${what} did not happen in ${timeoutMs} ms`);
    await sleep(5);
  }
}

export function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-stress-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

export async function listen(t, server) {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => {
    server.closeAllConnections();
    server.close(() => resolve());
  }));
  return server.address().port;
}

export const openConnections = (server) => new Promise((resolve) => server.getConnections((_err, n) => resolve(n)));

/** A client on its own connection. Resolves with the response, whose body nobody has read yet. */
export function open(port, route, options = {}) {
  const req = http.request({ host: '127.0.0.1', port, path: route, agent: false, ...options });
  req.on('error', () => {});
  const answered = new Promise((resolve) => {
    req.on('response', resolve);
    req.on('close', () => resolve(null));
  });
  req.end(options.body);
  return { req, answered };
}
