import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readdir, writeFile, rm, unlink, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { classifyRequest } from '../gap-classifier.mjs';
import { sandboxSkill, validateSkillSource } from '../skill-sandbox.mjs';
import { synthesizeSkill, fixtureProvider, createLLMProvider } from '../synthesizer.mjs';
import { reloadSynthesizedSkills, skills, loadPhraseIndex } from '../library.mjs';
import { skillRequest } from '../skill-recall.js';
import { commandTask, runPolicy } from '../policy.mjs';
import { MinecraftRunner } from '../runner.mjs';
import { FixtureAide, config } from './fixture.mjs';
const ops = ['mc.goto', 'mc.collect'];
const auth = { owner: config.owner, requester: config.owner };
function source(id = 'visit-mark', body = `
  if (obs.act) {
    if (obs.act.status !== 'done') return {failed:'navigation failed'};
    if (obs.own.pos.x === 7 && obs.own.pos.z === 3) return {done:true};
    return {failed:'position mismatch'};
  }
  return {act:{kind:'goto', x:7, y:64, z:3, tag:'visit'}};
`) {
  return `export default { id: '${id}', description: 'Visit the marked location', requiredOps: ['mc.goto'], phrases: ['visit marker'], step(obs, mem) { ${body} } };`;
}
const simulator = async () => ({ io: new FixtureAide(), config: structuredClone(config), verify: ({io}) => io.position.x === 7 && io.position.z === 3 });
async function temp(t) { const dir = await mkdtemp(join(tmpdir(),'cg1-')); t.after(() => rm(dir,{recursive:true,force:true})); return dir; }
async function reset(t) { const empty = await temp(t); await reloadSynthesizedSkills({synthesizedDir:empty}); }

test('classifier: matched, missing strategy, body capability and rough hit intent mismatch; inputs are pure', () => {
  const input = {request:'go to 7 64 3', recallResult:{skill:'go-to'}, advertisedOps:ops, skills};
  const before = JSON.stringify(input);
  assert.deepEqual(classifyRequest(input), {kind:'matched',skillId:'go-to'});
  assert.equal(JSON.stringify(input),before);
  assert.equal(classifyRequest({...input, request:'gather logs and go to the marker', recallResult:null}).kind,'missing_skill');
  assert.equal(classifyRequest({...input, recallResult:{skill:'go-to',coversIntent:false}}).kind,'missing_skill');
  for (const request of ['trade with villagers','ride a horse','mc.fly to the moon']) {
    const gap = classifyRequest({...input,request});
    assert.equal(gap.kind,'missing_capability'); assert.equal(gap.targetRepo,'softmax-universe/craftmax'); assert.ok(gap.missingOps.length);
  }
  assert.deepEqual(classifyRequest({...input,advertisedOps:[]}).missingOps,['mc.goto']);
  assert.equal(classifyRequest({...input,recallResult:{skill:'not-a-skill'}}).kind,'missing_skill');
  assert.equal(classifyRequest({...input,request:'gather logs',recallResult:{skill:'go-to'}}).kind,'missing_skill');
  assert.equal(classifyRequest({...input,request:'unknown request',recallResult:null}).kind,'missing_skill');
});

test('explicitly rejected recall cannot add unrelated missing body capabilities', () => {
  for (const request of ['collect marker log', {text:'collect marker log', requiredOps:['mc.collect']}]) {
    const input = {request, advertisedOps:['mc.collect'], skills};
    const actual = classifyRequest({...input, recallResult:{skill:'go-to', coversIntent:false}});
    assert.deepEqual(actual, classifyRequest({...input, recallResult:null}));
    assert.equal(actual.kind, 'missing_skill');
    assert.deepEqual(actual.requiredOps, ['mc.collect']);
  }
});

for (const bad of [
  ...['fs','node:fs','node:path','child_process','net','http','https','./other.mjs'].map(name => `import x from '${name}'; ${source()}`),
  source('bad', `eval('1'); return {done:true};`),
  source('bad', `const f = Function; return {done:true};`),
  source('bad', `process.exit(); return {done:true};`),
  source('bad', `fetch('https://example.com'); return {done:true};`),
  source('bad', `const x = obs['constr'+'uctor']; return {done:true};`),
  source('bad', `const x = obs.constructor; return {done:true};`),
  source('bad', `const x = {__proto__:obs}; return {done:true};`),
  source('bad', `while(true) {} return {done:true};`),
  source('bad', `return {act:{kind:'trade'}};`),
  source('bad', `return {act:{kind:obs.task.skill}};`),
  source('bad', `return {act:obs.act};`),
  source('bad', `return {act:{kind:'goto', ...obs}};`),
  source('bad', `return {get done(){return true}};`),
  source('bad', `return {done:true,done:false};`),
  source('bad', `if(false) { const x = process; } return {done:true};`),
  source().replace("['mc.goto']", "['mc.trade']"),
  source().replace("'visit-mark'", "'../../outside'"),
]) test(`static safety refuses before any simulator or write: ${bad.slice(0,80)}`, async t => {
  assert.throws(() => validateSkillSource(bad,ops));
  let simulations = 0;
  const dir = await temp(t);
  const result = await synthesizeSkill({request:'test',advertisedOps:ops,provider:fixtureProvider([bad]),simulator:async () => { simulations++; return simulator(); },synthesizedDir:dir});
  assert.equal(result.kind,'synthesis_failed'); assert.equal(result.attempts,2);
  assert.equal(simulations,0); assert.deepEqual(await readdir(dir),[]);
});

test('sandbox named exports, deterministic memory, input isolation and runtime shape validation', () => {
  const named = `export const id='counter'; export const description='counter'; export const requiredOps=[]; export function step(obs,mem) { mem.n = (mem.n ?? 0) + 1; obs.changed = true; if(mem.n > 1) return {done:true}; return {}; }`;
  const skill = sandboxSkill(named,[]), obs={}, mem={};
  assert.deepEqual(skill.policy(obs,mem),{}); assert.deepEqual(mem,{n:1}); assert.deepEqual(obs,{});
  assert.deepEqual(skill.policy(obs,mem),{done:true});
  assert.throws(() => sandboxSkill(source('bad',"return {act:{kind:'goto',x:0.5,y:64,z:0}};"),ops).policy({},{}));
  assert.throws(() => sandboxSkill(source('bad','return {done:"yes"};'),ops).policy({},{}));
  assert.throws(() => sandboxSkill(source('bad','return {done:true,failed:"oops"};'),ops).policy({},{}));
});

test('simulation gate rejects crashes, nontermination, false objectives and failed receipts; no writes', async t => {
  const dir = await temp(t);
  for (const [body, factory] of [
    ['return {};',simulator],
    ['const x=obs.missing.value; return {done:true};',simulator],
    ['return {done:true};',simulator],
    [undefined, async () => { const f=await simulator(); f.io.failures.push({status:'failed',code:'no_path',note:'fixture',evidence:{}}); return f; }],
  ]) {
    const result = await synthesizeSkill({request:'visit',advertisedOps:ops,provider:fixtureProvider([source('failed-sim',body)]),simulator:factory,synthesizedDir:dir,maxTicks:4});
    assert.equal(result.kind,'synthesis_failed',JSON.stringify(result));
    assert.equal(result.failures[0].stage,'simulation'); assert.deepEqual(await readdir(dir),[]);
  }
});

test('bounded provider timeout/retries and real LLM hook receives contract and feedback', async t => {
  const dir = await temp(t); let calls=0;
  const provider = createLLMProvider({generate:async ({messages}) => { calls++; assert.match(messages[0].content,/Maximum 200 ticks/); return calls===1 ? 'invalid JS' : source(); }});
  const result=await synthesizeSkill({request:'visit marker',advertisedOps:ops,provider,simulator,synthesizedDir:dir});
  assert.equal(result.kind,'synthesized',JSON.stringify(result)); assert.equal(calls,2); assert.equal(result.attempts,2);
  await reset(t);
  const timeout=await synthesizeSkill({advertisedOps:ops,provider:()=>new Promise(()=>{}),synthesizedDir:dir,providerTimeoutMs:5});
  assert.equal(timeout.attempts,2); assert.match(timeout.failures[0].reason,/deadline/);
  for (const settings of [{maxAttempts:3},{maxTicks:201},{maxTicks:0},{maxAttempts:0}]) {
    const r=await synthesizeSkill({provider:fixtureProvider([source()]),...settings,synthesizedDir:dir});
    assert.equal(r.kind,'synthesis_failed'); assert.equal(r.attempts,0);
  }
});

test('missing skill -> verified publication -> live recall, commandTask, runner and daemon policy without restart', async t => {
  await reset(t);
  const dir=await temp(t);
  assert.equal(skillRequest('visit marker',auth),null);
  const result=await synthesizeSkill({request:'visit marker',advertisedOps:ops,provider:fixtureProvider([source()]),simulator,synthesizedDir:dir});
  assert.equal(result.kind,'synthesized',JSON.stringify(result)); assert.equal(result.verification.ticks,2);
  assert.deepEqual(await readdir(dir),['visit-mark.mjs']);
  assert.ok(skills['visit-mark']); assert.ok(loadPhraseIndex().some(p=>p.skill==='visit-mark'));
  const io=new FixtureAide();
  const context={...auth,registry:await io.registry(),config};
  assert.deepEqual(skillRequest('visit marker',context),{skill:'visit-mark',params:{}});
  assert.equal(skillRequest('visit marker',{...context,requester:'p_other'}),null);
  const task=commandTask({id:'live',text:'visit marker',requester:config.owner},config,await io.registry());
  assert.equal(task.skill,'visit-mark');
  const runner=new MinecraftRunner({io,config,task});
  assert.equal((await runner.tick()).status,'running'); assert.equal((await runner.tick()).done,true); assert.equal(io.position.x,7);
  const taskFile=join(dir,'command.json'),dataDir=join(dir,'policy');
  await writeFile(taskFile,JSON.stringify({id:'daemon',text:'visit marker',requester:config.owner}));
  const daemonIO=new FixtureAide();
  assert.equal((await runPolicy({io:daemonIO,config:{...config,intervalMs:1},taskFile,dataDir,synthesizedDir:dir,once:true})).done,true);
  assert.equal(daemonIO.position.z,3);
  io.reg.apps[0].actuators=[];
  assert.equal(skillRequest('visit marker',{...context,registry:await io.registry()}),null);
  const revoked=new MinecraftRunner({io,config,task:{...task,id:'revoked'}});
  assert.ok((await revoked.tick()).failed);
  await reset(t);
});

test('reload is atomic, replays edited source, removes deleted skills and pins in-flight definitions', async t => {
  const dir=await temp(t); await reset(t);
  await writeFile(join(dir,'visit-mark.mjs'),source());
  await reloadSynthesizedSkills({synthesizedDir:dir,advertisedOps:ops,simulator});
  const io=new FixtureAide(), runner=new MinecraftRunner({io,config,task:{id:'pinned',skill:'visit-mark'}});
  const previous=skills;
  await writeFile(join(dir,'unsafe.mjs'),source('unsafe','process.exit(); return {done:true};'));
  await assert.rejects(reloadSynthesizedSkills({synthesizedDir:dir,advertisedOps:ops,simulator})); assert.equal(skills,previous);
  await unlink(join(dir,'unsafe.mjs'));
  await writeFile(join(dir,'visit-mark.mjs'),source('visit-mark','return {failed:"edited"};'));
  await assert.rejects(reloadSynthesizedSkills({synthesizedDir:dir,advertisedOps:ops,simulator})); assert.equal(skills,previous);
  assert.equal((await runner.tick()).status,'running'); assert.equal((await runner.tick()).done,true);
  await unlink(join(dir,'visit-mark.mjs')); await reloadSynthesizedSkills({synthesizedDir:dir,advertisedOps:ops});
  assert.equal(skills['visit-mark'],undefined); assert.equal(skillRequest('visit marker',auth),null);
  await symlink(join(dir,'no-file'),join(dir,'symlink.mjs'));
  await assert.rejects(reloadSynthesizedSkills({synthesizedDir:dir,advertisedOps:ops}));
});

test('request-specific objectives do not requalify unrelated previously synthesized skills', async t => {
  await reset(t); const dir = await temp(t);
  t.after(() => reset(t));
  for (const [id, x, phrase] of [['first-mark', 7, 'visit first marker'], ['second-mark', 9, 'visit second marker']]) {
    const candidate = source(id).replaceAll('x:7', `x:${x}`).replaceAll('=== 7', `=== ${x}`).replace('visit marker', phrase);
    const objective = async () => ({io:new FixtureAide(), config:structuredClone(config), verify:({io}) => io.position.x === x && io.position.z === 3});
    const result = await synthesizeSkill({request:phrase, advertisedOps:ops, provider:fixtureProvider([candidate]), simulator:objective, synthesizedDir:dir});
    assert.equal(result.kind, 'synthesized', JSON.stringify(result));
    assert.equal(result.attempts, 1);
    assert.equal(skillRequest(phrase, auth)?.skill, id);
  }
  assert.deepEqual(await readdir(dir), ['first-mark.mjs', 'second-mark.mjs']);
  assert.ok(skills['first-mark']); assert.ok(skills['second-mark']);
});

test('custom-world qualification survives publication and static-only reload; replay is explicit', async t => {
  await reset(t); const dir = await temp(t);
  t.after(() => reset(t));
  const candidate = `export default {
    id:'collect-marker-log', description:'Collect an oak log', requiredOps:['mc.collect'], phrases:['collect marker log'],
    step(obs,mem) {
      if (obs.act) {
        if (obs.act.status === 'done' && obs.act.evidence.completed === 1) return {done:true};
        return {failed:'log not collected'};
      }
      return {act:{kind:'collect',block:'minecraft:oak_log',count:1,tag:'collect-log'}};
    }
  };`;
  let simulations = 0;
  const customWorld = async () => {
    simulations++;
    return {io:new FixtureAide(), config:structuredClone(config), verify:({io}) => io.items['minecraft:oak_log'] === 3};
  };
  const result = await synthesizeSkill({request:'collect marker log', advertisedOps:ops, provider:fixtureProvider([candidate]), simulator:customWorld, synthesizedDir:dir});
  assert.equal(result.kind, 'synthesized', JSON.stringify(result));
  assert.equal(result.attempts, 1); assert.equal(simulations, 1);
  assert.deepEqual(await readdir(dir), ['collect-marker-log.mjs']);
  assert.equal(skillRequest('collect marker log', auth)?.skill, 'collect-marker-log');
  await reloadSynthesizedSkills({synthesizedDir:dir, advertisedOps:ops});
  assert.equal(simulations, 1); assert.ok(skills['collect-marker-log']);
  await reloadSynthesizedSkills({synthesizedDir:dir, advertisedOps:ops, simulator:customWorld});
  assert.equal(simulations, 2);
  const previous = skills;
  await assert.rejects(reloadSynthesizedSkills({synthesizedDir:dir, advertisedOps:ops, simulator:async () => ({...(await customWorld()), verify:() => false})}), /objective/);
  assert.equal(skills, previous);
  await writeFile(join(dir,'collect-marker-log.mjs'), candidate.replace("if (obs.act) {", "process.exit(); if (obs.act) {"));
  await assert.rejects(reloadSynthesizedSkills({synthesizedDir:dir, advertisedOps:ops}));
  assert.equal(skills, previous);
});

test('sandbox strict equality compares objects by identity, without coercion', () => {
  const candidate = sandboxSkill(source('equality', `
    if (obs.act !== null && obs.act === obs.act && obs.near[0] !== undefined &&
        obs.near[0] === obs.near[0] && obs.near[0] !== obs.near[1] &&
        obs.near !== null && obs.near !== obs.view && {} !== {}) return {done:true};
    return {failed:'identity mismatch'};
  `), ops);
  assert.deepEqual(candidate.policy({act:{status:'done'}, near:[{pos:{x:7}}, {pos:{x:7}}], view:[]}, {}), {done:true});
  assert.deepEqual(candidate.policy({act:null, near:[], view:[]}, {}), {failed:'identity mismatch'});
  assert.throws(() => sandboxSkill(source('coercion', 'mem.x = obs.act + 1; return {done:true};'), ops).policy({act:{}}, {}), /primitive operands/);
});

test('optional chains short-circuit the whole chain but not grouped or nonoptional accesses', () => {
  const candidate = sandboxSkill(source('chain', `
    mem.x = obs.near[0]?.pos.x ?? 0;
    mem.z = obs.act?.evidence.pos.z ?? 0;
    return {done:true};
  `), ops);
  const mem = {};
  assert.deepEqual(candidate.policy({near:[], act:null}, mem), {done:true});
  assert.deepEqual(mem, {x:0,z:0});
  candidate.policy({near:[{pos:{x:7}}], act:{evidence:{pos:{z:3}}}}, mem);
  assert.deepEqual(mem, {x:7,z:3});
  assert.throws(() => candidate.policy({near:[{pos:null}], act:null}, {}), /null property/);
  assert.throws(() => sandboxSkill(source('grouped', 'mem.x = (obs.act?.evidence).pos; return {done:true};'), ops).policy({act:null}, {}), /null property/);
});

test('sibling block bindings are lexical and cannot escape or shadow inputs', () => {
  const candidate = sandboxSkill(source('blocks', `
    let count = 0;
    if (true) { const target = 1; count = count + target; }
    if (true) { let target = 2; target = target + 1; count = count + target; }
    { const target = 4; mem.total = count + target; }
    return {done:true};
  `), ops);
  const mem = {};
  assert.deepEqual(candidate.policy({}, mem), {done:true}); assert.equal(mem.total, 8);
  for (const body of ['{ const target = 1; } mem.x = target; return {done:true};', '{ const obs = 1; } return {done:true};']) {
    assert.throws(() => sandboxSkill(source('scope-error', body), ops).policy({}, {}), /unknown sandbox binding|shadowed binding/);
  }
  assert.throws(() => sandboxSkill(source('constant', 'const x = 1; x = 2; return {done:true};'), ops).policy({}, {}), TypeError);
  assert.throws(() => validateSkillSource(source('var-binding', 'var x = 1; return {done:true};'), ops), /const\/let/);
});

test('large host observations remain readable while generated state and mutation graphs stay bounded', () => {
  const blocks = Array.from({length:4096}, (_, x) => ({block:'minecraft:stone', pos:{x,y:64,z:3}, solid:true}));
  const obs = {near:blocks, view:structuredClone(blocks), act:{status:'done'}};
  assert.ok(JSON.stringify(obs).length > 65536);
  const before = JSON.stringify(obs), mem = {};
  const candidate = sandboxSkill(source('large-view', `
    mem.n = (mem.n ?? 0) + 1;
    mem.x = obs.near[4095].pos.x;
    if (obs.act !== null && obs.view[4095] !== undefined) return {done:true};
    return {failed:'missing view'};
  `), ops);
  assert.deepEqual(candidate.policy(obs, mem), {done:true});
  assert.deepEqual(mem, {n:1,x:4095}); assert.equal(JSON.stringify(obs), before);
  for (const body of [
    'mem.copy = obs.near; return {done:true};',
    'const copy = obs.near; return {done:true};',
    'obs.near[0].cycle = obs.near[0]; return {done:true};',
  ]) {
    const state = {};
    assert.throws(() => sandboxSkill(source('large-state', body), ops).policy(obs, state));
    assert.deepEqual(state, {}); assert.equal(JSON.stringify(obs), before);
  }
});

test('sandbox resource bounds reject intermediate amplification and sparse arrays without host effects', () => {
  for (const body of [
    'mem.a = []; mem.a.length = 1000000000; return {done:true};',
    'mem.a = []; mem.a[4294967294] = 1; return {done:true};',
    'mem.x = mem; return {done:true};',
    'mem.x = 1 / 0; return {done:true};',
    'mem.x = "x";' + 'mem.x = mem.x + mem.x;'.repeat(20) + 'return {done:true};',
    'mem.x = {a:1};' + 'mem.x = {a:mem.x,b:mem.x};'.repeat(20) + 'return {done:true};',
  ]) {
    const mem={};
    assert.throws(() => sandboxSkill(source('bounded',body),ops).policy({},mem));
    assert.deepEqual(mem,{});
  }
});

test('default offline simulator and 200 tick boundary use the real runner, never a claimed pass', async t => {
  await reset(t); const dir=await temp(t);
  const result=await synthesizeSkill({request:'visit marker',advertisedOps:ops,provider:fixtureProvider([source()]),synthesizedDir:dir});
  assert.equal(result.kind,'synthesized'); assert.equal(result.verification.ticks,2);
  await reset(t);
  const edge = source('tick-edge', 'mem.n = (mem.n ?? 0) + 1; if(mem.n === 200) return {done:true}; return {};');
  const passed = await synthesizeSkill({advertisedOps:ops,provider:fixtureProvider([edge]),synthesizedDir:dir});
  assert.equal(passed.kind,'synthesized'); assert.equal(passed.verification.ticks,200);
  await reset(t);
  const failed = await synthesizeSkill({advertisedOps:ops,provider:fixtureProvider([source('fake-pass')]),simulator:async()=>({passed:true}),synthesizedDir:dir});
  assert.equal(failed.kind,'synthesis_failed');
});

