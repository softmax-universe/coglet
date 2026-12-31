import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
const source = readFileSync(new URL('../web/js/stored-audit.js', import.meta.url), 'utf8');
const { submitStoredAuditReport: submit } = await import(`data:text/javascript,${encodeURIComponent(source)}`);
const path = '/user/example/audit-observer';
const report = { measured_turns:4, covered_sources:1, patches_verified:0, patches_unverified:1, scheduled_receipts:0, unavailable_metrics:[] };
const state = n => ({ ok:true, json:async()=>({ files:n === null ? {} : {'/data/talk.json':btoa(`{"past":[],"asked":${n},"open":null}`)} }) });
test('reconnected clients use stored state, never runtime or tab counters', async () => {
  const posted = [];
  let n = '0';
  const request = async (url, options) => {
    assert.equal(url, `/v1/coglets${path}:${options.method === 'GET' ? 'state' : 'event'}`);
    if (options.method === 'GET') return state(n);
    const body = JSON.parse(options.body); posted.push(body);
    assert.deepEqual(Object.keys(body).sort(), ['kind','payload','wait']);
    assert.equal(body.kind, 'page.submit');
    assert.equal(body.payload.target, 'babybear-audit');
    return {ok:true};
  };
  assert.equal((await submit(request, path, report)).number, '1');
  n = '1'; // committed by serialized guest, not by this client
  assert.equal((await submit(request, path, report)).number, '2');
  n = '9007199254740993';
  assert.equal((await submit(request, path, report)).number, '9007199254740994');
  assert.match(posted.at(-1).payload.text, /"expected_number":9007199254740994/);
});
test('concurrent tabs carry the same CAS expectation, with no client identity field', async () => {
  const controls = [];
  const request = async (_, o) => {
    if (o.method === 'GET') return state('4');
    controls.push(JSON.parse(JSON.parse(o.body).payload.text)); return {ok:true};
  };
  await Promise.all([submit(request,path,report), submit(request,path,report)]);
  assert.deepEqual(controls.map(c=>c.expected_number), [5,5]);
  assert.deepEqual(Object.keys(controls[0]).sort(), ['audit_report','expected_number']);
});
test('absent/unknown counts and corrupt/exhausted state refuse; loss never retries', async () => {
  for (const r of [{}, {...report, covered_sources:null}, {...report, unknown:1}]) {
    await assert.rejects(submit(()=>assert.fail('no HTTP'),path,r), /measured counts/);
  }
  for (const p of ['/user/example/runtimes/one/babybear','/user/example/../other']) {
    await assert.rejects(submit(()=>assert.fail('no HTTP'),p,report), /stored observer/);
  }
  await assert.rejects(submit(async()=>state('18446744073709551615'),path,report), /exhausted/);
  await assert.rejects(submit(async()=>({ok:true,json:async()=>({files:{'/data/talk.json':btoa('{}')}})}),path,report), /counter/);
  let sends = 0;
  const lost = await submit(async(_,o)=>{
    if(o.method === 'GET') return state(null);
    sends++; throw new Error('disconnected');
  },path,report);
  assert.equal(sends,1); assert.equal(lost.admission,'unknown'); assert.equal(lost.delivery,'unknown');
});
