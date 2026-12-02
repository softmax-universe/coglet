// Optional real Chromium API/isolated-world proof. This is an unpacked TEST
// extension, not signed-browser Native Messaging or native-consent qualification.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {mkdtemp, cp, readFile, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {chromium} from 'playwright';

test('ChromiumBrowserBridgeProtocolTests: real MV3 APIs and isolated-world executor', {timeout:120000}, async t => {
  const root=await mkdtemp(join(tmpdir(),'s4a-chromium-'));
  let posts=0;
  const server=createServer((req,res)=>{
    if(req.method==='POST')posts++;
    res.setHeader('content-type','text/html');
    res.end(req.url==='/shadow' ? '<div id="host"></div><script>document.querySelector("#host").attachShadow({mode:"closed"}).innerHTML=\'<input autocomplete="one-time-code" value="123456">\';</script>' : req.url==='/password' ? '<input type="password" value="NEVER_WIRE_PASSWORD"><p>Public</p>' : `<!doctype html><title>Fixture</title>
      <p>Public fixture text</p><input aria-label="Draft" value="draft"><button type="button" onclick="savedFetch('/effect',{method:'POST'}).catch(()=>{})">Continue</button>
      <script>window.savedFetch=window.fetch;</script>`);
  });
  await new Promise(r=>server.listen(0,'127.0.0.1',r));
  const origin=`http://127.0.0.1:${server.address().port}`;
  let browser;
  try {
    const source=dirname(dirname(fileURLToPath(import.meta.url))),extension=join(root,'extension');
    await cp(source,extension,{recursive:true,filter:p=>!p.split('/').includes('node_modules')});
    const manifest=JSON.parse(await readFile(join(extension,'manifest.json'),'utf8'));
    // Test-only static local permission avoids an unattended permission prompt.
    // Release optional-host policy and signed store IDs are NOT changed.
    manifest.host_permissions=['http://127.0.0.1/*'];
    await writeFile(join(extension,'manifest.json'),JSON.stringify(manifest));
    const background=join(extension,'background.js');
    await writeFile(background,(await readFile(background,'utf8'))+'\nglobalThis.__testTypes={BrowserBridge,createDOMExecutor};\n');
    browser=await chromium.launchPersistentContext(join(root,'profile'),{headless:true,channel:'chromium',
      args:[`--disable-extensions-except=${extension}`,`--load-extension=${extension}`]});
    const worker=browser.serviceWorkers()[0] || await browser.waitForEvent('serviceworker',{timeout:15000});
    const user=browser.pages()[0] || await browser.newPage();await user.goto(origin);await user.bringToFront();
    await worker.evaluate(async()=>{
      const {BrowserBridge,createDOMExecutor}=globalThis.__testTypes;
      const dom=createDOMExecutor(chrome,id=>fixture.bridge.tabs.get(id)?.policy);
      const key='test.ownership';const store={load:async()=>(await chrome.storage.session.get(key))[key],save:v=>chrome.storage.session.set({[key]:v})};
      globalThis.fixture={BrowserBridge,dom,store,bridge:new BrowserBridge(chrome,()=>{},dom,store)};
      chrome.tabs.onActivated.addListener(()=>fixture.bridge.viewChanged());
      chrome.tabs.onUpdated.addListener(()=>fixture.bridge.viewChanged());
      chrome.webNavigation.onCommitted.addListener(d=>{if(d.frameId===0)void fixture.bridge.navigated(d.tabId,d.url,d.documentId);});
    });
    const ctx={task_id:'real-chromium',task_label:'Protocol fixture',allowed_origins:[origin],blocked_origins:[]};
    const dispatch=(op,args={})=>worker.evaluate(async({op,args,ctx})=>{
      try{return {result:await fixture.bridge.dispatch(op,args,ctx,fixture.bridge.epoch)};}
      catch(e){return {error:e.code||String(e)};}
    },{op,args,ctx});
    let opened;
    await t.test('open creates named group beside user tab and settles document',async()=>{
      const r=await dispatch('browser.open',{url:origin+'/task'});assert.ok(r.result,JSON.stringify(r));opened=r.result;
      const state=await worker.evaluate(async id=>{const tab=await chrome.tabs.get(id);return {tab,group:await chrome.tabGroups.get(tab.groupId)};},opened.tab_id);
      assert.equal(state.tab.index,1);assert.equal(state.group.title,'Protocol fixture');assert.ok(opened.nodes.some(n=>n.name.includes('Public fixture')));
    });
    await t.test('DNR blocks a cached page-world POST even when wrappers are bypassed',async()=>{
      const button=opened.nodes.find(n=>n.name==='Continue');assert.ok(button);
      const r=await dispatch('browser.batch',{tab_id:opened.tab_id,nav_seq:opened.nav_seq,steps:[{kind:'click',ref:button.ref}]});
      assert.ok(r.result,JSON.stringify(r));await new Promise(r=>setTimeout(r,100));assert.equal(posts,0);
      const rules=await worker.evaluate(()=>chrome.declarativeNetRequest.getSessionRules());assert.ok(rules.some(r=>r.condition.tabIds.includes(opened.tab_id)));
    });
    await t.test('password value is unconditionally absent from real DOM snapshot and screenshot refused',async()=>{
      const r=await dispatch('browser.open',{url:origin+'/password'});assert.ok(r.result,JSON.stringify(r));
      assert.ok(!JSON.stringify(r).includes('NEVER_WIRE_PASSWORD'));assert.ok(r.result.nodes.some(n=>n.name==='[redacted]'));
      await worker.evaluate(id=>chrome.tabs.update(id,{active:true}),r.result.tab_id);
      assert.equal((await dispatch('browser.screenshot',{tab_id:r.result.tab_id,save_artifact:false})).error,'permission_denied');
      await dispatch('browser.close',{tab_id:r.result.tab_id});
    });
    await t.test('real closed shadow OTP on a native div is refused by the screenshot fence',async()=>{
      const safe=await worker.evaluate(id=>fixture.dom(id,{op:'screenshot_check'}),opened.tab_id);
      assert.equal(typeof safe.token,'string');
      const r=await dispatch('browser.open',{url:origin+'/shadow'});assert.ok(r.result,JSON.stringify(r));
      const result=await worker.evaluate(async id=>{
        try{return await fixture.dom(id,{op:'screenshot_check'});}catch(e){return {error:e.code};}
      },r.result.tab_id);
      assert.equal(result.error,'permission_denied');await dispatch('browser.close',{tab_id:r.result.tab_id});
    });
    await t.test('storage.session recovery pauses authority but retains safe scratch cleanup',async()=>{
      await worker.evaluate(async()=>{
        const {BrowserBridge,dom,store}=fixture;fixture.bridge=new BrowserBridge(chrome,()=>{},dom,store);await fixture.bridge.restore();
      });
      assert.equal((await dispatch('browser.snapshot',{tab_id:opened.tab_id,max_nodes:32})).error,'cancelled');
      assert.ok((await dispatch('task.begin')).result);
      assert.ok((await dispatch('browser.snapshot',{tab_id:opened.tab_id,max_nodes:32})).result);
      const r=await dispatch('task.end');assert.ok(r.result,JSON.stringify(r));
      const tabs=await worker.evaluate(()=>chrome.tabs.query({}));assert.equal(tabs.length,1);assert.equal(tabs[0].url,origin+'/');
    });
  } finally {
    await browser?.close();await new Promise(r=>server.close(r));await rm(root,{recursive:true,force:true});
  }
});
