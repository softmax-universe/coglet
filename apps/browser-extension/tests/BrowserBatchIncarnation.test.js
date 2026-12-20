import {test} from 'node:test';
import {ResourceType} from './fixtures/dnr.js';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {BrowserBridge} from '../bridge.js';
import {createDOMExecutor} from '../executor.js';
import {installNavigation} from './fixtures/navigation.js';
const source=Object.fromEntries(await Promise.all(['content.js','intercept.js'].map(async name=>[name,await readFile(new URL('../'+name,import.meta.url),'utf8')])));
for(const boundary of ['begin','Stop/begin','task.end'])for(const rejection of [false,true])test(`BrowserBridgeProtocolTests: ${boundary} drains final ref-free batch invocation (reject=${rejection})`,async()=>{
  const d=new JSDOM('<p>Public</p>',{url:'https://example.com/',runScripts:'outside-only',pretendToBeVisual:true});
  installNavigation(d.window);d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;
  let scrolls=0,armed=false,entered,release,completed=false;
  const atDispatch=new Promise(r=>entered=r),gate=new Promise(r=>release=r);
  d.window.scrollBy=()=>{scrolls++;};
  const ctx={task_id:'batch-incarnation',allowed_origins:['https://example.com'],observation_scope:'a'.repeat(32)};
  const tab={id:7,url:'https://example.com/',windowId:1,groupId:8};
  const api={tabs:{get:async()=>tab,remove:async()=>{}},declarativeNetRequest:{ResourceType,updateSessionRules:async()=>{}},
    webNavigation:{getFrame:async()=>({documentId:'doc',url:tab.url})},scripting:{executeScript:async a=>{
      if(a.files){for(const file of a.files)d.window.eval(source[file]);return [];}
      if(armed && a.args[0].op==='step'){armed=false;entered();await gate;if(rejection)throw new Error('injected final invocation failure');}
      return [{result:await d.window.SoftmaxDOM(a.args[0])}];
    }}};
  const bridge=new BrowserBridge(api,()=>{},createDOMExecutor(api,id=>bridge.tabs.get(id)?.policy));
  try {
    await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
    bridge.tabs.set(7,{task:ctx.task_id,owned:true,nav:0,policy:ctx,suspended:false,window:1,group:8});
    await bridge.dispatch('browser.snapshot',{tab_id:7,max_nodes:32},ctx,bridge.epoch);
    armed=true;
    const pending=bridge.dispatch('browser.batch',{tab_id:7,nav_seq:0,steps:[{kind:'scroll',dy_px:100}]},ctx,bridge.epoch)
      .then(result=>({result}),e=>({error:e.code}));
    await atDispatch;
    if(boundary==='Stop/begin')await bridge.stop();
    const next=bridge.dispatch(boundary==='task.end'?'task.end':'task.begin',{},ctx,bridge.epoch).then(()=>{completed=true;});
    await new Promise(r=>setImmediate(r));const premature=completed;
    release();const outcome=await pending;await next;
    assert.equal(premature,false,'successor/cleanup cannot publish while old invocation can still act');
    assert.equal(outcome.error,'cancelled');assert.equal(scrolls,0);
    assert.equal(bridge.commits.size,0,'drain releases on both success and failed invocation');
    if(boundary!=='task.end') {
      const fresh=await bridge.dispatch('browser.snapshot',{tab_id:7,max_nodes:32},ctx,bridge.epoch);
      const result=await bridge.dispatch('browser.batch',{tab_id:7,nav_seq:fresh.nav_seq,steps:[{kind:'scroll',dy_px:100}]},ctx,bridge.epoch);
      assert.equal(result.completed,1);assert.equal(result.stop,'done');assert.equal(scrolls,1);
    }
  } finally {release?.();d.window.close();}
});
