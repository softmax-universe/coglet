//! Incoming operation dispatch and reply publication.
use super::*;

impl Session {
    pub async fn serve(self, handler: Arc<dyn OperationHandler>) -> Result<(), TransportError> {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            // Completed tasks must not accumulate behind a continuously ready
            // accept branch. At most the admitted peer budget remains in the set.
            while tasks.try_join_next().is_some() {}
            tokio::select! {
                next = self.connection.accept_bi() => {
                    let (send, recv) = next.map_err(error)?;
                    let streams = StreamGuard::new(send, recv);
                    let Ok(classification) = self.scheduler.classify() else { continue; };
                    let session = self.clone(); let handler = handler.clone();
                    tasks.spawn(async move { session.respond(streams, classification, handler).await });
                }
                _ = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
    }
    pub(super) async fn respond(
        &self,
        mut streams: StreamGuard,
        mut classification: Classification,
        handler: Arc<dyn OperationHandler>,
    ) {
        let StreamGuard { send, recv, .. } = &mut streams;
        let result: Result<(), TransportError> = async {
            let request = timeout(Duration::from_secs(2), read_frame(recv))
                .await
                .map_err(error)?
                .map_err(error)?;
            let received = Instant::now();
            let invocation = Arc::new(());
            let arrival_version = self.selected.load(Ordering::Acquire);
            // Classify unknown/expired names before method-specific schema
            // validation. Only a closed, well-framed envelope may receive a
            // correlated refusal; it is never passed to an operation handler.
            let unknown_method = request["method"].as_str().is_some_and(|method| {
                method != "hub.browser_work"
                    && method != crate::rpc::METHOD
                    && crate::manage_names::canonical_method(method, (self.clock)())
                        .map_or(true, |name| validate("hub-method", &json!(name)).is_err())
            });
            // Install/provision signature validation is stricter than the closed wire
            // schema. A schema-valid envelope with a bad proof is bad arguments,
            // not malformed framing: refuse before handler/authority admission.
            // Retain resets for unknown fields, malformed signatures and shape.
            let invalid_install_proof = matches!(
                request["method"].as_str(),
                Some("hub.install" | "hub.provision")
            ) && validate("hub-request", &request).is_ok()
                && self.validate_request(&request).is_err();
            if unknown_method || invalid_install_proof {
                if invalid_install_proof {
                    validate("hub-request", &request)?;
                } else {
                    validate_unknown_envelope(&request)?;
                }
                let bytes = serde_json::to_vec(&request).map_err(error)?.len() * 2;
                // A complete envelope is classified bulk work even while FIN
                // is outstanding. Never retain the two provisional slots for
                // a caller-controlled operation timeout and starve control RPCs.
                let _permit = classification
                    .admit(request["method"].as_str().unwrap(), bytes)
                    .map_err(error)?;
                let duration = Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
                timeout_at(received + duration, async {
                    if recv.read(&mut [0]).await.map_err(error)?.is_some() {
                        return Err(error("trailing request"));
                    }
                    write_frame(send, &failure(&request, "invalid_argument"))
                        .await
                        .map_err(error)?;
                    send.finish().map_err(error)?;
                    Ok::<_, TransportError>(())
                })
                .await
                .map_err(error)??;
                return Ok(());
            }
            let request = self.canonical_request(request)?;
            // An otherwise-valid patch envelope exceeding the encoded cap has
            // a normative typed refusal, not a malformed-stream reset. Validate
            // every other field using a bounded size projection; never pass the
            // projected envelope to authority, a handler or receipt storage.
            let oversized_patch = request["method"] == "manage.patch"
                && request["params"]["size"]
                    .as_u64()
                    .is_some_and(|size| size > crate::manage_patch::MAX_PATCH);
            if oversized_patch {
                let mut shape = request.clone();
                shape["params"]["size"] = json!(crate::manage_patch::MAX_PATCH);
                self.validate_request(&shape)?;
            } else {
                self.validate_request(&request)?;
            }
            // Charge both retained request and the owned handler copy. Raw frame
            // buffers are separately bounded by the two classification slots.
            let bytes = serde_json::to_vec(&request).map_err(error)?.len() * 2;
            let permit = classification.admit(request["method"].as_str().unwrap(), bytes);
            let _permit = match permit {
                Ok(permit) => permit,
                Err(_) => {
                    let mut reply = failure(&request, "resource_exhausted");
                    reply["error"]["retryable"] = json!(true);
                    timeout(Duration::from_secs(2), write_frame(send, &reply))
                        .await
                        .map_err(error)?
                        .map_err(error)?;
                    send.finish().map_err(error)?;
                    // Preserve the terminal rejection while explicitly stopping
                    // unread input with the protocol error code (Drop uses 0).
                    let _ = recv.stop(1u32.into());
                    return Ok(());
                }
            };
            let deadline =
                received + Duration::from_millis(request["timeout_ms"].as_u64().unwrap());
            // Only tail owns its observation timeout and needs a bounded terminal
            // delivery grace. All other operations retain the exact old deadline.
            let delivery_deadline = if request["method"] == "manage.tail_log" {
                deadline + Duration::from_secs(1)
            } else {
                deadline
            };
            timeout_at(delivery_deadline, async {
                let enroll = request["method"] == "hub.enroll";
                // Freeze eligibility at complete request receipt, not after FIN.
                // A racing enrollment cannot authorize an earlier request.
                if !enroll && arrival_version == 0 {
                    write_frame(send, &failure(&request, "unauthenticated"))
                        .await
                        .map_err(error)?;
                    send.finish().map_err(error)?;
                    let _ = recv.stop(1u32.into());
                    return Ok(());
                }
                // Retain exclusive connection negotiation custody through the
                // enrollment handler's durable transaction and terminal FIN.
                let enrollment = if enroll {
                    Some(self.enrollment.try_lock())
                } else {
                    None
                };
                let patch = request["method"] == "manage.patch";
                let streaming = patch || request["method"] == "manage.tail_log";
                let mut input_finished = false;
                if !streaming {
                    if recv.read(&mut [0]).await.map_err(error)?.is_some() {
                        return Err(error("trailing request"));
                    }
                    input_finished = true;
                }
                let reply = if !self
                    .role
                    .opposite()
                    .permits(request["method"].as_str().unwrap())
                {
                    failure(&request, "permission_denied")
                } else if enrollment.as_ref().is_some_and(|lock| lock.is_err()) {
                    failure(&request, "resource_exhausted")
                } else if (enroll && self.offered_version(&request).is_none())
                    || !version_permits(arrival_version, &request)
                {
                    failure(&request, "unsupported_version")
                } else if oversized_patch {
                    // No upload credit, quarantine allocation or durable
                    // admission is permitted for an over-cap declaration.
                    failure(&request, "resource_exhausted")
                } else if streaming {
                    match handler
                        .handle_manage(
                            RequestContext {
                                peer: self.peer(),
                                local: self.local,
                                deadline,
                                invocation: invocation.clone(),
                            },
                            request.clone(),
                            ManageStream {
                                send,
                                recv,
                                request: &request,
                                peer: self.peer(),
                                input_finished: &mut input_finished,
                                started: false,
                            },
                        )
                        .await
                    {
                        Ok(reply) => reply,
                        Err(ManageError::Rejected(code)) => failure(&request, code),
                        Err(ManageError::Transport(error)) => return Err(error),
                    }
                } else {
                    handler
                        .handle(
                            RequestContext {
                                peer: self.peer(),
                                local: self.local,
                                deadline,
                                invocation: invocation.clone(),
                            },
                            request.clone(),
                        )
                        .await
                };
                self.check_reply(&request, &reply)?;
                if !input_finished {
                    if reply["type"] != "error" {
                        return Err(error("manage success before verified input FIN"));
                    }
                    let _ = recv.stop(1u32.into());
                }
                if enroll && reply["type"] == "reply" {
                    self.select(&reply)?;
                }
                let publication = if !enroll && !streaming && reply["type"] == "reply" {
                    handler.publication(
                        &RequestContext {
                            peer: self.peer(),
                            local: self.local,
                            deadline,
                            invocation: invocation.clone(),
                        },
                        &request,
                        &reply,
                    )
                } else {
                    None
                };
                if let Some(owned) = send.1.take() {
                    publish_frame(owned, &reply, true).await?;
                    return Ok(());
                }
                if let Some(publication) = publication {
                    let owned = Publishing::new(
                        send.0.take().ok_or_else(|| error("stream custody"))?,
                        publication,
                    );
                    publish_frame(owned, &reply, true).await?;
                    return Ok(());
                }
                write_frame(send, &reply).await.map_err(error)?;
                send.finish().map_err(error)?;
                Ok(())
            })
            .await
            .map_err(error)?
        }
        .await;
        if result.is_ok() {
            streams.completed = true;
        }
    }
}
