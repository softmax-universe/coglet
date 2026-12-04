import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {installNavigation} from './fixtures/navigation.js';
const source=await readFile(new URL('../content.js',import.meta.url),'utf8');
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
