//! Bounded read-only observation of the durable per-coglet log stream.
use super::*;
use coglet_proto::transport::{ManageError, ManageStream};

impl DeviceHandler {
    pub(super) async fn manage_tail(
        &self,
        context: RequestContext,
        request: Value,
        mut stream: ManageStream<'_>,
    ) -> std::result::Result<Value, ManageError> {
        if let Err(code) = self.pinned_peer(&context) {
            return Ok(fail(&request, code));
        }
        let target = request["target"]
            .as_str()
            .ok_or(ManageError::Rejected("invalid_argument"))?;
        let pin = self
            .pin(target)
            .map_err(|_| ManageError::Rejected("permission_denied"))?;
        #[cfg(feature = "private-ownership-foundation")]
        let private_stream = {
            let handler = self.clone();
            let (ctx, req) = (context.clone(), request.clone());
            let publication = match tokio::task::spawn_blocking(move || {
                handler.private_tail_publication(&ctx, &req)
            })
            .await
            {
                Ok(Ok(publication)) => publication,
                _ => return Ok(fail(&request, "permission_denied")),
            };
            if let Some(publication) = publication {
                stream.guard_tail(publication)?;
                true
            } else {
                false
            }
        };
        let scope = Self::scope(&request);
        let grant = Self::grant("manage.tail_log", target, pin.grant_generation);
        // Never carry SQL/service guards across await. Each sample owns the SQL
        // writer before the service mutex, including the terminal highwater read.
        let sample = |offset, limit| {
            self.inner
                .authority
                .runtime_boundary_operation(
                    self.inner.config.hub,
                    self.inner.config.device,
                    target,
                    &scope,
                    &grant,
                    pin.delegation_generation,
                    None,
                    None,
                    self.clock_fn(),
                    |_, recheck| {
                        recheck()?;
                        // Even an empty stream requires explicit local export scope.
                        if pin.manage.read_paths.is_empty() {
                            return Err("permission_denied".into());
                        }
                        let setup = self.original_setup(target)?.ok_or("permission_denied")?;
                        let service = self.open_service(target, &setup)?;
                        let locked = service.lock().map_err(|_| "unavailable")?;
                        recheck()?;
                        if locked.managed_identity().is_none() {
                            return Err("permission_denied".into());
                        }
                        // All historical represented paths, not just paths touched
                        // by this chunk. No ASCII management-path validation here.
                        for path in locked.log_paths() {
                            if !pin.manage.read_paths.iter().any(|entry| {
                                entry == &path || (entry.ends_with('/') && path.starts_with(entry))
                            }) {
                                return Err("permission_denied".into());
                            }
                        }
                        // Ordered WAL append custody, never current-file-only
                        // classification. Transport separately rechecks this
                        // under the actual write/FIN poll and while idle.
                        #[cfg(feature = "private-ownership-foundation")]
                        locked.private_tail_sample_gate(&scope.actor, private_stream)?;
                        let high = locked.log_highwater();
                        if offset > high {
                            return Err("invalid_argument".into());
                        }
                        let bytes = if limit == 0 {
                            Vec::new()
                        } else {
                            locked.read_log(offset, limit)?
                        };
                        recheck()?;
                        Ok((high, bytes))
                    },
                )
                .map_err(|e| wire(&e))
        };
        stream.send_tail_log(context.deadline, &sample).await
    }
}
