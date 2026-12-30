// BEA1, shared with BearKit/BearFile.swift. No executable content in a model.
export async function container(bytes) {
  const fail = () => { throw Error('Not a usable bear file'); };
  if (!(bytes instanceof Uint8Array) || bytes.length <= 16) fail();
  const d = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const j = d.getUint32(4, true), z = d.getUint32(8, true), n = d.getUint32(12, true);
  if (d.getUint32(0, true) !== 0x31414542 || !z || !n || n >= 256 * 1048576 || j > 1048576 || 16+j+z !== bytes.length) fail();
  const h = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(16,16+j)));
  const stream = new Blob([bytes.subarray(16+j)]).stream().pipeThrough(new DecompressionStream('deflate-raw')).getReader();
  const raw = new Uint8Array(n); let at = 0;
  try {
    for (;;) {
      const { value, done } = await stream.read(); if (done) break;
      if (at + value.length > n) fail(); raw.set(value, at); at += value.length;
    }
    if (at !== n) fail();
  } finally { await stream.cancel(); }
  const blob = key => {
    const r = h.blobs?.[key];
    if (!Array.isArray(r) || r.length !== 2 || r.some(v => !Number.isSafeInteger(v) || v < 0) || r[0]+r[1] > n) fail();
    return raw.slice(r[0], r[0]+r[1]);
  };
  return { h, blob, fail };
}
export async function readBear(bytes) {
  const { h, blob, fail } = await container(bytes);
  const vertices = blob('vertices'), indices = blob('indices'), morphs = blob('morph');
  if (!Number.isInteger(h.verts) || vertices.length !== h.verts*36 || h.nodes?.length !== 37 || h.morph?.keys?.length !== 8 || morphs.length !== h.morph.count*128) fail();
  if (indices.length % 12) fail();
  const id = new DataView(indices.buffer);
  for (let i=0;i<indices.length;i+=4) if (id.getUint32(i,true) >= h.verts) fail();
  for (const r of Object.values(h.index)) if (r.length !== 2 || r.some(v => !Number.isInteger(v) || v < 0) || (r[0]+r[1])*4 > indices.length) fail();
  const planes = blob('texture'), w = h.tex;
  if (!Number.isInteger(w) || w < 1 || w > 4096 || planes.length !== w*w*4) fail();
  const texture = new Uint8Array(planes.length);
  for (let p=0;p<4;p++) for (let y=0;y<w;y++) {
    let a=0; for (let x=0;x<w;x++) { a=(a+planes[p*w*w+y*w+x])&255; texture[(y*w+x)*4+p]=a; }
  }
  return { h, vertices, indices, morphs, texture };
}
export async function readProps(bytes) {
  const { h, blob, fail } = await container(bytes);
  const vertices = blob('vertices'), indices = blob('indices');
  if (vertices.length !== h.verts*36 || indices.length % 12) fail();
  return { h, vertices, indices };
}
const names = ['biscuit','mochi','purl','pebble','pop','nimbus','bramble','cocoa','fig','luna'];
const cache = new Map();
export function loadBear(id) {
  if (!Number.isInteger(id) || id<1 || id>10) return Promise.reject(Error('Unknown bear'));
  if (!cache.has(id)) {
    // Generated .js data envelopes work with the existing static web file types.
    const file = `${String(id).padStart(2,'0')}-${names[id-1]}`;
    cache.set(id, import(`./models/${file}.js`).then(m => readBear(Uint8Array.from(atob(m.default), c=>c.charCodeAt(0)))).catch(e => { cache.delete(id); throw e; }));
  }
  return cache.get(id);
}
export const loadLibrary = () => import('./models/library.js').then(m => m.default);
