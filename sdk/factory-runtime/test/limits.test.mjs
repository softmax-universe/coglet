import test from 'node:test';
import assert from 'node:assert/strict';
import {runSkill, trialSkill} from '../index.mjs';
const primitives = {move:{}};
const options = extra => ({primitives, act:async()=>({ok:true}), ...extra});

test('global intrinsic bindings cannot replace snapshot freezing', async () => {
  assert.equal(await runSkill(`async function run(ctx, params) {
    const original=Object;
    try { globalThis.Object={isFrozen:()=>true}; } catch {}
    await ctx.act('move');
    return globalThis.Object === original && original.isFrozen(ctx.state().nested);
  }`,options({state:()=>({nested:{x:1}})})),true);
});

test('pre-aborted invocation never dispatches', async () => {
  let calls=0; const abort=new AbortController(); abort.abort();
  await assert.rejects(runSkill('async function run(ctx, params) { await ctx.act("move"); }',
    options({signal:abort.signal,act:()=>{calls++;}})), {name:'CancelledError'});
  assert.equal(calls,0);
});

test('read-only parameters and receipts cannot mutate host data', async () => {
  const params={nested:{x:1}}, receipt={nested:{x:2}};
  const result=await runSkill(`async function run(ctx, params) {
    const receipt=await ctx.act('move');
    return [Object.isFrozen(params.nested),Object.isFrozen(receipt.nested)];
  }`,options({params,act:async()=>receipt}));
  assert.deepEqual(result,[true,true]); assert.equal(params.nested.x,1); assert.equal(receipt.nested.x,2);
});

test('CPU loop in cancellation callback is forcibly preempted, not a clean trial', async () => {
  const report=await trialSkill(`async function run(ctx, params) {
    ctx.onCancel(() => { while(true) {} });
    await ctx.act('move'); await ctx.sleep(10000);
  }`,{primitives,timeoutMs:100});
  assert.equal(report.ok,false); assert.equal(report.cancelledCleanly,false); assert.equal(report.actsObserved,1);
});

test('cooperative cancellation callback runs and immediate act check throws', async () => {
  const report=await trialSkill(`async function run(ctx, params) {
    let called=false;
    ctx.onCancel(() => { called=true; });
    await ctx.act('move');
    try { await ctx.sleep(10000); } catch (e) {
      if (!called || e.name !== 'CancelledError' || !ctx.signal.aborted) throw Error('bad cancellation');
      let refused=false;
      try { ctx.act('move'); } catch(e) { refused=e.name==='CancelledError'; }
      if (!refused) throw Error('late act allowed');
    }
  }`,{primitives,timeoutMs:100});
  assert.equal(report.ok,true); assert.equal(report.actsObserved,1);
});

test('total action budget is separate from per-second guard', async () => {
  await assert.rejects(runSkill(`async function run(ctx, params) {
    await ctx.act('move'); await ctx.act('move');
  }`,options({maxActs:1})),/budget/);
});

test('unawaited disallowed actions still fail the invocation', async () => {
  await assert.rejects(runSkill(`async function run(ctx, params) {
    ctx.act('not-advertised');
  }`,options()),/Unadvertised/);
});

test('guest accessors and oversized results remain bounded inside the worker', async () => {
  await assert.rejects(runSkill(`async function run(ctx, params) {
    return {toJSON() { while(true) {} }};
  }`,options({tickMs:10})),/timed out/);
  await assert.rejects(runSkill(`async function run(ctx, params) {
    return 'x'.repeat(70000);
  }`,options()),/Result limit/);
});

test('finite deadline stops pending promises and adapter errors reject', async () => {
  await assert.rejects(runSkill('async function run(ctx, params) { await new Promise(()=>{}); }',
    options({timeoutMs:200})),/deadline/);
  await assert.rejects(runSkill('async function run(ctx, params) { await ctx.act("move"); }',
    options({act:async()=>{throw Error('adapter refused');}})),/adapter refused/);
});
