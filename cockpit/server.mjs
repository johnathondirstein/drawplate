#!/usr/bin/env node
/**
 * Drawplate for Snapmaker U1: Strictly Read-Only Self-Hosted Cockpit & WASM Workbench Server.
 * Zero npm dependencies (Node.js 20+ built-ins only).
 *
 * Security invariants:
 * - ZERO mutating printer routes (never sends pause, resume, cancel, G-code, or upload commands).
 * - The printer only ever receives GET requests for an allowlist of paths, redirects refused:
 *   status polling and the active job file (Moonraker), webcam and touchscreen images (camera port).
 * - Local stateless verification/patch/convert routes (/v1/verify, /v1/patch, /v1/convert) run
 *   in an isolated Node worker_threads WASM sandbox and never touch the printer or filesystem paths.
 * - POST /v1/recorder (loopback only) starts or stops writing stills into a folder fixed at
 *   startup; the browser never supplies a path.
 * - Explicitly distinguishes RECORDED_DEMO, LIVE, and DISCONNECTED states with freshness timestamps.
 * - Never silently substitutes recorded demo data when Moonraker is unreachable or malformed.
 * - Binds to 127.0.0.1 by default; requires --pin for any non-loopback --host binding.
 * - An optional --ro-token opens only the telemetry routes, only for GET and HEAD, and only from the
 *   Authorization header. It shares the PIN's per-address lockout and never speeds up polling.
 */

import { createHash, createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import {
  BADGE_KINDS,
  buildBadge,
  buildHomeAssistant,
  buildTotem,
  buildWled,
  createEventHub,
  etagMatches,
  etagOf,
  EVENT_TOPICS,
  EVENTS_SCHEMA,
  parseTopics,
} from './ecosystem.mjs';
import { engineDirectory, missingBuild } from './engine-directory.mjs';
import { createEngineRunner } from './engine-runner.mjs';
import { createFlightRecorder, DEFAULT_RECORDINGS_DIR } from './flight-recorder.mjs';
import { deadline, getOk, httpError, readJson } from './http-util.mjs';
import { createOrcaBridge } from './orca-bridge.mjs';
import { createSentinel, deriveLivePolicyHint, encodeMoonrakerGcodePath, fetchGcode } from './sentinel.mjs';
import { createCameraHub } from './u1-camera.mjs';
import { createLatencyRing, localPrinterLookup, printerReader } from './printer-http.mjs';
import {
  ACTIVE_STATES,
  createJobMeshTracker,
  createSwapTracker,
  liveHeadStates,
  nextPollDelayMs,
  parseBedMesh,
  parseDefaultMesh,
  parseNozzles,
  parseStatus,
  statusQuery,
  U1_SAFE_PEI_BOUNDS,
} from './u1-telemetry.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..');
const WEB_DIST_ROOT = path.join(REPO_ROOT, 'web', 'dist');
const WEB_ROOT = fs.existsSync(path.join(WEB_DIST_ROOT, 'index.html'))
  ? WEB_DIST_ROOT
  : path.join(REPO_ROOT, 'web');
const DEMO_PATH = path.join(__dirname, 'demo', 'recorded-four-head.json');
const HARDWARE_SNAPSHOT_PATH = path.join(REPO_ROOT, 'fixtures', 'u1', 'u1_hardware_snapshot_real.json');
const WASM_WORKER_PATH = path.join(__dirname, 'wasm-worker.mjs');

const MAX_AUTH_BODY_BYTES = 1024;
const MAX_GCODE_BODY_BYTES = 16 * 1024 * 1024;
const MAX_3MF_BODY_BYTES = 32 * 1024 * 1024;
const MAX_FAILED_ATTEMPT_ENTRIES = 1024;
const LOCKOUT_MS = 5 * 60 * 1000;
const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1']);
const IDLE_JOB_STATES = new Set(['idle', 'standby', 'complete']);
const MAX_JOB_FILE_BYTES = 1024 * 1024 * 1024;
/** Far more than a full config or a long file list. A printer that never stops sending is cut off here. */
const MAX_PRINTER_JSON_BYTES = 16 * 1024 * 1024;
const MIN_RO_TOKEN_CHARS = 16;
const MAX_STAGED_FILES = 50;
const STAGED_LIST_TTL_MS = 5000;
const READING_FRESH_MS = 5000;
const STAGED_FILE = /\.(gcode|gco|g|3mf)$/i;
const STAGED_VERIFY_PATH = /^\/api\/u1\/files\/(.+)\/verify$/;
const BADGE_PATH = /^\/v1\/badge\/([a-z]+)\.svg$/;

/** Which plate of an archive an answer covers, and which ones nobody checked. Loose G-code has none. */
const plateScope = (result) => ({
  checkedPlate: result.checkedPlate ?? null,
  totalPlates: result.totalPlates ?? null,
  unverifiedPlates: result.unverifiedPlates ?? [],
  ...(result.checkedScope ? { checkedScope: result.checkedScope } : {}),
  ...(result.scopeNote ? { scopeNote: result.scopeNote } : {}),
});
/** The same for an answer that is a file and has no room for words. */
const plateHeaders = (result) =>
  result.checkedPlate
    ? {
        'X-Drawplate-Checked-Plate': String(result.checkedPlate),
        'X-Drawplate-Total-Plates': String(result.totalPlates),
        'X-Drawplate-Unverified-Plates': result.unverifiedPlates.join(','),
      }
    : {};
const nozzleHeaders = (nozzle) => ({
  'X-Drawplate-Nozzle-Mm': String(nozzle?.mm ?? ''),
  'X-Drawplate-Nozzle-Source': nozzle?.source ?? '',
  ...(nozzle?.warning ? { 'X-Drawplate-Nozzle-Warning': nozzle.warning } : {}),
});
/** A fixed ASCII sentence: the engine's own warning names a part, which a header may not be able to carry. */
const fitHeaders = (report) => {
  const fits = report?.fidelityDiff?.fitsU1Bed;
  if (typeof fits !== 'boolean') return {};
  return {
    'X-Drawplate-Fits-Bed': String(fits),
    ...(fits
      ? {}
      : { 'X-Drawplate-Fit-Warning': 'The model does not fit the 270 x 270 x 270 mm U1 build volume. Scale it down or split it.' }),
  };
};

/** Everything a read-only Bearer token may open. Any other route answers 403 to it. */
const TELEMETRY_READ_ROUTES = new Set([
  '/v1/printer/status',
  '/api/status',
  '/v1/printer/totem',
  '/v1/printer/events',
  '/v1/integrations/homeassistant',
  '/api/u1/hardware-health',
  '/api/u1/topography',
  '/api/u1/files',
  '/api/u1/files/verify',
  '/api/camera/snapshot',
]);
/** Open to anyone, so a token does not close them. */
const PUBLIC_ROUTES = new Set(['/v1/health', '/api/health', '/v1/openapi.json']);

export function isTelemetryReadRoute(pathname) {
  return TELEMETRY_READ_ROUTES.has(pathname) || BADGE_PATH.test(pathname) || STAGED_VERIFY_PATH.test(pathname);
}

export function isLoopbackAddress(address) {
  return address === '::1' || /^(::ffff:)?127\.\d+\.\d+\.\d+$/.test(String(address || ''));
}

// ---- OpenAPI ----------------------------------------------------------------------------------

const PIN_ONLY = [{ pinCookie: [] }];
const PIN_OR_TOKEN = [{ pinCookie: [] }, { readOnlyToken: [] }];
const JSON_OK = { 200: { description: 'OK', content: { 'application/json': {} } } };
const errors = (...codes) => Object.fromEntries(codes.map((code) => [code, { $ref: '#/components/responses/Error' }]));
const query = (name, description, schema = { type: 'string' }, required = false) => ({
  name,
  in: 'query',
  required,
  description,
  schema,
});
const pathParam = (name, description, schema = { type: 'string' }) => ({ name, in: 'path', required: true, description, schema });
const header = (name, description) => ({ name, in: 'header', required: false, description, schema: { type: 'string' } });

/** A GET the read-only token may use. */
const telemetryGet = (summary, extra = {}) => ({
  get: { summary, security: PIN_OR_TOKEN, responses: { ...JSON_OK, ...errors(401, 429) }, ...extra },
});
/** A GET that needs the PIN cookie when a PIN is set. */
const pinGet = (summary, extra = {}) => ({
  get: { summary, security: PIN_ONLY, responses: { ...JSON_OK, ...errors(401, 403) }, ...extra },
});
const publicGet = (summary) => ({ get: { summary, security: [], responses: JSON_OK } });
const localPost = (summary, contentType, extra = {}) => ({
  summary,
  security: PIN_ONLY,
  requestBody: { required: true, content: { [contentType]: {} } },
  responses: { ...JSON_OK, ...errors(400, 401, 403, 413, 415) },
  ...extra,
});
const GCODE_PARAMETERS = [
  query('preset', 'U1 preset: auto, u1-0.4-stock or u1-0.6-hardened'),
  query('nozzle', 'Nozzle diameter in mm', { type: 'number' }),
  query('polymers', 'Four comma-separated filament names, Head 1 to Head 4'),
  query('plate', 'Plate of a sliced .gcode.3mf, from 1', { type: 'integer', minimum: 1 }),
  query('allowFullBed', 'Accept Layer 1 outside the flat heated core', { type: 'boolean' }),
  query('allowHighSwaps', 'Accept more than 60 head swaps', { type: 'boolean' }),
];
const binary = (description, ...types) => ({
  200: { description, content: Object.fromEntries(types.map((type) => [type, {}])) },
});
const IF_NONE_MATCH = header('If-None-Match', 'ETag of the last answer. An unchanged view answers 304.');
const STAGED_VERIFY_RESPONSES = { ...JSON_OK, ...errors(400, 401, 404, 409, 413, 422, 429, 502, 503, 504) };

export const OPENAPI_SPEC = {
  openapi: '3.1.0',
  info: {
    title: 'Drawplate for Snapmaker U1 Local Flight-Check API',
    version: '1.0.0',
    description:
      'Deterministic local pre-flight G-code physics verification, safe patching, 3MF conversion, and strictly read-only U1 telemetry and camera. The only outbound calls are GET requests to the printer named at startup. The one client value that reaches it is the validated name of a staged G-code file to read. Authentication applies only when the server was started with --pin. A request that sends the read-only token gets that scope alone.',
    license: { name: 'MIT OR Apache-2.0' },
  },
  components: {
    securitySchemes: {
      pinCookie: {
        type: 'apiKey',
        in: 'cookie',
        name: 'drawplate_ro_auth',
        description: 'Full scope. Set by POST /auth when the server has a PIN.',
      },
      readOnlyToken: {
        type: 'http',
        scheme: 'bearer',
        description:
          'telemetry:read scope, from --ro-token or DRAWPLATE_RO_TOKEN. GET and HEAD only. Every other route answers 403 INSUFFICIENT_SCOPE. Never accepted in a query string.',
      },
    },
    responses: {
      Error: {
        description: 'What went wrong. `code` is present on newer routes.',
        content: {
          'application/json': {
            schema: {
              type: 'object',
              required: ['ok', 'error'],
              properties: { ok: { const: false }, code: { type: 'string' }, error: { type: 'string' } },
            },
          },
        },
      },
    },
  },
  paths: {
    '/v1/openapi.json': publicGet('OpenAPI 3.1 schema for this server'),
    '/v1/health': publicGet('Server health, read-only guarantee, whether a PIN or token is set, and the event schema'),
    '/api/health': publicGet('Same as /v1/health'),
    '/auth': {
      post: {
        summary: 'Exchange the PIN for a session cookie. Exists only when a PIN is set.',
        security: [],
        requestBody: {
          required: true,
          content: { 'application/json': {}, 'application/x-www-form-urlencoded': {} },
        },
        responses: { ...JSON_OK, ...errors(400, 401, 403, 413, 429) },
      },
    },
    '/v1/printer/status': telemetryGet('Read-only Snapmaker U1 thermal, chamber and job status'),
    '/api/status': telemetryGet('Same as /v1/printer/status'),
    '/v1/printer/totem': telemetryGet('Compact fixed-shape status for an ESP32 desk totem, or WLED JSON', {
      parameters: [
        query('format', 'wled returns a WLED JSON API state', { type: 'string', enum: ['json', 'wled'] }),
        IF_NONE_MATCH,
      ],
      responses: { ...JSON_OK, 304: { description: 'Unchanged' }, ...errors(400, 401, 429) },
    }),
    '/v1/printer/events': telemetryGet(
      'Server-Sent Events: status, layer.changed, swap.completed, sentinel.alert and job.milestone',
      {
        parameters: [
          query('topics', `Comma-separated filter: ${EVENT_TOPICS.join(', ')}`),
          header('Last-Event-ID', 'Replays what is left of the last 50 events after this id'),
        ],
        responses: { ...binary('Event stream', 'text/event-stream'), ...errors(400, 401, 429, 503) },
      }
    ),
    '/v1/integrations/homeassistant': telemetryGet('Flat key-value sensors for a Home Assistant REST integration'),
    '/v1/badge/{kind}.svg': telemetryGet('Live SVG badge', {
      parameters: [pathParam('kind', 'Which badge', { type: 'string', enum: BADGE_KINDS }), IF_NONE_MATCH],
      responses: { ...binary('Badge', 'image/svg+xml'), 304: { description: 'Unchanged' }, ...errors(401, 404, 429) },
    }),
    '/api/u1/topography': telemetryGet(
      'Saved full-bed mesh, active mesh, whether it was probed for this job, and safe PEI bounds'
    ),
    '/api/u1/hardware-health': telemetryGet(
      'CoreXY origin and drift, dock Hall pins, wear counters, RFID and pressure advance per head'
    ),
    '/api/u1/files': telemetryGet('Newest 50 G-code files stored on the printer', {
      responses: { ...JSON_OK, ...errors(401, 429, 502, 503) },
    }),
    '/api/u1/files/verify': telemetryGet(
      'Read one stored G-code file (up to 16 MiB) and verify it against the loaded spools and bed mesh',
      {
        parameters: [query('name', 'A path from /api/u1/files', { type: 'string' }, true)],
        responses: STAGED_VERIFY_RESPONSES,
      }
    ),
    '/api/u1/files/{path}/verify': telemetryGet('Same as /api/u1/files/verify, with the percent-encoded path in the URL', {
      parameters: [pathParam('path', 'A percent-encoded path from /api/u1/files')],
      responses: STAGED_VERIFY_RESPONSES,
    }),
    '/v1/proofs': pinGet('Run built-in 18-case deterministic physics proof suite'),
    '/v1/verify': {
      post: localPost(
        'Verify raw G-code bytes and return deterministic drawplate.receipt/v1 + report',
        'application/octet-stream',
        {
          parameters: [...GCODE_PARAMETERS, query('expect', 'Receipt id to compare; adds `matched`')],
        }
      ),
    },
    '/v1/patch': {
      post: localPost(
        'Propose read-only safe patch for .gcode or sliced .gcode.3mf and re-verify into a new receipt. A result that does not pass says why in notFixed, and emit=gcode sends no file',
        'application/octet-stream',
        {
          parameters: [...GCODE_PARAMETERS, query('emit', 'gcode returns the patched file', { type: 'string', enum: ['json', 'gcode'] })],
          responses: { ...JSON_OK, ...errors(400, 401, 403, 413, 415, 422) },
        }
      ),
    },
    '/v1/convert': {
      post: localPost(
        'Convert Bambu/MakerWorld .3mf or raw .stl to 4-head Snapmaker U1 .3mf with 6-panel X-ray diagnostics',
        'application/octet-stream',
        {
          parameters: [
            query('nozzle', 'Target nozzle in mm. Left out, a project keeps the size it was saved for', { type: 'number', enum: [0.4, 0.6] }),
            query('polymers', 'Four comma-separated filament names, Head 1 to Head 4'),
            query('head', 'Target head for .stl input', { type: 'integer', minimum: 1, maximum: 4 }),
            query('scale', 'Scale for .stl input', { type: 'number' }),
            query('preserveSource', 'Keep the source filament order', { type: 'boolean' }),
            query('zeroScar', 'Use an easy-peel support interface', { type: 'boolean' }),
            query('enableSupports', 'Turn supports on', { type: 'boolean' }),
            query('emit', 'What to return', { type: 'string', enum: ['json', '3mf', 'xray'] }),
            query('sample', 'nozzle-caddy converts the built-in sample when the body is empty', { type: 'string', enum: ['nozzle-caddy'] }),
          ],
          responses: {
            ...binary('Report, archive or picture', 'application/json', 'model/3mf', 'image/png'),
            ...errors(400, 401, 403, 413, 415, 422),
          },
        }
      ),
    },
    '/api/camera/snapshot': telemetryGet('Latest chamber camera JPEG (shared single upstream)', {
      responses: { ...binary('Picture', 'image/jpeg'), ...errors(401, 404, 429, 502, 503) },
    }),
    '/api/camera/stream': pinGet('MJPEG fan-out of the single upstream camera, up to 12 viewers', {
      responses: { ...binary('Stream', 'multipart/x-mixed-replace'), ...errors(401, 403, 404, 503) },
    }),
    '/api/camera/screen': pinGet(
      'Touchscreen capture (PNG has the top strip masked; JPEG is sent whole with X-Drawplate-Mask: client; never recorded)',
      {
        responses: { ...binary('Picture', 'image/png', 'image/jpeg'), ...errors(401, 403, 404, 502, 503) },
      }
    ),
    '/api/recorder': pinGet('Flight recorder state and recorded runs'),
    '/api/recorder/{run}/index.json': pinGet('Manifest of one recorded run', {
      parameters: [pathParam('run', 'A run name from /api/recorder')],
    }),
    '/api/recorder/{run}/{still}': pinGet('One recorded JPEG still', {
      parameters: [pathParam('run', 'A run name from /api/recorder'), pathParam('still', 'A still from the manifest')],
      responses: { ...binary('Picture', 'image/jpeg'), ...errors(401, 403, 404) },
    }),
    '/v1/recorder': {
      post: localPost('Arm or disarm the flight recorder (loopback only)', 'application/json'),
    },
    '/api/job/sha256': pinGet('SHA-256 of the active job file; only while the printer is idle, standby, or complete'),
    '/v1/link': {
      ...pinGet('Unified local connection state for U1 telemetry, bed mesh, Snapmaker Orca bridge, and Sentinel'),
      post: localPost('Toggle U1 connection, Sentinel, or Orca bridge at runtime (loopback only)', 'application/json'),
    },
    '/v1/orca/status': pinGet('Local Snapmaker Orca discovery, pairing, and bridge state'),
    '/v1/orca/open': {
      post: localPost(
        'Save a sanitized .3mf handoff and open it in Snapmaker Orca (loopback only)',
        'application/octet-stream',
        {
          parameters: [
            query('name', 'File name to base the handoff on'),
            query('ref', 'checkedRefId from slice-verify. Opens that held file, so the body can be empty'),
          ],
        }
      ),
    },
    '/v1/orca/slice-verify': {
      post: localPost(
        'Headlessly slice a .3mf in Snapmaker Orca and verify physics + Layer-1 bed mesh (loopback only)',
        'application/octet-stream',
        {
          parameters: [
            query('autoPatch', '1 patches a failing slice and verifies it again', { type: 'string', enum: ['0', '1'] }),
            query('nozzle', 'Nozzle diameter in mm', { type: 'number', enum: [0.4, 0.6] }),
            query('polymers', 'Four comma-separated filament names, Head 1 to Head 4'),
          ],
        }
      ),
    },
    '/v1/orca/config': {
      post: localPost('Enable or pause local Orca bridge and Direct-Send Sentinel (loopback only)', 'application/json'),
    },
    '/v1/sentinel/status': pinGet('Direct-Send Auto-Sentinel live pre-flight and seal status'),
    '/v1/sentinel/receipt': pinGet('Completed tamper-evident drawplate.run-audit/v1 receipt JSON'),
    '/v1/sentinel/retry': {
      post: localPost(
        'Re-fetch the active job file (GET only) and re-run Sentinel pre-flight without resetting run continuity (loopback only)',
        'application/json'
      ),
    },
  },
};

const CSP_HEADER = [
  "default-src 'self'",
  "script-src 'self' 'wasm-unsafe-eval'",
  "style-src 'self'",
  "img-src 'self' blob: data:",
  "font-src 'self'",
  "connect-src 'self'",
  "object-src 'none'",
  "frame-ancestors 'none'",
].join('; ');

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.wasm': 'application/wasm',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.mp4': 'video/mp4',
  '.webm': 'video/webm',
  '.woff2': 'font/woff2',
  '.woff': 'font/woff',
  '.ico': 'image/x-icon',
  '.gcode': 'text/plain; charset=utf-8',
  '.md': 'text/plain; charset=utf-8',
};
/** The license texts have no ending. Named here, they open as text instead of being saved. */
const LICENSE_FILES = ['/LICENSE-MIT', '/LICENSE-APACHE'];

function isValidPort(port) {
  return Number.isInteger(port) && port >= 1 && port <= 65535;
}

function isValidPrinterHost(host) {
  if (!host || host.length > 253) return false;
  // Disallow scheme/path/userinfo/query/whitespace injection in Moonraker host.
  return /^[A-Za-z0-9.\-:\[\]]+$/.test(host) && !host.includes('..');
}

const USAGE = 'Usage: node cockpit/server.mjs --demo [--port 7894]';
const VALUE_FLAGS = new Set([
  '--printer', '--moonraker-port', '--host', '--port', '--pin', '--ro-token', '--camera-port', '--screen-mask',
  '--record', '--record-dir',
]);

/** What is wrong with a flag, without repeating a value that may be a PIN or a token. */
function flagProblem(flag) {
  const [name, ...value] = flag.split('=');
  if (VALUE_FLAGS.has(name)) {
    return value.length ? `Write ${name} and its value with a space between them, not "=".` : `${name} needs a value after it.`;
  }
  return `"${name}" is not a flag the cockpit knows.`;
}

function parseArgs(argv) {
  let portText = process.env.DRAWPLATE_PORT || '7894';
  const opts = {
    demo: false,
    printer: process.env.DRAWPLATE_U1_HOST || '',
    moonrakerPort: Number(process.env.DRAWPLATE_U1_PORT || 7125),
    host: process.env.DRAWPLATE_HOST || '127.0.0.1',
    pin: (process.env.DRAWPLATE_PIN || '').trim(),
    roToken: (process.env.DRAWPLATE_RO_TOKEN || '').trim(),
    cameraPort: 80,
    screenMaskPct: 12,
    record: '',
    recordDir: '',
    orca: true,
    sentinel: true,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--demo') opts.demo = true;
    else if (a === '--no-orca') opts.orca = false;
    else if (a === '--no-sentinel') opts.sentinel = false;
    else if (a === '--printer' && argv[i + 1]) opts.printer = argv[++i].trim();
    else if (a === '--moonraker-port' && argv[i + 1]) opts.moonrakerPort = Number(argv[++i]);
    else if (a === '--host' && argv[i + 1]) opts.host = argv[++i].trim();
    else if (a === '--port' && argv[i + 1]) portText = argv[++i];
    else if (a === '--pin' && argv[i + 1]) opts.pin = argv[++i].trim();
    else if (a === '--ro-token' && argv[i + 1]) opts.roToken = argv[++i].trim();
    else if (a === '--camera-port' && argv[i + 1]) opts.cameraPort = Number(argv[++i]);
    else if (a === '--screen-mask' && argv[i + 1]) opts.screenMaskPct = Number(argv[++i]);
    else if (a === '--record' && argv[i + 1]) opts.record = argv[++i];
    else if (a === '--record-dir' && argv[i + 1]) opts.recordDir = argv[++i];
    else if (a === '-h' || a === '--help') {
      console.log(
        'Drawplate for Snapmaker U1: Read-Only Cockpit & WASM Server (zero npm dependencies)\n' +
          '  node cockpit/server.mjs --demo [--port 7894]\n' +
          '  node cockpit/server.mjs --printer <U1_IP> [--moonraker-port 7125] [--port 7894] [--pin <PIN>] [--host 127.0.0.1]\n' +
          '      [--ro-token <token>] [--camera-port 80] [--screen-mask 12] [--record <dir>] [--record-dir <dir>]\n' +
          '      [--no-orca] [--no-sentinel]\n' +
          '  --ro-token <token>  let devices read telemetry with "Authorization: Bearer <token>" (16+ characters;\n' +
          '                      DRAWPLATE_RO_TOKEN keeps it out of the process list)\n' +
          '  --record <dir>      record every print into <dir> from startup\n' +
          '  --record-dir <dir>  folder used when recording is switched on later (default ~/drawplate-recordings)'
      );
      process.exit(0);
    } else {
      throw new Error(`${flagProblem(a)}\n${USAGE}  (--help lists every flag)`);
    }
  }
  if (!opts.printer) opts.demo = true;
  opts.port = Number(portText);
  if (!isValidPort(opts.port)) {
    throw new Error(`--port (or DRAWPLATE_PORT) must be a whole number from 1 to 65535, not "${portText}".`);
  }
  if (!LOOPBACK_HOSTS.has(opts.host) && !opts.pin) {
    throw new Error(
      `Refusing to bind non-loopback host '${opts.host}' without --pin (or DRAWPLATE_PIN).`
    );
  }
  if (!LOOPBACK_HOSTS.has(opts.host) && opts.pin.length < 8) {
    throw new Error(
      `Refusing to bind non-loopback host '${opts.host}' with a PIN shorter than 8 characters.`
    );
  }
  return opts;
}

export function listenUrls(host, port, interfaces = os.networkInterfaces()) {
  if (host !== '0.0.0.0' && host !== '::') {
    const hostPart = host.includes(':') && !host.startsWith('[') ? `[${host}]` : host;
    return { primary: `http://${hostPart}:${port}/watch`, lan: [] };
  }
  const lan = [];
  const seen = new Set();
  for (const list of Object.values(interfaces || {})) {
    for (const addr of list || []) {
      const ipv4 = addr && (addr.family === 'IPv4' || addr.family === 4);
      if (!ipv4 || addr.internal || !addr.address || seen.has(addr.address)) continue;
      seen.add(addr.address);
      lan.push(`http://${addr.address}:${port}/watch`);
    }
  }
  return { primary: `http://127.0.0.1:${port}/watch`, lan };
}

function safeEqual(a, b) {
  if (typeof a !== 'string' || typeof b !== 'string') return false;
  const ab = Buffer.from(a, 'utf8');
  const bb = Buffer.from(b, 'utf8');
  return ab.length > 0 && ab.length === bb.length && timingSafeEqual(ab, bb);
}

/** Refuse a token that is easy to guess, cannot travel in a header, or would give away the PIN. */
function checkRoToken(token, pin) {
  if (!token) return;
  if (token.length < MIN_RO_TOKEN_CHARS) {
    throw new Error(`--ro-token (or DRAWPLATE_RO_TOKEN) needs at least ${MIN_RO_TOKEN_CHARS} characters.`);
  }
  if (!/^[\x21-\x7e]+$/.test(token)) {
    throw new Error('--ro-token (or DRAWPLATE_RO_TOKEN) may only use printable ASCII without spaces.');
  }
  if (token === pin) throw new Error('--ro-token must differ from --pin, which grants full access.');
}

/** The Bearer credential of a request, or null when it sends none. */
function bearerCredential(req) {
  const match = /^Bearer(?:\s+(.*))?$/i.exec(String(req.headers.authorization ?? '').trim());
  return match ? (match[1] ?? '').trim() : null;
}

const messageOf = (err) => (err instanceof Error ? err.message : String(err));
const contentTypeOf = (req) => String(req.headers['content-type'] || '').toLowerCase();

/** The whole request body, or a 413 as soon as it is over `maxBytes`. What came before that is let go. */
function readBinaryBody(req, maxBytes) {
  return new Promise((resolve, reject) => {
    let chunks = [];
    let total = 0;
    req.on('data', (chunk) => {
      if (!chunks) return;
      total += chunk.length;
      if (total > maxBytes) {
        chunks = null;
        req.resume();
        reject(httpError(413, `Payload exceeds ${maxBytes} byte limit.`));
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      if (chunks) resolve(Buffer.concat(chunks));
      chunks = null;
    });
    req.on('error', reject);
  });
}

/** Aborts when the client goes away before it has its answer. */
function clientGone(res) {
  const gone = new AbortController();
  res.on('close', () => {
    if (!res.writableEnded) gone.abort();
  });
  return gone.signal;
}

function parseJson(raw) {
  try {
    return JSON.parse(raw.toString('utf8'));
  } catch {
    return null;
  }
}

function validateMoonrakerPayload(body) {
  const status = body?.result?.status;
  if (!status || typeof status !== 'object') {
    throw new Error('Malformed Moonraker response: missing result.status');
  }
  const ps = status.print_stats;
  if (!ps || typeof ps !== 'object' || typeof ps.state !== 'string' || !ps.state.trim()) {
    throw new Error('Malformed Moonraker response: missing print_stats.state');
  }
  const bed = status.heater_bed;
  if (bed !== undefined && (typeof bed !== 'object' || bed === null)) {
    throw new Error('Malformed Moonraker response: invalid heater_bed');
  }
  if (bed && bed.temperature !== undefined && typeof bed.temperature !== 'number') {
    throw new Error('Malformed Moonraker response: non-numeric heater_bed.temperature');
  }
  return status;
}

/** What changed between two samples that makes the cached bed mesh out of date. */
function meshEdges(prev, next) {
  if (!prev) return { job: false, layer1: false };
  const printing = ACTIVE_STATES.has(next.state);
  const wasPrinting = ACTIVE_STATES.has(prev.state);
  const restarted = next.printS !== null && prev.printS !== null && next.printS < prev.printS - 1;
  return {
    job: next.file !== prev.file || (printing && (!wasPrinting || restarted)),
    layer1: printing && next.layer >= 1 && prev.layer < 1,
  };
}

let hardwareSnapshot = null;
/** The real sanitized U1 capture that demo mode shows, parsed exactly like live data. */
function demoHardware() {
  if (!hardwareSnapshot) {
    const { source, status } = JSON.parse(fs.readFileSync(HARDWARE_SNAPSHOT_PATH, 'utf8'));
    const { payload } = parseStatus({ status: { ...status, print_stats: { state: 'standby' } } });
    hardwareSnapshot = { source, payload, activeMesh: parseBedMesh(status.bed_mesh) };
  }
  return hardwareSnapshot;
}

export function createCockpitServer(options = {}) {
  const demoMode = Boolean(options.demo || !options.printer);
  const printerHost = String(options.printer || '').trim();
  const moonrakerPort = Number(options.moonrakerPort ?? 7125);
  const bindHost = String(options.host || '127.0.0.1').trim();
  const pin = String(options.pin || '').trim();
  const roToken = String(options.roToken || '').trim();
  checkRoToken(roToken, pin);
  // A fixed interval overrides the adaptive cadence (used by tests).
  const pollIntervalMs = Number(options.pollIntervalMs || 0);
  const cameraPort = Number(options.cameraPort ?? 80);
  const screenMaskPct = Number(options.screenMaskPct ?? 12);

  if (!LOOPBACK_HOSTS.has(bindHost) && !pin) {
    throw new Error(`Refusing non-loopback host '${bindHost}' without a PIN.`);
  }
  if (!LOOPBACK_HOSTS.has(bindHost) && pin.length < 8) {
    throw new Error(`Refusing non-loopback host '${bindHost}' with a PIN shorter than 8 characters.`);
  }
  if (!demoMode) {
    if (!isValidPrinterHost(printerHost)) {
      throw new Error(`Invalid --printer host '${printerHost}'.`);
    }
    if (!isValidPort(moonrakerPort)) {
      throw new Error(`Invalid --moonraker-port '${moonrakerPort}'. Expected integer in 1..65535.`);
    }
    if (!isValidPort(cameraPort)) {
      throw new Error(`Invalid --camera-port '${cameraPort}'. Expected integer in 1..65535.`);
    }
  }
  if (!Number.isFinite(screenMaskPct) || screenMaskPct < 0 || screenMaskPct > 50) {
    throw new Error(`Invalid --screen-mask '${options.screenMaskPct}'. Expected a percentage in 0..50.`);
  }

  const cookieSecret = randomBytes(32);
  const validCookie = pin ? createHmac('sha256', cookieSecret).update(`pin:${pin}`).digest('hex') : '';
  const failedAttempts = new Map();
  const demoData = JSON.parse(fs.readFileSync(DEMO_PATH, 'utf8'));
  const bootTime = Date.now();

  let liveCache = {
    mode: demoMode ? 'RECORDED_DEMO' : 'DISCONNECTED',
    observedAtIso: new Date().toISOString(),
    stale: !demoMode,
    printerModel: 'Snapmaker U1',
    jobName: '',
    state: 'disconnected',
    layer: 0,
    totalLayers: 0,
    progressPct: 0,
    bedTempC: null,
    bedTargetC: null,
    cavityTempC: null,
    activeHead: 0,
    heads: [],
    note: demoMode ? demoData.disclaimer : 'Waiting for initial read-only Moonraker poll.',
    schema: 'drawplate.status/v2',
    eventTime: null,
    job: null,
    bays: [],
    swaps: null,
    light: { on: null },
    objects: null,
    corexy: null,
    dockSummary: null,
    exceptions: [],
  };

  let tracker = createSwapTracker();
  const moonrakerLatency = createLatencyRing(64);
  const lookup = localPrinterLookup(printerHost);
  const printerGet = printerReader(lookup);
  const hub = demoMode
    ? null
    : createCameraHub({
        host: printerHost,
        // A camera and Moonraker may listen on different address families.
        lookup: localPrinterLookup(printerHost),
        port: cameraPort,
        screenMaskPct,
        isHealthy: () => liveCache.mode === 'LIVE',
        isCalm: () => feedMoving(),
        ...options.cameraOptions,
      });
  const recorder = demoMode
    ? null
    : createFlightRecorder({
        baseDir: path.resolve(options.record || options.recordDir || DEFAULT_RECORDINGS_DIR),
        getSnapshot: () => hub.snapshot(),
        ...options.recorderOptions,
      });
  if (options.record) {
    if (!recorder) console.warn('[drawplate] --record needs a live printer; nothing is recorded in demo mode.');
    else if (!recorder.arm()) console.warn(`[drawplate] Recorder not started: ${recorder.state().state}.`);
  }

  function feedMoving() {
    return Boolean(liveCache.bays?.some((bay) => bay.feed === 'moving'));
  }

  function pruneFailedAttempts(now) {
    for (const [key, rec] of failedAttempts.entries()) {
      if (rec.until > 0 && now >= rec.until) {
        failedAttempts.delete(key);
      } else if (now - rec.lastSeen > LOCKOUT_MS) {
        failedAttempts.delete(key);
      }
    }
    while (failedAttempts.size >= MAX_FAILED_ATTEMPT_ENTRIES) {
      const oldestKey = failedAttempts.keys().next().value;
      if (oldestKey === undefined) break;
      failedAttempts.delete(oldestKey);
    }
  }

  // The PIN and the read-only token share one counter per address, so neither can be guessed faster
  // by alternating. Only a correct PIN clears it: a token holder must not reset PIN attempts.
  const peerOf = (req) => {
    const raw = req.socket?.remoteAddress || 'unknown';
    return /^::ffff:\d+\.\d+\.\d+\.\d+$/i.test(raw) ? raw.slice(7) : raw;
  };

  /** Seconds until this address may try again, or 0. */
  function lockoutSeconds(req) {
    const now = Date.now();
    pruneFailedAttempts(now);
    const until = failedAttempts.get(peerOf(req))?.until ?? 0;
    return now < until ? Math.ceil((until - now) / 1000) : 0;
  }

  function recordFailedAttempt(req) {
    const rec = failedAttempts.get(peerOf(req)) || { count: 0, until: 0, lastSeen: 0 };
    rec.count += 1;
    rec.lastSeen = Date.now();
    if (rec.count >= 5) rec.until = rec.lastSeen + LOCKOUT_MS;
    failedAttempts.set(peerOf(req), rec);
  }

  function sendLockout(res, seconds) {
    sendJson(
      res,
      429,
      { ok: false, code: 'LOCKED_OUT', error: 'Too many failed attempts. Wait before retrying.' },
      { 'Retry-After': String(seconds) }
    );
  }

  const hostPart = printerHost.includes(':') && !printerHost.startsWith('[') ? `[${printerHost}]` : printerHost;
  const moonrakerBase = `http://${hostPart}:${moonrakerPort}`;
  let pollTimer = null;
  let pollInFlight = null;
  let pollAbort = null;
  let pollFailures = 0;
  let lastWatchedAt = 0;
  let nozzles = null;
  // Set when a reply that should have carried the printer's settings did not.
  let nozzlesUnanswered = false;
  // The full-bed `default` profile stays valid across jobs; the active mesh may not.
  let defaultMesh = null;
  const activeMeshForJob = createJobMeshTracker();
  let meshRefreshDue = false;
  let lastSample = null;
  // A new socket is not a new printer reading. Keep this across reconnects.
  let lastTick = null;
  let beforeRestart = null;
  let waitingForTick = false;
  let readAt = null;
  function readingAgeMs() {
    if (!readAt) return null;
    // On sleep the elapsed timer may pause. A wall clock correction must
    // never make an old spool reading look newer either.
    readAt.age = Math.max(readAt.age, Math.ceil(performance.now() - readAt.elapsed), Date.now() - readAt.wall);
    return readAt.age;
  }
  const expired = () => liveCache.mode === 'LIVE' && readingAgeMs() > READING_FRESH_MS;
  let configAskedAt = 0;
  let activeJobFile = '';
  let hashAbort = null;
  let hashInFlight = null;
  let u1Connected = !demoMode;
  // One initial read per connection. Ordinary polling never turns a lost
  // printer back into a spinner or conceals a stale-reading warning.
  let connecting = u1Connected;
  // Goes up on every connect and disconnect, so a slow answer from before never counts after.
  let linkSession = 0;
  let closing = false;

  const linkEnded = (session) => closing || !u1Connected || session !== linkSession;

  /** A restart needs a second advancing tick. A replay of the previous clock cannot be that tick. */
  function newReading(payload) {
    const tick = payload.eventTime;
    const stale = () => httpError(503, 'Waiting for a new printer reading.', 'stale_reading');
    if (tick === null) {
      // Some older servers have never provided a clock. They can display status, not confirm a load.
      if (lastTick !== null) throw stale();
      return true;
    }
    if (tick === beforeRestart) throw stale();
    if (lastTick !== null && tick < lastTick) {
      beforeRestart = lastTick;
      lastTick = tick;
      waitingForTick = true;
      // The previous job and spools may be gone. Show the new reply only as unconfirmed,
      // without carrying timing, nozzles or a job file across a possible printer restart.
      lastSample = null;
      activeJobFile = '';
      tracker = createSwapTracker();
      liveCache = { ...liveCache, ...payload, swaps: null };
      throw stale();
    }
    if (tick === lastTick) {
      // Two different loads or faults on the very same tick are contradictory.
      if (liveCache.mode === 'LIVE' &&
          ['jobName', 'state', 'activeHead', 'bays', 'exceptions'].some((key) => !isDeepStrictEqual(payload[key], liveCache[key])))
        waitingForTick = true;
      if (waitingForTick || readingAgeMs() > READING_FRESH_MS) throw stale();
      return false;
    }
    lastTick = tick;
    waitingForTick = false;
    return true;
  }

  /** Nothing is known about the bed or the nozzles until the next config reading. */
  function forgetMeshes() {
    // A nozzle may be changed while the printer is not being read.
    nozzles = null;
    nozzlesUnanswered = false;
    configAskedAt = 0;
    defaultMesh = null;
    activeMeshForJob.clear();
    meshRefreshDue = true;
  }

  /** One read-only status request, parsed. */
  async function queryStatus(includeConfig, signal) {
    const session = linkSession;
    const t0 = performance.now();
    const url = `${moonrakerBase}/printer/objects/query?${statusQuery({ includeConfig })}`;
    const res = await getOk(printerGet, url, signal, (status) =>
      httpError(status, `HTTP ${status}`, status === 401 || status === 403 ? 'access_denied' : undefined));
    const body = await readJson(res, MAX_PRINTER_JSON_BYTES);
    if (!linkEnded(session)) moonrakerLatency.record(performance.now() - t0);
    const status = validateMoonrakerPayload(body);
    const answered = parseNozzles(status.configfile);
    const staleConfig = includeConfig ? !answered : nozzlesUnanswered;
    return { status, includeConfig, answered, ...parseStatus(body.result, { nozzles, staleConfig }) };
  }

  function updateMeshes({ status, includeConfig }, jobStarted) {
    const mesh = includeConfig ? parseBedMesh(status.bed_mesh, status.configfile) : null;
    if (includeConfig) {
      configAskedAt = Date.now();
      meshRefreshDue = false;
      // This reading is the whole truth: a mesh it does not list is gone, not merely missing.
      defaultMesh = parseDefaultMesh(status.bed_mesh, status.configfile);
      if (!mesh) activeMeshForJob.clear();
    }
    if (jobStarted) activeMeshForJob.startJob(mesh);
    else activeMeshForJob.offer(mesh);
  }

  /**
   * The mesh a file that is not printing yet may be checked against. The printer probes a new
   * adaptive mesh for every job, so an adaptive one says nothing about the next file.
   */
  function meshForNextJob() {
    const { certified } = activeMeshForJob.state();
    if (!certified || certified.isAdaptive) return null;
    return { min: certified.min, max: certified.max, profileName: certified.profileName };
  }

  /** The bays as last read, with their nozzle sizes marked as no longer confirmed. */
  function lastKnownBays() {
    if (!liveCache.bays) return {};
    return {
      bays: liveCache.bays.map((bay) => (bay.nozzleMm == null ? bay : { ...bay, nozzleSource: 'stale-cache' })),
    };
  }

  async function pollPrinter() {
    if (!u1Connected || closing) return;
    const session = linkSession;
    const startedAt = Date.now();
    // `configfile` and `bed_mesh` are large and change rarely.
    const includeConfig = meshRefreshDue || Date.now() - configAskedAt > (nozzles ? 300_000 : 30_000);
    const limit = deadline(3500);
    pollAbort = limit.controller;
    let sample = null;
    let swapStarted = null;
    try {
      let parsed = await queryStatus(includeConfig, limit.signal);
      if (linkEnded(session)) return;
      let edges = meshEdges(lastSample, parsed.sample);
      if ((edges.job || edges.layer1) && !includeConfig) {
        // The mesh just went out of date, so read it now. If that fails, the next poll retries.
        meshRefreshDue = true;
        try {
          parsed = await queryStatus(true, limit.signal);
          const later = meshEdges(lastSample, parsed.sample);
          edges = { job: edges.job || later.job, layer1: edges.layer1 || later.layer1 };
        } catch (err) {
          if (err.code === 'access_denied') throw err;
          // The first reading is still good.
        }
        if (linkEnded(session)) return;
      }
      if (Date.now() - startedAt > READING_FRESH_MS)
        throw httpError(503, 'Waiting for a new printer reading.', 'stale_reading');
      const fresh = newReading(parsed.payload);
      // Only an accepted reply for the current connection can change the nozzle cache.
      if (parsed.answered) nozzles = parsed.answered;
      if (parsed.includeConfig) nozzlesUnanswered = !parsed.answered;
      updateMeshes(parsed, !lastSample || edges.job);
      if (!fresh && liveCache.mode === 'LIVE') return;
      sample = parsed.sample;
      lastSample = sample;
      if (fresh) {
        readAt = { elapsed: performance.now(), wall: Date.now(), age: 0 };
        ({ swapStarted } = tracker.update(sample));
      }
      activeJobFile = sample.file;
      pollFailures = 0;
      liveCache = {
        schema: 'drawplate.status/v2',
        mode: 'LIVE',
        observedAtIso: fresh ? new Date().toISOString() : liveCache.observedAtIso,
        stale: false,
        printerModel: 'Snapmaker U1',
        ...parsed.payload,
        swaps: tracker.summary(),
        note: 'Live read-only Moonraker status. No control routes exist on this server.',
      };
      if (!fresh) return;
    } catch (err) {
      if (linkEnded(session)) return;
      pollFailures += 1;
      forgetMeshes();
      liveCache = {
        ...liveCache,
        ...lastKnownBays(),
        mode: 'DISCONNECTED',
        stale: true,
        state: 'disconnected',
        connectionIssue: ['access_denied', 'stale_reading'].includes(err.code) ? err.code : undefined,
        note: `Unable to reach Moonraker (${err instanceof Error ? err.message : 'connection error'}). Never substitutes recorded data.`,
      };
      // The print may be cancelled or replaced before the next reading.
      sentinel.noteConnectionGap();
    } finally {
      if (!linkEnded(session)) connecting = false;
      limit.clear();
    }
    if (!sample || linkEnded(session)) return;
    // A print that starts mid-hash takes priority over the file download.
    if (!IDLE_JOB_STATES.has(sample.state)) hashAbort?.abort();
    recorder?.observe(sample, swapStarted);
    sentinel.observe(sample, { bedMesh: activeMeshForJob.state().certified, bays: liveCache.bays });
    const { corexyDrift } = sentinel.snapshot();
    if (corexyDrift) {
      liveCache.corexy = {
        ...liveCache.corexy,
        driftStatus: 'measured',
        driftMm: corexyDrift.distanceMm,
        baselineOrigin: corexyDrift.baselineOrigin,
      };
    }
  }

  /** At most one status request is in flight; concurrent callers share it. */
  function pollMoonrakerOnce() {
    if (demoMode || closing || !u1Connected) return Promise.resolve();
    if (!pollInFlight) {
      const poll = pollPrinter().finally(() => {
        if (pollInFlight === poll) pollInFlight = null;
        publishEvents();
      });
      pollInFlight = poll;
    }
    return pollInFlight;
  }

  async function pollLoop() {
    if (demoMode || closing || !u1Connected) return;
    const session = linkSession;
    await pollMoonrakerOnce();
    if (linkEnded(session)) return;
    const delay =
      pollIntervalMs ||
      nextPollDelayMs({
        failures: pollFailures,
        swapPending: tracker.swapPending(),
        state: liveCache.state,
        feedMoving: feedMoving(),
        watched:
          Date.now() - lastWatchedAt < 10_000 || hub.state().viewers > 0 || recorder.isArmed() || Boolean(hashAbort),
      });
    pollTimer = setTimeout(pollLoop, delay);
    pollTimer.unref?.();
  }

  // ---- G-code files stored on the printer: listed and read, never written -----------------------

  const printerReads = new Set();
  let stagedList = null;
  let stagedVerify = null;

  function forgetStagedFiles() {
    stagedList = null;
    for (const controller of printerReads) controller.abort();
  }

  const unreachable = () => httpError(503, 'Printer is not reachable.', 'PRINTER_UNREACHABLE');

  /** One bounded GET that stops when the user disconnects. Errors never carry the printer address. */
  async function readPrinter(timeoutMs, read) {
    if (closing || !u1Connected) throw unreachable();
    const limit = deadline(timeoutMs);
    printerReads.add(limit.controller);
    try {
      return await read(limit.signal);
    } catch (err) {
      if (err.statusCode) throw err;
      throw httpError(502, 'Could not read from the printer.', 'PRINTER_READ_FAILED');
    } finally {
      limit.clear();
      printerReads.delete(limit.controller);
    }
  }

  async function fetchStagedFiles() {
    const listing = await readPrinter(10_000, async (signal) => {
      const res = await getOk(printerGet, `${moonrakerBase}/server/files/list?root=gcodes`, signal, (status) =>
        httpError(502, `The printer answered HTTP ${status}.`, 'PRINTER_READ_FAILED'));
      return (await readJson(res, MAX_PRINTER_JSON_BYTES))?.result;
    });
    if (!Array.isArray(listing)) throw httpError(502, 'The printer sent an unexpected file list.', 'PRINTER_READ_FAILED');
    const atLeastZero = (v) => (Number.isFinite(v) && v >= 0 ? v : null);
    const files = listing
      .filter((f) => typeof f?.path === 'string' && STAGED_FILE.test(f.path) && encodeMoonrakerGcodePath(f.path))
      .map((f) => ({ path: f.path, size: atLeastZero(f.size), modified: atLeastZero(f.modified) }))
      .sort((a, b) => (b.modified ?? 0) - (a.modified ?? 0));
    return { total: files.length, files: files.slice(0, MAX_STAGED_FILES) };
  }

  /** Callers within a few seconds of each other share one printer request. */
  function listStagedFiles() {
    if (!stagedList || Date.now() >= stagedList.until) {
      const entry = { until: Infinity, promise: fetchStagedFiles() };
      stagedList = entry;
      entry.promise.then(
        () => {
          entry.until = Date.now() + STAGED_LIST_TTL_MS;
        },
        () => {
          if (stagedList === entry) stagedList = null;
        }
      );
    }
    return stagedList.promise;
  }

  async function runStagedVerify(name, encodedPath) {
    const session = linkSession;
    // Read the mesh now. A poll that was already under way may not have asked for it.
    meshRefreshDue = true;
    for (let i = 0; i < 2 && meshRefreshDue; i += 1) await pollMoonrakerOnce();
    if (linkEnded(session) || liveCache.mode !== 'LIVE' || expired()) throw unreachable();
    const bytes = await readPrinter(30_000, (signal) =>
      fetchGcode({ moonrakerBase, encodedPath, maxBytes: MAX_GCODE_BODY_BYTES, signal, fetchImpl: printerGet })
    );
    if (linkEnded(session) || liveCache.mode !== 'LIVE' || expired()) throw unreachable();
    if (bytes.length === 0) throw httpError(422, 'The file on the printer is empty.', 'EMPTY_FILE');

    const loadout = deriveLivePolicyHint(liveCache.bays);
    const startBays = liveCache.bays;
    const liveHeads = liveCache.eventTime == null ? null : liveHeadStates(startBays);
    const bedMesh = meshForNextJob();
    const { result, elapsedMs } = await runEngine('verify-live', {
      bytes,
      ...loadout,
      bedMesh,
      liveHeads,
    }, { disposable: true }).catch((err) => {
      // An install without the engine reports local file paths, which a token holder must not see.
      if (/ENOENT|ERR_MODULE|file:\/\//.test(`${err.code} ${err.message}`) || err.message.includes(REPO_ROOT)) {
        throw httpError(503, 'The verification engine is not available in this install.', 'ENGINE_UNAVAILABLE');
      }
      throw httpError(err.statusCode === 400 ? 422 : err.statusCode || 500, err.message, 'VERIFY_FAILED');
    });
    // A slow check can finish after sleep, a disconnect, or a spool change.
    // Do not send the old answer as a comparison against the new loadout.
    if (linkEnded(session) || liveCache.mode !== 'LIVE' || liveCache.stale || expired()) throw unreachable();
    const current = liveHeadStates(liveCache.bays);
    // A tool change moves the dock pins. That is not a new setup: a dock fault on a used head
    // is, and so is a change in whether two heads are picked up at once.
    const loaded = ({ dockState, parkPin, activePin, grabValidPin, ...head }) => head;
    const faulted = (bays, i) => bays[i].dock?.healthy === false;
    const twoPickedUp = (bays) => bays.filter((bay) => bay.dock?.state === 'ACTIVATE').length > 1;
    if (!isDeepStrictEqual(bedMesh, meshForNextJob()) || (liveHeads && (
      twoPickedUp(startBays) !== twoPickedUp(liveCache.bays) ||
      liveHeads.some((head, i) => result.report?.heads?.[i]?.used !== false &&
        (!isDeepStrictEqual(loaded(head), loaded(current[i])) || faulted(startBays, i) !== faulted(liveCache.bays, i)))))) {
      throw httpError(409, 'The U1 setup changed during the check. Check the file again.', 'SETUP_CHANGED');
    }
    return {
      ok: true,
      filename: name,
      verdict: result.verdict,
      staticVerdict: result.staticVerdict,
      receipt: result.receipt,
      report: result.report,
      bedMeshCheck: result.bedMeshCheck,
      headContract: result.headContract ?? null,
      headContractNote: result.headContractNote ?? null,
      loadout: { nozzleMm: loadout.nozzleMm ?? null, polymers: loadout.polymers ?? null },
      elapsedMs: Number(elapsedMs.toFixed(2)),
    };
  }

  /** One file at a time. Asking for the same file again joins the check that is already running. */
  async function verifyStagedFile(rawName) {
    // Paths are relative to the printer's gcodes folder. An absolute one is refused, not repaired.
    const name = String(rawName ?? '');
    const encodedPath = STAGED_FILE.test(name) && !name.startsWith('/') ? encodeMoonrakerGcodePath(name) : null;
    if (!encodedPath) throw httpError(400, 'Pass the path of a stored G-code file, as listed by /api/u1/files.', 'INVALID_NAME');
    if (demoMode) throw httpError(409, 'Demo mode has no printer to read files from.', 'DEMO_MODE');
    if (closing || !u1Connected) throw unreachable();
    if (stagedVerify && stagedVerify.name !== name) {
      throw httpError(409, 'Another file is being verified. Try again shortly.', 'VERIFY_BUSY');
    }
    if (!stagedVerify) {
      const entry = { name };
      stagedVerify = entry;
      entry.promise = runStagedVerify(name, encodedPath).finally(() => {
        if (stagedVerify === entry) stagedVerify = null;
      });
    }
    return stagedVerify.promise;
  }

  function handleStagedFiles(req, res, url, pathname) {
    const fail = (err) =>
      sendJson(res, err.statusCode || 500, { ok: false, code: err.code || 'REQUEST_FAILED', error: err.message });
    if (pathname !== '/api/u1/files') {
      // Verifying reads the whole file, so a HEAD must not start it.
      if (req.method === 'HEAD') {
        sendJson(res, 405, { ok: false, error: 'Use GET.' });
        return;
      }
      const name = STAGED_VERIFY_PATH.exec(pathname)?.[1] ?? url.searchParams.get('name');
      verifyStagedFile(name).then((out) => sendJson(res, 200, out), fail);
      return;
    }
    if (demoMode) {
      sendJson(res, 200, {
        ok: true,
        mode: 'RECORDED_DEMO',
        label: 'Demo mode has no printer, so there are no stored files to list.',
        total: 0,
        files: [],
      });
      return;
    }
    listStagedFiles().then((out) => sendJson(res, 200, { ok: true, mode: 'LIVE', ...out }), fail);
  }

  /** Hash the job file the printer reports, only while it is not busy. */
  async function hashActiveJob() {
    lastWatchedAt = Date.now();
    await pollMoonrakerOnce();
    // Shutting down during that poll must not start a download that nothing would stop.
    if (closing || liveCache.mode !== 'LIVE' || expired()) throw httpError(503, 'Printer is not reachable.');
    if (!IDLE_JOB_STATES.has(liveCache.state)) {
      throw httpError(409, `Printer is ${liveCache.state}; the job file is only read when it is idle or complete.`);
    }
    const encodedPath = encodeMoonrakerGcodePath(activeJobFile);
    if (!encodedPath) throw httpError(404, 'The printer reports no usable job file.');
    const fileName = activeJobFile.split('/').at(-1);
    const limit = deadline(600_000);
    hashAbort = limit.controller;
    try {
      const res = await getOk(printerGet, `${moonrakerBase}/server/files/gcodes/${encodedPath}`, limit.signal, (status) =>
        httpError(status === 404 ? 404 : 502, `Job file request answered HTTP ${status}.`));
      const hash = createHash('sha256');
      let sizeBytes = 0;
      for await (const chunk of res.body) {
        sizeBytes += chunk.length;
        if (sizeBytes > MAX_JOB_FILE_BYTES) {
          limit.controller.abort();
          throw httpError(413, 'Job file is too large to hash.');
        }
        hash.update(chunk);
      }
      return {
        ok: true,
        file: fileName,
        sizeBytes,
        sha256: hash.digest('hex'),
        hashedAtIso: new Date().toISOString(),
      };
    } catch (err) {
      if (err.statusCode) throw err;
      if (limit.signal.aborted) throw httpError(409, 'Hashing stopped because the printer became busy.');
      throw httpError(502, 'Could not read the job file from the printer.');
    } finally {
      limit.clear();
      hashAbort = null;
    }
  }

  function cameraFailure(res, err) {
    if (res.headersSent || res.destroyed) return;
    sendJson(res, err?.statusCode || 503, { ok: false, error: err instanceof Error ? err.message : 'Camera error.' });
  }

  function handleCamera(req, res, pathname) {
    const head = req.method === 'HEAD';
    const sendImage = (body, headers) => {
      res.writeHead(200, baseHeaders({ 'Cache-Control': 'no-store', ...headers }));
      res.end(body);
    };
    if (pathname === '/api/camera/snapshot') {
      if (head) return sendImage(undefined, { 'Content-Type': 'image/jpeg' });
      hub
        .snapshot()
        .then((frame) =>
          sendImage(frame.jpeg, {
            'Content-Type': 'image/jpeg',
            'X-Drawplate-Frame-At': new Date(frame.at).toISOString(),
          })
        )
        .catch((err) => cameraFailure(res, err));
    } else if (pathname === '/api/camera/stream') {
      if (head) return sendImage(undefined, { 'Content-Type': 'multipart/x-mixed-replace; boundary=drawplate' });
      for (const [name, value] of Object.entries(baseHeaders())) res.setHeader(name, value);
      hub.addViewer(req, res);
    } else if (pathname === '/api/camera/screen') {
      if (head) return sendImage(undefined, {});
      hub
        .screen()
        .then((shot) =>
          sendImage(shot.body, {
            'Content-Type': shot.contentType,
            ...(shot.mask === 'client' ? { 'X-Drawplate-Mask': 'client' } : {}),
          })
        )
        .catch((err) => cameraFailure(res, err));
    } else {
      sendJson(res, 404, { ok: false, error: 'Not found' });
    }
  }

  function handleRecorderRead(req, res, pathname) {
    if (pathname === '/api/recorder') {
      sendJson(res, 200, {
        ok: true,
        ...(demoMode ? { mode: 'RECORDED_DEMO' } : {}),
        armed: Boolean(recorder?.isArmed()),
        ...(recorder ? recorder.state() : demoData.recorder),
        runs: recorder ? recorder.listRuns() : [],
      });
      return;
    }
    const match = /^\/api\/recorder\/([^/]+)\/([^/]+)$/.exec(pathname);
    if (match && recorder) {
      const [, run, name] = match;
      if (name === 'index.json') {
        const manifest = recorder.readIndex(run);
        if (manifest) {
          sendJson(res, 200, manifest);
          return;
        }
      } else {
        const file = recorder.stillPath(run, name);
        let data = null;
        try {
          if (file) data = fs.readFileSync(file);
        } catch {
          // Unreadable counts as absent; it must not take the server down.
        }
        if (data) {
          res.writeHead(200, baseHeaders({ 'Content-Type': 'image/jpeg', 'Cache-Control': 'no-store' }));
          res.end(req.method === 'HEAD' ? undefined : data);
          return;
        }
      }
    }
    sendJson(res, 404, { ok: false, error: 'Not found' });
  }

  async function handleRecorderToggle(req, res) {
    try {
      const parsed = parseJson(await readBinaryBody(req, MAX_AUTH_BODY_BYTES));
      if (typeof parsed?.recording !== 'boolean') {
        sendJson(res, 400, { ok: false, error: 'Request body must be {"recording": true|false}.' });
        return;
      }
      if (parsed.recording && !recorder.arm()) {
        const { state } = recorder.state();
        sendJson(res, state === 'disk-low' ? 507 : 500, { ok: false, error: `Recorder not started: ${state}.` });
        return;
      }
      if (!parsed.recording) recorder.disarm();
      sendJson(res, 200, { ok: true, armed: recorder.isArmed(), ...recorder.state() });
    } catch (err) {
      sendError(res, err);
    }
  }

  /** `watched` means that a person is looking, which keeps polling fast. Devices never set it. */
  function currentStatusPayload({ watched = true } = {}) {
    if (demoMode) {
      const idx = Math.floor((Date.now() - bootTime) / 6000) % demoData.frames.length;
      const frame = demoData.frames[idx];
      return {
        mode: 'RECORDED_DEMO',
        observedAtIso: new Date().toISOString(),
        stale: false,
        printerModel: demoData.printerModel,
        nozzleConfig: demoData.nozzleConfig,
        jobName: demoData.jobName,
        totalLayers: demoData.totalLayers,
        frameIndex: idx,
        frameCount: demoData.frames.length,
        disclaimer: demoData.disclaimer,
        schema: demoData.schema,
        bays: demoData.bays,
        swaps: demoData.swaps,
        light: demoData.light,
        camera: demoData.camera,
        recorder: demoData.recorder,
        ...frame,
      };
    }
    if (watched) lastWatchedAt = Date.now();
    return {
      ...liveCache,
      ...(connecting ? { connecting: true, stale: true, note: 'Reading the U1 for the first time.' } : {}),
      ...(expired() ? { stale: true, connectionIssue: 'stale_reading', ...lastKnownBays() } : {}),
      camera: hub.state(), recorder: recorder.state(),
    };
  }

  /** The status for a read-only token: nothing about recordings, and no raw connection errors. */
  function scopedStatusPayload() {
    const { recorder: _recorder, ...status } = currentStatusPayload({ watched: false });
    if (status.mode === 'DISCONNECTED' && !status.connecting) status.note = 'Printer is not reachable. Never substitutes recorded data.';
    return status;
  }

  /** What the totem, badges, Home Assistant and event views are built from. */
  function deviceState() {
    return { status: currentStatusPayload({ watched: false }), sentinel: sentinel.status() };
  }

  function sendCacheable(req, res, contentType, body, cacheControl = 'no-cache') {
    const etag = etagOf(body);
    const headers = baseHeaders({
      ETag: etag,
      'Cache-Control': cacheControl,
      'X-Drawplate-Mode': demoMode ? 'RECORDED_DEMO' : liveCache.mode,
    });
    if (etagMatches(req.headers['if-none-match'], etag)) {
      res.writeHead(304, headers);
      res.end();
      return;
    }
    res.writeHead(200, { ...headers, 'Content-Type': contentType, 'Content-Length': String(Buffer.byteLength(body)) });
    res.end(body);
  }

  function handleDeviceView(req, res, url, pathname) {
    if (pathname === '/v1/printer/events') {
      handleEvents(req, res, url);
      return;
    }
    const { status, sentinel: watch } = deviceState();
    if (pathname === '/v1/integrations/homeassistant') {
      sendJson(res, 200, buildHomeAssistant(status, watch));
      return;
    }
    if (pathname === '/v1/printer/totem') {
      const format = url.searchParams.get('format') ?? 'json';
      if (format !== 'json' && format !== 'wled') {
        sendJson(res, 400, { ok: false, code: 'INVALID_PARAM', error: 'format must be json or wled.' });
        return;
      }
      const totem = buildTotem(status, watch);
      const body = JSON.stringify(format === 'wled' ? buildWled(totem) : totem);
      sendCacheable(req, res, 'application/json; charset=utf-8', body);
      return;
    }
    const kind = BADGE_PATH.exec(pathname)?.[1];
    if (!BADGE_KINDS.includes(kind)) {
      sendJson(res, 404, { ok: false, error: `Unknown badge. Use ${BADGE_KINDS.join(', ')}.` });
      return;
    }
    sendCacheable(req, res, 'image/svg+xml; charset=utf-8', buildBadge(kind, status, watch), 'no-cache, max-age=5');
  }

  function handleEvents(req, res, url) {
    const topics = parseTopics(url.searchParams.get('topics'));
    if (!topics) {
      sendJson(res, 400, { ok: false, code: 'INVALID_PARAM', error: `topics may list ${EVENT_TOPICS.join(', ')}.` });
      return;
    }
    const headers = baseHeaders({
      'Content-Type': 'text/event-stream; charset=utf-8',
      'Cache-Control': 'no-store',
      'X-Accel-Buffering': 'no',
      Connection: 'close',
    });
    if (req.method === 'HEAD') {
      res.writeHead(200, headers);
      res.end();
      return;
    }
    const peer = peerOf(req);
    const refusal = closing ? 'The server is shutting down.' : eventHub.refusal(peer);
    if (refusal) {
      sendJson(res, 503, { ok: false, code: 'EVENTS_FULL', error: refusal }, { 'Retry-After': '30' });
      return;
    }
    const rawId = String(req.headers['last-event-id'] ?? '');
    // Catches up with what the server already knows. It never asks the printer.
    publishEvents();
    res.writeHead(200, headers);
    eventHub.add(res, {
      peer,
      topics,
      lastEventId: /^\d{1,15}$/.test(rawId) ? Number(rawId) : null,
      greeting: demoMode ? 'RECORDED_DEMO' : 'LIVE',
    });
    // The demo has no polls to follow, so its frames advance on a timer while someone listens.
    if (demoMode && !demoTimer) {
      demoTimer = setInterval(() => {
        if (eventHub.clientCount() > 0) {
          publishEvents();
          return;
        }
        clearInterval(demoTimer);
        demoTimer = null;
      }, 1000);
      demoTimer.unref();
    }
  }

  /** Runs after every poll and every Sentinel change, whether or not anyone is listening. */
  function publishEvents() {
    if (closing) return;
    eventHub.observe();
    // Sentinel finishes a check or audit between polls, so look again as soon as it does.
    const work = sentinel.flush();
    if (work === sentinelWork) return;
    sentinelWork = work;
    work.then(publishEvents, publishEvents);
  }

  function topographyPayload() {
    if (demoMode) {
      const { source, activeMesh } = demoHardware();
      const { defaultMesh: full, ...active } = activeMesh;
      return {
        ok: true,
        mode: 'RECORDED_DEMO',
        stale: false,
        label: 'Real U1 13x13 hardware capture (demo mode)',
        source,
        fadeEndMm: full.fadeEnd,
        defaultMesh: full,
        activeMesh: active,
        // One capture cannot show when its adaptive mesh was probed.
        activeMeshFresh: false,
        safePeiBounds: U1_SAFE_PEI_BOUNDS,
      };
    }
    const { latest, fresh } = activeMeshForJob.state();
    const { defaultMesh: _full, ...active } = latest ?? {};
    return {
      ok: true,
      mode: liveCache.mode,
      stale: liveCache.stale || expired(),
      fadeEndMm: defaultMesh?.fadeEnd ?? 0,
      defaultMesh,
      activeMesh: latest ? active : null,
      activeMeshFresh: fresh && !liveCache.stale && !expired(),
      safePeiBounds: U1_SAFE_PEI_BOUNDS,
    };
  }

  function hardwareHealthPayload() {
    const demo = demoMode ? demoHardware() : null;
    const { corexy, dockSummary, heads, bays } = demo ? demo.payload : liveCache;
    const hint = deriveLivePolicyHint(bays);
    return {
      ok: true,
      mode: liveCache.mode,
      stale: liveCache.stale || expired(),
      ...(demo ? { label: 'Real U1 hardware capture (demo mode)', source: demo.source } : {}),
      corexy,
      dockSummary,
      heads,
      bays,
      moonrakerLatency: !demo && liveCache.mode === 'LIVE' ? moonrakerLatency.summary() : null,
      livePolicyHint: {
        nozzleMm: hint.nozzleMm ?? null,
        // An unloaded bay is shown as null, never as the stand-in the engine is given.
        polymers: hint.polymers?.map((p, i) => (hint.unloadedHeads?.includes(i + 1) ? null : p)) ?? null,
      },
    };
  }

  function hasPinAccess(req) {
    if (!pin) return true;
    const rawCookie = req.headers.cookie || '';
    for (const part of rawCookie.split(';')) {
      const eqIdx = part.indexOf('=');
      if (eqIdx === -1) continue;
      const k = part.slice(0, eqIdx).trim();
      const v = part.slice(eqIdx + 1).trim();
      if (k === 'drawplate_ro_auth' && safeEqual(v, validCookie)) return true;
    }
    return false;
  }

  function baseHeaders(extra = {}) {
    return {
      'X-Content-Type-Options': 'nosniff',
      'Referrer-Policy': 'no-referrer',
      'Cross-Origin-Resource-Policy': 'same-origin',
      'Content-Security-Policy': CSP_HEADER,
      ...extra,
    };
  }

  function sendJson(res, status, obj, extraHeaders = {}) {
    const buf = Buffer.from(JSON.stringify(obj, null, 2));
    res.writeHead(
      status,
      baseHeaders({
        'Content-Type': 'application/json; charset=utf-8',
        'Cache-Control': 'no-store',
        ...extraHeaders,
      })
    );
    res.end(buf);
  }

  /** The answer to a request that failed. Routes that name their errors pass the `code` for the rest. */
  function sendError(res, err, code) {
    sendJson(res, err?.statusCode || 400, {
      ok: false,
      ...(code ? { code: err?.code || code } : {}),
      error: messageOf(err),
    });
  }

  const workerPath = options.workerPath || WASM_WORKER_PATH;
  const mainWorker = createEngineRunner({ workerPath, timeoutMs: 30_000 });
  const sentinelWorker = createEngineRunner({ workerPath, timeoutMs: 60_000 });
  const runEngine = mainWorker.run;

  const sentinel = createSentinel({
    enabled: options.sentinel !== false,
    demo: demoMode,
    moonrakerBase,
    fetchImpl: printerGet,
    runEngine: sentinelWorker.run,
    ...options.sentinelOptions,
  });

  const eventHub = createEventHub({ getState: deviceState, ...options.eventOptions });
  let sentinelWork = null;
  let demoTimer = null;

  const orcaBridge = createOrcaBridge({
    enabled: options.orca !== false,
    demo: demoMode,
    runEngine,
    refreshLiveContext: () => pollMoonrakerOnce(),
    getLiveContext: () => {
      if (!u1Connected || liveCache.mode !== 'LIVE' || liveCache.stale || expired()) {
        return {
          // Connected with no usable reading is not the same as no U1 at all.
          u1Connected: u1Connected && !demoMode,
          bedMesh: null,
          nozzleMm: undefined,
          polymers: undefined,
          sentinelEnabled: false,
        };
      }
      const hint = deriveLivePolicyHint(liveCache.bays);
      return {
        u1Connected: !demoMode,
        linkSession,
        liveHeads: liveCache.eventTime == null ? null : liveHeadStates(liveCache.bays),
        bedMesh: meshForNextJob(),
        nozzleMm: hint.nozzleMm,
        polymers: hint.polymers,
        unloadedHeads: hint.unloadedHeads,
        sentinelEnabled: sentinel.status().enabled,
      };
    },
    ...options.orcaOptions,
  });

  function setU1Connected(next) {
    if (demoMode && next) {
      throw httpError(409, 'No live printer was configured at server startup.', 'DEMO_MODE');
    }
    const want = Boolean(next);
    if (want === u1Connected) return;
    u1Connected = want;
    connecting = want;
    linkSession += 1;
    // The next connection starts with its own config reading instead of sharing an old request.
    pollInFlight = null;
    lastSample = null;
    moonrakerLatency.clear();
    forgetMeshes();
    if (!want) {
      clearTimeout(pollTimer);
      pollTimer = null;
      pollAbort?.abort();
      hashAbort?.abort();
      forgetStagedFiles();
      hub?.disconnect();
      sentinel.setConnected(false);
      liveCache = {
        ...liveCache,
        ...lastKnownBays(),
        mode: 'DISCONNECTED',
        stale: true,
        state: 'disconnected',
        note: 'Disconnected by user. Snapmaker Orca has full access to your U1.',
        connectionIssue: undefined,
        // A choice, not a fault: nothing retries until the link is turned on again.
        disconnectedByUser: true,
      };
    } else {
      const { disconnectedByUser: _paused, ...kept } = liveCache;
      liveCache = kept;
      pollFailures = 0;
      hub?.reconnect();
      sentinel.setConnected(true);
      pollLoop();
    }
  }

  function currentLinkPayload() {
    const statusPayload = currentStatusPayload();
    return {
      ok: true,
      demoMode,
      u1HostConfigured: !demoMode,
      u1Connected,
      ...(statusPayload.connecting ? { connecting: true } : {}),
      mode: statusPayload.mode,
      stale: Boolean(statusPayload.stale),
      observedAtIso: statusPayload.observedAtIso,
      readingAgeMs: readingAgeMs(),
      connectionIssue: statusPayload.connectionIssue,
      state: statusPayload.state,
      jobName: statusPayload.jobName || '',
      layer: statusPayload.layer ?? null,
      totalLayers: statusPayload.totalLayers ?? null,
      bays: statusPayload.bays || [],
      bedMesh: statusPayload.stale ? null : meshForNextJob(),
      orca: orcaBridge.status(),
      sentinel: sentinel.status(),
    };
  }

  if (!demoMode) pollLoop();

  function isLoopbackHost(hostHeader) {
    if (!hostHeader || typeof hostHeader !== 'string') return false;
    const h = hostHeader.trim().toLowerCase();
    return (
      h === 'localhost' ||
      h.startsWith('localhost:') ||
      h === '127.0.0.1' ||
      h.startsWith('127.0.0.1:') ||
      h === '[::1]' ||
      h.startsWith('[::1]:')
    );
  }

  function isOriginAllowed(req) {
    const host = req.headers.host;
    if (!isLoopbackHost(host)) return false;
    const origin = req.headers.origin;
    if (!origin) return true;
    try {
      const parsed = new URL(origin);
      return parsed.host.toLowerCase() === host.toLowerCase();
    } catch {
      return false;
    }
  }

  function isAuthOriginAllowed(req) {
    const host = req.headers.host;
    if (LOOPBACK_HOSTS.has(bindHost) && !isLoopbackHost(host)) return false;
    const origin = req.headers.origin;
    if (!origin) return true;
    if (!host || typeof host !== 'string') return false;
    try {
      const parsed = new URL(origin);
      return parsed.host.toLowerCase() === host.trim().toLowerCase();
    } catch {
      return false;
    }
  }

  /** Refuses a misspelled option or choice, against the same list the OpenAPI schema publishes. */
  function checkQuery(url, route) {
    const known = OPENAPI_SPEC.paths[route].post.parameters;
    for (const [key, value] of url.searchParams) {
      const parameter = known.find((p) => p.name === key);
      if (!parameter) {
        throw httpError(400, `Unknown query parameter "${key}". Allowed: ${known.map((p) => p.name).join(', ')}.`);
      }
      const choices = parameter.schema.type === 'string' ? parameter.schema.enum : undefined;
      if (choices && value && !choices.includes(value)) throw httpError(400, `${key} must be one of ${choices.join(', ')}.`);
    }
  }

  function parseQueryVerifyOptions(url, route) {
    checkQuery(url, route);
    const preset = url.searchParams.get('preset') || undefined;
    const rawNozzle = url.searchParams.get('nozzle');
    let nozzleMm;
    if (rawNozzle) {
      const n = Number(rawNozzle);
      if (!Number.isFinite(n) || n <= 0) throw httpError(400, 'Invalid nozzle query parameter.');
      nozzleMm = n;
    }
    const rawPlate = url.searchParams.get('plate');
    let plate;
    if (rawPlate) {
      const p = Number(rawPlate);
      if (!Number.isInteger(p) || p < 1) throw httpError(400, 'Invalid plate query parameter (expected positive integer).');
      plate = p;
    }
    return {
      preset,
      nozzleMm,
      polymers: parsePolymersParam(url),
      plate,
      allowFullBed: parseFlagParam(url, 'allowFullBed'),
      allowHighSwaps: parseFlagParam(url, 'allowHighSwaps'),
    };
  }

  function parsePolymersParam(url) {
    const raw = url.searchParams.get('polymers');
    if (!raw) return undefined;
    const parts = raw.split(',').map((s) => s.trim());
    if (parts.length !== 4 || parts.some((p) => p.length === 0)) {
      throw httpError(400, 'polymers requires 4 non-empty comma-separated names.');
    }
    return parts;
  }

  function parseFlagParam(url, name) {
    const raw = url.searchParams.get(name);
    if (raw === null || raw === 'false' || raw === '0') return undefined;
    if (raw === 'true' || raw === '1') return true;
    throw httpError(400, `${name} must be true or false.`);
  }

  /** The PIN a login form or a JSON body carries, or null. */
  function suppliedPin(req, raw) {
    const supplied = contentTypeOf(req).includes('application/x-www-form-urlencoded')
      ? new URLSearchParams(raw.toString('utf8')).get('pin')
      : parseJson(raw)?.pin;
    return typeof supplied === 'string' ? supplied : null;
  }

  async function handleLogin(req, res) {
    const wait = lockoutSeconds(req);
    if (wait > 0) {
      sendLockout(res, wait);
      return;
    }
    let raw;
    try {
      raw = await readBinaryBody(req, MAX_AUTH_BODY_BYTES);
    } catch (err) {
      sendError(res, err.statusCode === 413 ? httpError(413, 'PIN payload too large.') : err);
      return;
    }
    const supplied = suppliedPin(req, raw);
    if (supplied === null) {
      sendJson(res, 400, { ok: false, error: 'Request body must include a string "pin" field.' });
      return;
    }
    // Requests sent side by side all passed the first check, so look again before comparing.
    const lockedFor = lockoutSeconds(req);
    if (lockedFor > 0) {
      sendLockout(res, lockedFor);
      return;
    }
    if (!safeEqual(supplied.trim(), pin)) {
      recordFailedAttempt(req);
      sendJson(res, 401, { ok: false, error: 'Invalid PIN.' });
      return;
    }
    failedAttempts.delete(peerOf(req));
    sendJson(res, 200, { ok: true }, { 'Set-Cookie': `drawplate_ro_auth=${validCookie}; HttpOnly; SameSite=Strict; Path=/` });
  }

  /** A computed file or picture. It is never cached. */
  function sendFile(res, contentType, body, headers) {
    res.writeHead(200, baseHeaders({ 'Content-Type': contentType, 'Cache-Control': 'no-store', ...headers }));
    res.end(body);
  }

  /** The stateless engine routes. The body was read for this one job, so it is moved to the engine. */
  async function handleEngineRoute(req, res, url, pathname) {
    const engineOptions = { disposable: true, signal: clientGone(res) };
    const body = await readBinaryBody(req, pathname === '/v1/convert' ? MAX_3MF_BODY_BYTES : MAX_GCODE_BODY_BYTES);
    if (pathname === '/v1/convert') {
      await convertRoute(res, url, body, engineOptions);
      return;
    }
    if (body.length === 0) throw httpError(400, 'Empty G-code request body.');
    const payload = { bytes: body, ...parseQueryVerifyOptions(url, pathname) };
    if (pathname === '/v1/patch') await patchRoute(res, url, payload, engineOptions);
    else await verifyRoute(res, url, payload, engineOptions);
  }

  async function verifyRoute(res, url, payload, engineOptions) {
    const { result, elapsedMs } = await runEngine('verify', payload, engineOptions);
    const expectId = url.searchParams.get('expect');
    sendJson(res, 200, {
      receipt: result.receipt,
      report: result.report,
      ...plateScope(result),
      elapsedMs: Number(elapsedMs.toFixed(2)),
      ...(expectId ? { matched: result.receipt?.receiptId === expectId.trim() } : {}),
    });
  }

  async function patchRoute(res, url, payload, engineOptions) {
    const { result, elapsedMs } = await runEngine('patch', payload, engineOptions);
    if (url.searchParams.get('emit') !== 'gcode') {
      sendJson(res, 200, {
        changed: result.changed,
        changes: result.changes,
        afterReceipt: result.afterReceipt,
        afterReport: result.afterReport,
        ...plateScope(result),
        note: result.note,
        // Present only when the result does not pass: why there is no fixed file.
        notFixed: result.notFixed,
        elapsedMs: Number(elapsedMs.toFixed(2)),
      });
      return;
    }
    // `curl -o fixed.gcode` must never leave behind a file that was not fixed.
    if (result.notFixed) {
      sendJson(res, 422, {
        ok: false,
        code: result.afterReport?.verdict === 'INCOMPLETE' ? 'NOT_CHECKED' : 'NOT_FIXED',
        error: result.notFixed,
        changed: result.changed,
        changes: result.changes,
        verdict: result.afterReport?.verdict,
        ...plateScope(result),
      });
      return;
    }
    sendFile(res, 'text/plain; charset=utf-8', result.patchedGcode, {
      'X-Drawplate-Receipt-Id': result.afterReceipt?.receiptId || '',
      'X-Drawplate-Verdict': result.afterReport?.verdict || '',
      'X-Drawplate-Changed': String(result.changed),
      ...plateHeaders(result),
    });
  }

  async function convertRoute(res, url, body, engineOptions) {
    checkQuery(url, '/v1/convert');
    const useShowcase = body.length === 0 && url.searchParams.get('sample') === 'nozzle-caddy';
    if (body.length === 0 && !useShowcase) throw httpError(400, 'Empty .3mf body (or pass ?sample=nozzle-caddy).');
    const number = (name, isValid, problem) => {
      const raw = url.searchParams.get(name);
      const value = raw ? Number(raw) : undefined;
      if (value !== undefined && !isValid(value)) throw httpError(400, problem);
      return value;
    };
    const positive = (n) => Number.isFinite(n) && n > 0;
    // Left out, the project keeps the nozzle it was saved for.
    const nozzleMm = number('nozzle', positive, 'Invalid nozzle query parameter.');
    const targetHead = number('head', (n) => Number.isInteger(n) && n >= 1 && n <= 4, 'Invalid head query parameter (expected 1..4).');
    const unitScale = number('scale', positive, 'Invalid scale query parameter.');
    const emit = url.searchParams.get('emit') || 'json';
    const { result, elapsedMs } = await runEngine(
      'convert',
      {
        bytes: useShowcase ? null : body,
        useShowcase,
        nozzleMm,
        targetHead,
        unitScale,
        preserveSourceLoadout: parseFlagParam(url, 'preserveSource'),
        promoteZeroScarSupport: parseFlagParam(url, 'zeroScar'),
        enableSupports: parseFlagParam(url, 'enableSupports'),
        polymers: parsePolymersParam(url),
        renderXray: emit !== '3mf',
      },
      engineOptions
    );
    const headers = { ...nozzleHeaders(result.nozzle), ...fitHeaders(result.report) };
    if (emit === '3mf') {
      sendFile(res, 'model/3mf', result.output3mf, headers);
    } else if (emit === 'xray') {
      if (!result.xrayPng) throw httpError(422, 'X-ray PNG was not produced for this archive.');
      sendFile(res, 'image/png', result.xrayPng, headers);
    } else {
      sendJson(res, 200, {
        report: result.report,
        nozzle: result.nozzle,
        output3mfBytes: result.output3mf ? result.output3mf.length : 0,
        xrayPngBytes: result.xrayPng ? result.xrayPng.length : 0,
        elapsedMs: Number(elapsedMs.toFixed(2)),
      });
    }
  }

  /** The on/off fields each settings route takes, and the code for anything else. */
  const TOGGLE_ROUTES = {
    '/v1/orca/config': { fields: ['enabled', 'sentinelEnabled'], code: 'INVALID_CONFIG' },
    '/v1/link': { fields: ['u1Connected', 'sentinelEnabled', 'orcaEnabled'], code: 'INVALID_LINK_CONFIG' },
  };

  async function handleToggles(req, res, pathname) {
    const parsed = parseJson(await readBinaryBody(req, MAX_AUTH_BODY_BYTES));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw httpError(400, 'Expected a JSON object.', 'INVALID_JSON');
    }
    const keys = Object.keys(parsed);
    if (keys.length === 0) throw httpError(400, 'Provide at least one toggle field.', 'EMPTY_CONFIG');
    const { fields, code } = TOGGLE_ROUTES[pathname];
    if (keys.some((k) => !fields.includes(k) || typeof parsed[k] !== 'boolean')) {
      throw httpError(400, `Allowed boolean fields: ${fields.join(', ')}.`, code);
    }
    if ('u1Connected' in parsed) setU1Connected(parsed.u1Connected);
    // Orca goes first on its own route and last on the link route, as each always has.
    if ('enabled' in parsed) orcaBridge.setEnabled(parsed.enabled);
    if ('sentinelEnabled' in parsed) sentinel.setEnabled(parsed.sentinelEnabled);
    if ('orcaEnabled' in parsed) orcaBridge.setEnabled(parsed.orcaEnabled);
    publishEvents();
    sendJson(res, 200, pathname === '/v1/link' ? currentLinkPayload() : orcaBridge.status());
  }

  /** Reads the running job's file again (GET only) and checks it again. */
  async function handleSentinelRetry(req, res) {
    await readBinaryBody(req, MAX_AUTH_BODY_BYTES);
    await sentinel.retry({ bedMesh: activeMeshForJob.state().certified, bays: liveCache.bays });
    publishEvents();
    sendJson(res, 200, currentLinkPayload());
  }

  async function handleOrcaJob(req, res, url, pathname) {
    // A browser that goes away has cancelled the handoff or the slice.
    const signal = clientGone(res);
    const body = await readBinaryBody(req, MAX_3MF_BODY_BYTES);
    if (pathname === '/v1/orca/open') {
      const name = url.searchParams.get('name') || 'drawplate-project.3mf';
      // `ref` names a file this server just checked, so it is not uploaded again.
      const ref = url.searchParams.get('ref');
      sendJson(res, 200, await orcaBridge.open({ bytes: body, ref, name, signal }));
      return;
    }
    const refuse = (message) => {
      throw httpError(400, message, 'INVALID_PARAM');
    };
    const rawAutoPatch = url.searchParams.get('autoPatch');
    if (rawAutoPatch !== null && rawAutoPatch !== '0' && rawAutoPatch !== '1') refuse('autoPatch must be 0 or 1.');
    const rawNozzle = url.searchParams.get('nozzle');
    const nozzleMm = rawNozzle ? Number(rawNozzle) : null;
    if (rawNozzle && nozzleMm !== 0.4 && nozzleMm !== 0.6) refuse('nozzle must be 0.4 or 0.6.');
    const rawPolymers = url.searchParams.get('polymers');
    const polymers = rawPolymers ? rawPolymers.split(',').map((s) => s.trim()) : null;
    if (polymers && (polymers.length !== 4 || polymers.some((p) => !p))) refuse('polymers must be 4 comma-separated names.');
    const inferredMaterials = url.searchParams.get('inferredMaterials');
    if (inferredMaterials !== null && (!polymers || !['live', 'archive'].includes(inferredMaterials))) {
      refuse('Name the four filaments and choose live or archive as their source.');
    }
    const out = await orcaBridge.sliceVerify({
      bytes: body,
      autoPatch: rawAutoPatch === '1',
      nozzleMm,
      polymers,
      inferredMaterials: inferredMaterials ?? undefined,
      signal,
    });
    sendJson(res, 200, out);
  }

  const server = http.createServer((req, res) => {
    let url;
    let pathname;
    try {
      url = new URL(req.url || '/', 'http://127.0.0.1');
      pathname = decodeURIComponent(url.pathname);
    } catch {
      sendJson(res, 400, { ok: false, error: 'Malformed request URI.' });
      return;
    }

    // Query strings end up in logs and browser history, so a token there is refused outright.
    if (/^\/(v1|api)\//.test(pathname) && ['token', 'access_token', 'ro_token'].some((key) => url.searchParams.has(key))) {
      sendJson(res, 401, {
        ok: false,
        code: 'TOKEN_IN_QUERY',
        error: 'Send the token as "Authorization: Bearer <token>", never in the URL.',
      });
      return;
    }

    // A request that presents a token gets the token's scope and nothing more, whatever else it sends.
    const bearer = roToken ? bearerCredential(req) : null;
    if (bearer !== null) {
      if (!pin && !isLoopbackHost(req.headers.host)) {
        sendJson(res, 403, { ok: false, error: 'Forbidden Host header.' });
        return;
      }
      const wait = lockoutSeconds(req);
      if (wait > 0) {
        sendLockout(res, wait);
        return;
      }
      if (!safeEqual(bearer, roToken)) {
        recordFailedAttempt(req);
        sendJson(
          res,
          401,
          { ok: false, code: 'INVALID_TOKEN', error: 'Invalid Bearer token.' },
          { 'WWW-Authenticate': 'Bearer error="invalid_token"' }
        );
        return;
      }
      const reading = req.method === 'GET' || req.method === 'HEAD';
      if (!reading || !(isTelemetryReadRoute(pathname) || PUBLIC_ROUTES.has(pathname))) {
        sendJson(res, 403, {
          ok: false,
          code: 'INSUFFICIENT_SCOPE',
          error: 'This token only grants telemetry:read.',
        });
        return;
      }
    }
    // A token that got this far is valid and on a route it may read.
    const isAuthorized = () => bearer !== null || hasPinAccess(req);
    /** Answers a request that may not come in, and says whether it did. */
    const refused = (error = 'PIN authentication required') => {
      if (isAuthorized()) return false;
      sendJson(res, 401, { ok: false, error });
      return true;
    };

    // Strictly enforce read-only surface: ONLY GET/HEAD, plus POST /auth when PIN is enabled
    if (req.method === 'POST' && pathname === '/auth' && pin) {
      if (!isAuthOriginAllowed(req)) {
        sendJson(res, 403, { ok: false, error: 'Cross-origin login requests are forbidden.' });
        return;
      }
      handleLogin(req, res);
      return;
    }

    // Stateless local Flight-Check Engine POST routes (never touch printer or filesystem paths)
    if (req.method === 'POST' && (pathname === '/v1/verify' || pathname === '/v1/patch' || pathname === '/v1/convert')) {
      if (!isOriginAllowed(req)) {
        sendJson(res, 403, { ok: false, error: 'Cross-origin POST requests are forbidden.' });
        return;
      }
      if (refused()) return;
      const ct = contentTypeOf(req) || 'application/octet-stream';
      const allowedCt =
        ct.includes('application/octet-stream') ||
        (pathname !== '/v1/convert' && ct.includes('text/plain'));
      if (!allowedCt) {
        sendJson(res, 415, {
          ok: false,
          error: 'Send raw bytes as application/octet-stream (or text/plain for G-code).',
        });
        return;
      }
      handleEngineRoute(req, res, url, pathname).catch((err) => sendError(res, err));
      return;
    }

    // Writes to the local disk, so it needs a loopback peer, not just a loopback Host header.
    if (req.method === 'POST' && pathname === '/v1/recorder') {
      if (!isLoopbackAddress(req.socket?.remoteAddress) || !isOriginAllowed(req)) {
        sendJson(res, 403, { ok: false, error: 'Recording can only be switched from this computer.' });
      } else if (refused()) {
        return;
      } else if (!recorder) {
        sendJson(res, 409, { ok: false, error: 'Recording needs a live printer.' });
      } else if (!contentTypeOf(req).startsWith('application/json')) {
        sendJson(res, 415, { ok: false, error: 'Send application/json.' });
      } else {
        handleRecorderToggle(req, res);
      }
      return;
    }

    // Local AirPods link, Orca Bridge, and Sentinel configuration routes (loopback peer + Origin + PIN)
    if (
      req.method === 'POST' &&
      (pathname === '/v1/link' ||
        pathname === '/v1/orca/config' ||
        pathname === '/v1/orca/open' ||
        pathname === '/v1/orca/slice-verify' ||
        pathname === '/v1/sentinel/retry')
    ) {
      if (!isLoopbackAddress(req.socket?.remoteAddress) || !isOriginAllowed(req)) {
        sendJson(res, 403, { ok: false, code: 'FORBIDDEN_ORIGIN', error: 'Local bridge actions are only allowed from this computer.' });
        return;
      }
      if (!isAuthorized()) {
        sendJson(res, 401, { ok: false, code: 'AUTH_REQUIRED', error: 'PIN authentication required' });
        return;
      }
      const ct = contentTypeOf(req);
      if (!pathname.startsWith('/v1/orca/') || pathname === '/v1/orca/config') {
        if (!ct.startsWith('application/json')) {
          sendJson(res, 415, { ok: false, code: 'UNSUPPORTED_MEDIA_TYPE', error: 'Send application/json.' });
          return;
        }
        const work = pathname === '/v1/sentinel/retry' ? handleSentinelRetry(req, res) : handleToggles(req, res, pathname);
        work.catch((err) => sendError(res, err, 'REQUEST_FAILED'));
        return;
      }

      if (!ct.includes('application/octet-stream')) {
        sendJson(res, 415, {
          ok: false,
          code: 'UNSUPPORTED_MEDIA_TYPE',
          error: 'Send raw .3mf bytes as application/octet-stream.',
        });
        return;
      }
      handleOrcaJob(req, res, url, pathname).catch((err) => sendError(res, err, 'ORCA_ERROR'));
      return;
    }

    if (req.method !== 'GET' && req.method !== 'HEAD') {
      sendJson(res, 405, {
        ok: false,
        error: 'Read-only printer server: mutating requests are strictly forbidden.',
      });
      return;
    }

    // DNS-rebinding guard: without a PIN the server is loopback-only.
    if (!pin && !isLoopbackHost(req.headers.host)) {
      sendJson(res, 403, { ok: false, error: 'Forbidden Host header.' });
      return;
    }

    if (pathname === '/v1/openapi.json') {
      sendJson(res, 200, OPENAPI_SPEC);
      return;
    }

    if (pathname === '/api/health' || pathname === '/v1/health') {
      sendJson(res, 200, {
        ok: true,
        service: 'drawplate-cockpit',
        apiVersion: '1',
        readOnlyPrinter: true,
        readOnly: true,
        mode: demoMode ? 'RECORDED_DEMO' : liveCache.mode,
        authRequired: Boolean(pin),
        roAuth: Boolean(roToken),
        eventsSchema: EVENTS_SCHEMA,
      });
      return;
    }

    if (pathname === '/api/status' || pathname === '/v1/printer/status') {
      if (refused()) return;
      const age = readingAgeMs();
      if (age !== null) res.setHeader('X-Drawplate-Reading-Age-Ms', age);
      sendJson(res, 200, bearer !== null ? scopedStatusPayload() : currentStatusPayload());
      return;
    }

    const isDeviceView =
      pathname === '/v1/printer/totem' ||
      pathname === '/v1/printer/events' ||
      pathname === '/v1/integrations/homeassistant' ||
      BADGE_PATH.test(pathname);
    const isStagedFiles =
      pathname === '/api/u1/files' || pathname === '/api/u1/files/verify' || STAGED_VERIFY_PATH.test(pathname);
    if (isDeviceView || isStagedFiles) {
      if (refused('PIN or Bearer authentication required')) return;
      if (isDeviceView) handleDeviceView(req, res, url, pathname);
      else handleStagedFiles(req, res, url, pathname);
      return;
    }

    if (pathname === '/api/u1/topography' || pathname === '/api/u1/hardware-health') {
      if (refused()) return;
      let payload;
      try {
        payload = pathname === '/api/u1/topography' ? topographyPayload() : hardwareHealthPayload();
      } catch {
        sendJson(res, 503, { ok: false, error: 'The recorded U1 hardware capture is not available in this install.' });
        return;
      }
      sendJson(res, 200, payload);
      return;
    }

    const isCamera = pathname.startsWith('/api/camera/');
    const isRecorder = pathname === '/api/recorder' || pathname.startsWith('/api/recorder/');
    if (isCamera || isRecorder || pathname === '/api/job/sha256') {
      if (demoMode && !isRecorder) {
        sendJson(res, 404, { ok: false, error: 'Not available in demo mode.' });
        return;
      }
      if (refused()) return;
      if (isCamera) handleCamera(req, res, pathname);
      else if (isRecorder) handleRecorderRead(req, res, pathname);
      else if (req.method === 'HEAD') sendJson(res, 405, { ok: false, error: 'Use GET.' });
      else {
        hashInFlight ||= hashActiveJob().finally(() => {
          hashInFlight = null;
        });
        hashInFlight
          .then((result) => sendJson(res, 200, result))
          .catch((err) => sendJson(res, err.statusCode || 502, { ok: false, error: err.message }));
      }
      return;
    }

    if (pathname === '/v1/link') {
      if (refused()) return;
      sendJson(res, 200, currentLinkPayload());
      return;
    }

    if (pathname === '/v1/orca/status') {
      if (refused()) return;
      sendJson(res, 200, orcaBridge.status());
      return;
    }

    if (pathname === '/v1/sentinel/status') {
      if (refused()) return;
      sendJson(res, 200, { ok: true, ...sentinel.status() });
      return;
    }

    if (pathname === '/v1/sentinel/receipt') {
      if (refused()) return;
      const r = sentinel.receipt();
      sendJson(res, r.status, r.body);
      return;
    }

    if (pathname === '/v1/proofs') {
      if (refused()) return;
      runEngine('proofs')
        .then(({ result, elapsedMs }) => {
          sendJson(res, 200, { ...result, elapsedMs: Number(elapsedMs.toFixed(2)) });
        })
        .catch((err) => {
          sendJson(res, 500, { ok: false, error: err instanceof Error ? err.message : String(err) });
        });
      return;
    }

    // Keep the local browser worker, SDK and cockpit engine on the same build.
    const engineAsset = ['/pkg/drawplate_wasm.js', '/pkg/drawplate_wasm_bg.wasm'].includes(pathname);
    const localScript = ['/worker.js', '/sdk/drawplate.js'].includes(pathname)
      && WEB_ROOT !== WEB_DIST_ROOT;
    const activeWebRoot = engineAsset ? engineDirectory()
      : localScript ? path.join(REPO_ROOT, 'web', 'public') : WEB_ROOT;
    const isAppRoute = ['/', '/app', '/app/', '/developers', '/developers/', '/watch', '/watch/'].includes(pathname);
    const relPath = engineAsset ? path.basename(pathname) : isAppRoute ? 'index.html' : pathname.replace(/^\/+/, '');
    const resolved = path.resolve(activeWebRoot, relPath);
    const inWebRoot = resolved === activeWebRoot || resolved.startsWith(activeWebRoot + path.sep);
    let stat = null;
    if (inWebRoot) {
      try {
        stat = fs.statSync(resolved);
      } catch {
        stat = null;
      }
    }
    if (!stat || !stat.isFile()) {
      sendJson(res, 404, { ok: false, error: 'Not found' });
      return;
    }
    const ext = path.extname(resolved).toLowerCase();
    const mime = LICENSE_FILES.includes(pathname) ? MIME_TYPES['.md'] : MIME_TYPES[ext] || 'application/octet-stream';
    const cacheHeader =
      ext === '.woff2' || pathname.startsWith('/assets/') ? 'public, max-age=3600' : 'no-cache';
    const rangeHeader = req.headers.range;
    if (req.method === 'GET' && !req.headers['if-range'] && rangeHeader && /^bytes=\d*-\d*$/i.test(rangeHeader) && stat.size > 0) {
      const [rawStart, rawEnd] = rangeHeader.replace(/^bytes=/i, '').split('-');
      let start = -1;
      let end = -1;
      if (rawStart === '' && rawEnd !== '') {
        const suffix = Number(rawEnd);
        if (Number.isInteger(suffix) && suffix > 0) {
          start = Math.max(0, stat.size - suffix);
          end = stat.size - 1;
        }
      } else if (rawStart !== '') {
        start = Number(rawStart);
        end = rawEnd !== '' ? Math.min(Number(rawEnd), stat.size - 1) : stat.size - 1;
      }
      if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 || start >= stat.size || start > end) {
        res.writeHead(416, baseHeaders({ 'Content-Range': `bytes */${stat.size}` }));
        res.end();
        return;
      }
      const chunkLength = end - start + 1;
      res.writeHead(
        206,
        baseHeaders({
          'Content-Type': mime,
          'Content-Length': String(chunkLength),
          'Content-Range': `bytes ${start}-${end}/${stat.size}`,
          'Accept-Ranges': 'bytes',
          'Cache-Control': cacheHeader,
        })
      );
      if (req.method === 'HEAD') {
        res.end();
        return;
      }
      const stream = fs.createReadStream(resolved, { start, end });
      res.on('close', () => stream.destroy());
      stream.on('error', () => res.destroy());
      stream.pipe(res);
      return;
    }
    res.writeHead(
      200,
      baseHeaders({
        'Content-Type': mime,
        'Content-Length': String(stat.size),
        'Accept-Ranges': 'bytes',
        'Cache-Control': cacheHeader,
      })
    );
    if (req.method === 'HEAD') {
      res.end();
      return;
    }
    const stream = fs.createReadStream(resolved);
    res.on('close', () => stream.destroy());
    stream.on('error', () => res.destroy());
    stream.pipe(res);
  });

  server.pollMoonrakerOnce = pollMoonrakerOnce;
  server.cameraHub = hub;
  server.recorder = recorder;
  server.orcaBridge = orcaBridge;
  server.sentinel = sentinel;

  const closeHttp = server.close.bind(server);
  server.close = (callback) => {
    closing = true;
    clearTimeout(pollTimer);
    pollAbort?.abort();
    hashAbort?.abort();
    forgetStagedFiles();
    clearInterval(demoTimer);
    eventHub.close();
    const orcaStopped = orcaBridge.close();
    sentinel.close();
    const flushed = recorder ? recorder.close() : Promise.resolve();
    hub?.stop();
    // Anything still open after the viewers are gone must not hold up shutdown.
    const force = setTimeout(() => server.closeAllConnections(), 1000);
    force.unref();
    closeHttp((err) => {
      clearTimeout(force);
      Promise.all([flushed, orcaStopped]).then(() => callback?.(err));
    });
    return server;
  };

  server.on('close', () => {
    mainWorker.terminate();
    sentinelWorker.terminate();
  });
  return server;
}

/** Why the server could not start listening, and what to try. */
function listenProblem(err, { host, port }) {
  const otherPort = port < 65535 ? port + 1 : port - 1;
  if (err.code === 'EADDRINUSE') {
    return `Port ${port} is already in use on ${host}. Close the other program, or add --port ${otherPort}.`;
  }
  if (err.code === 'EACCES') return `This account may not use port ${port}. Pick one above 1023, such as --port 7894.`;
  if (err.code === 'EADDRNOTAVAIL' || err.code === 'ENOTFOUND') {
    return `This computer has no address "${host}". Leave --host out to use 127.0.0.1.`;
  }
  return `The cockpit could not start: ${err.message}`;
}

/** A mistake a person can make ends with a sentence, not a stack trace. */
function stop(message) {
  console.error(message);
  process.exit(1);
}

/** True when this file is the program Node was asked to run, by its own path or through a symlink. */
function startedDirectly() {
  try {
    return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false; // No script path, or one that is not a file: something else is importing this.
  }
}

if (startedDirectly()) {
  let opts;
  let srv;
  try {
    opts = parseArgs(process.argv.slice(2));
    const unbuilt = missingBuild();
    if (unbuilt) stop(unbuilt);
    srv = createCockpitServer(opts);
  } catch (err) {
    stop(err.message);
  }
  srv.once('error', (err) => stop(listenProblem(err, opts)));
  srv.listen(opts.port, opts.host, () => {
    console.log('Drawplate for Snapmaker U1: Read-Only Cockpit & WASM Workbench');
    console.log(
      `  Mode: ${opts.demo ? 'RECORDED_DEMO (no printer connection)' : `LIVE read-only (${opts.printer}:${opts.moonrakerPort})`}`
    );
    console.log(
      `  Auth: ${opts.pin ? 'PIN protected (HttpOnly cookie)' : 'Localhost open (pass --pin to require auth)'}`
    );
    if (opts.roToken) console.log('  Devices: read-only telemetry with "Authorization: Bearer <token>"');
    const urls = listenUrls(opts.host, opts.port);
    console.log(`  Open: ${urls.primary}`);
    if (opts.host === '0.0.0.0' || opts.host === '::') {
      if (urls.lan.length > 0) {
        for (const url of urls.lan) console.log(`  On your phone: ${url}`);
      } else {
        console.log(`  On your phone: http://<this-computer-LAN-IP>:${opts.port}/watch`);
      }
    }
  });
  // Flush the recorder and release the camera before exiting.
  for (const signal of ['SIGINT', 'SIGTERM']) {
    process.once(signal, () => {
      setTimeout(() => process.exit(0), 3000).unref();
      srv.close(() => process.exit(0));
    });
  }
}
