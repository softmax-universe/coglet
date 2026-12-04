import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {BrowserBridge} from '../bridge.js';
import {installNavigation} from './fixtures/navigation.js';
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
const bytes=s=>new TextEncoder().encode(s).length;
// Cross-language vectors are captured from this executor and consumed by the
// Runtime native receipt test against the actual pinned product catalog.
const vectors=JSON.parse(await readFile(new URL('./fixtures/unicode-snapshots.json',import.meta.url),'utf8'));

for(const unit of ['é','界','😀','e\u0301','\ufffd'])test(`BrowserBridgeProtocolTests: UTF-8 bounded snapshot and prepared target ${unit}`,async()=>{
  const d=new JSDOM('<button type="button"></button><input>',{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  try {
    installNavigation(d.window);d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;
    const button=d.window.document.querySelector('button'),input=d.window.document.querySelector('input');
    button.setAttribute('aria-label',unit.repeat(300));button.setAttribute('role',unit.repeat(80));
    input.value=unit.repeat(1100);d.window.eval(content);
    const snapshot=(await d.window.SoftmaxDOM({op:'snapshot',nav_seq:0,max_nodes:32})).result;
    for(const node of snapshot.nodes){assert.ok(bytes(node.name)<=256);assert.ok(bytes(node.role)<=64);if(node.value)assert.ok(bytes(node.value)<=1024);}
    for(const text of snapshot.nodes.flatMap(n=>[n.name,n.role,n.value??''])){
      assert.equal(text,new TextDecoder('utf-8',{fatal:true}).decode(new TextEncoder().encode(text)));
      assert.ok(!text.includes('\ufffd')||unit==='\ufffd','never introduce a partial-codepoint replacement');
    }
    const prepared=await d.window.SoftmaxDOM({op:'prepare',nav_seq:0,step:{kind:'click',ref:snapshot.nodes[0].ref}});
    assert.ok(bytes(prepared.result.target)<=256);
    const bridge=new BrowserBridge({tabs:{get:async()=>({url:'https://example.com',title:unit.repeat(300)})}},()=>{},async()=>snapshot);
    bridge.tabs.set(1,{nav:0,task:'task',policy:{allowed_origins:['https://example.com'],blocked_origins:[]}});
    const result=await bridge.snapshot(1,{allowed_origins:['https://example.com'],blocked_origins:[]});
    assert.ok(bytes(result.title)<=256);
    assert.deepEqual(JSON.parse(JSON.stringify(result)),vectors.find(v=>v.unit===unit).snapshot);
  } finally {d.window.close();}
});

test('BrowserBridgeProtocolTests: sensitive classification sees the full name beyond the byte-bounded display label',async()=>{
  const d=new JSDOM('<button type="button"></button>',{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  try {
    installNavigation(d.window);d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;
    const button=d.window.document.querySelector('button');button.setAttribute('aria-label','界'.repeat(100)+' Buy');
    let clicks=0;button.onclick=()=>clicks++;d.window.eval(content);
    const snapshot=(await d.window.SoftmaxDOM({op:'snapshot',nav_seq:0,max_nodes:32})).result;
    const result=await d.window.SoftmaxDOM({op:'step',nav_seq:0,step:{kind:'click',ref:snapshot.nodes[0].ref}});
    assert.equal(result.error?.code,'permission_denied');assert.equal(clicks,0);
  } finally {d.window.close();}
});
