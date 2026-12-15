//! Guarded management transfer operations.
use super::*;

impl ManageStream<'_> {
    /// Install stream-wide publication custody before sampling any tail data.
    /// Sticky through terminal/error delivery and FIN acknowledgment. This is a
    /// local handler hook, not a request field or a new protocol method.
    pub fn guard_tail(
        &mut self,
        publication: Arc<dyn ReplyPublication>,
    ) -> Result<(), ManageError> {
        if self.started || self.request["method"] != "manage.tail_log" || self.send.1.is_some() {
            return Err(error("not an unused tail stream").into());
        }
        let send = self.send.0.take().ok_or_else(|| error("stream custody"))?;
        self.send.1 = Some(Publishing::new(send, publication));
        Ok(())
    }

    /// Sample committed bytes and current authority together. The callback must
    /// hold its authority and runtime guards while sampling, and honor `limit`.
    pub async fn send_tail_log(
        &mut self,
        deadline: Instant,
        sample: &(dyn Fn(u64, usize) -> Result<(u64, Vec<u8>), &'static str> + Sync),
    ) -> Result<Value, ManageError> {
        if self.started || self.request["method"] != "manage.tail_log" {
            return Err(error("not an unused tail stream").into());
        }
        self.started = true;
        let from = self.request["params"]["from_offset"]
            .as_u64()
            .ok_or(ManageError::Rejected("invalid_argument"))?;
        let id = &self.request["correlation_id"];
        let mut next = from;
        let mut credit = 0u64;
        // Keep a partially read credit frame alive across poll ticks. Cancelling
        // and recreating read_frame would lose its framing prefix.
        loop {
            let mut incoming = Box::pin(read_frame(&mut *self.recv));
            loop {
                let used = next
                    .checked_sub(from)
                    .ok_or(ManageError::Rejected("invalid_argument"))?;
                // Observe ready FIN/reset/credit even while output is available.
                // poll_fn itself is always ready; the frame future retains any
                // partial prefix/body until its next poll.
                let ready = std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(match incoming.as_mut().poll(cx) {
                        std::task::Poll::Ready(frame) => Some(frame),
                        std::task::Poll::Pending => None,
                    })
                })
                .await;
                if let Some(frame) = ready.filter(|_| Instant::now() < deadline && used < 65536) {
                    let frame = frame.map_err(error)?;
                    validate("hub-credit", &frame)
                        .map_err(|_| ManageError::Rejected("invalid_argument"))?;
                    let amount = frame["bytes"]
                        .as_u64()
                        .ok_or(ManageError::Rejected("invalid_argument"))?;
                    if frame["correlation_id"] != *id || amount < credit || amount > 65536 {
                        return Err(ManageError::Rejected("invalid_argument"));
                    }
                    credit = amount;
                    break;
                }
                let limit = credit
                    .checked_sub(used)
                    .ok_or(ManageError::Rejected("invalid_argument"))?
                    .min(32768) as usize;
                let (high, bytes) = sample(next, limit).map_err(ManageError::Rejected)?;
                if next > high || bytes.len() > limit {
                    return Err(ManageError::Rejected("invalid_argument"));
                }
                if used == 65536 || Instant::now() >= deadline {
                    if used < 65536 && next < high && used == credit {
                        return Err(ManageError::Rejected("deadline_exceeded"));
                    }
                    *self.input_finished = true;
                    return Ok(
                        json!({"type":"reply","correlation_id":id,"result":{"next_offset":next}}),
                    );
                }
                if !bytes.is_empty() {
                    let end = next
                        .checked_add(bytes.len() as u64)
                        .ok_or(ManageError::Rejected("invalid_argument"))?;
                    if end > high {
                        return Err(ManageError::Rejected("invalid_argument"));
                    }
                    let frame = json!({"type":"log","correlation_id":id,"offset":next,"hex":hex::encode(bytes)});
                    timeout_at(deadline, self.send.write_tail_frame(&frame))
                        .await
                        .map_err(|_| {
                            ManageError::Transport(error("tail frame delivery deadline"))
                        })??;
                    next = end;
                    continue;
                }
                let publication = self.send.1.as_ref().map(|p| p.registration.clone());
                tokio::select! {
                    biased;
                    _ = async {
                        match publication {
                            Some(p) => p.cancelled().await,
                            None => std::future::pending::<()>().await,
                        }
                    } => return Err(error("publication refused").into()),
                    frame = &mut incoming => {
                        let frame = frame.map_err(error)?;
                        validate("hub-credit", &frame).map_err(|_| ManageError::Rejected("invalid_argument"))?;
                        let amount = frame["bytes"].as_u64().ok_or(ManageError::Rejected("invalid_argument"))?;
                        if frame["correlation_id"] != *id || amount < credit || amount > 65536 {
                            return Err(ManageError::Rejected("invalid_argument"));
                        }
                        credit = amount;
                        break;
                    }
                    _ = tokio::time::sleep_until(deadline.min(Instant::now() + Duration::from_millis(10))) => {}
                }
            }
        }
    }

    pub async fn receive_patch(
        &mut self,
        root: &std::path::Path,
        authorize: &(dyn Fn() -> Result<(), TransportError> + Sync),
    ) -> Result<crate::manage_patch::Patch, ManageError> {
        if self.started || self.request["method"] != "manage.patch" {
            return Err(error("not an unused patch stream").into());
        }
        self.started = true;
        let params = &self.request["params"];
        let size = params["size"]
            .as_u64()
            .ok_or_else(|| error("missing size"))?;
        crate::manage_patch::Patch::check_size(size)
            .map_err(|e| ManageError::Rejected(e.code()))?;
        authorize().map_err(|_| ManageError::Rejected("permission_denied"))?;
        let mut sink = crate::quarantine::BundleSink::create(root, size)
            .await
            .map_err(|_| ManageError::Rejected("unavailable"))?;
        crate::transfer::receive_chunks_guarded(
            self.send,
            self.recv,
            self.request["correlation_id"].as_str().unwrap(),
            size,
            params["sha256"].as_str().unwrap(),
            &mut sink,
            &|| {
                authorize().map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string())
                })
            },
        )
        .await
        .map_err(|e| match e {
            crate::transfer::StreamError::Io(ref io)
                if io.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                ManageError::Rejected("permission_denied")
            }
            e => ManageError::Transport(error(e)),
        })?;
        if self.recv.read(&mut [0]).await.map_err(error)?.is_some() {
            return Err(error("trailing patch data").into());
        }
        authorize().map_err(|_| ManageError::Rejected("permission_denied"))?;
        let patch = sink.into_patch().await.map_err(|e| {
            let code = e
                .get_ref()
                .and_then(|e| e.downcast_ref::<crate::manage_patch::PatchError>())
                .map_or("unavailable", |e| e.code());
            ManageError::Rejected(code)
        })?;
        patch
            .verify(
                &self.peer.to_string(),
                self.request["target"].as_str().unwrap(),
            )
            .map_err(|e| ManageError::Rejected(e.code()))?;
        authorize().map_err(|_| ManageError::Rejected("permission_denied"))?;
        *self.input_finished = true;
        Ok(patch)
    }
}
