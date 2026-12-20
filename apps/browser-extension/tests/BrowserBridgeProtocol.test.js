import {test} from 'node:test';
import {ResourceType} from './fixtures/dnr.js';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {BrowserBridge, allowedURL} from '../bridge.js';
const context = {task_id: 'task-a', task_label: 'Research', allowed_origins: ['https://example.com'], blocked_origins: [], sensitive_origins: [], observation_scope: 'a'.repeat(32)};
function fake() {
  const tabs = new Map([[1, {id:1,url:'https://example.com',title:'User',active:true,windowId:1,index:0,groupId:-1}]]);
  const removed = [], groups = []; let next = 2;
  const api = {declarativeNetRequest: {ResourceType,updateSessionRules: async () => {}}, runtime: {getURL: path => `chrome-extension://softmax/${path}`}, tabs: {
    get: async id => { assert.ok(tabs.has(id)); return tabs.get(id); },
    query: async () => [tabs.get(1)],
    create: async a => { const t = {...a,id:next++,title:'Task',groupId:-1}; tabs.set(t.id,t); return t; },
    update: async (id,a) => { Object.assign(tabs.get(id),a); return tabs.get(id); },
    remove: async id => { removed.push(id); tabs.delete(id); },
    group: async a => { groups.push(a); for (const id of a.tabIds) tabs.get(id).groupId = a.groupId || 8; return a.groupId || 8; },
    ungroup: async ids => { for (const id of ids) tabs.get(id).groupId=-1; }
  }, tabGroups: {update: async () => {}}};
  const sent = [];
  const dom = async (_id,m) => m.op==='snapshot' ? {nodes:[],truncated:false} : m.op==='prepare' ? {target:'button: Send'} : {};
  return {bridge:new BrowserBridge(api,m=>sent.push(m),dom),tabs,removed,groups,sent};
}
async function open(f) { if(!f.bridge.tasks.has(context.task_id))await f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);return f.bridge.dispatch('browser.open',{url:'https://example.com/task'},context,f.bridge.epoch); }
test('BrowserBridgeProtocolTests: prepare cannot mint consent for a navigation that raced target resolution', async () => {
  const f=fake(),t=await open(f),dom=f.bridge.dom;
  let entered,release;
  const atPrepare=new Promise(r=>entered=r),gate=new Promise(r=>release=r);
  f.bridge.dom=async(id,m)=>{const result=await dom(id,m);if(m.op==='prepare'){entered();await gate;}return result;};
  const preparing=f.bridge.dispatch('browser.prepare_commit',{tab_id:t.tab_id,nav_seq:t.nav_seq,step:{kind:'click',ref:'e1'}},context,0)
    .then(result=>({result}),error=>({error:error.code}));
  await atPrepare;
  await f.bridge.navigated(t.tab_id,'https://example.com/new','doc-new');
  release();
  assert.deepEqual(await preparing,{error:'conflict'});
  assert.equal(f.bridge.nonces.size,0,'never relabel an old resolved target with a newer nav_seq');
});
test('BrowserBridgeProtocolTests: navigation during commit barrier release cannot dispatch an old consent', async () => {
  const f=fake(),t=await open(f),step={kind:'click',ref:'e1'};
  const prepared=await f.bridge.dispatch('browser.prepare_commit',{tab_id:t.tab_id,nav_seq:t.nav_seq,step},context,0);
  let entered,release,commits=0;
  const atRelease=new Promise(r=>entered=r),gate=new Promise(r=>release=r),dom=f.bridge.dom;
  f.bridge.api.declarativeNetRequest.updateSessionRules=async({addRules})=>{if(!addRules.length){entered();await gate;}};
  f.bridge.dom=async(id,m)=>{if(m.op==='commit')commits++;return dom(id,m);};
  const committing=f.bridge.dispatch('browser.commit',{tab_id:t.tab_id,nav_seq:t.nav_seq,step,authorization_nonce:prepared.nonce},context,0)
    .then(result=>({result}),error=>({error:error.code}));
  await atRelease;
  await f.bridge.navigated(t.tab_id,'https://example.com/new','doc-new');
  release();
  assert.deepEqual(await committing,{error:'conflict'});
  assert.equal(commits,0,'no sensitive DOM dispatch after navigation invalidates approval');
  assert.equal(f.bridge.nonces.size,0);
});
test('BrowserBridgeProtocolTests: a prepared nonce cannot cross a native begin or private scope',async()=>{
  for(const fence of ['begin','scope']){
    const f=fake(),t=await open(f),step={kind:'click',ref:'e1'};
    const args={tab_id:t.tab_id,nav_seq:t.nav_seq,step};
    const prepared=await f.bridge.dispatch('browser.prepare_commit',args,context,0);
    let next=context;
    if(fence==='begin')await f.bridge.dispatch('task.begin',{},context,0);
    else next={...context,observation_scope:'b'.repeat(32)};
    let released=0;
    f.bridge.api.declarativeNetRequest.updateSessionRules=async()=>{released++;};
    await assert.rejects(f.bridge.dispatch('browser.commit',{...args,authorization_nonce:prepared.nonce},next,0),{code:'permission_denied'});
    assert.equal(released,0,'reject before removing any network barrier');
  }
});
test('BrowserBridgeProtocolTests: navigation scope stays private and Stop stays global', async () => {
  const f=fake(), t=await open(f);
  await f.bridge.navigated(t.tab_id,'https://example.com/next?secret=discarded#fragment','doc');
  const event=f.sent.find(m=>m.operation==='browser.navigated');
  assert.equal(event.observation_scope,context.observation_scope);
  assert.deepEqual(Object.keys(event.payload).sort(),['nav_seq','tab_id','url']);
  assert.equal(event.payload.url,'https://example.com/next');
  await f.bridge.stop();
  const stop=f.sent.find(m=>m.operation==='browser.stopped');
  assert.equal(stop.observation_scope,undefined);
  f.sent.length=0;
  await f.bridge.navigated(t.tab_id,'https://example.com/after-stop','doc2');
  assert.equal(f.sent.length,0);
});
test('BrowserBridgeProtocolTests: delayed navigation cannot cross end or scope replacement', async () => {
  for(const replacement of ['end','scope']) {
    const f=fake(), t=await open(f);let release;
    const pending=new Promise(r=>release=r);
    f.bridge.persist=()=>pending;
    const navigation=f.bridge.navigated(t.tab_id,'https://example.com/next','doc');
    if(replacement==='end') f.bridge.tasks.get(context.task_id).ended=true;
    else f.bridge.tabs.get(t.tab_id).policy={...context,observation_scope:'b'.repeat(32)};
    release();await navigation;
    assert.equal(f.sent.length,0);
  }
});
test('BrowserBridgeProtocolTests: overlapping navigations do not pair old URL with new sequence', async () => {
  const f=fake(), t=await open(f);let release;
  const gate=new Promise(r=>release=r);
  f.bridge.persist=()=>gate;
  const first=f.bridge.navigated(t.tab_id,'https://example.com/old','doc1');
  const second=f.bridge.navigated(t.tab_id,'https://example.com/current','doc2');
  release();await Promise.all([first,second]);
  assert.equal(f.sent.length,1);
  assert.equal(f.sent[0].payload.url,'https://example.com/current');
  assert.equal(f.sent[0].payload.nav_seq,f.bridge.tabs.get(t.tab_id).nav);
});
test('BrowserBridgeProtocolTests: no navigation without native observation scope', async () => {
  const f=fake(), t=await open(f);
  f.bridge.tabs.get(t.tab_id).policy={...context,observation_scope:undefined};
  await f.bridge.navigated(t.tab_id,'https://example.com/next','doc');
  assert.equal(f.sent.length,0);
});
test('BrowserBridgeProtocolTests: delayed navigation cannot survive Stop and fresh begin', async () => {
  const f=fake(), t=await open(f);let release;
  const persist=f.bridge.persist.bind(f.bridge);
  f.bridge.persist=()=>new Promise(r=>release=r);
  const navigation=f.bridge.navigated(t.tab_id,'https://example.com/old','doc');
  await f.bridge.stop();
  f.bridge.persist=persist;
  await f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
  f.sent.length=0;
  release();await navigation;
  assert.equal(f.sent.length,0,'old epoch never becomes a fresh navigation event');
});
test('BrowserBridgeProtocolTests: cleanup drains resume effects before relinquishing a moved waiting tab', async () => {
  for (const boundary of ['barrier', 'resume', 'failed-barrier']) {
    const f=fake(), t=await open(f), waiting={...context,observation_scope:'b'.repeat(32)};
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
    await f.bridge.dispatch('task.end',{},waiting,0);
    let release, entered;
    const gate=new Promise(r=>release=r), atEffect=new Promise(r=>entered=r), rules=new Map();
    const dom=f.bridge.dom;
    f.bridge.api.declarativeNetRequest.updateSessionRules=async a=>{
      if (a.addRules.length && boundary !== 'resume') {
        entered(); await gate;
        if (boundary === 'failed-barrier') throw new Error('installation failed');
      }
      for (const id of a.removeRuleIds) rules.delete(id);
      for (const rule of a.addRules) rules.set(rule.id,rule);
    };
    f.bridge.dom=async (id,m)=>{
      if(m.op==='resume' && boundary==='resume') { entered(); await gate; }
      return dom(id,m);
    };
    const outcome=f.bridge.dispatch('task.begin',{},context,f.bridge.epoch).catch(e=>e.code);
    await atEffect;
    f.tabs.get(t.tab_id).groupId=-1;
    const stopped=f.bridge.stop();
    assert.equal(f.bridge.stopped,true,'Stop revokes synchronously, never waits for resume');
    assert.ok(f.sent.some(m=>m.type==='kill'));
    await stopped;
    let cleaned=false;
    const cleanup=f.bridge.dispatch('task.end',{},context,f.bridge.epoch).then(()=>{cleaned=true;});
    // Drain microtasks and a macrotask without releasing the browser callback.
    await new Promise(r=>setImmediate(r));
    const premature=cleaned;
    release();
    assert.equal(await outcome,boundary==='failed-barrier'?'permission_denied':'cancelled');
    await cleanup;
    assert.equal(premature,false,'cleanup cannot retire custody before outstanding begin settles');
    assert.equal(f.tabs.has(t.tab_id),true,'never delete the person-moved tab');
    assert.deepEqual(f.removed,[]);
    assert.equal(f.bridge.tabs.size,0);
    assert.equal(rules.size,0,'no orphan POST barrier on released user tab');
  }
});
test('BrowserBridgeProtocolTests: concurrent begin cannot publish through an outstanding resume', async () => {
  const f=fake(),t=await open(f); await f.bridge.stop();
  let release,entered;
  const gate=new Promise(r=>release=r),atResume=new Promise(r=>entered=r),dom=f.bridge.dom;
  f.bridge.dom=async(id,m)=>{if(m.op==='resume'){entered();await gate;}return dom(id,m);};
  const first=f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
  await atResume;
  const second=f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
  // Attach rejection before releasing so the test also detects accidental success.
  const rejected=assert.rejects(second,{code:'cancelled'});
  release();await first;await rejected;
  assert.equal(f.bridge.tabs.get(t.tab_id).suspended,false);
});
test('BrowserBridgeProtocolTests: waiting custody observes without action authority and explicitly resumes', async () => {
  const f=fake(), t=await open(f), epoch=f.bridge.epoch;
  await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,epoch);
  const waiting={...context,observation_scope:'b'.repeat(32)};
  await f.bridge.stop('browser_closed',false);
  await f.bridge.dispatch('task.end',{},waiting,f.bridge.epoch);
  assert.equal(f.bridge.tabs.has(t.tab_id),false,'execution custody ended');
  assert.deepEqual((await f.bridge.dispatch('browser.tabs',{},waiting,f.bridge.epoch)).tabs,[]);
  await f.bridge.navigated(t.tab_id,'https://example.com/signed-in?token=secret','doc');
  const event=f.sent.find(m=>m.operation==='browser.navigated');
  assert.equal(event?.observation_scope,waiting.observation_scope);
  assert.equal(event.payload.url,'https://example.com/signed-in');
  assert.deepEqual(Object.keys(event.payload).sort(),['nav_seq','tab_id','url']);
  await assert.rejects(f.bridge.dispatch('browser.snapshot',{tab_id:t.tab_id},waiting,f.bridge.epoch),{code:'cancelled'});
  const resume={...context,observation_scope:'c'.repeat(32)};
  await f.bridge.dispatch('task.begin',{},resume,f.bridge.epoch);
  assert.equal(f.bridge.tabs.get(t.tab_id).suspended,false);
  const snapshot=await f.bridge.dispatch('browser.snapshot',{tab_id:t.tab_id,max_nodes:32},resume,f.bridge.epoch);
  assert.equal(snapshot.nav_seq,event.payload.nav_seq);
  await f.bridge.dispatch('task.end',{},context,f.bridge.epoch);
  assert.deepEqual(f.removed,[t.tab_id],'keep must be explicitly renewed each turn');
});
test('BrowserBridgeProtocolTests: result or unscoped waiting tab never observes after end', async () => {
  for(const why of ['result','waiting']) {
    const f=fake(),t=await open(f);
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why},context,0);
    await f.bridge.dispatch('task.end',{}, {...context,observation_scope:undefined},0);
    await f.bridge.navigated(t.tab_id,'https://example.com/next','doc');
    assert.equal(f.sent.length,0);
  }
});
test('BrowserBridgeProtocolTests: waiting observers are revoked by Stop, disconnect, and explicit resume policy', async () => {
  for(const fence of ['stop','disconnect','resume-denied','moved']) {
    const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
    await f.bridge.dispatch('task.end',{},waiting,0);
    if(fence==='stop') await f.bridge.stop();
    if(fence==='disconnect') await f.bridge.cleanupAll();
    if(fence==='resume-denied') await assert.rejects(f.bridge.dispatch('task.begin',{}, {...context,blocked_origins:['https://example.com']},f.bridge.epoch),{code:'permission_denied'});
    if(fence==='moved') f.tabs.get(t.tab_id).groupId=99;
    f.sent.length=0;
    await f.bridge.navigated(t.tab_id,'https://example.com/next','doc');
    assert.equal(f.sent.length,0,fence);
  }
});
test('BrowserBridgeProtocolTests: waiting navigation held at readiness cannot cross resume or Stop', async () => {
  for(const fence of ['stop','resume']) {
    const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
    await f.bridge.dispatch('task.end',{},waiting,0);
    let release;const ready=new Promise(r=>release=r);
    const nav=f.bridge.navigated(t.tab_id,'https://example.com/old','doc',ready);
    if(fence==='stop') await f.bridge.stop();
    else await f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
    release();await nav;
    assert.equal(f.sent.filter(m=>m.operation==='browser.navigated').length,0);
  }
});
test('BrowserBridgeProtocolTests: waiting resume persists cleanup custody before network barriers', async () => {
  const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
  await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
  await f.bridge.dispatch('task.end',{},waiting,0);
  let saved;
  f.bridge.store={save:async value=>{saved=structuredClone(value);}};
  f.bridge.api.declarativeNetRequest.updateSessionRules=async ({addRules})=>{
    if(addRules.length) assert.ok(saved?.tabs.some(s=>s.id===t.tab_id),'cleanup custody must precede persistent DNR side effect');
  };
  await f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
});
test('BrowserBridgeProtocolTests: person movement during waiting resume relinquishes rather than closes tab', async () => {
  for(const movement of ['lookup','resume']) {
    const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
    await f.bridge.dispatch('task.end',{},waiting,0);
    if(movement==='lookup') {
      const get=f.bridge.api.tabs.get;let first=true;
      f.bridge.api.tabs.get=async id=>{
        const tab=structuredClone(await get(id));
        if(first){first=false;f.tabs.get(id).groupId=-1;}
        return tab;
      };
    } else {
      const dom=f.bridge.dom;
      f.bridge.dom=async (id,m)=>{if(m.op==='resume')f.tabs.get(id).groupId=-1;return dom(id,m);};
    }
    await assert.rejects(f.bridge.dispatch('task.begin',{},context,f.bridge.epoch),{code:'permission_denied'});
    assert.equal(f.bridge.tabs.has(t.tab_id),false,movement);
    await f.bridge.dispatch('task.end',{},context,f.bridge.epoch);
    assert.deepEqual(f.removed,[],movement);
    assert.ok(f.tabs.has(t.tab_id));
  }
});
test('BrowserBridgeProtocolTests: overlapping disconnect or Stop prevents late waiting rearm', async () => {
  for(const fence of ['disconnect','stop']) {
    const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
    let release,entered;
    const atCleanup=new Promise(r=>entered=r),gate=new Promise(r=>release=r);
    const rules=f.bridge.api.declarativeNetRequest.updateSessionRules;
    f.bridge.api.declarativeNetRequest.updateSessionRules=async args=>{
      if(!args.addRules.length){entered();await gate;}
      return rules(args);
    };
    const end=f.bridge.dispatch('task.end',{},waiting,0);await atCleanup;
    const revoke=fence==='stop'?f.bridge.stop():f.bridge.cleanupAll();
    release();await Promise.all([end,revoke]);
    assert.equal(f.bridge.observers.size,0,fence);
    f.sent.length=0;await f.bridge.navigated(t.tab_id,'https://example.com/late','doc');
    assert.equal(f.sent.length,0,fence);
    assert.ok(f.tabs.has(t.tab_id));
  }
});
test('BrowserBridgeProtocolTests: waiting observation never injects or discloses blocked origins and never transfers to another task', async () => {
  const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
  await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
  await f.bridge.dispatch('task.end',{},waiting,0);
  f.bridge.dom=async()=>assert.fail('no DOM executor while observing');
  for(const url of ['https://bank.example/path','file:///private','chrome://settings'])await f.bridge.navigated(t.tab_id,url,'doc');
  assert.equal(f.sent.length,0);
  const other={...context,task_id:'other'};
  await f.bridge.dispatch('task.begin',{},other,0);
  await assert.rejects(f.bridge.dispatch('browser.snapshot',{tab_id:t.tab_id,max_nodes:32},other,0),{code:'permission_denied'});
  assert.equal(f.bridge.observers.has(t.tab_id),true);
  assert.equal(f.bridge.tabs.has(t.tab_id),false);
});
test('BrowserBridgeProtocolTests: recovery preserves relinquishment checks for resumed waiting tabs', async () => {
  const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
  await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
  await f.bridge.dispatch('task.end',{},waiting,0);
  let saved;
  const store={load:async()=>structuredClone(saved),save:async value=>{saved=structuredClone(value);}};
  f.bridge.store=store;
  await f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
  const restored=new BrowserBridge(f.bridge.api,()=>{},async(id,m)=>{
    if(m.op==='stop')f.tabs.get(id).groupId=-1;return {};
  },store);
  await restored.restore();await restored.cleanupAll();
  assert.deepEqual(f.removed,[],'a person-moved waiting tab must not become scratch through recovery');
  assert.ok(f.tabs.has(t.tab_id));
  assert.equal(restored.tabs.size,0);
});
test('BrowserBridgeProtocolTests: task.end received after a person Stop or disconnect cannot rearm waiting custody', async () => {
  for(const fence of ['user_toolbar_stop','extension_disconnected']) {
    const f=fake(),t=await open(f),waiting={...context,observation_scope:'b'.repeat(32)};
    await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
    await f.bridge.stop(fence);
    await f.bridge.dispatch('task.end',{},waiting,f.bridge.epoch);
    assert.equal(f.bridge.observers.size,0,fence);
    f.sent.length=0;await f.bridge.navigated(t.tab_id,'https://example.com/late','doc');
    assert.equal(f.sent.length,0,fence);
    await f.bridge.dispatch('task.begin',{},context,f.bridge.epoch);
    assert.equal(f.bridge.tabs.has(t.tab_id),false,'fresh begin cannot reclaim revoked observation custody');
    assert.ok(f.tabs.has(t.tab_id));
  }
});
test('BrowserBridgeProtocolTests: initial tabs read never creates or resumes control', async () => {
  const f=fake();
  const r=await f.bridge.dispatch('browser.tabs',{},context,0);
  assert.deepEqual(r.tabs,[]); assert.equal(r.connected,true);
  assert.equal(f.bridge.tasks.size,0); assert.equal(f.bridge.tabs.size,0);
  assert.equal(f.groups.length,0); assert.equal(f.tabs.size,1);
});
test('BrowserBridgeProtocolTests: tabs read cannot resume Stop or disclose another task', async () => {
  const f=fake(), t=await open(f);
  const before=await f.bridge.dispatch('browser.tabs',{},context,0);
  assert.deepEqual(before.tabs.map(t=>t.tab_id),[t.tab_id]);
  const other={...context,task_id:'other'};
  assert.deepEqual((await f.bridge.dispatch('browser.tabs',{},other,0)).tabs,[]);
  assert.equal(f.bridge.tasks.has('other'),false);
  await f.bridge.stop();
  assert.deepEqual((await f.bridge.dispatch('browser.tabs',{},context,f.bridge.epoch)).tabs,[]);
  assert.equal(f.bridge.stopped,true);
});
test('BrowserBridgeProtocolTests: post-kill task-end initial read is empty without resuming', async () => {
  const f=fake();await open(f);
  await f.bridge.run({type:'kill'});
  await f.bridge.run({id:'end',operation:'task.end',args:{},context});
  assert.ok(f.sent.find(m=>m.id==='end')?.result);
  await f.bridge.run({id:'read',operation:'browser.tabs',args:{},context});
  assert.deepEqual(f.sent.find(m=>m.id==='read')?.result?.tabs,[]);
  assert.equal(f.bridge.stopped,true);assert.equal(f.bridge.tasks.size,0);
  await assert.rejects(f.bridge.dispatch('browser.open',{url:'https://example.com'},context,f.bridge.epoch),{code:'cancelled'});
});
test('BrowserBridgeProtocolTests: tabs read of ended task does not recreate task', async () => {
  const f=fake();await open(f);
  await f.bridge.dispatch('task.end',{},context,0);
  assert.deepEqual((await f.bridge.dispatch('browser.tabs',{},context,0)).tabs,[]);
  assert.equal(f.bridge.tasks.size,0);
});
test('BrowserBridgeProtocolTests: task end during tab enumeration discards the partial list', async () => {
  const f=fake(), first=await open(f);await open(f);
  const get=f.bridge.api.tabs.get;let release,entered;
  const waiting=new Promise(r=>entered=r);
  f.bridge.api.tabs.get=async id=>{
    if(id!==first.tab_id){entered();await new Promise(r=>release=r);}
    return get(id);
  };
  const read=f.bridge.dispatch('browser.tabs',{},context,0);
  await waiting;
  // End marks its authority synchronously, before asynchronous tab cleanup.
  const ending=f.bridge.dispatch('task.end',{},context,0);
  release();
  await assert.rejects(read,{code:'cancelled'});
  await ending;
});
test('BrowserBridgeProtocolTests: task group beside user tab; scratch cleanup never closes user', async () => {
  const f=fake(); const t=await open(f);
  assert.equal(f.tabs.get(t.tab_id).index,1); assert.equal(f.groups.length,1);
  await f.bridge.dispatch('task.end',{},context,0);
  assert.deepEqual(f.removed,[t.tab_id]); assert.ok(f.tabs.has(1));
});
for (const why of ['result','waiting']) test(`BrowserBridgeProtocolTests: retained ${why} tab stays open`, async () => {
  const f=fake(), t=await open(f);
  await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why},context,0);
  await f.bridge.dispatch('task.end',{},context,0); assert.deepEqual(f.removed,[]);
});
test('BrowserBridgeProtocolTests: join user tab restores original group and refuses close', async () => {
  const f=fake();await f.bridge.dispatch('task.begin',{},context,0); f.tabs.get(1).groupId=22;
  await f.bridge.dispatch('task.join_active',{},context,0);
  await assert.rejects(f.bridge.dispatch('browser.close',{tab_id:1},context,0),{code:'permission_denied'});
  await f.bridge.dispatch('task.end',{},context,0);
  assert.equal(f.tabs.get(1).groupId,22); assert.deepEqual(f.removed,[]);
});
test('BrowserBridgeProtocolTests: 20 step cap and stale nav_seq conflict', async () => {
  const f=fake(), t=await open(f), step={kind:'scroll',dy_px:10};
  await assert.rejects(f.bridge.dispatch('browser.batch',{tab_id:t.tab_id,nav_seq:0,steps:Array(21).fill(step)},context,0),{code:'invalid_argument'});
  const r=await f.bridge.dispatch('browser.batch',{tab_id:t.tab_id,nav_seq:0,steps:Array(20).fill(step)},context,0);
  assert.equal(r.completed,20);
  assert.equal(r.stop,'done');
  await f.bridge.navigated(t.tab_id,'https://example.com/new');
  await assert.rejects(f.bridge.dispatch('browser.batch',{tab_id:t.tab_id,nav_seq:0,steps:[step]},context,0),{code:'conflict'});
});
for (const url of ['chrome://settings','chrome-extension://abc/','file:///tmp/a','javascript:alert(1)','data:text/plain,no','https://bank.example','https://user:secret@example.com'])
  test(`BrowserBridgeProtocolTests: refuse ${url.split(':')[0]} or blocked origin`, () => assert.throws(()=>allowedURL(url,context),{code:'permission_denied'}));
test('BrowserBridgeProtocolTests: explicit origin deny wins', () => assert.throws(()=>allowedURL('https://example.com',{...context,blocked_origins:['https://example.com']}),{code:'permission_denied'}));
test('BrowserBridgeProtocolTests: native consent nonce mandatory, bound, one-shot', async () => {
  const f=fake(), t=await open(f), a={tab_id:t.tab_id,nav_seq:0,step:{kind:'click',ref:'e1'},summary:'Send'};
  await assert.rejects(f.bridge.dispatch('browser.commit',a,context,0),{code:'permission_denied'});
  const p=await f.bridge.dispatch('browser.prepare_commit',a,context,0);
  await f.bridge.dispatch('browser.commit',{...a,authorization_nonce:p.nonce},context,0);
  await assert.rejects(f.bridge.dispatch('browser.commit',{...a,authorization_nonce:p.nonce},context,0),{code:'permission_denied'});
});
test('BrowserBridgeProtocolTests: toolbar Kill cancels pending action immediately', async () => {
  const f=fake(), t=await open(f); let release;
  f.bridge.dom=async ()=>new Promise(r=>{release=r;});
  const running=f.bridge.run({id:'pending',operation:'browser.snapshot',args:{tab_id:t.tab_id,max_nodes:32},context});
  await new Promise(r=>setTimeout(r,0));
  const stopped=f.bridge.stop();
  await running; assert.equal(f.sent.find(m=>m.id==='pending').error.code,'cancelled');
  assert.ok(f.sent.some(m=>m.type==='kill'));
  assert.ok(f.sent.some(m=>m.operation==='browser.stopped'));
  release?.({nodes:[],truncated:false}); // stop's DOM revocation may itself be outstanding
  void stopped;
});
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
async function documentFixture(html) {
  const d=new JSDOM(html,{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  const {installNavigation}=await import('./fixtures/navigation.js');installNavigation(d.window);
  d.window.TextEncoder=TextEncoder; d.window.TextDecoder=TextDecoder;
  d.window.eval(content);
  const run=m=>d.window.SoftmaxDOM(m);
  const snap=(await run({op:'snapshot',nav_seq:0,max_nodes:128})).result;
  return {d,run,snap};
}
test('BrowserBridgeProtocolTests: native begin stops and drains late final consent invocations including rejection',async()=>{
  for(const op of ['browser.prepare_commit','browser.commit'])for(const reject of [false,true]){
    const f=fake(),t=await open(f),page=await documentFixture('<button type="button">Send</button>');
    let clicks=0;page.d.window.document.querySelector('button').addEventListener('click',()=>{clicks++;});
    let entered,release,armed=false,held=false,resumed=false;
    const atEffect=new Promise(r=>entered=r),gate=new Promise(r=>release=r),rules=new Map();
    f.bridge.api.declarativeNetRequest.updateSessionRules=async a=>{
      for(const id of a.removeRuleIds)rules.delete(id);for(const r of a.addRules)rules.set(r.id,r);
    };
    f.bridge.dom=async(_id,m)=>{
      if(armed && !held && m.op===(op==='browser.commit'?'commit':'prepare')){
        held=true;entered();await gate;if(reject)throw Object.assign(new Error('dispatch rejected'),{code:'unavailable'});
      }
      const response=await page.run(m);
      if(response.error)throw Object.assign(new Error(response.error.code),{code:response.error.code});
      return response.result;
    };
    const args={tab_id:t.tab_id,nav_seq:t.nav_seq,step:{kind:'click',ref:page.snap.nodes[0].ref}};
    if(op==='browser.commit')args.authorization_nonce=(await f.bridge.dispatch('browser.prepare_commit',args,context,0)).nonce;
    armed=true;
    const effect=f.bridge.dispatch(op,args,context,0).then(result=>({result}),error=>({error:error.code}));
    await atEffect;
    const beginning=f.bridge.dispatch('task.begin',{},context,0).then(()=>{resumed=true;});
    await new Promise(r=>setImmediate(r));const premature=resumed;
    release();const outcome=await effect;await beginning;
    assert.equal(premature,false,'do not publish successor before final consent invocation settles');
    assert.equal(outcome.error,reject?'unavailable':'cancelled');
    assert.equal(clicks,0);assert.equal(rules.size,1,'resume reinstalls POST barrier');
    assert.equal(f.bridge.commits.size,0);assert.equal(f.bridge.nonces.size,0);
    page.d.window.close();
  }
});
test('BrowserBridgeProtocolTests: unconditional password, OTP, payment and passkey redaction', async () => {
  const f=await documentFixture('<p>Public</p><input type="password" value="PASSWORD"><input autocomplete="section-x one-time-code" value="OTP"><input autocomplete="cc-number" value="CARD"><input autocomplete="username webauthn" value="PASSKEY">');
  const wire=JSON.stringify(f.snap); for (const s of ['PASSWORD','OTP','CARD','PASSKEY']) assert.ok(!wire.includes(s));
  assert.equal(f.snap.nodes.filter(n=>n.name==='[redacted]').length, 4);
  for (const n of f.snap.nodes.filter(n=>n.name==='[redacted]')) {
    const r=await f.run({op:'step',nav_seq:0,step:{kind:'type',ref:n.ref,text:'x'}});
    assert.equal(r.error.code,'permission_denied');
  }
  f.d.window.close();
});
test('BrowserBridgeProtocolTests: batch refuses implicit submit and irreversible named controls', async () => {
  const f=await documentFixture('<button>Send</button><form><button>Continue</button></form><input type="file">');
  for (const node of f.snap.nodes) {
    const r=await f.run({op:'step',nav_seq:0,step:{kind:'click',ref:node.ref}});
    assert.equal(r.error.code,'permission_denied');
  }
  f.d.window.close();
});
test('BrowserBridgeProtocolTests: fixed extractors omit credential fields', async () => {
  const f=await documentFixture('<main><p>public text</p><input type="password" value="secret"><textarea>private draft</textarea></main>');
  const r=await f.run({op:'extract',nav_seq:0,mode:'article',max_bytes:1024});
  assert.ok(r.result.text.includes('public text')); assert.ok(!r.result.text.includes('private draft')); assert.ok(!r.result.text.includes('secret')); f.d.window.close();
});
test('BrowserBridgeProtocolTests: resume invalidates prepared consent even without navigation',async()=>{
  const f=await documentFixture('<button type="button">Send</button>');
  const step={kind:'click',ref:f.snap.nodes.find(n=>n.role==='button').ref};
  let clicks=0;f.d.window.document.querySelector('button').addEventListener('click',()=>{clicks++;});
  const prepared=await f.run({op:'prepare',nav_seq:0,step});
  await f.run({op:'resume'});
  assert.equal((await f.run({op:'commit',nav_seq:0,step,resolved:prepared.result})).error?.code,'conflict');
  assert.equal(clicks,0);
  const fresh=await f.run({op:'prepare',nav_seq:0,step});
  assert.ok((await f.run({op:'commit',nav_seq:0,step,resolved:fresh.result})).result);
  assert.equal(clicks,1,'fresh native consent remains usable');
  f.d.window.close();
});
test('BrowserBridgeProtocolTests: consent invalidated by form action or payload change', async () => {
  const f=await documentFixture('<form action="/send" method="post"><input name="recipient" value="Alice"><button>Send</button></form>');
  const node=f.snap.nodes.find(n=>n.role==='button');
  const step={kind:'click',ref:node.ref};
  for (const change of [() => {f.d.window.document.querySelector('form').action='/changed';},
    () => {f.d.window.document.querySelector('input').value='Mallory';}]) {
    const prepared=await f.run({op:'prepare',nav_seq:0,step});
    assert.ok(prepared.result?.token,JSON.stringify(prepared));
    change();
    const result=await f.run({op:'commit',nav_seq:0,step,resolved:prepared.result});
    assert.equal(result.error.code,'conflict');
  }
  f.d.window.close();
});
test('BrowserBridgeProtocolTests: stopped executor resumes only new work and cancels old wait', async () => {
  const f=await documentFixture('<p>hello</p>');
  const old=f.run({op:'step',nav_seq:0,step:{kind:'wait_for',text:'never',timeout_ms:1000}});
  await f.run({op:'stop'}); await f.run({op:'resume'});
  assert.equal((await old).error.code,'cancelled');
  const fresh=await f.run({op:'snapshot',nav_seq:1,max_nodes:32});
  assert.ok(fresh.result.nodes.length>0); f.d.window.close();
});
test('BrowserBridgeProtocolTests: batch refusal returns partial progress on the wire', async () => {
  const f=fake(), t=await open(f); let n=0;
  f.bridge.dom=async (_id,m) => {
    if (m.op==='snapshot') return {nodes:[],truncated:false};
    n++; if (n>1) { const e=new Error('permission_denied'); e.code='permission_denied'; throw e; }
    return {};
  };
  const r=await f.bridge.dispatch('browser.batch',{tab_id:t.tab_id,nav_seq:0,steps:[{kind:'scroll',dy_px:1},{kind:'scroll',dy_px:1},{kind:'scroll',dy_px:1}]},context,0);
  assert.equal(r.completed,1); assert.equal(r.stop,'error'); assert.equal(r.snapshot.tab_id, t.tab_id);
});
test('BrowserBridgeProtocolTests: batch dialog stop is a closed result not a thrown error', async () => {
  const f=fake(), t=await open(f);
  f.bridge.dom=async (_id,m) => {
    if (m.op==='snapshot') return {nodes:[],truncated:false};
    const e=new Error('dialog'); e.code='dialog'; throw e;
  };
  const r=await f.bridge.dispatch('browser.batch',{tab_id:t.tab_id,nav_seq:0,steps:[{kind:'click',ref:'e1'}]},context,0);
  assert.equal(r.stop,'dialog'); assert.equal(r.completed,0);
});
const interceptSrc=await readFile(new URL('../intercept.js',import.meta.url),'utf8');
async function documentFixtureWithIntercept(html) {
  const d=new JSDOM(html,{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  const {installNavigation}=await import('./fixtures/navigation.js');installNavigation(d.window);
  d.window.TextEncoder=TextEncoder; d.window.TextDecoder=TextDecoder;
  d.window.eval(interceptSrc); d.window.eval(content);
  const run=m=>d.window.SoftmaxDOM(m);
  const snap=(await run({op:'snapshot',nav_seq:0,max_nodes:128})).result;
  return {d,run,snap};
}
test('BrowserBridgeProtocolTests: page-world form.submit is fenced during batch', async () => {
  const f=await documentFixtureWithIntercept('<form action="/send" method="post"><input name="x" value="1"><button>Ok</button></form>');
  const form=f.d.window.document.querySelector('form');
  let fired=false; form.addEventListener('submit', () => { fired=true; });
  await f.run({op:'step',nav_seq:0,step:{kind:'scroll',dy_px:1}});
  form.submit();
  assert.equal(fired, false);
  assert.equal(f.d.window.document.documentElement.getAttribute('data-softmax-batch'), '1');
  f.d.window.close();
});
test('BrowserBridgeProtocolTests: dismiss_banner clicks a named close control', async () => {
  const f=await documentFixture('<div><button type="button" aria-label="Got it">x</button></div>');
  const r=await f.run({op:'step',nav_seq:0,step:{kind:'dismiss_banner'}});
  assert.ok(r.result, JSON.stringify(r));
  f.d.window.close();
});
