//! Explicit volatile custody for a host with its own commit protocol.
use super::*;

impl DurableStore {
    /// Create a fileless working store. This is NOT durable: the host must
    /// persist exported frames before releasing effects or acknowledging inputs.
    /// No default constructor or device selects this mode.
    pub fn disposable() -> Self {
        Self::recover_frames(
            &mut std::io::Cursor::new(&[]),
            records::Journal::default(),
            true,
        )
        .expect("empty frame stream")
        .0
    }

    /// Adopt a complete length-prefixed WAL stream, not an ABI journal. Uses
    /// ordinary recovery's checksum, record, delta and log validation. Service
    /// construction must additionally validate trusted setup and history.
    /// A torn tail is refused, never repaired or guessed.
    pub fn adopt_disposable(frames: Arc<[u8]>) -> Result<Self> {
        if frames.is_empty() {
            return Err("incomplete historical WAL".into());
        }
        let (mut store, complete) = Self::recover_frames(
            &mut std::io::Cursor::new(frames.as_ref()),
            records::Journal::default(),
            true,
        )?;
        if complete != frames.len() as u64 || store.state.is_none() {
            return Err("incomplete historical WAL".into());
        }
        store.disposable = Some(vec![frames]);
        Ok(store)
    }

    /// Exact retained WAL bytes, including adoption bytes and subsequent frames.
    /// This does not export the ABI journal (use `export_journal` for that).
    pub fn export_frames(&self, mut output: impl Write) -> Result<()> {
        let frames = self.disposable.as_ref().ok_or("not a disposable store")?;
        self.require_writer()?;
        if self.poisoned {
            return Err("WAL requires recovery".into());
        }
        for frame in frames {
            output.write_all(frame).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Transfer exact retained bytes without copying. After the host has
    /// published these in its own durable commit it can drop them, avoiding a
    /// second retained encoding of bootstrap Wasm/files. Subsequent calls return
    /// only newly appended frames. Dropping unpersisted bytes loses recovery;
    /// this API supplies no durability, acknowledgement or effect-release gate.
    pub fn take_frames(&mut self) -> Result<Vec<Arc<[u8]>>> {
        self.require_writer()?;
        if self.poisoned {
            return Err("WAL requires recovery".into());
        }
        Ok(std::mem::take(
            self.disposable.as_mut().ok_or("not a disposable store")?,
        ))
    }
}
