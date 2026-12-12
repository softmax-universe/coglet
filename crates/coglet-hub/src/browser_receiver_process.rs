//! Explicit original browser composition of the existing signed router receiver.
use super::*;
use coglet_proto::transport::Session;
use coglet_runtime::router_service::{Composition, run_with_composition};
use std::{future::Future, pin::Pin, sync::Mutex};
use tokio::sync::oneshot;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    origin: WitnessFile,
    executor: WitnessFile,
    binding: BrowserBinding,
    lifetime_ms: u64,
}
struct Channels {
    bootstrap: Bootstrap,
    control: UnixStream,
    surface: UnixStream,
    administrator: UnixStream,
}
struct Owner {
    selection: Selection,
    channels: Mutex<Option<Channels>>,
    until: Instant,
}
impl Composition for Owner {
    fn browser_original(&self) -> Option<(BrowserBinding, String)> {
        Some((
            self.selection.binding.clone(),
            self.selection.origin.target.clone(),
        ))
    }
    fn entry_authorities(
        &self,
        _: &Value,
    ) -> Result<BTreeMap<String, Arc<dyn coglet_runtime::RuntimeEntryAuthority>>> {
        Err(denied())
    }
    fn run(
        &self,
        _: DeviceHandler,
        _: oneshot::Receiver<()>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async { Err(denied()) })
    }
    fn run_connected(
        &self,
        handler: DeviceHandler,
        session: Session,
        stop: oneshot::Receiver<()>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            let channels = self
                .channels
                .lock()
                .map_err(|_| denied())?
                .take()
                .ok_or_else(denied)?;
            let until = self.until;
            let origin = self
                .selection
                .origin
                .witness(session.peer(), session.local());
            let executor = self
                .selection
                .executor
                .witness(session.peer(), session.local());
            let binding = self.selection.binding.clone();
            tokio::task::spawn_blocking(move || {
                let connection = channels.bootstrap.connect()?;
                let supervisor = tokio::runtime::Handle::current().block_on(async move {
                    let speech = handler.attach_browser_original_speech(&origin.target,&binding).await.map_err(|_| denied())?;
                    let source = handler.share_service(&origin.target).ok_or_else(denied)?;
                    let clock = source.lock().map_err(|_| denied())?.supervised_clock_observation().map_err(|_| denied())?;
                    println!("{}", serde_json::json!({"stage":"clock","origin":origin.target,
                        "executor":executor.target,"speech_source":speech.surface(),"browser_source":binding.browser_adapter,
                        "anchor":clock.anchor(),"instance":clock.instance(),"runtime_us":clock.logical_us(),
                        "continuous_us":clock.continuous_us()}));
                    let remaining = || until.checked_duration_since(Instant::now()).ok_or_else(denied);
                    let browser = handler.attach_browser_work_stream(&origin.target,&binding,channels.surface,remaining()?)
                        .await.map_err(|_| denied())?;
                    BrowserInstalledSupervisor::open_remote(session,&handler,&binding,browser,
                        origin,executor,connection,speech,remaining()?).await.map_err(|_| denied())
                })?;
                drive_supervisor(supervisor,channels.control,channels.administrator,until,Some(stop))
            }).await.map_err(|_| denied())?
        })
    }
}

pub fn run_receiver(receiver: &Path, original: &Path) -> Result<()> {
    let mut bytes = Vec::new();
    protected_file(original)?
        .take(CONFIG_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| denied())?;
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err(denied());
    }
    let shape: Value = serde_json::from_slice(&bytes).map_err(|_| denied())?;
    if ["origin", "executor", "binding"]
        .iter()
        .any(|key| !shape[key].is_object())
    {
        return Err(denied());
    }
    let selection: Selection = serde_json::from_slice(&bytes).map_err(|_| denied())?;
    if !selection.binding.valid()
        || selection.origin.target == selection.executor.target
        || selection.executor.target != selection.binding.browser_executor
        || !(1..=30_000).contains(&selection.lifetime_ms)
    {
        return Err(denied());
    }
    protected_file(receiver)?;
    let until = Instant::now() + Duration::from_millis(selection.lifetime_ms);
    let (control, surface, administrator) = checked_administrator_channels(5, 6, 7)?;
    // fd0 is exclusively the existing receiver's retained identity ingress.
    let bootstrap = read_bootstrap(8, until)?;
    unsafe {
        for fd in 5..=8 {
            libc::close(fd);
        }
    }
    run_with_composition(
        receiver.to_str().ok_or_else(denied)?,
        Some(Arc::new(Owner {
            selection,
            until,
            channels: Mutex::new(Some(Channels {
                bootstrap,
                control,
                surface,
                administrator,
            })),
        })),
    )
    .map_err(|_| denied())
}
