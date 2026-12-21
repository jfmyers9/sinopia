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
