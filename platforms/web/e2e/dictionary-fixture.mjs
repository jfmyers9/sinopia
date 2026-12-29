import { constants, crc32, deflateRawSync } from 'node:zlib';

export function dictionary(name, prefix) {
  const index = [];
  const data = [];
  let offset = 0;
  for (const key of ['Reader’s', 'sea', 'tide', 'ÉCOLE']) {
    const bytes = Buffer.from(prefix + ' ' + key);
    const fields = Buffer.alloc(8);
    fields.writeUInt32BE(offset);
    fields.writeUInt32BE(bytes.length, 4);
    index.push(Buffer.from(key + '\0'), fields);
    data.push(bytes);
    offset += bytes.length;
  }
  const idx = Buffer.concat(index);
  const ifo = Buffer.from("StarDict's dict ifo file\nversion=3.0.0\nwordcount=4\nidxfilesize=" +
    idx.length + '\nbookname=' + name + '\nsametypesequence=m\n');
  return Object.entries({ ifo, idx, dict: Buffer.concat(data) }).map(([ext, buffer]) => ({
    name: name + '.' + ext, mimeType: 'application/octet-stream', buffer,
  }));
}

// Independent deflate chunks and a DictZip random-access (RA) table.
function dictzip(input) {
  const width = 8192;
  const blocks = [];
  for (let at = 0; at < input.length; at += width) {
    blocks.push(deflateRawSync(input.subarray(at, at + width), { finishFlush: constants.Z_FULL_FLUSH }));
  }
  const header = Buffer.from([31, 139, 8, 4, 0, 0, 0, 0, 0, 3]);
  const extra = Buffer.alloc(12 + blocks.length * 2);
  extra.writeUInt16LE(extra.length - 2);
  extra.write('RA', 2);
  extra.writeUInt16LE(extra.length - 6, 4);
  extra.writeUInt16LE(1, 6);
  extra.writeUInt16LE(width, 8);
  extra.writeUInt16LE(blocks.length, 10);
  blocks.forEach((block, i) => extra.writeUInt16LE(block.length, 12 + i * 2));
  const trailer = Buffer.alloc(8);
  trailer.writeUInt32LE(crc32(input));
  trailer.writeUInt32LE(input.length, 4);
  return Buffer.concat([header, extra, ...blocks, Buffer.from([3, 0]), trailer]);
}

export function compressedDictionary(body) {
  const data = Buffer.from(body);
  const idx = Buffer.alloc(12);
  idx.write('sea');
  idx.writeUInt32BE(data.length, 8);
  const ifo = Buffer.from("StarDict's dict ifo file\nversion=3.0.0\nwordcount=1\nidxfilesize=12\n" +
    'bookname=Coast\nsametypesequence=h\nsynwordcount=1\n');
  const syn = Buffer.from('ocean\0\0\0\0\0');
  return Object.entries({ syn, 'dict.dz': dictzip(data), ifo, idx }).map(([ext, buffer]) => ({
    name: 'Coast.' + ext, mimeType: 'application/octet-stream', buffer,
  }));
}
