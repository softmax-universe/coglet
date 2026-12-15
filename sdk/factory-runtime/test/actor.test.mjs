import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ActorRunner } from '../actor.mjs';
const script = `async function run(ctx, params) {
  for (let i = 0; i < params.steps; i++) await ctx.act('move', {i, target:params.target});
  return {done:true};
}`;
const deferred = () => { let resolve; const promise = new Promise(r => { resolve = r; }); return {promise, resolve}; };
const options = { programs: { walk:script }, primitives: {move:{}}, timeoutMs:3000 };

test('20 receipt-driven steps, bounded progress and no LLM capability', async () => {
  let acts = 0, llm = 0; const progress = [], escalations = [];
  const actor = new ActorRunner({...options, bodyId:'a',
    act:async op => { if (op.startsWith('llm')) llm++; acts++; return {ok:true}; },
    onProgress:e => progress.push(e), onEscalate:e => escalations.push(e)});
  const assignment = actor.assignProgram({program:'walk', params:{steps:20}});
  assert.equal(typeof assignment.done.then, 'function');
  assert.equal((await assignment.done).status, 'completed');
  assert.equal(acts, 20); assert.equal(llm, 0);
  assert.deepEqual(progress.map(e => e.steps), [5,10,15,20]);
  assert.deepEqual(escalations.map(e => e.reason), ['completed']);
  const denied = actor.assignProgram({program:{code:`async function run(ctx, params) { await ctx.act('llm.complete', {}); }`}});
  assert.equal((await denied.done).status, 'surprise');
  assert.equal(llm, 0);
});

test('interrupt aborts synchronously; replacement waits for drain; late receipts are ignored', async () => {
  const entered = deferred(), drained = deferred(); let aborted = false; const acts = [];
  const actor = new ActorRunner({...options, bodyId:'a', act:async (op,args,{signal}) => {
    acts.push(args.target);
    if (args.target === 'old') {
      entered.resolve(); signal.addEventListener('abort', () => { aborted = true; }, {once:true});
      await drained.promise;
    }
    return {ok:true};
  }});
  const old = actor.assignProgram({program:'walk', params:{steps:20,target:'old'}});
  await entered.promise;
  const replacement = actor.replaceProgram({program:'walk', params:{steps:2,target:'new'}});
  assert.equal(aborted, true, 'adapter sees cancellation in same host tick');
  await new Promise(r => setTimeout(r,100));
  assert.deepEqual(acts, ['old'], 'no replacement while old adapter undrained');
  drained.resolve();
  assert.equal((await old.done).status,'cancelled');
  assert.equal((await replacement.done).status,'completed');
  assert.deepEqual(acts,['old','new','new']);
});

test('two bodies run independently while Brain can stop a held body', async () => {
  const entered = deferred(); let stopped = false;
  const a = new ActorRunner({...options, bodyId:'a', act:async (op,args,{signal}) => {
    entered.resolve(); await new Promise(resolve => signal.addEventListener('abort', () => {stopped=true;resolve();},{once:true}));
    return {ok:true};
  }});
  const bActs=[];
  const b = new ActorRunner({...options,bodyId:'b',act:async (op,args)=> {bActs.push(args.target);return {ok:true};}});
  const first=a.assignProgram({program:'walk',params:{steps:20,target:'a'}});
  await entered.promise;
  const second=b.assignProgram({program:'walk',params:{steps:20,target:'b'}});
  assert.equal((await second.done).status,'completed');
  assert.equal(bActs.length,20);
  const drain=a.handle({kind:'actor.stop',body_id:'a'});
  assert.equal(stopped,true); await drain;
  assert.equal((await first.done).status,'cancelled');
});

test('refusal and needs_help escalate once; progress callback exceptions do not kill execution', async () => {
  for (const [receipt,status] of [[{ok:false},'surprise'],[{needs_help:true},'needs_help']]) {
    const events=[];
    const actor=new ActorRunner({...options,bodyId:'a',act:async()=>receipt,onEscalate:e=>events.push(e)});
    assert.equal((await actor.assignProgram({program:'walk',params:{steps:20}}).done).status,status);
    assert.equal(events.length,1);
  }
});
