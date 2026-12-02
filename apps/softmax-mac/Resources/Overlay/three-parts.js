/* Closed overlay.figure builder. Evaluate ONLY in SoftmaxOverlayWorker, after three-core.js.
 * OverlayThree.build(parts) -> {parts:[{part_id,primitive,vertex_count,index_count,
 * positions,normals,uvs,indices,label?}]}. Arrays are JSON-safe typed-buffer payloads.
 * Dimensions and x/y/z coordinates are signed integer milli-units; segments are integers.
 * No eval, JSON-valued parameters, loaders, renderer, DOM, filesystem or network.
 */
var OverlayThree = (() => {
  'use strict';
  const T = OverlayThreeCore;
  function failure(message) { const e = new Error(message); e.code = message.split(':')[0]; return e; }
  function vertexBudget(count) { if (count > 120000) throw failure('resource_exhausted: vertices'); }
  const kinds = ['box','sphere','cylinder','cone','torus','extrude','lathe','tube','grid','axes','label'];
  const common = ['x','y','z'];
  const names = {
    box:['width','height','depth'], sphere:['radius','segments','rings'],
    cylinder:['radius_top','radius_bottom','height','segments'], cone:['radius','height','segments'],
    torus:['radius','tube','segments','rings'], extrude:['width','height','depth','bevel'],
    lathe:['radius','height','segments'], tube:['radius','segments','rings','x0','y0','z0','x1','y1','z1','x2','y2','z2'],
    grid:['size','divisions'], axes:['size'], label:['text','width','height']
  };
  function closed(o, keys) {
    if (!o || typeof o !== 'object' || Array.isArray(o) || Object.keys(o).some(k => !keys.includes(k))) throw failure('invalid_argument: closed object');
  }
  function build(parts) {
    if (!Array.isArray(parts) || parts.length < 1 || parts.length > 32) throw failure('resource_exhausted: parts');
    const ids = new Set();
    return {parts:parts.map(part => {
      closed(part,['part_id','kind','params']);
      const {part_id:id,kind,params} = part;
      if (typeof id !== 'string' || id.length < 1 || id.length > 64 || ids.has(id) || !kinds.includes(kind)) throw failure('invalid_argument: part');
      ids.add(id);
      if (!Array.isArray(params) || params.length > 32) throw failure('invalid_argument: params');
      const p = Object.create(null);
      for (const entry of params) {
        closed(entry,['name','value']);
        const {name,value} = entry;
        if (!common.concat(names[kind]).includes(name) || Object.hasOwn(p,name)) throw failure('invalid_argument: param name');
        if (!(value === null || typeof value === 'boolean' || (typeof value === 'string' && value.length <= 256) || (Number.isInteger(value) && value >= -2147483648 && value <= 2147483647))) throw failure('invalid_argument: param value');
        p[name] = value;
      }
      function n(k,d,lo,hi) { const v = Object.hasOwn(p,k) ? p[k] : d; if (!Number.isInteger(v) || v < lo || v > hi) throw failure('invalid_argument: '+k); return v; }
      const dim = (k,d=1000) => n(k,d,1,1000000)/1000;
      const seg = (k,d=32) => { const v=n(k,d,3,2147483647); vertexBudget(v); return v; };
      if (['sphere','torus','tube'].includes(kind)) vertexBudget((seg('segments')+1)*(seg('rings',kind==='tube'?8:16)+1));
      if (kind==='cylinder') vertexBudget(6*seg('segments')+4);
      if (kind==='cone') vertexBudget(4*seg('segments')+3);
      if (kind==='lathe') vertexBudget(4*(seg('segments')+1));
      let g, primitive='triangles', label;
      switch (kind) {
        case 'box': g=new T.BoxGeometry(dim('width'),dim('height'),dim('depth'));break;
        case 'sphere':g=new T.SphereGeometry(dim('radius'),seg('segments'),seg('rings',16));break;
        case 'cylinder':g=new T.CylinderGeometry(dim('radius_top'),dim('radius_bottom'),dim('height'),seg('segments'));break;
        case 'cone':g=new T.ConeGeometry(dim('radius'),dim('height'),seg('segments'));break;
        case 'torus':g=new T.TorusGeometry(dim('radius'),dim('tube',250),seg('rings',16),seg('segments'));break;
        case 'extrude': {
          const w=dim('width'),h=dim('height'),s=new T.Shape();s.moveTo(-w/2,-h/2);s.lineTo(w/2,-h/2);s.lineTo(w/2,h/2);s.lineTo(-w/2,h/2);s.closePath();
          if (Object.hasOwn(p,'bevel') && typeof p.bevel !== 'boolean') throw failure('invalid_argument: bevel');
          g=new T.ExtrudeGeometry(s,{depth:dim('depth'),bevelEnabled:p.bevel===true,bevelThickness:0.05,bevelSize:0.05,bevelSegments:2,steps:1});break;
        }
        case 'lathe': {const r=dim('radius'),h=dim('height');g=new T.LatheGeometry([new T.Vector2(0,-h/2),new T.Vector2(r,-h/2),new T.Vector2(r,h/2),new T.Vector2(0,h/2)],seg('segments'));break;}
        case 'tube': {
          const points=[0,1,2].map(i=>new T.Vector3(n('x'+i,(i-1)*1000,-1000000,1000000)/1000,n('y'+i,i===1?1000:0,-1000000,1000000)/1000,n('z'+i,0,-1000000,1000000)/1000));
          if (points[0].distanceTo(points[1])===0 || points[1].distanceTo(points[2])===0) throw failure('invalid_argument: coincident tube points');
          g=new T.TubeGeometry(new T.CatmullRomCurve3(points),seg('segments'),dim('radius',100),seg('rings',8),false);break;
        }
        case 'label':
          label=Object.hasOwn(p,'text')?p.text:'Label';if(typeof label!=='string'||label.length<1)throw failure('invalid_argument: text');
          g=new T.PlaneGeometry(dim('width'),dim('height',250));break;
        case 'grid': case 'axes': {
          primitive='lines';const size=dim('size'),a=[],normal=[],uv=[],index=[];
          const line=(x,y,z,X,Y,Z)=>{const i=a.length/3;a.push(x,y,z,X,Y,Z);normal.push(0,1,0,0,1,0);uv.push(0,0,1,1);index.push(i,i+1);};
          if(kind==='axes'){line(0,0,0,size,0,0);line(0,0,0,0,size,0);line(0,0,0,0,0,size);}else{const count=n('divisions',10,1,128);for(let i=0;i<=count;i++){const v=-size/2+size*i/count;line(v,0,-size/2,v,0,size/2);line(-size/2,0,v,size/2,0,v);}}
          const x=n('x',0,-1000000,1000000)/1000,y=n('y',0,-1000000,1000000)/1000,z=n('z',0,-1000000,1000000)/1000;
          for(let i=0;i<a.length;i+=3){a[i]+=x;a[i+1]+=y;a[i+2]+=z;}
          return {part_id:id,primitive,vertex_count:a.length/3,index_count:index.length,positions:a,normals:normal,uvs:uv,indices:index};
        }
      }
      try {
        g.translate(n('x',0,-1000000,1000000)/1000,n('y',0,-1000000,1000000)/1000,n('z',0,-1000000,1000000)/1000);
        const positions=Array.from(g.attributes.position.array),normals=Array.from(g.attributes.normal.array),uvs=Array.from(g.attributes.uv.array);
        const vertices=positions.length/3;
        if(vertices>120000)throw failure('resource_exhausted: vertices');
        const indices=g.index?Array.from(g.index.array):Array.from({length:vertices},(_,i)=>i);
        if(!positions.concat(normals,uvs).every(Number.isFinite))throw failure('invalid_argument: nonfinite geometry');
        return {part_id:id,primitive,vertex_count:vertices,index_count:indices.length,positions,normals,uvs,indices,...(label===undefined?{}:{label})};
      } finally {g.dispose();}
    })};
  }
  return Object.freeze({build});
})();
