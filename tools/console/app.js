import {parseTopology, presenceOf, MAX_BYTES} from './model.js';
import {applyActivity, appendCapturedTail, presenceLabel} from './live_logic.js';
const $ = s => document.querySelector(s);
const plane=$('#plane'), viewport=$('#viewport');
const W=700,H=490;
let data=null,index=new Map(),regions=[],zoom=1,pan={x:0,y:0},z=0,serial=0,epoch=0;
let drawn='';
let liveMode=false,selected=null,liveSession=null,seenEvents=new Set(),activity=new Map();
let tailEnabled=false,tailBusy=false,liveLogs=new Map();
const liveToken=new URLSearchParams(location.hash.slice(1)).get('live');
if(liveToken){history.replaceState(null,'',location.pathname);$('#live').hidden=false;}
function mode(live){liveMode=live;$('#mode').textContent=live?'LIVE · READ ONLY':'LOCAL DESIGN · SYNTHETIC DATA';$('#inspector small').textContent=live?'LIVE OBSERVATION':'SYNTHETIC OBSERVATION';}
function el(tag,attrs={},text,svg=false) {
  const n=svg?document.createElementNS('http://www.w3.org/2000/svg',tag):document.createElement(tag);
  for(const [k,v] of Object.entries(attrs))n.setAttribute(k,String(v));
  if(text!==undefined)n.textContent=text;
  return n;
}
const s=(tag,attrs,text)=>el(tag,attrs,text,true);
function status(text,error=false) { $('#status').textContent=text;$('#status').classList.toggle('error',error); }
function transform() { plane.style.transform=`translate(${pan.x}px,${pan.y}px) scale(${zoom})`;$('#zoom').textContent=Math.round(zoom*100)+'%'; }
function fit() {
  if(!regions.length)return;
  const left=Math.min(...regions.map(r=>r.x)), top=Math.min(...regions.map(r=>r.y));
  const right=Math.max(...regions.map(r=>r.x+W)),bottom=Math.max(...regions.map(r=>r.y+H));
  zoom=Math.min(1,(viewport.clientWidth-45)/(right-left),(viewport.clientHeight-45)/(bottom-top));
  zoom=Math.max(.08,zoom);pan={x:(viewport.clientWidth-(right-left)*zoom)/2-left*zoom,y:(viewport.clientHeight-(bottom-top)*zoom)/2-top*zoom};transform();
}
function scaleAt(factor,x=viewport.clientWidth/2,y=viewport.clientHeight/2) {
  const next=Math.max(.08,Math.min(2.5,zoom*factor)),ratio=next/zoom;
  pan={x:x-(x-pan.x)*ratio,y:y-(y-pan.y)*ratio};zoom=next;transform();
}
function links() {
  const svg=$('#links');svg.replaceChildren();
  for(const r of regions) {const parent=regions.find(q=>q.id===r.parent);if(!parent)continue;
    const x=parent.x+W,y=parent.y+H/2,a=r.x,b=r.y+H/2;
    svg.append(s('path',{d:`M${x+100000} ${y+100000} C${x+100100} ${y+100000},${a+99900} ${b+100000},${a+100000} ${b+100000}`}));
  }
  $('#empty').hidden=regions.length>0 || !data;
}
function inspect(node) {
  const tailFocused=selected===node.id && document.activeElement?.id==='read-tail';
  selected=node.id;
  document.querySelectorAll('[data-node]').forEach(g=>g.classList.toggle('selected',g.dataset.node===node.id));
  $('#inspector').hidden=false;
  // Writing equal text still replaces the text node and drops a selection in it.
  const heading=$('#detail-title'),title=node.label ?? node.id;
  if(heading.textContent!==title)heading.textContent=title;
  const owner=data.nodes.find(n=>n.kind==='runtime' && n.children.includes(node.id));
  const captured=liveMode?liveLogs.get(node.id):null;
  const sections=[['Identity',{id:node.id,kind:node.kind ?? 'edge',physicalRuntime:owner?.id ?? 'unknown',status:node.status ?? 'unknown',connection:node.connection ?? 'unknown',presence:index.has(node.id)?presenceOf(data,node.id):'not applicable'}],['State',node.state ?? 'unknown'],['Metrics',node.metrics ?? 'unknown'],[captured?'Captured log tail · offset '+captured.offset:'Logs',captured?.text ?? node.logs ?? 'unknown'],['File fields',node]];
  const blocks=sections.map(([label,value])=>[label,typeof value==='string'?value:JSON.stringify(value,null,2)]);
  const tailLabel=liveMode && tailEnabled && node.kind==='coglet'?(captured?'Read next log tail':'Read log tail'):null;
  // Live polls inspect again every second. Keep the elements, and any text selected
  // in them, while they already show this; clear() and update() may have emptied them.
  const fields=$('#details'),next=JSON.stringify([blocks,tailLabel,tailLabel && tailBusy]);
  if(next===drawn && fields.children.length)return;
  drawn=next;fields.replaceChildren();
  for(const [label,text] of blocks)fields.append(el('h3',{},label),el('pre',{},text));
  if(tailLabel){
    const button=el('button',{id:'read-tail',type:'button'},tailLabel);
    // A disabled button cannot hold focus; readTail already ignores clicks while busy.
    button.disabled=tailBusy && !tailFocused;button.setAttribute('aria-disabled',String(tailBusy));
    button.onclick=()=>readTail(index.get(node.id));fields.prepend(button);
    if(tailFocused)button.focus({preventScroll:true});
  }
}
async function readTail(node){
  if(tailBusy || !liveMode)return;
  const generation=epoch,session=liveSession,previous=liveLogs.get(node.id);tailBusy=true;inspect(node);
  try{
    const response=await fetch('/tail',{method:'POST',headers:{Authorization:'Bearer '+liveToken,'Content-Type':'application/json'},body:JSON.stringify({target:node.id,from_offset:previous?.offset??'0'}),signal:AbortSignal.timeout(6500)});
    if(!response.ok)throw Error('Log tail unavailable or not disclosed');
    const result=await response.json();if(generation!==epoch || !liveMode || session!==liveSession || !index.has(node.id))return;
    if(result.target!==node.id || result.session!==session)throw Error('Log source changed; request again');
    liveLogs.set(node.id,{text:appendTail(previous?.text,result.hex),offset:result.next_offset});
  }catch(error){if(generation===epoch && liveMode){liveLogs.delete(node.id);status(error.message,true);}}
  finally{tailBusy=false;if(generation===epoch && liveMode && selected===node.id && !$('#inspector').hidden)inspect(index.get(node.id));}
}
function face(group,cx,cy) {
  for(const [x,y,r] of [[cx-13,cy-12,7],[cx+13,cy-12,7]]) group.append(s('circle',{cx:x,cy:y,r,class:'preview'}));
  group.append(s('ellipse',{cx,cy,rx:21,ry:18,class:'preview'}));
  for(const x of [cx-7,cx+7])group.append(s('circle',{cx:x,cy:cy-2,r:2,class:'preview-eye'}));
  group.append(s('ellipse',{cx,cy:cy+7,rx:5,ry:4,class:'preview-eye'}));
}
// One canonical position per identity, including repeated logical/physical views.
function syncPositions() {
  for(const region of regions) {
    const interior=region.element.querySelector('svg');
    for(const node of interior.querySelectorAll('[data-node]')) {
      const p=index.get(node.dataset.node).position;
      node.setAttribute('transform',`translate(${p.x} ${p.y})`);
    }
    interior.querySelectorAll('.signal-line,.signal').forEach(path=>{
      const edge=data.edges.find(edge=>edge.id===(path.dataset.edge ?? path.dataset.link));
      if(edge)path.setAttribute('d',edgePath(edge));
    });
  }
}
function edgePath(edge) {
  const a=index.get(edge.source).position,b=index.get(edge.target).position;
  return `M${a.x+85} ${a.y+45} C${(a.x+b.x)/2+85} ${a.y+45},${(a.x+b.x)/2+85} ${b.y+45},${b.x+85} ${b.y+45}`;
}
let cancelComponentDrag=null;
// The topology's `status` has no word for a paused or faulted coglet; the hub report in `state` does.
const execStatus=n=>n.kind==='coglet' && ['paused','faulted'].includes(n.state?.state)?n.state.state:n.status ?? 'unknown';
function nodeView(n) {
  const p=presenceOf(data,n.id),exec=execStatus(n),halted=exec==='paused'||exec==='faulted';
  const g=s('g',{class:`node ${p}${halted?' '+exec:''}`,transform:`translate(${n.position.x} ${n.position.y})`,tabindex:0,role:'button','aria-label':halted?`${n.label} · ${exec}`:n.label,'data-node':n.id,'data-presence':p});
  const visual=n.visual ?? 'card';
  if(p!=='absent') {g.append(s('rect',{class:'halo',x:-7,y:-8,width:184,height:112,rx:11}),s('text',{class:'presence-label',x:0,y:-15},presenceLabel(p)));}
  g.dataset.kind=n.kind;
  if(n.kind==='runtime') {
    // A hosting frame and occupied slots, not an executable or I/O panel.
    g.append(s('path',{class:'runtime-frame plate',d:'M0 88V0H170V88M0 29H170M9 88H161'}),s('text',{x:10,y:18},n.label.slice(0,21)));
    for(let i=0;i<3;i++)g.append(s('rect',{class:'runtime-slot',x:12+i*50,y:41,width:43,height:23,rx:2}));
    g.append(s('text',{class:'minor',x:10,y:80},`${n.children.length} COGLETS · HOST`));
  } else if(n.kind==='coglet') {
    g.append(s('path',{class:'coglet-body plate',d:'M15 0H154L170 16V72L154 88H15L0 72V16Z'}),s('path',{class:'execution-mark',d:'M12 16L19 22L12 28M24 28H34'}),s('text',{x:41,y:25},n.label.slice(0,17)),s('text',{class:'minor exec',x:12,y:48},'EXEC · '+exec));
    for(const x of [32,62,92,122])g.append(s('path',{class:'component-pin',d:`M${x} -5V0M${x} 88V93`}));
    g.append(s('text',{class:'minor',x:12,y:73},'EVENT → STEP → STATE'));
  } else if(n.kind==='surface') {
    g.append(s('rect',{class:'surface-panel plate',x:10,y:0,width:150,height:88,rx:2}),s('rect',{class:'surface-preview',x:20,y:26,width:130,height:45,rx:1}),s('text',{x:22,y:18},n.label.slice(0,20)),s('text',{class:'minor',x:24,y:54},(n.preview?.expression ?? 'I/O PREVIEW').slice(0,18)));
    for(const [x,direction] of [[4,'in'],[166,'out']])g.append(s('circle',{class:'io-port',cx:x,cy:45,r:5,'data-direction':direction}));
    g.append(s('text',{class:'minor',x:22,y:83},liveMode?'OBSERVED · I/O':'SYNTHETIC · I/O'));
  } else if(visual==='mac') {
    g.append(s('rect',{class:'plate',x:22,y:1,width:126,height:75,rx:6}),s('path',{class:'plate',d:'M22 76H148L161 84H9Z'}));face(g,85,37);
  } else if(visual==='phone') {
    g.append(s('rect',{class:'plate',x:59,y:-5,width:56,height:96,rx:9}));face(g,87,38);
  } else if(visual==='dog') {
    g.append(s('rect',{class:'plate',x:30,y:30,width:75,height:28,rx:7}),s('rect',{class:'plate',x:102,y:17,width:30,height:27,rx:6}),s('path',{d:'M42 58L33 79M91 58L100 79M30 39L17 27',fill:'none',stroke:'#91a6b0','stroke-width':5}),s('circle',{cx:123,cy:27,r:2,fill:'var(--mint)'}));
  } else {
    g.append(s('rect',{class:'plate',width:170,height:88,rx:6}),s('circle',{cx:13,cy:18,r:2.5,fill:n.status==='running'?'var(--mint)':'var(--muted)'}),s('text',{x:23,y:23},n.label.slice(0,22)),s('text',{class:'minor',x:12,y:43},(n.description ?? (n.kind+' / '+(n.status ?? 'unknown'))).slice(0,25)),s('path',{d:'M12 67h13l5-7 5 12 5-7h23',fill:'none',stroke:'var(--mint)'}));
    if(visual==='hub' || visual==='mini')g.append(s('text',{class:'minor',x:95,y:72},visual==='hub'?'RELAY':'LOCAL'));
  }
  if(['mac','phone','dog'].includes(visual))g.append(s('text',{x:18,y:111},n.label.slice(0,25)));
  const caption=n.preview?.caption;
  if(typeof caption==='string')g.append(s('text',{class:'minor',x:0,y:129},caption.slice(0,35)));
  g.append(s('title',{},`${n.label} · ${n.id}\n${n.connection ?? 'unknown'} · ${exec}\nClick: inspect · double-click: interior`));
  let dragged=false;
  g.addEventListener('pointerdown',e=>{
    if(e.button!==0 || cancelComponentDrag)return;
    e.stopPropagation();
    const svg=g.ownerSVGElement;
    const point=event=>new DOMPoint(event.clientX,event.clientY).matrixTransform(svg.getScreenCTM().inverse());
    const start=point(e),original={...n.position};dragged=false;g.setPointerCapture(e.pointerId);
    const finish=cancel=>{
      g.onpointermove=g.onpointerup=g.onpointercancel=g.onlostpointercapture=null;
      cancelComponentDrag=null;
      if(cancel){n.position=original;syncPositions();}
      if(g.hasPointerCapture(e.pointerId))g.releasePointerCapture(e.pointerId);
      if(dragged)status(cancel?'Component move cancelled.':'Component moved · Export JSON saves positions. Source file unchanged.');
    };
    cancelComponentDrag=()=>finish(true);
    g.onpointermove=event=>{
      if(event.pointerId!==e.pointerId)return;
      const current=point(event),dx=current.x-start.x,dy=current.y-start.y;
      if(!dragged&&Math.hypot(event.clientX-e.clientX,event.clientY-e.clientY)<4)return;
      dragged=true;
      n.position={x:Math.max(12,Math.min(510,original.x+dx)),y:Math.max(24,Math.min(300,original.y+dy))};
      syncPositions();
    };
    g.onpointerup=event=>{if(event.pointerId===e.pointerId)finish(false);};
    g.onpointercancel=g.onlostpointercapture=event=>{if(event.pointerId===e.pointerId)finish(true);};
  });
  g.addEventListener('click',e=>{e.stopPropagation();if(dragged){dragged=false;return;}inspect(n);});
  g.addEventListener('dblclick',e=>{e.stopPropagation();openRegion(n.id,g.closest('.region').dataset.region);});
  g.addEventListener('keydown',e=>{if(e.key==='Enter'){e.preventDefault();openRegion(n.id,g.closest('.region').dataset.region);}if(e.key===' '){e.preventDefault();inspect(n);}});
  return g;
}
function draw(r) {
  const container=r.element.querySelector('svg');container.replaceChildren();
  const n=index.get(r.node),children=n.children.map(id=>index.get(id)),visible=new Set(n.children);
  for(const e of data.edges.filter(e=>visible.has(e.source)&&visible.has(e.target))) {
    const d=edgePath(e);
    const path=s('path',{d,'data-link':e.id,class:`signal-line edge-${e.flow ?? 'unknown'}`});path.append(s('title',{},`${e.label ?? e.id} · ${e.flow ?? 'unknown'} (${liveMode?'observed':'synthetic'})`));container.append(path);
    if(e.flow==='active')container.append(s('path',{d,class:'signal','data-edge':e.id}));
  }
  children.forEach(n=>container.append(nodeView(n)));
  if(!children.length) {
    container.append(s('text',{class:'leaf-copy',x:35,y:55},n.label),s('text',{class:'summary',x:35,y:85},'LEAF OBJECT · NO CHILDREN IN FILE'));
    let y=125;
    for(const [key,value] of [['Status',execStatus(n)],['Connection',n.connection ?? 'unknown'],['State',n.state ?? 'unknown'],['Metrics',n.metrics ?? 'unknown']]) {
      const text=`${key}: ${typeof value==='string'?value:JSON.stringify(value)}`;
      container.append(s('text',{class:'summary',x:35,y},text.slice(0,92)));y+=35;
    }
    const logs=Array.isArray(n.logs)?n.logs.slice(0,3):[];
    for(const log of logs){container.append(s('text',{class:'summary',x:35,y},JSON.stringify(log).slice(0,92)));y+=25;}
  }
}
function addRegion(r) {
  const region=el('section',{class:'region','data-region':r.id,'aria-label':index.get(r.node).label+' interior'});
  r.element=region;region.style.left=r.x+'px';region.style.top=r.y+'px';region.style.zIndex=++z;
  const title=el('div',{class:'region-title'}),n=index.get(r.node);
  const close=el('button',{'aria-label':'Close '+n.label},'×');
  title.append(el('small',{},n.kind.toUpperCase()),el('strong',{},n.label),el('small',{},liveMode?'LIVE':'SIMULATED'),close);
  region.append(title,s('svg',{class:'interior',viewBox:'0 0 700 446','aria-label':n.label+' contents'}));plane.append(region);regions.push(r);draw(r);
  close.onclick=()=>{regions=regions.filter(q=>q!==r);for(const q of regions)if(q.parent===r.id)delete q.parent;region.remove();links();status('View closed. Runtime and synthetic observations unchanged.');};
  title.ondblclick=()=>inspect(index.get(r.node));
  title.onpointerdown=e=>{
    if(e.target.closest('button'))return;e.preventDefault();region.style.zIndex=++z;
    const start={x:e.clientX,y:e.clientY,rx:r.x,ry:r.y};title.setPointerCapture(e.pointerId);
    title.onpointermove=e=>{r.x=Math.max(-100000,Math.min(100000,start.rx+(e.clientX-start.x)/zoom));r.y=Math.max(-100000,Math.min(100000,start.ry+(e.clientY-start.y)/zoom));region.style.left=r.x+'px';region.style.top=r.y+'px';links();};
    title.onpointerup=title.onpointercancel=()=>{title.onpointermove=null;};
  };
  links();
}
function newRegionId() {
  let id;do{id='view-new-'+(++serial);}while(data.nodes.some(n=>n.id===id)||data.edges.some(e=>e.id===id)||regions.some(r=>r.id===id));
  return id;
}
function openRegion(id,parent) {
  if(!data)return;
  $('#inspector').hidden=true;
  const existing=regions.find(r=>r.node===id);
  if(existing){existing.element.style.zIndex=++z;fit();return;}
  if(regions.length>=100){status('At most 100 open views. Close a view first.',true);return;}
  const p=regions.find(r=>r.id===parent);
  addRegion({id:newRegionId(),node:id,x:p?Math.min(99000,p.x+W+65):(regions.length?Math.min(99000,Math.max(...regions.map(r=>r.x+W))+65):35),y:p?Math.min(99000,p.y+90):45,...(p?{parent:p.id}:{})});fit();
}
function clear() {
  liveLogs.clear();
  cancelComponentDrag?.();
  data=null;index.clear();regions.forEach(r=>r.element.remove());regions=[];$('#links').replaceChildren();$('#inspector').hidden=true;$('#details').replaceChildren();$('#detail-title').textContent='';$('#title').textContent='No topology loaded';$('#results').replaceChildren();$('#query').value='';$('#empty').hidden=true;
}
function install(d,source) {
  clear();data=d;index=new Map(d.nodes.map(n=>[n.id,n]));$('#title').textContent=d.title ?? 'Topology workspace';$('#source').textContent=source;
  d.layout.regions.forEach(r=>addRegion({...r}));links();fit();status(`${d.nodes.length} objects · ${d.edges.length} synthetic edges · click to inspect`);
}
// Which node holds each node. Assemblies only collect nodes held elsewhere; the
// traffic view shares their places and may overlap.
const holders=d=>new Map(d.nodes.filter(n=>n.kind!=='assembly').flatMap(n=>n.children.map(id=>[id,n.id])));
// A surviving node keeps its place while the same node holds it. The source places
// nodes by their order, so it can send a new or re-homed one to where such a card
// stays. Give that one another of the places sent for its holder.
function placeNodes(d,before) {
  const was=holders(data),now=holders(d),source=new Map(d.nodes.map(n=>[n.id,n.position]));
  const stays=n=>before.has(n.id) && was.get(n.id)===now.get(n.id);
  for(const n of d.nodes)if(stays(n))n.position=before.get(n.id).position;
  for(const holder of d.nodes.filter(n=>n.kind!=='assembly')) {
    const held=d.nodes.filter(n=>holder.children.includes(n.id));
    const taken=held.filter(stays).map(n=>n.position);
    for(const n of held.filter(n=>!stays(n))) {
      const places=[n,...held.filter(s=>s.kind===n.kind)].map(s=>source.get(s.id));
      n.position={...(places.find(p=>!taken.some(t=>Math.abs(t.x-p.x)<172 && Math.abs(t.y-p.y)<88))
        ?? places.find(p=>!taken.some(t=>t.x===p.x && t.y===p.y)) ?? source.get(n.id))};
      taken.push(n.position);
    }
  }
}
// A later snapshot of the same live session: apply it in place. Only views and
// state of vanished nodes are dropped; zoom, pan and moved positions stay.
function update(d) {
  const before=index,changed=before.size!==d.nodes.length || d.nodes.some(n=>!before.has(n.id));
  placeNodes(d,before);
  data=d;index=new Map(d.nodes.map(n=>[n.id,n]));
  for(const r of regions.filter(r=>!index.has(r.node))) {
    r.element.remove();regions=regions.filter(q=>q!==r);
    for(const q of regions)if(q.parent===r.id)delete q.parent;
  }
  for(const id of liveLogs.keys())if(!index.has(id))liveLogs.delete(id);
  if(selected!==null && !index.has(selected)){selected=null;$('#inspector').hidden=true;$('#details').replaceChildren();$('#detail-title').textContent='';}
  regions.forEach(draw);
  // Default views of new nodes only, so a view the user closed stays closed.
  for(const {parent,...r} of d.layout.regions) {
    if(before.has(r.node) || regions.length>=100 || regions.some(q=>q.node===r.node))continue;
    if(regions.some(q=>q.id===r.id))r.id=newRegionId();
    if(regions.some(q=>Math.abs(q.x-r.x)<W && Math.abs(q.y-r.y)<H))r.x=Math.min(99000,Math.max(...regions.map(q=>q.x+W))+65);
    addRegion({...r,...(regions.some(q=>q.id===parent)?{parent}:{})});
  }
  links();$('#title').textContent=d.title ?? 'Topology workspace';
  if(changed && $('#search-dialog').open)results();
}
async function reload() {
  mode(false);
  const request=++epoch;clear();$('#source').textContent='Loading source…';status('Reading startup topology…');
  try { const response=await fetch('/topology',{cache:'no-store'});const raw=await response.text();if(request!==epoch)return;if(!response.ok)throw Error(JSON.parse(raw).error ?? 'Source unavailable');install(parseTopology(raw),'SOURCE FILE · reloaded'); }
  catch(e){if(request!==epoch)return;clear();$('#source').textContent='SOURCE ERROR · empty workspace';status('Not loaded: '+e.message,true);}
}
$('#reload').onclick=reload;
$('#import').onclick=()=>$('#file').click();
$('#file').onchange=async e=>{
  const file=e.target.files[0];if(!file)return;e.target.value='';mode(false);const request=++epoch;clear();
  try{if(file.size>MAX_BYTES)throw Error('File exceeds 1,000,000 bytes');const raw=await file.text();if(request!==epoch)return;install(parseTopology(raw),'IMPORTED · '+file.name);}
  catch(error){if(request!==epoch)return;clear();$('#source').textContent='IMPORT ERROR · empty workspace';status('Not imported: '+error.message,true);}
};
$('#export').onclick=()=>{
  if(!data){status('Nothing loaded to export.',true);return;}
  try {
    const snapshot=structuredClone(data);snapshot.layout.regions=regions.map(({element,...r})=>r);
    // Pretty whitespace can exceed the cap even when the imported document fits.
    let text=JSON.stringify(snapshot,null,2);
    if(new TextEncoder().encode(text).length>MAX_BYTES)text=JSON.stringify(snapshot);
    parseTopology(text);
    const url=URL.createObjectURL(new Blob([text],{type:'application/json'})),a=el('a',{href:url,download:'console-topology.json'});a.click();setTimeout(()=>URL.revokeObjectURL(url),1000);status('Topology + layout exported. Source file unchanged.');
  } catch(error) {status('Not exported: '+error.message+' · close extra views or reduce the document, then retry.',true);}
};
$('#presence').onclick=()=>{const button=$('#presence'),on=button.getAttribute('aria-pressed')!=='true';button.setAttribute('aria-pressed',String(on));plane.classList.toggle('off',!on);status('Presence overlay '+(on?'on':'off')+' · execution and traffic unchanged');};
$('#close-inspector').onclick=()=>$('#inspector').hidden=true;
$('#root').onclick=()=>data&&openRegion(data.root);
$('#fit').onclick=fit;$('#plus').onclick=()=>scaleAt(1.2);$('#minus').onclick=()=>scaleAt(1/1.2);
$('#help').onclick=()=>$('#help-dialog').showModal();
function results(){
  const query=$('#query').value.toLowerCase(),list=$('#results');list.replaceChildren();
  const matches=data?data.nodes.filter(n=>[n.label,n.id,n.kind].some(v=>v.toLowerCase().includes(query))):[];
  for(const n of matches){const button=el('button',{type:'button'},`${n.label} / ${n.kind} · ${n.id}`);button.onclick=()=>{$('#search-dialog').close();openRegion(n.id);inspect(n);};list.append(button);}
  if(!matches.length)list.append(el('p',{},data?'No matching objects':'No topology loaded'));
}
function search(){if($('#search-dialog').open)return;$('#query').value='';results();$('#search-dialog').showModal();$('#query').focus();}
$('#search-button').onclick=search;$('#query').oninput=results;
$('#query').onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();$('#results button')?.click();}};
window.addEventListener('keydown',e=>{
  if(e.key==='Escape'){cancelComponentDrag?.();$('#inspector').hidden=true;document.querySelectorAll('dialog[open]').forEach(d=>d.close());return;}
  if(e.target.matches('input,textarea') || document.querySelector('dialog[open]'))return;
  if(e.key==='/' || ((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k')){e.preventDefault();search();}
  if(e.key.toLowerCase()==='f')fit();if(e.key==='?')$('#help-dialog').showModal();
});
viewport.onpointerdown=e=>{
  if(e.target!==viewport&&e.target!==plane)return;
  const start={x:e.clientX,y:e.clientY,px:pan.x,py:pan.y};viewport.setPointerCapture(e.pointerId);
  viewport.onpointermove=e=>{pan={x:start.px+e.clientX-start.x,y:start.py+e.clientY-start.y};transform();};
  viewport.onpointerup=viewport.onpointercancel=()=>viewport.onpointermove=null;
};
viewport.addEventListener('wheel',e=>{e.preventDefault();const bounds=viewport.getBoundingClientRect();scaleAt(Math.exp(-e.deltaY*.001),e.clientX-bounds.left,e.clientY-bounds.top);},{passive:false});
window.addEventListener('resize',fit);
// Redraws replace map nodes. Call before one; call the result afterwards.
function holdNodeFocus(){
  const held=document.activeElement,id=held?.dataset?.node;
  if(id===undefined)return ()=>{};
  const view=held.closest('.region').dataset.region;
  return ()=>{
    const nodes=regions.find(r=>r.id===view)?.element.querySelectorAll('[data-node]');
    [...nodes??[]].find(n=>n.dataset.node===id)?.focus({preventScroll:true});
  };
}
function followLive(){
  if(!liveToken)return;
  mode(true);const generation=++epoch;clear();selected=null;liveSession=null;seenEvents.clear();activity.clear();
  async function poll(){
    if(generation!==epoch || !liveMode)return;
    try{
      const response=await fetch('/live',{headers:{Authorization:'Bearer '+liveToken},cache:'no-store',signal:AbortSignal.timeout(5000)});
      if(!response.ok)throw Error('Live export unavailable, invalid or stale');
      const snapshot=await response.json();if(generation!==epoch || !liveMode)return;
      tailEnabled=snapshot.tail_enabled===true;
      const d=parseTopology(JSON.stringify(snapshot.topology));
      const refocus=holdNodeFocus();
      if(liveSession!==snapshot.session){clear();seenEvents.clear();activity.clear();liveSession=snapshot.session;}
      const now=performance.now();
      applyActivity(d.edges,snapshot.events,seenEvents,activity,now);
      const provenance=`LIVE · router ${snapshot.hub.slice(0,12)} · published ${snapshot.published_at} · presence ${snapshot.presence_revision??'unknown'}`;
      // Do not replace canonical node objects underneath an active gesture.
      if(cancelComponentDrag){setTimeout(poll,1000);return;}
      if(!data)install(d,provenance);
      else{update(d);$('#source').textContent=provenance;}
      refocus();
      if(selected && index.has(selected) && !$('#inspector').hidden)inspect(index.get(selected));
      status(`${d.nodes.length} live objects · ${snapshot.events.length} retained event observations · no runtime controls`);
    }catch(error){if(generation!==epoch || !liveMode)return;clear();$('#source').textContent='LIVE UNAVAILABLE · observations cleared';status(error.message,true);}
    if(generation===epoch && liveMode)setTimeout(poll,1000);
  }
  poll();
}
$('#live').onclick=followLive;
if(liveToken)followLive();else reload();
