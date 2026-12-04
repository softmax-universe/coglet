// Exercise the production MV3 listeners, not a duplicate listener in the test.
import {test} from 'node:test';
import {ResourceType} from './fixtures/dnr.js';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';

const context = {task_id:'task-a', allowed_origins:['https://example.com'],
  blocked_origins:[], observation_scope:'a'.repeat(32)};
const event = () => {
  const listeners=[];
  return {addListener:fn=>listeners.push(fn), emit:value=>listeners.forEach(fn=>fn(value))};
};
async function background() {
  const sent=[], tabs=new Map([[1,{id:1,url:'https://example.com',windowId:1,index:0,groupId:-1,active:true}]]);
  let next=2, saved;
  const port={postMessage:m=>sent.push(m),onMessage:event(),onDisconnect:event()};
  const api={
    declarativeNetRequest:{ResourceType,updateSessionRules:async()=>{}},
    storage:{session:{setAccessLevel:async()=>{},get:async()=>saved||{},set:async v=>{saved=structuredClone(v);}}},
    alarms:{onAlarm:event(),create:async()=>{},clear:async()=>{}},
    action:{onClicked:event(),setBadgeText:async()=>{},setBadgeBackgroundColor:async()=>{}},
    runtime:{getURL:p=>'chrome-extension://softmax/'+p,connectNative:()=>port,onStartup:event(),onInstalled:event()},
    webNavigation:{onCommitted:event(),onHistoryStateUpdated:event()},
    tabs:{onActivated:event(),onUpdated:event(),onReplaced:event(),onRemoved:event(),
      get:async id=>({...tabs.get(id)}),query:async()=>[tabs.get(1)],
      create:async a=>{const tab={...a,id:next++,groupId:-1};tabs.set(tab.id,tab);return {...tab};},
      update:async(id,a)=>{Object.assign(tabs.get(id),a);return {...tabs.get(id)};},
      group:async({tabIds,groupId=8})=>{for(const id of tabIds)tabs.get(id).groupId=groupId;return groupId;},
      remove:async id=>tabs.delete(id),ungroup:async()=>{}},
    tabGroups:{update:async()=>{}}
  };
  globalThis.chrome=api;
  let source=await readFile(new URL('../background.js',import.meta.url),'utf8');
  // Import the real source with absolute module URLs and a test-only observation
  // export. No replacement of listener bodies, scheduling, or native send paths.
  source=source.replace("'./bridge.js'",JSON.stringify(new URL('../bridge.js',import.meta.url).href))
    .replace("'./executor.js'",JSON.stringify(new URL('../executor.js',import.meta.url).href));
  const module=await import('data:text/javascript,'+encodeURIComponent(source+'\nexport {bridge,ready};\n// '+crypto.randomUUID()));
  await module.ready;
  const bridge=module.bridge;
  bridge.dom=async(_id,m)=>m.op==='snapshot'?{nodes:[],truncated:false}:{};
  await bridge.dispatch('task.begin',{},context,bridge.epoch);
  const tab=await bridge.dispatch('browser.open',{url:'https://example.com/task'},context,bridge.epoch);
  sent.length=0;
  return {api,bridge,sent,id:tab.tab_id,tabs};
}
const flush=()=>new Promise(resolve=>setImmediate(resolve));
for(const name of ['onCommitted','onHistoryStateUpdated']) {
  test(`BrowserBridgeProtocolTests: production ${name} never rebinds a queued URL to a successor scope`,async()=>{
    try {
      const f=await background();
      f.api.webNavigation[name].emit({frameId:0,tabId:f.id,url:'https://example.com/old?secret=discarded',documentId:'old'});
      // Deliberately replace native scope before the listener's ready.then runs.
      f.bridge.tabs.get(f.id).policy={...context,observation_scope:'b'.repeat(32)};
      await flush();
      assert.deepEqual(f.sent.filter(m=>m.operation==='browser.navigated'),[]);
      f.api.webNavigation[name].emit({frameId:0,tabId:f.id,url:'https://example.com/current?secret=discarded',documentId:'current'});
      await flush();
      const events=f.sent.filter(m=>m.operation==='browser.navigated');
      assert.equal(events.length,1);assert.equal(events[0].observation_scope,'b'.repeat(32));
      assert.equal(events[0].payload.url,'https://example.com/current');
    } finally { await flush(); delete globalThis.chrome; }
  });
  test(`BrowserBridgeProtocolTests: production ${name} invalidates refs and consent at event admission`,async()=>{
    try {
      const f=await background(),state=f.bridge.tabs.get(f.id),before=state.nav;
      f.bridge.nonces.set('old-consent',{});
      f.api.webNavigation[name].emit({frameId:0,tabId:f.id,url:'https://example.com/next',documentId:'next'});
      assert.equal(state.nav,before+1,'nav_seq advances before the ready microtask');
      assert.equal(f.bridge.nonces.size,0,'no old consent during listener deferral');
      await flush();
      const events=f.sent.filter(m=>m.operation==='browser.navigated');
      assert.equal(events.length,1);assert.equal(events[0].payload.nav_seq,before+1);
    } finally { await flush(); delete globalThis.chrome; }
  });
}
