import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { consumeSSE, readJSONL, writeScorecard, observeLive } from '../observer.mjs';
const fixture = async () => JSON.parse(await readFile(new URL('./fixtures/passing.json', import.meta.url)));
async function* chunks(text) { for (const byte of Buffer.from(text)) yield Uint8Array.of(byte); }
test('SSE handles fragmented CRLF, CR, Unicode, comments and multiline JSON', async () => {
  const frames = [];
  await consumeSSE(chunks(': comment\r\nevent: trace\r\ndata: {"type":\r\ndata: "λ"}\r\n\r\nevent: error\rdata: {}\r\r'),
    (type, data) => frames.push({type,data}));
  assert.deepEqual(frames, [{type:'trace',data:{type:'λ'}},{type:'error',data:{}}]);
  await assert.rejects(consumeSSE(chunks('data: {}\n'), () => {}), /truncated/);
  await assert.rejects(consumeSSE(chunks('data: invalid\n\n'), () => {}), /JSON/);
  await assert.rejects(consumeSSE(chunks('data: {}\n\n'), () => {}, {maxFrameBytes:3}), /budget/);
});
test('JSONL strict replay, live partial rows, and private scorecard artifacts', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'observer-'));
  t.after(() => rm(dir, {recursive:true,force:true}));
  const file = join(dir, 'usage.jsonl');
  await writeFile(file, '{"timestamp":100,"prompt_tokens":30}\n{"partial":');
  assert.equal((await readJSONL(file, {allowPartial:true})).length, 1);
  await assert.rejects(readJSONL(file), /row 2/);
  await writeFile(file, '{}');
  assert.deepEqual(await readJSONL(file), [{}]);
  await writeFile(file, 'bad\n');
  await assert.rejects(readJSONL(file, {allowPartial:true}), /row 1/);
  const card = await writeScorecard(await fixture(), dir);
  assert.equal(card.status, 'pass');
  assert.equal(JSON.parse(await readFile(join(dir,'scorecard.json'))).schema, 'coglet-episode-scorecard/v1');
  assert.match(await readFile(join(dir,'scorecard.md'),'utf8'), /S8 UI/);
});
test('loopback live SSE with generic topology, usage, trace and audit hook', {timeout:10000}, async t => {
  const episode = await fixture();
  const dir = await mkdtemp(join(tmpdir(), 'observer-live-'));
  t.after(() => rm(dir,{recursive:true,force:true}));
  const usage = join(dir,'usage.jsonl'), trace = join(dir,'trace.jsonl');
  await writeFile(usage, JSON.stringify(episode.usage[0])+'\n');
  await writeFile(trace, JSON.stringify({id:'trace',type:'trace.action',data:{phase:'result',ok:true}})+'\n');
  const frames = Buffer.from([
    'event: snapshot\ndata: '+JSON.stringify(episode.initial)+'\n\n',
    ...episode.events.map(event => 'event: '+event.type+'\ndata: '+JSON.stringify(event)+'\n\n'),
  ].join(''));
  const server = createServer((req,res) => {
    res.writeHead(200, {'content-type':'text/event-stream'});
    res.write(frames);
  });
  t.after(() => {server.closeAllConnections(); server.close();});
  server.listen(0,'127.0.0.1'); await once(server,'listening');
  const durationMs = episode.endedAt - episode.startedAt;
  t.mock.timers.enable({apis:['setTimeout', 'Date'], now:episode.startedAt});
  const fetchHTTP = globalThis.fetch;
  t.mock.method(globalThis, 'fetch', async (...args) => {
    const response = await fetchHTTP(...args);
    const body = response.body;
    async function* observedStream() {
      let received = 0;
      for await (const chunk of body) {
        yield chunk;
        received += chunk.byteLength;
        if (received === frames.length) t.mock.timers.tick(durationMs);
      }
    }
    return {ok:response.ok, headers:response.headers, body:observedStream()};
  });
  const result = await observeLive({url:`http://127.0.0.1:${server.address().port}/events`,
    durationMs, usageFile:usage,traceFile:trace,
    inspect: async () => episode.ui, out:dir});
  assert.equal(result.card.status, 'pass');
  assert.equal(result.card.coverage.events, 4);
});
test('early EOF, observer failures and cancellation cannot pass', async t => {
  const server = createServer((req,res) => {res.writeHead(200, {'content-type':'text/event-stream'});res.end('data: {}\n\n');});
  t.after(() => server.close());
  server.listen(0,'127.0.0.1'); await once(server,'listening');
  const result = await observeLive({url:`http://127.0.0.1:${server.address().port}`,durationMs:1000,
    inspect:async () => {throw Error('audit failed');}});
  assert.equal(result.card.status,'fail');
  assert.ok(result.episode.observerErrors.some(e => e.includes('early')));
  assert.ok(result.episode.observerErrors.some(e => e.includes('audit failed')));
  const abort = new AbortController(); abort.abort();
  const cancelled = await observeLive({url:`http://127.0.0.1:${server.address().port}`,signal:abort.signal});
  assert.equal(cancelled.card.status,'fail');
});
