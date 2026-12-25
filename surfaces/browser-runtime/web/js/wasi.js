// WASI preview 1 host for the runtime core. It serves one directory of files
// that were opened before the core asked for them, and nothing else: no
// network, no environment, no ambient paths.
const OK = 0, BADF = 8, EXIST = 20, INVAL = 28, NOENT = 44, NOSYS = 52, NOTDIR = 54;
const ROOT_FD = 3, ROOT = "/wal";
const DIRECTORY = 3, REGULAR = 4;
const O_CREAT = 1, O_DIRECTORY = 2, O_EXCL = 4, O_TRUNC = 8;

/** In-memory file with the same methods as an OPFS sync access handle. */
export class MemoryFile {
  #bytes = new Uint8Array(65536);
  #size = 0;
  getSize() { return this.#size; }
  read(into, { at = 0 } = {}) {
    const part = this.#bytes.subarray(at, Math.min(at + into.length, this.#size));
    into.set(part);
    return part.length;
  }
  write(from, { at = 0 } = {}) {
    if (at + from.length > this.#size) this.truncate(at + from.length);
    this.#bytes.set(from, at);
    return from.length;
  }
  truncate(size) {
    if (size > this.#bytes.length) {
      const next = new Uint8Array(Math.max(size, 2 * this.#bytes.length));
      next.set(this.#bytes);
      this.#bytes = next;
    }
    if (size < this.#size) this.#bytes.fill(0, size, this.#size);
    this.#size = size;
  }
  flush() {}
  close() {}
}

export class Wasi {
  /** name -> {file, created}. `created` false means "does not exist yet". */
  #files = new Map();
  #folders = [];
  #fds = new Map([[ROOT_FD, { dir: true }]]);
  #nextFd = ROOT_FD + 1;
  #memory = null;

  /** Make a file available as `/wal/<name>`. `file` must already be exclusive. */
  mount(name, file) {
    if (this.#files.has(name)) throw new Error(`${name} is already mounted`);
    this.#files.set(name, { file, created: file.getSize() > 0 });
    return `${ROOT}/${name}`;
  }
  unmount(name) {
    this.#files.get(name)?.file.close();
    this.#files.delete(name);
  }
  attach(memory) { this.#memory = memory; }
  /** Let the core make and delete files of its own, in memory, whose names start with
   *  `/wal/<name>/`. */
  folder(name) {
    this.#folders.push(`${name}/`);
    return `${ROOT}/${name}`;
  }
  #isFolder(name) {
    return name === "." || name === "" || this.#folders.includes(`${name.replace(/\/$/, "")}/`);
  }
  #entry(name) {
    if (!this.#files.has(name) && this.#folders.some((folder) => name.startsWith(folder))) {
      this.#files.set(name, { file: new MemoryFile(), created: false });
    }
    return this.#files.get(name);
  }

  #view() { return new DataView(this.#memory.buffer); }
  #bytes(ptr, len) { return new Uint8Array(this.#memory.buffer, ptr, len); }
  #vectors(ptr, count) {
    const view = this.#view();
    return Array.from({ length: count }, (_, i) =>
      this.#bytes(view.getUint32(ptr + i * 8, true), view.getUint32(ptr + i * 8 + 4, true)));
  }
  #file(fd) { return this.#fds.get(fd)?.entry?.file; }

  get imports() {
    const u32 = (ptr, value) => this.#view().setUint32(ptr, value, true);
    const u64 = (ptr, value) => this.#view().setBigUint64(ptr, BigInt(value), true);
    const stat = (ptr, type, size) => {
      this.#bytes(ptr, 64).fill(0);
      this.#view().setUint8(ptr + 16, type);
      u64(ptr + 24, 1);
      u64(ptr + 32, size);
      return OK;
    };
    const known = {
      args_sizes_get: (count, size) => (u32(count, 0), u32(size, 0), OK),
      args_get: () => OK,
      environ_sizes_get: (count, size) => (u32(count, 0), u32(size, 0), OK),
      environ_get: () => OK,
      clock_time_get: (id, _precision, out) => {
        const ms = id === 0 ? Date.now() : performance.now();
        u64(out, BigInt(Math.floor(ms * 1000)) * 1000n);
        return OK;
      },
      random_get: (ptr, len) => {
        // getRandomValues refuses more than 65536 bytes per call.
        for (let at = 0; at < len; at += 65536) {
          crypto.getRandomValues(this.#bytes(ptr + at, Math.min(65536, len - at)));
        }
        return OK;
      },
      sched_yield: () => OK,
      proc_exit: (code) => { throw new Error(`runtime core exited with ${code}`); },
      fd_prestat_get: (fd, out) => {
        if (fd !== ROOT_FD) return BADF;
        u32(out, 0);
        u32(out + 4, ROOT.length);
        return OK;
      },
      fd_prestat_dir_name: (fd, ptr, len) => {
        if (fd !== ROOT_FD) return BADF;
        if (len < ROOT.length) return INVAL;
        this.#bytes(ptr, ROOT.length).set(new TextEncoder().encode(ROOT));
        return OK;
      },
      fd_fdstat_get: (fd, out) => {
        const open = this.#fds.get(fd);
        if (!open && fd > 2) return BADF;
        this.#bytes(out, 24).fill(0);
        this.#view().setUint8(out, open?.dir ? DIRECTORY : open ? REGULAR : 2);
        u64(out + 8, 0xffffffffffffffffn);
        u64(out + 16, 0xffffffffffffffffn);
        return OK;
      },
      fd_fdstat_set_flags: () => OK,
      path_open: (dir, _look, pathPtr, pathLen, oflags, _rights, _inherit, _fdflags, out) => {
        if (!this.#fds.get(dir)?.dir) return NOTDIR;
        const name = new TextDecoder().decode(this.#bytes(pathPtr, pathLen));
        const fd = this.#nextFd;
        if (this.#isFolder(name)) {
          this.#fds.set(fd, { dir: true });
        } else {
          const entry = this.#entry(name);
          if (!entry) return NOENT;
          if (oflags & O_DIRECTORY) return NOTDIR;
          if (entry.created && oflags & O_CREAT && oflags & O_EXCL) return EXIST;
          if (!entry.created && !(oflags & O_CREAT)) return NOENT;
          if (oflags & O_TRUNC) entry.file.truncate(0);
          entry.created = true;
          this.#fds.set(fd, { entry, at: 0 });
        }
        this.#nextFd += 1;
        u32(out, fd);
        return OK;
      },
      fd_close: (fd) => (this.#fds.delete(fd) ? OK : BADF),
      fd_filestat_get: (fd, out) => {
        const open = this.#fds.get(fd);
        if (!open) return BADF;
        return open.dir ? stat(out, DIRECTORY, 0) : stat(out, REGULAR, open.entry.file.getSize());
      },
      path_filestat_get: (_dir, _look, ptr, len, out) => {
        const name = new TextDecoder().decode(this.#bytes(ptr, len));
        if (this.#isFolder(name)) return stat(out, DIRECTORY, 0);
        const entry = this.#files.get(name);
        return entry?.created ? stat(out, REGULAR, entry.file.getSize()) : NOENT;
      },
      path_unlink_file: (_dir, ptr, len) => {
        const name = new TextDecoder().decode(this.#bytes(ptr, len));
        if (!this.#folders.some((folder) => name.startsWith(folder))) return NOSYS;
        return this.#files.delete(name) ? OK : NOENT;
      },
      fd_filestat_set_size: (fd, size) => {
        const file = this.#file(fd);
        if (!file) return BADF;
        file.truncate(Number(size));
        return OK;
      },
      fd_seek: (fd, offset, whence, out) => {
        const open = this.#fds.get(fd);
        if (!open?.entry) return BADF;
        const base = [0, open.at, open.entry.file.getSize()][whence];
        const at = base + Number(offset);
        if (!(at >= 0)) return INVAL;
        open.at = at;
        u64(out, at);
        return OK;
      },
      fd_read: (fd, iovs, count, out) => {
        const open = this.#fds.get(fd);
        if (!open?.entry) return BADF;
        let total = 0;
        for (const into of this.#vectors(iovs, count)) {
          const n = open.entry.file.read(into, { at: open.at });
          open.at += n;
          total += n;
          if (n < into.length) break;
        }
        u32(out, total);
        return OK;
      },
      fd_write: (fd, iovs, count, out) => {
        const parts = this.#vectors(iovs, count);
        const total = parts.reduce((n, part) => n + part.length, 0);
        if (fd === 1 || fd === 2) {
          const text = parts.map((part) => new TextDecoder().decode(part)).join("");
          if (text.trim()) console.error(`[coglet core] ${text.trimEnd()}`);
        } else {
          const open = this.#fds.get(fd);
          if (!open?.entry) return BADF;
          for (const from of parts) {
            // A short write would tear a frame silently, so make it loud.
            const n = open.entry.file.write(from, { at: open.at });
            if (n !== from.length) throw new Error("storage refused a full write");
            open.at += n;
          }
        }
        u32(out, total);
        return OK;
      },
      fd_sync: (fd) => {
        const open = this.#fds.get(fd);
        if (!open) return BADF;
        open.entry?.file.flush();
        return OK;
      },
      fd_datasync: (fd) => known.fd_sync(fd),
    };
    return new Proxy(known, {
      get: (target, name) => target[name] ?? (() => NOSYS),
    });
  }
}

/** Uint8Array.toHex, which Chrome has only since version 140. */
export function hex(bytes) {
  const digits = Array.from({ length: 256 }, (_, n) => n.toString(16).padStart(2, "0"));
  const parts = new Array(bytes.length);
  for (let i = 0; i < bytes.length; i++) parts[i] = digits[bytes[i]];
  return parts.join("");
}
