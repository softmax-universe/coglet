//! `hub.receipt` for the lifecycle operations this device admits.
//!
//! A receipt is a durable record committed in the same frame/transaction as the
//! admission it describes (managed WAL frame for lifecycle operations, patch SQL
//! transaction for filesystem changes). Historical ledger reads remain scoped.
//!
//! * Lookup is bound to the original actor, ticket, target and method. Another
//!   identity, another ticket, another target, a caller without the original
//!   method's grant and a never-admitted ID all return the same `not_found`.
//! * Records are returned verbatim. Current patches reconcile the original SQL
//!   receipt from their serialized runtime WAL boundary after restart. Retired
//!   unresolved mutations fence startup; no old completion driver is exposed.
//! * Reading a receipt never executes, retries or mutates an operation.
use super::*;
use crate::execution::ReceiptScope;
use crate::retired_method::RetiredMethod;

/// Original scope of an admitted lifecycle request, stored with its receipt.
pub(super) fn receipt_scope(request: &Value) -> ReceiptScope {
    ReceiptScope {
        actor: request["context"]["actor"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        ticket: request["context"]["ticket"].as_str().map(str::to_owned),
        method: request["method"].as_str().unwrap_or_default().to_owned(),
    }
}

impl DeviceHandler {
    pub(super) async fn receipt(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        let operation_id = request["params"]["operation_id"]
            .as_str()
            .filter(|id| validate("correlation-id", &json!(id)).is_ok())
            .ok_or("invalid_argument")?
            .to_owned();
        if request["context"]["actor"].as_str().is_none() {
            return Err("invalid_argument".into());
        }
        let handler = self.clone();
        tokio::task::spawn_blocking(move || {
            handler.receipt_blocking(&context, &request, &coglet, &pin, &operation_id)
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }

    fn receipt_blocking(
        &self,
        context: &RequestContext,
        request: &Value,
        coglet: &str,
        pin: &TargetPin,
        operation_id: &str,
    ) -> Result<Value> {
        if tokio::time::Instant::now() >= context.deadline {
            return Err("unavailable".into());
        }
        let scope = Self::scope(request);
        // Caller authority first and independent of the record, so a caller with
        // no receipt grant learns nothing about any ID.
        self.inner.authority.runtime_boundary(
            self.inner.config.hub,
            self.inner.config.device,
            coglet,
            &scope,
            &Self::grant("hub.receipt", coglet, pin.grant_generation),
            pin.delegation_generation,
            None,
            self.clock_fn(),
            |_, recheck| deadline_gate(context, recheck).map(|_| ()),
        )?;
        // Fail closed before ID lookup: unknown and inaccessible private
        // receipts have the same refusal. No operation is retried or changed.
        #[cfg(feature = "private-ownership-foundation")]
        if let Some(setup) = self.original_setup(coglet)? {
            let service = self.open_service(coglet, &setup)?;
            let locked = service.lock().map_err(|_| "unavailable")?;
            if locked.private_unclassified_export_gate().is_err() {
                locked.private_step_export_gate(
                    &scope.actor,
                    scope.ticket.as_deref(),
                    operation_id,
                )?;
            }
        }
        let Some((method, receipt)) =
            self.find_receipt(coglet, &scope, operation_id, pin.grant_generation)?
        else {
            return Err("not_found".into());
        };
        if method == coglet_proto::provision::METHOD {
            let Some(policy) = &self.inner.dynamic_targets_policy else {
                return Err("not_found".into());
            };
            self.inner
                .authority
                .authorize_provision_receipt(
                    self.inner.config.hub,
                    &scope,
                    policy.provision_grant_generation,
                    self.clock_fn(),
                )
                .map_err(|e| match e {
                    coglet_proto::authority::AuthorityError::PermissionDenied => {
                        "not_found".to_owned()
                    }
                    _ => "unavailable".to_owned(),
                })?;
            #[cfg(feature = "private-ownership-foundation")]
            {
                let selector = private_publication::PrivateSelector::Receipt {
                    id: operation_id.to_owned(),
                    method: method.clone(),
                };
                let stamps = if let Some(setup) = self.original_setup(coglet)? {
                    let service = self.open_service(coglet, &setup)?;
                    let locked = service.lock().map_err(|_| "unavailable")?;
                    selector.gate(&locked, &scope.actor, scope.ticket.as_deref())?
                } else {
                    Vec::new()
                };
                self.capture_private_read(
                    context,
                    request,
                    &scope.actor,
                    scope.ticket.as_deref(),
                    &receipt,
                    (selector, stamps),
                )?;
            }
            validate("hub-mutation-receipt", &receipt)?;
            return deadline_gate(context, &|| Ok(0)).map(|_| receipt);
        }
        #[cfg(not(feature = "private-ownership-foundation"))]
        if RetiredMethod::parse(&method) == Some(RetiredMethod::CodePush) {
            // The ref-store lookup already applied the push scope/grant under one
            // database snapshot; push is not a delegation-gated runtime method.
            return deadline_gate(context, &|| Ok(0)).map(|_| receipt);
        }
        // Authorize again after the read and before the reply, under the
        // original method's grant. Losing that scope is indistinguishable from
        // never having been admitted.
        let result = self.inner.authority.runtime_boundary_receipt(
            self.inner.config.hub,
            self.inner.config.device,
            coglet,
            &scope,
            &Self::grant(&method, coglet, pin.grant_generation),
            &Self::grant("hub.receipt", coglet, pin.grant_generation),
            pin.delegation_generation,
            self.clock_fn(),
            |_, recheck| {
                deadline_gate(context, recheck)?;
                #[cfg(feature = "private-ownership-foundation")]
                {
                    let selector = private_publication::PrivateSelector::Receipt {
                        id: operation_id.to_owned(),
                        method: method.clone(),
                    };
                    let stamps = if let Some(setup) = self.original_setup(coglet)? {
                        let service = self.open_service(coglet, &setup)?;
                        let locked = service.lock().map_err(|_| "unavailable")?;
                        selector.gate(&locked, &scope.actor, scope.ticket.as_deref())?
                    } else {
                        Vec::new()
                    };
                    self.capture_private_read(
                        context,
                        request,
                        &scope.actor,
                        scope.ticket.as_deref(),
                        &receipt,
                        (selector, stamps),
                    )?;
                }
                validate("hub-mutation-receipt", &receipt)?;
                Ok(receipt)
            },
        );
        match result {
            Err(error) if error == "permission_denied" => {
                #[cfg(feature = "private-ownership-foundation")]
                if let Some(setup) = self.original_setup(coglet)? {
                    let service = self.open_service(coglet, &setup)?;
                    if service
                        .lock()
                        .map_err(|_| "unavailable")?
                        .private_unclassified_export_gate()
                        .is_err()
                    {
                        return Err(error);
                    }
                }
                Err("not_found".into())
            }
            other => other,
        }
    }

    /// `(original method, receipt)` for this exact scope. Reads only; the
    /// authority lock must not be held (the git store takes it briefly).
    fn find_receipt(
        &self,
        coglet: &str,
        scope: &Scope,
        operation_id: &str,
        grant_generation: u64,
    ) -> Result<Option<(String, Value)>> {
        let service = match (self.share_service(coglet), self.original_setup(coglet)?) {
            (Some(service), _) => Some(service),
            (None, Some(setup)) => Some(self.open_service(coglet, &setup)?),
            (None, None) => None,
        };
        if let Some(service) = service {
            let locked = service.lock().map_err(|_| "unavailable".to_owned())?;
            #[cfg(feature = "private-ownership-foundation")]
            if locked.private_unclassified_export_gate().is_err() {
                locked.private_step_export_gate(
                    &scope.actor,
                    scope.ticket.as_deref(),
                    operation_id,
                )?;
            }
            if let Some(found) =
                locked.managed_receipt_for(operation_id, &scope.actor, scope.ticket.as_deref())
            {
                // Git receipts need the ref-store's exact original push grant
                // snapshot, including after its WAL completion was reconciled.
                if RetiredMethod::parse(&found.0) != Some(RetiredMethod::CodePush) {
                    return Ok(Some(found));
                }
            }
        }
        if let Some(receipt) = self
            .inner
            .authority
            .provision_receipt_for_scope(self.inner.config.hub, coglet, operation_id, scope)
            .map_err(|_| "unavailable".to_owned())?
        {
            return Ok(Some((coglet_proto::provision::METHOD.into(), receipt)));
        }
        if let Some(receipt) = self
            .inner
            .patches
            .cancellation_receipt_for_scope(self.inner.config.hub, coglet, operation_id, scope)
            .map_err(manage_patch_receiver::store_text)?
        {
            return Ok(Some(("hub.cancel".into(), receipt)));
        }
        match self.inner.patches.receipt_for_scope(
            self.inner.config.hub,
            coglet,
            operation_id,
            scope,
            self.clock_fn(),
        ) {
            Ok(Some(receipt)) => return Ok(Some(("manage.patch".into(), receipt))),
            Ok(None)
            | Err(coglet_proto::authority::patches::StoreError::Authority(
                coglet_proto::authority::AuthorityError::PermissionDenied,
            )) => {}
            Err(error) => return Err(manage_patch_receiver::store_text(error)),
        }
        Ok(self
            .inner
            .store
            .push_receipt_for_scope(
                self.inner.config.hub,
                coglet,
                operation_id,
                scope,
                grant_generation,
                self.clock_fn(),
            )
            .map_err(store_text)?
            .map(|receipt| (RetiredMethod::CodePush.as_str().to_owned(), receipt)))
    }
}
