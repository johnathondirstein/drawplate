// u1Zip.ts - clean-room ZIP container tools for sliced .gcode.3mf archives.
// Written from the public format documents only: the ZIP application note
// (record layouts), RFC 1951 (DEFLATE), RFC 1321 (MD5) and the CRC-32
// polynomial 0xEDB88320. Zero dependencies, pure functions over Uint8Array.

export interface ZipEntry {
  name: string;
  method: number;
  flags: number;
  crc32: number;
  packedSize: number;
  size: number;
  localOffset: number;
  /** Byte range of the central-directory record for this entry. */
  centralStart: number;
  centralEnd: number;
}

export interface ZipListing {
  entries: ZipEntry[];
  centralOffset: number;
  centralSize: number;
  eocdOffset: number;
}

export type ZipResult<T> = { ok: true; value: T } | { ok: false; reason: string };

const SIG_LOCAL = 0x04034b50;
const SIG_CENTRAL = 0x02014b50;
const SIG_EOCD = 0x06054b50;

function u16(b: Uint8Array, o: number): number {
  return b[o] | (b[o + 1] << 8);
}
function u32(b: Uint8Array, o: number): number {
  return (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;
}
function put16(b: Uint8Array, o: number, v: number): void {
  b[o] = v & 255;
  b[o + 1] = (v >>> 8) & 255;
}
function put32(b: Uint8Array, o: number, v: number): void {
  b[o] = v & 255;
  b[o + 1] = (v >>> 8) & 255;
  b[o + 2] = (v >>> 16) & 255;
  b[o + 3] = (v >>> 24) & 255;
}

function asciiName(b: Uint8Array, o: number, len: number): string {
  // Names are decoded as UTF-8 when possible; archive names here are ASCII.
  return new TextDecoder('utf-8').decode(b.subarray(o, o + len));
}

// ---------------------------------------------------------------- CRC-32
let crcTable: Uint32Array | null = null;
function crcInit(): Uint32Array {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = (c & 1) !== 0 ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    t[n] = c >>> 0;
  }
  return t;
}
export function crc32(data: Uint8Array): number {
  const t = crcTable ?? (crcTable = crcInit());
  let c = 0xffffffff;
  for (let i = 0; i < data.length; i += 1) c = t[(c ^ data[i]) & 255] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

// ---------------------------------------------------------------- MD5 (RFC 1321)
const MD5_S = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
let md5K: Int32Array | null = null;
function md5Init(): Int32Array {
  const k = new Int32Array(64);
  for (let i = 0; i < 64; i += 1) k[i] = Math.floor(Math.abs(Math.sin(i + 1)) * 4294967296) | 0;
  return k;
}
const MD5_M = new Int32Array(16);
/** One 64-byte block. Kept as its own small function with four plain loops so it compiles once, whatever the caller looks like. */
function md5Block(st: Int32Array, src: Uint8Array, base: number, K: Int32Array): void {
  const m = MD5_M;
  for (let i = 0; i < 16; i += 1) {
    const o = base + (i << 2);
    m[i] = src[o] | (src[o + 1] << 8) | (src[o + 2] << 16) | (src[o + 3] << 24);
  }
  let a = st[0];
  let b = st[1];
  let c = st[2];
  let d = st[3];
  for (let i = 0; i < 16; i += 1) {
    const sum = (a + ((b & c) | (~b & d)) + K[i] + m[i]) | 0;
    const s = MD5_S[i & 3];
    a = d;
    d = c;
    c = b;
    b = (b + ((sum << s) | (sum >>> (32 - s)))) | 0;
  }
  for (let i = 16; i < 32; i += 1) {
    const sum = (a + ((d & b) | (~d & c)) + K[i] + m[(5 * i + 1) & 15]) | 0;
    const s = MD5_S[4 | (i & 3)];
    a = d;
    d = c;
    c = b;
    b = (b + ((sum << s) | (sum >>> (32 - s)))) | 0;
  }
  for (let i = 32; i < 48; i += 1) {
    const sum = (a + (b ^ c ^ d) + K[i] + m[(3 * i + 5) & 15]) | 0;
    const s = MD5_S[8 | (i & 3)];
    a = d;
    d = c;
    c = b;
    b = (b + ((sum << s) | (sum >>> (32 - s)))) | 0;
  }
  for (let i = 48; i < 64; i += 1) {
    const sum = (a + (c ^ (b | ~d)) + K[i] + m[(7 * i) & 15]) | 0;
    const s = MD5_S[12 | (i & 3)];
    a = d;
    d = c;
    c = b;
    b = (b + ((sum << s) | (sum >>> (32 - s)))) | 0;
  }
  st[0] = (st[0] + a) | 0;
  st[1] = (st[1] + b) | 0;
  st[2] = (st[2] + c) | 0;
  st[3] = (st[3] + d) | 0;
}
/** MD5 digest as 32 upper-case hex characters. */
export function md5HexUpper(data: Uint8Array): string {
  const K = md5K ?? (md5K = md5Init());
  const len = data.length;
  const headBlocks = Math.floor(len / 64);
  const headLen = headBlocks * 64;
  const rest = len - headLen;
  const tail = new Uint8Array(rest + 9 > 64 ? 128 : 64);
  tail.set(data.subarray(headLen));
  tail[rest] = 0x80;
  put32(tail, tail.length - 8, (len * 8) >>> 0);
  put32(tail, tail.length - 4, Math.floor(len / 536870912));
  const st = new Int32Array([0x67452301, 0xefcdab89 | 0, 0x98badcfe | 0, 0x10325476]);
  for (let blk = 0; blk < headBlocks; blk += 1) md5Block(st, data, blk * 64, K);
  for (let o = 0; o < tail.length; o += 64) md5Block(st, tail, o, K);
  const hex = '0123456789ABCDEF';
  let out = '';
  for (let w = 0; w < 4; w += 1) {
    for (let i = 0; i < 4; i += 1) {
      const byte = (st[w] >>> (i * 8)) & 255;
      out += hex[byte >>> 4] + hex[byte & 15];
    }
  }
  return out;
}

// ---------------------------------------------------------------- INFLATE (RFC 1951)
interface Huffman {
  /** count[len] = number of codes of that length */
  count: Uint16Array;
  /** symbols ordered by (length, symbol value), the canonical order of RFC 1951 3.2.2 */
  symbol: Uint16Array;
}

function buildHuffman(lengths: Uint8Array, n: number): Huffman {
  const count = new Uint16Array(16);
  for (let i = 0; i < n; i += 1) count[lengths[i]] += 1;
  count[0] = 0;
  const offs = new Uint16Array(16);
  for (let len = 1; len < 16; len += 1) offs[len] = offs[len - 1] + count[len - 1];
  const symbol = new Uint16Array(n);
  for (let i = 0; i < n; i += 1) {
    const l = lengths[i];
    if (l !== 0) {
      symbol[offs[l]] = i;
      offs[l] += 1;
    }
  }
  return { count, symbol };
}

const LEN_BASE = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CLEN_ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/**
 * Kraft check of a set of code lengths (RFC 1951 3.2.2). An over-subscribed set
 * is never valid. An incomplete set is accepted only where a decoder can still
 * be sure of every code: a literal or distance set holding one single 1-bit code.
 */
function codeSetProblem(h: Huffman, allowSingle: boolean): string {
  let left = 1;
  let used = 0;
  let longest = 0;
  for (let len = 1; len < 16; len += 1) {
    left = left * 2 - h.count[len];
    if (left < 0) return 'code lengths are over-subscribed';
    if (h.count[len] !== 0) {
      used += h.count[len];
      longest = len;
    }
  }
  if (used === 0) return '';
  if (left > 0 && !(allowSingle && longest === 1)) return 'code lengths are incomplete';
  return '';
}

/** Inflate a raw DEFLATE stream into exactly `size` bytes. The stream must use up `src` exactly. */
export function inflateRaw(src: Uint8Array, size: number): ZipResult<Uint8Array> {
  const out = new Uint8Array(size);
  let op = 0;
  let ip = 0;
  let bitBuf = 0;
  let bitCnt = 0;
  let bad = '';

  const bits = (need: number): number => {
    while (bitCnt < need) {
      if (ip >= src.length) {
        bad = 'deflate stream ends early';
        return 0;
      }
      bitBuf |= src[ip] << bitCnt;
      ip += 1;
      bitCnt += 8;
    }
    const v = bitBuf & ((1 << need) - 1);
    bitBuf >>>= need;
    bitCnt -= need;
    return v;
  };
  const decode = (h: Huffman): number => {
    // Canonical decode: read one bit at a time; codes of one length are
    // consecutive integers starting at `first`.
    let code = 0;
    let first = 0;
    let index = 0;
    for (let len = 1; len < 16; len += 1) {
      if (bitCnt === 0) {
        if (ip >= src.length) {
          bad = 'deflate stream ends early';
          return -1;
        }
        bitBuf = src[ip];
        ip += 1;
        bitCnt = 8;
      }
      code |= bitBuf & 1;
      bitBuf >>>= 1;
      bitCnt -= 1;
      const cnt = h.count[len];
      if (code - cnt < first) return h.symbol[index + (code - first)];
      index += cnt;
      first = (first + cnt) << 1;
      code <<= 1;
    }
    bad = 'invalid huffman code';
    return -1;
  };

  let fixedLit: Huffman | null = null;
  let fixedDist: Huffman | null = null;
  let last = 0;
  while (last === 0 && bad === '') {
    last = bits(1);
    const type = bits(2);
    if (bad !== '') break;
    if (type === 0) {
      bitBuf = 0;
      bitCnt = 0;
      if (ip + 4 > src.length) return { ok: false, reason: 'stored block header is cut off' };
      const len = u16(src, ip);
      const nlen = u16(src, ip + 2);
      ip += 4;
      if ((len ^ 0xffff) !== nlen) return { ok: false, reason: 'stored block length check failed' };
      if (ip + len > src.length || op + len > size) return { ok: false, reason: 'stored block overruns' };
      out.set(src.subarray(ip, ip + len), op);
      ip += len;
      op += len;
      continue;
    }
    let lit: Huffman;
    let dist: Huffman;
    if (type === 1) {
      if (fixedLit === null || fixedDist === null) {
        const l = new Uint8Array(288);
        for (let i = 0; i < 288; i += 1) l[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
        fixedLit = buildHuffman(l, 288);
        fixedDist = buildHuffman(new Uint8Array(30).fill(5), 30);
      }
      lit = fixedLit;
      dist = fixedDist;
    } else if (type === 2) {
      const hlit = bits(5) + 257;
      const hdist = bits(5) + 1;
      const hclen = bits(4) + 4;
      if (hlit > 286 || hdist > 30) return { ok: false, reason: 'dynamic block header is out of range' };
      const cl = new Uint8Array(19);
      for (let i = 0; i < hclen; i += 1) cl[CLEN_ORDER[i]] = bits(3);
      if (bad !== '') break;
      const clh = buildHuffman(cl, 19);
      const clProblem = codeSetProblem(clh, false);
      if (clProblem !== '') return { ok: false, reason: `code-length ${clProblem}` };
      const lens = new Uint8Array(hlit + hdist);
      let idx = 0;
      while (idx < hlit + hdist && bad === '') {
        const sym = decode(clh);
        if (sym < 0) break;
        if (sym < 16) {
          lens[idx] = sym;
          idx += 1;
        } else {
          let prev = 0;
          let rep: number;
          if (sym === 16) {
            if (idx === 0) return { ok: false, reason: 'repeat with no previous length' };
            prev = lens[idx - 1];
            rep = 3 + bits(2);
          } else if (sym === 17) rep = 3 + bits(3);
          else rep = 11 + bits(7);
          if (idx + rep > hlit + hdist) return { ok: false, reason: 'code lengths overrun' };
          for (let r = 0; r < rep; r += 1) lens[idx + r] = prev;
          idx += rep;
        }
      }
      if (bad !== '') break;
      if (lens[256] === 0) return { ok: false, reason: 'dynamic block has no end-of-block code' };
      lit = buildHuffman(lens.subarray(0, hlit), hlit);
      dist = buildHuffman(lens.subarray(hlit), hdist);
      const litProblem = codeSetProblem(lit, true);
      if (litProblem !== '') return { ok: false, reason: `literal ${litProblem}` };
      const distProblem = codeSetProblem(dist, true);
      if (distProblem !== '') return { ok: false, reason: `distance ${distProblem}` };
    } else {
      return { ok: false, reason: 'reserved deflate block type' };
    }
    for (;;) {
      const sym = decode(lit);
      if (sym < 0) break;
      if (sym < 256) {
        if (op >= size) return { ok: false, reason: 'inflated data is longer than the directory says' };
        out[op] = sym;
        op += 1;
      } else if (sym === 256) {
        break;
      } else {
        const li = sym - 257;
        if (li >= 29) return { ok: false, reason: 'invalid length symbol' };
        const len = LEN_BASE[li] + bits(LEN_EXTRA[li]);
        const ds = decode(dist);
        if (ds < 0) break;
        if (ds >= 30) return { ok: false, reason: 'invalid distance symbol' };
        const d = DIST_BASE[ds] + bits(DIST_EXTRA[ds]);
        if (d > op) return { ok: false, reason: 'distance reaches before the start' };
        if (op + len > size) return { ok: false, reason: 'inflated data is longer than the directory says' };
        for (let k = 0; k < len; k += 1) {
          out[op] = out[op - d];
          op += 1;
        }
      }
    }
  }
  if (bad !== '') return { ok: false, reason: bad };
  if (op !== size) return { ok: false, reason: `inflated ${op} bytes, the directory says ${size}` };
  if (ip !== src.length) return { ok: false, reason: `${src.length - ip} compressed bytes are left over after the last deflate block` };
  return { ok: true, value: out };
}

// ---------------------------------------------------------------- DEFLATE (RFC 1951, fixed codes)
function reverseBits(v: number, n: number): number {
  let r = 0;
  for (let i = 0; i < n; i += 1) r |= ((v >>> i) & 1) << (n - 1 - i);
  return r;
}
let fixedCode: Uint16Array | null = null;
const fixedBits = new Uint8Array(288);
function fixedInit(): Uint16Array {
  const t = new Uint16Array(288);
  for (let s = 0; s < 288; s += 1) {
    // RFC 1951 3.2.6: the fixed literal/length code, sent most significant bit first.
    if (s < 144) { fixedBits[s] = 8; t[s] = reverseBits(0x30 + s, 8); }
    else if (s < 256) { fixedBits[s] = 9; t[s] = reverseBits(0x190 + (s - 144), 9); }
    else if (s < 280) { fixedBits[s] = 7; t[s] = reverseBits(s - 256, 7); }
    else { fixedBits[s] = 8; t[s] = reverseBits(0xc0 + (s - 280), 8); }
  }
  return t;
}

/**
 * Compress to one raw DEFLATE block with the fixed codes and a one-slot
 * 3-byte hash for back references. Plain and small on purpose: the output is a
 * valid stream for any inflater; it is not the smallest possible.
 */
export function deflateRaw(data: Uint8Array): Uint8Array {
  const code = fixedCode ?? (fixedCode = fixedInit());
  const n = data.length;
  // Worst case is 9 bits per input byte, plus 3 header bits and the 7-bit end code.
  const out = new Uint8Array(n + Math.ceil(n / 8) + 8);
  let op = 0;
  let acc = 0;
  let nb = 0;
  const put = (v: number, c: number): void => {
    acc |= v << nb;
    nb += c;
    while (nb >= 8) {
      out[op] = acc & 255;
      op += 1;
      acc >>>= 8;
      nb -= 8;
    }
  };
  put(1, 1); // last block
  put(1, 2); // fixed codes
  // head[h] is the latest position with hash h; prev[] links each position to
  // the one before it with the same hash, inside the 32 KiB window.
  const head = new Int32Array(32768).fill(-1);
  const prev = new Int32Array(32768).fill(-1);
  const CHAIN = 32;
  let i = 0;
  while (i < n) {
    let len = 0;
    let dist = 0;
    if (i + 2 < n) {
      const h = ((data[i] << 10) ^ (data[i + 1] << 5) ^ data[i + 2]) & 32767;
      let c = head[h];
      prev[i & 32767] = c;
      head[h] = i;
      const max = Math.min(258, n - i);
      for (let tries = 0; tries < CHAIN && c >= 0 && i - c <= 32768; tries += 1) {
        if (data[c + len] === data[i + len]) {
          let l = 0;
          while (l < max && data[c + l] === data[i + l]) l += 1;
          if (l > len && (l >= 4 || (l === 3 && i - c <= 4096))) {
            len = l;
            dist = i - c;
            if (l === max) break;
          }
        }
        const older = prev[c & 32767];
        if (older >= c) break; // the slot was reused by a newer position
        c = older;
      }
    }
    if (len === 0) {
      put(code[data[i]], fixedBits[data[i]]);
      i += 1;
      continue;
    }
    let li = 28;
    while (LEN_BASE[li] > len) li -= 1;
    put(code[257 + li], fixedBits[257 + li]);
    if (LEN_EXTRA[li] !== 0) put(len - LEN_BASE[li], LEN_EXTRA[li]);
    let ds = 29;
    while (DIST_BASE[ds] > dist) ds -= 1;
    put(reverseBits(ds, 5), 5);
    if (DIST_EXTRA[ds] !== 0) put(dist - DIST_BASE[ds], DIST_EXTRA[ds]);
    const end = i + len;
    for (let j = i + 1; j < end && j + 2 < n; j += 1) {
      const hj = ((data[j] << 10) ^ (data[j + 1] << 5) ^ data[j + 2]) & 32767;
      prev[j & 32767] = head[hj];
      head[hj] = j;
    }
    i = end;
  }
  put(code[256], fixedBits[256]);
  if (nb > 0) {
    out[op] = acc & 255;
    op += 1;
  }
  return out.slice(0, op);
}

// ---------------------------------------------------------------- ZIP directory
export function listZip(archive: Uint8Array): ZipResult<ZipListing> {
  const n = archive.length;
  if (n < 22) return { ok: false, reason: 'too small to be a ZIP archive' };
  let eocd = -1;
  const stop = Math.max(0, n - 22 - 65535);
  for (let o = n - 22; o >= stop; o -= 1) {
    if (u32(archive, o) === SIG_EOCD && o + 22 + u16(archive, o + 20) === n) {
      eocd = o;
      break;
    }
  }
  if (eocd < 0) return { ok: false, reason: 'ZIP end record not found' };
  const count = u16(archive, eocd + 10);
  const centralSize = u32(archive, eocd + 12);
  const centralOffset = u32(archive, eocd + 16);
  if (u16(archive, eocd + 4) !== 0 || u16(archive, eocd + 6) !== 0 || u16(archive, eocd + 8) !== count) {
    return { ok: false, reason: 'multi-disk ZIP archives are not supported' };
  }
  if (count === 0xffff || centralOffset === 0xffffffff || centralSize === 0xffffffff) {
    return { ok: false, reason: 'ZIP64 archives are not supported' };
  }
  if (centralOffset + centralSize > eocd) return { ok: false, reason: 'ZIP directory overruns the end record' };
  const entries: ZipEntry[] = [];
  let o = centralOffset;
  for (let i = 0; i < count; i += 1) {
    if (o + 46 > eocd || u32(archive, o) !== SIG_CENTRAL) return { ok: false, reason: 'ZIP directory record is damaged' };
    const nameLen = u16(archive, o + 28);
    const extraLen = u16(archive, o + 30);
    const commentLen = u16(archive, o + 32);
    const end = o + 46 + nameLen + extraLen + commentLen;
    if (end > eocd) return { ok: false, reason: 'ZIP directory record overruns' };
    const entry: ZipEntry = {
      name: asciiName(archive, o + 46, nameLen),
      flags: u16(archive, o + 8),
      method: u16(archive, o + 10),
      crc32: u32(archive, o + 16),
      packedSize: u32(archive, o + 20),
      size: u32(archive, o + 24),
      localOffset: u32(archive, o + 42),
      centralStart: o,
      centralEnd: end,
    };
    if (entry.packedSize === 0xffffffff || entry.size === 0xffffffff || entry.localOffset === 0xffffffff) {
      return { ok: false, reason: 'ZIP64 archives are not supported' };
    }
    if ((entry.flags & 1) !== 0) return { ok: false, reason: 'encrypted ZIP entries are not supported' };
    entries.push(entry);
    o = end;
  }
  return { ok: true, value: { entries, centralOffset, centralSize, eocdOffset: eocd } };
}

/** Read one entry's bytes (stored or deflated) and check its CRC-32. */
export function readZipEntry(archive: Uint8Array, entry: ZipEntry): ZipResult<Uint8Array> {
  const o = entry.localOffset;
  if (o + 30 > archive.length || u32(archive, o) !== SIG_LOCAL) return { ok: false, reason: `local header of ${entry.name} is damaged` };
  const dataStart = o + 30 + u16(archive, o + 26) + u16(archive, o + 28);
  const dataEnd = dataStart + entry.packedSize;
  if (dataEnd > archive.length) return { ok: false, reason: `${entry.name} overruns the archive` };
  const packed = archive.subarray(dataStart, dataEnd);
  let data: Uint8Array;
  if (entry.method === 0) {
    if (entry.packedSize !== entry.size) return { ok: false, reason: `${entry.name} is stored with mismatched sizes` };
    data = new Uint8Array(packed); // a real copy, also when the archive is a Node Buffer
  } else if (entry.method === 8) {
    const r = inflateRaw(packed, entry.size);
    if (!r.ok) return { ok: false, reason: `${entry.name}: ${r.reason}` };
    data = r.value;
  } else {
    return { ok: false, reason: `${entry.name} uses unsupported compression method ${entry.method}` };
  }
  if (crc32(data) !== entry.crc32) return { ok: false, reason: `${entry.name} fails its CRC-32 check` };
  return { ok: true, value: data };
}

export interface SlicedPlate {
  entryName: string;
  gcode: Uint8Array;
  /** Digest stored in the sibling .md5 entry, or null when there is none. */
  storedMd5: string | null;
  md5Matches: boolean;
}

function findEntry(list: ZipListing, name: string): ZipEntry | null {
  // ZIP names are case-sensitive: only the exact name counts.
  for (const e of list.entries) if (e.name === name) return e;
  return null;
}

/** Extract Metadata/plate_N.gcode from a sliced archive and check its stored MD5. */
export function readSlicedPlate(archive: Uint8Array, plate: number): ZipResult<SlicedPlate> {
  if (!Number.isInteger(plate) || plate < 1) return { ok: false, reason: 'plate numbers start at 1' };
  const list = listZip(archive);
  if (!list.ok) return list;
  const entry = findEntry(list.value, `Metadata/plate_${plate}.gcode`);
  if (entry === null) return { ok: false, reason: `plate ${plate} is missing from the archive` };
  const data = readZipEntry(archive, entry);
  if (!data.ok) return data;
  const md5Entry = findEntry(list.value, `${entry.name}.md5`);
  let storedMd5: string | null = null;
  if (md5Entry !== null) {
    const m = readZipEntry(archive, md5Entry);
    if (!m.ok) return m;
    storedMd5 = new TextDecoder('utf-8').decode(m.value).trim();
  }
  const actual = md5HexUpper(data.value);
  return {
    ok: true,
    value: { entryName: entry.name, gcode: data.value, storedMd5, md5Matches: storedMd5 !== null && storedMd5.toUpperCase() === actual },
  };
}

function encodeAscii(text: string): Uint8Array {
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i += 1) out[i] = text.charCodeAt(i) & 255;
  return out;
}

const SIG_DESCRIPTOR = 0x08074b50;

interface LocalShape {
  dataStart: number;
  /** 0 = no data descriptor, 12 = unsigned, 16 = signed */
  descriptor: number;
  /** true when the local header carries zeros for CRC and sizes (the usual bit-3 form) */
  localZero: boolean;
}

/** Check that an entry's local record agrees with the directory, and find its data descriptor form. */
function checkLocal(archive: Uint8Array, e: ZipEntry, extentEnd: number): ZipResult<LocalShape> {
  const o = e.localOffset;
  const damaged = (what: string): ZipResult<LocalShape> => ({ ok: false, reason: `${e.name}: ${what}, so the archive was left alone` });
  if (o + 30 > archive.length || u32(archive, o) !== SIG_LOCAL) return damaged('local header is damaged');
  const nameLen = u16(archive, o + 26);
  const dataStart = o + 30 + nameLen + u16(archive, o + 28);
  const dataEnd = dataStart + e.packedSize;
  if (dataEnd > extentEnd) return damaged('data overruns the next record');
  const cName = e.centralStart + 46;
  if (nameLen !== u16(archive, e.centralStart + 28)) return damaged('local name differs from the directory');
  for (let i = 0; i < nameLen; i += 1) {
    if (archive[o + 30 + i] !== archive[cName + i]) return damaged('local name differs from the directory');
  }
  if (u16(archive, o + 6) !== e.flags || u16(archive, o + 8) !== e.method) return damaged('local flags or method differ from the directory');
  if (u16(archive, o + 4) !== u16(archive, e.centralStart + 6)) return damaged('local version field differs from the directory');
  if (u32(archive, o + 10) !== u32(archive, e.centralStart + 12)) return damaged('local time or date differs from the directory');
  const lCrc = u32(archive, o + 14);
  const lPacked = u32(archive, o + 18);
  const lSize = u32(archive, o + 22);
  const same = lCrc === e.crc32 && lPacked === e.packedSize && lSize === e.size;
  const zero = lCrc === 0 && lPacked === 0 && lSize === 0;
  if ((e.flags & 8) === 0) {
    if (!same) return damaged('local CRC or sizes differ from the directory');
    return { ok: true, value: { dataStart, descriptor: 0, localZero: false } };
  }
  if (!same && !zero) return damaged('local CRC or sizes differ from the directory');
  const agrees = (at: number): boolean =>
    at + 12 <= extentEnd && u32(archive, at) === e.crc32 && u32(archive, at + 4) === e.packedSize && u32(archive, at + 8) === e.size;
  if (dataEnd + 16 <= extentEnd && u32(archive, dataEnd) === SIG_DESCRIPTOR && agrees(dataEnd + 4)) {
    return { ok: true, value: { dataStart, descriptor: 16, localZero: zero } };
  }
  if (agrees(dataEnd)) return { ok: true, value: { dataStart, descriptor: 12, localZero: zero } };
  return damaged('data descriptor is missing or disagrees with the directory');
}

function rawNameKey(archive: Uint8Array, e: ZipEntry): string {
  const nameLen = u16(archive, e.centralStart + 28);
  let key = '';
  for (let i = 0; i < nameLen; i += 1) key += String.fromCharCode(archive[e.centralStart + 46 + i]);
  return key;
}

/**
 * Replace one plate's G-code and its MD5 sibling. Every other entry keeps its
 * local header, compressed data and data descriptor byte for byte. The two
 * changed entries keep the form they had: same local header fields, same
 * method (stored or deflate), same data-descriptor form. An MD5 sibling that
 * has to be added takes the plate entry's form.
 *
 * Fails closed, returning a reason and no archive, when anything in the input
 * is unsound: any entry (not only the plate) that fails its CRC-32, a local
 * record that disagrees with the directory, a duplicated name, a stored digest
 * that does not match the G-code, or a result that would need ZIP64.
 */
export function repackSlicedPlate(archive: Uint8Array, plate: number, gcode: Uint8Array): ZipResult<Uint8Array> {
  if (gcode.length === 0) return { ok: false, reason: 'replacement G-code is empty' };
  if (!Number.isInteger(plate) || plate < 1) return { ok: false, reason: 'plate numbers start at 1' };
  const listed = listZip(archive);
  if (!listed.ok) return listed;
  const list = listed.value;

  const seen = new Set<string>();
  for (const e of list.entries) {
    const key = rawNameKey(archive, e);
    if (seen.has(key)) return { ok: false, reason: `the archive holds two entries named ${e.name}, so it was left alone` };
    seen.add(key);
  }
  const gEntry = findEntry(list, `Metadata/plate_${plate}.gcode`);
  if (gEntry === null) return { ok: false, reason: `plate ${plate} is missing from the archive` };
  const mEntry = findEntry(list, `${gEntry.name}.md5`);

  // Local record extents: from each local offset to the next one (or to the directory).
  const order = list.entries.map((_, i) => i).sort((a, b) => list.entries[a].localOffset - list.entries[b].localOffset);
  if (order.length > 0 && list.entries[order[0]].localOffset !== 0) {
    return { ok: false, reason: 'ZIP archive has leading bytes before its first entry' };
  }
  const extentEnd = new Map<ZipEntry, number>();
  const shape = new Map<ZipEntry, LocalShape>();
  let oldGcode: Uint8Array | null = null;
  let oldMd5: Uint8Array | null = null;
  for (let k = 0; k < order.length; k += 1) {
    const e = list.entries[order[k]];
    const next = k + 1 < order.length ? list.entries[order[k + 1]].localOffset : list.centralOffset;
    if (next < e.localOffset + 30) return { ok: false, reason: 'ZIP local records overlap' };
    extentEnd.set(e, next);
    const sh = checkLocal(archive, e, next);
    if (!sh.ok) return sh;
    shape.set(e, sh.value);
    // Every entry is read and CRC-checked, so damage outside the plate is never carried into a fresh-looking archive.
    const body = readZipEntry(archive, e);
    if (!body.ok) return { ok: false, reason: `${body.reason}, so the archive was left alone` };
    if (e === gEntry) oldGcode = body.value;
    if (e === mEntry) oldMd5 = body.value;
  }
  if (oldGcode === null) return { ok: false, reason: 'plate entry vanished' };
  let md5Tail = new Uint8Array(0);
  if (oldMd5 !== null) {
    const stored = new TextDecoder('utf-8').decode(oldMd5).trim();
    if (stored.toUpperCase() !== md5HexUpper(oldGcode)) {
      return { ok: false, reason: `${gEntry.name}.md5 does not match its G-code, so the archive was left alone` };
    }
    // Keep whatever followed the digest (a line end, usually nothing).
    let cut = oldMd5.length;
    while (cut > 0 && oldMd5[cut - 1] <= 0x20) cut -= 1;
    md5Tail = oldMd5.slice(cut);
  }
  const digest = encodeAscii(md5HexUpper(gcode));
  const md5Bytes = new Uint8Array(digest.length + md5Tail.length);
  md5Bytes.set(digest, 0);
  md5Bytes.set(md5Tail, digest.length);
  if (mEntry === null && list.entries.length + 1 >= 0xffff) {
    return { ok: false, reason: 'repacked archive would need ZIP64 (too many entries)' };
  }

  interface Rewritten {
    header: Uint8Array;
    packed: Uint8Array;
    descriptor: number;
    crc: number;
    size: number;
  }
  /** Build a local record for new contents, in the form of `like` (an existing entry). */
  const rewrite = (like: ZipEntry, data: Uint8Array, addedName: Uint8Array | null): ZipResult<Rewritten> => {
    const sh = shape.get(like);
    if (sh === undefined) return { ok: false, reason: 'internal: entry shape lost while repacking' };
    let packed = data;
    if (like.method === 8) {
      packed = deflateRaw(data);
      // Trust nothing: the stream written must inflate back to the same bytes.
      const back = inflateRaw(packed, data.length);
      if (!back.ok) return { ok: false, reason: `internal: compressed ${like.name} does not read back (${back.reason})` };
      for (let i = 0; i < data.length; i += 1) {
        if (back.value[i] !== data[i]) return { ok: false, reason: `internal: compressed ${like.name} reads back differently` };
      }
    } else if (like.method !== 0) {
      return { ok: false, reason: `${like.name} uses unsupported compression method ${like.method}` };
    }
    let header: Uint8Array;
    if (addedName === null) {
      header = archive.slice(like.localOffset, sh.dataStart); // fixed fields, name and extra kept
    } else {
      header = new Uint8Array(30 + addedName.length);
      header.set(archive.subarray(like.localOffset, like.localOffset + 14), 0); // signature, version, flags, method, time, date
      put16(header, 26, addedName.length);
      header.set(addedName, 30);
    }
    const crc = crc32(data);
    const zero = sh.descriptor !== 0 && sh.localZero;
    put32(header, 14, zero ? 0 : crc);
    put32(header, 18, zero ? 0 : packed.length);
    put32(header, 22, zero ? 0 : data.length);
    return { ok: true, value: { header, packed, descriptor: sh.descriptor, crc, size: data.length } };
  };

  interface Planned {
    entry: ZipEntry | null;
    fresh: Rewritten | null;
    newOffset: number;
    length: number;
  }
  const plan: Planned[] = [];
  const recordLength = (r: Rewritten): number => r.header.length + r.packed.length + r.descriptor;
  for (const idx of order) {
    const e = list.entries[idx];
    if (e === gEntry || e === mEntry) {
      const r = rewrite(e, e === gEntry ? gcode : md5Bytes, null);
      if (!r.ok) return r;
      plan.push({ entry: e, fresh: r.value, newOffset: 0, length: recordLength(r.value) });
    } else {
      plan.push({ entry: e, fresh: null, newOffset: 0, length: (extentEnd.get(e) ?? e.localOffset) - e.localOffset });
    }
  }
  const addedName = encodeAscii(`${gEntry.name}.md5`);
  if (mEntry === null) {
    const r = rewrite(gEntry, md5Bytes, addedName);
    if (!r.ok) return r;
    plan.push({ entry: null, fresh: r.value, newOffset: 0, length: recordLength(r.value) });
  }

  let total = 0;
  for (const p of plan) {
    p.newOffset = total;
    total += p.length;
  }
  const centralStart = total;
  for (const p of plan) total += p.entry !== null ? p.entry.centralEnd - p.entry.centralStart : 46 + addedName.length;
  const commentLen = u16(archive, list.eocdOffset + 20);
  total += 22 + commentLen;
  if (total > 0xfffffffe) return { ok: false, reason: 'repacked archive would need ZIP64' };
  for (const p of plan) {
    if (p.fresh !== null && (p.fresh.packed.length > 0xfffffffe || p.fresh.size > 0xfffffffe)) {
      return { ok: false, reason: 'repacked archive would need ZIP64' };
    }
  }

  const out = new Uint8Array(total);
  for (const p of plan) {
    let o = p.newOffset;
    if (p.fresh === null) {
      if (p.entry !== null) out.set(archive.subarray(p.entry.localOffset, p.entry.localOffset + p.length), o);
      continue;
    }
    const r = p.fresh;
    out.set(r.header, o);
    o += r.header.length;
    out.set(r.packed, o);
    o += r.packed.length;
    if (r.descriptor === 16) {
      put32(out, o, SIG_DESCRIPTOR);
      o += 4;
    }
    if (r.descriptor !== 0) {
      put32(out, o, r.crc);
      put32(out, o + 4, r.packed.length);
      put32(out, o + 8, r.size);
    }
  }
  // Central directory, in the original directory order, then any added entry.
  let co = centralStart;
  const byEntry = new Map<ZipEntry, Planned>();
  for (const p of plan) if (p.entry !== null) byEntry.set(p.entry, p);
  for (const e of list.entries) {
    const p = byEntry.get(e);
    if (p === undefined) return { ok: false, reason: 'internal: entry lost while repacking' };
    out.set(archive.subarray(e.centralStart, e.centralEnd), co);
    if (p.fresh !== null) {
      put32(out, co + 16, p.fresh.crc);
      put32(out, co + 20, p.fresh.packed.length);
      put32(out, co + 24, p.fresh.size);
    }
    put32(out, co + 42, p.newOffset);
    co += e.centralEnd - e.centralStart;
  }
  for (const p of plan) {
    if (p.entry !== null || p.fresh === null) continue;
    // Fixed fields (versions, flags, method, time, date, attributes) follow the plate entry; no extra, no comment.
    out.set(archive.subarray(gEntry.centralStart, gEntry.centralStart + 46), co);
    put32(out, co + 16, p.fresh.crc);
    put32(out, co + 20, p.fresh.packed.length);
    put32(out, co + 24, p.fresh.size);
    put16(out, co + 28, addedName.length);
    put16(out, co + 30, 0);
    put16(out, co + 32, 0);
    put32(out, co + 42, p.newOffset);
    out.set(addedName, co + 46);
    co += 46 + addedName.length;
  }
  put32(out, co, SIG_EOCD);
  put16(out, co + 8, plan.length);
  put16(out, co + 10, plan.length);
  put32(out, co + 12, co - centralStart);
  put32(out, co + 16, centralStart);
  put16(out, co + 20, commentLen);
  out.set(archive.subarray(list.eocdOffset + 22, list.eocdOffset + 22 + commentLen), co + 22);
  return { ok: true, value: out };
}
