import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {installNavigation} from './fixtures/navigation.js';
import {BrowserBridge} from '../bridge.js';
import {ResourceType} from './fixtures/dnr.js';
const source=await readFile(new URL('../content.js',import.meta.url),'utf8');
for(const kind of ['click_at','drag_at'])test(`BrowserBridgeProtocolTests: origin change during open releases barrier before a later ${kind}`,async()=>{
  const ctx={task_id:'navigation',allowed_origins:['https://example.com','https://other.example'],blocked_origins:[]};
  const tab={id:7,url:'https://example.com/before',status:'complete'},rules=new Map(),events=[];
  let waiting,release;const entered=new Promise(r=>{waiting=r;});
  const api={declarativeNetRequest:{ResourceType,updateSessionRules:async({removeRuleIds,addRules})=>{
    for(const id of removeRuleIds)rules.delete(id);for(const r of addRules)rules.set(r.id,r);
    events.push(addRules.length?'block':'release');
  }},tabs:{
    update:async(_id,a)=>{
      const previous={...tab};Object.assign(tab,a,{status:'loading'});
      // Chromium may return the previous URL with the request in pendingUrl.
      return {...previous,pendingUrl:a.url,status:'loading'};
    },
    get:async()=>{
      if(tab.status==='loading'){waiting();await new Promise(r=>{release=r;});}
      return {...tab};
    }
  }};
  const bridge=new BrowserBridge(api,()=>{},async(_id,m)=>{events.push(m.op);return {nodes:[]};});
  await bridge.dispatch('task.begin',{},ctx,0);
  bridge.tabs.set(7,{task:ctx.task_id,owned:true,nav:0,policy:ctx});
  await bridge.fenceMutating(7,false);
  const opening=bridge.dispatch('browser.open',{tab_id:7,url:'https://example.com/next'},ctx,0);
  await entered;
  tab.url='https://other.example/redirect';tab.status='complete';
  await bridge.navigated(7,tab.url);release();
  await assert.rejects(opening,{code:'conflict'});
  assert.equal(rules.size,0);assert.deepEqual(events,['block','stop','release']);
  await assert.rejects(bridge.dispatch('browser.batch',{tab_id:7,nav_seq:1,steps:[{kind,x_milli:1,y_milli:1,to_x_milli:2,to_y_milli:2}]},ctx,0),{code:'cancelled'});
  assert.deepEqual(events,['block','stop','release'],'no DOM step can follow the released barrier');
});
function fixture() {
  const d=new JSDOM('<p>Before</p><button type="button" aria-label="Continue">Continue</button>',{url:'https://example.com/',runScripts:'outside-only',pretendToBeVisual:true});
  installNavigation(d.window);d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;d.window.eval(source);
  return {d,run:m=>d.window.SoftmaxDOM(m)};
}
test('BrowserBridgeProtocolTests: fresh snapshots cannot reauthorize a pending old-navigation wait',async()=>{
  const f=fixture();
  try {
    await f.run({op:'snapshot',nav_seq:0,max_nodes:32});
    const waiting=f.run({op:'step',nav_seq:0,step:{kind:'wait_for',text:'After',timeout_ms:1000}});
    f.d.window.history.pushState({},'','/');
    await f.run({op:'snapshot',nav_seq:1,max_nodes:32});
    f.d.window.document.querySelector('p').textContent='After';
    assert.equal((await waiting).error?.code,'conflict');
  } finally {f.d.window.close();}
});
test('BrowserBridgeProtocolTests: an authorized commit can cause its own history navigation',async()=>{
  const f=fixture();
  try {
    const snap=(await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).result;
    const step={kind:'click',ref:snap.nodes.find(n=>n.name==='Continue').ref};
    f.d.window.document.querySelector('button').onclick=()=>f.d.window.history.pushState({},'','/next');
    const resolved=(await f.run({op:'prepare',nav_seq:0,step})).result;
    assert.ok((await f.run({op:'commit',nav_seq:0,step,resolved})).result);
    assert.equal(f.d.window.location.pathname,'/next');
    assert.ok((await f.run({op:'snapshot',nav_seq:1,max_nodes:32})).result);
  } finally {f.d.window.close();}
});
