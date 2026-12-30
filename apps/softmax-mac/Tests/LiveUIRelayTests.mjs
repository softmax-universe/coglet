import {readFileSync} from 'node:fs';
import vm from 'node:vm';
import test from 'node:test';
import assert from 'node:assert/strict';

// Execute the actual trusted parent script, not a separately maintained model.
const source = readFileSync(new URL('../Sources/SoftmaxApp/Plugins/DisplaySurfaces/LiveUISurfaceView.swift', import.meta.url), 'utf8');
const start = source.indexOf('    static let relayScript = """');
assert.ok(start > 0);
const script = source.slice(source.indexOf('\n', start) + 1, source.indexOf('        """', start));
function relay() {
  let now = 0, receive;
  const forwarded = [], updates = [], child = {};
  const context = vm.createContext({
    document: {querySelector: () => ({contentWindow: child})},
    window: {webkit: {messageHandlers: {liveUI: {postMessage: value => forwarded.push(value)}}}},
    performance: {now: () => now}, TextEncoder,
    addEventListener: (_, callback) => { receive = callback; }
  });
  child.postMessage = value => updates.push(value);
  vm.runInContext(script, context);
  return {
    forwarded, updates,
    send: (expression, source = child) => receive({source, data: vm.runInContext(expression, context)}),
    advance: () => { now += 1000; },
    update: () => vm.runInContext('window.sendState({version:2})', context)
  };
}

test('ordinary flood is bounded before native marshalling and recovers next window', () => {
  const r = relay();
  r.send('({ready:true})');
  for (let i = 0; i < 10000; i++) r.send('({event:"click",payload:{n:1}})');
  assert.equal(r.forwarded.length, 21); // one handshake + at most 20 events
  for (let i = 0; i < 1000; i++) r.send('({ready:true})');
  assert.equal(r.forwarded.length, 21);
  r.update();
  assert.equal(r.updates.length, 1);
  r.advance();
  r.send('({event:"next",payload:{ok:true}})');
  assert.equal(r.forwarded.length, 22);
  assert.equal(r.forwarded.at(-1).event, 'next');
});

test('oversized, malformed and cyclic payloads never reach native', () => {
  const r = relay();
  const invalid = [
    '({event:"large",payload:{s:"x".repeat(4097)}})',
    '({event:"utf8",payload:{s:"😀".repeat(1100)}})',
    '({event:"escaped",payload:{s:"\\u0000".repeat(1000)}})',
    '({event:"wide",payload:{a:Array(10000).fill(0)}})',
    '(()=>{let p={};p.self=p;return {event:"cycle",payload:p}})()',
    '({event:"date",payload:{d:new Date()}})',
    '({event:"array",payload:[]})',
    '({event:"bad name",payload:{}})',
    '({event:"extra",payload:{},extra:true})',
    '(()=>{let p={};for(let i=0;i<40;i++)p={p};return {event:"deep",payload:p}})()'
  ];
  for (const expression of invalid) {
    r.advance();
    for (let i = 0; i < 1000; i++) r.send(expression);
    assert.equal(r.forwarded.length, 0, expression);
  }
  r.advance();
  r.send('({event:"boundary",payload:{s:"x".repeat(4088)}})');
  assert.equal(r.forwarded.length, 1); // JSON is exactly 4096 UTF-8 bytes
  r.send('({event:"over",payload:{s:"x".repeat(4089)}})');
  assert.equal(r.forwarded.length, 1);
  r.send('({event:"wrong_source",payload:{}})', {});
  assert.equal(r.forwarded.length, 1);
});

test('invalid attempts consume budget; state RPC does not depend on event budget', () => {
  const r = relay();
  for (let i = 0; i < 20; i++) r.send('({event:"oversized",payload:{s:"x".repeat(100000)}})');
  r.send('({event:"click",payload:{}})');
  assert.equal(r.forwarded.length, 0);
  r.send('({ready:true})');
  r.update();
  assert.equal(r.forwarded.length, 1);
  assert.equal(r.updates.length, 1);
  r.advance();
  r.send('({event:"click",payload:{nested:[null,true,1,"ok"]}})');
  assert.equal(r.forwarded.length, 2);
});
