// Runs one guest step on the browser's WebAssembly engine for the runtime core.
// The guest gets its own instance and memory. Its imports go to the core, which
// owns every rule about what they may do.
const RETURNED = 0, HOST_ABORT = 1, TRAP = 2, STACK = 3, BAD_ALLOC = 4, REFUSED = 5;
const FUEL = "__coglet_fuel";

/** A plain loop: `every` with a callback costs milliseconds per megabyte. */
function same(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

class HostAbort extends Error {}

export class GuestEngine {
  #core = null;
  #guest = null;
  /** Compiled modules by content, so steps after the first skip compilation. */
  #compiled = new Map();

  attach(core) { this.#core = core; }

  #compile(bytes) {
    // The core passes identical bytes for one coglet every step. Comparing them
    // is cheap next to compiling, and avoids trusting an address as a key.
    for (const [known, module] of this.#compiled) {
      if (same(known, bytes)) return module;
    }
    const copy = bytes.slice();
    const module = new WebAssembly.Module(copy);
    if (this.#compiled.size >= 16) this.#compiled.delete(this.#compiled.keys().next().value);
    this.#compiled.set(copy, module);
    return module;
  }

  #imports(module, attempt) {
    const core = this.#core;
    const out = {};
    WebAssembly.Module.imports(module).forEach(({ module: from, name }, index) => {
      (out[from] ??= {})[name] ??= (...args) => {
        const guest = this.#guest;
        const slots = new BigUint64Array(core.memory.buffer, core.coglet_guest_args(attempt), 16);
        args.forEach((arg, i) => { slots[i] = BigInt.asUintN(64, BigInt(arg)); });
        const result = core.coglet_guest_call(attempt, index, guest.fuel.value);
        if (result < 0n) throw new HostAbort();
        return Number(BigInt.asIntN(32, result));
      };
    });
    return out;
  }

  get imports() {
    const core = () => this.#core;
    const memory = () => this.#guest.memory.buffer;
    return {
      guest_memory_len: () => memory().byteLength,
      guest_read: (ptr, len, into) =>
        new Uint8Array(core().memory.buffer, into >>> 0, len >>> 0)
          .set(new Uint8Array(memory(), ptr >>> 0, len >>> 0)),
      guest_write: (ptr, len, from) =>
        new Uint8Array(memory(), ptr >>> 0, len >>> 0)
          .set(new Uint8Array(core().memory.buffer, from >>> 0, len >>> 0)),
      guest_run: (wasm, wasmLen, attempt, events, eventsLen, step, time, seed, fuel, left, detail) => {
        const buffer = () => core().memory.buffer;
        const input = new Uint8Array(buffer(), events, eventsLen).slice();
        let code, returned = 0;
        if (this.#guest) throw new Error("guest steps never nest");
        try {
          const module = this.#compile(new Uint8Array(buffer(), wasm, wasmLen));
          let exports;
          // Imports run only after instantiation: admission refuses start sections.
          try {
            ({ exports } = new WebAssembly.Instance(module, this.#imports(module, attempt)));
          } catch { return REFUSED; }
          this.#guest = { memory: exports.memory, fuel: exports[FUEL] };
          exports[FUEL].value = fuel;
          (exports._initialize ?? exports.__wasm_call_ctors)?.();
          const at = exports.abi_alloc(eventsLen) >>> 0;
          if (at + eventsLen > memory().byteLength) {
            code = BAD_ALLOC;
          } else {
            new Uint8Array(memory(), at, eventsLen).set(input);
            returned = exports.handle(at, eventsLen, step, time, seed) >>> 0;
            code = RETURNED;
          }
        } catch (error) {
          if (error instanceof HostAbort) code = HOST_ABORT;
          else if (error instanceof RangeError || error?.name === "InternalError") code = STACK;
          else if (error instanceof WebAssembly.RuntimeError) code = TRAP;
          else if (error instanceof WebAssembly.CompileError) code = REFUSED;
          else throw error; // A bug in this host, not a guest failure.
        } finally {
          const view = new DataView(buffer());
          view.setBigInt64(left, this.#guest ? this.#guest.fuel.value : fuel, true);
          view.setUint32(detail, returned, true);
          this.#guest = null;
        }
        return code;
      },
    };
  }
}
