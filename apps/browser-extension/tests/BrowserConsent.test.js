import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {installNavigation} from './fixtures/navigation.js';
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
const intercept=await readFile(new URL('../intercept.js',import.meta.url),'utf8');
function fixture(){
  const d=new JSDOM('<input aria-label="Draft"><button type="button" aria-label="Send">Send</button>',{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  installNavigation(d.window);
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
test('BrowserBridgeProtocolTests: same-document Stop and resume issue usable fresh refs without reviving old consent',async()=>{
  const f=fixture();
  try {
    let snapshot=(await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).result;
    for(let cycle=0;cycle<2;cycle++) {
      const old=snapshot.nodes.find(n=>n.name==='Send').ref;
      const step={kind:'click',ref:old};
      const prepared=(await f.run({op:'prepare',nav_seq:0,step})).result;
      assert.ok(prepared);
      await f.run({op:'stop'});await f.run({op:'resume'});
      snapshot=(await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).result;
      const fresh=snapshot.nodes.find(n=>n.name==='Send').ref;
      assert.notEqual(fresh,old,'revoked refs are not reissued at the same nav_seq');
      assert.equal((await f.run({op:'commit',nav_seq:0,step,resolved:prepared})).error.code,'conflict');
      assert.equal(f.sent(),cycle);
      const input=snapshot.nodes.find(n=>n.name==='Draft').ref;
      assert.ok((await f.run({op:'step',nav_seq:0,step:{kind:'type',ref:input,text:`draft-${cycle}`}})).result);
      assert.equal(f.d.window.document.querySelector('input').value,`draft-${cycle}`);
      const current={kind:'click',ref:fresh};
      const next=await f.run({op:'prepare',nav_seq:0,step:current});assert.ok(next.result,JSON.stringify(next));
      const committed=await f.run({op:'commit',nav_seq:0,step:current,resolved:next.result});assert.ok(committed.result,JSON.stringify(committed));
      assert.equal(f.sent(),cycle+1);
    }
  } finally {f.d.window.close();}
});
test('BrowserBridgeProtocolTests: unsupported native dialog acceptance never reports fabricated success',async()=>{
  const f=fixture();await f.run({op:'snapshot',nav_seq:0,max_nodes:32});
  f.d.window.document.documentElement.setAttribute('data-softmax-dialog','confirm');
  const result=await f.run({op:'prepare',nav_seq:0,step:{kind:'accept_dialog'}});
  assert.equal(result.error.code,'unsupported');
  assert.equal(f.d.window.document.documentElement.getAttribute('data-softmax-dialog'),'confirm');f.d.window.close();
});
