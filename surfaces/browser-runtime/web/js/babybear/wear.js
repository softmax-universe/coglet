// Procedural props in the same 36-byte vertex format as props.bear.
// Geometry is shared; placement follows each bear's rest dimensions and posed bones.
import { mm } from "./bear-rig.js";

export const outfits = [
  ["star-crown", "Star crown"], ["emerald-scarf", "Emerald scarf"],
  ["round-glasses", "Round glasses"], ["studio-headphones", "Studio headphones"], ["raincoat", "Raincoat"],
];
export const COLORS = ["#edbb45", "#16866b", "#303344", "#7662ba", "#f4cb48"];
const HEAD = 2, BODY = 1, TAU = Math.PI * 2;
const transform = (at, s) => [s[0],0,0,0, 0,s[1],0,0, 0,0,s[2],0, ...at,1];

/** Append, never rewrite, base vertices, palette entries or index ranges. */
export function extend(props) {
  if (props.h.meshes.w_crown) return props;
  const baseI = props.indices instanceof Uint32Array ? props.indices :
    new Uint32Array(props.indices.buffer, props.indices.byteOffset, props.indices.byteLength / 4);
  const vertices = [], indices = [], meshes = { ...props.h.meshes }, palette = [...props.h.palette, ...COLORS];
  if (palette.length > 96) throw Error("Accessory palette exceeds renderer capacity");
  const vertex = (p, n, color) => {
    const b = new ArrayBuffer(36), d = new DataView(b);
    p.forEach((v, i) => d.setFloat32(i * 4, v, true));
    n.forEach((v, i) => d.setInt8(12 + i, Math.round(v * 127)));
    d.setUint8(24, props.h.palette.length + color);
    d.setUint16(30, 0x3800, true); // half-float roughness .5
    const id = props.h.verts + vertices.length;
    vertices.push(new Uint8Array(b)); return id;
  };
  const triangle = (a, b, c, color) => {
    const u = b.map((v, i) => v - a[i]), v = c.map((x, i) => x - a[i]);
    const n = [u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]];
    const length = Math.hypot(...n); if (length < 1e-10) return;
    indices.push(...[a,b,c].map(p => vertex(p, n.map(x => x / length), color)));
  };
  const surface = (nu, nv, point, color) => {
    for (let u = 0; u < nu; u++) for (let v = 0; v < nv; v++) {
      const a = point(u/nu,v/nv), b = point((u+1)/nu,v/nv), c = point((u+1)/nu,(v+1)/nv), d = point(u/nu,(v+1)/nv);
      triangle(a,b,c,color); triangle(a,c,d,color);
    }
  };
  // A tube along an ellipse in XY (horizontal) or XZ (front-facing).
  const ring = (at, rx, ry, tube, color, front = false, arc = TAU) => surface(48, 8, (u,v) => {
    const a = u * arc, b = v * TAU, x = (rx + tube*Math.cos(b))*Math.cos(a), y = (ry + tube*Math.cos(b))*Math.sin(a), z = tube*Math.sin(b);
    return [at[0]+x, at[1]+(front ? z : y), at[2]+(front ? y : z)];
  }, color);
  const box = (at, s, color) => {
    const p = Array.from({length:8}, (_,i) => at.map((v,k) => v + ((i>>k)&1 ? 1 : -1)*s[k]));
    for (const [a,b,c,d] of [[0,1,3,2],[4,6,7,5],[0,4,5,1],[2,3,7,6],[0,2,6,4],[1,5,7,3]]) {
      triangle(p[a],p[b],p[c],color); triangle(p[a],p[c],p[d],color);
    }
  };
  const mesh = (name, make) => { const start = indices.length; make(); meshes[`w_${name}`] = [baseI.length + start, indices.length - start]; };
  mesh("crown", () => {
    ring([0,0,0], .62,.55,.045,0);
    // Five solid stars around the band, with one facing the viewer.
    for (let j = 0; j < 5; j++) {
      const a = -Math.PI/2 + j*TAU/5, at = [.62*Math.cos(a),.55*Math.sin(a),.14];
      const points = Array.from({length:10}, (_,i) => {
        const t = Math.PI/2 + i*TAU/10, r = i%2 ? .075 : .17;
        return [at[0]+r*Math.cos(t),at[1]-.025,at[2]+r*Math.sin(t)];
      });
      for (let i=0;i<10;i++) triangle([at[0],at[1]-.025,at[2]],points[i],points[(i+1)%10],0);
    }
  });
  mesh("scarf", () => {
    ring([0,0,0], 1.05,1.15,.14,1);
    box([.27,-1.23,-.4],[.14,.065,.45],1); box([-.06,-1.25,-.25],[.12,.06,.3],1);
  });
  mesh("glasses", () => {
    for (const x of [-.43,.43]) ring([x,0,0],.3,.29,.035,2,true);
    box([0,0,.025],[.14,.03,.03],2);
    for (const x of [-.74,.74]) box([x,.22,.03],[.025,.24,.025],2);
  });
  mesh("headphones", () => {
    ring([0,0,0],1.05,1.04,.075,2,true,Math.PI);
    for (const x of [-1.02,1.02]) {
      box([x,0,0],[.12,.28,.29],3); box([x*.88,-.01,0],[.06,.24,.24],2);
    }
  });
  mesh("coat", () => {
    // Open at the neck and hem; expanded beyond the body's fur, no hidden solid ball.
    surface(48,16,(u,v) => {
      const z = -.78 + v*1.43, radius = Math.sqrt(1-z*z)+.08;
      return [radius*Math.cos(u*TAU),radius*Math.sin(u*TAU),z];
    },4);
    for (const z of [-.45,-.1,.25]) box([0,-Math.sqrt(1-z*z)-.09,z],[.045,.025,.045],2);
  });
  const joinedV = new Uint8Array(props.vertices.byteLength + vertices.length*36);
  joinedV.set(new Uint8Array(props.vertices.buffer, props.vertices.byteOffset, props.vertices.byteLength));
  vertices.forEach((v,i) => joinedV.set(v, props.vertices.byteLength+i*36));
  const joinedI = new Uint32Array(baseI.length+indices.length); joinedI.set(baseI); joinedI.set(indices,baseI.length);
  return { ...props, h: { ...props.h, verts: props.h.verts+vertices.length, meshes, palette }, vertices: joinedV, indices: joinedI };
}

/** Unknown names remain stored, but draw no accessory until supported. */
export function wear(outfit) {
  return (h, P) => {
    if (!outfits.some(([name]) => name === outfit)) return [];
    const r = h.rig, head = r.headR, body = r.bodyR, fur = r.fur ?? 0;
    const put = (mesh, bone, at, scale) => ({ mesh: `w_${mesh}`, m: mm(P.nodes[bone], transform(at, scale)) });
    switch (outfit) {
      case "star-crown": return [put("crown",HEAD,[r.hc[0],r.hc[1],r.hc[2]+head[2]*.94+fur],[head[0],head[1],head[2]])];
      case "emerald-scarf": return [put("scarf",BODY,[0,r.neck[1],r.neck[2]-.05],[body[0],body[1],body[2]])];
      case "round-glasses": return [put("glasses",HEAD,[r.hc[0],r.hc[1]-head[1]-fur-.065,r.hc[2]+(h.eye.front[0][12]?.[2] ?? 0)],[h.eye.x/.43,1,1])];
      case "studio-headphones": return [put("headphones",HEAD,r.hc,[head[0]+fur,head[1],head[2]+fur])];
      case "raincoat": return [put("coat",BODY,[0,0,r.bz],body.map(v => v+fur+.035))];
      default: return [];
    }
  };
}
