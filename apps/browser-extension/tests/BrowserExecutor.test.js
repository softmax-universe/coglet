import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createDOMExecutor} from '../executor.js';
const policy={allowed_origins:['https://example.com'],blocked_origins:[]};
function fixture(url='https://example.com'){
  const calls=[];
  const api={webNavigation:{getFrame:async()=>({url,documentId:'document-a'})},scripting:{executeScript:async injection=>{
    calls.push(injection);return [{result:{result:{nodes:[],truncated:false}}}];
  }}};
  return {api,calls,execute:createDOMExecutor(api,()=>policy)};
}
test('BrowserBridgeProtocolTests: DOM injection phases are pinned to one document ID',async()=>{
  const f=fixture();await f.execute(7,{op:'snapshot'});
  assert.equal(f.calls.length,3);
  for(const c of f.calls)assert.deepEqual(c.target,{tabId:7,documentIds:['document-a']});
  assert.deepEqual(f.calls.slice(0,2).map(c=>[c.world,c.files]),[['MAIN',['intercept.js']],['ISOLATED',['content.js']]]);
});
test('BrowserBridgeProtocolTests: origin change after tab validation is rechecked before injection',async()=>{
  const f=fixture('https://bank.example');
  await assert.rejects(f.execute(7,{op:'step'}),{code:'permission_denied'});assert.equal(f.calls.length,0);
});
test('BrowserBridgeProtocolTests: delayed navigation Stop cannot stop a replacement document',async()=>{
  const f=fixture();await assert.rejects(f.execute(7,{op:'stop'},'old-document'),{code:'conflict'});assert.equal(f.calls.length,0);
});
test('BrowserBridgeProtocolTests: Stop on a newly blocked origin never installs either executor',async()=>{
  const f=fixture('https://bank.example');await f.execute(7,{op:'stop'});
  assert.equal(f.calls.length,1);assert.equal(f.calls[0].world,'ISOLATED');assert.equal(f.calls[0].files,undefined);
  // The fixed stop function must safely no-op on a document we never controlled.
  assert.deepEqual(await f.calls[0].func({op:'stop'}),{result:{}});
});
test('BrowserBridgeProtocolTests: navigation during injection never retargets subsequent phases',async()=>{
  const f=fixture();let current='document-a';
  f.api.scripting.executeScript=async injection=>{
    f.calls.push(injection);assert.deepEqual(injection.target.documentIds,['document-a']);
    if(current==='document-a'){current='document-b';return [];}
    throw new Error('No document with id document-a');
  };
  await assert.rejects(f.execute(7,{op:'step'}),/No document/);assert.equal(f.calls.length,2);
});
