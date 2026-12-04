import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {JSDOM} from 'jsdom';
import {installNavigation} from './fixtures/navigation.js';
const content=await readFile(new URL('../content.js',import.meta.url),'utf8');
async function fixture(html,body){
  const d=new JSDOM(html,{url:'https://example.com',runScripts:'outside-only',pretendToBeVisual:true});
  installNavigation(d.window);d.window.TextEncoder=TextEncoder;d.window.TextDecoder=TextDecoder;
  d.window.eval(content);let clicks=0;
  d.window.document.addEventListener('click',()=>{clicks++;});
  const run=m=>d.window.SoftmaxDOM({nav_seq:0,...m});
  await run({op:'snapshot',max_nodes:32});
  try{await body({d,run,clicks:()=>clicks});}finally{d.window.close();}
}
for(const [label,html,sensitive] of [
  ['host-marked sensitive origin','<button type="button" aria-label="Got it">Got it</button>',true],
  ['implicit submit button','<button aria-label="Got it">Got it</button>',false],
  ['external form submit','<form id="f"></form><button type="submit" form="f" aria-label="Got it">Got it</button>',false]
])test(`BrowserBridgeProtocolTests: dismiss_banner refuses ${label}`,async()=>{
  await fixture(html,async f=>{
    const r=await f.run({op:'step',sensitive_origin:sensitive,step:{kind:'dismiss_banner'}});
    assert.equal(r.error?.code,'permission_denied',JSON.stringify(r));assert.equal(f.clicks(),0);
  });
});
test('BrowserBridgeProtocolTests: ordinary banner button remains usable',async()=>{
  await fixture('<button type="button" aria-label="Got it">Got it</button>',async f=>{
    assert.ok((await f.run({op:'step',step:{kind:'dismiss_banner'}})).result);assert.equal(f.clicks(),1);
  });
});
for(const mutation of ['replacement','rename'])test(`BrowserBridgeProtocolTests: banner consent refuses ${mutation} of resolved control`,async()=>{
  await fixture('<button type="button" aria-label="Got it"></button>',async f=>{
    const step={kind:'dismiss_banner'};
    const p=await f.run({op:'prepare',sensitive_origin:true,step});assert.ok(p.result,JSON.stringify(p));

    const b=f.d.window.document.querySelector('button');
    if(mutation==='replacement')b.replaceWith(b.cloneNode(true));else b.setAttribute('aria-label','Close');
    const r=await f.run({op:'commit',sensitive_origin:true,step,resolved:p.result});
    assert.equal(r.error?.code,'conflict',JSON.stringify(r));assert.equal(f.clicks(),0);
    assert.match(p.result.target,/Got it/);
    const fresh=await f.run({op:'prepare',sensitive_origin:true,step});assert.ok(fresh.result);
    assert.ok((await f.run({op:'commit',sensitive_origin:true,step,resolved:fresh.result})).result);
    assert.equal(f.clicks(),1);
  });
});
