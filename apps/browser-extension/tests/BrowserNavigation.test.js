import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {installNavigation} from './fixtures/navigation.js';
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
function fixture(){
  const d=new JSDOM('<button type="button" aria-label="Send">Send</button>',{url:'https://example.com/',runScripts:'outside-only',pretendToBeVisual:true});
  installNavigation(d.window);d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;
  d.window.eval(content);let clicks=0;d.window.document.querySelector('button').onclick=()=>{clicks++;};
  return {d,run:m=>d.window.SoftmaxDOM(m),clicks:()=>clicks};
}
for(const scenario of ['same-url','replace','ABA','entry-return'])test(`BrowserBridgeProtocolTests: isolated consent and refs reject ${scenario} before bridge delivery`,async()=>{
  const f=fixture();
  try {
    const snapshot=(await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).result;
    const step={kind:'click',ref:snapshot.nodes.find(n=>n.name==='Send').ref};
    const prepared=(await f.run({op:'prepare',nav_seq:0,step})).result;
    const oldEntry=f.d.window.navigation.currentEntry;
    if(scenario==='replace')f.d.window.history.replaceState({},'',f.d.window.location.href);
    else f.d.window.history.pushState({},'',scenario==='same-url'?f.d.window.location.href:'/away');
    if(scenario==='ABA')f.d.window.history.replaceState({},'','/');
    if(scenario==='entry-return') {
      f.d.window.navigation.currentEntry=oldEntry;
      f.d.window.navigation.dispatchEvent(new f.d.window.Event('currententrychange'));
    }
    assert.equal((await f.run({op:'commit',nav_seq:0,step,resolved:prepared})).error?.code,'conflict');
    assert.equal(f.clicks(),0);
    assert.equal((await f.run({op:'prepare',nav_seq:0,step})).error?.code,'conflict');
    assert.equal((await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).error?.code,'conflict');
    const fresh=(await f.run({op:'snapshot',nav_seq:1,max_nodes:32})).result;
    const current={kind:'click',ref:fresh.nodes.find(n=>n.name==='Send').ref};
    const next=(await f.run({op:'prepare',nav_seq:1,step:current})).result;
    assert.ok((await f.run({op:'commit',nav_seq:1,step:current,resolved:next})).result);
    assert.equal(f.clicks(),1);
  } finally {f.d.window.close();}
});
test('BrowserBridgeProtocolTests: effects fail closed without Navigation API',async()=>{
  const f=fixture();
  try {
    delete f.d.window.navigation;
    const snapshot=(await f.run({op:'snapshot',nav_seq:0,max_nodes:32})).result;
    const step={kind:'click',ref:snapshot.nodes.find(n=>n.name==='Send').ref};
    assert.equal((await f.run({op:'prepare',nav_seq:0,step})).error?.code,'permission_denied');
    assert.equal(f.clicks(),0);
  } finally {f.d.window.close();}
});
