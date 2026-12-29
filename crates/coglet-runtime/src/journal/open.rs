//! File custody and shared frame recovery.
use super::*;

impl DurableStore {
    pub(super) fn open_mode(
        path: &Path,
        strict: bool,
        pending: bool,
        create: bool,
        reserved_empty: bool,
    ) -> Result<Self> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(!strict)
            .create(!strict && !pending)
            .truncate(false);
        #[cfg(unix)]
        if strict || pending {
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
        }
        #[cfg(unix)]
        options.mode(0o600);
        let (file, created) = if pending && create {
            match options.create_new(true).open(path) {
                Ok(file) => (file, true),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (
                    options
                        .create_new(false)
                        .open(path)
                        .map_err(|e| e.to_string())?,
                    false,
                ),
                Err(e) => return Err(e.to_string()),
            }
        } else {
            (options.open(path).map_err(|e| e.to_string())?, false)
        };
        if pending && !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("WAL is not a regular file".into());
        }
        if strict {
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() == 0 {
                return Err("incomplete historical WAL".into());
            }
        }
        // Wasm has no advisory locks. Its host must open the backing file
        // exclusively, or keep it to itself in memory.
        #[cfg(not(target_family = "wasm"))]
        file.try_lock()
            .map_err(|e| format!("WAL already owned: {e}"))?;
        let mut file = LockedFile(file);
        // Also persist a newly created directory entry before admitting work.
        file.sync_all().map_err(|e| e.to_string())?;
        File::open(path.parent().ok_or("WAL needs a parent directory")?)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| e.to_string())?;
        let journal = if strict {
            records::Journal::default()
        } else {
            records::Journal::beside(path)
        };
        let (mut store, complete) = Self::recover_frames(&mut *file, journal, pending)?;
        if strict {
            if file.metadata().map_err(|e| e.to_string())?.len() != complete
                || store.state.is_none()
            {
                return Err("incomplete historical WAL".into());
            }
        } else if pending {
            if !created
                && store.state.is_none()
                && (!reserved_empty || file.metadata().map_err(|e| e.to_string())?.len() != 0)
            {
                return Err("incomplete original WAL; cannot adopt interrupted bootstrap".into());
            }
        } else {
            file.set_len(complete)
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
        }
        file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        store.file = Some(file);
        store.disposable = None;
        store.pending_repair = pending.then_some(complete);
        Ok(store)
    }
    /// Decode exactly the same frames for file-backed and disposable admission.
    pub(super) fn recover_frames(
        file: &mut (impl Read + Seek),
        mut journal: records::Journal,
        pending: bool,
    ) -> Result<(Self, u64)> {
        let mut state = None;
        let mut initial_state = None;
        let mut raw_records = journal.exact();
        let mut db_artifacts_hashes = Vec::new();
        let mut previous = Value::Null;
        let mut complete = 0;
        let mut logs = crate::log_stream::LogStream::new();
        #[cfg(feature = "private-ownership-foundation")]
        let mut private_log_records = Vec::new();
        loop {
            let mut header = [0u8; 4];
            // read_exact doesn't distinguish clean EOF from partial header; both
            // recover to the last complete commit, never a guessed transaction.
            match file.read_exact(&mut header) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.to_string()),
            }
            let n = u32::from_be_bytes(header) as usize;
            if n == 0 || n > MAX_TRANSACTION {
                return Err("invalid WAL transaction length".into());
            }
            let mut raw = vec![0; n];
            match file.read_exact(&mut raw) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.to_string()),
            }
            let decoded = coglet_types::decode_profile(&raw)?;
            let V::Map(mut entries) = decoded else {
                return Err("WAL transaction is not a map".into());
            };
            let is_text = |k: &V, name: &str| matches!(k, V::Text(t) if t == name);
            let db_record = match entries.iter().position(|(k, _)| is_text(k, "db_record")) {
                Some(i) => match entries.remove(i).1 {
                    V::Text(hex_text) => Some(hex_text),
                    _ => return Err("WAL database record is not hex text".into()),
                },
                None => None,
            };
            let db_artifacts_hash = match entries
                .iter()
                .position(|(k, _)| is_text(k, "db_artifacts_hash"))
            {
                Some(i) => match entries.remove(i).1 {
                    V::Text(hash)
                        if hash.len() == 64
                            && hash
                                .bytes()
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
                    {
                        Some(hash)
                    }
                    _ => return Err("invalid WAL database artifacts hash".into()),
                },
                None => None,
            };
            if db_artifacts_hash.is_some() && db_record.is_none() {
                return Err("WAL artifacts receipt without database record".into());
            }
            let log_delta = match entries.iter().position(|(k, _)| is_text(k, "log_stream")) {
                Some(i) => match entries.remove(i).1 {
                    V::Text(text) => Some(text),
                    _ => return Err("WAL log stream delta is not text".into()),
                },
                None => None,
            };
            let modern = match entries
                .iter()
                .position(|(k, _)| is_text(k, "log_stream_version"))
            {
                Some(i) => match entries.remove(i).1 {
                    V::Text(version) if version == crate::log_stream::VERSION => true,
                    _ => return Err("unsupported WAL log stream version".into()),
                },
                None => false,
            };
            if log_delta.is_some() && !modern {
                return Err("WAL log stream delta without the version marker".into());
            }
            if logs.active() && !modern {
                return Err("WAL frame after log stream activation lacks the marker".into());
            }
            if log_delta.as_deref() == Some("") {
                return Err("WAL log stream delta is empty".into());
            }
            let record_delta = entries
                .iter()
                .position(|(k, _)| is_text(k, snapshot::KEY) || is_text(k, snapshot::CHAINED_KEY))
                .map(|i| entries.remove(i));
            let mut transaction: Value = V::Map(entries.clone())
                .deserialized()
                .map_err(|e| e.to_string())?;
            let object = transaction
                .as_object_mut()
                .ok_or("WAL transaction is not a map")?;
            if object.len() != 4 {
                return Err("unexpected WAL fields".into());
            }
            let hash = object.remove("hash").ok_or("missing WAL checksum")?;
            if record_delta.is_some() && (!modern || db_record.is_some()) {
                return Err("invalid WAL journal delta".into());
            }
            let expected = if db_record.is_some() || modern {
                let mut unhashed = entries;
                unhashed.retain(|(k, _)| !is_text(k, "hash"));
                unhashed.extend(record_delta.clone());
                if let Some(hex_text) = &db_record {
                    unhashed.push((V::Text("db_record".into()), V::Text(hex_text.clone())));
                }
                if let Some(hash) = &db_artifacts_hash {
                    unhashed.push((V::Text("db_artifacts_hash".into()), V::Text(hash.clone())));
                }
                if modern {
                    unhashed.push((
                        V::Text("log_stream_version".into()),
                        V::Text(crate::log_stream::VERSION.into()),
                    ));
                }
                if let Some(text) = &log_delta {
                    unhashed.push((V::Text("log_stream".into()), V::Text(text.clone())));
                }
                digest(&coglet_types::encode_profile(&V::Map(unhashed))?)
            } else {
                digest(&cbor(&transaction)?)
            };
            if transaction.get("previous") != Some(&previous) || hash != Value::String(expected) {
                return Err("WAL checksum/chain mismatch".into());
            }
            // Verify the original physical frame BEFORE reconstructing state.
            // The hash binds both the delta and its exact predecessor. Never
            // rewrite committed bytes, ABI records or the initial trust basis.
            let deltas = [
                (state_delta::KEY, None),
                (state_delta::STAGED_KEY, Some(Basis::Files)),
                (state_delta::CHAINED_KEY, Some(Basis::Chain)),
            ];
            let mut found = deltas
                .iter()
                .filter_map(|(key, against)| Some((*key, *against, transaction.get(key)?)));
            if let Some((key, against, delta)) = found.next() {
                if !modern || transaction.get("state").is_some() || found.next().is_some() {
                    return Err("invalid WAL state delta frame".into());
                }
                let basis = state.as_ref().ok_or("WAL delta without a predecessor")?;
                let recovered = match against {
                    Some(against) => state_delta::apply_staged(basis, delta, against)?,
                    None => state_delta::apply(basis, delta)?,
                };
                let object = transaction.as_object_mut().unwrap();
                object.remove(key);
                object.insert("state".into(), recovered);
            }
            if let Some((key, delta)) = record_delta {
                if !transaction["journal"].is_null() {
                    return Err("WAL journal delta alongside record".into());
                }
                let delta = project(&delta, 0)?;
                let mut record = state_delta::apply_compact(
                    &snapshot::record_basis(&transaction["state"]),
                    &delta,
                )?;
                if let Some(changes) = record.get_mut("boundary") {
                    state_delta::boundary_fields(
                        changes,
                        &transaction["state"]["runtime"]["files"],
                        true,
                        match is_text(&key, snapshot::CHAINED_KEY) {
                            true => Basis::Chain,
                            false => Basis::Files,
                        },
                    )?;
                }
                transaction["journal"] = record;
            }
            let record = transaction.get("journal").ok_or("missing WAL journal")?;
            if log_delta.is_some() && record.is_null() && db_record.is_none() {
                return Err("WAL log stream delta without a journal record".into());
            }
            let delta = crate::log_stream::Delta::from_bytes(
                log_delta.as_deref().unwrap_or("").as_bytes(),
            )?;
            // Frames before activation are legacy custody: their /logs bytes
            // were never ordered, so nothing is verified or fabricated for
            // them. Every frame from activation on must exactly explain its
            // /logs change (prefix and appended bytes), even with no entries.
            if modern {
                crate::log_stream::verify_growth(
                    state.as_ref(),
                    transaction.get("state").ok_or("missing WAL state")?,
                    &delta.entries,
                )?;
            }
            logs.adopt(&delta, modern);
            if let Some(hex_text) = db_record {
                let bytes = hex::decode(&hex_text).map_err(|e| e.to_string())?;
                if hex::encode(&bytes) != hex_text {
                    return Err("WAL database record is not canonical hex".into());
                }
                if !record.is_null() {
                    return Err("WAL database frame also carries a JSON record".into());
                }
                let profile = crate::ContractProfile::from_setup(&transaction["state"])?;
                let projection = crate::hash_upgrade::historical_scope(true, || {
                    database_projection_with_profile(&bytes, profile)
                })?;
                if db_artifacts_hash.is_some() && projection["status"] != "committed" {
                    return Err("WAL artifacts receipt on non-committed record".into());
                }
                journal.push(projection);
                raw_records.push(Some(&bytes));
                db_artifacts_hashes.push(db_artifacts_hash);
            } else if !record.is_null() {
                let profile = crate::ContractProfile::from_setup(&transaction["state"])?;
                crate::hash_upgrade::historical_scope(true, || validate_record(record, profile))?;
                journal.push(record.clone());
                raw_records.push(None);
                db_artifacts_hashes.push(None);
            }
            #[cfg(feature = "private-ownership-foundation")]
            if !delta.is_empty() {
                // Nonempty deltas require a journal above. Retain its positional
                // identity; numeric step IDs alone repeat across code cuts.
                private_log_records.push((logs.highwater(), journal.len() - 1));
            }
            state = Some(transaction.get("state").ok_or("missing WAL state")?.clone());
            if initial_state.is_none() && pending {
                initial_state = state.clone();
            }
            previous = hash;
            complete = file.stream_position().map_err(|e| e.to_string())?;
        }
        Ok((
            Self {
                file: None,
                disposable: Some(Vec::new()),
                state: state.map(Arc::new),
                initial_state,
                pending_repair: None,
                journal,
                raw: raw_records,
                db_artifacts_hashes: Arc::new(db_artifacts_hashes),
                previous,
                poisoned: false,
                min_delta: state_delta::MIN_DELTA,
                chain: false,
                logs: Arc::new(logs),
                #[cfg(feature = "private-ownership-foundation")]
                private_log_records: Arc::new(private_log_records),
                phase: None,
                #[cfg(test)]
                before_commit: None,
                #[cfg(test)]
                before_repair: None,
                #[cfg(all(test, feature = "native-engine"))]
                during_encode: None,
                #[cfg(all(test, feature = "native-engine"))]
                during_sync: None,
            },
            complete,
        ))
    }
}
