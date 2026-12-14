//! Same-Store stage progression for the finite installed owner.
use super::*;

impl BrowserInstalledRouter {
    pub(super) fn advance(&mut self, request: &str, stage: Stage) -> Result<()> {
        #[cfg(feature = "browser-installed-host")]
        if self.remote.is_some() {
            return self.remote_advance(request, stage);
        }
        // One lock order across provider/effect/report owners: origin, executor,
        // then the Store writer. No runtime lock is acquired after Store entry.
        let os = self.origin.service();
        let mut origin = os.lock().map_err(|_| Error::Unavailable)?;
        let es = self.executor.service();
        let mut runtime = es.lock().map_err(|_| Error::Unavailable)?;
        self.check_origin(&origin, request)?;
        match stage {
            Stage::Admitted => {
                self.store
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .work_browser_local_admit(
                        &self.origin_witness,
                        request,
                        &sample(&runtime)?.work,
                    )?;
                self.store
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .work_browser_assign_for(&self.executor_witness, request, true, || {
                        let clock = sample(&runtime)?.work;
                        let ready = runtime
                            .browser_execution_readiness(
                                &self.registration,
                                self.executor.session(),
                                self.browser.session(),
                                clock.logical_us.ok_or(Error::DeadlineExceeded)?,
                            )
                            .map_err(|_| Error::Denied)?;
                        Ok((clock, ready))
                    })?;
                self.requests
                    .insert(request.to_owned(), Stage::AwaitingApproval);
            }
            Stage::Approved | Stage::AwaitingApproval => {
                // Runtime receipt reconciliation precedes any new event delivery.
                // The Store receiver owns the event, sequence and acknowledgement.
                self.store
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .work_browser_deliver_assignment_current(
                        &self.executor_witness,
                        request,
                        &self.registration,
                        &mut runtime,
                        self.executor.session(),
                        self.browser.session(),
                        |runtime| sample(runtime).unwrap_or_default(),
                    )?;
                self.requests.insert(request.to_owned(), Stage::Received);
            }
            Stage::Complete => {
                let observe = || {
                    let clock = sample(&runtime)?.work;
                    let ready = runtime
                        .browser_work_readiness(
                            &self.registration,
                            self.executor.session(),
                            self.browser.session(),
                            request,
                            clock.logical_us.ok_or(Error::DeadlineExceeded)?,
                        )
                        .map_err(|_| Error::Denied)?;
                    Ok((clock, ready))
                };
                if !self
                    .store
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .work_browser_local_report(&self.origin_witness, request, observe)?
                {
                    self.requests.remove(request);
                    return Ok(());
                }
                self.store
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .work_browser_take_report(
                        &self.origin_witness,
                        request,
                        true,
                        &sample(&runtime)?.work,
                        observe,
                    )?;
                self.store
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .work_browser_deliver_report_current(
                        &self.origin_witness,
                        request,
                        &runtime,
                        &self.registration,
                        self.executor.session(),
                        self.browser.session(),
                        &mut origin,
                        self.origin.session(),
                        || sample(&runtime).unwrap_or_default(),
                        logical_time,
                    )?;
                self.requests.insert(request.to_owned(), Stage::Returned);
            }
            Stage::Received | Stage::Returned => (),
            #[cfg(feature = "browser-provider-native")]
            Stage::Refused => (),
        }
        Ok(())
    }
}
