import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {runSkill, trialSkill, synthesizeTargetSkill} from '../index.mjs';
const primitives = {'drone.goto':{}, 'browser.click':{}};
const opts = extra => ({primitives, act:async (op,args) => ({ok:true, op,args}), ...extra});

test('parameters, real receipt, live read-only state and both target profiles', async () => {
  for (const op of Object.keys(primitives)) {
    let state = {count:0, nested:{value:1}};
    const value = await runSkill(`async function run(ctx, params) {
      const before = ctx.state();
      if (!Object.isFrozen(before.nested)) throw Error('mutable');
      const receipt = await ctx.act(params.op, {x:params.x});
      return {receipt, before:before.count, after:ctx.state().count};
    }`, opts({primitives:{[op]:{}}, params:{op,x:7}, state:() => state,
      act:async (actual,args) => { assert.equal(actual,op); state.count++; return {actual,args,real:true}; }}));
    assert.deepEqual(value,{receipt:{actual:op,args:{x:7},real:true},before:0,after:1});
  }
});

test('ambient host facilities absent and intrinsics frozen', async () => {
  assert.deepEqual(await runSkill(`async function run(ctx, params) {
    return [typeof process,typeof require,typeof fetch,typeof fs,typeof console,
      Object.isFrozen(Object.prototype), Object.getPrototypeOf(ctx) === null,
      typeof globalThis.setTimeout];
  }`,opts()), ['undefined','undefined','undefined','undefined','undefined',true,true,'undefined']);
});

test('dynamic code generation and modules refuse', async () => {
  for (const expression of ["eval('1')", "Function('return 1')()", "import('node:fs')"]) {
    await assert.rejects(runSkill(`async function run(ctx, params) { return ${expression}; }`,opts()));
  }
});

test('signature and syntax validation', async () => {
  for (const code of ['function run(ctx, params) {}','async function run(ctx) {}',
    'async function run(ctx, params) {', 'async function run(ctx, params) {}; 1'])
    await assert.rejects(runSkill(code,opts()));
});

test('unadvertised, inherited and recursive operations never reach adapter', async () => {
  let calls=0;
  for (const op of ['unknown','toString','factory.request']) {
    await assert.rejects(runSkill('async function run(ctx, params) { await ctx.act(params.op); }',
      opts({params:{op}, primitives:{'factory.request':{}}, act:()=>{calls++;}})), /Unadvertised/);
  }
  assert.equal(calls,0);
});

test('bounded action rate and telemetry', async () => {
  await assert.rejects(runSkill(`async function run(ctx, params) {
    for (let i=0;i<4;i++) await ctx.act('drone.goto');
  }`,opts({maxActionsPerSecond:2})), /rate/);
  await assert.rejects(runSkill(`async function run(ctx, params) {
    for (let i=0;i<200;i++) ctx.log('note');
  }`,opts()), /Telemetry/);
});

test('persistent skill observes cancellation and callback without late effects', async () => {
  const abort = new AbortController(); let acts=0, observed=false;
  const result = runSkill(`async function run(ctx, params) {
    ctx.onCancel(() => { if (!ctx.signal.aborted || !ctx.cancelled) throw Error('not aborted'); });
    while (!ctx.cancelled) { await ctx.act('drone.goto'); await ctx.sleep(10000); }
  }`,opts({signal:abort.signal,act:async()=>{acts++; observed=true;}}));
  while (!observed) await new Promise(r=>setTimeout(r,5));
  const start=performance.now(); abort.abort();
  await assert.rejects(result,{name:'CancelledError'});
  assert.ok(performance.now()-start < 100);
  await new Promise(r=>setTimeout(r,30)); assert.equal(acts,1);
});

test('CPU loops, including async microtask loops, terminate without blocking host', async () => {
  for (const body of ['while(true) {}','while(true) { await Promise.resolve(); }']) {
    await assert.rejects(runSkill(`async function run(ctx, params) { ${body} }`,opts({tickMs:10})),/timed out/);
  }
});

test('abort preempts a skill waiting on an adapter and propagates adapter signal', async () => {
  const abort=new AbortController(); let seen;
  const promise=runSkill('async function run(ctx, params) { await ctx.act("drone.goto"); }',
    opts({signal:abort.signal,act:async(op,args,{signal})=>{seen=signal; return new Promise(()=>{});}}));
  while(!seen) await new Promise(r=>setTimeout(r,5));
  abort.abort(); await assert.rejects(promise,{name:'CancelledError'}); assert.equal(seen.aborted,true);
});

test('trial passes finite and persistent scripts; refuses no-op and invalid scripts', async () => {
  assert.equal((await trialSkill('async function run(ctx, params) { await ctx.act("drone.goto"); }',
    {primitives})).ok,true);
  const loop=await trialSkill(`async function run(ctx, params) {
    while(!ctx.cancelled) { await ctx.act('drone.goto'); await ctx.sleep(10000); }
  }`,{primitives,timeoutMs:150});
  assert.equal(loop.ok,true); assert.equal(loop.cancelledCleanly,true); assert.equal(loop.actsObserved,1);
  for (const code of ['async function run(ctx, params) {}','nonsense',
    'async function run(ctx, params) { await ctx.act("other"); }'])
    assert.equal((await trialSkill(code,{primitives})).ok,false);
});

test('synthesis helper trials and repairs once through the host port', async () => {
  const requests=[];
  const artifact={kind:'script',target:'js-sandbox-v1',code:'async function run(ctx, params) {}',digest:'sha256:'+createHash('sha256').update('async function run(ctx, params) {}').digest('hex')};
  const port={submitCapability:async req=>{requests.push(req);return {proposal_id:'row',patch:artifact};}};
  let calls=0;
  const result=await synthesizeTargetSkill({port,ticket:'a'.repeat(32),request:{skill_name:'test'},
    targetProfile:{runtime_target:'js-sandbox-v1',primitives},trial:async()=>({ok:++calls===2,error:'😀\u0000'.repeat(2048)})});
  assert.equal(result.trial.ok,true); assert.equal(requests.length,2);
  assert.equal(requests[1].request.trial_feedback.proposal_id,'row');
  assert.ok(Buffer.byteLength(JSON.stringify(requests[1].request.trial_feedback.diagnostics)) <= 4096);
  assert.match(requests[1].ticket,/^[a-f0-9]{32}$/);
  assert.notEqual(requests[1].ticket,requests[0].ticket);
  assert.equal(requests[1].request.ticket,requests[1].ticket);
  await assert.rejects(synthesizeTargetSkill({port,ticket:'a'.repeat(32),request:{},targetProfile:{runtime_target:'js-sandbox-v1'},
    trial:async()=>({ok:false,error:'invalid'})}),/trial failed/);
});
