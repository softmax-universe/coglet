// Loads the runtime core and exposes it as `command(object) -> object`.
import { GuestEngine } from "./engine.js";
import { Wasi } from "./wasi.js";

export async function loadCore(module) {
  const wasi = new Wasi();
  const engine = new GuestEngine();
  const { exports } = await WebAssembly.instantiate(module, {
    wasi_snapshot_preview1: wasi.imports,
    coglet_browser: engine.imports,
  });
  wasi.attach(exports.memory);
  engine.attach(exports);
  exports._initialize?.();
  return {
    wasi,
    command(request) {
      const raw = new TextEncoder().encode(JSON.stringify(request));
      const at = exports.coglet_alloc(raw.length);
      new Uint8Array(exports.memory.buffer, at, raw.length).set(raw);
      const len = exports.coglet_command(at, raw.length);
      const reply = JSON.parse(new TextDecoder().decode(
        new Uint8Array(exports.memory.buffer, exports.coglet_reply(), len)));
      if ("error" in reply) throw new Error(reply.error);
      return reply.ok;
    },
  };
}
