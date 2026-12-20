import test from 'node:test';
import assert from 'node:assert/strict';
import {compileCapsule, replayCapsule} from '../index.mjs';

// Regression from independent cold review: small archived arguments can expand
// past the per-value JSON budget when a parameter is reused in a record.
test('expanded record arguments fail the region atomically at the JSON bound', async () => {
  const parameter = {param:'value'};
  const guard = {path:['ready'], equals:{literal:true}};
  const region = {op:'offline.copy', args:{record:{first:parameter, second:parameter}},
    pre:[guard], post:[guard], writes:[{path:['value'], value:parameter}]};
  const trace = {sourceSkill:`sha256:${'c'.repeat(64)}`, parameters:{value:'string'}, bindings:{value:'small'},
    steps:[{region, recorded:{args:{first:'small', second:'small'}, before:{ready:true}, after:{ready:true,value:'small'}}},
      {region, recorded:{args:{first:'small', second:'small'}, before:{ready:true,value:'small'}, after:{ready:true,value:'small'}}}],
    residual:{op:'llm.complete', instructions:'Resolve the mismatched observation.'}};
  const primitives = {'offline.copy':true, 'llm.complete':true};
  const candidate = compileCapsule({ticket:'d'.repeat(32), trace, primitives});
  // Trusted embedding verifier pins the exact payload presented on first call.
  let pinned;
  const verifySignature = payload => { pinned ??= payload; return payload === pinned; };
  const envelope = {capsule:candidate.capsule, signature:'embedding-test-admission'};
  const options = {verifySignature, initialState:{ready:true}, primitives};
  const fits = await replayCapsule(envelope, {...options, params:{value:'v'.repeat(32750)}});
  assert.equal(fits.status, 'completed');
  assert.ok(fits.actions.every(a => Buffer.byteLength(JSON.stringify(a.args)) <= 65536));
  const overflow = await replayCapsule(envelope, {...options, params:{value:'v'.repeat(35000)}});
  assert.equal(overflow.status, 'residual');
  assert.equal(overflow.request.input.region, 0);
  assert.deepEqual(overflow.state, {ready:true});
  assert.deepEqual(overflow.actions, []);
  assert.deepEqual(options.initialState, {ready:true});
});
