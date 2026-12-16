// Bear face v2 "Clay": a raymarched SDF bear with the face painted on as 2D SDF decals.
// Metal port of the fragment shader in docs/plans/assets/2026-10-17-bear-face-v2/clay.js (keep them in step).
// ClayBearView compiles this file's text at runtime (BearClaySource.swift, regenerate with
// tools/face/gen_clay_source.py), so no Metal toolchain is needed at build time.
// Entry points:
//   bearClay          SwiftUI `[[stitchable]]` colorEffect (Rectangle().colorEffect(ShaderLibrary.bearClay(.boundingRect, ...)))
//   bearClayVertex /
//   bearClayFragment  plain render pipeline (full-screen triangle), used by the spike's GPU timing harness.
// Pose units follow clay.js: head xy = pose.hx/100, -pose.hy/100; gaze y = -pose.gy; eye shape ids open 0, happy 1,
// closed 2, laugh 3, x 4, heart 5. Coordinates are y up, uv 0...1 over the square.
#include <metal_stdlib>
using namespace metal;

struct ClayPose {
    float4 head;   // hx, hy, rot, yaw
    float4 ears;   // earL, earR, earDrop, sq (sq is folded into paw.zw)
    float4 eyeL;   // open, size, shape, -
    float4 eyeR;
    float4 gaze;   // gx, gy, sparkle, eyeSize
    float4 brow;   // op, brow, browL, browR
    float4 mouth;  // open, smile, wide, tongue
    float4 misc;   // blush, glow, paw, mouth x offset
    float4 paw;    // pawX, pawY, head scale x, head scale y (sx(1-0.6sq), sy(1+sq))
    float4 ring;   // rgb, -
};

namespace clay {

static float smin(float a, float b, float k) { float h = clamp(.5 + .5 * (b - a) / k, 0., 1.); return mix(b, a, h) - k * h * (1. - h); }
static float sdEll(float3 p, float3 r) { float k0 = length(p / r), k1 = length(p / (r * r)); return k0 * (k0 - 1.) / k1; }
static float2x2 rot(float a) { float c = cos(a), s = sin(a); return float2x2(float2(c, -s), float2(s, c)); }

static float3 toLocal(float3 p, thread const ClayPose& P) {
    p.xy -= P.head.xy; p.xy = rot(P.head.z) * p.xy; p.xz = rot(-P.head.w) * p.xz;
    p.x /= max(P.paw.z, .2); p.y /= max(P.paw.w, .2); return p;
}

static float ear(float3 p, float s, float a, float drop) {
    float3 q = p - float3(s * .78, .62 - drop * .14, .05);
    q.xy = rot(-(a * s + s * .15 + s * drop * .5)) * q.xy; q.y -= .06;
    float e = length(q) - .38; float dish = length(q - float3(0., 0., -.42)) - .33;
    return max(e, -dish);
}

// x: distance, y: material (0 fur, 1 muzzle, 2 nose, 3 inner ear, 4 paw)
static float2 map(float3 p, thread const ClayPose& P) {
    float3 q = toLocal(p, P);
    float drop = P.ears.z;
    float h = sdEll(q, float3(1.12, 1., .95)); float2 r = float2(h, 0.);
    float el = ear(q, -1., P.ears.x, drop), er = ear(q, 1., P.ears.y, drop); float e = min(el, er);
    float inner = min(length(q - float3(-.78, .62 - drop * .14, -.25)), length(q - float3(.78, .62 - drop * .14, -.25))) - .24;
    float body = smin(h, e, .08); r.x = body;
    float m = sdEll(q - float3(0., -.40, -.66), float3(.56, .40 + P.mouth.x * .06, .36));
    float fm = smin(body, m, .07); if (m < body + .02) r.y = 1.; r.x = fm;
    if (e < h && inner < .03 && q.z < -.05) r.y = 3.;
    float n = sdEll(q - float3(0., -.27, -1.02), float3(.15, .11, .10)); if (n < r.x) r = float2(n, 2.);
    if (P.misc.z > .01) {
        float pw = sdEll(q - float3(P.paw.x, -1.12 + .3 * P.misc.z - P.paw.y, -.75), float3(.32, .26, .26));
        if (pw < r.x) r = float2(pw, 4.);
    }
    return r;
}

static float3 normal(float3 p, thread const ClayPose& P) {
    float2 e = float2(.002, 0.);
    return normalize(float3(map(p + e.xyy, P).x - map(p - e.xyy, P).x,
                            map(p + e.yxy, P).x - map(p - e.yxy, P).x,
                            map(p + e.yyx, P).x - map(p - e.yyx, P).x));
}

static float sdSeg(float2 p, float2 a, float2 b) { float2 pa = p - a, ba = b - a; float h = clamp(dot(pa, ba) / dot(ba, ba), 0., 1.); return length(pa - ba * h); }
static float sdArc(float2 p, float2 c, float r, float a0, float a1) { float2 d = p - c; float a = atan2(d.y, d.x); a = clamp(a, a0, a1); return length(d - r * float2(cos(a), sin(a))); }
static float sdHeart(float2 p) {
    p.x = abs(p.x);
    if (p.y + p.x > 1.) return sqrt(dot(p - float2(.25, .75), p - float2(.25, .75))) - sqrt(2.) / 4.;
    float2 m = p - .5 * max(p.x + p.y, 0.);
    return sqrt(min(dot(p - float2(0., 1.), p - float2(0., 1.)), dot(m, m))) * sign(p.x - p.y);
}

static float4 eye(float2 f, float side, float3 E, thread const ClayPose& P) {
    float2 c = float2(side * .42, .06); float r = .15 * E.y; float2 d = f - c; float sh = E.z;
    float3 ink = float3(.12, .07, .05); const float aa = .008;
    float dist; float3 col = ink;
    if (sh == 1. || (sh == 0. && E.x < .12)) {
        dist = sh == 1. ? sdArc(d, float2(0., -.06), r, .35, 2.79) - .03 : sdArc(d, float2(0., .12), r * 1.3, -2.3, -.84) - .025;
    } else if (sh == 2.) {
        dist = sdArc(d, float2(0., .08), r, -2.6, -.54) - .025;
    } else if (sh == 3.) {
        float2 q = d; q.x *= -side;
        dist = min(sdSeg(q, float2(-.1, .09), float2(.08, 0.)), sdSeg(q, float2(-.1, -.09), float2(.08, 0.))) - .03;
    } else if (sh == 4.) {
        dist = min(sdSeg(d, float2(-.1, -.1), float2(.1, .1)), sdSeg(d, float2(-.1, .1), float2(.1, -.1))) - .03;
    } else if (sh == 5.) {
        dist = sdHeart(float2(d.x, d.y + .15) / .2) * .2; col = float3(1., .25, .5);
        float hl = length((d - float2(-.06, .05)) * float2(1., 1.4)) - .03; float a = 1. - smoothstep(-aa, aa, dist);
        col = mix(col, float3(1.), (1. - smoothstep(-aa, aa, hl)) * .8); return float4(col, a);
    } else {
        float ry = r * 1.12 * clamp(E.x, 0., 1.); dist = length(d / float2(r, max(ry, .001))) - 1.; dist *= min(r, ry);
        float2 g = P.gaze.xy * .05; float iris = length(d - g - float2(0., -ry * .3)) / (r * .75);
        col = mix(float3(.42, .22, .12), ink, smoothstep(.3, 1., iris));
        if (E.x > .35) {
            float h1 = length((d - g - float2(-r * .35, ry * .4)) * float2(1., 1.2)) - r * .3 * min(1.3, P.gaze.z * .8);
            float h2 = length(d - g - float2(r * .38, -ry * .32)) - r * .13;
            col = mix(col, float3(1.), 1. - smoothstep(-aa, aa, min(h1, h2)));
        }
    }
    return float4(col, 1. - smoothstep(-aa, aa, dist));
}

static float4 face(float2 f, thread const ClayPose& P) {
    float b = min(length((f - float2(-.7, -.28)) / float2(1., .66)), length((f - float2(.7, -.28)) / float2(1., .66)));
    float4 o = float4(1., .43, .63, P.misc.x * .6 * (1. - smoothstep(0., .22, b)));
    float4 e = eye(f, -1., P.eyeL.xyz, P); o = mix(o, e, e.a);
    e = eye(f, 1., P.eyeR.xyz, P); o = mix(o, e, e.a); o.a = max(o.a, 0.);
    if (P.brow.x > 0.) {
        for (int i = 0; i < 2; i++) {
            float s = i == 0 ? -1. : 1.;
            float2 c = float2(s * .42, .34 * P.gaze.w - (i == 0 ? P.brow.z : P.brow.w) * .007);
            float2 q = rot(s * P.brow.y * .5) * (f - c);
            float d = sdArc(q, float2(0., -.18), .2, 1.0, 2.14) - .025;
            float4 bc = float4(.37, .23, .13, P.brow.x * (1. - smoothstep(-.008, .008, d))); o = mix(o, bc, bc.a);
        }
    }
    float w = .17 * P.mouth.z, mo = P.mouth.x, sm = P.mouth.y; float2 m = f - float2(P.misc.w, -.48);
    if (mo < .06) {
        float d;
        if (sm > .2 && P.mouth.z > .8) d = min(sdArc(m, float2(-w * .5, .05 + .03 * sm), w * .5, -3.1, 0.), sdArc(m, float2(w * .5, .05 + .03 * sm), w * .5, -3.1, 0.)) - .018;
        else d = sdArc(m, float2(0., .25 * sign(sm + .001)), .25, sm > 0. ? -2.1 : 1.04, sm > 0. ? -1.04 : 2.1) - .018;
        float4 mc = float4(.23, .13, .08, 1. - smoothstep(-.008, .008, d)); o = mix(o, mc, mc.a);
    } else {
        float h = .06 + .26 * mo; float2 q = m - float2(0., -h * .5 + .02);
        float d = length(q / float2(w, h * .5)) - 1.; d *= min(w, h * .5);
        float3 c = mix(float3(.48, .18, .16), float3(1., .54, .6), smoothstep(-.2, .6, -(q.y + h * .15) / h) * step(.15, mo + P.mouth.w));
        float4 mc = float4(c, 1. - smoothstep(-.008, .008, d)); o = mix(o, mc, mc.a);
    }
    return o;
}

// uv: 0...1 over the square, y up. Returns premultiplied colour (alpha 0 off the bear).
static half4 shade(float2 uv, thread const ClayPose& P) {
    float2 s = float2(uv.x * 3.6 - 1.8, uv.y * 3.6 - 1.8 + .12);
    if (length(s - P.head.xy) > 1.7 * max(max(P.paw.z, P.paw.w), 1.)) return half4(0);
    float3 ro = float3(s, -4.), rd = float3(0., 0., 1.); float t = 0.; float2 h = 0; bool hit = false;
    for (int i = 0; i < 72; i++) { h = map(ro + rd * t, P); if (h.x < .0015) { hit = true; break; } t += h.x * .85; if (t > 8.) break; }
    if (!hit) return half4(0);
    float3 p = ro + rd * t, n = normal(p, P), q = toLocal(p, P);
    float3 alb = float3(.70, .46, .28);
    if (h.y == 1.) alb = float3(.96, .86, .70); else if (h.y == 2.) alb = float3(.20, .12, .08);
    else if (h.y == 3.) alb = float3(.96, .66, .60); else if (h.y == 4.) alb = float3(.70, .46, .27);
    float3 L = normalize(float3(-.55, .7, -.6)); float dif = dot(n, L) * .5 + .5; dif = dif * dif;
    float ao = 0.; for (int i = 1; i < 2; i++) { float d = .08 * float(i); ao += (d - map(p + n * d, P).x); } ao = clamp(1. - ao * 3., 0., 1.);
    float fres = pow(1. - max(0., -n.z), 3.);
    float3 col = alb * (.30 + .95 * dif) * mix(.6, 1., ao);
    col += alb * float3(1., .35, .25) * .18 * (1. - dif);
    col += P.ring.rgb * fres * .28;
    col += float3(1., .88, .55) * P.misc.y * .5 * max(0., dot(n, normalize(float3(-1., 1., -.4))));
    float spec = pow(max(0., dot(reflect(-L, n), float3(0., 0., -1.))), 24.); col += spec * (h.y == 2. ? .9 : .12);
    if (q.z < -.35 && h.y != 2. && h.y != 3.) {
        float4 d = face(q.xy, P); float sh = mix(.7, 1.08, dif); float3 dc = d.rgb * sh;
        if (length(d.rgb - float3(1.)) < .05) dc = float3(1.);
        col = mix(col, dc, d.a);
    }
    return half4(half3(col), 1);
}

} // namespace clay

#if __has_include(<SwiftUI/SwiftUI_Metal.h>)
#include <SwiftUI/SwiftUI_Metal.h>
[[ stitchable ]] half4 bearClay(float2 position, half4 color, float4 bounds,
                                float4 head, float4 ears, float4 eyeL, float4 eyeR, float4 gaze,
                                float4 brow, float4 mouth, float4 misc, float4 paw, float4 ring) {
    ClayPose P = { head, ears, eyeL, eyeR, gaze, brow, mouth, misc, paw, ring };
    float side = min(bounds.z, bounds.w);
    float2 o = bounds.xy + (bounds.zw - side) * .5;
    float2 uv = float2((position.x - o.x) / side, 1. - (position.y - o.y) / side);
    if (any(uv < 0.) || any(uv > 1.)) return half4(0);
    return clay::shade(uv, P);
}
#endif

struct ClayVOut { float4 position [[position]]; float2 uv; };

vertex ClayVOut bearClayVertex(uint vid [[vertex_id]]) {
    float2 c = float2((vid << 1) & 2, vid & 2);
    ClayVOut o; o.position = float4(c * 2. - 1., 0., 1.); o.uv = c; return o;
}

fragment half4 bearClayFragment(ClayVOut in [[stage_in]], constant ClayPose& P [[buffer(0)]]) {
    ClayPose local = P;
    return clay::shade(in.uv, local);
}