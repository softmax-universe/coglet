// BearKit/Palette.swift: a color scheme maps roles to colors, never to a bear.
export const rgb = h => { const v = parseInt(h.slice(1), 16) || 0; return [v >> 16 & 255, v >> 8 & 255, v & 255]; };
export const linear = c => c.map(x => { x /= 255; return x <= 0.04045 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4); });
const lum = c => (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) / 255;
const mix = (a, b, k) => a.map((v, i) => v * (1 - k) + b[i] * k);

/** `bear` is the model's header, `scheme` an entry of schemes.json or undefined. */
export function palette(bear, scheme) {
  let ri = bear.eye.ri, rp = bear.eye.rp;
  let p = Object.fromEntries(Object.entries(bear.palette).map(([k, v]) => [k, rgb(v)]));
  if (scheme?.colors) {
    const q = Object.fromEntries(Object.entries(scheme.colors).map(([k, v]) => [k, rgb(v)]));
    for (const k of ["ear", "arm", "foot"]) q[k] ??= q.main;
    q.white ??= [255, 255, 255]; q.tongue ??= rgb("#e8808a");
    const u = q[bear.underEye] ?? q.main, dark = lum(u) < 0.42;
    q.lid = dark ? mix(u, [255, 255, 255], 0.03) : mix(u, [0, 0, 0], 0.06);
    q.lash = dark ? mix(u, q.light, 0.8) : mix(q.nose, [0, 0, 0], 0.3);
    if (dark) { ri = Math.min(ri, 1.06); rp = Math.min(rp, 0.74); }
    p = q;
  }
  const bg = p.bg ?? [200, 200, 200];
  return { colors: bear.roles.map(r => linear(p[r] ?? [255, 0, 255])), ri, rp, mono: scheme?.mono ?? false, background: linear(bg), mainLum: lum(p.main) };
}
export const propColor = (h, mono) => { const c = rgb(h); return linear(mono ? [lum(c) * 255, lum(c) * 255, lum(c) * 255] : c); };
