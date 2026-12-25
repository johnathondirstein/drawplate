#!/usr/bin/env node
/**
 * Deterministically packages the OS-independent, zero-dependency Drawplate Cockpit & Browser Workbench
 * (`drawplate-cockpit.tar.gz` for macOS/Linux and `drawplate-cockpit.zip` for Windows) so makers can run
 * `node cockpit/server.mjs --printer <U1_IP>` (or `--demo`) from `~/drawplate` without compiling Rust,
 * `wasm-bindgen`, or `web/dist`.
 *
 * Hard invariants:
 * - Zero external dependencies (`node:*` built-ins only).
 * - Normalizes every archived file mode (`0o755` for `cockpit/server.mjs`, `0o644` for all other files,
 *   `0` uid/gid, fixed timestamp `2026-12-24T12:00:00Z`) for byte-for-byte reproducible archives on the
 *   same Node build and platform.
 * - Includes synthetic `web/dist/package.json` (`{"type":"module"}`) so Node 20.0+ always loads
 *   `web/dist/pkg/drawplate_wasm.js` as an ES module even if `~/package.json` sets `"type":"commonjs"`.
 * - Emits `web/dist/.cockpit-<COCKPIT_RELEASE>` strictly as the FINAL archive entry (after
 *   `web/dist/index.html`) so an interrupted download never satisfies the repeat-run check and new
 *   releases automatically upgrade existing `~/drawplate` installs in place.
 * - `--verify` checks double-build byte equality, runs external `unzip -t` when available, extracts into
 *   an isolated `os.tmpdir()` directory with a hostile parent `{"type":"commonjs"}` `package.json`,
 *   boots `node cockpit/server.mjs --demo`, and verifies live HTTP + WASM routes.
 */

import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import zlib from 'node:zlib';
import { missingBuild } from '../cockpit/engine-directory.mjs';
import { crc32 } from '../cockpit/zip.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const FIXED_MTIME_SEC = 1798113600; // 2026-12-24T12:00:00Z
const ESM_MARKER_ENTRY = 'web/dist/package.json';
const ESM_MARKER_DATA = Buffer.from('{"type":"module"}\n', 'utf8');

export function readCockpitRelease(root = ROOT) {
  const basics = fs.readFileSync(path.join(root, 'web', 'src', 'lib', 'basics.ts'), 'utf8');
  const m = basics.match(/export const COCKPIT_RELEASE = '(v\d+\.\d+\.\d+)';/);
  if (!m) {
    throw new Error('Could not read COCKPIT_RELEASE from web/src/lib/basics.ts');
  }
  return m[1];
}

function walkDir(absDir, relPrefix) {
  const out = [];
  const entries = fs
    .readdirSync(absDir, { withFileTypes: true })
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  for (const entry of entries) {
    if (entry.name === '.DS_Store') continue;
    const abs = path.join(absDir, entry.name);
    const rel = `${relPrefix}/${entry.name}`;
    if (entry.isDirectory()) {
      out.push(...walkDir(abs, rel));
    } else if (entry.isFile()) {
      out.push(rel);
    }
  }
  return out;
}

export function collectCockpitEntries(root = ROOT) {
  if (root === ROOT) {
    const problem = missingBuild();
    if (problem) {
      throw new Error(`Cannot package drawplate-cockpit before building WASM and web/dist:\n${problem}`);
    }
  } else if (!fs.existsSync(path.join(root, 'web', 'dist', 'index.html'))) {
    throw new Error(`Cannot package drawplate-cockpit: missing web/dist/index.html under ${root}`);
  }

  const release = readCockpitRelease(root);
  const assetsDir = path.join(root, 'web', 'dist', 'assets');
  if (fs.existsSync(assetsDir)) {
    const jsAssets = fs.readdirSync(assetsDir).filter((n) => n.endsWith('.js'));
    if (
      jsAssets.length > 0 &&
      !jsAssets.some((n) => fs.readFileSync(path.join(assetsDir, n), 'utf8').includes(release))
    ) {
      throw new Error(`Stale web/dist detected: no web/dist/assets/*.js bundle contains COCKPIT_RELEASE (${release})`);
    }
  }
  const sentinelEntry = `web/dist/.cockpit-${release}`;
  const indexEntry = 'web/dist/index.html';

  const relPaths = [
    'LICENSE-APACHE',
    'LICENSE-MIT',
    'THIRD_PARTY_NOTICES.md',
    'cockpit/demo/recorded-four-head.json',
    'fixtures/u1/u1_hardware_snapshot_real.json',
  ];

  for (const entry of fs.readdirSync(path.join(root, 'cockpit'), { withFileTypes: true })) {
    if (entry.isFile() && entry.name.endsWith('.mjs')) {
      relPaths.push(`cockpit/${entry.name}`);
    }
  }

  relPaths.push(
    ...walkDir(path.join(root, 'web', 'dist'), 'web/dist').filter(
      (p) => p !== ESM_MARKER_ENTRY && !p.startsWith('web/dist/.cockpit-'),
    ),
  );

  const unique = [...new Set(relPaths)];
  for (const requiredEntry of [
    indexEntry,
    'web/dist/worker.js',
    'web/dist/pkg/drawplate_wasm.js',
    'web/dist/pkg/drawplate_wasm_bg.wasm',
  ]) {
    if (!unique.includes(requiredEntry)) {
      throw new Error(`Missing required web entry ${requiredEntry}`);
    }
  }
  const workerText = fs.readFileSync(path.join(root, 'web', 'dist', 'worker.js'), 'utf8');
  const cacheKey = workerText.match(/WASM_CACHE_KEY\s*=\s*['"]([^'"]+)['"]/)?.[1];
  if (cacheKey) {
    for (const pinned of [
      `web/dist/pkg/${cacheKey}/drawplate_wasm.js`,
      `web/dist/pkg/${cacheKey}/drawplate_wasm_bg.wasm`,
    ]) {
      if (!unique.includes(pinned)) {
        throw new Error(`Missing pinned WASM cache entry ${pinned} referenced by web/dist/worker.js`);
      }
    }
  }
  for (const wasmName of ['drawplate_wasm.js', 'drawplate_wasm_bg.wasm']) {
    const pubFile = path.join(root, 'web', 'public', 'pkg', wasmName);
    const distFile = path.join(root, 'web', 'dist', 'pkg', wasmName);
    if (fs.existsSync(pubFile) && !fs.readFileSync(pubFile).equals(fs.readFileSync(distFile))) {
      throw new Error(`Stale web/dist/pkg/${wasmName}: differs from web/public/pkg/${wasmName}`);
    }
  }

  // Sort deterministically, placing web/dist/index.html second-to-last and the versioned release marker strictly last.
  const ordered = unique
    .filter((p) => p !== indexEntry)
    .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

  const items = ordered.map((relPath) => {
    if (relPath.startsWith('cockpit/test/')) {
      throw new Error(`Refusing to package test file ${relPath}`);
    }
    const abs = path.join(root, ...relPath.split('/'));
    if (!fs.existsSync(abs)) {
      throw new Error(`Missing required cockpit bundle file: ${relPath}`);
    }
    const data = fs.readFileSync(abs);
    if (/\.(?:wasm|js|mjs|css|html)$/.test(relPath) && relPath.startsWith('web/dist/')) {
      const text = data.toString('latin1');
      if (/\/Users\/|\/home\/[A-Za-z0-9_-]|[A-Za-z]:\\+Users/i.test(text)) {
        throw new Error(`Home directory path leak detected in ${relPath}`);
      }
    }
    const mode = relPath === 'cockpit/server.mjs' ? 0o755 : 0o644;
    return { name: relPath, mode, data };
  });

  items.push({ name: ESM_MARKER_ENTRY, mode: 0o644, data: ESM_MARKER_DATA });
  // Keep alphabetical order for ESM_MARKER_ENTRY while preserving index.html + sentinelEntry strictly at the tail.
  items.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  items.push({
    name: indexEntry,
    mode: 0o644,
    data: fs.readFileSync(path.join(root, 'web', 'dist', 'index.html')),
  });
  items.push({
    name: sentinelEntry,
    mode: 0o644,
    data: Buffer.from(`${release}\n`, 'utf8'),
  });

  return items;
}

function writeOctal(buf, value, offset, length) {
  const digits = length - 1;
  const oct = value.toString(8).padStart(digits, '0');
  if (oct.length > digits) throw new Error(`Octal overflow (${value}) at header offset ${offset}`);
  buf.write(oct, offset, digits, 'ascii');
  buf[offset + digits] = 0;
}

function splitTarPath(relPath) {
  if (Buffer.byteLength(relPath, 'utf8') <= 100) return { prefix: '', name: relPath };
  const slash = relPath.lastIndexOf('/', 155);
  if (slash <= 0) throw new Error(`Archive path too long for USTAR header: ${relPath}`);
  const prefix = relPath.slice(0, slash);
  const name = relPath.slice(slash + 1);
  if (Buffer.byteLength(prefix, 'utf8') > 155 || Buffer.byteLength(name, 'utf8') > 100) {
    throw new Error(`Archive path exceeds USTAR prefix+name limits: ${relPath}`);
  }
  return { prefix, name };
}

export function buildDeterministicTarGz(entries) {
  const chunks = [];
  for (const entry of entries) {
    const header = Buffer.alloc(512, 0);
    const { prefix, name } = splitTarPath(entry.name);
    header.write(name, 0, Math.min(100, Buffer.byteLength(name, 'utf8')), 'utf8');
    writeOctal(header, entry.mode, 100, 8);
    writeOctal(header, 0, 108, 8); // uid
    writeOctal(header, 0, 116, 8); // gid
    writeOctal(header, entry.data.length, 124, 12);
    writeOctal(header, FIXED_MTIME_SEC, 136, 12);
    header.fill(0x20, 148, 156); // spaces for checksum calculation
    header[156] = 0x30; // '0' regular file
    header.write('ustar', 257, 5, 'ascii');
    header[262] = 0;
    header.write('00', 263, 2, 'ascii');
    if (prefix) {
      header.write(prefix, 345, Math.min(155, Buffer.byteLength(prefix, 'utf8')), 'utf8');
    }
    let sum = 0;
    for (let i = 0; i < 512; i += 1) sum += header[i];
    const chk = sum.toString(8).padStart(6, '0');
    header.write(chk, 148, 6, 'ascii');
    header[154] = 0;
    header[155] = 0x20;

    chunks.push(header, entry.data);
    const rem = entry.data.length % 512;
    if (rem !== 0) chunks.push(Buffer.alloc(512 - rem, 0));
  }
  chunks.push(Buffer.alloc(1024, 0)); // end-of-archive marker
  const tarBuf = Buffer.concat(chunks);

  // Deterministic RFC 1952 gzip header (mtime = 0, XFL = 2, OS = 3 Unix)
  const gzHeader = Buffer.from([0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x03]);
  const deflated = zlib.deflateRawSync(tarBuf, { level: 9 });
  const gzTrailer = Buffer.alloc(8);
  gzTrailer.writeUInt32LE(crc32(tarBuf), 0);
  gzTrailer.writeUInt32LE(tarBuf.length >>> 0, 4);
  return Buffer.concat([gzHeader, deflated, gzTrailer]);
}

export function buildDeterministicZip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  const dosTime = (12 << 11) | (0 << 5) | 0;
  const dosDate = ((2026 - 1980) << 9) | (12 << 5) | 24;

  for (const entry of entries) {
    const nameBuf = Buffer.from(entry.name, 'utf8');
    const raw = entry.data;
    const crc = crc32(raw);
    const deflated = zlib.deflateRawSync(raw, { level: 9 });
    const useDeflate = deflated.length + 8 < raw.length;
    const method = useDeflate ? 8 : 0;
    const body = useDeflate ? deflated : raw;

    const local = Buffer.alloc(30 + nameBuf.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6); // UTF-8
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(dosTime, 10);
    local.writeUInt16LE(dosDate, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28);
    nameBuf.copy(local, 30);
    locals.push(local, body);

    const central = Buffer.alloc(46 + nameBuf.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE((3 << 8) | 20, 4); // Unix + PKZIP 2.0
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(dosTime, 12);
    central.writeUInt16LE(dosDate, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(raw.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE((((entry.mode | 0o100000) & 0xffff) << 16) >>> 0, 38);
    central.writeUInt32LE(offset, 42);
    nameBuf.copy(central, 46);
    centrals.push(central);

    offset += local.length + body.length;
  }

  const centralBuf = Buffer.concat(centrals);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);
  return Buffer.concat([...locals, centralBuf, eocd]);
}

export function readTarGzEntries(tarGzBuf) {
  const tar = zlib.gunzipSync(tarGzBuf);
  const entries = [];
  let pos = 0;
  while (pos + 512 <= tar.length) {
    const hdr = tar.subarray(pos, pos + 512);
    if (hdr.every((b) => b === 0)) break;
    const nul = (buf) => {
      const idx = buf.indexOf(0);
      return (idx < 0 ? buf : buf.subarray(0, idx)).toString('utf8');
    };
    const name = nul(hdr.subarray(0, 100));
    const prefix = nul(hdr.subarray(345, 500));
    const fullName = prefix ? `${prefix}/${name}` : name;
    const mode = parseInt(nul(hdr.subarray(100, 108)).trim(), 8);
    const size = parseInt(nul(hdr.subarray(124, 136)).trim(), 8);
    const dataStart = pos + 512;
    const data = Buffer.from(tar.subarray(dataStart, dataStart + size));
    entries.push({ name: fullName, mode, data });
    pos = dataStart + Math.ceil(size / 512) * 512;
  }
  return entries;
}

export function readZipArchiveEntries(zipBuf) {
  let eocd = zipBuf.length - 22;
  while (eocd >= 0 && zipBuf.readUInt32LE(eocd) !== 0x06054b50) eocd -= 1;
  if (eocd < 0) throw new Error('Invalid ZIP archive (missing EOCD)');
  const count = zipBuf.readUInt16LE(eocd + 10);
  let pos = zipBuf.readUInt32LE(eocd + 16);
  const entries = [];
  for (let i = 0; i < count; i += 1) {
    if (zipBuf.readUInt32LE(pos) !== 0x02014b50) throw new Error('Corrupt ZIP central directory');
    const method = zipBuf.readUInt16LE(pos + 10);
    const compLen = zipBuf.readUInt32LE(pos + 20);
    const nameLen = zipBuf.readUInt16LE(pos + 28);
    const extraLen = zipBuf.readUInt16LE(pos + 30);
    const commentLen = zipBuf.readUInt16LE(pos + 32);
    const extAttr = zipBuf.readUInt32LE(pos + 38);
    const mode = (extAttr >>> 16) & 0o777;
    const localPos = zipBuf.readUInt32LE(pos + 42);
    const name = zipBuf.subarray(pos + 46, pos + 46 + nameLen).toString('utf8');
    const localNameLen = zipBuf.readUInt16LE(localPos + 26);
    const localExtraLen = zipBuf.readUInt16LE(localPos + 28);
    const dataStart = localPos + 30 + localNameLen + localExtraLen;
    const comp = zipBuf.subarray(dataStart, dataStart + compLen);
    const data = method === 0 ? Buffer.from(comp) : zlib.inflateRawSync(comp);
    entries.push({ name, mode, data });
    pos += 46 + nameLen + extraLen + commentLen;
  }
  return entries;
}

function tryExternalUnzipCheck(zipPath) {
  if (process.platform === 'win32') return false;
  try {
    execFileSync('unzip', ['-t', zipPath], { stdio: 'pipe' });
    return true;
  } catch (err) {
    if (err && err.code === 'ENOENT') return false;
    throw new Error(`External unzip -t failed on ${zipPath}: ${err.stderr?.toString('utf8') || err.message}`);
  }
}

export async function verifyPackedCockpit(tarGzPath, zipPath, root = ROOT) {
  const release = readCockpitRelease(root);
  const sentinelEntry = `web/dist/.cockpit-${release}`;
  const tarEntries = readTarGzEntries(fs.readFileSync(tarGzPath));
  const zipEntries = readZipArchiveEntries(fs.readFileSync(zipPath));

  if (tarEntries.length < 25) {
    throw new Error(`Unexpectedly small cockpit archive (${tarEntries.length} entries)`);
  }
  if (tarEntries.length !== zipEntries.length) {
    throw new Error(`Entry count mismatch: tar.gz=${tarEntries.length} vs zip=${zipEntries.length}`);
  }
  if (tarEntries.at(-1)?.name !== sentinelEntry || zipEntries.at(-1)?.name !== sentinelEntry) {
    throw new Error(`Expected ${sentinelEntry} to be the final archive entry`);
  }
  if (tarEntries.at(-2)?.name !== 'web/dist/index.html' || zipEntries.at(-2)?.name !== 'web/dist/index.html') {
    throw new Error('Expected web/dist/index.html immediately before the final release sentinel entry');
  }

  const esmMarker = tarEntries.find((e) => e.name === ESM_MARKER_ENTRY);
  if (!esmMarker || JSON.parse(esmMarker.data.toString('utf8')).type !== 'module') {
    throw new Error(`Missing or invalid ${ESM_MARKER_ENTRY} in cockpit archive`);
  }

  for (let i = 0; i < tarEntries.length; i += 1) {
    const t = tarEntries[i];
    const z = zipEntries[i];
    if (t.name !== z.name) throw new Error(`Order mismatch at ${i}: ${t.name} vs ${z.name}`);
    const expectedMode = t.name === 'cockpit/server.mjs' ? 0o755 : 0o644;
    if (t.mode !== expectedMode || z.mode !== expectedMode) {
      throw new Error(`Mode mismatch on ${t.name}: tar=${t.mode.toString(8)} zip=${z.mode.toString(8)}`);
    }
    if (!t.data.equals(z.data)) {
      throw new Error(`Payload mismatch on ${t.name}`);
    }
  }

  tryExternalUnzipCheck(zipPath);

  // Extract into <parentTmp>/drawplate while <parentTmp>/package.json sets {"type":"commonjs"}
  // so every verification run proves a stray ~/package.json cannot break the WASM worker.
  const parentTmp = fs.mkdtempSync(path.join(os.tmpdir(), 'drawplate-cockpit-verify-'));
  fs.writeFileSync(path.join(parentTmp, 'package.json'), '{"type":"commonjs"}\n', 'utf8');
  const tmpDir = path.join(parentTmp, 'drawplate');
  fs.mkdirSync(tmpDir, { recursive: true });

  let child = null;
  const sysRoot = process.env.SystemRoot || process.env.SYSTEMROOT || 'C:\\Windows';
  const progFiles = process.env.ProgramFiles || 'C:\\Program Files';
  try {
    if (process.platform === 'win32') {
      // Strip PowerShell 7 PSModulePath entries (e.g. when invoked from pwsh on GitHub Actions)
      // so Windows PowerShell 5.1 (.NET Framework 4.8) loads its built-in 2-arg ExtractToDirectory
      // Microsoft.PowerShell.Archive module instead of PowerShell 7's 3-arg .NET Core module.
      const psEnv = Object.fromEntries(
        Object.entries(process.env).filter(([k]) => k.toLowerCase() !== 'psmodulepath'),
      );
      psEnv.PSModulePath = [
        `${sysRoot}\\System32\\WindowsPowerShell\\v1.0\\Modules`,
        `${progFiles}\\WindowsPowerShell\\Modules`,
      ].join(';');
      try {
        execFileSync(
          'powershell.exe',
          [
            '-NoProfile',
            '-NonInteractive',
            '-Command',
            [
              "$ProgressPreference = 'SilentlyContinue'",
              "$ErrorActionPreference = 'Stop'",
              `Expand-Archive -Force -LiteralPath '${zipPath.replace(/'/g, "''")}' -DestinationPath '${tmpDir.replace(/'/g, "''")}'`,
            ].join('; '),
          ],
          { stdio: 'pipe', env: psEnv },
        );
      } catch (err) {
        const detail = err?.stderr?.toString('utf8')?.trim() || err?.stdout?.toString('utf8')?.trim() || err.message;
        throw new Error(`PowerShell Expand-Archive failed: ${detail}`);
      }
    } else {
      execFileSync('tar', ['-xzf', tarGzPath, '-C', tmpDir], { stdio: 'pipe' });
    }

    if (!fs.existsSync(path.join(tmpDir, ...sentinelEntry.split('/')))) {
      throw new Error(`Unpacked directory is missing ${sentinelEntry}`);
    }

    const freePort = await new Promise((resolve, reject) => {
      const probe = net.createServer();
      probe.once('error', reject);
      probe.listen(0, '127.0.0.1', () => {
        const { port } = probe.address();
        probe.close(() => resolve(port));
      });
    });

    const childEnv =
      process.platform === 'win32'
        ? {
            PATH: process.env.PATH || process.env.Path || '',
            SystemRoot: sysRoot,
            SYSTEMROOT: sysRoot,
            WINDIR: process.env.WINDIR || sysRoot,
            TEMP: os.tmpdir(),
            TMP: os.tmpdir(),
            PATHEXT: process.env.PATHEXT || '.COM;.EXE;.BAT;.CMD',
          }
        : { PATH: process.env.PATH || '' };

    const baseUrl = await new Promise((resolve, reject) => {
      let stdout = '';
      let stderr = '';
      child = spawn(process.execPath, [path.join(tmpDir, 'cockpit', 'server.mjs'), '--demo', '--port', String(freePort)], {
        cwd: tmpDir,
        env: childEnv,
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      const timer = setTimeout(() => reject(new Error(`Timed out booting unpacked cockpit.\n${stdout}\n${stderr}`)), 10_000);
      child.stdout.on('data', (chunk) => {
        stdout += chunk.toString('utf8');
        const m = stdout.match(/http:\/\/127\.0\.0\.1:(\d+)/);
        if (m) {
          clearTimeout(timer);
          resolve(`http://127.0.0.1:${m[1]}`);
        }
      });
      child.stderr.on('data', (chunk) => {
        stderr += chunk.toString('utf8');
      });
      child.once('error', (err) => {
        clearTimeout(timer);
        reject(err);
      });
      child.once('exit', (code, signal) => {
        clearTimeout(timer);
        reject(new Error(`Cockpit exited early (${code ?? signal}): ${stderr || stdout}`));
      });
    });

    const healthRes = await fetch(`${baseUrl}/v1/health`);
    const health = await healthRes.json();
    if (!healthRes.ok || health.service !== 'drawplate-cockpit' || health.readOnly !== true) {
      throw new Error(`Unexpected /v1/health from unpacked cockpit: ${JSON.stringify(health)}`);
    }

    for (const route of ['/', '/watch', '/app', '/developers']) {
      const res = await fetch(`${baseUrl}${route}`);
      const html = await res.text();
      if (!res.ok || !html.includes('<div id="root">')) {
        throw new Error(`Route ${route} failed (${res.status}) in unpacked cockpit`);
      }
    }

    const statusRes = await fetch(`${baseUrl}/api/status`);
    const status = await statusRes.json();
    if (!statusRes.ok || status.mode !== 'RECORDED_DEMO') {
      throw new Error(`Unexpected /api/status from unpacked cockpit: ${JSON.stringify(status)}`);
    }

    const hwRes = await fetch(`${baseUrl}/api/u1/hardware-health`);
    if (!hwRes.ok) {
      throw new Error(`/api/u1/hardware-health failed (${hwRes.status}) — missing hardware snapshot fixture`);
    }

    const sampleGcode = [
      '; printer_model = Snapmaker U1',
      '; filament_type = PLA;PLA;PLA;PLA',
      '; nozzle_diameter = 0.4,0.4,0.4,0.4',
      '; filament_max_volumetric_speed = 18,18,18,18',
      'G90',
      'M83',
      'M140 S60',
      'M190 S60',
      'T0',
      'M104 S215 T0',
      'M109 S215 T0',
      'G28',
      ';LAYER_CHANGE',
      ';Z:0.2',
      ';HEIGHT:0.2',
      ';WIDTH:0.48',
      'G1 Z0.200 F600',
      'G1 X80.000 Y80.000 F6000',
      'G1 X120.000 Y80.000 E1.6000 F1800',
      'M104 S0',
      'M140 S0',
      '',
    ].join('\n');
    const verifyRes = await fetch(`${baseUrl}/v1/verify?preset=u1-0.4-stock`, {
      method: 'POST',
      headers: { 'Content-Type': 'text/plain; charset=utf-8' },
      body: sampleGcode,
    });
    const verified = await verifyRes.json();
    if (!verifyRes.ok || verified?.report?.verdict !== 'PASS') {
      throw new Error(`POST /v1/verify failed in unpacked cockpit: ${JSON.stringify(verified)}`);
    }
    if (child.exitCode !== null || child.signalCode !== null) {
      throw new Error(`Unpacked cockpit crashed after /v1/verify (${child.exitCode ?? child.signalCode})`);
    }
    await new Promise((resolve) => {
      if (child.exitCode !== null || child.signalCode !== null) {
        resolve();
        return;
      }
      const killTimer = setTimeout(() => {
        try {
          child.kill('SIGKILL');
        } catch {}
      }, 5000);
      killTimer.unref?.();
      child.once('exit', () => {
        clearTimeout(killTimer);
        resolve();
      });
      child.kill('SIGTERM');
    });
    if (process.platform !== 'win32' && (child.exitCode !== 0 || child.signalCode !== null)) {
      throw new Error(`Unpacked cockpit did not exit cleanly on SIGTERM (code=${child.exitCode}, signal=${child.signalCode})`);
    }
  } finally {
    if (child && child.exitCode === null && child.signalCode === null) {
      await new Promise((resolve) => {
        if (child.exitCode !== null || child.signalCode !== null) {
          resolve();
          return;
        }
        const killTimer = setTimeout(() => {
          try {
            child.kill('SIGKILL');
          } catch {}
        }, 5000);
        killTimer.unref?.();
        child.once('exit', () => {
          clearTimeout(killTimer);
          resolve();
        });
        child.kill('SIGTERM');
      });
    }
    fs.rmSync(parentTmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
}

async function main() {
  const argv = process.argv.slice(2);
  let outDir = path.join(ROOT, 'scratch', 'dist');
  let verify = false;
  let verifyOnlyDir = '';
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--out-dir' && argv[i + 1]) outDir = path.resolve(argv[++i]);
    else if (argv[i] === '--verify') verify = true;
    else if (argv[i] === '--verify-only' && argv[i + 1]) verifyOnlyDir = path.resolve(argv[++i]);
    else throw new Error(`Unknown flag: ${argv[i]}`);
  }

  if (verifyOnlyDir) {
    const tarGzPath = path.join(verifyOnlyDir, 'drawplate-cockpit.tar.gz');
    const zipPath = path.join(verifyOnlyDir, 'drawplate-cockpit.zip');
    await verifyPackedCockpit(tarGzPath, zipPath);
    console.log(`Verified pre-built cockpit archives on Node ${process.versions.node} (${process.platform}).`);
    return;
  }

  const entries = collectCockpitEntries(ROOT);
  const tarGz = buildDeterministicTarGz(entries);
  const zip = buildDeterministicZip(entries);

  if (verify) {
    const entries2 = collectCockpitEntries(ROOT);
    const tarGz2 = buildDeterministicTarGz(entries2);
    const zip2 = buildDeterministicZip(entries2);
    if (!tarGz.equals(tarGz2) || !zip.equals(zip2)) {
      throw new Error('Cockpit archive build is not byte-for-byte deterministic across repeated runs');
    }
  }

  fs.mkdirSync(outDir, { recursive: true });
  const tarGzPath = path.join(outDir, 'drawplate-cockpit.tar.gz');
  const zipPath = path.join(outDir, 'drawplate-cockpit.zip');
  fs.writeFileSync(tarGzPath, tarGz);
  fs.writeFileSync(zipPath, zip);

  const sha = (buf) => createHash('sha256').update(buf).digest('hex');
  console.log(`drawplate-cockpit.tar.gz  ${tarGz.length} B  sha256:${sha(tarGz)} (${entries.length} files, last=${entries.at(-1).name})`);
  console.log(`drawplate-cockpit.zip     ${zip.length} B  sha256:${sha(zip)}`);

  if (verify) {
    await verifyPackedCockpit(tarGzPath, zipPath);
    console.log('Verified standalone unpacked cockpit (double-build parity, unzip -t, CJS-parent ESM guard, health, /watch, /app, /api/status, hardware-health, WASM /v1/verify).');
  }
}

let invokedDirectly = false;
if (process.argv[1]) {
  try {
    invokedDirectly = fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    invokedDirectly = false;
  }
}
if (invokedDirectly) {
  main().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  });
}
