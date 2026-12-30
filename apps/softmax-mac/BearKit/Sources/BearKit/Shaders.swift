/// Compiled from source at runtime, so building the package needs no Metal toolchain.
let shaderSource = """
#include <metal_stdlib>
using namespace metal;

struct Vert { packed_float3 p; char4 n; ushort2 uv; uchar4 b; uchar4 r; half2 f; uchar4 fur; };
struct Arm { float4 rest, elbow, a, b; };          // rest.w = side, elbow.w = stretch, a and b = rotations
struct Frame {
    float4x4 vp, lvp;
    float4 cam;            // xyz
    float4 sky, ground;    // ambient from the front and above; light bounced off the floor and wall
    float4 light[4];       // position, strength
    float4 lcol[4];        // colour, size
    float4 laim[4];        // aim direction
    float4 balls[6];
    float4 morph[2];
    float4 eye;            // iris size, pupil size, tufts per unit, normal map on
    float4 fur;            // length, strands per unit, brightness, layers
    float4 surf;           // roughness, coat, sheen, softness
    float4 misc;           // pixels per unit, main colour luminance, comb, tuft
    uint4 mrange;          // first morphing vertex, count
    Arm arms[2];
};
struct Node { float4x4 m; float4 n[3]; };

static float3 qrot(float4 q, float3 v) { return v + 2 * cross(q.xyz, cross(q.xyz, v) + q.w * v); }
static float hash(float2 p) { p = fract(p * float2(.1031, .1030)); p += dot(p, p.yx + 33.33); return fract((p.x + p.y) * p.x); }
static float2 hash2(float2 p) { float3 a = fract(float3(p.xyx) * float3(.1031, .1030, .0973)); a += dot(a, a.yzx + 33.33); return fract((a.xx + a.yz) * a.zy); }
static float noise3(float3 p) {
    float3 i = floor(p), f = p - i; f = f * f * (3 - 2 * f);
    float2 o = i.xy + i.z * float2(37, 17);
    float a = mix(mix(hash(o), hash(o + float2(1, 0)), f.x), mix(hash(o + float2(0, 1)), hash(o + float2(1, 1)), f.x), f.y);
    o += float2(37, 17);
    float b = mix(mix(hash(o), hash(o + float2(1, 0)), f.x), mix(hash(o + float2(0, 1)), hash(o + float2(1, 1)), f.x), f.y);
    return mix(a, b, f.z);
}

struct Out {
    float4 pos [[position]];
    float3 wp, n, local;
    float2 uv, furuv;
    float ao, k, h, w, mask;
    uint ids [[flat]];     // material, role a, role b, texture mode
    uint node [[flat]];
};

static float3 turn(constant Frame &f, constant Node *nodes, uint node, float w, float3 n) {
    if (node >= 5 && node <= 8) {
        constant Arm &a = f.arms[node < 7 ? 0 : 1]; float s = a.elbow.w, k = 1 / sqrt(s);
        return normalize(qrot(normalize(mix(a.a, a.b, w)), n / float3(s, k, k)));
    }
    constant Node &d = nodes[node]; return normalize(d.n[0].xyz * n.x + d.n[1].xyz * n.y + d.n[2].xyz * n.z);
}
static Out place(uint vid, float h, const device Vert *V, constant Frame &f, constant Node *nodes, const device half4 *morph) {
    const device Vert &v = V[vid]; float3 p = float3(v.p), n = float3(v.n.xyz) / 127; Out o;
    if (vid >= f.mrange.x && vid < f.mrange.x + f.mrange.y) {
        const device half4 *d = morph + (vid - f.mrange.x) * 16;
        for (uint i = 0; i < 8; i++) { float w = f.morph[i / 4][i % 4]; if (abs(w) > .001) { p += w * float3(d[i * 2].xyz); n += w * float3(d[i * 2 + 1].xyz); } }
        n = normalize(n);
    }
    o.local = p; o.mask = float(v.fur.x) / 255; o.h = h;
    if (h > 0) { float l = f.fur.x * h * (v.fur.y == 5 ? .7 : 1.1); p += n * l * .9 + float3(0, -.12, -.5) * l * h * f.misc.z; }
    uint a = v.b.x; o.w = float(v.b.z) / 255; float3 wp;
    if (a >= 5 && a <= 8) { constant Arm &m = f.arms[a < 7 ? 0 : 1]; float s = m.elbow.w, k = 1 / sqrt(s); wp = m.elbow.xyz + qrot(normalize(mix(m.a, m.b, o.w)), (p - m.rest.xyz) * float3(s, k, k)); }
    else wp = (nodes[a].m * float4(p, 1)).xyz;
    o.wp = wp; o.n = turn(f, nodes, a, o.w, n); o.pos = f.vp * float4(wp, 1);
    o.uv = float2(v.uv) / 65535; o.furuv = float2(v.f); o.ao = float(v.n.w) / 127; o.k = float(v.r.z) / 255;
    o.ids = uint(v.b.w) | uint(v.r.x) << 8 | uint(v.r.y) << 16 | uint(v.r.w) << 24; o.node = a; return o;
}
vertex Out bearVertex(uint vid [[vertex_id]], const device Vert *V [[buffer(0)]], constant Frame &f [[buffer(1)]], constant Node *nodes [[buffer(2)]], const device half4 *morph [[buffer(3)]]) { return place(vid, 0, V, f, nodes, morph); }
vertex float4 shadowVertex(uint vid [[vertex_id]], const device Vert *V [[buffer(0)]], constant Frame &f [[buffer(1)]], constant Node *nodes [[buffer(2)]], const device half4 *morph [[buffer(3)]]) { return f.lvp * float4(place(vid, 0, V, f, nodes, morph).wp, 1); }
vertex Out propVertex(uint vid [[vertex_id]], const device Vert *V [[buffer(0)]], constant Frame &f [[buffer(1)]], constant Node &d [[buffer(2)]]) {
    const device Vert &v = V[vid]; Out o; float3 n = float3(v.n.xyz) / 127; float4 w = d.m * float4(float3(v.p), 1);
    o.pos = f.vp * w; o.wp = w.xyz; o.n = normalize(d.n[0].xyz * n.x + d.n[1].xyz * n.y + d.n[2].xyz * n.z); o.local = float3(v.p); o.uv = 0; o.furuv = float2(v.f); o.ao = 1; o.k = 0; o.h = 0; o.w = 0; o.mask = 0; o.ids = 12u | uint(v.r.x) << 8 | uint(v.r.x) << 16; o.node = 0; return o;
}

// ---------------------------------------------------------------- light
constexpr sampler shadowSampler(coord::normalized, filter::linear, address::clamp_to_edge, compare_func::less);
static float keyShadow(constant Frame &f, float3 p, float3 n, depth2d<float> map, int taps) {
    float4 q = f.lvp * float4(p + n * .035, 1); q /= q.w; float2 u = q.xy * float2(.5, -.5) + .5; float s = 0;
    const float2 o[12] = { {.45,.35}, {-.5,.45}, {.4,-.5}, {-.45,-.4}, {.3,.8}, {-.76,-.08}, {.82,.1}, {-.32,.82}, {.1,-.86}, {-.72,-.6}, {.86,-.46}, {.05,.05} };
    for (int i = 0; i < taps; i++) s += map.sample_compare(shadowSampler, u + o[i] * .024, q.z - .004, level(0));
    return s / taps;
}
static float ballShade(constant Frame &f, float3 p, float3 l) {   // soft shadow of the big round parts, for the lights without a map
    float s = 1;
    for (int i = 0; i < 2; i++) { float3 d = f.balls[i].xyz - p; float t = dot(d, l); if (t > .05) s *= smoothstep(f.balls[i].w * .7, f.balls[i].w * 1.25, length(d - l * t)); }
    return s;
}
static float ballAO(constant Frame &f, float3 p, float3 n, uint node) {
    float o = 0;
    for (int i = 0; i < 6; i++) {
        if ((i == 0 && (node >= 2 && node <= 4)) || (i == 0 && node >= 11) || (i == 1 && node == 1) || (i == 2 && (node == 5 || node == 6)) || (i == 3 && (node == 7 || node == 8)) || (i == 4 && node == 9) || (i == 5 && node == 10)) continue;
        float3 d = f.balls[i].xyz - p; float l = max(length(d), f.balls[i].w * .8), r = f.balls[i].w / l; o += clamp(dot(n, d) / l * .75 + .25, 0., 1.) * r * r;
    }
    return clamp(1 - o * .85, .15, 1.);
}
static float ggx(float3 n, float3 v, float3 l, float a) {
    float3 h = normalize(v + l); float nh = saturate(dot(n, h)), nl = saturate(dot(n, l)), nv = max(dot(n, v), .05), a2 = a * a, d = nh * nh * (a2 - 1) + 1, k = a * .5;
    return a2 / (3.1416 * d * d) * nl / (4 * (nl * (1 - k) + k) * (nv * (1 - k) + k));
}
struct Skin { float3 c; float rough, spec, coat, sheen, wrap; float3 bleed; float white = .4; };
static float3 shade(constant Frame &f, Skin s, float3 p, float3 n, float ao, uint node, depth2d<float> map, int taps = 12) {
    float3 v = normalize(f.cam.xyz - p), sum = 0, gloss = 0; float nv = saturate(dot(n, v)), occ = ballAO(f, p, n, node) * ao;
    for (int i = 0; i < 4; i++) {
        float3 d = f.light[i].xyz - p; float r2 = dot(d, d); float3 l = d / sqrt(r2); float face = saturate(-dot(l, f.laim[i].xyz));
        float3 E = f.lcol[i].xyz * (f.light[i].w * face / r2); float nl = dot(n, l);
        float sh = i == 0 ? keyShadow(f, p, n, map, taps) : ballShade(f, p, l) * mix(.5, 1., occ);
        float3 dif = saturate((nl + s.wrap + s.bleed) / (1 + s.wrap + s.bleed)); dif *= mix(dif, float3(1), .55);
        float size = f.lcol[i].w / (2 * sqrt(r2));
        sum += E * dif * sh / 3.1416;
        float fz = .04 + .96 * pow(1 - saturate(dot(v, normalize(v + l))), 5.);
        gloss += E * sh * fz * (s.spec * ggx(n, v, l, saturate(s.rough * s.rough + size * .5)) + s.coat * ggx(n, v, l, .015 + size * .45));
        gloss += E * sh * s.sheen * pow(1 - nv, 3.) * saturate(nl + .35) * .22 * mix(s.c, float3(1), s.white);
    }
    float up = n.z * .55 - n.y * .45; float3 amb = mix(f.ground.xyz, f.sky.xyz, smoothstep(-.75, .75, up));
    if (s.coat > .9) for (int i = 0; i < 2; i++) {   // shiny eyes show the lamps as soft-edged windows
        float3 q = reflect(-v, n), z = f.laim[i].xyz; float t = dot(f.light[i].xyz - p, z) / min(dot(q, z), -1e-3) ; if (dot(q, z) < 0) { float3 e = p + q * t - f.light[i].xyz; float3 a = normalize(cross(z, float3(0, 0, 1))), b = cross(a, z); float w = f.lcol[i].w * .5; float2 u = abs(float2(dot(e, a), dot(e, b))) / w; gloss += smoothstep(1.12, .92, max(u.x, u.y)) * min(f.light[i].w / (4 * w * w) * .05, .8); }
    }
    float3 r = reflect(-v, n); float3 env = mix(f.ground.xyz, f.sky.xyz, smoothstep(-.4, .5, r.z * .6 - r.y * .4)); float fr = .04 + .96 * pow(1 - nv, 5.);
    float3 multi = pow(float3(occ), 1 / (1 + 1.5 * s.c));   // bright colours bounce light into their own folds
    return s.c * (sum + amb * multi) + gloss + (s.coat > .9 ? f.ground.xyz * smoothstep(.1, -.7, r.z) * .075 + env * fr : env * fr * occ * (s.spec * (1 - s.rough) * .7 + s.coat * 1.4));
}
static float3 tone(float3 c) {   // Khronos PBR Neutral, then sRGB
    float x = min(c.r, min(c.g, c.b)), o = x < .08 ? x - 6.25 * x * x : .04; c -= o; float p = max(c.r, max(c.g, c.b));
    if (p > .76) { float d = 1 - .76, q = 1 - d * d / (p + d - .76); c *= q / p; float g = 1 - 1 / (.15 * (p - q) + 1); c = mix(c, float3(q), g); }
    c = saturate(c); return select(1.055 * pow(c, 1 / 2.4) - .055, c * 12.92, c <= .0031308);
}
// light that enters fur comes back deeper in colour and a little dimmer
static float3 furTint(float3 c, float gain, float3 room, float length) { float m = max(c.r, max(c.g, c.b)); c *= min(gain, .93 / max(m, 1e-3)); m = max(c.r, max(c.g, c.b)); if (length < .03) return c; return c * pow(max(c / max(m, 1e-3), 1e-3), .08 + .6 * pow(m, 6.)) * (mix(.52, 1.05, m * m) + 1.1 * exp(-m * 14)) * mix(float3(1), pow(room / max(room.r, max(room.g, room.b)), .4), m * m * c / max(m, 1e-3) * smoothstep(.16, .06, length)); }
static float felt(float3 p) { return noise3(p * 9) * .45 + noise3(p * 23) * .55; }
static float3 unocta(float2 e) { float3 n = float3(e, 1 - abs(e.x) - abs(e.y)); if (n.z < 0) n.xy = (1 - abs(n.yx)) * select(float2(-1), float2(1), n.xy >= 0); return normalize(float3(n.x, -n.z, n.y)); }
constexpr sampler atlasSampler(coord::normalized, filter::linear, mip_filter::linear, address::clamp_to_edge, lod_clamp(0, 2));

fragment float4 bearFragment(Out i [[stage_in]], constant Frame &f [[buffer(1)]], constant Node *nodes [[buffer(2)]], constant float4 *pal [[buffer(4)]], texture2d<float> atlas [[texture(0)]], depth2d<float> map [[texture(1)]]) {
    uint mat = i.ids & 255, ra = i.ids >> 8 & 255, rb = i.ids >> 16 & 255, tex = i.ids >> 24; float3 n = normalize(i.n); float k = i.k, ao = i.ao; Skin s; s.bleed = 0;
    if (tex > 0) {
        float4 t = atlas.sample(atlasSampler, i.uv); k = t.b;
        if (f.eye.w > 0) { float3 m = unocta(t.rg * 2 - 1); if (i.node >= 5 && i.node <= 8) { float2 c = normalize(i.local.yz - f.arms[i.node < 7 ? 0 : 1].rest.yz); m = float3(m.x, m.z * c.y - m.y * c.x, -m.y * c.y - m.z * c.x); } if (tex == 2) m.x = -m.x; n = turn(f, nodes, i.node, i.w, m); ao *= mix(.45, 1., t.a); }
    }
    s.c = mix(pal[ra].xyz, pal[rb].xyz, k); s.rough = .9; s.spec = .5; s.coat = 0; s.sheen = .3; s.wrap = .06;
    switch (mat) {
    case 0: case 1:
        s.rough = f.surf.x; s.coat = mat == 0 ? f.surf.y : f.surf.y; s.sheen = f.surf.z; s.bleed = f.surf.w * float3(1, .5, .4); s.wrap = .06;
        if (f.fur.x > 0 && i.mask > 0) { s.c = mix(s.c, furTint(s.c, f.fur.z, f.ground.xyz, f.fur.x) * .72, i.mask); s.wrap = .2; s.white = .1; }
        else if (f.surf.x > .8) { float q = noise3(i.local * 60) + .5 * noise3(i.local * 130); s.c *= .93 + .1 * q; }
        break;
    case 2: s.rough = .6; ao *= .55; s.sheen = 0; break;
    case 3: {
        float a = acos(clamp(-normalize(i.local).y, -1., 1.)), ri = f.eye.x, rp = f.eye.y, z = normalize(i.local).z;
        float3 ic = saturate(pal[ra + 32 - 32].xyz), w = pal[rb].xyz; ic = pal[uint(f.misc.w)].xyz * clamp(.55 - z * 1.1, .25, 1.6);
        float3 c = mix(float3(.0030, .0021, .0021), ic, smoothstep(rp - .12, rp + .1, a)); c *= 1 - .75 * smoothstep(ri - .1, ri - .02, a); s.c = mix(c, w, smoothstep(ri - .02, ri + .03, a));
        s.rough = .12; s.coat = 1; s.spec = .6; s.sheen = 0; break; }
    case 4: return float4(1);
    case 5: s.rough = f.surf.x < .4 ? .35 : .8; s.sheen = .15; break;
    case 6: s.rough = .8; s.sheen = .5; s.wrap = .35; s.c = s.c * 1.5 + .012; break;
    case 7: s.rough = f.surf.x < .4 ? .25 : .5; s.coat = .35; s.sheen = 0; break;
    case 8: s.rough = .4; s.sheen = 0; s.bleed = float3(.2, .06, .06); break;
    case 10: s.rough = .35; s.coat = .4; s.sheen = 0; break;
    case 11: s.rough = .8; s.sheen = .2; s.bleed = float3(.12, .05, .05); break;
    default: break;
    }
    return float4(tone(shade(f, s, i.wp, n, ao, i.node, map)), 1);
}
// Fur is lit at the vertices of its light mesh: the light changes slowly there, the strands give the detail.
struct FurOut { float4 pos [[position]]; float3 local, sum, amb, gloss, sheen; float2 uv, furuv; float k, h, mask, occ; uint ids [[flat]]; };
vertex FurOut furVertex(uint vid [[vertex_id]], uint iid [[instance_id]], const device Vert *V [[buffer(0)]], constant Frame &f [[buffer(1)]], constant Node *nodes [[buffer(2)]], const device half4 *morph [[buffer(3)]], depth2d<float> map [[texture(1)]]) {
    Out b = place(vid, (f.fur.w - float(iid)) / f.fur.w, V, f, nodes, morph);   // outermost layer first, so it hides the ones below
    FurOut o; o.pos = b.pos; o.local = b.local; o.uv = b.uv; o.furuv = b.furuv; o.k = b.k; o.h = b.h; o.mask = b.mask; o.ids = b.ids;
    float3 p = b.wp, n = b.n, v = normalize(f.cam.xyz - p); float nv = saturate(dot(n, v)), occ = ballAO(f, p, n, b.node) * b.ao; o.sum = 0; o.gloss = 0; o.sheen = 0; o.occ = occ;
    for (int i = 0; i < 4; i++) {
        float3 d = f.light[i].xyz - p; float r2 = dot(d, d); float3 l = d / sqrt(r2); float3 E = f.lcol[i].xyz * (f.light[i].w * saturate(-dot(l, f.laim[i].xyz)) / r2); float nl = dot(n, l), size = f.lcol[i].w / (2 * sqrt(r2));
        E *= i == 0 ? keyShadow(f, p, n, map, 12) : ballShade(f, p, l) * mix(.5, 1., occ);
        float dif = saturate((nl + .22) / 1.22); o.sum += E * dif * mix(dif, 1., .55) / 3.1416;
        o.gloss += E * (.04 + .96 * pow(1 - saturate(dot(v, normalize(v + l))), 5.)) * .25 * ggx(n, v, l, saturate(.49 + size * .5));
        o.sheen += E * f.surf.z * pow(1 - nv, 3.) * saturate(nl + .35) * .22;
    }
    o.amb = mix(f.ground.xyz, f.sky.xyz, smoothstep(-.75, .75, n.z * .55 - n.y * .45));
    float3 q = reflect(-v, n); o.gloss += mix(f.ground.xyz, f.sky.xyz, smoothstep(-.4, .5, q.z * .6 - q.y * .4)) * (.04 + .96 * pow(1 - nv, 5.)) * occ * .0525;
    return o;
}
fragment float4 furFragment(FurOut i [[stage_in]], constant Frame &f [[buffer(1)]], constant float4 *pal [[buffer(4)]], texture2d<float> atlas [[texture(0)]]) {
    uint ra = i.ids >> 8 & 255, rb = i.ids >> 16 & 255, tex = i.ids >> 24; float k = i.k, m = i.mask;
    if (tex > 0) { float4 t = atlas.sample(atlasSampler, i.uv); k = t.b; m *= t.a; }
    if (m < .05) discard_fragment();
    float tuft = 1;
    if (f.eye.z > 0) {   // long fur gathers into locks: high in the middle, parted at the edges
        float2 u = i.furuv * f.eye.z; u += .4 * sin(u.yx * 1.3 + 2); float2 g = floor(u); float d = 9;
        for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) { float2 o = g + float2(x, y); d = min(d, length(u - o - .2 - .6 * hash2(o + 13) - (hash2(o + 5) - .5) * i.h * .8)); }
        tuft = 1 - smoothstep(.1, .85, d); m *= .5 + .6 * tuft;
    }
    float2 q = i.furuv * f.fur.y; q += .55 * sin(q.yx * .83) + .3 * sin(q.yx * 2.1 + 1); float2 c = floor(q), r = hash2(c); float fw = max(length(fwidth(q)) * .7, .02), len = (f.eye.z > 0 ? .75 + .25 * r.x : .55 + .45 * r.x) * m, a = i.h / len, rad = .5 * (1 - .7 * a * a);
    float2 lean = hash2(c + 71) - .5; float d = length(q - c - .5 - (r - .5) * .75 - lean * i.h * min(f.misc.z, 1.2) * .7), cov = a < 1 ? 1 - smoothstep(rad - fw, rad + fw, d) : 0.;
    float mean = f.eye.z > 0 ? smoothstep(1.05, .75, i.h / m) : .62 * saturate(1 - i.h / (.8 * m)); cov = mix(cov, mean, smoothstep(.55, 1.3, fw));
    if (cov < .15) discard_fragment();
    Skin s; s.c = furTint(mix(pal[ra].xyz, pal[rb].xyz, k), f.fur.z, f.ground.xyz, f.fur.x); s.c *= mix(mix(.66, 1.1, i.h) * (.5 + .22 * r.y + .85 * felt(i.local)), 1., .55 * saturate(s.c.g * 1.6)); s.white = .15; if (f.eye.z > 0) s.c *= mix(.42, 1.12, tuft) * mix(1., .8, smoothstep(.12, .2, f.fur.x)) * (f.surf.x < .945 ? 1.3 : 1.);
    float tilt = 1 + (r.x + r.y - 1) * .3;   // strands lean a little into or out of the light
    return float4(tone(s.c * (i.sum * tilt + i.amb * pow(float3(i.occ), 1 / (1 + 1.5 * s.c))) + i.gloss + i.sheen * mix(s.c, float3(1), s.white)), cov);
}
fragment float4 propFragment(Out i [[stage_in]], constant Frame &f [[buffer(1)]], constant float4 *pal [[buffer(4)]], depth2d<float> map [[texture(1)]]) {
    Skin s; s.c = pal[i.ids >> 8 & 255].xyz; s.rough = i.furuv.y; s.spec = .5; s.coat = i.furuv.y < .45 ? .3 : 0; s.sheen = 0; s.wrap = .06; s.bleed = 0;
    float3 c = i.furuv.x > .95 ? mix(s.c, float3(1), .25) * i.furuv.x : shade(f, s, i.wp, normalize(i.n), 1, 0, map) + s.c * i.furuv.x; return float4(tone(c), 1);
}

// ---------------------------------------------------------------- the soft shadow under the bear, straight into alpha
struct Flat { float4 pos [[position]]; float2 u; };
vertex Flat groundVertex(uint vid [[vertex_id]], constant Frame &f [[buffer(1)]], constant float4 &g [[buffer(2)]]) {
    float2 u = float2(vid & 1, vid >> 1) * 2 - 1; Flat o; o.u = u; o.pos = f.vp * float4(g.x + u.x * g.z * 1.5, g.y + u.y * g.z, .002, 1); return o;
}
fragment float4 groundFragment(Flat i [[stage_in]], constant float4 &g [[buffer(2)]]) { float d = saturate(1 - length(i.u)); return float4(0, 0, 0, g.w * d * d * (3 - 2 * d)); }
"""
