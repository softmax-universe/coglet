import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createDOMExecutor} from '../executor.js';
import {BrowserBridge} from '../bridge.js';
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
for(const stage of ['frame lookup','script dispatch'])test(`BrowserBridgeProtocolTests: stale navigation Stop at ${stage} cannot stop a successor in the SAME document`,async()=>{
  const operations=[],sent=[];
  let release,entered,held=false;
  const started=new Promise(r=>{entered=r;});
  const api={webNavigation:{getFrame:async()=>{
    if(stage==='frame lookup' && !held){held=true;entered();await new Promise(r=>{release=r;});}
    return {documentId:'same-document',url:'https://bank.example'};
  }},scripting:{executeScript:async injection=>{
    if(injection.files)return [];
    if(stage==='script dispatch' && !held && injection.args[0].op==='stop'){
      held=true;entered();await new Promise(r=>{release=r;});
    }
    operations.push(injection.args[0].op);return [{result:{result:{}}}];
  }},tabs:{get:async()=>({url:'https://bank.example'})}};
  const dom=createDOMExecutor(api,id=>bridge.tabs.get(id)?.policy);
  const bridge=new BrowserBridge(api,m=>sent.push(m),dom);
  const ctx={task_id:'task',...policy,observation_scope:'a'.repeat(32)};
  const task={id:'task',suspended:false};
  bridge.tasks.set('task',task);
  bridge.tabs.set(7,{task:'task',owned:true,nav:0,policy:ctx,suspended:false});
  const navigation=bridge.navigated(7,'https://bank.example','same-document');
  await started;
  await bridge.stop(); // Global Stop must bypass the held navigation Stop.
  const next={...ctx,allowed_origins:['https://bank.example'],observation_scope:'b'.repeat(32)};
  const beginning=bridge.dispatch('task.begin',{},next,bridge.epoch);
  // Give a broken implementation every opportunity to resume before the old
  // lookup/injection completes; correctness is asserted by final operation order.
  await new Promise(r=>setImmediate(r));release();
  await Promise.all([navigation,beginning]);
  const resumed=operations.lastIndexOf('resume');assert.ok(resumed>=0);
  assert.equal(operations.slice(resumed+1).includes('stop'),false,JSON.stringify(operations));
  assert.equal(sent.filter(m=>m.operation==='browser.navigated').length,0);
});
