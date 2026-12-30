// The fur, prop, ground and shadow programs, after BearKit/Shaders.swift.
import { head, math, place, light, fragment, bearV, bearF } from "./bear-shaders.js";

// Fur is lit at the vertices of its light mesh: the light changes slowly there.
const furV = head + math + place + light + `
uniform float layers;
out vec3 vLocal, vSum, vAmb, vGloss, vSheen; out vec2 vUv, vFuruv; out float vK, vH, vMask, vOcc; flat out uvec4 vIds;
float ggx(vec3 n, vec3 v, vec3 l, float a) {
  vec3 h = normalize(v + l); float nh = clamp(dot(n, h), 0., 1.), nl = clamp(dot(n, l), 0., 1.), nv = max(dot(n, v), .05), a2 = a * a, d = nh * nh * (a2 - 1.) + 1., k = a * .5;
  return a2 / (3.1416 * d * d) * nl / (4. * (nl * (1. - k) + k) * (nv * (1. - k) + k));
}
void main() {
  Out b = place(float(gl_InstanceID + 1) / layers); gl_Position = b.pos;
  vLocal = b.local; vUv = b.uv; vFuruv = b.furuv; vK = b.k; vH = b.h; vMask = b.mask; vIds = b.ids;
  vec3 p = b.wp, n = b.n, v = normalize(cam.xyz - p); float nv = clamp(dot(n, v), 0., 1.), occ = ballAO(p, n, b.node) * b.ao; vSum = vGloss = vSheen = vec3(0); vOcc = occ;
  float key = keyShadow(p, n);
  for (int i = 0; i < 4; i++) {
    vec3 d = light[i].xyz - p; float r2 = dot(d, d); vec3 l = d / sqrt(r2); vec3 E = lcol[i].xyz * (light[i].w * clamp(-dot(l, laim[i].xyz), 0., 1.) / r2); float nl = dot(n, l), size = lcol[i].w / (2. * sqrt(r2));
    E *= i == 0 ? key : ballShade(p, l) * mix(.5, 1., occ);
    float dif = clamp((nl + .22) / 1.22, 0., 1.); vSum += E * dif * mix(dif, 1., .55) / 3.1416;
    vGloss += E * (.04 + .96 * pow(1. - clamp(dot(v, normalize(v + l)), 0., 1.), 5.)) * .25 * ggx(n, v, l, clamp(.49 + size * .5, 0., 1.));
    vSheen += E * surf.z * pow(1. - nv, 3.) * clamp(nl + .35, 0., 1.) * .22;
  }
  vAmb = mix(ground.xyz, sky.xyz, smoothstep(-.75, .75, n.z * .55 - n.y * .45));
  vec3 q = reflect(-v, n); vGloss += mix(ground.xyz, sky.xyz, smoothstep(-.4, .5, q.z * .6 - q.y * .4)) * (.04 + .96 * pow(1. - nv, 5.)) * occ * .0525;
}`;
const furF = head + math + light + fragment + `
in vec3 vLocal, vSum, vAmb, vGloss, vSheen; in vec2 vUv, vFuruv; in float vK, vH, vMask, vOcc; flat in uvec4 vIds;
float felt(vec3 p) { return noise3(p * 9.) * .45 + noise3(p * 23.) * .55; }
void main() {
  uint ra = vIds.y, rb = vIds.z, tex = vIds.w; float k = vK, m = vMask;
  vec4 t = texture(atlas, vUv);
  if (tex > 0u) { k = t.b; m *= t.a; }
  if (m < .05) discard;
  float tuft = 1.;
  if (eyeU.z > 0.) { // long fur gathers into locks: high in the middle, parted at the edges
    vec2 u = vFuruv * eyeU.z; u += .4 * sin(u.yx * 1.3 + 2.); vec2 g = floor(u); float d = 9.;
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) { vec2 o = g + vec2(x, y); d = min(d, length(u - o - .2 - .6 * hash2(o + 13.) - (hash2(o + 5.) - .5) * vH * .8)); }
    tuft = 1. - smoothstep(.1, .85, d); m *= .5 + .6 * tuft;
  }
  vec2 q = vFuruv * fur.y; q += .55 * sin(q.yx * .83) + .3 * sin(q.yx * 2.1 + 1.); vec2 c = floor(q), r = hash2(c);
  float fw = max(length(fwidth(q)) * .7, .02), len = (eyeU.z > 0. ? .75 + .25 * r.x : .55 + .45 * r.x) * m, a = vH / len, rad = .5 * (1. - .7 * a * a);
  vec2 lean = hash2(c + 71.) - .5; float d = length(q - c - .5 - (r - .5) * .75 - lean * vH * min(misc.z, 1.2) * .7), cov = a < 1. ? 1. - smoothstep(rad - fw, rad + fw, d) : 0.;
  float mean = eyeU.z > 0. ? smoothstep(1.05, .75, vH / m) : .62 * clamp(1. - vH / (.8 * m), 0., 1.); cov = mix(cov, mean, smoothstep(.55, 1.3, fw));
  if (cov < .15) discard;
  vec3 sc = furTint(mix(pal[ra].xyz, pal[rb].xyz, k), fur.z, ground.xyz, fur.x); sc *= mix(mix(.66, 1.1, vH) * (.5 + .22 * r.y + .85 * felt(vLocal)), 1., .55 * clamp(sc.g * 1.6, 0., 1.));
  if (eyeU.z > 0.) sc *= mix(.42, 1.12, tuft) * mix(1., .8, smoothstep(.12, .2, fur.x)) * (surf.x < .945 ? 1.3 : 1.);
  float tilt = 1. + (r.x + r.y - 1.) * .3; // strands lean a little into or out of the light
  color = vec4(tone(sc * (vSum * tilt + vAmb * pow(vec3(vOcc), 1. / (1. + 1.5 * sc))) + vGloss + vSheen * mix(sc, vec3(1), .15)) * cov, cov);
}`;
const propV = head + math + `
layout(location = 0) in vec3 aP; layout(location = 1) in vec4 aN; layout(location = 4) in uvec4 aR; layout(location = 5) in vec2 aF;
uniform mat4 pm; uniform mat3 pn;
out vec3 vWp, vN; out vec2 vF; flat out uint vRole;
void main() { vec4 w = pm * vec4(aP, 1); gl_Position = depth01(vp * w); vWp = w.xyz; vN = normalize(pn * (aN.xyz / 127.)); vF = aF; vRole = aR.x; }`;
const propF = head + math + light + fragment.replace("uniform vec4 pal[32];", "uniform vec4 pal[64];") + `
in vec3 vWp, vN; in vec2 vF; flat in uint vRole;
void main() {
  Skin s = Skin(pal[vRole].xyz, vF.y, .5, vF.y < .45 ? .3 : 0., 0., .06, vec3(0), .4);
  vec3 c = vF.x > .95 ? mix(s.c, vec3(1), .25) * vF.x : shade(s, vWp, normalize(vN), 1., 0u) + s.c * vF.x; color = vec4(tone(c), 1);
}`;
const shadowV = head + math + place + `void main() { gl_Position = depth01(lvp * vec4(place(0.).wp, 1)); }`;
const shadowF = `#version 300 es
precision highp float; void main() {}`;
const groundV = head + math + `uniform vec4 spot; out vec2 vU;
void main() { vec2 u = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.; vU = u; gl_Position = depth01(vp * vec4(spot.x + u.x * spot.z * 1.5, spot.y + u.y * spot.z, .002, 1)); }`;
const groundF = `#version 300 es
precision highp float; uniform vec4 spot; in vec2 vU; out vec4 color;
void main() { float d = clamp(1. - length(vU), 0., 1.); color = vec4(0, 0, 0, spot.w * d * d * (3. - 2. * d)); }`;

export const programs = { bear: [bearV, bearF], fur: [furV, furF], prop: [propV, propF], shadow: [shadowV, shadowF], ground: [groundV, groundF] };
