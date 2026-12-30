// Startup is allowed to wait indefinitely for core.wasm, not to retain an
// indefinite stream of page data. These are local limits, not command limits
// once the core is ready.
const MAX_MESSAGES = 128;
const MAX_BYTES = 1024 * 1024;

/** Conservative retained-payload accounting for the page's JSON-shaped messages.
 * Count strings at three bytes per UTF-16 unit (also bounds their UTF-8 size),
 * keys and value slots. Refuse anything we cannot account for, never serialize
 * away fields or truncate a request. Stop walking as soon as it is too large. */
function payloadBytes(value, remaining, ancestors = new Set()) {
  let size = 16;
  if (typeof value === "string") size += value.length * 3;
  else if (value !== null && typeof value === "object") {
    if (ancestors.has(value) || (!Array.isArray(value) && Object.getPrototypeOf(value) !== Object.prototype)) {
      throw new Error("unsupported startup payload");
    }
    // Sparse arrays still retain their length and element slots.
    if (Array.isArray(value)) size += value.length * 8;
    if (size > remaining) return size;
    ancestors.add(value);
    for (const key of Object.keys(value)) {
      size += key.length * 3 + payloadBytes(value[key], remaining - size, ancestors);
      if (size > remaining) break;
    }
    ancestors.delete(value);
  } else if (!["undefined", "boolean", "number"].includes(typeof value) && value !== null) {
    throw new Error("unsupported startup payload");
  }
  return size;
}

export function startupBuffer(post) {
  let queue = [], bytes = 0;
  const refuse = (data, error) => {
    // Joining or leaving the faces, or saying whether the page shows, asks for no answer, and
    // a failed start says so itself.
    if (data.type.startsWith("face-") || data.type === "page-visibility") return;
    if (data.type === "command") post({ type: "reply", reply: data.reply, error });
    else post({ type: "status", event: "refused", error });
  };
  return {
    receive({ data }) {
      try {
        if (queue.length >= MAX_MESSAGES) throw new Error("startup buffer is full");
        const size = payloadBytes(data, MAX_BYTES - bytes);
        if (size > MAX_BYTES - bytes) throw new Error("startup buffer payload limit exceeded");
        queue.push(data);
        bytes += size;
      } catch (error) {
        refuse(data, error.message);
      }
    },
    drain(deliver) {
      const admitted = queue;
      queue = [];
      bytes = 0;
      admitted.forEach(deliver);
    },
    close(error) {
      this.drain((data) => refuse(data, error));
      return ({ data }) => refuse(data, error);
    },
  };
}
