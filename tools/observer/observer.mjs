#!/usr/bin/env node
import { readFile, mkdir, writeFile, rename } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { evaluateEpisode, scorecardMarkdown, timestamp } from './scorecard.mjs';
export { evaluateEpisode, scorecardMarkdown } from './scorecard.mjs';

// SSE's CR, LF and CRLF are all line endings, even across UTF-8 chunks.
export async function consumeSSE(body, onFrame, { maxFrameBytes = 1024 * 1024 } = {}) {
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let line = '', data = [], type = 'message', afterCR = false, size = 0;
  const endLine = async () => {
    if (!line) {
      if (data.length) await onFrame(type, JSON.parse(data.join('\n')));
      data = []; type = 'message'; size = 0;
    } else if (!line.startsWith(':')) {
      const colon = line.indexOf(':'), field = colon < 0 ? line : line.slice(0, colon);
      const value = colon < 0 ? '' : line.slice(colon + 1).replace(/^ /, '');
      if (field === 'data') data.push(value);
      if (field === 'event') type = value || 'message';
    }
    line = '';
  };
  for await (const chunk of body) {
    const text = decoder.decode(chunk, { stream: true });
    for (const char of text) {
      if (afterCR && char === '\n') { afterCR = false; continue; }
      afterCR = false;
      size += Buffer.byteLength(char);
      if (size > maxFrameBytes) throw Error('SSE frame exceeds byte budget');
      if (char === '\r' || char === '\n') { await endLine(); afterCR = char === '\r'; }
      else line += char;
    }
  }
  decoder.decode();
  if (line || data.length) throw Error('truncated SSE frame');
}

export async function readJSONL(path, { allowPartial = false } = {}) {
  if (!path) return [];
  const text = await readFile(path, 'utf8'), lines = text.split('\n');
  if (allowPartial && !text.endsWith('\n')) lines.pop();
  return lines.filter(l => l.trim()).map((line, i) => {
    try { return JSON.parse(line); } catch { throw Error(`invalid JSONL row ${i + 1} in ${path}`); }
  });
}

export function attachSnapshot(episode, snapshot) {
  episode.initial ??= snapshot;
  const session = snapshot.server_session ?? '';
  for (const e of snapshot.recent_events ?? []) {
    const at = timestamp(e.time ?? e.at);
    if (Number.isFinite(at) && at >= timestamp(episode.startedAt)) episode.events.push({ ...e, server_session: session });
  }
  for (const c of snapshot.coglets ?? []) episode.events.push({ type: 'coglet.status', data: c });
}

export async function writeScorecard(episode, out) {
  const card = evaluateEpisode(episode);
  await mkdir(out, { recursive: true, mode: 0o700 });
  for (const [name, content] of [['episode.json', JSON.stringify(episode, null, 2)],
    ['scorecard.json', JSON.stringify(card, null, 2)], ['scorecard.md', scorecardMarkdown(card)]]) {
    const path = join(out, name), temp = `${path}.${randomUUID()}.next`;
    await writeFile(temp, content + '\n', { mode: 0o600, flag: 'wx' });
    await rename(temp, path);
  }
  return card;
}

export async function observeLive({ url, durationMs = 60000, signal, id = randomUUID(),
  usageFile, traceFile, out, inspect, expectedCoglets, parityChecks, now = Date.now, maxEvents = 100000 }) {
  if (!Number.isFinite(durationMs) || durationMs <= 0) throw Error('duration must be positive');
  const endpoint = new URL(url);
  if (!['http:', 'https:'].includes(endpoint.protocol) || endpoint.username || endpoint.password) throw Error('invalid stream URL');
  const controller = new AbortController(), stop = () => controller.abort();
  const episode = { version: 1, id, runId: id, mode: 'live', startedAt: now(), events: [], usage: [],
    observerErrors: [], expectedCoglets, parityChecks };
  signal?.addEventListener('abort', stop, { once: true });
  if (signal?.aborted) stop();
  const timer = setTimeout(stop, durationMs);
  let session = '', snapshots = 0;
  try {
    timer.unref?.();
    const response = await fetch(endpoint, { signal: controller.signal, redirect: 'error' });
    if (!response.ok || !response.headers.get('content-type')?.includes('text/event-stream'))
      throw Error(`stream HTTP ${response.status}: expected text/event-stream`);
    await consumeSSE(response.body, async (type, data) => {
      if (type === 'snapshot') {
        if (snapshots++) episode.observerErrors.push('second snapshot: possible coverage gap');
        session = data.server_session ?? '';
        attachSnapshot(episode, data);
      } else {
        const envelope = typeof data.type === 'string' ? data : { type, data };
        episode.events.push({ ...envelope, server_session: session });
      }
      if (episode.events.length > maxEvents) throw Error('event budget exceeded');
    });
    if (!controller.signal.aborted) episode.observerErrors.push('stream closed early: coverage gap');
  } catch (error) {
    // Abort is expected only for the scheduled observation boundary, not manual cancellation.
    if (!controller.signal.aborted) episode.observerErrors.push(error.message);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', stop);
    episode.endedAt = now();
  }
  if (signal?.aborted) episode.observerErrors.push('observation cancelled');
  for (const [key, path] of [['usage', usageFile], ['trace', traceFile]]) {
    try {
      const rows = await readJSONL(path, { allowPartial: true });
      if (key === 'usage') episode.usage = rows;
      else episode.events.push(...rows);
    } catch (error) { episode.observerErrors.push(error.message); }
  }
  if (inspect) {
    try { episode.ui = await inspect(endpoint); }
    catch (error) { episode.observerErrors.push(`S8 audit: ${error.message}`); }
  }
  return { episode, card: out ? await writeScorecard(episode, out) : evaluateEpisode(episode) };
}

export async function main(args = process.argv.slice(2)) {
  const { values } = parseArgs({ args, options: {
    episode: { type: 'string' }, url: { type: 'string' }, out: { type: 'string', default: 'observer-scorecard' },
    trace: { type: 'string' }, usage: { type: 'string' }, ui: { type: 'string' },
    'duration-s': { type: 'string', default: '60' }, id: { type: 'string' }, help: { type: 'boolean' },
  } });
  if (values.help) {
    console.log('observer.mjs (--episode episode.json | --url SSE_URL) [--trace trace.jsonl] [--usage usage.jsonl] [--ui S8.json] [--out dir] [--duration-s 60] [--id ID]');
    return;
  }
  if (!!values.episode === !!values.url) throw Error('choose exactly one of --episode or --url');
  const ui = values.ui ? JSON.parse(await readFile(values.ui, 'utf8')) : undefined;
  let card;
  if (values.episode) {
    const episode = JSON.parse(await readFile(values.episode, 'utf8'));
    if (values.trace) episode.events.push(...await readJSONL(values.trace));
    if (values.usage) episode.usage = await readJSONL(values.usage);
    if (ui) episode.ui = ui;
    card = await writeScorecard(episode, values.out);
  } else {
    const abort = new AbortController(), stop = () => abort.abort();
    process.once('SIGINT', stop); process.once('SIGTERM', stop);
    try {
      ({ card } = await observeLive({ url: values.url, out: values.out, id: values.id,
        durationMs: Number(values['duration-s']) * 1000, usageFile: values.usage, traceFile: values.trace,
        inspect: ui ? async () => ui : undefined, signal: abort.signal }));
    } finally { process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop); }
  }
  console.log(`${card.status}: ${join(values.out, 'scorecard.json')}`);
  process.exitCode = card.passed ? 0 : card.status === 'incomplete' ? 2 : 1;
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href)
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
