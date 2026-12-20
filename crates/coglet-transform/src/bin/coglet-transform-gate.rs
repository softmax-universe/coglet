//! Finite native publication gate, retained as an executable CI artifact.
//! Compiled guests get a bounded, disposable WASI file overlay, never host I/O.
//! This narrow gate executes two fresh steps; it is not general M3 replay.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    native::run()
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    Err("native publication gate requires Linux or macOS".into())
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod native {
    use coglet_engine::{
        Engine, Error, GuestMemory, Host, Instance, Limits, Result as EngineResult, StepBudget,
        StepInput,
    };
    use coglet_engine_wamr::Wamr;
    use std::{
        collections::BTreeMap,
        io::{Read, Write},
        time::{Duration, Instant},
    };
    const NOTCAPABLE: u32 = 76;
    const BADF: u32 = 8;
    const INVAL: u32 = 28;
    const NOENT: u32 = 44;
    const MAX_FILES: usize = 128;
    const MAX_FDS: usize = 128;
    const MAX_PATH: u32 = 1024;
    const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

    #[derive(Clone)]
    struct FileFd {
        path: String,
        pos: usize,
        read: bool,
        write: bool,
        append: bool,
    }
    // The runtime's WASI contract, but deliberately a small publication fixture:
    // /code is pinned, /data is disposable, /logs is append-only. No runtime
    // projection, identity, configuration, grant, secret or production inbox is
    // synthesized. All bytes and descriptors die with this single attempt.
    struct GateHost {
        logs: Vec<Vec<u8>>,
        files: BTreeMap<String, Vec<u8>>,
        fds: BTreeMap<u32, FileFd>,
        compiled: bool,
        implicit_open: [bool; 6],
    }
    impl GateHost {
        fn new(output: &[u8], compiled: bool) -> Self {
            Self {
                logs: Vec::new(),
                files: if compiled {
                    BTreeMap::from([("/code/bin/step.wasm".into(), output.to_vec())])
                } else {
                    BTreeMap::new()
                },
                fds: BTreeMap::new(),
                compiled,
                implicit_open: [true; 6],
            }
        }
        fn root(&self, fd: u32) -> Option<&'static str> {
            if !self
                .implicit_open
                .get(fd as usize)
                .copied()
                .unwrap_or(false)
            {
                return None;
            }
            match fd {
                3 => Some("/code"),
                4 => Some("/data"),
                5 => Some("/logs"),
                _ => None,
            }
        }
        fn resolve(
            &self,
            fd: u32,
            ptr: u32,
            len: u32,
            memory: &dyn GuestMemory,
        ) -> EngineResult<Option<String>> {
            let Some(root) = self.root(fd) else {
                return Ok(None);
            };
            if len == 0 || len > MAX_PATH {
                return Ok(None);
            }
            let raw = memory.read(ptr, len)?;
            let Ok(relative) = std::str::from_utf8(&raw) else {
                return Ok(None);
            };
            if relative.bytes().any(|b| b < 32 || b == 127 || b == b'\\')
                || relative.split('/').any(|p| {
                    p.is_empty() || p == "." || p == ".." || p.eq_ignore_ascii_case(".git")
                })
            {
                return Ok(None);
            }
            Ok(Some(format!("{root}/{relative}")))
        }
        fn reserved(path: &str) -> bool {
            [
                "/data/inbox.jsonl",
                "/data/runtime/heard.cbor",
                "/data/runtime/work-clock.json",
                "/logs/events.jsonl",
            ]
            .iter()
            .any(|p| {
                path == *p
                    || path.starts_with(&format!("{p}/"))
                    || p.starts_with(&format!("{path}/"))
            })
        }
        fn mutable(path: &str, append: bool) -> bool {
            !Self::reserved(path)
                && (path.starts_with("/data/") || (path.starts_with("/logs/") && append))
        }
        fn capacity(&self, path: &str, size: usize) -> EngineResult<()> {
            let existing = self.files.get(path);
            let total: usize = self.files.values().map(Vec::len).sum();
            if (existing.is_none() && self.files.len() >= MAX_FILES)
                || size > MAX_FILE_BYTES
                || total - existing.map_or(0, Vec::len) > MAX_FILE_BYTES - size
            {
                return Err(Error::HostBytesExhausted);
            }
            Ok(())
        }
        fn collision(&self, path: &str) -> bool {
            self.files
                .keys()
                .any(|p| p.starts_with(&format!("{path}/")) || path.starts_with(&format!("{p}/")))
        }
        fn open(&mut self, args: &[u64], memory: &mut dyn GuestMemory) -> EngineResult<u32> {
            let Some(path) = self.resolve(arg(args, 0)?, arg(args, 2)?, arg(args, 3)?, memory)?
            else {
                return Ok(NOTCAPABLE);
            };
            let flags = arg(args, 4)?;
            let rights = args[5];
            let fdflags = arg(args, 7)?;
            if flags & 2 != 0 {
                return Ok(54);
            } // only regular files
            if flags & !15 != 0 || fdflags & !1 != 0 {
                return Ok(NOTCAPABLE);
            }
            let write = rights & 64 != 0;
            let append = fdflags == 1;
            if (write || flags & 9 != 0) && !Self::mutable(&path, append && flags & 8 == 0) {
                return Ok(NOTCAPABLE);
            }
            let exists = self.files.contains_key(&path);
            if exists && flags & 5 == 5 {
                return Ok(20);
            }
            if !exists && flags & 1 == 0 {
                return Ok(NOENT);
            }
            if self.collision(&path) {
                return Ok(20);
            }
            if self.fds.len() >= MAX_FDS {
                return Err(Error::HostBytesExhausted);
            }
            memory.contains(arg(args, 8)?, 4)?;
            if !exists || flags & 8 != 0 {
                self.capacity(&path, 0)?;
                self.files.insert(path.clone(), Vec::new());
            }
            let fd = (6..)
                .find(|fd| !self.fds.contains_key(fd))
                .ok_or(Error::HostBytesExhausted)?;
            self.fds.insert(
                fd,
                FileFd {
                    path,
                    pos: 0,
                    read: rights & 2 != 0,
                    write,
                    append,
                },
            );
            put32(memory, arg(args, 8)?, fd)?;
            Ok(0)
        }
        fn transfer(
            &mut self,
            name: &str,
            args: &[u64],
            memory: &mut dyn GuestMemory,
            budget: &mut StepBudget,
        ) -> EngineResult<u32> {
            let fd = arg(args, 0)?;
            if fd < 6 && !self.implicit_open[fd as usize] {
                return Ok(BADF);
            }
            let writing = matches!(name, "fd_write" | "fd_pwrite");
            let positional = matches!(name, "fd_pread" | "fd_pwrite");
            let mut desc = match fd {
                0 if !writing && !positional => {
                    put32(memory, arg(args, 3)?, 0)?;
                    return Ok(0);
                }
                1 | 2 if writing && !positional => FileFd {
                    path: if fd == 1 {
                        "/logs/stdout"
                    } else {
                        "/logs/stderr"
                    }
                    .into(),
                    pos: 0,
                    read: false,
                    write: true,
                    append: true,
                },
                _ => match self.fds.get(&fd) {
                    Some(d) => d.clone(),
                    None => return Ok(BADF),
                },
            };
            if (writing && !desc.write) || (!writing && !desc.read) {
                return Ok(NOTCAPABLE);
            }
            // Positional writes cannot bypass append-only mount policy.
            if writing && !Self::mutable(&desc.path, desc.append && !positional) {
                return Ok(NOTCAPABLE);
            }
            if writing && self.collision(&desc.path) {
                return Ok(20);
            }
            let n = arg(args, 2)?;
            if n > 1024 {
                return Ok(INVAL);
            }
            let out = arg(args, if positional { 4 } else { 3 })?;
            memory.contains(out, 4)?;
            let mut cursor = if positional {
                usize::try_from(args[3]).map_err(|_| Error::HostBytesExhausted)?
            } else {
                desc.pos
            };
            let mut total = 0u32;
            // Copied bytes are charged by the engine after the callback. Reserve
            // zero-filled growth before allocating; include this call's copies
            // in the remaining-byte check so iovec batching cannot evade it.
            let mut copied = 0u64;
            for i in 0..n {
                budget.check_deadline()?;
                let vec = arg(args, 1)?
                    .checked_add(i * 8)
                    .ok_or(Error::InvalidPointer)?;
                let ptr = get32(memory, vec)?;
                let len = get32(memory, vec.checked_add(4).ok_or(Error::InvalidPointer)?)?;
                if writing {
                    let old = self.files.get(&desc.path).map_or(0, Vec::len);
                    if desc.append && !positional {
                        cursor = old
                    }
                    let end = cursor
                        .checked_add(len as usize)
                        .ok_or(Error::HostBytesExhausted)?;
                    let hole = cursor.saturating_sub(old) as u64;
                    if copied.saturating_add(len as u64).saturating_add(hole)
                        > budget.host_bytes_remaining()
                    {
                        return Err(Error::HostBytesExhausted);
                    }
                    self.capacity(&desc.path, old.max(end))?;
                    budget.charge_host_bytes(hole)?;
                    let bytes = memory.read(ptr, len)?;
                    copied += len as u64;
                    let file = self.files.entry(desc.path.clone()).or_default();
                    file.resize(old.max(end), 0);
                    file[cursor..end].copy_from_slice(&bytes);
                    cursor = end;
                    total = total.checked_add(len).ok_or(Error::HostBytesExhausted)?;
                } else {
                    let Some(file) = self.files.get(&desc.path) else {
                        return Ok(NOENT);
                    };
                    let start = cursor.min(file.len());
                    let count = (len as usize).min(file.len() - start);
                    memory.write(ptr, &file[start..start + count])?;
                    cursor = cursor.saturating_add(count);
                    total = total
                        .checked_add(count as u32)
                        .ok_or(Error::HostBytesExhausted)?;
                    if count < len as usize {
                        break;
                    }
                }
            }
            if !positional && fd >= 6 {
                desc.pos = cursor;
                self.fds.insert(fd, desc);
            }
            put32(memory, out, total)?;
            Ok(0)
        }
        fn wasi(
            &mut self,
            name: &str,
            args: &[u64],
            memory: &mut dyn GuestMemory,
            budget: &mut StepBudget,
        ) -> EngineResult<u32> {
            match name {
                "args_get" | "environ_get" => Ok(0),
                "args_sizes_get" | "environ_sizes_get" => {
                    put32(memory, arg(args, 0)?, 0)?;
                    put32(memory, arg(args, 1)?, 0)?;
                    Ok(0)
                }
                "fd_prestat_get" | "fd_prestat_dir_name" => {
                    let Some(root) = self.root(arg(args, 0)?) else {
                        return Ok(BADF);
                    };
                    if name == "fd_prestat_get" {
                        let mut stat = [0u8; 8];
                        stat[4..].copy_from_slice(&(root.len() as u32).to_le_bytes());
                        memory.write(arg(args, 1)?, &stat)?;
                    } else {
                        if arg(args, 2)? < root.len() as u32 {
                            return Ok(INVAL);
                        }
                        memory.write(arg(args, 1)?, root.as_bytes())?;
                    }
                    Ok(0)
                }
                "path_open" => self.open(args, memory),
                "fd_read" | "fd_write" | "fd_pread" | "fd_pwrite" => {
                    self.transfer(name, args, memory, budget)
                }
                "fd_close" => {
                    let fd = arg(args, 0)?;
                    let removed = if fd < 6 {
                        std::mem::replace(&mut self.implicit_open[fd as usize], false)
                    } else {
                        self.fds.remove(&fd).is_some()
                    };
                    Ok(if removed { 0 } else { BADF })
                }
                "fd_seek" | "fd_tell" => {
                    let Some(d) = self.fds.get_mut(&arg(args, 0)?) else {
                        return Ok(BADF);
                    };
                    if name == "fd_seek" {
                        let base = match arg(args, 2)? {
                            0 => 0,
                            1 => d.pos,
                            2 => self.files.get(&d.path).map_or(0, Vec::len),
                            _ => return Ok(INVAL),
                        };
                        let next = base as i128 + (args[1] as i64) as i128;
                        if !(0..=u32::MAX as i128).contains(&next) {
                            return Ok(INVAL);
                        }
                        d.pos = next as usize;
                    }
                    memory.write(
                        arg(args, if name == "fd_seek" { 3 } else { 1 })?,
                        &(d.pos as u64).to_le_bytes(),
                    )?;
                    Ok(0)
                }
                "fd_fdstat_get" => {
                    let fd = arg(args, 0)?;
                    let mut stat = [0u8; 24];
                    let rights = if self.root(fd).is_some() {
                        stat[0] = 3;
                        let base: u64 = (1 << 13) | (1 << 14) | (1 << 18) | (1 << 21);
                        stat[8..16].copy_from_slice(&base.to_le_bytes());
                        stat[16..24].copy_from_slice(
                            &(2u64
                                | 4
                                | 32
                                | 128
                                | (1 << 21)
                                | if fd == 3 { 0 } else { 1 | 16 | 64 })
                            .to_le_bytes(),
                        );
                        None
                    } else if fd <= 2 && self.implicit_open[fd as usize] {
                        stat[0] = 2;
                        Some(if fd == 0 {
                            2u64
                        } else {
                            stat[2] = 1;
                            64
                        })
                    } else if let Some(d) = self.fds.get(&fd) {
                        stat[0] = 4;
                        stat[2] = u8::from(d.append);
                        Some((if d.read { 2 } else { 0 }) | (if d.write { 64 } else { 0 }))
                    } else {
                        return Ok(BADF);
                    };
                    if let Some(rights) = rights {
                        stat[8..16].copy_from_slice(&rights.to_le_bytes())
                    }
                    memory.write(arg(args, 1)?, &stat)?;
                    Ok(0)
                }
                "fd_filestat_get" | "path_filestat_get" => {
                    let (kind, size, out) = if name == "path_filestat_get" {
                        let Some(path) =
                            self.resolve(arg(args, 0)?, arg(args, 2)?, arg(args, 3)?, memory)?
                        else {
                            return Ok(NOTCAPABLE);
                        };
                        let Some(file) = self.files.get(&path) else {
                            return Ok(NOENT);
                        };
                        (4, file.len(), arg(args, 4)?)
                    } else {
                        let fd = arg(args, 0)?;
                        let (kind, size) = if self.root(fd).is_some() {
                            (3, 0)
                        } else if fd <= 2 && self.implicit_open[fd as usize] {
                            (2, 0)
                        } else if let Some(d) = self.fds.get(&fd) {
                            let Some(file) = self.files.get(&d.path) else {
                                return Ok(NOENT);
                            };
                            (4, file.len())
                        } else {
                            return Ok(BADF);
                        };
                        (kind, size, arg(args, 1)?)
                    };
                    let mut stat = [0u8; 64]; // timestamps/device/inode remain zero
                    stat[16] = kind;
                    stat[32..40].copy_from_slice(&(size as u64).to_le_bytes());
                    memory.write(out, &stat)?;
                    Ok(0)
                }
                "fd_filestat_set_size" => {
                    let Some(d) = self.fds.get(&arg(args, 0)?) else {
                        return Ok(BADF);
                    };
                    if !d.write || !d.path.starts_with("/data/") || Self::reserved(&d.path) {
                        return Ok(NOTCAPABLE);
                    }
                    let size = usize::try_from(args[1]).map_err(|_| Error::HostBytesExhausted)?;
                    self.capacity(&d.path, size)?;
                    let file = self.files.get_mut(&d.path).ok_or(Error::InvalidArgument)?;
                    budget.charge_host_bytes(size.saturating_sub(file.len()) as u64)?;
                    file.resize(size, 0);
                    Ok(0)
                }
                "fd_sync" | "fd_datasync" | "fd_advise" => {
                    Ok(if self.fds.contains_key(&arg(args, 0)?) {
                        0
                    } else {
                        BADF
                    })
                }
                // Not a general runtime: unsupported filesystem mutations deny
                // without change. In particular no links, directories or rights
                // escalation. Ambient imports are not admitted by the engine.
                "fd_allocate"
                | "fd_fdstat_set_flags"
                | "fd_fdstat_set_rights"
                | "fd_filestat_set_times"
                | "path_filestat_set_times"
                | "path_create_directory"
                | "path_remove_directory"
                | "path_unlink_file"
                | "path_rename"
                | "path_readlink"
                | "fd_renumber"
                | "fd_readdir" => Ok(NOTCAPABLE),
                _ => Err(Error::UnqualifiedModule),
            }
        }
    }
    impl Host for GateHost {
        fn call(
            &mut self,
            module: &str,
            name: &str,
            args: &[u64],
            memory: &mut dyn GuestMemory,
            budget: &mut StepBudget,
        ) -> EngineResult<u32> {
            budget.check_deadline()?;
            if module == "wasi_snapshot_preview1" && self.compiled {
                return self.wasi(name, args, memory, budget);
            }
            if module != "coglet_v0" || name != "log" || args.len() != 2 {
                return Err(Error::UnqualifiedModule);
            }
            if self.logs.len() >= 1024 || args[1] > 65536 {
                return Err(Error::HostBytesExhausted);
            }
            self.logs.push(memory.read(arg(args, 0)?, arg(args, 1)?)?);
            Ok(0)
        }
    }
    fn arg(args: &[u64], index: usize) -> EngineResult<u32> {
        u32::try_from(*args.get(index).ok_or(Error::InvalidArgument)?)
            .map_err(|_| Error::InvalidPointer)
    }
    fn put32(memory: &mut dyn GuestMemory, ptr: u32, value: u32) -> EngineResult<()> {
        memory.write(ptr, &value.to_le_bytes())
    }
    fn get32(memory: &dyn GuestMemory, ptr: u32) -> EngineResult<u32> {
        Ok(u32::from_le_bytes(
            memory
                .read(ptr, 4)?
                .try_into()
                .map_err(|_| Error::InvalidPointer)?,
        ))
    }
    // Deterministic CBOR, one common public sensor.tick with an empty payload.
    // No private inbox, synthetic runtime authority or production identity.
    fn public_wake() -> Vec<u8> {
        [
            &b"\x81\xa6\x63seq\x00\x64kind\x6bsensor.tick\x66source\x78\x48surface:"[..],
            &[b'2'; 64],
            b"\x67payload\xa0\x6clogical_time\x00\x6ecorrelation_id\x78\x20",
            &[b'4'; 32],
        ]
        .concat()
    }
    pub(super) fn run() -> Result<(), Box<dyn std::error::Error>> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let compiled = args == ["--compiled"];
        if !args.is_empty() && !compiled {
            return Err("usage: coglet-transform-gate [--compiled] <output.wasm".into());
        }
        let mut output = Vec::new();
        let max_bytes = if compiled { 8 * 1024 * 1024 } else { 65536 };
        std::io::stdin()
            .take(max_bytes + 1)
            .read_to_end(&mut output)?;
        if output.len() as u64 > max_bytes {
            return Err("output byte limit".into());
        }
        let report = gate(&output, compiled)?;
        std::io::stdout().write_all(&serde_json::to_vec(&report)?)?;
        Ok(())
    }
    fn gate(
        output: &[u8],
        compiled: bool,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let engine = Wamr::interpreter();
        let mut computes = Vec::new();
        let mut observations = Vec::new();
        for seed in [0, 0xfff8_0000_0000_0042] {
            let limits = Limits {
                compute_mode: engine.metadata().compute_mode.into(),
                compute: if compiled { 100_000_000 } else { 10000 },
                memory_pages: if compiled { 256 } else { 2 },
                host_bytes: if compiled { 16_000_000 } else { 65536 },
                runtime_bytes: if compiled {
                    64 * 1024 * 1024
                } else {
                    16 * 1024 * 1024
                },
                stack_bytes: if compiled { 262144 } else { 65536 },
                deadline: Instant::now() + Duration::from_secs(if compiled { 5 } else { 1 }),
            };
            let module = engine.load(output, &limits)?;
            let mut host = GateHost::new(output, compiled);
            let result = engine.instantiate(&module, limits)?.handle(
                StepInput {
                    events: if compiled {
                        public_wake()
                    } else {
                        vec![0x81, 0xa0]
                    },
                    step: 0,
                    logical_time: 0,
                    seed,
                },
                &mut host,
            );
            result.result?;
            computes.push(result.compute_used);
            observations.push((
                host.logs,
                result.compute_used,
                result.host_bytes_used,
                host.files,
            ));
        }
        if compiled && observations[0] != observations[1] {
            return Err("nondeterministic logs, filesystem or execution counters".into());
        }
        Ok(
            serde_json::json!({"version":1,"output_sha256":coglet_transform::sha256_hex(output),"engine":engine.metadata().engine,"compute_mode":engine.metadata().compute_mode,"cases":2,"compute_used":computes,
            "recipe":if compiled { "compiled-r3-v1" } else { "wat-r3-v1" },
            "events_sha256":coglet_transform::sha256_hex(&if compiled { public_wake() } else { vec![0x81, 0xa0] }),
            "host_bytes_used":observations.iter().map(|o| o.2).collect::<Vec<_>>()}),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn module(import: &str, body: &str) -> Vec<u8> {
            wat::parse_str(format!(
                r#"(module {import}
                (memory (export "memory") 2 256)
                (func (export "abi_alloc") (param i32) (result i32) i32.const 1024)
                (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
                    {body} i32.const 0))"#
            ))
            .unwrap()
        }
        #[test]
        fn compiled_exact_native_digest_and_counters() {
            let output = module("", "");
            let report = gate(&output, true).unwrap();
            assert_eq!(report["recipe"], "compiled-r3-v1");
            assert_eq!(
                report["output_sha256"],
                coglet_transform::sha256_hex(&output)
            );
            assert_eq!(report["compute_used"][0], report["compute_used"][1]);
            assert_eq!(report["cases"], 2);
            assert!(gate(&output, false).is_err()); // default still caps memory at 2
        }
        const FS_IMPORTS: &str = r#"
            (import "wasi_snapshot_preview1" "fd_prestat_get" (func $prestat (param i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_prestat_dir_name" (func $dirname (param i32 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "path_open" (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_filestat_get" (func $stat (param i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_read" (func $read (param i32 i32 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_seek" (func $seek (param i32 i64 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "fd_close" (func $close (param i32) (result i32)))
            (data (i32.const 0) "state")
            (data (i32.const 32) "bin/step.wasm")
            (data (i32.const 64) "session")
            (data (i32.const 512) "hello")
        "#;
        const CREATE_STATE: &str = "i32.const 4 i32.const 0 i32.const 0 i32.const 5 i32.const 9 i64.const 66 i64.const 0 i32.const 0 i32.const 200 call $open if unreachable end";
        #[test]
        fn compiled_filesystem_preopens_read_write_seek_stat_and_logs() {
            let output = module(
                FS_IMPORTS,
                &format!(
                    r#"
                i32.const 4 i32.const 80 call $prestat if unreachable end
                i32.const 84 i32.load i32.const 5 i32.ne if unreachable end
                i32.const 4 i32.const 100 i32.const 5 call $dirname if unreachable end
                i32.const 100 i32.load8_u i32.const 47 i32.ne if unreachable end
                i32.const 3 i32.const 0 i32.const 32 i32.const 13 i32.const 0 i64.const 2 i64.const 0 i32.const 0 i32.const 200 call $open if unreachable end
                i32.const 200 i32.load i32.const 256 call $stat if unreachable end
                i32.const 288 i64.load i64.eqz if unreachable end
                i32.const 300 i32.const 400 i32.store i32.const 304 i32.const 4 i32.store
                i32.const 200 i32.load i32.const 300 i32.const 1 i32.const 308 call $read if unreachable end
                i32.const 400 i32.load i32.const 0x6d736100 i32.ne if unreachable end
                i32.const 200 i32.load call $close if unreachable end
                {CREATE_STATE}
                i32.const 300 i32.const 512 i32.store i32.const 304 i32.const 5 i32.store
                i32.const 200 i32.load i32.const 300 i32.const 1 i32.const 308 call $write if unreachable end
                i32.const 308 i32.load i32.const 5 i32.ne if unreachable end
                i32.const 200 i32.load i64.const 0 i32.const 0 i32.const 320 call $seek if unreachable end
                i32.const 300 i32.const 600 i32.store
                i32.const 200 i32.load i32.const 300 i32.const 1 i32.const 308 call $read if unreachable end
                i32.const 600 i32.load i32.const 512 i32.load i32.ne if unreachable end
                i32.const 604 i32.load8_u i32.const 111 i32.ne if unreachable end
                i32.const 200 i32.load call $close if unreachable end
                i32.const 5 i32.const 0 i32.const 64 i32.const 7 i32.const 1 i64.const 64 i64.const 0 i32.const 1 i32.const 200 call $open if unreachable end
                i32.const 300 i32.const 512 i32.store
                i32.const 200 i32.load i32.const 300 i32.const 1 i32.const 308 call $write if unreachable end
                i32.const 200 i32.load i32.const 300 i32.const 1 i32.const 308 call $write if unreachable end
                i32.const 200 i32.load i32.const 256 call $stat if unreachable end
                i32.const 288 i64.load i64.const 10 i64.ne if unreachable end
                i32.const 1 i32.const 300 i32.const 1 i32.const 308 call $write if unreachable end
                i32.const 2 i32.const 300 i32.const 1 i32.const 308 call $write if unreachable end
            "#
                ),
            );
            let report = gate(&output, true).unwrap();
            assert_eq!(report["host_bytes_used"][0], report["host_bytes_used"][1]);
            assert!(report["host_bytes_used"][0].as_u64().unwrap() > 0);
            // The default WAT path still refuses filesystem calls, even with
            // a module whose declared maximum fits the default memory bound.
            let small = wat::parse_str(r#"(module
                (import "wasi_snapshot_preview1" "fd_close" (func $f (param i32) (result i32)))
                (memory (export "memory") 1 2)
                (func (export "abi_alloc") (param i32) (result i32) i32.const 0)
                (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 6 call $f drop i32.const 0))"#).unwrap();
            assert!(gate(&small, false).is_err());
        }
        #[test]
        fn compiled_rejects_seed_dependent_files_and_stdio_without_logs() {
            for fd in ["i32.const 200 i32.load", "i32.const 1", "i32.const 2"] {
                let output = module(
                    FS_IMPORTS,
                    &format!(
                        r#"
                    {CREATE_STATE}
                    i32.const 512 local.get 4 i64.store
                    i32.const 300 i32.const 512 i32.store i32.const 304 i32.const 8 i32.store
                    {fd} i32.const 300 i32.const 1 i32.const 308 call $write if unreachable end
                "#
                    ),
                );
                let error = gate(&output, true).unwrap_err().to_string();
                assert!(error.contains("nondeterministic"), "{error}");
            }
        }
        #[test]
        fn compiled_refuses_ambient_imports_and_exit_even_zero() {
            for (name, signature, body) in [
                (
                    "random_get",
                    "(param i32 i32) (result i32)",
                    "i32.const 0 i32.const 8 call $f drop",
                ),
                (
                    "clock_time_get",
                    "(param i32 i64 i32) (result i32)",
                    "i32.const 0 i64.const 0 i32.const 0 call $f drop",
                ),
                (
                    "sock_shutdown",
                    "(param i32 i32) (result i32)",
                    "i32.const 0 i32.const 0 call $f drop",
                ),
                ("proc_exit", "(param i32)", "i32.const 0 call $f"),
            ] {
                let output = module(
                    &format!(r#"(import "wasi_snapshot_preview1" "{name}" (func $f {signature}))"#),
                    body,
                );
                assert!(gate(&output, true).is_err(), "{name}");
            }
        }

        struct Memory(Vec<u8>);
        impl GuestMemory for Memory {
            fn read(&self, ptr: u32, len: u32) -> EngineResult<Vec<u8>> {
                Ok(self.0[coglet_engine::guest_range(ptr, len, self.memory_len())?].to_vec())
            }
            fn write(&mut self, ptr: u32, bytes: &[u8]) -> EngineResult<()> {
                let range = coglet_engine::guest_range(ptr, bytes.len() as u32, self.memory_len())?;
                self.0[range].copy_from_slice(bytes);
                Ok(())
            }
            fn memory_len(&self) -> u64 {
                self.0.len() as u64
            }
        }
        fn budget(bytes: u64) -> StepBudget {
            StepBudget::new(10000, bytes, Instant::now() + Duration::from_secs(10)).unwrap()
        }
        fn open(
            host: &mut GateHost,
            memory: &mut Memory,
            root: u64,
            path: &str,
            flags: u64,
            rights: u64,
            append: u64,
        ) -> EngineResult<u32> {
            memory.write(0, path.as_bytes()).unwrap();
            host.open(
                &[root, 0, 0, path.len() as u64, flags, rights, 0, append, 200],
                memory,
            )
        }
        #[test]
        fn compiled_closed_implicit_descriptors_and_stdio_collisions() {
            let mut host = GateHost::new(b"pinned", true);
            let mut memory = Memory(vec![0; 4096]);
            let mut b = budget(10000);
            for fd in 0..6 {
                assert_eq!(
                    host.wasi("fd_close", &[fd], &mut memory, &mut b).unwrap(),
                    0
                );
                assert_eq!(
                    host.wasi("fd_close", &[fd], &mut memory, &mut b).unwrap(),
                    BADF
                );
                for op in ["fd_fdstat_get", "fd_filestat_get"] {
                    assert_eq!(
                        host.wasi(op, &[fd, 200], &mut memory, &mut b).unwrap(),
                        BADF
                    );
                }
                assert!(host.root(fd as u32).is_none());
            }
            assert_eq!(
                host.transfer("fd_read", &[0, 0, 0, 200], &mut memory, &mut b)
                    .unwrap(),
                BADF
            );
            assert_eq!(
                host.transfer("fd_write", &[1, 0, 0, 200], &mut memory, &mut b)
                    .unwrap(),
                BADF
            );
            assert_eq!(
                open(&mut host, &mut memory, 4, "state", 1, 64, 0).unwrap(),
                NOTCAPABLE
            );
            let mut host = GateHost::new(b"pinned", true);
            for (fd, path) in [(1, "/logs/stdout/child"), (2, "/logs/stderr/child")] {
                host.files.insert(path.into(), Vec::new());
                assert_eq!(
                    host.transfer("fd_write", &[fd, 0, 0, 200], &mut memory, &mut b)
                        .unwrap(),
                    20
                );
            }
        }
        #[test]
        fn compiled_mount_permissions_paths_and_descriptor_rights() {
            let mut host = GateHost::new(b"pinned", true);
            let mut memory = Memory(vec![0; 4096]);
            for path in [
                "../escape",
                "/etc/passwd",
                "a//b",
                "a/./b",
                "a/../b",
                ".GiT/config",
                "a\\b",
                "nul\0x",
                "x/",
                "inbox.jsonl",
                "inbox.jsonl/x",
                "runtime",
                "runtime/heard.cbor",
                "runtime/work-clock.json",
            ] {
                assert_eq!(
                    open(&mut host, &mut memory, 4, path, 1, 64, 0),
                    Ok(NOTCAPABLE),
                    "{path:?}"
                );
            }
            assert_eq!(
                open(&mut host, &mut memory, 3, "bin/step.wasm", 8, 64, 0),
                Ok(NOTCAPABLE)
            );
            assert_eq!(
                open(&mut host, &mut memory, 5, "session", 1, 64, 0),
                Ok(NOTCAPABLE)
            );
            assert_eq!(
                open(&mut host, &mut memory, 5, "events.jsonl", 1, 64, 1),
                Ok(NOTCAPABLE)
            );
            assert_eq!(open(&mut host, &mut memory, 4, "state", 1, 2, 0), Ok(0));
            let fd = get32(&memory, 200).unwrap() as u64;
            assert_eq!(
                host.wasi("fd_write", &[fd, 0, 0, 300], &mut memory, &mut budget(100)),
                Ok(NOTCAPABLE)
            );
            assert_eq!(open(&mut host, &mut memory, 5, "session", 1, 64, 1), Ok(0));
            let fd = get32(&memory, 200).unwrap() as u64;
            assert_eq!(
                host.wasi(
                    "fd_pwrite",
                    &[fd, 0, 0, 0, 300],
                    &mut memory,
                    &mut budget(100)
                ),
                Ok(NOTCAPABLE)
            );
            assert_eq!(
                host.wasi(
                    "fd_filestat_set_size",
                    &[fd, 0],
                    &mut memory,
                    &mut budget(100)
                ),
                Ok(NOTCAPABLE)
            );
            assert_eq!(host.files["/code/bin/step.wasm"], b"pinned");
            assert_eq!(host.files.len(), 3);
        }
        #[test]
        fn compiled_bounds_files_descriptors_and_host_only_growth_before_allocation() {
            let mut memory = Memory(vec![0; 4096]);
            let mut host = GateHost::new(b"pinned", true);
            open(&mut host, &mut memory, 4, "state", 1, 66, 0).unwrap();
            let fd = get32(&memory, 200).unwrap() as u64;
            assert_eq!(
                host.wasi(
                    "fd_filestat_set_size",
                    &[fd, 101],
                    &mut memory,
                    &mut budget(100)
                ),
                Err(Error::HostBytesExhausted)
            );
            assert_eq!(
                host.wasi(
                    "fd_filestat_set_size",
                    &[fd, u64::MAX],
                    &mut memory,
                    &mut budget(u64::MAX)
                ),
                Err(Error::HostBytesExhausted)
            );
            host.wasi("fd_seek", &[fd, 101, 0, 300], &mut memory, &mut budget(100))
                .unwrap();
            put32(&mut memory, 400, 512).unwrap();
            put32(&mut memory, 404, 1).unwrap();
            assert_eq!(
                host.wasi(
                    "fd_write",
                    &[fd, 400, 1, 500],
                    &mut memory,
                    &mut budget(100)
                ),
                Err(Error::HostBytesExhausted)
            );
            assert!(host.files["/data/state"].is_empty());
            // Closing each fd must not avoid the distinct-file bound.
            host.fds.clear();
            for i in 2..MAX_FILES {
                assert_eq!(
                    open(&mut host, &mut memory, 4, &format!("f{i}"), 1, 64, 0),
                    Ok(0)
                );
                host.fds.clear();
            }
            assert_eq!(
                open(&mut host, &mut memory, 4, "overflow", 1, 64, 0),
                Err(Error::HostBytesExhausted)
            );
            for _ in 0..MAX_FDS {
                assert_eq!(open(&mut host, &mut memory, 4, "state", 0, 2, 0), Ok(0));
            }
            assert_eq!(
                open(&mut host, &mut memory, 4, "state", 0, 2, 0),
                Err(Error::HostBytesExhausted)
            );
            assert!(host.logs.is_empty());
        }
        #[test]
        fn compiled_refuses_effects_and_seed_dependent_observations() {
            for effect in ["emit", "timer", "llm"] {
                assert!(gate(&module(&format!(r#"(import "coglet_v0" "{effect}" (func $f (param i32 i32) (result i32)))"#),
                    "i32.const 0 i32.const 0 call $f drop"), true).is_err());
            }
            let log = r#"(import "coglet_v0" "log" (func $f (param i32 i32) (result i32)))"#;
            assert!(
                gate(
                    &module(
                        log,
                        "i32.const 0 local.get 4 i64.store i32.const 0 i32.const 8 call $f drop"
                    ),
                    true
                )
                .is_err()
            );
            assert!(
                gate(
                    &module("", "local.get 4 i64.eqz if i32.const 0 drop end"),
                    true
                )
                .is_err()
            );
            assert!(gate(&module("", "loop br 0 end"), true).is_err());
        }
    }
}
