import { open, readFile, mkdir, rename, unlink } from 'node:fs/promises';
import { dirname } from 'node:path';
import { createHash } from 'node:crypto';

export function dedupeKey(gap, request) {
  const ops = [...new Set(gap.missingOps ?? [])].sort();
  const semantic = request && typeof request === 'object' ? { skill: request.skill, params: request.params ?? {}, requiredOps: [...new Set(request.requiredOps ?? [])].sort() } : request;
  const canonical = value => Array.isArray(value) ? value.map(canonical) : value && typeof value === 'object' ? Object.fromEntries(Object.keys(value).sort().map(k => [k, canonical(value[k])])) : value;
  const text = typeof request === 'string' ? request : request?.text ?? JSON.stringify(canonical(semantic));
  if (ops.length) return `craftmax:gap:${ops.join('-')}`;
  // Preserve signed coordinates and other semantic punctuation. Only fold
  // cosmetic prose case, whitespace and terminal sentence punctuation.
  const normalized = String(text).normalize('NFKC').toLowerCase().trim().replace(/[.!]+$/, '').replace(/\s+/g, ' ');
  const slug = normalized.replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 80);
  return `craftmax:gap:${slug || 'request'}-${createHash('sha256').update(normalized).digest('hex')}`;
}
async function load(file) {
  try { return JSON.parse(await readFile(file, 'utf8')); }
  catch (e) { if (e.code === 'ENOENT') return { tickets: [] }; throw e; }
}
async function save(file, state) {
  const h = await open(`${file}.tmp`, 'w', 0o600);
  try { await h.writeFile(JSON.stringify(state)); await h.sync(); } finally { await h.close(); }
  await rename(`${file}.tmp`, file);
  const d = await open(dirname(file), 'r');
  try { await d.sync(); } finally { await d.close(); }
}
async function locked(file, fn) {
  await mkdir(dirname(file), { recursive: true, mode: 0o700 });
  // Never steal an unknown delivery owner's lock after a crash.
  const h = await open(`${file}.lock`, 'wx', 0o600);
  try { return await fn(await load(file)); }
  finally { await h.close(); await unlink(`${file}.lock`); }
}
async function jsonFetch(url, options, fetchImpl) {
  const response = await fetchImpl(url, { ...options, signal: AbortSignal.timeout(30000) });
  if (!response.ok) throw new Error(`Factory sink HTTP ${response.status}`);
  return response.json();
}
async function deliver(record, sink, fetchImpl) {
  if (sink.type === 'file') {
    await mkdir(dirname(sink.path), { recursive: true, mode: 0o700 });
    const h = await open(sink.path, 'a', 0o600);
    try { await h.writeFile(`${JSON.stringify(record)}\n`); await h.sync(); } finally { await h.close(); }
    return { id: record.id };
  }
  if (sink.type === 'webhook') {
    return jsonFetch(sink.url, { method: 'POST', headers: { 'Content-Type': 'application/json', ...sink.headers, 'Idempotency-Key': record.dedupe_key }, body: JSON.stringify(record) }, fetchImpl);
  }
  if (sink.type === 'github') {
    if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(sink.repo)) throw new Error('invalid Factory GitHub repo');
    const token = process.env[sink.tokenEnv ?? 'GITHUB_TOKEN'];
    if (!token) throw new Error('Factory GitHub token environment required');
    const issue = await jsonFetch(`https://api.github.com/repos/${sink.repo}/issues`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.github+json', 'Content-Type': 'application/json' }, body: JSON.stringify({ title: `[CraftMax gap] ${record.dedupe_key}`, body: JSON.stringify(record, null, 2) }) }, fetchImpl);
    return { id: issue.number, url: issue.html_url };
  }
  throw new Error('Factory sink type must be file, webhook or github');
}
export async function fileFactoryTicket({ gap, request, worldSummary = {}, advertisedOps = [], sink, stateFile, fetchImpl = globalThis.fetch }) {
  if (!['missing_capability', 'synthesis_failed'].includes(gap?.kind ?? gap?.gap_kind)) throw new Error('invalid Factory gap kind');
  if (!stateFile) throw new Error('persistent Factory stateFile required');
  return locked(stateFile, async state => {
    const dedupe_key = dedupeKey(gap, request);
    const existing = state.tickets.find(t => t.dedupe_key === dedupe_key && t.status !== 'resolved');
    if (existing) {
      if (existing.status === 'submitting') throw new Error('Factory delivery outcome unknown; reconcile pending ticket before retry');
      return { ...existing, duplicate: true };
    }
    const id = `gap-${createHash('sha256').update(dedupe_key).digest('hex').slice(0, 20)}-${state.tickets.length + 1}`;
    const record = { id, dedupe_key, gap_kind: gap.kind ?? gap.gap_kind, gap, request, worldSummary, advertisedOps: [...advertisedOps], missingOps: gap.missingOps ?? [], status: 'submitting' };
    state.tickets.push(record); await save(stateFile, state);
    // A lost remote reply must not create another issue on restart. The retained
    // submitting record requires reconciliation, not an automatic network retry.
    const receipt = await deliver(record, sink, fetchImpl);
    if ((!['string', 'number'].includes(typeof receipt?.id) || String(receipt.id).length === 0) && !receipt?.url) throw new Error('Factory sink must return ticket id or url');
    record.id = receipt.id ?? record.id;
    if (receipt.url) record.url = receipt.url;
    record.status = 'pending'; await save(stateFile, state);
    return { ...record, duplicate: false };
  });
}
export async function refreshFactoryTickets({ stateFile, advertisedOps, notify }) {
  return locked(stateFile, async state => {
    const available = new Set(advertisedOps), resolved = [];
    for (const ticket of state.tickets) {
      if (ticket.status === 'pending' && ticket.gap_kind === 'missing_capability' && ticket.missingOps.length && ticket.missingOps.every(op => available.has(op))) {
        ticket.status = 'resolved'; ticket.notified = false; await save(stateFile, state);
      }
      if (ticket.status === 'resolved' && !ticket.notified) {
        await notify(ticket); ticket.notified = true; await save(stateFile, state); resolved.push(ticket);
      }
    }
    return resolved;
  });
}
