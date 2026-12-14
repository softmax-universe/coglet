import {test} from 'node:test';
import {ResourceType} from './fixtures/dnr.js';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {BrowserBridge} from '../bridge.js';
const context={task_id:'task-a',allowed_origins:['https://example.com'],blocked_origins:[]};
function fake() {
  const tabs=new Map([[1,{id:1,url:'https://example.com',active:true,windowId:1,index:0,groupId:-1}]]);
  const removed=[]; let next=2, group=8, value;
  const store={load:async()=>structuredClone(value),save:async v=>{value=structuredClone(v);}};
  const rules=new Map();
  const api={declarativeNetRequest:{ResourceType,updateSessionRules:async({removeRuleIds=[],addRules=[]})=>{for(const id of removeRuleIds)rules.delete(id);for(const r of addRules)rules.set(r.id,r);}},runtime:{getURL:path=>`chrome-extension://softmax/${path}`},tabs:{
    get:async id=>{assert.ok(tabs.has(id)); return {...tabs.get(id)};},
    query:async q=>[...tabs.values()].filter(t=>(!q.active||t.active)&&(!q.windowId||q.windowId===t.windowId)).map(t=>({...t})),
    create:async a=>{const t={...a,id:next++,groupId:-1};tabs.set(t.id,t);return {...t};},
    update:async(id,a)=>{Object.assign(tabs.get(id),a);return {...tabs.get(id)};},
    remove:async id=>{removed.push(id);tabs.delete(id);},
    group:async a=>{if(a.groupId!==undefined && ![...tabs.values()].some(t=>t.groupId===a.groupId))throw new Error('No group with id '+a.groupId);const id=a.groupId??group++;for(const t of a.tabIds)tabs.get(t).groupId=id;return id;},
    ungroup:async ids=>{for(const id of ids)tabs.get(id).groupId=-1;},
    captureVisibleTab:async()=> 'data:image/png;base64,PRIVATE'
  },tabGroups:{update:async()=>{},get:async id=>{if(![...tabs.values()].some(t=>t.groupId===id))throw new Error('No group');return {id};}}};
  const sent=[];
  const dom=async(_id,m)=>m.op==='snapshot'?{nodes:[],truncated:false}:m.op==='prepare'?{target:'button: Send'}:{token:'document:0'};
  const f={tabs,removed,sent,store,api,rules,value:()=>value};
  f.bridge=new BrowserBridge(api,m=>sent.push(m),dom,store);
  f.restart=async()=>{const b=new BrowserBridge(api,m=>sent.push(m),f.bridge.dom,store);await b.restore();f.bridge=b;};
  return f;
}
async function open(f,ctx=context){if(!f.bridge.tasks.has(ctx.task_id))await f.bridge.dispatch('task.begin',{},ctx,f.bridge.epoch);return f.bridge.dispatch('browser.open',{url:'https://example.com/task'},ctx,f.bridge.epoch);}
test('BrowserBridgeProtocolTests: MV3 restart restores cleanup ownership but no authority or nonce',async()=>{
  const f=fake(),t=await open(f);
  const p=await f.bridge.dispatch('browser.prepare_commit',{tab_id:t.tab_id,nav_seq:0,step:{kind:'click',ref:'e1'}},context,0);
  await f.restart();
  assert.equal(f.bridge.stopped,true);assert.equal(f.bridge.nonces.size,0);assert.equal(f.bridge.tabs.get(t.tab_id).nav,1);
  assert.ok(!JSON.stringify(f.value()).includes('allowed_origins'));
  await assert.rejects(f.bridge.dispatch('browser.snapshot',{tab_id:t.tab_id,max_nodes:32},context,0),{code:'cancelled'});
  await f.bridge.dispatch('task.begin',{},context,0);
  await assert.rejects(f.bridge.dispatch('browser.commit',{tab_id:t.tab_id,nav_seq:1,step:{kind:'click',ref:'e1'},authorization_nonce:p.nonce},context,0),{code:'permission_denied'});
  await f.bridge.dispatch('task.end',{},context,0);assert.deepEqual(f.removed,[t.tab_id]);assert.ok(f.tabs.has(1));
});
test('BrowserBridgeProtocolTests: recovery retains kept tabs and returns joined user tabs',async()=>{
  const f=fake(),t=await open(f);
  await f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'waiting'},context,0);
  f.tabs.get(1).groupId=22;f.tabs.set(99,{id:99,url:'https://example.com',windowId:1,index:10,groupId:22});await f.bridge.dispatch('task.join_active',{},context,0);
  await f.restart();await f.bridge.dispatch('task.end',{},context,0);
  assert.deepEqual(f.removed,[]);assert.equal(f.tabs.get(1).groupId,22);assert.equal(f.value().tabs.length,0);
});
test('BrowserBridgeProtocolTests: recovery never adopts moved tabs or IDs from a fresh browser session',async()=>{
  const f=fake(),t=await open(f);f.tabs.get(t.tab_id).groupId=77;await f.restart();
  assert.equal(f.bridge.tabs.size,0);await f.bridge.dispatch('task.end',{},context,0);assert.deepEqual(f.removed,[]);
  const fresh=new BrowserBridge(f.api,()=>{},f.bridge.dom,{load:async()=>undefined,save:async()=>{}});
  await fresh.restore();assert.equal(fresh.tabs.size,0);
});
test('BrowserBridgeProtocolTests: begin one recovered task cannot resume another',async()=>{
  const f=fake(),a=await open(f),other={...context,task_id:'task-b'},b=await open(f,other);
  await f.restart();await f.bridge.dispatch('task.begin',{},context,0);
  await assert.rejects(f.bridge.dispatch('browser.snapshot',{tab_id:b.tab_id,max_nodes:32},other,0),{code:'cancelled'});
  await f.bridge.dispatch('browser.snapshot',{tab_id:a.tab_id,max_nodes:32},context,0);
});
test('BrowserBridgeProtocolTests: session write failure is sticky and cannot be resumed',async()=>{
  const f=fake(),t=await open(f);f.bridge.store={save:async()=>{throw new Error('quota');}};
  await assert.rejects(f.bridge.dispatch('browser.keep',{tab_id:t.tab_id,why:'result'},context,0),{code:'unavailable'});
  await assert.rejects(f.bridge.dispatch('task.begin',{},context,f.bridge.epoch),{code:'cancelled'});
});
test('BrowserBridgeProtocolTests: Stop during recovered begin cannot reenable executor',async()=>{
  const f=fake();await open(f);await f.restart();
  let release;f.bridge.dom=async(_id,m)=>m.op==='resume'?new Promise(r=>{release=r;}):{};
  const begin=f.bridge.dispatch('task.begin',{},context,0);
  await new Promise(r=>setTimeout(r,0));await f.bridge.stop();release({});
  await assert.rejects(begin,{code:'cancelled'});assert.equal(f.bridge.stopped,true);
});
test('BrowserBridgeProtocolTests: disconnect cleanup needs no native task.end and never closes the user tab',async()=>{
  const f=fake(),a=await open(f);await f.bridge.dispatch('task.join_active',{},context,0);
  await f.bridge.stop('extension_disconnected');await f.bridge.cleanupAll();
  assert.deepEqual(f.removed,[a.tab_id]);assert.equal(f.tabs.get(1).groupId,-1);
  assert.equal(f.rules.size,0);assert.equal(f.value().tasks.length,0);
});
test('BrowserBridgeProtocolTests: one failed cleanup cannot strand another task and retry keeps custody',async()=>{
  const f=fake(),a=await open(f),other={...context,task_id:'other'};
  await f.bridge.dispatch('task.begin',{},other,0);await f.bridge.dispatch('task.join_active',{},other,0);
  const remove=f.api.tabs.remove;f.api.tabs.remove=async()=>{throw new Error('transient remove failure');};
  await f.bridge.stop('extension_disconnected');await assert.rejects(f.bridge.cleanupAll(),{code:'unavailable'});
  assert.equal(f.tabs.get(1).groupId,-1);assert.equal(f.rules.has(2),false);
  assert.equal(f.bridge.tasks.has(other.task_id),false);assert.equal(f.bridge.tabs.has(a.tab_id),true);
  f.api.tabs.remove=remove;await f.bridge.cleanupAll();assert.equal(f.rules.size,0);assert.equal(f.bridge.tabs.size,0);
});
test('BrowserBridgeProtocolTests: ended recovery attempts every task despite an unrelated cleanup failure',async()=>{
  const f=fake(),a=await open(f),other={...context,task_id:'other'};
  await f.bridge.dispatch('task.begin',{},other,0);await f.bridge.dispatch('task.join_active',{},other,0);
  for(const t of f.bridge.tasks.values())t.ended=true;await f.bridge.persist();
  const remove=f.api.tabs.remove;f.api.tabs.remove=async()=>{throw new Error('transient remove failure');};
  const recovered=new BrowserBridge(f.api,()=>{},f.bridge.dom,f.store);
  await assert.rejects(recovered.restore(),{code:'unavailable'});
  assert.equal(f.tabs.get(1).groupId,-1);assert.equal(f.rules.has(2),false);
  assert.equal(recovered.tabs.has(a.tab_id),true);f.api.tabs.remove=remove;
  await recovered.cleanupAll();assert.equal(f.rules.size,0);assert.equal(recovered.tabs.size,0);
});
test('BrowserBridgeProtocolTests: every new task needs its own native begin even after another task resumes',async()=>{
  const f=fake();
  await assert.rejects(f.bridge.dispatch('browser.open',{url:'https://example.com'},context,0),{code:'cancelled'});
  await f.bridge.stop();
  const other={...context,task_id:'other'};
  await f.bridge.dispatch('task.begin',{},other,f.bridge.epoch);
  const fresh={...context,task_id:'fresh'};
  await assert.rejects(f.bridge.dispatch('browser.open',{url:'https://example.com'},fresh,f.bridge.epoch),{code:'cancelled'});
  await f.bridge.dispatch('task.begin',{},fresh,f.bridge.epoch);
  assert.ok((await f.bridge.dispatch('browser.open',{url:'https://example.com'},fresh,f.bridge.epoch)).tab_id);
});
for(const failure of ['timeout','tabs.get'])test(`BrowserBridgeProtocolTests: failed open ${failure} releases its rule and recovery requires begin`,async()=>{
  const f=fake(),settle=f.bridge.settle.bind(f.bridge),calls=[];
  const fence=f.bridge.fenceMutating.bind(f.bridge);
  f.bridge.fenceMutating=async(id,allow)=>{calls.push([id,allow]);return fence(id,allow);};
  f.bridge.settle=async(id,epoch)=>{
    assert.ok(f.rules.has(id+1),'barrier installed before waiting');
    if(failure==='timeout'){
      f.tabs.get(id).status='loading';return settle(id,epoch,0);
    }
    const get=f.api.tabs.get;f.api.tabs.get=async()=>{throw new Error('tab lookup failed');};
    try{return await settle(id,epoch);}finally{f.api.tabs.get=get;}
  };
  await assert.rejects(open(f),failure==='timeout'?{code:'deadline_exceeded'}:/tab lookup failed/);
  assert.deepEqual(calls,[[2,false],[2,true]]);assert.equal(f.rules.size,0);
  assert.equal(f.bridge.tabs.get(2).suspended,true);
  await assert.rejects(f.bridge.dispatch('browser.batch',{tab_id:2,nav_seq:0,steps:[{kind:'click_at',x_milli:1,y_milli:1}]},context,0),{code:'cancelled'});
  f.tabs.get(2).status='complete';await f.restart();
  assert.equal(f.bridge.tabs.get(2).suspended,true);
  await assert.rejects(f.bridge.dispatch('browser.snapshot',{tab_id:2,max_nodes:32},context,0),{code:'cancelled'});
  await f.bridge.dispatch('task.begin',{},context,0);
  assert.ok(f.rules.has(3),'native begin reinstalls the barrier before resuming');
  await f.bridge.dispatch('task.end',{},context,0);assert.equal(f.rules.size,0);
});
test('BrowserBridgeProtocolTests: open settling deadline never claims a still-loading page completed',async()=>{
  const f=fake();f.tabs.get(1).status='loading';
  await assert.rejects(f.bridge.settle(1,0,0),{code:'deadline_exceeded'});
  f.tabs.get(1).status='complete';assert.equal((await f.bridge.settle(1,0,0)).status,'complete');
});
test('BrowserBridgeProtocolTests: failed begin never resumes part of a task through another task',async()=>{
  const f=fake(),a=await open(f),b=await open(f);await f.bridge.stop();
  f.tabs.get(b.tab_id).url='https://denied.example';
  await assert.rejects(f.bridge.dispatch('task.begin',{},context,f.bridge.epoch),{code:'permission_denied'});
  await f.bridge.dispatch('task.begin',{}, {...context,task_id:'other'},f.bridge.epoch);
  await assert.rejects(f.bridge.dispatch('browser.snapshot',{tab_id:a.tab_id,max_nodes:32},context,f.bridge.epoch),{code:'cancelled'});
});
test('BrowserBridgeProtocolTests: close final group member permits a fresh group on next open',async()=>{
  const f=fake(),a=await open(f);await f.bridge.dispatch('browser.close',{tab_id:a.tab_id},context,0);
  assert.ok((await open(f)).tab_id);
});
test('BrowserBridgeProtocolTests: removed tab releases its network rule',async()=>{
  const f=fake(),a=await open(f);assert.equal(f.rules.size,1);
  f.tabs.delete(a.tab_id);await f.bridge.removed(a.tab_id);assert.equal(f.rules.size,0);
});
test('BrowserBridgeProtocolTests: ending task drains commit before releasing user network barrier',async()=>{
  const f=fake();await f.bridge.dispatch('task.begin',{},context,0);await f.bridge.dispatch('task.join_active',{},context,0);
  const a={tab_id:1,nav_seq:0,step:{kind:'click',ref:'e1'}};
  const p=await f.bridge.dispatch('browser.prepare_commit',a,context,0);
  let release,entered;const started=new Promise(r=>{entered=r;});
  f.bridge.dom=async(_id,m)=>{if(m.op==='commit'){entered();await new Promise(r=>{release=r;});}};
  const commit=f.bridge.dispatch('browser.commit',{...a,authorization_nonce:p.nonce},context,0);
  await started;const ending=f.bridge.dispatch('task.end',{},context,0);await new Promise(r=>setTimeout(r,0));release();
  await assert.rejects(commit,{code:'cancelled'});await ending;
  assert.equal(f.rules.size,0);assert.equal(f.tabs.get(1).groupId,-1);assert.equal(f.bridge.tabs.size,0);
});
test('BrowserBridgeProtocolTests: worker death during task.end cannot restore task authority',async()=>{
  const f=fake(),a=await open(f);let entered;const started=new Promise(r=>{entered=r;});
  f.bridge.dom=async(_id,m)=>{if(m.op==='stop'){entered();return new Promise(()=>{});}return {};};
  void f.bridge.dispatch('task.end',{},context,0);await started;
  const saved=f.value();assert.equal(saved.tasks[0].ended,true);
  // Simulate a successor worker with a working document executor.
  f.bridge.dom=async()=>({});await f.restart();
  assert.equal(f.tabs.has(a.tab_id),false);assert.equal(f.rules.size,0);assert.ok(f.tabs.has(1));
});
function activate(f,t){f.tabs.get(1).active=false;f.tabs.get(t.tab_id).active=true;}
test('BrowserBridgeProtocolTests: successful screenshot uses private frame route only',async()=>{
  const f=fake(),t=await open(f);activate(f,t);
  const r=await f.bridge.dispatch('browser.screenshot',{tab_id:t.tab_id},context,0);
  assert.ok(r.__privateFrame);assert.equal(Object.keys(r).length,1);
});
for(const race of ['tab ABA','navigation ABA','DOM ABA','Stop'])test(`BrowserBridgeProtocolTests: screenshot discards ${race} pixels`,async()=>{
  const f=fake(),t=await open(f);activate(f,t);
  f.api.tabs.captureVisibleTab=async()=>{
    if(race==='tab ABA'){f.bridge.viewChanged();f.bridge.viewChanged();}
    if(race==='navigation ABA'){await f.bridge.navigated(t.tab_id,'https://example.com/other');await f.bridge.navigated(t.tab_id,'https://example.com/task');}
    if(race==='DOM ABA')f.bridge.dom=async()=>{throw Object.assign(new Error('conflict'),{code:'conflict'});};
    if(race==='Stop')await f.bridge.stop();
    return 'data:image/png;base64,PRIVATE';
  };
  await f.bridge.run({id:'capture',operation:'browser.screenshot',args:{tab_id:t.tab_id},context});
  assert.ok(f.sent.find(m=>m.id==='capture').error);assert.ok(!JSON.stringify(f.sent).includes('PRIVATE'));
});
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
function documentFixture(html){
  const d=new JSDOM(html,{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  d.window.chrome={dom:{openOrClosedShadowRoot:el=>el.shadowRoot}};
  d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;d.window.eval(content);
  return {d,run:m=>d.window.SoftmaxDOM(m)};
}
test('BrowserBridgeProtocolTests: screenshot refuses hidden credentials and uninspectable content',async()=>{
  for(const html of ['<input type="password" hidden>','<input autocomplete="section-login one-time-code">','<iframe></iframe>','<secret-login></secret-login>']){
    const f=documentFixture(html);assert.equal((await f.run({op:'screenshot_check'})).error.code,'permission_denied');f.d.window.close();
  }
});
test('BrowserBridgeProtocolTests: screenshot detects transient credential and document replacement',async()=>{
  const f=documentFixture('<p>public</p>'),g=documentFixture('<p>public</p>');
  const before=(await f.run({op:'screenshot_check'})).result;
  const input=f.d.window.document.createElement('input');input.type='password';f.d.window.document.body.append(input);input.remove();
  assert.equal((await f.run({op:'screenshot_check',token:before.token})).error.code,'conflict');
  assert.equal((await g.run({op:'screenshot_check',token:before.token})).error.code,'conflict');
  f.d.window.close();g.d.window.close();
});

test('BrowserBridgeProtocolTests: task.end during tabs.create never persists an ownerless tab',async()=>{
  const f=fake(),create=f.api.tabs.create;let release,entered;
  const started=new Promise(r=>{entered=r;});
  f.api.tabs.create=async a=>{const tab=await create(a);entered();return new Promise(r=>{release=()=>r(tab);});};
  const opening=open(f);await started;await f.bridge.dispatch('task.end',{},context,0);release();
  await assert.rejects(opening,{code:'cancelled'});
  assert.equal(f.value().tabs.length,0);assert.equal(f.value().tasks.length,0);assert.deepEqual(f.removed,[2]);
  await f.restart();assert.equal(f.bridge.tabs.size,0);
});
for(const stage of ['create','group'])test(`BrowserBridgeProtocolTests: worker death inside tabs.${stage} leaves recoverable scratch ownership`,async()=>{
  const f=fake(),original=f.api.tabs[stage];let entered;
  const started=new Promise(r=>{entered=r;});
  f.api.tabs[stage]=async a=>{
    // In create the side effect occurred but the worker never received its ID.
    // In group it dies before receiving the grouping result.
    if(stage==='create')await original(a);
    entered();return new Promise(()=>{});
  };
  void open(f);await started;await f.restart();
  assert.equal(f.bridge.tabs.size,1);assert.equal(f.bridge.stopped,true);
  await f.bridge.dispatch('task.end',{},context,0);assert.deepEqual(f.removed,[2]);assert.ok(f.tabs.has(1));
});
test('BrowserBridgeProtocolTests: bad session row cannot wedge valid ownership recovery',async()=>{
  const f=fake(),t=await open(f),saved=structuredClone(f.value());
  saved.tabs.push({id:999,task:'missing'});saved.tasks.push(null);
  f.store.load=async()=>saved;await f.restart();
  assert.equal(f.bridge.tabs.size,1);await f.bridge.dispatch('task.end',{},context,0);assert.deepEqual(f.removed,[t.tab_id]);
});
test('BrowserBridgeProtocolTests: a stale executor without screenshot fence tokens never captures',async()=>{
  const f=fake(),t=await open(f);activate(f,t);let captured=false;
  f.bridge.dom=async()=>({});f.api.tabs.captureVisibleTab=async()=>{captured=true;return 'PRIVATE';};
  await assert.rejects(f.bridge.dispatch('browser.screenshot',{tab_id:t.tab_id},context,0),{code:'unavailable'});
  assert.equal(captured,false);
});

for(const cancellation of ['Stop','task.end'])test(`BrowserBridgeProtocolTests: ${cancellation} while querying cannot join a user tab`,async()=>{
  const f=fake();await f.bridge.dispatch('task.begin',{},context,0);let release;
  f.api.tabs.query=async()=>new Promise(r=>{release=()=>r([{...f.tabs.get(1)}]);});
  const joining=f.bridge.dispatch('task.join_active',{},context,0);
  if(cancellation==='Stop')await f.bridge.stop();else await f.bridge.dispatch('task.end',{},context,0);
  release();await assert.rejects(joining,{code:'cancelled'});
  assert.equal(f.bridge.tabs.size,0);assert.equal(f.tabs.get(1).groupId,-1);assert.deepEqual(f.removed,[]);
});
test('BrowserBridgeProtocolTests: task.end waits for in-flight user grouping before restoring original group',async()=>{
  const f=fake();await f.bridge.dispatch('task.begin',{},context,0);f.tabs.get(1).groupId=22;f.tabs.set(99,{id:99,url:'https://example.com',windowId:1,index:10,groupId:22});let release,entered;const original=f.api.tabs.group;
  const started=new Promise(r=>{entered=r;});
  f.api.tabs.group=async a=>{
    if(a.groupId===22)return original(a);
    entered();await new Promise(r=>{release=r;});return original(a);
  };
  const joining=f.bridge.dispatch('task.join_active',{},context,0);await started;
  const ending=f.bridge.dispatch('task.end',{},context,0);release();
  await assert.rejects(joining,{code:'cancelled'});await ending;
  assert.equal(f.tabs.get(1).groupId,22);assert.equal(f.value().tabs.length,0);assert.equal(f.value().tasks.length,0);
});
test('BrowserBridgeProtocolTests: task.end before create dispatch removes its cancelled intent',async()=>{
  const f=fake(),save=f.store.save;let release,entered;const started=new Promise(r=>{entered=r;});
  let first=true;
  f.store.save=async v=>{if(first){first=false;entered();await new Promise(r=>{release=r;});}await save(v);};
  const opening=open(f);await started;const ending=f.bridge.dispatch('task.end',{},context,0);release();
  await assert.rejects(opening,{code:'cancelled'});await ending;
  assert.equal(f.value().intents.length,0);assert.equal(f.value().tasks.length,0);assert.equal(f.tabs.size,1);
  await f.bridge.dispatch('task.begin',{},context,0);assert.ok((await open(f)).tab_id);
});
test('BrowserBridgeProtocolTests: screenshot fails closed without closed-shadow inspection API',async()=>{
  const f=documentFixture('<p>public</p>');delete f.d.window.chrome;
  assert.equal((await f.run({op:'screenshot_check'})).error.code,'permission_denied');f.d.window.close();
});
test('BrowserBridgeProtocolTests: network barrier failure never navigates a scratch tab to a signed-in origin',async()=>{
  const f=fake();f.api.declarativeNetRequest.updateSessionRules=async()=>{throw new Error('denied');};
  await assert.rejects(open(f),{code:'permission_denied'});
  assert.ok([...f.tabs.values()].filter(t=>t.id!==1).every(t=>t.url.startsWith('chrome-extension://softmax/scratch.html#')));
});
