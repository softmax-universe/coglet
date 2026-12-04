import {test} from 'node:test';
import {ResourceType} from './fixtures/dnr.js';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {BrowserBridge} from '../bridge.js';
import {installNavigation} from './fixtures/navigation.js';
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');

test('BrowserBridgeProtocolTests: mutating barrier excludes no request resource types, including main-frame and ping',async()=>{
  let update;
  const bridge=new BrowserBridge({declarativeNetRequest:{ResourceType,updateSessionRules:async value=>{update=value;}}},()=>{},async()=>({}));
  await bridge.fenceMutating(7,false);
  assert.deepEqual(update.addRules[0].condition.resourceTypes,Object.values(ResourceType));
  assert.equal(update.addRules[0].condition.excludedResourceTypes,undefined);
  assert.deepEqual(update.addRules[0].condition.requestMethods,['post','put','delete','patch']);
  await bridge.fenceMutating(7,true);
  assert.deepEqual(update,{removeRuleIds:[8],addRules:[]});
});

test('BrowserBridgeProtocolTests: unknown DNR resource enum fails closed while barrier removal remains available',async()=>{
  let calls=0;
  const bridge=new BrowserBridge({declarativeNetRequest:{updateSessionRules:async()=>{calls++;}}},()=>{},async()=>({}));
  await assert.rejects(bridge.fenceMutating(7,false),{code:'unavailable'});
  assert.equal(calls,0);
  await bridge.fenceMutating(7,true);assert.equal(calls,1);
});

for(const kind of ['click_at','drag_at'])test(`BrowserBridgeProtocolTests: ${kind} refuses sensitive origins even on a noninteractive div`,async()=>{
  const d=new JSDOM('<div id="target">Ordinary area</div>',{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  try {
    installNavigation(d.window);
    d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;
    const el=d.window.document.querySelector('#target');
    d.window.document.elementsFromPoint=()=>[el];
    let effects=0;for(const event of ['click','mousedown','mousemove','mouseup'])el.addEventListener(event,()=>{effects++;});
    d.window.eval(content);
    const run=m=>d.window.SoftmaxDOM(m);
    await run({op:'snapshot',nav_seq:0,max_nodes:32});
    const step={kind,x_milli:5000,y_milli:5000,...(kind==='drag_at'?{to_x_milli:6000,to_y_milli:6000}:{})};
    const refused=await run({op:'step',nav_seq:0,step,sensitive_origin:true});
    assert.equal(refused.error?.code,'permission_denied');assert.equal(effects,0);
    assert.ok((await run({op:'step',nav_seq:0,step,sensitive_origin:false})).result);
    assert.equal(effects,kind==='click_at'?1:3);
    effects=0;
    const prepared=await run({op:'prepare',nav_seq:0,step,sensitive_origin:true});assert.ok(prepared.result);
    assert.ok((await run({op:'commit',nav_seq:0,step,sensitive_origin:true,resolved:prepared.result})).result);
    assert.equal(effects,kind==='click_at'?1:3,'explicit native commit remains separately available');
  } finally {d.window.close();}
});
