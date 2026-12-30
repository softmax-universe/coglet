// The "Clay" bear of the Mac app, its 3D look: BearClay.metal in GLSL, with the numbers
// that ClayBearView.swift gives it. Keep them in step.
import { dark } from "./looks.js";

const { max, min, PI } = Math;

const SHADER = `#version 300 es
precision highp float;
in vec2 uv;
out vec4 color;
uniform vec4 pose[18];
#define HEAD pose[0]  // hx, hy, rot, yaw
#define EARS pose[1]  // earL, earR, earDrop, -
#define GAZE pose[4]  // gx, gy, sparkle, eyeSize
#define BROW pose[5]  // op, brow, browL, browR
#define MOUTH pose[6] // open, smile, wide, tongue
#define MISC pose[7]  // blush, glow, paw, mouth x offset
#define PAW pose[8]   // pawX, pawY, head scale x, head scale y
#define RING pose[9]  // rgb, -
// The chosen colors. FUR.w is 1 on fur so dark that lines on it have to be light.
#define FUR pose[10]
#define MUZZLE pose[11]
#define NOSE pose[12]
#define INNER pose[13]
#define PAD pose[14]
#define IRIS pose[15]
#define BLUSH pose[16]
#define BROWS pose[17]
#define EARFUR vec4(MUZZLE.w, NOSE.w, INNER.w, 0.)

float smin(float a, float b, float k) { float h = clamp(.5 + .5 * (b - a) / k, 0., 1.); return mix(b, a, h) - k * h * (1. - h); }
float sdEll(vec3 p, vec3 r) { float k0 = length(p / r), k1 = length(p / (r * r)); return k0 * (k0 - 1.) / k1; }
mat2 rot(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }

vec3 toLocal(vec3 p) {
  p.xy -= HEAD.xy; p.xy = rot(HEAD.z) * p.xy; p.xz = rot(-HEAD.w) * p.xz;
  p.x /= max(PAW.z, .2); p.y /= max(PAW.w, .2); return p;
}
float ear(vec3 p, float s, float a, float drop) {
  vec3 q = p - vec3(s * .78, .62 - drop * .14, .05);
  q.xy = rot(-(a * s + s * .15 + s * drop * .5)) * q.xy; q.y -= .06;
  return max(length(q) - .38, .33 - length(q - vec3(0., 0., -.42)));
}
// x: distance, y: material (0 fur, 1 muzzle, 2 nose, 3 inner ear, 4 paw, 5 ear)
vec2 scene(vec3 p) {
  vec3 q = toLocal(p);
  float drop = EARS.z;
  float h = sdEll(q, vec3(1.12, 1., .95)); vec2 r = vec2(h, 0.);
  float e = min(ear(q, -1., EARS.x, drop), ear(q, 1., EARS.y, drop));
  float inner = min(length(q - vec3(-.78, .62 - drop * .14, -.25)), length(q - vec3(.78, .62 - drop * .14, -.25))) - .24;
  float body = smin(h, e, .08);
  if (e < h) r.y = 5.;
  float m = sdEll(q - vec3(0., -.40, -.66), vec3(.56, .40 + MOUTH.x * .06, .36));
  if (m < body + .02) r.y = 1.;
  r.x = smin(body, m, .07);
  if (e < h && inner < .03 && q.z < -.05) r.y = 3.;
  float n = sdEll(q - vec3(0., -.27, -1.02), vec3(.15, .11, .10)); if (n < r.x) r = vec2(n, 2.);
  if (MISC.z > .01) {
    float pw = sdEll(q - vec3(PAW.x, -1.12 + .3 * MISC.z - PAW.y, -.75), vec3(.32, .26, .26));
    if (pw < r.x) r = vec2(pw, 4.);
  }
  return r;
}
vec3 normalAt(vec3 p) {
  vec2 e = vec2(.002, 0.);
  return normalize(vec3(scene(p + e.xyy).x - scene(p - e.xyy).x,
                        scene(p + e.yxy).x - scene(p - e.yxy).x,
                        scene(p + e.yyx).x - scene(p - e.yyx).x));
}

float sdSeg(vec2 p, vec2 a, vec2 b) { vec2 pa = p - a, ba = b - a; return length(pa - ba * clamp(dot(pa, ba) / dot(ba, ba), 0., 1.)); }
float sdArc(vec2 p, vec2 c, float r, float a0, float a1) { vec2 d = p - c; float a = clamp(atan(d.y, d.x), a0, a1); return length(d - r * vec2(cos(a), sin(a))); }
float sdHeart(vec2 p) {
  p.x = abs(p.x);
  if (p.y + p.x > 1.) return length(p - vec2(.25, .75)) - sqrt(2.) / 4.;
  vec2 m = p - .5 * max(p.x + p.y, 0.);
  return min(length(p - vec2(0., 1.)), length(m)) * sign(p.x - p.y);
}
const float AA = .008;
float inside(float d) { return 1. - smoothstep(-AA, AA, d); }

vec4 eye(vec2 f, float side, vec3 E) {
  float r = .15 * E.y; vec2 d = f - vec2(side * .42, .06); int shape = int(E.z);
  vec3 ink = vec3(.12, .07, .05), lines = mix(ink, BROWS.rgb, FUR.w), col = lines; float dist, rim = 1.;
  if (shape == 1) dist = sdArc(d, vec2(0., -.06), r, .35, 2.79) - .03;
  else if (shape == 0 && E.x < .12) dist = sdArc(d, vec2(0., .12), r * 1.3, -2.3, -.84) - .025;
  else if (shape == 2) dist = sdArc(d, vec2(0., .08), r, -2.6, -.54) - .025;
  else if (shape == 3) {
    vec2 q = vec2(d.x * -side, d.y);
    dist = min(sdSeg(q, vec2(-.1, .09), vec2(.08, 0.)), sdSeg(q, vec2(-.1, -.09), vec2(.08, 0.))) - .03;
  } else if (shape == 4) dist = min(sdSeg(d, vec2(-.1, -.1), vec2(.1, .1)), sdSeg(d, vec2(-.1, .1), vec2(.1, -.1))) - .03;
  else if (shape == 5) {
    dist = sdHeart(vec2(d.x, d.y + .15) / .2) * .2;
    float shine = length((d - vec2(-.06, .05)) * vec2(1., 1.4)) - .03;
    col = mix(vec3(1., .25, .5), vec3(1.), inside(shine) * .8);
  } else {
    float ry = r * 1.12 * clamp(E.x, 0., 1.); dist = (length(d / vec2(r, max(ry, .001))) - 1.) * min(r, ry);
    vec2 g = GAZE.xy * .05; float iris = length(d - g - vec2(0., -ry * .3)) / (r * .75);
    col = mix(IRIS.rgb, ink, smoothstep(.3, 1., iris));
    // A light rim, so that dark eyes show on dark fur.
    if (FUR.w > .5) { rim = dist; dist -= .035; col = mix(col, BROWS.rgb, step(0., rim)); }
    if (E.x > .35) {
      float h1 = length((d - g - vec2(-r * .35, ry * .4)) * vec2(1., 1.2)) - r * .3 * min(1.3, GAZE.z * .8);
      float h2 = length(d - g - vec2(r * .38, -ry * .32)) - r * .13;
      col = mix(col, vec3(1.), inside(min(h1, h2)));
    }
  }
  return vec4(col, inside(dist));
}
vec4 face(vec2 f) {
  float b = min(length((f - vec2(-.7, -.28)) / vec2(1., .66)), length((f - vec2(.7, -.28)) / vec2(1., .66)));
  vec4 o = vec4(BLUSH.rgb, MISC.x * .6 * (1. - smoothstep(0., .22, b)));
  vec4 e = eye(f, -1., pose[2].xyz); o = mix(o, e, e.a);
  e = eye(f, 1., pose[3].xyz); o = mix(o, e, e.a);
  if (BROW.x > 0.) {
    for (int i = 0; i < 2; i++) {
      float s = i == 0 ? -1. : 1.;
      vec2 c = vec2(s * .42, .34 * GAZE.w - (i == 0 ? BROW.z : BROW.w) * .007);
      vec2 q = rot(s * BROW.y * .5) * (f - c);
      vec4 bc = vec4(BROWS.rgb, BROW.x * inside(sdArc(q, vec2(0., -.18), .2, 1.0, 2.14) - .025)); o = mix(o, bc, bc.a);
    }
  }
  float w = .17 * MOUTH.z, mo = MOUTH.x, sm = MOUTH.y; vec2 m = f - vec2(MISC.w, -.48);
  vec4 mc;
  if (mo < .06) {
    float d;
    if (sm > .2 && MOUTH.z > .8) d = min(sdArc(m, vec2(-w * .5, .05 + .03 * sm), w * .5, -3.1, 0.), sdArc(m, vec2(w * .5, .05 + .03 * sm), w * .5, -3.1, 0.)) - .018;
    else d = sdArc(m, vec2(0., .25 * sign(sm + .001)), .25, sm > 0. ? -2.1 : 1.04, sm > 0. ? -1.04 : 2.1) - .018;
    mc = vec4(.23, .13, .08, inside(d));
  } else {
    float h = .06 + .26 * mo; vec2 q = m - vec2(0., -h * .5 + .02);
    float d = (length(q / vec2(w, h * .5)) - 1.) * min(w, h * .5);
    mc = vec4(mix(vec3(.48, .18, .16), vec3(1., .54, .6), smoothstep(-.2, .6, -(q.y + h * .15) / h) * step(.15, mo + MOUTH.w)), inside(d));
  }
  return mix(o, mc, mc.a);
}

void main() {
  color = vec4(0.);
  vec2 s = uv * 3.6 - 1.8 + vec2(0., .12);
  if (length(s - HEAD.xy) > 1.7 * max(max(PAW.z, PAW.w), 1.)) return;
  vec3 ro = vec3(s, -4.), rd = vec3(0., 0., 1.); float t = 0.; vec2 h = vec2(0.); bool hit = false;
  for (int i = 0; i < 72; i++) { h = scene(ro + rd * t); if (h.x < .0015) { hit = true; break; } t += h.x * .85; if (t > 8.) break; }
  if (!hit) return;
  vec3 p = ro + rd * t, n = normalAt(p), q = toLocal(p);
  vec3 alb = FUR.rgb;
  if (h.y == 1.) alb = MUZZLE.rgb; else if (h.y == 2.) alb = NOSE.rgb;
  else if (h.y == 3.) alb = INNER.rgb; else if (h.y == 4.) alb = PAD.rgb;
  else if (h.y == 5.) alb = EARFUR.rgb;
  vec3 L = normalize(vec3(-.55, .7, -.6)); float dif = dot(n, L) * .5 + .5; dif = dif * dif;
  float ao = clamp(1. - (.08 - scene(p + n * .08).x) * 3., 0., 1.);
  float fres = pow(1. - max(0., -n.z), 3.);
  vec3 col = alb * (.30 + .95 * dif) * mix(.6, 1., ao);
  col += alb * vec3(1., .35, .25) * .18 * (1. - dif);
  col += RING.rgb * fres * .28;
  col += vec3(1., .88, .55) * MISC.y * .5 * max(0., dot(n, normalize(vec3(-1., 1., -.4))));
  col += pow(max(0., dot(reflect(-L, n), vec3(0., 0., -1.))), 24.) * (h.y == 2. ? .9 : .12);
  if (q.z < -.35 && h.y != 2. && h.y != 3.) {
    vec4 d = face(q.xy);
    vec3 dc = length(d.rgb - vec3(1.)) < .05 ? vec3(1.) : d.rgb * mix(.7, 1.08, dif);
    col = mix(col, dc, clamp(d.a, 0., 1.));
  }
  color = vec4(col, 1.);
}`;
const CORNERS = `#version 300 es
out vec2 uv;
void main() { uv = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2); gl_Position = vec4(uv * 2. - 1., 0., 1.); }`;

const SHAPES = { happy: 1, wink: 1, closed: 2, sad: 2, squint: 3, x: 4, spiral: 4, heart: 5 };
/** The light on the edge of the head, as around the app's bear for each thing it does. */
const RINGS = { listening: [0.957, 0.949, 0.973], speaking: [1, 0.176, 0.604] };
const RING = [0.612, 0.561, 0.761];
const clamp = (x, low = 0, high = 1) => max(low, min(high, x));

/** Today's bear: fur, muzzle, nose, inner ear, paw, iris, blush, brows and ears. */
const OWN = [[.70, .46, .28], [.96, .86, .70], [.20, .12, .08], [.96, .66, .60], [.70, .46, .27], [.42, .22, .12], [1, .43, .63], [.37, .23, .13], [.70, .46, .28]];
const parts = (rgb) => [16, 8, 0].map((bits) => (rgb >> bits & 255) / 255);

/** Eight vec4 for the chosen colors. The ears go in the fourth places of three of them. */
function colors(c) {
  const [fur, muzzle, nose, inner, pad, iris, blush, brow, ear] = c
    ? [c.main, c.muzzle, c.nose, c.inner, c.pad, c.iris, c.blush, c.brow, c.ear].map(parts) : OWN;
  return [
    ...fur, c && dark(c.main) ? 1 : 0, ...muzzle, ear[0], ...nose, ear[1], ...inner, ear[2],
    ...pad, 1, ...iris, 1, ...blush, 1, ...brow, 1,
  ];
}

function uniforms(p) {
  const rad = PI / 180, either = (shape) => p.eyeL === shape || p.eyeR === shape;
  const lid = 1 - 0.55 * clamp(p.lid), size = p.eyeSize * (either("wide") ? 1.12 : 1);
  let [open, smile, wide] = [max(0, p.mo), p.mc, max(0.2, p.mw / 24)];
  if (p.mouth === "w") { smile = max(0.6, smile); wide = max(1, wide); }
  if (p.mouth === "wavy") open = smile = 0;
  return new Float32Array([
    p.hx / 100, -p.hy / 100, p.rot * rad, clamp(p.yaw, -0.4, 0.4),
    -p.earL * rad, p.earR * rad, clamp(p.earDrop), 0,
    p.openL * lid, size, SHAPES[p.eyeL] ?? 0, 0,
    p.openR * lid, size, SHAPES[p.eyeR] ?? 0, 0,
    p.gx / 6, -p.gy / 6, either("star") ? max(2, p.sparkle) : p.sparkle, p.eyeSize,
    p.browOp, p.browAng / 28.65, (p.browY + p.browLY) / 0.7, (p.browY + p.browRY) / 0.7,
    open, smile, wide, p.tongue,
    p.blush, clamp(p.glow), clamp(p.paw), p.mx / 100,
    p.pawX / 100, p.pawY / 100, p.sx * (1 - 0.6 * p.sq), p.sy * (1 + p.sq),
    ...(RINGS[p.name] ?? RING), 1,
    ...colors(p.colors),
  ]);
}

function start() {
  const canvas = document.createElement("canvas");
  // Drawn by the processor it would take too long, and the flat bear is there for that.
  const gl = canvas.getContext("webgl2", { failIfMajorPerformanceCaveat: true, antialias: false });
  if (!gl) return;
  let place;
  const build = () => {
    const program = gl.createProgram();
    for (const [type, text] of [[gl.VERTEX_SHADER, CORNERS], [gl.FRAGMENT_SHADER, SHADER]]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, text); gl.compileShader(shader); gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      if (!gl.isContextLost()) {
        console.warn("Babybear stays flat:", ...gl.getAttachedShaders(program).map((s) => gl.getShaderInfoLog(s)));
      }
      return undefined;
    }
    gl.useProgram(program);
    return gl.getUniformLocation(program, "pose");
  };
  place = build();
  canvas.addEventListener("webglcontextlost", (event) => { event.preventDefault(); place = undefined; });
  canvas.addEventListener("webglcontextrestored", () => { place = build(); });
  return (pose, size) => {
    if (!place) return;
    if (canvas.width !== size) canvas.width = canvas.height = size;
    gl.viewport(0, 0, size, size);
    gl.uniform4fv(place, uniforms(pose));
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    return canvas;
  };
}

let render;
/** A canvas with the bear's head in `pose`, `size` pixels wide, or undefined if this
 *  browser cannot draw it. One for the whole page, so use it before the next call. */
export function clay(pose, size) {
  render ??= start() ?? (() => undefined);
  return render(pose, size);
}
