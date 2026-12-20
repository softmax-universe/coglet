//! Durable, checkpoint-external sharing generations for trusted native owners.
//!
//! Keep the journal outside every checkpoint/fork tree. Use `create` ONLY for a
//! new memory domain and `open` on restart (missing/corrupt journals fail closed).
//! The owner supplies a stable, globally distinct domain ID; never reuse it or
//! roll back/copy the journal. This is not authentication of untrusted imports.
//! Grants may be checkpointed; the journal must not be. Every authorization
//! rereads the locked journal, including across independently opened handles.
//! No runtime/CAOS wiring is implied: embeddings must check at publication time.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::{MAX_ID_BYTES, MAX_RECORDS};

/// Finite append budget; exhaustion refuses mutations, never resets generations.
pub const MAX_JOURNAL_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Invalid,
    Corrupt,
    Revoked,
    WrongDomain,
    Limit,
    Exhausted,
    /// An uncertain write/sync means this handle may no longer be used.
    Poisoned,
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

type Scope = (String, String);

/// A checkpointable generation binding, NOT an admission credential. Only the
/// trusted embedding may admit grants or deserialize checkpoint data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    domain: String,
    owner: String,
    scope: String,
    counter: u64,
}

impl Grant {
    pub fn counter(&self) -> u64 {
        self.counter
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u32,
    domain: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    owner: String,
    scope: String,
    counter: u64,
}

/// Deliberately not Clone or serializable; never part of memory snapshots.
/// OS file locks serialize all cooperating handles/processes. Do not unlink or
/// replace an open journal (that would split the lock domain).
pub struct Revocations {
    file: File,
    domain: String,
    poisoned: bool,
}

impl Revocations {
    /// Explicit first initialization. Existing paths are NEVER truncated.
    /// A failed initialization leaves a fail-closed file, not a resettable one.
    pub fn create(path: impl AsRef<Path>, domain: &str) -> Result<Self, Error> {
        if !valid_id(domain) {
            return Err(Error::Invalid);
        }
        let path = path.as_ref();
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create_new(true)
            .open(path)?;
        file.lock()?;
        let mut ledger = Self {
            file,
            domain: domain.to_owned(),
            poisoned: false,
        };
        let result = ledger.append(&Header {
            version: 1,
            domain: domain.to_owned(),
        });
        // Persist the directory entry too, so a successful create survives restart.
        #[cfg(unix)]
        let result = result.and_then(|()| {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            File::open(parent)?.sync_all()?;
            Ok(())
        });
        ledger.file.unlock()?;
        result?;
        Ok(ledger)
    }

    /// Restart path. Never creates a missing journal or accepts another domain.
    pub fn open(path: impl AsRef<Path>, domain: &str) -> Result<Self, Error> {
        if !valid_id(domain) {
            return Err(Error::Invalid);
        }
        let mut ledger = Self {
            file: OpenOptions::new().read(true).append(true).open(path)?,
            domain: domain.to_owned(),
            poisoned: false,
        };
        ledger.with_locked(|this, _| Ok(this.domain.clone()))?;
        Ok(ledger)
    }

    /// Trusted owner admission. Reissuing consent uses the CURRENT generation;
    /// it never refreshes old checkpoint bindings. New scopes start at zero.
    pub fn grant(&mut self, owner: &str, scope: &str) -> Result<Grant, Error> {
        if !valid_id(owner) || !valid_id(scope) {
            return Err(Error::Invalid);
        }
        self.with_locked(|this, epochs| {
            let key = (owner.to_owned(), scope.to_owned());
            let counter = match epochs.get(&key) {
                Some(counter) => *counter,
                None => {
                    if epochs.len() == MAX_RECORDS {
                        return Err(Error::Limit);
                    }
                    this.append(&Entry {
                        owner: key.0,
                        scope: key.1,
                        counter: 0,
                    })?;
                    0
                }
            };
            Ok(Grant {
                domain: this.domain.clone(),
                owner: owner.to_owned(),
                scope: scope.to_owned(),
                counter,
            })
        })
    }

    /// Durably increment before returning success. Unknown scopes are refused.
    pub fn revoke(&mut self, owner: &str, scope: &str) -> Result<u64, Error> {
        self.with_locked(|this, epochs| {
            let old = epochs
                .get(&(owner.to_owned(), scope.to_owned()))
                .ok_or(Error::Invalid)?;
            let counter = old.checked_add(1).ok_or(Error::Exhausted)?;
            this.append(&Entry {
                owner: owner.to_owned(),
                scope: scope.to_owned(),
                counter,
            })?;
            Ok(counter)
        })
    }

    /// Recheck ALL inherited bindings under one lock. Empty provenance refuses.
    /// The result is point-in-time only: serialize publication with revocation
    /// in the embedding owner, not by caching this answer in checkpoint state.
    pub fn authorize(&mut self, grants: &[Grant]) -> Result<(), Error> {
        self.with_locked(|this, epochs| {
            if grants.is_empty() {
                return Err(Error::Revoked);
            }
            for grant in grants {
                if grant.domain != this.domain {
                    return Err(Error::WrongDomain);
                }
                if epochs.get(&(grant.owner.clone(), grant.scope.clone())) != Some(&grant.counter) {
                    return Err(Error::Revoked);
                }
            }
            Ok(())
        })
    }

    fn with_locked<T>(
        &mut self,
        operation: impl FnOnce(&mut Self, BTreeMap<Scope, u64>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        self.file.lock()?;
        let result = self.load().and_then(|epochs| operation(self, epochs));
        if let Err(error) = self.file.unlock() {
            self.poisoned = true;
            return Err(Error::Io(error));
        }
        result
    }

    fn load(&mut self) -> Result<BTreeMap<Scope, u64>, Error> {
        self.file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut self.file)
            .take(MAX_JOURNAL_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_JOURNAL_BYTES {
            return Err(Error::Limit);
        }
        if bytes.last() != Some(&b'\n') {
            return Err(Error::Corrupt);
        }
        let mut lines = bytes[..bytes.len() - 1].split(|b| *b == b'\n');
        let header: Header = serde_json::from_slice(lines.next().ok_or(Error::Corrupt)?)
            .map_err(|_| Error::Corrupt)?;
        if header.version != 1 || !valid_id(&header.domain) {
            return Err(Error::Corrupt);
        }
        if header.domain != self.domain {
            return Err(Error::WrongDomain);
        }
        let mut epochs: BTreeMap<Scope, u64> = BTreeMap::new();
        for line in lines {
            let entry: Entry = serde_json::from_slice(line).map_err(|_| Error::Corrupt)?;
            if !valid_id(&entry.owner) || !valid_id(&entry.scope) {
                return Err(Error::Corrupt);
            }
            let key = (entry.owner, entry.scope);
            match epochs.get(&key) {
                Some(old) if old.checked_add(1) == Some(entry.counter) => (),
                None if entry.counter == 0 && epochs.len() < MAX_RECORDS => (),
                _ => return Err(Error::Corrupt),
            }
            epochs.insert(key, entry.counter);
        }
        Ok(epochs)
    }

    fn append(&mut self, value: &impl Serialize) -> Result<(), Error> {
        let mut bytes = serde_json::to_vec(value).map_err(|_| Error::Invalid)?;
        bytes.push(b'\n');
        if self.file.metadata()?.len() + bytes.len() as u64 > MAX_JOURNAL_BYTES {
            return Err(Error::Exhausted);
        }
        if let Err(error) = self
            .file
            .write_all(&bytes)
            .and_then(|()| self.file.sync_all())
        {
            self.poisoned = true;
            return Err(Error::Io(error));
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES
}
