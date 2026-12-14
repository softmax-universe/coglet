//! Native, single-target Sleep worker. Only owned immutable Cuts cross the thread.
//! This is local computation, not an authorization or provider-disclosure boundary.
//! The embedding must acquire full target custody before constructing a Cut and
//! freshly authorize publication in `finish` (ADR-0048). No worker performs I/O.
use crate::sleep::{Ask, Cut, Error, MAX_ASKS, Output, Sleep};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};

struct Job {
    sleep: Sleep,
    cut: Cut,
    requested: bool,
    asks: Vec<Ask>,
}
type Completion = Result<(Sleep, Output), Error>;

#[derive(Debug, PartialEq, Eq)]
pub enum RunnerError {
    Busy,
    Stopped,
    Sleep(Error),
}

/// One worker, at most one outstanding snapshot/result, no growing task queue.
/// Keep one runner per target; never share one between owners. The supplied
/// baseline must include the target's full historical dependencies on restart.
/// Dropping the runner closes and joins its bounded, I/O-free worker.
pub struct BackgroundSleep {
    sleep: Sleep,
    jobs: Option<SyncSender<Job>>,
    results: Receiver<Completion>,
    worker: Option<JoinHandle<()>>,
    pending: bool,
    ready: Option<Completion>,
}
impl BackgroundSleep {
    pub fn new(baseline: Sleep) -> std::io::Result<Self> {
        let (jobs, input) = mpsc::sync_channel::<Job>(1);
        let (output, results) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("memory-sleep".into())
            .spawn(move || {
                while let Ok(mut job) = input.recv() {
                    let result = job
                        .sleep
                        .run(&job.cut, job.requested, &job.asks)
                        .map(|out| (job.sleep, out));
                    if output.send(result).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            sleep: baseline,
            jobs: Some(jobs),
            results,
            worker: Some(worker),
            pending: false,
            ready: None,
        })
    }

    pub fn last_step(&self) -> u64 {
        self.sleep.last_step()
    }

    /// Nonblocking admission. Refuses rather than queuing a second Cut. Cut's
    /// constructor bounds snapshot bytes/entries; Sleep bounds kept/account/asks.
    pub fn submit(&mut self, cut: Cut, requested: bool, asks: Vec<Ask>) -> Result<(), RunnerError> {
        if self.pending {
            return Err(RunnerError::Busy);
        }
        if asks.len() > MAX_ASKS {
            return Err(RunnerError::Sleep(Error::Limit("asks")));
        }
        if !self
            .sleep
            .due(cut.step(), requested)
            .map_err(RunnerError::Sleep)?
        {
            return Err(RunnerError::Sleep(Error::NotDue));
        }
        self.jobs
            .as_ref()
            .ok_or(RunnerError::Stopped)?
            .try_send(Job {
                sleep: self.sleep.clone(),
                cut,
                requested,
                asks,
            })
            .map_err(|_| RunnerError::Stopped)?;
        self.pending = true;
        Ok(())
    }

    /// Poll without waiting for consolidation. The callback is the embedding's
    /// transaction: recheck current source-owner authorization and atomically
    /// persist output/checkpoint there. A refused transaction leaves both result
    /// and baseline unchanged for retry. No provider dispatch happens here.
    pub fn finish<E>(
        &mut self,
        publish: impl FnOnce(&Output) -> Result<(), E>,
    ) -> Result<Result<bool, RunnerError>, E> {
        if !self.pending {
            return Ok(Ok(false));
        }
        if self.ready.is_none() {
            self.ready = match self.results.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => return Ok(Ok(false)),
                Err(TryRecvError::Disconnected) => return Ok(Err(RunnerError::Stopped)),
            };
        }
        match self.ready.as_ref().expect("received result") {
            Ok((_, output)) => publish(output)?,
            Err(error) => {
                let error = error.clone();
                self.ready = None;
                self.pending = false;
                return Ok(Err(RunnerError::Sleep(error)));
            }
        }
        let (sleep, _) = self
            .ready
            .take()
            .expect("received result")
            .expect("successful result");
        self.sleep = sleep;
        self.pending = false;
        Ok(Ok(true))
    }
}
impl Drop for BackgroundSleep {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
