//! Test-only restricted WASI overlay adapted from guest-rust's reference_conformance
//! adapter. No ambient filesystem is exposed to either engine.
use coglet_engine::{Error, GuestMemory, Host, Result, StepBudget};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const WASI: &str = "wasi_snapshot_preview1";
const BADF: u32 = 8;
const NOENT: u32 = 44;
const DENIED: u32 = 76;
fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
fn valid_path(p: &str) -> bool {
    p.starts_with('/')
        && !p.contains('\\')
        && !p.chars().any(|c| c.is_control())
        && p[1..].split('/').all(|c| !matches!(c, "" | "." | ".."))
        && ["/code/", "/data/", "/logs/"]
            .iter()
            .any(|m| p.starts_with(m))
}
fn writable(p: &str) -> bool {
    p.starts_with("/data/") && p != "/data/inbox.jsonl" && p != "/data/runtime/heard.cbor"
}
#[derive(Clone)]
struct Descriptor {
    path: String,
    position: usize,
    read: bool,
    write: bool,
    append: bool,
}
pub struct Overlay {
    pub files: BTreeMap<String, Vec<u8>>,
    pub calls: Vec<Value>,
    /// Every `llm` import attempt, including refused ones (which `calls` omits).
    pub llm_attempts: usize,
    result: u32,
    descriptors: BTreeMap<u32, Descriptor>,
    next_fd: u32,
}
fn word(args: &[u64], n: usize) -> Result<u32> {
    u32::try_from(*args.get(n).ok_or(Error::InvalidArgument)?).map_err(|_| Error::InvalidPointer)
}
fn put32(m: &mut dyn GuestMemory, p: u32, n: u32) -> Result<()> {
    m.write(p, &n.to_le_bytes())
}
fn get32(m: &dyn GuestMemory, p: u32) -> Result<u32> {
    Ok(u32::from_le_bytes(
        m.read(p, 4)?
            .try_into()
            .map_err(|_| Error::InvalidPointer)?,
    ))
}
fn plus(p: u32, n: u32) -> Result<u32> {
    p.checked_add(n).ok_or(Error::InvalidPointer)
}
impl Host for Overlay {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        a: &[u64],
        m: &mut dyn GuestMemory,
        budget: &mut StepBudget,
    ) -> Result<u32> {
        budget.check_deadline()?;
        if module == "coglet_v0" && matches!(name, "timer" | "emit" | "llm" | "log") && a.len() == 2
        {
            let bytes = m.read(word(a, 0)?, word(a, 1)?)?;
            self.llm_attempts += usize::from(name == "llm");
            let result = if name == "llm" { self.result } else { 0 };
            if result == 0 {
                self.calls
                    .push(json!({"op":name,"argument_hex":hex(&bytes)}));
            }
            return Ok(result);
        }
        if module != WASI {
            return Err(Error::UnqualifiedModule);
        }
        let fd = word(a, 0)?;
        match name {
            "args_get" | "environ_get" => Ok(0),
            "args_sizes_get" | "environ_sizes_get" => {
                put32(m, fd, 0)?;
                put32(m, word(a, 1)?, 0)?;
                Ok(0)
            }
            "fd_prestat_get" => {
                if !(3..=5).contains(&fd) {
                    return Ok(BADF);
                }
                let mut stat = [0; 8];
                stat[4..].copy_from_slice(&5u32.to_le_bytes());
                m.write(word(a, 1)?, &stat)?;
                Ok(0)
            }
            "fd_prestat_dir_name" => {
                let path = match fd {
                    3 => b"/code",
                    4 => b"/data",
                    5 => b"/logs",
                    _ => return Ok(BADF),
                };
                if word(a, 2)? < path.len() as u32 {
                    return Ok(28);
                }
                m.write(word(a, 1)?, path)?;
                Ok(0)
            }
            "path_open" => {
                let root = match fd {
                    3 => "/code",
                    4 => "/data",
                    5 => "/logs",
                    _ => return Ok(BADF),
                };
                let raw = m.read(word(a, 2)?, word(a, 3)?)?;
                let Ok(relative) = std::str::from_utf8(&raw) else {
                    return Ok(28);
                };
                let path = format!("{root}/{relative}");
                if !valid_path(&path) {
                    return Ok(DENIED);
                }
                let flags = word(a, 4)?;
                let rights = *a.get(5).ok_or(Error::InvalidArgument)?;
                let read = rights & 2 != 0;
                let write = rights & 64 != 0;
                let append = word(a, 7)? & 1 != 0;
                let create = flags & 1 != 0;
                let truncate = flags & 8 != 0;
                if (write || create || truncate)
                    && !(writable(&path) || (path.starts_with("/logs/") && append && !truncate))
                {
                    return Ok(DENIED);
                }
                if flags & 2 != 0 {
                    return Ok(54);
                } // regular files only
                if create && flags & 4 != 0 && self.files.contains_key(&path) {
                    return Ok(20);
                }
                if !self.files.contains_key(&path) && !create {
                    return Ok(NOENT);
                }
                // Validate the output address before mutating the overlay.
                m.read(word(a, 8)?, 4)?;
                if truncate || !self.files.contains_key(&path) {
                    self.files.insert(path.clone(), Vec::new());
                }
                let new = self.next_fd;
                self.next_fd = new.checked_add(1).ok_or(Error::MemoryExhausted)?;
                self.descriptors.insert(
                    new,
                    Descriptor {
                        path,
                        position: 0,
                        read,
                        write,
                        append,
                    },
                );
                put32(m, word(a, 8)?, new)?;
                Ok(0)
            }
            "fd_close" => Ok(if self.descriptors.remove(&fd).is_some() {
                0
            } else {
                BADF
            }),
            "fd_filestat_get" => {
                let Some(d) = self.descriptors.get(&fd) else {
                    return Ok(BADF);
                };
                let mut stat = [0; 64];
                stat[16] = 4;
                stat[32..40].copy_from_slice(&(self.files[&d.path].len() as u64).to_le_bytes());
                m.write(word(a, 1)?, &stat)?;
                Ok(0)
            }
            "fd_fdstat_get" => {
                let mut stat = [0; 24];
                if (3..=5).contains(&fd) {
                    stat[0] = 3;
                    stat[8..16].copy_from_slice(&(1u64 << 13).to_le_bytes()); // path_open
                    let read_rights = 2u64 | 4 | 32 | 128 | (1 << 21);
                    let rights = read_rights | if fd == 3 { 0 } else { 1 | 16 | 64 };
                    stat[16..24].copy_from_slice(&rights.to_le_bytes());
                } else if let Some(d) = self.descriptors.get(&fd) {
                    stat[0] = 4;
                    stat[2] = u8::from(d.append);
                    stat[8..16].copy_from_slice(
                        &((if d.read { 2u64 } else { 0 }) | (if d.write { 64 } else { 0 }))
                            .to_le_bytes(),
                    );
                } else {
                    return Ok(BADF);
                }
                m.write(word(a, 1)?, &stat)?;
                Ok(0)
            }
            "fd_read" | "fd_write" => {
                let writing = name == "fd_write";
                if fd == 0 && !writing {
                    put32(m, word(a, 3)?, 0)?;
                    return Ok(0);
                }
                let mut d = if writing && (fd == 1 || fd == 2) {
                    Descriptor {
                        path: format!("/logs/{}", if fd == 1 { "stdout" } else { "stderr" }),
                        position: 0,
                        read: false,
                        write: true,
                        append: true,
                    }
                } else if let Some(d) = self.descriptors.get(&fd) {
                    d.clone()
                } else {
                    return Ok(BADF);
                };
                if (writing && !d.write) || (!writing && !d.read) {
                    return Ok(DENIED);
                }
                let vectors = word(a, 1)?;
                let n = word(a, 2)?;
                if n > 1024 {
                    return Ok(28);
                }
                let mut total = 0u32;
                for i in 0..n {
                    let v = plus(vectors, i * 8)?;
                    let p = get32(m, v)?;
                    let len = get32(m, plus(v, 4)?)?;
                    if writing {
                        let bytes = m.read(p, len)?;
                        let file = self.files.entry(d.path.clone()).or_default();
                        if d.append {
                            d.position = file.len();
                        }
                        let end = d
                            .position
                            .checked_add(bytes.len())
                            .ok_or(Error::MemoryExhausted)?;
                        if end > 4 * 1024 * 1024 {
                            return Ok(51);
                        }
                        file.resize(file.len().max(end), 0);
                        file[d.position..end].copy_from_slice(&bytes);
                        d.position = end;
                        total = total.checked_add(len).ok_or(Error::InvalidArgument)?;
                    } else {
                        let file = &self.files[&d.path];
                        let start = d.position.min(file.len());
                        let count = (len as usize).min(file.len() - start);
                        m.write(p, &file[start..start + count])?;
                        d.position += count;
                        total = total
                            .checked_add(count as u32)
                            .ok_or(Error::InvalidArgument)?;
                        if count < len as usize {
                            break;
                        }
                    }
                }
                if fd > 5 {
                    self.descriptors.insert(fd, d);
                }
                put32(m, word(a, 3)?, total)?;
                Ok(0)
            }
            "fd_seek" => {
                let Some(d) = self.descriptors.get_mut(&fd) else {
                    return Ok(BADF);
                };
                let offset = *a.get(1).ok_or(Error::InvalidArgument)? as i64;
                let base = match word(a, 2)? {
                    0 => 0,
                    1 => d.position as i128,
                    2 => self.files[&d.path].len() as i128,
                    _ => return Ok(28),
                };
                let pos = base + offset as i128;
                if !(0..=self.files[&d.path].len() as i128).contains(&pos) {
                    return Ok(28);
                }
                d.position = pos as usize;
                m.write(word(a, 3)?, &(d.position as u64).to_le_bytes())?;
                Ok(0)
            }
            "fd_sync" | "fd_datasync" | "fd_advise" => Ok(if self.descriptors.contains_key(&fd) {
                0
            } else {
                BADF
            }),
            "proc_exit" => Err(Error::GuestExit(fd)),
            _ => Err(Error::UnqualifiedModule),
        }
    }
}
impl Overlay {
    pub fn new(files: BTreeMap<String, Vec<u8>>, refuse: bool) -> Self {
        Self {
            files,
            calls: vec![],
            llm_attempts: 0,
            result: if refuse { 3 } else { 0 },
            descriptors: BTreeMap::new(),
            next_fd: 6,
        }
    }
}
