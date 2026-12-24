// Reads the nozzle size a Snapmaker U1 project file was saved with. It runs before the project is
// converted, so a 0.6 mm project is never quietly turned into a 0.4 mm one.

const SETTINGS = 'metadata/project_settings.config';

/** The bytes of one entry in a zip archive, unpacked. Undefined when it is not there. Throws on corrupt ZIP64. */
async function zipEntry(bytes: Uint8Array, wanted: string): Promise<Uint8Array | undefined> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  // The end record is the last 22 bytes, plus an archive comment of up to 65535.
  let end = bytes.length - 22;
  const stop = Math.max(0, end - 65535);
  while (end >= stop && view.getUint32(end, true) !== 0x06054b50) end--;
  if (end < 0 || end < stop) return undefined;
  let entries = view.getUint16(end + 10, true);
  let at = view.getUint32(end + 16, true);
  if (entries === 0xffff || at === 0xffffffff) {
    if (end < 20 || view.getUint32(end - 20, true) !== 0x07064b50) {
      throw new Error('unreadable ZIP64 archive');
    }
    const eocd64 = Number(view.getBigUint64(end - 12, true));
    if (!Number.isSafeInteger(eocd64) || eocd64 < 0 || eocd64 + 56 > bytes.length || view.getUint32(eocd64, true) !== 0x06064b50) {
      throw new Error('unreadable ZIP64 archive');
    }
    const total64 = view.getBigUint64(eocd64 + 32, true);
    const cd64 = view.getBigUint64(eocd64 + 48, true);
    if (total64 > BigInt(Number.MAX_SAFE_INTEGER) || cd64 > BigInt(bytes.length)) {
      throw new Error('unreadable ZIP64 archive');
    }
    entries = Number(total64);
    at = Number(cd64);
  }
  const decoder = new TextDecoder();
  for (let left = entries; left > 0; left--) {
    if (at + 46 > bytes.length || view.getUint32(at, true) !== 0x02014b50) return undefined;
    const nameLength = view.getUint16(at + 28, true);
    const extraLength = view.getUint16(at + 30, true);
    const commentLength = view.getUint16(at + 32, true);
    const name = decoder.decode(bytes.subarray(at + 46, at + 46 + nameLength));
    if (name.toLowerCase() === wanted) {
      const method = view.getUint16(at + 10, true);
      let uncompressed = view.getUint32(at + 24, true);
      let size = view.getUint32(at + 20, true);
      let local = view.getUint32(at + 42, true);
      if (uncompressed === 0xffffffff || size === 0xffffffff || local === 0xffffffff) {
        let p = at + 46 + nameLength;
        const extraEnd = Math.min(bytes.length, p + extraLength);
        while (p + 4 <= extraEnd) {
          const id = view.getUint16(p, true);
          const len = view.getUint16(p + 2, true);
          p += 4;
          if (id === 0x0001 && p + len <= extraEnd) {
            let q = p;
            if (uncompressed === 0xffffffff && q + 8 <= p + len) { uncompressed = Number(view.getBigUint64(q, true)); q += 8; }
            if (size === 0xffffffff && q + 8 <= p + len) { size = Number(view.getBigUint64(q, true)); q += 8; }
            if (local === 0xffffffff && q + 8 <= p + len) { local = Number(view.getBigUint64(q, true)); }
            break;
          }
          p += len;
        }
        if (uncompressed === 0xffffffff || size === 0xffffffff || local === 0xffffffff) {
          throw new Error('unreadable ZIP64 entry');
        }
      }
      // Settings are small. Anything huge is not a settings file.
      if (!Number.isSafeInteger(size) || !Number.isSafeInteger(local) || size > 4 * 1024 * 1024 || local + 30 > bytes.length) {
        return undefined;
      }
      const from = local + 30 + view.getUint16(local + 26, true) + view.getUint16(local + 28, true);
      const packed = bytes.slice(from, from + size);
      if (method === 0) return packed;
      if (method !== 8) return undefined;
      const stream = new Blob([packed])
        .stream()
        .pipeThrough(new DecompressionStream('deflate-raw'));
      return new Uint8Array(await new Response(stream).arrayBuffer());
    }
    at += 46 + nameLength + extraLength + commentLength;
  }
  return undefined;
}

/** A project's own settings, or undefined when it has none. Throws when they cannot be read. */
async function projectSettings(bytes: Uint8Array): Promise<Record<string, unknown> | undefined> {
  const raw = await zipEntry(bytes, SETTINGS);
  return raw && JSON.parse(new TextDecoder().decode(raw).replace(/^\uFEFF/, ''));
}

/**
 * The single nozzle size a U1 project declares for its heads: 0.4 or 0.6. Null for another
 * printer's file, mixed sizes, a size the U1 flow does not offer, or a file that will not read.
 */
export async function readU1ProjectNozzle(bytes: Uint8Array): Promise<0.4 | 0.6 | null> {
  try {
    const settings = await projectSettings(bytes);
    if (!settings) return null;
    const printer = [settings.printer_model, settings.printer_settings_id].flat().join(' ');
    if (/bambu/i.test(printer) || !/(^|[^a-z0-9])u1([^a-z0-9]|$)/i.test(printer)) return null;
    const sizes = new Set([settings.nozzle_diameter].flat().map(Number));
    const [size] = sizes;
    return sizes.size === 1 && (size === 0.4 || size === 0.6) ? size : null;
  } catch {
    return null;
  }
}

/** Every nozzle size a project lists, as written, whatever printer it was for. Throws when unreadable. */
async function listedSizes(bytes: Uint8Array): Promise<string[]> {
  const { nozzle_diameter: raw } = (await projectSettings(bytes)) ?? {};
  return [raw ?? []].flat().flatMap((v) => String(v).split(/[;,]/)).map((v) => v.trim()).filter(Boolean);
}

/**
 * Whether `drawplate convert --nozzle` takes this project at `size`. The command line refuses a size the
 * project does not have when its line widths are in millimetres, so the project has to list it or name none.
 */
export async function commandTakes(bytes: Uint8Array, size: number): Promise<boolean> {
  const sizes = (await listedSizes(bytes).catch(() => [])).map(Number).filter((mm) => mm > 0);
  return !sizes.length || sizes.some((mm) => Math.abs(mm - size) < 0.01);
}

/** The nozzle size a conversion was made for, and where that size came from. */
export type ConvertNozzle = {
  mm: number;
  source: 'requested' | 'project' | 'assumed';
  warning?: string;
};

/**
 * A size the caller names wins. Without one a project keeps its own, whichever printer it was for.
 * The SDK and the cockpit follow the same rules, and a test holds all three to the same answers.
 */
export async function convertNozzle(
  input: Uint8Array | Blob | undefined,
  requested?: number | null,
): Promise<ConvertNozzle> {
  let mm: number | undefined;
  let listed: string | undefined;
  if (input) {
    const bytes = input instanceof Blob ? new Uint8Array(await input.arrayBuffer()) : input;
    try {
      const sizes = await listedSizes(bytes);
      mm = sizes.length ? [0.4, 0.6].find((size) => sizes.every((v) => Math.abs(Number(v) - size) < 0.01)) : undefined;
      if (sizes.length && !mm) listed = sizes.join(', ') + ' mm';
    } catch {
      listed = 'unreadable settings';
    }
  }
  if (requested != null)
    return {
      mm: requested,
      source: 'requested',
      ...(mm && Math.abs(mm - requested) > 0.01
        ? { warning: `This project was saved for a ${mm} mm nozzle. It was converted for ${requested} mm, as asked.` }
        : {}),
    };
  if (listed)
    throw new Error(`This project does not name one U1 nozzle size (${listed}). Choose 0.4 or 0.6 mm.`);
  if (mm) return { mm, source: 'project' };
  return {
    mm: 0.4,
    source: 'assumed',
    warning: 'The file does not say which nozzle it is for, so 0.4 mm was assumed. Choose 0.6 mm if your U1 has that.',
  };
}
