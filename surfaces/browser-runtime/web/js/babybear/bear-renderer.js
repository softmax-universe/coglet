// BearKit/Renderer.swift on WebGL2. One renderer holds one bear's GPU memory at a time.
import { programs } from "./bear-shaders-fur.js";
import { pose, add, sub, mul, unit, cross, mm } from "./bear-rig.js";
import { palette, propColor, linear, rgb } from "./bear-palette.js";

const SHADOW = 512, STRIDE = 36, { max, min, ceil, sqrt, hypot, pow, asin, tan, PI } = Math;
// Roughness, coat, sheen and light bleed for each cloth.
const SURFACE = { clay: [0.52, 0, 0, 0.1], vinyl: [0.3, 0.8, 0, 0.06], mochi: [0.48, 0, 0.25, 0.22], knit: [0.9, 0, 0.4, 0],
  cord: [0.85, 0, 0.6, 0], flock: [1, 0, 0.8, 0], boucle: [0.94, 0, 0.3, 0], felt: [0.95, 0, 0.5, 0] };
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
function lookAt(e, at) {
  const f = unit(sub(at, e)), s = unit(cross(f, [0, 0, 1])), u = cross(s, f);
  return [s[0], u[0], -f[0], 0, s[1], u[1], -f[1], 0, s[2], u[2], -f[2], 0, -dot(s, e), -dot(u, e), dot(f, e), 1];
}

function compile(gl, [vs, fs]) {
  const p = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]]) {
    const s = gl.createShader(type); gl.shaderSource(s, source); gl.compileShader(s); gl.attachShader(p, s);
  }
  gl.linkProgram(p);
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(`Bear shader: ${gl.getProgramInfoLog(p)} ${gl.getAttachedShaders(p)?.map(s => gl.getShaderInfoLog(s))}`);
  const names = new Map();
  const at = n => names.has(n) ? names.get(n) : names.set(n, gl.getUniformLocation(p, n)).get(n);
  const block = gl.getUniformBlockIndex(p, "Nodes");
  if (block !== gl.INVALID_INDEX) gl.uniformBlockBinding(p, block, 0);
  gl.useProgram(p);
  gl.uniform1i(at("atlas"), 0); gl.uniform1i(at("map"), 1); gl.uniform1i(at("morphs"), 2);
  return { p, at };
}

function mesh(gl, vertices, indices) {
  const vao = gl.createVertexArray(), v = gl.createBuffer(), i = gl.createBuffer();
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, v); gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, i); gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
  const attr = (n, size, type, offset) => { gl.enableVertexAttribArray(n); gl.vertexAttribPointer(n, size, type, false, STRIDE, offset); };
  const ints = (n, offset) => { gl.enableVertexAttribArray(n); gl.vertexAttribIPointer(n, 4, gl.UNSIGNED_BYTE, STRIDE, offset); };
  attr(0, 3, gl.FLOAT, 0); attr(1, 4, gl.BYTE, 12); attr(2, 2, gl.UNSIGNED_SHORT, 16); ints(3, 20); ints(4, 24);
  attr(5, 2, gl.HALF_FLOAT, 28); attr(6, 4, gl.UNSIGNED_BYTE, 32);
  gl.bindVertexArray(null);
  return { vao, free() { gl.deleteVertexArray(vao); gl.deleteBuffer(v); gl.deleteBuffer(i); } };
}

function texture(gl, unitNumber, filter) {
  const t = gl.createTexture(); gl.activeTexture(gl.TEXTURE0 + unitNumber); gl.bindTexture(gl.TEXTURE_2D, t);
  for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, filter], [gl.TEXTURE_MAG_FILTER, filter === gl.NEAREST ? gl.NEAREST : gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
  return t;
}

export class BearRenderer {
  /** Most fur layers to draw. Fewer are used at small sizes. */
  maxShells = 14;
  #gl; #programs; #props; #nodes; #shadow; #frame; #bear; #nodeData = new Float32Array(37 * 28);
  /** `props` is `{ h, vertices, indices }` of props.bear. Throws without WebGL2. */
  constructor(canvas, props) {
    const gl = canvas.getContext("webgl2", { alpha: true, antialias: true, premultipliedAlpha: true });
    if (!gl || gl.isContextLost()) throw Error("No WebGL2");
    this.canvas = canvas; this.#gl = gl;
    this.#programs = Object.fromEntries(Object.entries(programs).map(([k, v]) => [k, compile(gl, v)]));
    this.#props = { h: props.h, ...mesh(gl, props.vertices, props.indices) };
    this.#nodes = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.#nodes); gl.bufferData(gl.UNIFORM_BUFFER, this.#nodeData.byteLength, gl.DYNAMIC_DRAW);
    this.#shadow = texture(gl, 1, gl.LINEAR);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT24, SHADOW, SHADOW);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_FUNC, gl.LESS);
    this.#frame = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, this.#frame);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, this.#shadow, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }
  get lost() { return this.#gl.isContextLost(); }
  get model() { return this.#bear?.model; }
  /** Takes `readBear()`'s result and frees the bear before it. */
  use(model) {
    if (this.#bear?.model === model) return;
    this.release();
    const gl = this.#gl, { h } = model, body = mesh(gl, model.vertices, model.indices);
    const atlas = texture(gl, 0, gl.LINEAR_MIPMAP_LINEAR);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, h.tex, h.tex, 0, gl.RGBA, gl.UNSIGNED_BYTE, model.texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAX_LEVEL, 2); gl.generateMipmap(gl.TEXTURE_2D);
    const rows = max(1, ceil(h.morph.count * 16 / 1024)), texels = new Uint16Array(1024 * rows * 4);
    texels.set(new Uint16Array(model.morphs.buffer, model.morphs.byteOffset, model.morphs.length / 2));
    const morph = texture(gl, 2, gl.NEAREST);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, 1024, rows, 0, gl.RGBA, gl.HALF_FLOAT, texels);
    this.#bear = { model, body, atlas, morph, free: () => { body.free(); gl.deleteTexture(atlas); gl.deleteTexture(morph); } };
  }
  release() { this.#bear?.free(); this.#bear = undefined; }
  dispose() {
    this.release();
    this.#gl.getExtension("WEBGL_lose_context")?.loseContext();
  }
  /** Draws `player`'s pose on a square of `size` pixels at the canvas's top left, transparent around the bear. */
  draw(size, lib, scheme, player) {
    const gl = this.#gl, { model, body, atlas, morph } = this.#bear, h = model.h;
    if (this.canvas.width !== size || this.canvas.height !== size) this.canvas.width = this.canvas.height = size;
    const P = pose(h, lib, player), pal = palette(h, scheme);
    if (this.wear) P.props.push(...this.wear(h, P));
    // Camera: the framing of the app's stage.
    const top = h.rig.top + max(h.camera.headroom, 1), H = max(top + 0.22, h.camera.minw), cz = (top - 0.22) / 2, dist = H * 80 / 36 + 0.9;
    const eye = [0, -dist, cz + dist * 0.075], t = 18 / 80, n = dist - 4, f = dist + 5;
    const vp = mm([1 / t, 0, 0, 0, 0, 1 / t, 0, 0, 0, 0, f / (n - f), -1, 0, 0, n * f / (n - f), 0], lookAt(eye, [0, 0, cz]));
    this.zipLine = P.zip?.map(p => {
      const v = [0, 1, 2, 3].map(r => vp[r]*p[0]+vp[r+4]*p[1]+vp[r+8]*p[2]+vp[r+12]);
      return [(v[0]/v[3]+1)*size/2, (1-v[1]/v[3])*size/2];
    });
    const kp = [-3.4, -4.6, 6], kd = hypot(...sub(kp, [0, 0, 1.5])), ls = 1 / tan(asin(2.35 / kd));
    const lvp = mm([ls, 0, 0, 0, 0, ls, 0, 0, 0, 0, (kd + 3) / -6, -1, 0, 0, (kd - 3) * (kd + 3) / -6, 0], lookAt(kp, [0, 0, 1.5]));
    const L = h.look, bk = pal.background.map(v => pow(v, L.bgk));
    const lights = [[kp, [0, 0, 1.5], 2.6, 560, "#fff2e2"], [[4.2, -5, 2.6], [0, 0, 1.5], 4, 130, L.fill],
      [[3.2, 2.6, 4.6], [0, 0, 2], 1.8, 300, L.rim], [[-3.4, 2.4, 3.6], [0, 0, 1.8], 1.6, 150, L.rim]];
    const fur = h.fur, len = fur.len ?? 0, px = size / H;
    const shells = len > 0 ? min(this.maxShells, max(3, ceil(len * px * 1.1) + 2)) : 0;
    const clump = h.kind === "boucle" ? (fur.n ?? 0) * 0.6 : fur.clump ?? 0;
    const vectors = {
      cam: [...eye, 0], sky: [...bk.map(v => (v * 0.5 + 0.5) * L.ambient), 0], ground: [...bk.map(v => v * 0.85), 0],
      "light[0]": lights.flatMap(l => [...l[0], l[3] * L.light / PI]),
      "lcol[0]": lights.flatMap(l => {
        const c = linear(rgb(l[4])), y = dot(c, [0.2126, 0.7152, 0.0722]); // black and white stays neutral
        return [...(pal.mono ? c.map(v => v * 0.3 + y * 0.7) : c), l[2]];
      }),
      "laim[0]": lights.flatMap(l => [...unit(sub(l[1], l[0])), 0]),
      "balls[0]": P.balls.flat(), "morphW[0]": Array.from({ length: 8 }, (_, i) => P.morph[i] ?? 0),
      eyeU: [pal.ri, pal.rp, sqrt(clump / 25), len > 0 ? 0 : 1], fur: [len, sqrt((fur.n ?? 0) / 25), fur.gain ?? 1.7, shells],
      surf: SURFACE[h.kind] ?? [0.95, 0, 0.3, 0], misc: [px, pal.mainLum, min(1.2, fur.bend ?? 0), h.roles.indexOf("iris")],
      "arms[0]": P.arms.flatMap(a => [...a.elbowRest, 0, ...a.elbow, a.stretch, ...a.upper, ...a.lower]),
    };
    P.nodes.forEach((m, i) => {
      const a = m.slice(0, 3), b = m.slice(4, 7), c = m.slice(8, 11), k = 1e-3 / max(1e-30, dot(a, cross(b, c)));
      this.#nodeData.set([...m, ...mul(cross(b, c), k), 0, ...mul(cross(c, a), k), 0, ...mul(cross(a, b), k), 0], i * 28);
    });
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.#nodes); gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this.#nodeData);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, this.#nodes);
    gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, atlas);
    gl.activeTexture(gl.TEXTURE1); gl.bindTexture(gl.TEXTURE_2D, this.#shadow);
    gl.activeTexture(gl.TEXTURE2); gl.bindTexture(gl.TEXTURE_2D, morph);
    const use = name => {
      const { p, at } = this.#programs[name]; gl.useProgram(p);
      gl.uniformMatrix4fv(at("vp"), false, vp); gl.uniformMatrix4fv(at("lvp"), false, lvp);
      for (const [key, v] of Object.entries(vectors)) gl.uniform4fv(at(key), v);
      gl.uniform2i(at("mrange"), h.morph.first, h.morph.count);
      return at;
    };
    const group = (name, copies = 1) => {
      const r = h.index[name];
      if (r?.[1] > 0 && copies > 0) gl.drawElementsInstanced(gl.TRIANGLES, r[1], gl.UNSIGNED_INT, r[0] * 4, copies);
    };
    gl.enable(gl.DEPTH_TEST); gl.depthFunc(gl.LEQUAL); gl.depthMask(true); gl.disable(gl.BLEND); gl.disable(gl.CULL_FACE); gl.frontFace(gl.CCW);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.#frame); gl.viewport(0, 0, SHADOW, SHADOW); gl.clear(gl.DEPTH_BUFFER_BIT);
    use("shadow"); gl.bindVertexArray(body.vao); group("base"); group("fur");
    gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.viewport(0, 0, size, size);
    gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    // The soft shadow under the bear, straight into alpha.
    let at = use("ground");
    gl.uniform4f(at("spot"), P.shiftX, -0.2, 1.15 + P.lift * 0.4, 0.42 / (1 + P.lift * 3));
    gl.disable(gl.DEPTH_TEST); gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.bindVertexArray(null); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.enable(gl.DEPTH_TEST); gl.disable(gl.BLEND);
    if (P.props.length) {
      at = use("prop"); gl.bindVertexArray(this.#props.vao);
      gl.uniform4fv(at("pal[0]"), this.#props.h.palette.slice(0, 96).flatMap(c => [...propColor(c, pal.mono), 1]));
      for (const p of P.props.slice(0, 96)) {
        const r = this.#props.h.meshes[p.mesh]; if (!r?.[1]) continue;
        const [a, b, c] = [0, 4, 8].map(i => p.m.slice(i, i + 3)), k = 1e-3 / max(1e-30, dot(a, cross(b, c)));
        gl.uniformMatrix4fv(at("pm"), false, p.m);
        gl.uniformMatrix3fv(at("pn"), false, [cross(b, c), cross(c, a), cross(a, b)].flatMap(v => mul(v, k)));
        gl.drawElements(gl.TRIANGLES, r[1], gl.UNSIGNED_INT, r[0] * 4);
      }
    }
    const colors = Array.from({ length: 32 }, (_, i) => [...(pal.colors[i] ?? [1, 1, 1]), 1]).flat();
    at = use("bear"); gl.uniform4fv(at("pal[0]"), colors); gl.bindVertexArray(body.vao);
    gl.enable(gl.CULL_FACE); gl.cullFace(gl.BACK); group("fur"); group("eye"); gl.disable(gl.CULL_FACE); group("base");
    if (shells) { // Inner layer first, each blended over the ones below.
      at = use("fur"); gl.uniform4fv(at("pal[0]"), colors); gl.uniform1f(at("layers"), shells);
      gl.enable(gl.CULL_FACE); gl.enable(gl.BLEND);
      group(h.index.shell?.[1] > 0 ? "shell" : "fur", shells);
    }
    gl.bindVertexArray(null);
  }
}
