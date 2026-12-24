// Safari-safe module Web Worker for Drawplate for Snapmaker U1.
// Attaches `self.onmessage` synchronously before dynamically loading the WASM module
// so early messages are never dropped on Safari or Firefox.

const WASM_CACHE_KEY = '0.1.0-v14';
let wasmModPromise = null;

// The page may compile the engine while this worker is still starting, see earlyWorker.ts. It says so
// with its first request, and the module follows. An empty hand means this worker fetches its own.
let following, deliver;

// One preview in this worker only. Exact bytes and the actual options passed
// to WASM are both required. No filenames, identity shortcuts or disk cache.
const PREVIEW_LIMIT = 32 * 1024 * 1024;
let lastPreview;
// A trap can leave a binding borrowed. A second exception while releasing it
// must not turn an engine failure into an ordinary "bad file" response.
function withHandle(handle, read) {
  let result;
  try {
    result = read();
  } catch (err) {
    try { handle.free(); } catch { /* Keep the original error. */ }
    throw err;
  }
  handle.free();
  return result;
}

function sameBytes(a, b) {
  if (a.byteLength !== b.byteLength) return false;
  let i = 0;
  if (a.byteOffset % 4 === 0 && b.byteOffset % 4 === 0) {
    const words = Math.floor(a.byteLength / 4);
    const x = new Uint32Array(a.buffer, a.byteOffset, words);
    const y = new Uint32Array(b.buffer, b.byteOffset, words);
    for (let k = 0; k < words; k++) if (x[k] !== y[k]) return false;
    i = words * 4;
  }
  for (; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

function preview(wasm, bytes, options) {
  if (!(bytes.buffer instanceof ArrayBuffer)) throw new Error('Choose a local copy of the file.');
  if (lastPreview?.options === options && sameBytes(bytes, lastPreview.bytes)) {
    const { meta, receipt, segments } = lastPreview;
    // The client receives transfer ownership. Never let it detach our retained buffer.
    return { meta: JSON.parse(meta), receipt: JSON.parse(receipt), segmentsBuffer: segments.slice(0) };
  }
  lastPreview = undefined;
  const handle = wasm.extract_gcode_preview_bytes(bytes, options);
  return withHandle(handle, () => {
    const meta = handle.metadataJson();
    const receipt = handle.receiptJson();
    const segments = handle.takeSegments();
    const result = { meta: JSON.parse(meta), receipt: JSON.parse(receipt), segmentsBuffer: segments.buffer };
    const cost = bytes.byteLength + segments.buffer.byteLength + 2 * (options.length + meta.length + receipt.length);
    if (cost <= PREVIEW_LIMIT) {
      lastPreview = {
        bytes: bytes.byteLength === bytes.buffer.byteLength ? bytes : new Uint8Array(bytes),
        options, meta, receipt, segments: segments.buffer.slice(0),
      };
    }
    return result;
  });
}

async function getWasm() {
  if (!wasmModPromise) {
    const load = (async () => {
      const wasmUrl = new URL(`./pkg/drawplate_wasm_bg.wasm?v=${WASM_CACHE_KEY}`, import.meta.url);
      // Both parts at once. The bindings await the binary, and report it if it fails.
      const own = () => (wasmUrl instanceof URL ? fetch(wasmUrl) : wasmUrl);
      const binary = following ? following.then((module) => module ?? own()) : own();
      // Only the first load counts on the page. A second try does it all here.
      following = undefined;
      if (binary instanceof Promise) binary.catch(() => {});
      const mod = await import(`./pkg/drawplate_wasm.js?v=${WASM_CACHE_KEY}`);
      await mod.default({ module_or_path: binary });
      return mod;
    })();
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('The file checker took too long to load.')), 30_000);
    });
    wasmModPromise = Promise.race([load, timeout]).finally(() => clearTimeout(timer)).catch((err) => {
      wasmModPromise = null;
      throw err;
    });
  }
  return wasmModPromise;
}

/** The same short ID as `contentId` in setupStore.ts, worked out here so a page never has to. */
function contentId(bytes) {
  let hash = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) hash = Math.imul(hash ^ bytes[i], 0x01000193);
  return (hash >>> 0).toString(16).padStart(8, '0').slice(0, 6);
}

/**
 * SHA-256 in hex. A page opened over plain HTTP on a home network has no `crypto.subtle`, so the
 * same sum is also written out here.
 */
async function sha256Hex(bytes) {
  const hex = (digest) => Array.from(digest, (byte) => byte.toString(16).padStart(2, '0')).join('');
  if (globalThis.crypto?.subtle) return hex(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)));
  // The round constants are the first 32 bits of the cube roots of the first 64 primes, and the
  // start values those of the square roots of the first 8.
  const primes = [];
  for (let n = 2; primes.length < 64; n++) if (primes.every((p) => n % p)) primes.push(n);
  const fraction = (root) => ((root - Math.floor(root)) * 0x100000000) | 0;
  const k = Int32Array.from(primes, (p) => fraction(Math.cbrt(p)));
  const state = Int32Array.from(primes.slice(0, 8), (p) => fraction(Math.sqrt(p)));
  const w = new Int32Array(64);
  const rotate = (x, n) => (x >>> n) | (x << (32 - n));
  const fold = (data, blocks) => {
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    for (let block = 0; block < blocks; block++) {
      for (let i = 0; i < 16; i++) w[i] = view.getInt32(block * 64 + i * 4);
      for (let i = 16; i < 64; i++) {
        const s0 = rotate(w[i - 15], 7) ^ rotate(w[i - 15], 18) ^ (w[i - 15] >>> 3);
        const s1 = rotate(w[i - 2], 17) ^ rotate(w[i - 2], 19) ^ (w[i - 2] >>> 10);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
      }
      let [a, b, c, d, e, f, g, h] = state;
      for (let i = 0; i < 64; i++) {
        const t1 = (h + (rotate(e, 6) ^ rotate(e, 11) ^ rotate(e, 25)) + ((e & f) ^ (~e & g)) + k[i] + w[i]) | 0;
        const t2 = ((rotate(a, 2) ^ rotate(a, 13) ^ rotate(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) | 0;
        [h, g, f, e, d, c, b, a] = [g, f, e, (d + t1) | 0, c, b, a, (t1 + t2) | 0];
      }
      [a, b, c, d, e, f, g, h].forEach((value, i) => (state[i] += value));
    }
  };
  const whole = Math.floor(bytes.length / 64);
  fold(bytes, whole);
  const rest = bytes.subarray(whole * 64);
  const tail = new Uint8Array(rest.length < 56 ? 64 : 128);
  tail.set(rest);
  tail[rest.length] = 0x80;
  const end = new DataView(tail.buffer);
  end.setUint32(tail.length - 8, Math.floor(bytes.length / 0x20000000));
  end.setUint32(tail.length - 4, (bytes.length << 3) >>> 0);
  fold(tail, tail.length / 64);
  const digest = new DataView(new ArrayBuffer(32));
  state.forEach((word, i) => digest.setInt32(i * 4, word));
  return hex(new Uint8Array(digest.buffer));
}

/** Checks a person may wave through. Only a real `true` counts. */
const allowances = (payload) => ({
  inferredMaterials: payload.inferredMaterials,
  sourceArchive: payload.sourceArchive,
  allowFullBed: payload.allowFullBed === true || undefined,
  allowHighSwaps: payload.allowHighSwaps === true || undefined,
});

/** Left out or null means the default plate. A 0 is a mistake, never "left out". */
function plateOption(plate) {
  if (plate !== undefined && plate !== null && !(Number.isInteger(plate) && plate > 0)) {
    throw new Error(`Invalid plate ${String(plate)}. Plate numbers are whole numbers starting at 1.`);
  }
  return plate ?? undefined;
}

/** The settings of a preview, written the same way each time, because they are half of its cache key. */
const previewOptions = (payload, plate) => JSON.stringify({
  plate,
  preset: payload.preset || undefined,
  nozzleMm: payload.nozzleMm || undefined,
  polymers: payload.polymers || undefined,
  ...allowances(payload),
});

self.onmessage = async (event) => {
  const { id, action, payload } = event.data || {};
  if (action === 'engine') {
    deliver?.(event.data.module);
    return;
  }
  if (event.data?.engine === 'follows') following = new Promise((resolve) => (deliver = resolve));
  const t0 = performance.now();
  let loading = false;
  try {
    // Every action refuses a bad plate number, including the ones that never read it.
    const wantedPlate = plateOption(payload?.plate);
    loading = true;
    const wasm = await getWasm();
    loading = false;
    // The page sends a large file by reference, and it is read here instead of being copied there.
    if (payload?.bytes instanceof Blob) payload.bytes = new Uint8Array(await payload.bytes.arrayBuffer());

    if (action === 'init') {
      self.postMessage({
        id,
        ok: true,
        elapsedMs: performance.now() - t0,
        result: { ready: true, version: wasm.api_version() },
      });
      return;
    }

    if (action === 'preview_gcode') {
      const bytes =
        payload.bytes instanceof Uint8Array
          ? payload.bytes
          : payload.bytes instanceof ArrayBuffer
            ? new Uint8Array(payload.bytes)
            : new TextEncoder().encode(String(payload.gcode || ''));

      const result = preview(wasm, bytes, previewOptions(payload, wantedPlate));
      self.postMessage(
        { id, ok: true, elapsedMs: performance.now() - t0, result },
        [result.segmentsBuffer]
      );
      return;
    }

    // A built-in print and its check in one trip, so the page does not send back what it was just given.
    if (action === 'check_sample') {
      const made = new TextEncoder().encode(wasm.generate_showcase_gcode(String(payload.sample)));
      const result = preview(wasm, made, previewOptions(payload, wantedPlate));
      // The preview keeps the bytes it checked, so the page gets a copy to own.
      const bytes = made.slice();
      self.postMessage(
        { id, ok: true, elapsedMs: performance.now() - t0, result: { ...result, bytes } },
        [result.segmentsBuffer, bytes.buffer]
      );
      return;
    }

    if (action === 'verify_receipt') {
      const bytes =
        payload.bytes instanceof Uint8Array
          ? payload.bytes
          : payload.bytes instanceof ArrayBuffer
            ? new Uint8Array(payload.bytes)
            : new TextEncoder().encode(String(payload.gcode || ''));

      const optsJson = JSON.stringify({
        plate: wantedPlate,
        preset: payload.preset || undefined,
        nozzleMm: payload.nozzleMm || undefined,
        polymers: payload.polymers || undefined,
        ...allowances(payload),
      });

      const envelope = JSON.parse(wasm.verify_gcode_receipt_json(bytes, optsJson));
      self.postMessage({
        id,
        ok: true,
        elapsedMs: performance.now() - t0,
        result: envelope,
      });
      return;
    }

    if (['inspect_upload', 'inspect_sliced_3mf', 'extract_sliced_plate', 'repack_sliced_plate'].includes(action)) {
      const bytes = payload.bytes instanceof Uint8Array ? payload.bytes : new Uint8Array(payload.bytes);
      let result;
      let transfer = [];
      if (action === 'inspect_upload') {
        const kind = wasm.inspect_upload_kind(bytes);
        // G-code is named by its receipt. A model or an archive needs its own.
        const named = kind.endsWith('_3mf') || kind.startsWith('stl_');
        result = { kind, ...(named ? { sha256: await sha256Hex(bytes) } : {}) };
      } else if (action === 'inspect_sliced_3mf') {
        result = JSON.parse(wasm.inspect_sliced_3mf(bytes));
      } else if (action === 'repack_sliced_plate') {
        const patched = payload.patchedGcode instanceof Uint8Array
          ? payload.patchedGcode
          : new TextEncoder().encode(String(payload.patchedGcode ?? ''));
        const repacked = wasm.repack_sliced_plate(bytes, payload.entryName, patched);
        result = { archiveBytes: repacked };
        transfer = [repacked.buffer];
      } else {
        const plate = wasm.extract_sliced_plate(bytes, payload.entryName);
        // Validate the text but transfer the exact bytes, including any BOM.
        // Invalid UTF-8 is a file problem, not a broken worker.
        try {
          new TextDecoder('utf-8', { fatal: true }).decode(plate);
        } catch {
          throw new Error('This plate contains invalid G-code text. Export it again in Snapmaker Orca.');
        }
        result = { plateBytes: plate };
        transfer = [plate.buffer];
      }
      self.postMessage({ id, ok: true, elapsedMs: performance.now() - t0, result }, transfer);
      return;
    }

    if (action === 'convert_3mf' || action === 'convert_stl') {
      const stl = action === 'convert_stl';
      let inputBytes = payload.bytes;
      if (!stl && payload.useSupportShowcase) inputBytes = wasm.generate_showcase_support_3mf();
      else if (!stl && payload.useShowcase) inputBytes = wasm.generate_showcase_3mf();
      else if (!stl && payload.useReference) inputBytes = wasm.generate_reference_3mf();
      if (!(inputBytes instanceof Uint8Array)) inputBytes = new Uint8Array(inputBytes);

      const optsJson = JSON.stringify({
        nozzleMm: payload.nozzleMm ?? 0.4,
        targetHead: payload.targetHead,
        unitScale: payload.unitScale,
        polymers: payload.polymers,
        preserveSourceLoadout: Boolean(payload.preserveSourceLoadout),
        promoteZeroScarSupport: Boolean(payload.promoteZeroScarSupport),
        enableSupports: Boolean(payload.enableSupports),
        buddy: payload.buddy || 'auto',
        renderXray: payload.renderXray !== false,
      });

      const convert = stl ? wasm.prepare_stl_for_u1 : wasm.convert_and_inspect_3mf;
      const handle = convert(inputBytes, optsJson);
      let report;
      let out3mf;
      let xrayPng, positions, extruders, scarClasses;
      withHandle(handle, () => {
        report = JSON.parse(handle.reportJson());
        out3mf = handle.take3mfBytes();
        xrayPng = handle.takeXrayPng();
        positions = handle.takeMeshPositions();
        extruders = handle.takeMeshExtruders();
        scarClasses = handle.takeScarClasses?.() ?? new Uint8Array(0);
      });

      const transfer = [out3mf.buffer];
      if (xrayPng) transfer.push(xrayPng.buffer);
      if (positions.length) transfer.push(positions.buffer, extruders.buffer);
      if (scarClasses.length) transfer.push(scarClasses.buffer);

      self.postMessage(
        {
          id,
          ok: true,
          elapsedMs: performance.now() - t0,
          result: {
            report,
            contentId: contentId(out3mf),
            meshPositionsBuffer: positions.length ? positions.buffer : null,
            meshExtrudersBuffer: extruders.length ? extruders.buffer : null,
            scarClasses,
            output3mfBuffer: out3mf.buffer,
            xrayPngBuffer: xrayPng ? xrayPng.buffer : null,
          },
        },
        transfer
      );
      return;
    }

    // Newer exports. A build of the engine without them answers `missing`, and the page copes.
    const newer = {
      analyze_bed_topography: 'analyze_bed_topography_json',
      translate_3mf_xy: 'translate_3mf_xy',
      evaluate_head_contract: 'evaluate_head_contract_json',
    }[action];
    if (newer) {
      let result = { missing: true };
      let transfer = [];
      if (typeof wasm[newer] === 'function') {
        if (action === 'analyze_bed_topography') {
          result = JSON.parse(wasm[newer](payload.mesh, payload.footprint));
        } else if (action === 'evaluate_head_contract') {
          result = JSON.parse(wasm[newer](payload.requirements, payload.liveHeads));
        } else {
          const bytes =
            payload.bytes instanceof Uint8Array ? payload.bytes : new Uint8Array(payload.bytes);
          const moved = wasm[newer](bytes, payload.dxMm, payload.dyMm);
          result = { archiveBytes: moved };
          transfer = [moved.buffer];
        }
      }
      self.postMessage({ id, ok: true, elapsedMs: performance.now() - t0, result }, transfer);
      return;
    }

    if (action === 'samplePeelTestStl') {
      const bytes = wasm.sample_peel_test_stl();
      self.postMessage(
        { id, ok: true, elapsedMs: performance.now() - t0, result: bytes },
        [bytes.buffer]
      );
      return;
    }

    if (action === 'run_proofs') {
      const report = JSON.parse(wasm.run_offline_proofs_json());
      self.postMessage({
        id,
        ok: true,
        elapsedMs: performance.now() - t0,
        result: report,
      });
      return;
    }

    if (action === 'showcase_gcode') {
      const gcode = wasm.generate_showcase_gcode(String(payload.variant || 'tpu-spike'));
      self.postMessage({
        id,
        ok: true,
        elapsedMs: performance.now() - t0,
        result: { gcode },
      });
      return;
    }

    if (action === 'split_plates') {
      const bytes = payload.bytes instanceof Uint8Array ? payload.bytes : new Uint8Array(payload.bytes);
      const optsJson = JSON.stringify({
        // Left out, the engine reads the nozzle the project was saved with.
        nozzleMm: payload.nozzleMm ?? undefined,
        polymers: payload.polymers,
      });
      const handle = wasm.analyze_and_split_3mf_plates(bytes, optsJson);
      let report;
      const plates = [];
      const transfer = [];
      withHandle(handle, () => {
        report = JSON.parse(handle.reportJson());
        const count = handle.plateCount();
        for (let i = 0; i < count; i++) {
          const pBytes = handle.takePlateBytes(i);
          plates.push(pBytes.buffer);
          transfer.push(pBytes.buffer);
        }
      });
      self.postMessage(
        { id, ok: true, elapsedMs: performance.now() - t0, result: { report, plateBuffers: plates } },
        transfer
      );
      return;
    }

    if (action === 'audit_print_run') {
      const gcodeBytes =
        payload.gcodeBytes instanceof Uint8Array
          ? payload.gcodeBytes
          : new TextEncoder().encode(String(payload.gcode || ''));
      const telemetryBytes =
        payload.telemetryBytes instanceof Uint8Array
          ? payload.telemetryBytes
          : new TextEncoder().encode(String(payload.telemetry || ''));
      const peelBytes = payload.peelReceiptBytes
        ? payload.peelReceiptBytes instanceof Uint8Array
          ? payload.peelReceiptBytes
          : new TextEncoder().encode(String(payload.peelReceiptBytes))
        : undefined;
      const optsJson = JSON.stringify({
        preset: payload.preset || undefined,
        nozzleMm: payload.nozzleMm || undefined,
        polymers: payload.polymers || undefined,
        plate: wantedPlate,
        expectedFilename: payload.expectedFilename || undefined,
        // Without the recorder's dropped-row count a cut record reads as whole.
        coverage: payload.coverage || undefined,
        // The size of the archive that was sent, when only its plate is passed here.
        containerBytes: payload.containerBytes,
        ...allowances(payload),
      });
      const audit = JSON.parse(
        wasm.audit_print_run_json(gcodeBytes, telemetryBytes, peelBytes, optsJson)
      );
      self.postMessage({ id, ok: true, elapsedMs: performance.now() - t0, result: audit });
      return;
    }

    if (action === 'suggest_safe_patch') {
      const bytes =
        payload.bytes instanceof Uint8Array
          ? payload.bytes
          : payload.bytes instanceof ArrayBuffer
            ? new Uint8Array(payload.bytes)
            : new TextEncoder().encode(String(payload.gcode || ''));

      const optsJson = JSON.stringify({
        preset: payload.preset || undefined,
        nozzleMm: payload.nozzleMm || undefined,
        polymers: payload.polymers || undefined,
        plate: wantedPlate,
        ...allowances(payload),
      });

      const patch = JSON.parse(wasm.suggest_safe_gcode_patch_json(bytes, optsJson));
      self.postMessage({
        id,
        ok: true,
        elapsedMs: performance.now() - t0,
        result: patch,
      });
      return;
    }

    throw new Error(`Unknown worker action: ${action}`);
  } catch (err) {
    const engineFailure = loading || err instanceof WebAssembly.RuntimeError
      || err instanceof RangeError || err instanceof TypeError || err instanceof SyntaxError;
    if (engineFailure) {
      lastPreview = undefined;
      wasmModPromise = null;
    }
    self.postMessage({
      id,
      ok: false,
      engineFailure,
      elapsedMs: performance.now() - t0,
      error: err instanceof Error ? err.message : String(err),
    });
  }
};

self.postMessage({ type: 'READY', engine: WASM_CACHE_KEY });
