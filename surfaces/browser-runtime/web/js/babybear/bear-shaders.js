// BearKit/Shaders.swift in GLSL ES 3.00. Differences from Metal: depth runs -1...1, the
// shadow map is not flipped, and fur blends inner layer first (WebGL has no alpha-to-one).
const head = `#version 300 es
precision highp float; precision highp int; precision highp sampler2DShadow;
uniform mat4 vp, lvp;
uniform vec4 cam, sky, ground, light[4], lcol[4], laim[4], balls[6], morphW[2], eyeU, fur, surf, misc, arms[8];
uniform ivec2 mrange;
struct Node { mat4 m; vec4 n[3]; };
layout(std140) uniform Nodes { Node nodes[37]; };
`;
const math = `
vec3 qrot(vec4 q, vec3 v) { return v + 2. * cross(q.xyz, cross(q.xyz, v) + q.w * v); }
float hash(vec2 p) { p = fract(p * vec2(.1031, .1030)); p += dot(p, p.yx + 33.33); return fract((p.x + p.y) * p.x); }
vec2 hash2(vec2 p) { vec3 a = fract(p.xyx * vec3(.1031, .1030, .0973)); a += dot(a, a.yzx + 33.33); return fract((a.xx + a.yz) * a.zy); }
float noise3(vec3 p) {
  vec3 i = floor(p), f = p - i; f = f * f * (3. - 2. * f);
  vec2 o = i.xy + i.z * vec2(37, 17);
  float a = mix(mix(hash(o), hash(o + vec2(1, 0)), f.x), mix(hash(o + vec2(0, 1)), hash(o + vec2(1, 1)), f.x), f.y);
  o += vec2(37, 17);
  float b = mix(mix(hash(o), hash(o + vec2(1, 0)), f.x), mix(hash(o + vec2(0, 1)), hash(o + vec2(1, 1)), f.x), f.y);
  return mix(a, b, f.z);
}
vec3 turn(uint node, float w, vec3 n) {
  if (node >= 5u && node <= 8u) {
    int a = node < 7u ? 0 : 4; float s = arms[a + 1].w, k = 1. / sqrt(s);
    return normalize(qrot(normalize(mix(arms[a + 2], arms[a + 3], w)), n / vec3(s, k, k)));
  }
  return normalize(nodes[node].n[0].xyz * n.x + nodes[node].n[1].xyz * n.y + nodes[node].n[2].xyz * n.z);
}
vec4 depth01(vec4 p) { p.z = 2. * p.z - p.w; return p; }
`;
// Vertex inputs and the skinning shared by the body, its fur and the shadow.
const place = `
layout(location = 0) in vec3 aP; layout(location = 1) in vec4 aN; layout(location = 2) in vec2 aUv;
layout(location = 3) in uvec4 aB; layout(location = 4) in uvec4 aR; layout(location = 5) in vec2 aF; layout(location = 6) in vec4 aFur;
uniform highp sampler2D morphs;
struct Out { vec3 wp, n, local; vec2 uv, furuv; float ao, k, h, w, mask; uvec4 ids; uint node; vec4 pos; };
Out place(float h) {
  vec3 p = aP, n = aN.xyz / 127.; Out o;
  int m = gl_VertexID - mrange.x;
  if (m >= 0 && m < mrange.y) {
    for (int i = 0; i < 8; i++) {
      float w = morphW[i / 4][i % 4]; if (abs(w) <= .001) continue;
      int at = m * 16 + i * 2;
      p += w * texelFetch(morphs, ivec2(at % 1024, at / 1024), 0).xyz; n += w * texelFetch(morphs, ivec2((at + 1) % 1024, (at + 1) / 1024), 0).xyz;
    }
    n = normalize(n);
  }
  o.local = p; o.mask = aFur.x / 255.; o.h = h;
  if (h > 0.) { float l = fur.x * h * (aFur.y == 5. ? .7 : 1.1); p += n * l * .9 + vec3(0, -.12, -.5) * l * h * misc.z; }
  uint a = aB.x; o.w = float(aB.z) / 255.; vec3 wp;
  if (a >= 5u && a <= 8u) {
    int j = a < 7u ? 0 : 4; float s = arms[j + 1].w, k = 1. / sqrt(s);
    wp = arms[j + 1].xyz + qrot(normalize(mix(arms[j + 2], arms[j + 3], o.w)), (p - arms[j].xyz) * vec3(s, k, k));
  } else wp = (nodes[a].m * vec4(p, 1)).xyz;
  o.wp = wp; o.n = turn(a, o.w, n); o.pos = depth01(vp * vec4(wp, 1));
  o.uv = aUv / 65535.; o.furuv = aF; o.ao = aN.w / 127.; o.k = float(aR.z) / 255.;
  o.ids = uvec4(aB.w, aR.x, aR.y, aR.w); o.node = a; return o;
}
`;
const light = `
uniform sampler2DShadow map;
float keyShadow(vec3 p, vec3 n) {
  vec4 q = lvp * vec4(p + n * .035, 1); q /= q.w; vec2 u = q.xy * .5 + .5; float s = 0.;
  const vec2 o[8] = vec2[](vec2(.45,.35), vec2(-.5,.45), vec2(.4,-.5), vec2(-.45,-.4), vec2(.3,.8), vec2(-.76,-.08), vec2(.82,.1), vec2(.1,-.86));
  for (int i = 0; i < 8; i++) s += textureLod(map, vec3(u + o[i] * .024, q.z - .004), 0.);
  return s / 8.;
}
float ballShade(vec3 p, vec3 l) { // soft shadow of the big round parts, for the lights without a map
  float s = 1.;
  for (int i = 0; i < 2; i++) { vec3 d = balls[i].xyz - p; float t = dot(d, l); if (t > .05) s *= smoothstep(balls[i].w * .7, balls[i].w * 1.25, length(d - l * t)); }
  return s;
}
float ballAO(vec3 p, vec3 n, uint node) {
  float o = 0.;
  for (int i = 0; i < 6; i++) {
    if ((i == 0 && node >= 2u && node <= 4u) || (i == 0 && node >= 11u) || (i == 1 && node == 1u) || (i == 2 && (node == 5u || node == 6u)) || (i == 3 && (node == 7u || node == 8u)) || (i == 4 && node == 9u) || (i == 5 && node == 10u)) continue;
    vec3 d = balls[i].xyz - p; float l = max(length(d), balls[i].w * .8), r = balls[i].w / l; o += clamp(dot(n, d) / l * .75 + .25, 0., 1.) * r * r;
  }
  return clamp(1. - o * .85, .15, 1.);
}
// light that enters fur comes back deeper in colour and a little dimmer
vec3 furTint(vec3 c, float gain, vec3 room, float len) {
  float m = max(c.r, max(c.g, c.b)); c *= min(gain, .93 / max(m, 1e-3)); m = max(c.r, max(c.g, c.b)); if (len < .03) return c;
  return c * pow(max(c / max(m, 1e-3), 1e-3), vec3(.08 + .6 * pow(m, 6.))) * (mix(.52, 1.05, m * m) + 1.1 * exp(-m * 14.)) * mix(vec3(1), pow(room / max(room.r, max(room.g, room.b)), vec3(.4)), m * m * c / max(m, 1e-3) * smoothstep(.16, .06, len));
}
`;
const fragment = `
uniform vec4 pal[32];
uniform sampler2D atlas;
out vec4 color;
float ggx(vec3 n, vec3 v, vec3 l, float a) {
  vec3 h = normalize(v + l); float nh = clamp(dot(n, h), 0., 1.), nl = clamp(dot(n, l), 0., 1.), nv = max(dot(n, v), .05), a2 = a * a, d = nh * nh * (a2 - 1.) + 1., k = a * .5;
  return a2 / (3.1416 * d * d) * nl / (4. * (nl * (1. - k) + k) * (nv * (1. - k) + k));
}
struct Skin { vec3 c; float rough, spec, coat, sheen, wrap; vec3 bleed; float white; };
vec3 shade(Skin s, vec3 p, vec3 n, float ao, uint node) {
  vec3 v = normalize(cam.xyz - p), sum = vec3(0), gloss = vec3(0); float nv = clamp(dot(n, v), 0., 1.), occ = ballAO(p, n, node) * ao;
  for (int i = 0; i < 4; i++) {
    vec3 d = light[i].xyz - p; float r2 = dot(d, d); vec3 l = d / sqrt(r2); float face = clamp(-dot(l, laim[i].xyz), 0., 1.);
    vec3 E = lcol[i].xyz * (light[i].w * face / r2); float nl = dot(n, l);
    float sh = i == 0 ? keyShadow(p, n) : ballShade(p, l) * mix(.5, 1., occ);
    vec3 dif = clamp((nl + s.wrap + s.bleed) / (1. + s.wrap + s.bleed), 0., 1.); dif *= mix(dif, vec3(1), .55);
    float size = lcol[i].w / (2. * sqrt(r2));
    sum += E * dif * sh / 3.1416;
    float fz = .04 + .96 * pow(1. - clamp(dot(v, normalize(v + l)), 0., 1.), 5.);
    gloss += E * sh * fz * (s.spec * ggx(n, v, l, clamp(s.rough * s.rough + size * .5, 0., 1.)) + s.coat * ggx(n, v, l, .015 + size * .45));
    gloss += E * sh * s.sheen * pow(1. - nv, 3.) * clamp(nl + .35, 0., 1.) * .22 * mix(s.c, vec3(1), s.white);
  }
  float up = n.z * .55 - n.y * .45; vec3 amb = mix(ground.xyz, sky.xyz, smoothstep(-.75, .75, up));
  if (s.coat > .9) for (int i = 0; i < 2; i++) { // shiny eyes show the lamps as soft-edged windows
    vec3 q = reflect(-v, n), z = laim[i].xyz; float t = dot(light[i].xyz - p, z) / min(dot(q, z), -1e-3);
    if (dot(q, z) < 0.) { vec3 e = p + q * t - light[i].xyz; vec3 a = normalize(cross(z, vec3(0, 0, 1))), b = cross(a, z); float w = lcol[i].w * .5; vec2 u = abs(vec2(dot(e, a), dot(e, b))) / w; gloss += smoothstep(1.12, .92, max(u.x, u.y)) * min(light[i].w / (4. * w * w) * .05, .8); }
  }
  vec3 r = reflect(-v, n); vec3 env = mix(ground.xyz, sky.xyz, smoothstep(-.4, .5, r.z * .6 - r.y * .4)); float fr = .04 + .96 * pow(1. - nv, 5.);
  vec3 multi = pow(vec3(occ), 1. / (1. + 1.5 * s.c)); // bright colours bounce light into their own folds
  return s.c * (sum + amb * multi) + gloss + (s.coat > .9 ? ground.xyz * smoothstep(.1, -.7, r.z) * .075 + env * fr : env * fr * occ * (s.spec * (1. - s.rough) * .7 + s.coat * 1.4));
}
vec3 tone(vec3 c) { // Khronos PBR Neutral, then sRGB
  float x = min(c.r, min(c.g, c.b)), o = x < .08 ? x - 6.25 * x * x : .04; c -= o; float p = max(c.r, max(c.g, c.b));
  if (p > .76) { float d = 1. - .76, q = 1. - d * d / (p + d - .76); c *= q / p; float g = 1. - 1. / (.15 * (p - q) + 1.); c = mix(c, vec3(q), g); }
  c = clamp(c, 0., 1.); return mix(1.055 * pow(c, vec3(1. / 2.4)) - .055, c * 12.92, vec3(lessThanEqual(c, vec3(.0031308))));
}
`;

const bearV = head + math + place + `
out vec3 vWp, vN, vLocal; out vec2 vUv; out float vAo, vK, vW; flat out uvec4 vIds; flat out uint vNode; out float vMask;
void main() { Out o = place(0.); vWp = o.wp; vN = o.n; vLocal = o.local; vUv = o.uv; vAo = o.ao; vK = o.k; vW = o.w; vIds = o.ids; vNode = o.node; vMask = o.mask; gl_Position = o.pos; }`;
const bearF = head + math + light + fragment + `
in vec3 vWp, vN, vLocal; in vec2 vUv; in float vAo, vK, vW, vMask; flat in uvec4 vIds; flat in uint vNode;
vec3 unocta(vec2 e) { vec3 n = vec3(e, 1. - abs(e.x) - abs(e.y)); if (n.z < 0.) n.xy = (1. - abs(n.yx)) * mix(vec2(-1), vec2(1), vec2(greaterThanEqual(n.xy, vec2(0)))); return normalize(vec3(n.x, -n.z, n.y)); }
void main() {
  uint mat = vIds.x, ra = vIds.y, rb = vIds.z, tex = vIds.w; vec3 n = normalize(vN); float k = vK, ao = vAo; Skin s; s.bleed = vec3(0); s.white = .4;
  vec4 t = texture(atlas, vUv);
  if (tex > 0u) {
    k = t.b;
    if (eyeU.w > 0.) {
      vec3 m = unocta(t.rg * 2. - 1.);
      if (vNode >= 5u && vNode <= 8u) { vec2 c = normalize(vLocal.yz - arms[vNode < 7u ? 0 : 4].yz); m = vec3(m.x, m.z * c.y - m.y * c.x, -m.y * c.y - m.z * c.x); }
      if (tex == 2u) m.x = -m.x;
      n = turn(vNode, vW, m); ao *= mix(.45, 1., t.a);
    }
  }
  s.c = mix(pal[ra].xyz, pal[rb].xyz, k); s.rough = .9; s.spec = .5; s.coat = 0.; s.sheen = .3; s.wrap = .06;
  switch (int(mat)) {
    case 0: case 1:
      s.rough = surf.x; s.coat = surf.y; s.sheen = surf.z; s.bleed = surf.w * vec3(1, .5, .4);
      if (fur.x > 0. && vMask > 0.) { s.c = mix(s.c, furTint(s.c, fur.z, ground.xyz, fur.x) * .72, vMask); s.wrap = .2; s.white = .1; }
      else if (surf.x > .8) { float q = noise3(vLocal * 60.) + .5 * noise3(vLocal * 130.); s.c *= .93 + .1 * q; }
      break;
    case 2: s.rough = .6; ao *= .55; s.sheen = 0.; break;
    case 3: {
      float a = acos(clamp(-normalize(vLocal).y, -1., 1.)), ri = eyeU.x, rp = eyeU.y, z = normalize(vLocal).z;
      vec3 w = pal[rb].xyz, ic = pal[int(misc.w)].xyz * clamp(.55 - z * 1.1, .25, 1.6);
      vec3 c = mix(vec3(.0030, .0021, .0021), ic, smoothstep(rp - .12, rp + .1, a)); c *= 1. - .75 * smoothstep(ri - .1, ri - .02, a); s.c = mix(c, w, smoothstep(ri - .02, ri + .03, a));
      s.rough = .12; s.coat = 1.; s.spec = .6; s.sheen = 0.; break; }
    case 4: color = vec4(1); return;
    case 5: s.rough = surf.x < .4 ? .35 : .8; s.sheen = .15; break;
    case 6: s.rough = .8; s.sheen = .5; s.wrap = .35; s.c = s.c * 1.5 + .012; break;
    case 7: s.rough = surf.x < .4 ? .25 : .5; s.coat = .35; s.sheen = 0.; break;
    case 8: s.rough = .4; s.sheen = 0.; s.bleed = vec3(.2, .06, .06); break;
    case 10: s.rough = .35; s.coat = .4; s.sheen = 0.; break;
    case 11: s.rough = .8; s.sheen = .2; s.bleed = vec3(.12, .05, .05); break;
  }
  color = vec4(tone(shade(s, vWp, n, ao, vNode)), 1);
}`;

export { head, math, place, light, fragment, bearV, bearF };
