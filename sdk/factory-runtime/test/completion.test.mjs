import test from 'node:test';
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {runSkill} from '../index.mjs';

const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return {promise, resolve, reject};
};
const code = `async function run(ctx, params) {
  ctx.act('move');
  ctx.act('move');
  return 'done';
}`;

function heldRun(options = {}) {
  const entered = deferred(), ready = deferred();
  const work = [deferred(), deferred()];
  const signals = [];
  let settled = false;
  const result = runSkill(code, {
    primitives: {move:{}}, timeoutMs: 3000,
    onReady: () => ready.resolve(),
    act: (op, args, {signal}) => {
      signals.push(signal);
      if (signals.length === 2) entered.resolve();
      return work[signals.length - 1].promise;
    }, ...options,
  });
  // Observe rejection immediately, including before a test reaches assert.rejects.
  result.then(() => { settled = true; }, () => { settled = true; });
  return {result, work, signals, entered: entered.promise, ready: ready.promise,
    settled: () => settled};
}

async function assertHeld(run) {
  await run.ready;
  await run.entered;
  // Both calls are explicitly held; allow the already-returned guest's done
  // message and worker exit to be processed, without relying on adapter timing.
  await delay(100);
  assert.equal(run.settled(), false);
  assert.equal(run.signals.length, 2);
  assert.ok(run.signals.every(signal => !signal.aborted));
}

test('guest success cannot hide a later rejection of an unawaited action', async () => {
  const run = heldRun();
  await assertHeld(run);
  run.work[0].resolve({receipt:'first'});
  await delay(20);
  assert.equal(run.settled(), false);
  const failure = new Error('adapter failed after guest return');
  run.work[1].reject(failure);
  await assert.rejects(run.result, error => error === failure);
  assert.ok(run.signals.every(signal => signal.aborted));
  assert.equal(run.signals.length, 2); // No retries.
});

test('guest value completes only after all admitted actions succeed', async () => {
  const run = heldRun();
  await assertHeld(run);
  run.work[1].resolve({receipt:'second'});
  await delay(20);
  assert.equal(run.settled(), false);
  run.work[0].resolve({receipt:'first'});
  assert.equal(await run.result, 'done');
  assert.equal(run.signals.length, 2);
});

test('unawaited action receipts are validated even after guest return', async () => {
  const run = heldRun();
  await assertHeld(run);
  run.work[0].resolve({receipt:'x'.repeat(65536)});
  await assert.rejects(run.result, /Receipt limit exceeded/);
  run.work[1].reject(new Error('late adapter failure'));
  await delay(20);
  assert.equal(run.signals.length, 2);
});

test('original deadline still terminates a returned guest with held actions', async () => {
  const run = heldRun({timeoutMs:500});
  await run.entered;
  await assert.rejects(run.result, /Skill deadline exceeded/);
  assert.ok(run.signals.every(signal => signal.aborted));
  run.work[0].resolve({receipt:'late'});
  run.work[1].reject(new Error('late failure'));
  await delay(20);
  assert.equal(run.signals.length, 2);
});

test('abort terminates a returned guest with held actions without late effects', async () => {
  const abort = new AbortController();
  const run = heldRun({signal:abort.signal});
  await assertHeld(run);
  abort.abort();
  await assert.rejects(run.result, {name:'CancelledError'});
  assert.ok(run.signals.every(signal => signal.aborted));
  run.work[0].resolve({receipt:'late'});
  run.work[1].reject(new Error('late failure'));
  await delay(20);
  assert.equal(run.signals.length, 2);
});

for (const termination of ['abort', 'deadline', 'failure']) {
  test(`no continuation effects after ${termination} with an awaited held action`, async () => {
    const entered = deferred(), work = deferred(), abort = new AbortController();
    let calls = 0, adapterSignal;
    const result = runSkill(`async function run(ctx, params) {
      try { await ctx.act('move'); }
      finally { await ctx.act('move'); }
    }`, {primitives:{move:{}}, signal:abort.signal, timeoutMs:500,
      act: (op, args, {signal}) => {
        calls++; adapterSignal = signal; entered.resolve(); return work.promise;
      }});
    const rejected = assert.rejects(result, termination === 'abort'
      ? {name:'CancelledError'} : termination === 'deadline' ? /deadline/ : /adapter failure/);
    await entered.promise;
    if (termination === 'abort') abort.abort();
    if (termination === 'failure') work.reject(new Error('adapter failure'));
    await rejected;
    assert.equal(adapterSignal.aborted, true);
    work.resolve({receipt:'late'});
    await delay(20);
    assert.equal(calls, 1);
  });
}
