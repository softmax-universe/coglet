// Loads the runtime core and exposes it as `command(object) -> object`. A command
// that is refused throws. One that breaks the core, such as when its memory is
// full, also calls `broken`: nothing in the core can be used after that.
import { GuestEngine } from "./engine.js";
import { Wasi } from "./wasi.js";

export async function loadCore(module, broken) {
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
      let len;
      try {
        const at = exports.coglet_alloc(raw.length);
        new Uint8Array(exports.memory.buffer, at, raw.length).set(raw);
        len = exports.coglet_command(at, raw.length);
      } catch (error) {
        broken(error);
        throw error;
      }
      const reply = JSON.parse(new TextDecoder().decode(
        new Uint8Array(exports.memory.buffer, exports.coglet_reply(), len)));
      if ("error" in reply) throw new Error(reply.error);
      return reply.ok;
    },
  };
}
