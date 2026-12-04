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
    res.end(req.url==='/beacon' ? '<button type="button" onclick="savedBeacon(\'/beacon-effect\',\'effect\')">Continue</button><script>window.savedBeacon=navigator.sendBeacon.bind(navigator);</script>' : req.url==='/shadow' ? '<div id="host"></div><script>document.querySelector("#host").attachShadow({mode:"closed"}).innerHTML=\'<input autocomplete="one-time-code" value="123456">\';</script>' : req.url==='/password' ? '<input type="password" value="NEVER_WIRE_PASSWORD"><p>Public</p>' : `<!doctype html><title>Fixture</title>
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
    await writeFile(background,(await readFile(background,'utf8')).replace('function connect() {', 'function connect() { return; // No native host in unpacked test fixture.\n')+
      '\nglobalThis.__testTypes={BrowserBridge,createDOMExecutor}; globalThis.__testProduction={bridge,ready,instance:crypto.randomUUID(),setReady:value=>{ready=value;}};\n');
    browser=await chromium.launchPersistentContext(join(root,'profile'),{headless:true,channel:'chromium',
      args:[`--disable-extensions-except=${extension}`,`--load-extension=${extension}`]});
    let worker=browser.serviceWorkers()[0] || await browser.waitForEvent('serviceworker',{timeout:15000});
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
    await t.test('initial fixed read returns empty tabs without task creation or user-tab adoption',async()=>{
      const r=await dispatch('browser.tabs');assert.ok(r.result,JSON.stringify(r));assert.deepEqual(r.result.tabs,[]);
      const state=await worker.evaluate(async()=>({tasks:fixture.bridge.tasks.size,tabs:await chrome.tabs.query({})}));
      assert.equal(state.tasks,0);assert.equal(state.tabs.length,1);assert.equal(state.tabs[0].groupId,-1);
    });
    await dispatch('task.begin');
    let opened;
    await t.test('open creates named group beside user tab and settles document',async()=>{
      const r=await dispatch('browser.open',{url:origin+'/task'});assert.ok(r.result,JSON.stringify(r));opened=r.result;
      const state=await worker.evaluate(async id=>{const tab=await chrome.tabs.get(id);return {tab,group:await chrome.tabGroups.get(tab.groupId)};},opened.tab_id);
      assert.equal(state.tab.index,1);assert.equal(state.group.title,'Protocol fixture');assert.ok(opened.nodes.some(n=>n.name.includes('Public fixture')));
    });
    await t.test('multilingual DOM results respect UTF-8 catalog bounds in real isolated worlds',async()=>{
      const openedUnicode=await dispatch('browser.open',{url:origin+'/unicode'});assert.ok(openedUnicode.result,JSON.stringify(openedUnicode));
      const id=openedUnicode.result.tab_id;
      try {
        await worker.evaluate(async id=>chrome.scripting.executeScript({target:{tabId:id},world:'MAIN',func:()=>{
          document.title='😀'.repeat(300);
          document.body.innerHTML='<button type="button"></button><input>';
          const b=document.querySelector('button');b.setAttribute('aria-label','界'.repeat(300));b.setAttribute('role','é'.repeat(80));
          document.querySelector('input').value='😀'.repeat(1100);
        }}),id);
        const snap=(await dispatch('browser.snapshot',{tab_id:id,max_nodes:32})).result;assert.ok(snap);
        const bytes=s=>Buffer.byteLength(s,'utf8');
        assert.equal(bytes(snap.title),256);
        for(const n of snap.nodes){assert.ok(bytes(n.name)<=256);assert.ok(bytes(n.role)<=64);if(n.value)assert.ok(bytes(n.value)<=1024);}
        const tabs=(await dispatch('browser.tabs')).result.tabs;
        assert.ok(bytes(tabs.find(tab=>tab.tab_id===id).title)<=256);
        const prepared=await dispatch('browser.prepare_commit',{tab_id:id,nav_seq:snap.nav_seq,step:{kind:'click',ref:snap.nodes[0].ref}});
        assert.ok(prepared.result,JSON.stringify(prepared));assert.ok(bytes(prepared.result.target)<=256);
      } finally {await dispatch('browser.close',{tab_id:id});}
    });
    await t.test('DNR blocks a cached page-world POST even when wrappers are bypassed',async()=>{
      const button=opened.nodes.find(n=>n.name==='Continue');assert.ok(button);
      const r=await dispatch('browser.batch',{tab_id:opened.tab_id,nav_seq:opened.nav_seq,steps:[{kind:'click',ref:button.ref}]});
      assert.ok(r.result,JSON.stringify(r));await new Promise(r=>setTimeout(r,100));assert.equal(posts,0);
      const rules=await worker.evaluate(()=>chrome.declarativeNetRequest.getSessionRules());assert.ok(rules.some(r=>r.condition.tabIds.includes(opened.tab_id)));
    });
    await t.test('cached sendBeacon POST is blocked across request resource types without person consent',async()=>{
      const beforePosts=posts;
      const r=await dispatch('browser.open',{url:origin+'/beacon'});assert.ok(r.result,JSON.stringify(r));
      try {
        // The fixture page cached the native API before any extension injection.
        const snap=(await dispatch('browser.snapshot',{tab_id:r.result.tab_id,max_nodes:32})).result;
        const receipt=await dispatch('browser.batch',{tab_id:snap.tab_id,nav_seq:snap.nav_seq,steps:[{kind:'click',ref:snap.nodes.find(n=>n.name==='Continue').ref}]});
        assert.equal(receipt.result?.completed,1,JSON.stringify(receipt));
        await new Promise(r=>setTimeout(r,100));assert.equal(posts,beforePosts,'batch never delivers a cached beacon POST');
        const matches=await worker.evaluate(async id=>{
          const types=Object.values(chrome.declarativeNetRequest.ResourceType);
          return Promise.all(types.map(async type=>({type,...await chrome.declarativeNetRequest.testMatchOutcome({url:'https://example.com/effect',type,method:'post',tabId:id})})));
        },snap.tab_id);
        assert.ok(matches.length>=15);
        for(const match of matches)assert.ok(match.matchedRules.some(rule=>rule.ruleId===snap.tab_id+1),`${match.type} must match the mutating barrier`);
        const step={kind:'click',ref:snap.nodes.find(n=>n.name==='Continue').ref};
        const args={tab_id:snap.tab_id,nav_seq:snap.nav_seq,step};
        const prepared=await dispatch('browser.prepare_commit',args);assert.ok(prepared.result,JSON.stringify(prepared));
        assert.ok((await dispatch('browser.commit',{...args,authorization_nonce:prepared.result.nonce})).result);
        for(let attempt=0;attempt<100 && posts===beforePosts;attempt++)await new Promise(r=>setTimeout(r,10));
        assert.equal(posts,beforePosts+1,'only the explicit native-authorized commit releases the barrier');
      } finally {await dispatch('browser.close',{tab_id:r.result.tab_id});}
    });
    await t.test('coordinate batch refuses sensitive-origin noninteractive targets before pointer dispatch',async()=>{
      const result=await worker.evaluate(async ctx=>{
        const bridge=fixture.bridge,context={...ctx,task_id:'coordinate-origin'};
        const call=(op,args={},c=context)=>bridge.dispatch(op,args,c,bridge.epoch);
        await call('task.begin');const tab=await call('browser.open',{url:ctx.allowed_origins[0]+'/coordinate'});
        const page=async(func,...args)=>(await chrome.scripting.executeScript({target:{tabId:tab.tab_id},world:'MAIN',func,args}))[0].result;
        try {
          await page(()=>{
            document.body.innerHTML='<div style="position:fixed;inset:0">Ordinary area</div>';window.pointerEffects=0;
            for(const type of ['click','mousedown','mousemove','mouseup'])document.querySelector('div').addEventListener(type,()=>window.pointerEffects++);
          });
          const checks=[];
          for(const kind of ['click_at','drag_at']) {
            const step={kind,x_milli:5000,y_milli:5000,...(kind==='drag_at'?{to_x_milli:6000,to_y_milli:6000}:{})};
            const sensitive={...context,sensitive_origins:ctx.allowed_origins};
            await page(()=>window.pointerEffects=0);
            const denied=await call('browser.batch',{tab_id:tab.tab_id,nav_seq:tab.nav_seq,steps:[step]},sensitive);
            const deniedEffects=await page(()=>window.pointerEffects);
            const ordinary=await call('browser.batch',{tab_id:tab.tab_id,nav_seq:tab.nav_seq,steps:[step]});
            checks.push({denied:denied.stop,completed:denied.completed,deniedEffects,ordinary:ordinary.stop,effects:await page(()=>window.pointerEffects)});
          }
          return checks;
        } finally {await call('task.end');}
      },ctx);
      assert.deepEqual(result,[1,3].map(effects=>({denied:'error',completed:0,deniedEffects:0,ordinary:'done',effects})));
    });
    await t.test('fresh native begin retains working same-document refs and rejects prior consent',async()=>{
      const beforePosts=posts;
      for(let cycle=0;cycle<2;cycle++) {
        const previous=await dispatch('browser.snapshot',{tab_id:opened.tab_id,max_nodes:32});assert.ok(previous.result);
        const old=previous.result,oldStep={kind:'click',ref:old.nodes.find(n=>n.name==='Continue').ref};
        const prepared=await dispatch('browser.prepare_commit',{tab_id:opened.tab_id,nav_seq:old.nav_seq,step:oldStep});assert.ok(prepared.result,JSON.stringify(prepared));
        assert.ok((await dispatch('task.begin')).result);
        const fresh=await dispatch('browser.snapshot',{tab_id:opened.tab_id,max_nodes:32});assert.ok(fresh.result);
        assert.equal(fresh.result.nav_seq,old.nav_seq,'same document and navigation');
        const freshStep={kind:'click',ref:fresh.result.nodes.find(n=>n.name==='Continue').ref};
        assert.notEqual(freshStep.ref,oldStep.ref);
        assert.equal((await dispatch('browser.commit',{tab_id:opened.tab_id,nav_seq:old.nav_seq,step:oldStep,authorization_nonce:prepared.result.nonce})).error,'permission_denied');
        const input=fresh.result.nodes.find(n=>n.name==='Draft').ref;
        const batch=await dispatch('browser.batch',{tab_id:opened.tab_id,nav_seq:old.nav_seq,steps:[{kind:'type',ref:input,text:`fresh-${cycle}`}]});
        assert.equal(batch.result?.completed,1,JSON.stringify(batch));assert.equal(batch.result.stop,'done');
        const args={tab_id:opened.tab_id,nav_seq:old.nav_seq,step:freshStep};
        const next=await dispatch('browser.prepare_commit',args);assert.ok(next.result,JSON.stringify(next));
        const committed=await dispatch('browser.commit',{...args,authorization_nonce:next.result.nonce});assert.ok(committed.result,JSON.stringify(committed));
        for(let attempt=0;attempt<100 && posts!==beforePosts+cycle+1;attempt++)await new Promise(r=>setTimeout(r,10));
        assert.equal(posts,beforePosts+cycle+1,'only freshly authorized click POSTs');
        const rules=await worker.evaluate(()=>chrome.declarativeNetRequest.getSessionRules());assert.ok(rules.some(r=>r.condition.tabIds.includes(opened.tab_id)));
      }
    });
    await t.test('banner dispatch enforces origin/submit policy and binds person consent to the actual control',async()=>{
      const result=await worker.evaluate(async ctx=>{
        const context={...ctx,task_id:'banner-controls'};
        const bridge=fixture.bridge;
        await bridge.dispatch('task.begin',{},context,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/banner'},context,bridge.epoch);
        const call=(op,args={},c=context)=>bridge.dispatch(op,args,c,bridge.epoch);
        const page=async(func,...args)=>(await chrome.scripting.executeScript({target:{tabId:tab.tab_id},world:'MAIN',func,args}))[0].result;
        const install=async type=>page(type=>{
          document.body.innerHTML=`<button ${type===null?'':`type="${type}"`} aria-label="Got it">Got it</button>`;
          window.bannerClicks=0;document.querySelector('button').onclick=()=>{window.bannerClicks++;};
        },type);
        const steps={tab_id:tab.tab_id,nav_seq:tab.nav_seq,steps:[{kind:'dismiss_banner'}]};
        const checks=[];
        try {
          for(const [type,sensitive] of [['button',true],[null,false],['submit',false]]) {
            await install(type);
            const c={...context,sensitive_origins:sensitive?ctx.allowed_origins:[]};
            const receipt=await call('browser.batch',steps,c);
            checks.push({stop:receipt.stop,completed:receipt.completed,clicks:await page(()=>window.bannerClicks)});
          }
          for(const mutation of ['replacement','rename']) {
            await install('button');
            const args={tab_id:tab.tab_id,nav_seq:tab.nav_seq,step:{kind:'dismiss_banner'}};
            const prepared=await call('browser.prepare_commit',args);
            await page(mutation=>{
              const b=document.querySelector('button');
              if(mutation==='replacement') {const next=b.cloneNode(true);next.onclick=()=>{window.bannerClicks++;};b.replaceWith(next);}
              else b.setAttribute('aria-label','Close');
            },mutation);
            let error;try{await call('browser.commit',{...args,authorization_nonce:prepared.nonce});}catch(e){error=e.code;}
            const staleClicks=await page(()=>window.bannerClicks);
            const fresh=await call('browser.prepare_commit',args);
            await call('browser.commit',{...args,authorization_nonce:fresh.nonce});
            checks.push({error,staleClicks,freshClicks:await page(()=>window.bannerClicks)});
          }
          await install('button');const ordinary=await call('browser.batch',steps);
          checks.push({stop:ordinary.stop,completed:ordinary.completed,clicks:await page(()=>window.bannerClicks)});
          return checks;
        } finally {await call('task.end');}
      },ctx);
      assert.deepEqual(result.slice(0,3),Array.from({length:3},()=>({stop:'error',completed:0,clicks:0})));
      assert.deepEqual(result.slice(3,5),Array.from({length:2},()=>({error:'conflict',staleClicks:0,freshClicks:1})));
      assert.deepEqual(result[5],{stop:'done',completed:1,clicks:1});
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
    await t.test('fixed read after native Kill and task-end remains empty without resuming control',async()=>{
      await worker.evaluate(()=>fixture.bridge.run({type:'kill'}));
      const end=await dispatch('task.end');assert.ok(end.result,JSON.stringify(end));
      const r=await dispatch('browser.tabs');assert.ok(r.result,JSON.stringify(r));assert.deepEqual(r.result.tabs,[]);
      const state=await worker.evaluate(async()=>({tasks:fixture.bridge.tasks.size,stopped:fixture.bridge.stopped,tabs:await chrome.tabs.query({})}));
      assert.equal(state.tasks,0);assert.equal(state.stopped,true);assert.equal(state.tabs.length,1);assert.equal(state.tabs[0].groupId,-1);
      assert.equal((await dispatch('browser.open',{url:origin+'/unadmitted'})).error,'cancelled');
    });
    await t.test('production history listener captures scope and invalidates refs before a held readiness promise',async()=>{
      const result=await worker.evaluate(async ctx=>{
        const {bridge,ready,setReady}=__testProduction;await ready;
        const scoped={...ctx,observation_scope:'a'.repeat(32)};
        await bridge.dispatch('task.begin',{},scoped,bridge.epoch);
        const opened=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/admission'},scoped,bridge.epoch);
        // Observe Chrome delivering the real history event independently of the
        // production listener. Hold ONLY its readiness await, never the event.
        const seen=[];const listener=d=>{if(d.tabId===opened.tab_id && d.frameId===0)seen.push(d.url);};
        chrome.webNavigation.onHistoryStateUpdated.addListener(listener);
        const originalSend=bridge.send,events=[];bridge.send=m=>events.push(m);
        let release;setReady(new Promise(r=>{release=r;}));
        try {
          const state=bridge.tabs.get(opened.tab_id),before=state.nav;
          bridge.nonces.set('old-consent',{});
          const navigate=path=>chrome.scripting.executeScript({target:{tabId:opened.tab_id},world:'MAIN',
            func:path=>history.pushState({},'',path),args:[path]});
          await navigate('/old-admission?secret=discarded');
          for(let i=0;i<100 && seen.length<1;i++)await new Promise(r=>setTimeout(r,10));
          if(seen.length!==1)throw new Error('Chrome did not deliver first history event');
          const admitted={nav:state.nav,nonces:bridge.nonces.size,before};
          state.policy={...scoped,observation_scope:'b'.repeat(32)};
          release();setReady(ready);
          await new Promise(r=>setTimeout(r,50));
          const stale=events.filter(m=>m.operation==='browser.navigated');
          await navigate('/fresh-admission?secret=discarded');
          for(let i=0;i<100 && !events.some(m=>m.operation==='browser.navigated' && m.payload.url.endsWith('/fresh-admission'));i++)await new Promise(r=>setTimeout(r,10));
          return {admitted,stale,fresh:events.filter(m=>m.operation==='browser.navigated')};
        } finally {
          release();setReady(ready);bridge.send=originalSend;
          chrome.webNavigation.onHistoryStateUpdated.removeListener(listener);
          await bridge.dispatch('task.end',{},scoped,bridge.epoch);
        }
      },{...ctx,task_id:'admission-proof'});
      assert.equal(result.admitted.nav,result.admitted.before+1);
      assert.equal(result.admitted.nonces,0);assert.deepEqual(result.stale,[]);
      assert.equal(result.fresh.length,1);assert.equal(result.fresh[0].observation_scope,'b'.repeat(32));
      assert.equal(result.fresh[0].payload.url,origin+'/fresh-admission');
    });
    await t.test('real history navigation fences consent at target resolution, DNR release and executor awaits',async()=>{
      const beforePosts=posts;
      for(const boundary of ['prepare result','barrier release','frame lookup','MAIN injection','ISOLATED injection']) {
        const result=await worker.evaluate(async({ctx,boundary})=>{
          const {bridge,ready}=__testProduction;await ready;
          const scoped={...ctx,observation_scope:'a'.repeat(32)};
          await bridge.dispatch('task.begin',{},scoped,bridge.epoch);
          const opened=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/consent'},scoped,bridge.epoch);
          const button=opened.nodes.find(n=>n.name==='Continue');
          if(!button)throw new Error('missing real fixture action');
          const args={tab_id:opened.tab_id,nav_seq:opened.nav_seq,step:{kind:'click',ref:button.ref}};
          let entered,release,armed=false,held=false,commits=0;
          const atHold=new Promise(r=>entered=r),gate=new Promise(r=>release=r);
          const hold=async point=>{if(armed && !held && boundary===point){held=true;entered();await gate;}};
          const dom=bridge.dom,update=chrome.declarativeNetRequest.updateSessionRules;
          const getFrame=chrome.webNavigation.getFrame,execute=chrome.scripting.executeScript;
          bridge.dom=async(...a)=>{const value=await dom(...a);if(a[1].op==='prepare')await hold('prepare result');return value;};
          chrome.declarativeNetRequest.updateSessionRules=async a=>{if(!a.addRules.length)await hold('barrier release');return update(a);};
          chrome.webNavigation.getFrame=async a=>{const value=await getFrame(a);await hold('frame lookup');return value;};
          chrome.scripting.executeScript=async a=>{
            if(a.args?.[0]?.op==='commit')commits++;
            const value=await execute(a);
            if(a.files)await hold(`${a.world} injection`);
            return value;
          };
          try {
            let op='browser.prepare_commit';
            if(boundary!=='prepare result'){
              args.authorization_nonce=(await bridge.dispatch(op,args,scoped,bridge.epoch)).nonce;
              op='browser.commit';
            }
            armed=true;
            const outcome=bridge.dispatch(op,args,scoped,bridge.epoch).then(result=>({result}),error=>({error:error.code}));
            await atHold;
            const oldNav=bridge.tabs.get(opened.tab_id).nav;
            // Actual Chromium history listener, not a direct bridge.navigated call.
            await execute({target:{tabId:opened.tab_id},world:'MAIN',func:()=>history.pushState({},'','/consent-new')});
            for(let i=0;i<100 && bridge.tabs.get(opened.tab_id).nav===oldNav;i++)await new Promise(r=>setTimeout(r,10));
            if(bridge.tabs.get(opened.tab_id).nav===oldNav)throw new Error('missing actual navigation admission');
            release();
            const settled=await outcome;
            const rules=await chrome.declarativeNetRequest.getSessionRules();
            return {settled,commits,nonces:bridge.nonces.size,barrier:rules.some(r=>r.condition.tabIds.includes(opened.tab_id))};
          } finally {
            release();bridge.dom=dom;chrome.declarativeNetRequest.updateSessionRules=update;
            chrome.webNavigation.getFrame=getFrame;chrome.scripting.executeScript=execute;
            await bridge.dispatch('task.end',{},scoped,bridge.epoch);
          }
        },{ctx:{...ctx,task_id:'consent-'+boundary},boundary});
        assert.equal(result.settled.error,boundary==='prepare result' || boundary==='barrier release'?'conflict':'cancelled',boundary);
        assert.equal(result.commits,0,boundary);assert.equal(result.nonces,0,boundary);assert.equal(result.barrier,true,boundary);
      }
      await new Promise(r=>setTimeout(r,100));assert.equal(posts,beforePosts,'no stale approved action reaches the real HTTP server');
    });
    for(const navigation of ['same-url','replace','ABA','traverse-return']) await t.test(`final consent invocation rejects real ${navigation} history and fresh consent still works`,async()=>{
      const beforePosts=posts;
      const result=await worker.evaluate(async({ctx,navigation})=>{
        const {bridge,ready}=__testProduction;await ready;
        await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/final-history'},ctx,bridge.epoch);
        const args={tab_id:tab.tab_id,nav_seq:tab.nav_seq,step:{kind:'click',ref:tab.nodes.find(n=>n.name==='Continue').ref}};
        args.authorization_nonce=(await bridge.dispatch('browser.prepare_commit',args,ctx,bridge.epoch)).nonce;
        let release,entered,held=false;
        const gate=new Promise(r=>release=r),atHold=new Promise(r=>entered=r);
        const execute=chrome.scripting.executeScript;
        chrome.scripting.executeScript=async a=>{
          if(!held && a.args?.[0]?.op==='commit'){held=true;entered();await gate;}
          return execute(a);
        };
        try {
          const pending=bridge.dispatch('browser.commit',args,ctx,bridge.epoch).then(result=>({result}),e=>({error:e.code}));
          await atHold;
          await execute({target:{tabId:tab.tab_id},world:'MAIN',func:async scenario=>{
            if(scenario==='replace')history.replaceState({},'',location.href);
            else history.pushState({},'',scenario==='same-url'?location.href:'/away');
            if(scenario==='ABA')history.replaceState({},'','/final-history');
            if(scenario==='traverse-return')await new Promise(resolve=>{
              addEventListener('popstate',()=>resolve(),{once:true});history.back();
            });
          },args:[navigation]});
          for(let i=0;i<100 && bridge.tabs.get(tab.tab_id).nav===tab.nav_seq;i++)await new Promise(r=>setTimeout(r,10));
          if(bridge.tabs.get(tab.tab_id).nav===tab.nav_seq)throw new Error('missing real history event');
          release();const outcome=await pending;
          const nonces=bridge.nonces.size;
          const rules=await chrome.declarativeNetRequest.getSessionRules();
          const fresh=await bridge.dispatch('browser.snapshot',{tab_id:tab.tab_id,max_nodes:32},ctx,bridge.epoch);
          const next={tab_id:tab.tab_id,nav_seq:fresh.nav_seq,step:{kind:'click',ref:fresh.nodes.find(n=>n.name==='Continue').ref}};
          next.authorization_nonce=(await bridge.dispatch('browser.prepare_commit',next,ctx,bridge.epoch)).nonce;
          const committed=await bridge.dispatch('browser.commit',next,ctx,bridge.epoch);
          return {outcome,nonces,barrier:rules.some(r=>r.condition.tabIds.includes(tab.tab_id)),committed};
        } finally {
          release();chrome.scripting.executeScript=execute;
          await bridge.dispatch('task.end',{},ctx,bridge.epoch);
        }
      },{ctx:{...ctx,task_id:'final-history-'+navigation,observation_scope:'a'.repeat(32)},navigation});
      assert.equal(result.outcome.error,'conflict',JSON.stringify(result));
      assert.equal(result.nonces,0);assert.equal(result.barrier,true);assert.ok(result.committed);
      for(let i=0;i<100 && posts!==beforePosts+1;i++)await new Promise(r=>setTimeout(r,10));
      assert.equal(posts,beforePosts+1,'only fresh authorized click reaches the real HTTP server');
    });
    await t.test('fresh native begin drains final consent dispatch before publishing successor control',async()=>{
      const beforePosts=posts;
      for(const operation of ['browser.prepare_commit','browser.commit']) {
        const result=await worker.evaluate(async({ctx,operation})=>{
          const {bridge,ready}=__testProduction;await ready;
          const scoped={...ctx,observation_scope:'a'.repeat(32)};
          await bridge.dispatch('task.begin',{},scoped,bridge.epoch);
          const opened=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/late-consent'},scoped,bridge.epoch);
          const args={tab_id:opened.tab_id,nav_seq:opened.nav_seq,step:{kind:'click',ref:opened.nodes.find(n=>n.name==='Continue').ref}};
          if(operation==='browser.commit')args.authorization_nonce=(await bridge.dispatch('browser.prepare_commit',args,scoped,bridge.epoch)).nonce;
          let entered,release,held=false,resumed=false;
          const atHold=new Promise(r=>entered=r),gate=new Promise(r=>release=r);
          const execute=chrome.scripting.executeScript;
          chrome.scripting.executeScript=async a=>{
            if(!held && a.args?.[0]?.op===(operation==='browser.commit'?'commit':'prepare')){held=true;entered();await gate;}
            return execute(a);
          };
          try {
            const pending=bridge.dispatch(operation,args,scoped,bridge.epoch).then(result=>({result}),error=>({error:error.code}));
            await atHold;
            const next={...scoped,observation_scope:'b'.repeat(32)};
            const beginning=bridge.dispatch('task.begin',{},next,bridge.epoch).then(()=>{resumed=true;});
            await new Promise(r=>setTimeout(r,30));const premature=resumed;
            release();const outcome=await pending;await beginning;
            const rules=await chrome.declarativeNetRequest.getSessionRules();
            return {outcome,premature,barrier:rules.some(r=>r.condition.tabIds.includes(opened.tab_id)),nonces:bridge.nonces.size};
          } finally {
            release();chrome.scripting.executeScript=execute;
            await bridge.dispatch('task.end',{},scoped,bridge.epoch);
          }
        },{ctx:{...ctx,task_id:'final-'+operation},operation});
        assert.equal(result.premature,false,operation);
        assert.ok(['cancelled','conflict'].includes(result.outcome.error),JSON.stringify(result));
        assert.equal(result.barrier,true,operation);assert.equal(result.nonces,0,operation);
      }
      await new Promise(r=>setTimeout(r,100));assert.equal(posts,beforePosts,'late approved work never POSTs in a successor incarnation');
    });
    for(const boundary of ['begin','Stop/begin','task.end']) await t.test(`real ${boundary} drains delayed final ref-free batch dispatch`,async()=>{
      const result=await worker.evaluate(async({ctx,boundary})=>{
        const {bridge,ready}=__testProduction;await ready;
        await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/batch-incarnation'},ctx,bridge.epoch);
        await bridge.dispatch('browser.keep',{tab_id:tab.tab_id,why:'result'},ctx,bridge.epoch);
        const execute=chrome.scripting.executeScript,send=bridge.send,sent=[];bridge.send=m=>sent.push(m);
        let entered,release,held=false,completed=false,receipt=false;
        const gate=new Promise(r=>release=r),atDispatch=new Promise(r=>entered=r);
        const scroll=async()=> (await execute({target:{tabId:tab.tab_id},world:'MAIN',func:()=>scrollY}))[0].result;
        await execute({target:{tabId:tab.tab_id},world:'MAIN',func:()=>{document.body.style.height='10000px';scrollTo(0,0);}});
        chrome.scripting.executeScript=async a=>{
          if(!held && a.args?.[0]?.op==='step'){held=true;entered();await gate;}
          return execute(a);
        };
        try {
          const args={tab_id:tab.tab_id,nav_seq:tab.nav_seq,steps:[{kind:'scroll',dy_px:100}]};
          const pending=boundary==='Stop/begin'
            ? bridge.run({id:'held-batch',operation:'browser.batch',args,context:ctx}).then(()=>{receipt=true;})
            : bridge.dispatch('browser.batch',args,ctx,bridge.epoch).then(result=>({result}),e=>({error:e.code}));
          await atDispatch;
          if(boundary==='Stop/begin')await bridge.stop();
          const next=bridge.dispatch(boundary==='task.end'?'task.end':'task.begin',{},ctx,bridge.epoch).then(()=>{completed=true;});
          await new Promise(r=>setTimeout(r,30));
          const premature=completed,immediate=receipt,killed=sent.some(m=>m.type==='kill'),stopped=sent.some(m=>m.operation==='browser.stopped');
          release();const outcome=await pending;await next;
          const staleScroll=await scroll();
          let fresh;
          if(boundary!=='task.end') {
            const snap=await bridge.dispatch('browser.snapshot',{tab_id:tab.tab_id,max_nodes:32},ctx,bridge.epoch);
            fresh=await bridge.dispatch('browser.batch',{...args,nav_seq:snap.nav_seq},ctx,bridge.epoch);
          }
          return {premature,immediate,killed,stopped,outcome,staleScroll,fresh,freshScroll:await scroll(),pending:bridge.commits.size,
            error:sent.find(m=>m.id==='held-batch')?.error?.code};
        } finally {
          release();chrome.scripting.executeScript=execute;bridge.send=send;
          await bridge.dispatch('task.end',{},ctx,bridge.epoch);await chrome.tabs.remove(tab.tab_id);
        }
      },{ctx:{...ctx,task_id:'final-batch-'+boundary,observation_scope:'a'.repeat(32)},boundary});
      assert.equal(result.premature,false);assert.equal(result.staleScroll,0);assert.equal(result.pending,0);
      if(boundary==='Stop/begin') {
        assert.equal(result.immediate,true);assert.equal(result.killed,true);assert.equal(result.stopped,true);assert.equal(result.error,'cancelled');
      } else assert.equal(result.outcome.error,'cancelled');
      if(boundary!=='task.end'){assert.equal(result.fresh.completed,1);assert.equal(result.fresh.stop,'done');assert.ok(result.freshScroll>0);}
    });
    await t.test('production waiting observer survives task end without DOM authority and resumes only through fresh begin',async()=>{
      const result=await worker.evaluate(async ctx=>{
        const {bridge,ready}=__testProduction;await ready;
        const execution={...ctx,observation_scope:'a'.repeat(32)};
        const waiting={...ctx,observation_scope:'b'.repeat(32)};
        const resume={...ctx,observation_scope:'c'.repeat(32)};
        await bridge.dispatch('task.begin',{},execution,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/waiting'},execution,bridge.epoch);
        await bridge.dispatch('browser.keep',{tab_id:tab.tab_id,why:'waiting'},execution,bridge.epoch);
        await bridge.stop('browser_closed',false);
        await bridge.dispatch('task.end',{},waiting,bridge.epoch);
        const rules=await chrome.declarativeNetRequest.getSessionRules();
        const originalSend=bridge.send,events=[];bridge.send=m=>events.push(m);
        const execute=chrome.scripting.executeScript;let injected=0;
        chrome.scripting.executeScript=async(...args)=>{injected++;return execute(...args);};
        let denied;
        try {
          await chrome.tabs.update(tab.tab_id,{url:ctx.allowed_origins[0]+'/signed-in?token=private'});
          for(let i=0;i<100 && !events.some(m=>m.operation==='browser.navigated');i++)await new Promise(r=>setTimeout(r,10));
          const observations=events.filter(m=>m.operation==='browser.navigated');
          const waitingInjected=injected;
          try { await bridge.dispatch('browser.snapshot',{tab_id:tab.tab_id,max_nodes:32},waiting,bridge.epoch); }
          catch(e) { denied=e.code; }
          await bridge.dispatch('task.begin',{},resume,bridge.epoch);
          await bridge.settle(tab.tab_id,bridge.epoch);
          const snapshot=await bridge.dispatch('browser.snapshot',{tab_id:tab.tab_id,max_nodes:32},resume,bridge.epoch);
          const resumedRules=await chrome.declarativeNetRequest.getSessionRules();
          return {observations,waitingInjected,denied,snapshot,rules,resumedRules};
        } finally {
          chrome.scripting.executeScript=execute;bridge.send=originalSend;
          await bridge.dispatch('task.end',{},execution,bridge.epoch);
        }
      },{...ctx,task_id:'waiting-proof'});
      assert.equal(result.rules.length,0,'no POST barrier while the person works');
      assert.equal(result.waitingInjected,0,'waiting navigation never injects either executor');
      assert.equal(result.denied,'cancelled');
      assert.equal(result.observations.length,1);assert.equal(result.observations[0].observation_scope,'b'.repeat(32));
      assert.equal(result.observations[0].payload.url,origin+'/signed-in');
      assert.ok(result.snapshot.nodes.some(n=>n.name.includes('Public fixture')));
      assert.ok(result.resumedRules.some(r=>r.condition.tabIds.includes(result.snapshot.tab_id)));
    });
    await t.test('cleanup drains held resume effects before releasing real DNR custody',async()=>{
      for(const boundary of ['barrier','resume','failed-barrier']) {
        const result=await worker.evaluate(async({ctx,boundary})=>{
          const {bridge,ready}=__testProduction;await ready;
          await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
          const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/overlap'},ctx,bridge.epoch);
          await bridge.dispatch('browser.keep',{tab_id:tab.tab_id,why:'waiting'},ctx,bridge.epoch);
          await bridge.dispatch('task.end',{}, {...ctx,observation_scope:'b'.repeat(32)},bridge.epoch);
          const update=chrome.declarativeNetRequest.updateSessionRules,dom=bridge.dom;
          let release,entered;
          const gate=new Promise(r=>release=r),atEffect=new Promise(r=>entered=r);
          // Delay invocation of the REAL Chrome API, not just its JS receipt.
          // This forces cleanup/install overlap without assuming Chromium's own
          // ordering. Permissions and rule effects remain real browser behavior.
          chrome.declarativeNetRequest.updateSessionRules=async a=>{
            if(a.addRules?.length && boundary!=='resume') {
              entered();await gate;
              if(boundary==='failed-barrier')throw new Error('fixture API failure');
            }
            return update(a);
          };
          bridge.dom=async(id,m,...rest)=>{
            if(m.op==='resume' && boundary==='resume'){entered();await gate;}
            return dom(id,m,...rest);
          };
          let cleanup;
          const outcome=bridge.dispatch('task.begin',{},ctx,bridge.epoch).then(()=>null,e=>e.code);
          try {
            await atEffect;
            await chrome.tabs.ungroup([tab.tab_id]);
            const stopped=bridge.stop();
            const revoked=bridge.stopped;
            await stopped;
            let cleaned=false;
            cleanup=bridge.dispatch('task.end',{},ctx,bridge.epoch).then(()=>{cleaned=true;});
            await new Promise(r=>setTimeout(r,50));
            const premature=cleaned;
            release();const error=await outcome;await cleanup;
            const alive=await chrome.tabs.get(tab.tab_id);
            const rules=await chrome.declarativeNetRequest.getSessionRules();
            return {revoked,premature,error,alive:!!alive,custody:bridge.tabs.has(tab.tab_id),rules};
          } finally {
            release();await outcome;if(cleanup)await cleanup;
            chrome.declarativeNetRequest.updateSessionRules=update;bridge.dom=dom;
            await chrome.tabs.remove(tab.tab_id);
          }
        },{ctx:{...ctx,task_id:'resume-overlap-'+boundary,observation_scope:'a'.repeat(32)},boundary});
        assert.equal(result.revoked,true);assert.equal(result.premature,false);
        assert.equal(result.error,boundary==='failed-barrier'?'permission_denied':'cancelled');
        assert.equal(result.alive,true);assert.equal(result.custody,false);
        assert.deepEqual(result.rules,[],'released user tab has no surviving network rule');
      }
    });
    await t.test('real person movement during or after waiting resume relinquishes custody and never closes the tab',async()=>{
      for(const movement of ['lookup','resume','after-begin']) {
        const result=await worker.evaluate(async({ctx,movement})=>{
          const {bridge,ready}=__testProduction;await ready;
          await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
          const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/move'},ctx,bridge.epoch);
          await bridge.dispatch('browser.keep',{tab_id:tab.tab_id,why:'waiting'},ctx,bridge.epoch);
          await bridge.dispatch('task.end',{}, {...ctx,observation_scope:'b'.repeat(32)},bridge.epoch);
          const get=chrome.tabs.get,dom=bridge.dom;let first=true,error;
          if(movement==='lookup') chrome.tabs.get=async id=>{
            const snapshot=await get(id);
            if(id===tab.tab_id&&first){first=false;await chrome.tabs.ungroup([id]);}
            return snapshot;
          };
          if(movement==='resume') bridge.dom=async(id,m,...rest)=>{
            const value=await dom(id,m,...rest);
            if(m.op==='resume')await chrome.tabs.ungroup([id]);
            return value;
          };
          try {
            try { await bridge.dispatch('task.begin',{}, {...ctx,observation_scope:'c'.repeat(32)},bridge.epoch); }
            catch(e) { error=e.code; }
            if(movement==='after-begin') await chrome.tabs.ungroup([tab.tab_id]);
            await bridge.dispatch('task.end',{},ctx,bridge.epoch);
            const physical=await get(tab.tab_id);
            return {error,groupId:physical.groupId,rules:await chrome.declarativeNetRequest.getSessionRules(),owned:bridge.tabs.has(tab.tab_id)};
          } finally {
            chrome.tabs.get=get;bridge.dom=dom;await chrome.tabs.remove(tab.tab_id);
          }
        },{ctx:{...ctx,task_id:'moved-waiting'},movement});
        assert.equal(result.error,movement==='after-begin'?undefined:'permission_denied');
        assert.equal(result.groupId,-1);assert.equal(result.owned,false);assert.equal(result.rules.length,0);
      }
    });
    await t.test('real recovery preserves resumed waiting custody when the person moves a tab during recovery Stop',async()=>{
      const result=await worker.evaluate(async ctx=>{
        const {bridge,ready}=__testProduction;await ready;
        await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/recover-move'},ctx,bridge.epoch);
        try {
          await bridge.dispatch('browser.keep',{tab_id:tab.tab_id,why:'waiting'},ctx,bridge.epoch);
          await bridge.dispatch('task.end',{}, {...ctx,observation_scope:'b'.repeat(32)},bridge.epoch);
          await bridge.dispatch('task.begin',{}, {...ctx,observation_scope:'c'.repeat(32)},bridge.epoch);
          let saved=(await chrome.storage.session.get('softmax.taskOwnership.v1'))['softmax.taskOwnership.v1'];
          const restored=new bridge.constructor(chrome,()=>{},async(id,m)=>{
            if(id===tab.tab_id&&m.op==='stop')await chrome.tabs.ungroup([id]);return {};
          },{load:async()=>saved,save:async value=>{saved=value;}});
          await restored.restore();await restored.cleanupAll();
          return {tab:await chrome.tabs.get(tab.tab_id),custody:restored.tabs.size,
            rules:await chrome.declarativeNetRequest.getSessionRules()};
        } finally {
          await bridge.dispatch('task.end',{},ctx,bridge.epoch);await chrome.tabs.remove(tab.tab_id);
        }
      },{...ctx,task_id:'recovery-move'});
      assert.equal(result.tab.groupId,-1);assert.equal(result.custody,0);assert.equal(result.rules.length,0);
    });
    for (const scenario of ['ordinary','waiting-resume']) await t.test(`actual MV3 termination during ${scenario} restores cleanup only and returns the real user tab`,async()=>{
      // Unlike the in-memory fixture above, use production background.js's bridge,
      // trusted session key, restore promise and browser event listeners.
      const before=await worker.evaluate(async({ctx,scenario})=>{
        const {bridge,ready}=__testProduction;await ready;
        await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
        await bridge.dispatch('task.join_active',{},ctx,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/restart'},ctx,bridge.epoch);
        if(scenario==='waiting-resume') {
          await bridge.dispatch('browser.keep',{tab_id:tab.tab_id,why:'waiting'},ctx,bridge.epoch);
          await bridge.stop('browser_closed',false);
          await bridge.dispatch('task.end',{}, {...ctx,observation_scope:'b'.repeat(32)},bridge.epoch);
          const dom=bridge.dom;let entered=false;
          bridge.dom=async(id,m,...rest)=>{if(m.op==='resume'){entered=true;await new Promise(()=>{});}return dom(id,m,...rest);};
          void bridge.dispatch('task.begin',{}, {...ctx,observation_scope:'c'.repeat(32)},bridge.epoch);
          for(let i=0;i<100&&!entered;i++)await new Promise(r=>setTimeout(r,10));
          if(!entered)throw new Error('resume not reached');
          const saved=(await chrome.storage.session.get('softmax.taskOwnership.v1'))['softmax.taskOwnership.v1'];
          if(!saved.tabs.some(s=>s.id===tab.tab_id))throw new Error('resumed DNR has no persisted cleanup owner');
          if(!(await chrome.declarativeNetRequest.getSessionRules()).some(r=>r.condition.tabIds.includes(tab.tab_id)))throw new Error('resume barrier not installed');
        }
        return {id:tab.tab_id,nav:tab.nav_seq,instance:__testProduction.instance};
      },{ctx,scenario});
      const cdp=await browser.newCDPSession(user);const versions=new Map();
      cdp.on('ServiceWorker.workerVersionUpdated',({versions:list})=>{for(const v of list)versions.set(v.versionId,v);});
      await cdp.send('ServiceWorker.enable');
      const script=worker.url();
      for(let i=0;i<100 && ![...versions.values()].some(v=>v.scriptURL===script && v.runningStatus==='running');i++)await new Promise(r=>setTimeout(r,20));
      const version=[...versions.values()].find(v=>v.scriptURL===script && v.runningStatus==='running');assert.ok(version,'live extension service worker version');
      await cdp.send('ServiceWorker.stopWorker',{versionId:version.versionId});
      for(let i=0;i<100 && versions.get(version.versionId)?.runningStatus!=='stopped';i++)await new Promise(r=>setTimeout(r,20));
      assert.equal(versions.get(version.versionId)?.runningStatus,'stopped','CDP confirms the worker is terminated');
      await cdp.send('ServiceWorker.startWorker',{scopeURL:new URL('/',script).href});
      for(let i=0;i<100 && versions.get(version.versionId)?.runningStatus!=='running';i++)await new Promise(r=>setTimeout(r,20));
      assert.equal(versions.get(version.versionId)?.runningStatus,'running');
      const state=await worker.evaluate(async({ctx,before})=>{
        const {bridge,ready}=__testProduction;await ready;
        let error;try{await bridge.dispatch('browser.snapshot',{tab_id:before.id,max_nodes:32},ctx,bridge.epoch);}catch(e){error=e.code;}
        const owned=bridge.tabs.size;
        await bridge.dispatch('task.end',{},ctx,bridge.epoch);
        return {error,owned,instance:__testProduction.instance,tabs:await chrome.tabs.query({}),rules:await chrome.declarativeNetRequest.getSessionRules()};
      },{ctx,before});
      assert.equal(state.error,'cancelled');assert.equal(state.owned,0);assert.notEqual(state.instance,before.instance);
      assert.equal(state.tabs.length,1);assert.equal(state.tabs[0].url,origin+'/');assert.equal(state.tabs[0].groupId,-1);
      assert.equal(state.rules.length,0);await cdp.detach();
    });
    await t.test('real alarm retries interrupted cleanup without stranding an unrelated user tab',async()=>{
      const failure=await worker.evaluate(async ctx=>{
        const {bridge}=__testProduction;await bridge.dispatch('task.begin',{},ctx,bridge.epoch);
        const tab=await bridge.dispatch('browser.open',{url:ctx.allowed_origins[0]+'/retry'},ctx,bridge.epoch);
        const other={...ctx,task_id:'other-task'};
        await bridge.dispatch('task.begin',{},other,bridge.epoch);
        await bridge.dispatch('task.join_active',{},other,bridge.epoch);
        const remove=chrome.tabs.remove;
        chrome.tabs.remove=async id=>{if(id===tab.tab_id)throw new Error('injected transient failure');return remove(id);};
        await bridge.stop('extension_disconnected');
        let error;try{await bridge.cleanupAll();}catch(e){error=e.code;}
        const tabs=await chrome.tabs.query({});
        chrome.tabs.remove=remove;
        // Use the production persisted alarm handler, not an in-memory bridge replacement.
        await chrome.alarms.create('softmax.cleanup-reconnect',{when:Date.now()+100});
        return {error,user:tabs.find(t=>t.id!==tab.tab_id),owned:bridge.tabs.size};
      },ctx);
      assert.equal(failure.error,'unavailable');assert.equal(failure.user.groupId,-1);assert.equal(failure.owned,1);
      for(let i=0;i<100 && await worker.evaluate(()=>__testProduction.bridge.tabs.size)>0;i++)await new Promise(r=>setTimeout(r,50));
      const result=await worker.evaluate(async()=>({owned:__testProduction.bridge.tabs.size,tabs:await chrome.tabs.query({}),rules:await chrome.declarativeNetRequest.getSessionRules()}));
      assert.equal(result.owned,0);assert.equal(result.tabs.length,1);assert.equal(result.rules.length,0);
    });
  } finally {
    await browser?.close();await new Promise(r=>server.close(r));await rm(root,{recursive:true,force:true});
  }
});
