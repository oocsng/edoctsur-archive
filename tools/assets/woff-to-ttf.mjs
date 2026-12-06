// Usage: node tools/assets/woff-to-ttf.mjs <in.woff> <out.ttf>
// Converts a WOFF 1.0 font to an SFNT (TrueType/OpenType) font using Node built-ins only.
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { inflateSync } from 'node:zlib';

function sfntChecksum(buf, start, len) {
  let sum = 0;
  const end = start + ((len + 3) & ~3);
  for (let i = start; i < end; i += 4) {
    sum = (sum + buf.readUInt32BE(i)) >>> 0;
  }
  return sum;
}

export function woffToTtf(buf) {
  if (buf.length < 44 || buf.toString('ascii', 0, 4) !== 'wOFF') {
    throw new Error('not a WOFF 1.0 file');
  }
  const flavor = buf.readUInt32BE(4);
  const numTables = buf.readUInt16BE(12);
  const totalSfntSize = buf.readUInt32BE(16);
  if (numTables === 0 || 44 + numTables * 20 > buf.length) {
    throw new Error(`invalid WOFF table count: ${numTables}`);
  }

  const tables = [];
  for (let i = 0; i < numTables; i++) {
    const off = 44 + i * 20;
    const tag = buf.subarray(off, off + 4);
    const offset = buf.readUInt32BE(off + 4);
    const compLength = buf.readUInt32BE(off + 8);
    const origLength = buf.readUInt32BE(off + 12);
    const origChecksum = buf.readUInt32BE(off + 16);
    if (offset + compLength > buf.length || compLength > origLength) {
      throw new Error(`invalid table bounds for ${tag.toString('ascii')}`);
    }
    const slice = buf.subarray(offset, offset + compLength);
    const data = compLength < origLength ? inflateSync(slice) : Buffer.from(slice);
    if (data.length !== origLength) {
      throw new Error(`inflated length mismatch for ${tag.toString('ascii')}: ${data.length} != ${origLength}`);
    }
    tables.push({ tag, tagStr: tag.toString('ascii'), data, origLength, origChecksum });
  }
  tables.sort((a, b) => Buffer.compare(a.tag, b.tag));

  const headerSize = 12 + numTables * 16;
  let totalSize = headerSize;
  for (const t of tables) totalSize += (t.origLength + 3) & ~3;
  if (totalSfntSize && totalSize !== totalSfntSize) {
    throw new Error(`sfnt size mismatch: computed ${totalSize}, header says ${totalSfntSize}`);
  }

  const out = Buffer.alloc(totalSize);
  const entrySelector = Math.floor(Math.log2(numTables));
  const searchRange = (1 << entrySelector) * 16;
  const rangeShift = numTables * 16 - searchRange;

  out.writeUInt32BE(flavor, 0);
  out.writeUInt16BE(numTables, 4);
  out.writeUInt16BE(searchRange, 6);
  out.writeUInt16BE(entrySelector, 8);
  out.writeUInt16BE(rangeShift, 10);

  let dataOff = headerSize;
  let headOff = -1;
  for (let i = 0; i < tables.length; i++) {
    const t = tables[i];
    t.data.copy(out, dataOff);
    if (t.tagStr === 'head') {
      headOff = dataOff;
      out.writeUInt32BE(0, headOff + 8); // zero checkSumAdjustment before checksumming
    }
    const computed = sfntChecksum(out, dataOff, t.origLength);
    if (computed !== t.origChecksum) {
      throw new Error(`checksum mismatch for ${t.tagStr}: 0x${computed.toString(16)} != 0x${t.origChecksum.toString(16)}`);
    }
    const recOff = 12 + i * 16;
    t.tag.copy(out, recOff);
    out.writeUInt32BE(t.origChecksum, recOff + 4);
    out.writeUInt32BE(dataOff, recOff + 8);
    out.writeUInt32BE(t.origLength, recOff + 12);
    dataOff += (t.origLength + 3) & ~3;
  }

  if (headOff !== -1) {
    const fontSum = sfntChecksum(out, 0, out.length);
    out.writeUInt32BE((0xb1b0afba - fontSum) >>> 0, headOff + 8);
  }
  return out;
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  const [input, output] = process.argv.slice(2);
  if (!input || !output) {
    console.error('usage: woff-to-ttf.mjs <in.woff> <out.ttf>');
    process.exit(2);
  }
  const ttf = woffToTtf(readFileSync(input));
  writeFileSync(output, ttf);
  console.log(`${input} -> ${output} (${ttf.length} bytes)`);
}
