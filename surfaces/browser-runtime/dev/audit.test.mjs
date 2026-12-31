// First-party client and actual Worker with local-only account/core stand-ins.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { test } from 'node:test';
const runtime = readFileSync(new URL('../web/js/coglet-runtime.js', import.meta.url), 'utf8');
const worker = readFileSync(new URL('../web/js/worker.js', import.meta.url), 'utf8');
function client({ framed = false, connected = true, origin = 'https://account.test' } = {}) {
  const posted = [];
  const context = { URL, TextEncoder, Set, Map, Promise, Error, JSON, clearTimeout, clearInterval, setTimeout, queueMicrotask,
    location: { protocol:'https:', origin },
    document: { querySelector: () => null, addEventListener() {}, querySelectorAll: () => [] },
    addEventListener() {}, Worker: class { constructor() { context.worker = this; } postMessage(m) { posted.push(m); } },
  };
  context.globalThis = context; context.parent = framed ? {} : context;
  const source = runtime.replaceAll('import.meta.url', '"https://account.test/runtime/js/coglet-runtime.js"').replaceAll('export ', '')
    .replace(' reportPage();',' undefined;');
  runInNewContext(`${source}\n globalThis.submit = submitAuditReport; globalThis.emit = emit; globalThis.handlers = handlers;`, context);
  if (connected) context.handlers.status({ event:'connected' });
  return { context, posted };
}
test('only same-origin top-level connected first-party client may submit; generic emits refuse', async () => {
  for (const opts of [{ framed:true }, { connected:false }, { origin:'https://page.test' }]) {
    const { context, posted } = client(opts);
    await assert.rejects(context.submit({}), /first-party/);
    assert.equal(posted.length, 0);
  }
  const { context, posted } = client();
  assert.throws(() => context.emit('page.submit', { target:'babybear-audit' }), /reserved/);
  await assert.rejects(context.submit({ measured_turns:4 }), /measured counts/);
  assert.equal(posted.length, 0);
  const pending = context.submit({ measured_turns:4, covered_sources:1, patches_verified:0, patches_unverified:1, scheduled_receipts:0, unavailable_metrics:[] });
  assert.equal(posted[0].type, 'audit-report');
  assert.deepEqual(Object.keys(posted[0]).sort(), ['reply','text','type']);
  context.handlers.reply({ reply:posted[0].reply, ok:{ admitted:true } });
  assert.equal((await pending).admitted, true);
  const refused = context.submit({ measured_turns:4, covered_sources:1, patches_verified:0, patches_unverified:1, scheduled_receipts:0, unavailable_metrics:[] });
  context.handlers.reply({ reply:posted[1].reply, error:'audit control not admitted' });
  await assert.rejects(refused, /not admitted/);
});
test('actual Worker reserves the control, rechecks account, and ignores ordinary page injection', async () => {
  const start = worker.indexOf('function pageEvent('), end = worker.indexOf('/** One connection,', start);
  const events = [], replies = [];
  let state = 'visitor', reads = 0;
  const context = { crypto:{ randomUUID:()=> 'a-b' }, now:()=>1, TextEncoder, URL, Error, JSON,
    ELSEWHERE:false, runtime:'r1', send:()=>{}, COGORA:new URL('https://account.test'),
    core:{ command:m=>events.push(m) }, coglets:new Map([['face',{ subscriptions:['page.submit'], audit:true }]]),
    run:()=>{}, status:()=>{}, post:m=>replies.push(m),
    fetch:async()=>{ reads++; return { ok:true, json:async()=>({ state }) }; },
  };
  runInNewContext(`${worker.slice(start,end)}\nglobalThis.fromPage = fromPage;`, context);
  context.fromPage.event({kind:'page.submit',payload:{target:'babybear-audit',text:'{}'}});
  assert.equal(events.length,0);
  await context.fromPage['audit-report']({text:'{}',reply:1});
  assert.match(replies.at(-1).error,/not admitted/); assert.equal(events.length,0);
  state = 'account';
  await context.fromPage['audit-report']({text:'{}',reply:2});
  assert.equal(events.length,1); assert.equal(events[0].kind,'page.submit');
  assert.equal(events[0].payload.target,'babybear-audit');
  assert.equal(events[0].payload.text,'{}'); assert.equal(reads,2);
  assert.equal(replies.at(-1).ok.admitted,true);
  context.fromPage.command({request:{op:'deliver',kind:'page.submit',payload:{target:'babybear-audit'}},reply:3});
  assert.match(replies.at(-1).error,/reserved/); assert.equal(events.length,1);
});
test('actual Worker rejects audit admission when the face queue refuses delivery', async () => {
  const start = worker.indexOf('function pageEvent('), end = worker.indexOf('/** One connection,', start);
  const replies = [], statuses = [];
  let deliveries = 0, runs = 0;
  const context = { crypto:{ randomUUID:()=> 'a-b' }, now:()=>1, TextEncoder, URL, Error, JSON,
    ELSEWHERE:false, runtime:'r1', send:()=>{}, COGORA:new URL('https://account.test'),
    core:{ command:m=>{ assert.equal(m.op,'deliver'); deliveries++; throw new Error('event queue full'); } },
    coglets:new Map([['face',{ subscriptions:['page.submit'], audit:true }]]),
    run:()=>{ runs++; }, status:(event, detail)=>statuses.push({event, ...detail}), post:m=>replies.push(m),
    fetch:async()=>({ ok:true, json:async()=>({ state:'account' }) }),
  };
  runInNewContext(`${worker.slice(start,end)}\nglobalThis.fromPage = fromPage;`, context);
  await context.fromPage['audit-report']({text:'{}',reply:4});
  assert.equal(deliveries,1); assert.equal(runs,0);
  assert.equal(replies.length,1); assert.equal(replies[0].reply,4);
  assert.match(replies[0].error,/not admitted/); assert.equal(replies[0].ok,undefined);
  assert.equal(statuses.length,1); assert.equal(statuses[0].event,'refused');
  assert.equal(statuses[0].coglet,'face'); assert.equal(statuses[0].error,'event queue full');
  // Ordinary events retain best-effort refusal reporting, not an uncaught error.
  assert.doesNotThrow(()=>context.fromPage.event({kind:'page.submit',payload:{target:'chat',text:'hello'}}));
  assert.equal(deliveries,2); assert.equal(runs,0); assert.equal(replies.length,1);
});
