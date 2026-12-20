import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, sign, verify } from 'node:crypto';
import { compileCapsule, replayCapsule, capsuleDigest } from '../capsule.mjs';

const clone = value => structuredClone(value);
const literal = value => ({literal:value});
const param = value => ({param:value});
const state = value => ({state:[value]});
const guard = (key, value) => ({path:[key], equals:value});
const change = (key, value) => ({path:[key], value});
const grants = {'inventory.select':{}, 'inventory.stage':{}, 'llm.complete':{}};
// Test-only keys model the embedding's existing signed artifact boundary. Runtime
// neither creates keys nor claims this private format is a manage.patch message.
const {privateKey, publicKey} = generateKeyPairSync('ed25519');
const canonical = value => Array.isArray(value) ? `[${value.map(canonical).join(',')}]` :
  value && typeof value === 'object' ? `{${Object.keys(value).sort().map(k => `${JSON.stringify(k)}:${canonical(value[k])}`).join(',')}}` : JSON.stringify(value);
const signed = capsule => ({capsule, signature:sign(null, Buffer.from(canonical(capsule)), privateKey).toString('base64')});
const verifySignature = (payload, signature) => verify(null, Buffer.from(payload), publicKey, Buffer.from(signature, 'base64'));
function fixture() {
  const initialState = {available:'oak', selected:null, staged:null, ready:true};
  const selected = {...initialState, selected:'oak'};
  const staged = {...selected, staged:'oak'};
  const trace = {sourceSkill:`sha256:${'a'.repeat(64)}`,
    parameters:{item:'string'}, bindings:{item:'oak'},
    steps:[{
      region:{op:'inventory.select', args:{record:{item:param('item')}},
        pre:[guard('available', param('item')), guard('ready', literal(true))],
        writes:[change('selected', param('item'))], post:[guard('selected', param('item'))]},
      recorded:{args:{item:'oak'}, before:initialState, after:selected},
    }, {
      region:{op:'inventory.stage', args:{record:{item:state('selected')}},
        pre:[guard('selected', param('item'))], writes:[change('staged', state('selected'))],
        post:[guard('staged', param('item'))]},
      recorded:{args:{item:'oak'}, before:selected, after:staged},
    }], residual:{op:'llm.complete', instructions:'Reconsider the source skill using the current inventory observation.'}};
  return {ticket:'b'.repeat(32), trace, primitives:clone(grants)};
}
function options(initialState, item = 'birch') {
  return {verifySignature, params:{item}, initialState, primitives:clone(grants)};
}

test('capsule_replays_deterministic_regions_without_model', async () => {
  const input = fixture();
  const before = clone(input);
  const candidate = compileCapsule(input);
  assert.equal(candidate.kind, 'candidate');
  assert.equal(candidate.ticket, input.ticket);
  assert.equal(candidate.trial.status, 'completed');
  assert.equal(candidate.capsule.traceDigest, capsuleDigest(input.trace));
  assert.deepEqual(input, before, 'compiler does not mutate archive');
  let liveCalls = 0;
  const initialState = {available:'birch', selected:null, staged:null, ready:true};
  const original = clone(initialState);
  // These callbacks are intentionally not in the replay API. No generic adapter
  // or provider can be invoked even when accidentally supplied by an embedding.
  const opts = {...options(initialState), act:() => { liveCalls++; }, llm:() => { liveCalls++; }};
  const result = await replayCapsule(signed(candidate.capsule), opts);
  const again = await replayCapsule(signed(candidate.capsule), opts);
  assert.equal(result.status, 'completed');
  assert.deepEqual(result.state, {...initialState, selected:'birch', staged:'birch'});
  assert.deepEqual(result.actions, [{op:'inventory.select', args:{item:'birch'}}, {op:'inventory.stage', args:{item:'birch'}}]);
  assert.deepEqual(again, result);
  assert.equal(result.stateHash, capsuleDigest(result.state));
  assert.deepEqual(initialState, original);
  assert.equal(liveCalls, 0);
});

test('capsule_guard_trip_hands_off_to_residual_without_corrupting_state', async () => {
  const capsule = compileCapsule(fixture()).capsule;
  const initialState = {available:'birch', selected:null, staged:null, ready:false};
  const before = clone(initialState);
  const result = await replayCapsule(signed(capsule), options(initialState));
  assert.equal(result.status, 'residual');
  assert.deepEqual(result.state, before);
  assert.deepEqual(result.actions, []);
  assert.equal(result.request.op, 'llm.complete');
  assert.equal(result.request.input.region, 0);
  assert.equal(result.request.input.sourceSkill, capsule.sourceSkill);
  assert.equal(result.request.input.reason, 'precondition');
  // Force a late postcondition failure. First region is committed only to the
  // offline copy; failing second region rolls back its writes, not prior ones.
  capsule.regions[1].post = [guard('staged', literal('not-birch'))];
  initialState.ready = true;
  const late = await replayCapsule(signed(capsule), options(initialState));
  assert.equal(late.status, 'residual');
  assert.equal(late.request.input.reason, 'postcondition');
  assert.equal(late.request.input.region, 1);
  assert.deepEqual(late.state, {...initialState, selected:'birch'});
  assert.equal(late.actions.length, 1);
  assert.equal(initialState.selected, null);
  assert.equal(initialState.staged, null);
  late.request.input.state.selected = 'mutated';
  assert.equal(late.state.selected, 'birch', 'residual snapshot does not alias committed state');
});

test('unsigned_or_unparameterized_capsule_rejected', async () => {
  const capsule = compileCapsule(fixture()).capsule;
  const opts = options({});
  await assert.rejects(replayCapsule({capsule, signature:''}, opts), /signed capsule required/);
  await assert.rejects(replayCapsule(signed(capsule), {...opts, verifySignature:undefined}), /signed capsule required/);
  await assert.rejects(replayCapsule(signed(capsule), {...opts, verifySignature:() => false}), /signature rejected/);
  const envelope = signed(capsule);
  envelope.capsule.residual.instructions = 'tampered';
  await assert.rejects(replayCapsule(envelope, opts), /signature rejected/);
  const bare = clone(capsule); bare.parameters = {};
  await assert.rejects(replayCapsule(signed(bare), opts), /unparameterized/);
  const unused = clone(capsule); unused.parameters.extra = 'string';
  await assert.rejects(replayCapsule(signed(unused), opts), /unused parameter/);
  for (const params of [{}, {item:1}, {item:'oak', extra:'x'}]) {
    await assert.rejects(replayCapsule(signed(capsule), {...opts, params}), /parameter/);
  }
});

test('capsules refuse grant widening, host code, prototype paths and malformed regions', async () => {
  const capsule = compileCapsule(fixture()).capsule;
  for (const op of ['inventory.select', 'inventory.stage', 'llm.complete']) {
    const primitives = clone(grants); delete primitives[op];
    await assert.rejects(replayCapsule(signed(capsule), {...options({}), primitives}), /ungranted operation/);
  }
  const attacks = [
    c => { c.regions[0].op = 'manage.patch'; },
    c => { c.regions[0].op = 'llm.complete'; },
    c => { c.regions[0].op = 'factory.request'; },
    c => { c.regions[0].writes[0].path = ['__proto__', 'polluted']; },
    c => { c.regions[0].writes[0].value = {js:'process.exit()'}; },
    c => { c.regions[0].pre = []; },
    c => { c.code = 'globalThis.polluted = true'; },
    c => { c.residual.op = 'manage.patch'; },
  ];
  for (const attack of attacks) {
    const changed = clone(capsule); attack(changed);
    await assert.rejects(replayCapsule(signed(changed), options({})), /Capsule:/);
  }
  assert.equal({}.polluted, undefined);
  const oversized = clone(capsule); oversized.residual.instructions = 'x'.repeat(65536);
  await assert.rejects(replayCapsule(signed(oversized), options({})), /limit/);
});

test('compiler rejects ungrounded, discontinuous, ungranted and zero-shot traces', () => {
  const attacks = [
    f => { f.trace.steps = []; },
    f => { f.trace.steps[0].recorded.args.item = 'wrong'; },
    f => { f.trace.steps[0].recorded.after.selected = 'wrong'; },
    f => { f.trace.steps[1].recorded.before.ready = false; },
    f => { f.trace.steps[0].region.pre[0].equals = param('absent'); },
    f => { f.trace.bindings.item = 42; },
    f => { delete f.primitives['inventory.stage']; },
  ];
  for (const attack of attacks) { const input = fixture(); attack(input); assert.throws(() => compileCapsule(input), /Capsule:/); }
});
