import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
const intercept=await readFile(new URL('../intercept.js',import.meta.url),'utf8');
function fixture(){
  const d=new JSDOM('<input aria-label="Draft"><button type="button" aria-label="Send">Send</button>',{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;let sent=0;
  d.window.fetch=async()=>{sent++;return {};};d.window.eval(intercept);d.window.eval(content);
  d.window.document.querySelector('button').addEventListener('click',()=>{void d.window.fetch('/send',{method:'POST'}).catch(()=>{});});
  return {d,run:m=>d.window.SoftmaxDOM(m),sent:()=>sent};
}
test('BrowserBridgeProtocolTests: native-authorized commit releases page fence only for the committed action',async()=>{
  const f=fixture();
  const snapshot=(await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).result;
  const input=snapshot.nodes.find(n=>n.name==='Draft'),button=snapshot.nodes.find(n=>n.name==='Send');
  await f.run({op:'step',nav_seq:0,step:{kind:'type',ref:input.ref,text:'draft'}});
  assert.equal(f.d.window.document.documentElement.getAttribute('data-softmax-batch'),'1');
  const step={kind:'click',ref:button.ref},prepared=await f.run({op:'prepare',nav_seq:0,step});
  assert.ok(prepared.result);
  const result=await f.run({op:'commit',nav_seq:0,step,resolved:prepared.result});
  assert.ok(result.result,JSON.stringify(result));assert.equal(f.sent(),1);
  assert.equal(f.d.window.document.documentElement.getAttribute('data-softmax-batch'),'1');f.d.window.close();
});
test('BrowserBridgeProtocolTests: unsupported native dialog acceptance never reports fabricated success',async()=>{
  const f=fixture();await f.run({op:'snapshot',nav_seq:0,max_nodes:32});
  f.d.window.document.documentElement.setAttribute('data-softmax-dialog','confirm');
  const result=await f.run({op:'prepare',nav_seq:0,step:{kind:'accept_dialog'}});
  assert.equal(result.error.code,'unsupported');
  assert.equal(f.d.window.document.documentElement.getAttribute('data-softmax-dialog'),'confirm');f.d.window.close();
});
