// Application-only data model. No runtime commands or network adapters.
export const MAX_BYTES = 1000000;
export function validate(d) {
  const need = (ok, msg) => { if (!ok) throw Error(msg); };
  const obj = v => v !== null && typeof v === 'object' && !Array.isArray(v);
  const num = v => typeof v === 'number' && Number.isFinite(v) && Math.abs(v) <= 100000;
  const walk = (v, depth = 0) => {
    need(depth <= 24, 'Document too deep');
    if (typeof v === 'string') need(v.length <= 4096, 'Text exceeds 4096 characters');
    if (typeof v === 'number') need(Number.isFinite(v) && Math.abs(v) <= 1e15, 'Invalid numeric value');
    if (v && typeof v === 'object') {
      need(Object.keys(v).length <= 4000, 'Collection too large');
      for (const [k, value] of Object.entries(v)) { need(k.length <= 128, 'Key too long'); walk(value, depth + 1); }
    }
  };
  need(obj(d), 'Document must be an object'); walk(d);
  need(d.schemaVersion === 1, 'schemaVersion must be 1');
  need(d.title === undefined || typeof d.title === 'string', 'Title must be text');
  need(Array.isArray(d.nodes) && d.nodes.length > 0 && d.nodes.length <= 500, 'Expected 1–500 nodes');
  need(Array.isArray(d.edges) && d.edges.length <= 1500, 'Expected at most 1500 edges');
  const types = {world:['device','assembly'], device:['runtime','surface'],runtime:['coglet'],assembly:['assembly','coglet','surface'],surface:[],coglet:[]};
  const ids = new Set();
  const identity = n => { need(obj(n) && typeof n.id === 'string' && n.id.length > 0 && n.id.length <= 128 && !ids.has(n.id), 'IDs must be nonempty and globally unique'); ids.add(n.id); };
  for (const n of d.nodes) {
    identity(n); need(typeof n.kind === 'string' && Object.hasOwn(types,n.kind) && typeof n.label === 'string' && n.label.length, 'Node kind/label required');
    need(n.description === undefined || typeof n.description === 'string', 'Description must be text');
    if(n.preview !== undefined) need(obj(n.preview) && ['caption','expression'].every(k=>n.preview[k]===undefined || typeof n.preview[k]==='string'), 'Preview must be object with text caption/expression');
    need(Array.isArray(n.children) && n.children.every(x => typeof x === 'string') && new Set(n.children).size === n.children.length, 'Children must be unique ID references');
    need(obj(n.position) && num(n.position.x) && num(n.position.y), 'Invalid node position');
    need(['card','mac','phone','dog','hub','mini'].includes(n.visual === undefined ? 'card' : n.visual), 'Unknown visual kind');
    need(['running','stopped','unknown'].includes(n.status === undefined ? 'unknown' : n.status), 'Invalid status');
    need(['connected','disconnected','unknown'].includes(n.connection === undefined ? 'unknown' : n.connection), 'Invalid connection');
  }
  const index = new Map(d.nodes.map(n => [n.id,n]));
  need(index.get(d.root)?.kind === 'world', 'Root must reference world');
  const parents = new Map(d.nodes.map(n => [n.id,[]]));
  for (const n of d.nodes) for (const id of n.children) {
    need(index.has(id) && types[n.kind].includes(index.get(id).kind), 'Invalid containment reference/type'); parents.get(id).push(n);
  }
  const visiting = new Set(), done = new Set();
  function visit(id) { need(!visiting.has(id), 'Containment cycle'); if(done.has(id))return; visiting.add(id); index.get(id).children.forEach(visit); visiting.delete(id); done.add(id); }
  d.nodes.forEach(n => visit(n.id));
  for (const n of d.nodes) {
    const physical = parents.get(n.id).filter(p => p.kind !== 'assembly');
    const expected = {device:'world',runtime:'device',surface:'device',coglet:'runtime'}[n.kind];
    if(expected) need(physical.length === 1 && physical[0].kind === expected,'Each physical node needs exactly one physical owner');
    if(n.kind === 'assembly') need(parents.get(n.id).length > 0,'Assembly needs a parent');
  }
  for(const e of d.edges) { identity(e); need(index.has(e.source) && index.has(e.target),'Edge reference missing'); need(e.label === undefined || typeof e.label === 'string','Edge label must be text'); need(['active','idle','unknown'].includes(e.flow === undefined ? 'unknown' : e.flow),'Invalid edge flow'); }
  const p=d.presence; need(obj(p) && typeof p.known === 'boolean','presence.known required');
  need(Array.isArray(p.present) && p.present.every(x => typeof x === 'string') && new Set(p.present).size === p.present.length,'Presence must be unique IDs');
  need(Number.isInteger(p.limit) && p.limit>=0 && p.limit<=255 && p.present.length<=p.limit,'Presence limit exceeded');
  need(p.attention === null || index.get(p.attention)?.kind === 'coglet','Attention must be coglet or null');
  need(!p.known || p.attention !== null,'Known presence needs attention');
  need(!p.present.includes(p.attention) && p.present.every(id => index.get(id)?.kind === 'coglet'),'Explicit presence must be coglets excluding attention');
  need(obj(d.layout) && Array.isArray(d.layout.regions) && d.layout.regions.length<=100,'layout.regions required; max 100');
  for (const r of d.layout.regions) { identity(r); need(index.has(r.node) && num(r.x) && num(r.y),'Invalid region reference/position'); }
  const regions=new Map(d.layout.regions.map(r=>[r.id,r]));
  for(const r of regions.values()) {
    const seen=new Set([r.id]); let c=r;
    while(c.parent != null) { need(regions.has(c.parent) && !seen.has(c.parent),'Invalid region parent/cycle'); seen.add(c.parent); c=regions.get(c.parent); }
  }
  return d;
}
export function presenceOf(d, id) {
  if(!d.presence.known) return 'unknown';
  if(id === d.presence.attention) return 'attention';
  if(d.presence.present.includes(id)) return 'present';
  const index = new Map(d.nodes.map(n=>[n.id,n]));
  const seen = new Set();
  function any(i) { if(seen.has(i))return false; seen.add(i); return i===d.presence.attention || d.presence.present.includes(i) || index.get(i).children.some(any); }
  return index.get(id).children.some(any) ? 'aggregate' : 'absent';
}
// Reject duplicate keys before JSON.parse can silently discard them.
export function parseTopology(raw) {
  if(new TextEncoder().encode(raw).length>MAX_BYTES)throw Error('File exceeds 1,000,000 bytes');
  let i=0;
  const ws=()=>{while(/\s/.test(raw[i] ?? '') && i<raw.length)i++;};
  const string=()=>{ const start=i++; while(i<raw.length) { if(raw[i]==='\\'){i+=2;continue;} if(raw[i++]==='"')return JSON.parse(raw.slice(start,i)); } throw Error('Unterminated string'); };
  function value(depth=0) {
    if(depth>24)throw Error('Document too deep'); ws();
    if(raw[i]==='"'){string();return;}
    if(raw[i]==='{') { i++;ws();const keys=new Set();if(raw[i]==='}'){i++;return;} for(;;){ws();if(raw[i]!=='"')throw Error('Invalid JSON key');const k=string();if(keys.has(k))throw Error('Duplicate JSON key');keys.add(k);ws();if(raw[i++]!==':')throw Error('Invalid JSON');value(depth+1);ws();const c=raw[i++];if(c==='}')return;if(c!==',')throw Error('Invalid JSON');} }
    if(raw[i]==='[') { i++;ws();if(raw[i]===']'){i++;return;}for(;;){value(depth+1);ws();const c=raw[i++];if(c===']')return;if(c!==',')throw Error('Invalid JSON');} }
    const start=i;while(i<raw.length && !/[\s,\]}]/.test(raw[i]))i++;if(start===i)throw Error('Invalid JSON');
  }
  value();ws();if(i!==raw.length)throw Error('Trailing JSON');
  return validate(JSON.parse(raw));
}
