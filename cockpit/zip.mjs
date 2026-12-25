/**
 * The one reader of ZIP file lists in the cockpit. Nothing is copied: an archive can be 64 MB, so the
 * packed data of an entry stays a view into it. Zero npm dependencies.
 *
 * The engine has its own, stricter reader and decides what a check may accept. This one only finds
 * things in archives.
 */
import zlib, { createInflateRaw, inflateRawSync } from 'node:zlib';

const CRC_TABLE = (() => {
  if (typeof zlib.crc32 === 'function') return null;
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

/** IEEE 802.3 CRC-32 compatible with Node 20.0+ (uses native zlib.crc32 on Node 20.15+/22.2+). */
export function crc32(bytes) {
  const buf = asBuffer(bytes);
  if (typeof zlib.crc32 === 'function') return zlib.crc32(buf) >>> 0;
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

const FULL_16 = 0xffff;
const FULL_32 = 0xffffffff;
const LONGEST_COMMENT = 0xffff;
/** Small enough that unpacking a large plate leaves little behind for the garbage collector. */
const PIECE_BYTES = 64 * 1024;

/** The same bytes as a Buffer, looked at and never copied. */
export const asBuffer = (bytes) =>
  bytes instanceof Uint8Array ? Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength) : Buffer.from(bytes);

/** A view that covers its whole buffer owns it. Small Node buffers and slices share theirs with other data. */
export const ownsBuffer = (v) =>
  v instanceof Uint8Array && v.buffer instanceof ArrayBuffer && v.byteLength > 0 && v.byteLength === v.buffer.byteLength;

/**
 * Gives back the memory of bytes nobody reads again. Waiting for the garbage collector would keep a file
 * of many MB through the rest of the job. Node 20 has no `transfer`, so there it is left to that.
 */
export function release(bytes) {
  if (ownsBuffer(bytes)) bytes.buffer.transfer?.(0);
}

const damaged = () => new Error('unreadable ZIP64 archive');

/** How many entries the list has and where it starts, or null when there is no list. */
function findDirectory(zip) {
  if (zip.length < 22) return null;
  const end = zip.lastIndexOf('PK\x05\x06', zip.length - 22, 'latin1');
  if (end < 0 || end < zip.length - 22 - LONGEST_COMMENT) return null;
  const count = zip.readUInt16LE(end + 10);
  const at = zip.readUInt32LE(end + 16);
  if (count !== FULL_16 && at !== FULL_32) return { count, at };
  if (end < 20 || zip.readUInt32LE(end - 20) !== 0x07064b50) throw damaged();
  const record = Number(zip.readBigUInt64LE(end - 12));
  if (record + 56 > zip.length || zip.readUInt32LE(record) !== 0x06064b50) throw damaged();
  const wide = { count: Number(zip.readBigUInt64LE(record + 32)), at: Number(zip.readBigUInt64LE(record + 48)) };
  if (!Number.isSafeInteger(wide.count) || wide.at > zip.length) throw damaged();
  return wide;
}

/** The sizes and the offset, with each full 32-bit field read from the ZIP64 field, which holds only those. */
function realSizes(zip, fields, from, to) {
  if (!fields.includes(FULL_32)) return fields;
  for (let at = from; at + 4 <= to; at += 4 + zip.readUInt16LE(at + 2)) {
    if (zip.readUInt16LE(at) !== 1) continue;
    let next = at + 4;
    const stop = Math.min(to, next + zip.readUInt16LE(at + 2));
    const real = fields.map((value) => {
      if (value !== FULL_32) return value;
      next += 8;
      return next <= stop ? Number(zip.readBigUInt64LE(next - 8)) : NaN;
    });
    if (real.every(Number.isSafeInteger)) return real;
    break;
  }
  return null;
}

/**
 * Every entry in the file list, or null when the list is missing, cut off or damaged. Throws when the
 * archive points at a ZIP64 list that cannot be read. `size` is what the list says it unpacks to.
 */
export function listZip(bytes) {
  const zip = asBuffer(bytes);
  const directory = findDirectory(zip);
  if (!directory) return null;
  const entries = [];
  let { at } = directory;
  for (let left = directory.count; left > 0; left -= 1) {
    if (at + 46 > zip.length || zip.readUInt32LE(at) !== 0x02014b50) return null;
    const nameEnd = at + 46 + zip.readUInt16LE(at + 28);
    const extraEnd = nameEnd + zip.readUInt16LE(at + 30);
    const next = extraEnd + zip.readUInt16LE(at + 32);
    if (next > zip.length) return null;
    const sizes = realSizes(zip, [24, 20, 42].map((field) => zip.readUInt32LE(at + field)), nameEnd, extraEnd);
    if (!sizes) return null;
    entries.push({
      name: zip.toString('utf8', at + 46, nameEnd),
      method: zip.readUInt16LE(at + 10),
      crc: zip.readUInt32LE(at + 16),
      size: sizes[0],
      packedSize: sizes[1],
      local: sizes[2],
    });
    at = next;
  }
  return entries;
}

/** The packed bytes of one entry, as a view, or null when the archive does not hold them all. */
export function packedBytes(bytes, { local, packedSize }) {
  const zip = asBuffer(bytes);
  if (local + 30 > zip.length || zip.readUInt32LE(local) !== 0x04034b50) return null;
  const from = local + 30 + zip.readUInt16LE(local + 26) + zip.readUInt16LE(local + 28);
  return from + packedSize <= zip.length ? zip.subarray(from, from + packedSize) : null;
}

/** An entry's content, or null for a packing method other than stored and DEFLATE. */
export function unpack({ method }, packed, maxBytes) {
  if (method === 0) return packed;
  return method === 8 ? inflateRawSync(packed, { maxOutputLength: maxBytes }) : null;
}

/**
 * An entry's content in small pieces, so a plate many times the size of its archive is never in memory
 * whole. Each piece is only valid until the next one. Throws when the content is not exactly `size`.
 */
export async function* unpackInPieces({ method, size }, packed) {
  if (method !== 0 && method !== 8) throw new Error(`unknown packing method ${method}`);
  let total = 0;
  if (method === 0) {
    for (; total < packed.length; total += PIECE_BYTES) yield packed.subarray(total, total + PIECE_BYTES);
    total = packed.length;
  } else {
    const inflate = createInflateRaw({ chunkSize: PIECE_BYTES });
    inflate.end(packed);
    for await (const piece of inflate) {
      total += piece.length;
      if (total > size) break;
      yield piece;
      // zlib never writes to a buffer it has filled again. One with room left is still in use.
      release(piece);
    }
  }
  if (total !== size) throw new Error('the entry is not the size its list says');
}
