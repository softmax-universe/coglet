use super::*;
use crate::work_router::{BrowserRemoteSettings, browser_remote::BrowserRemote};
use coglet_proto::transport::Session;

impl Kernel {
    pub fn with_browser_work(self, settings: BrowserRemoteSettings) -> Result<Self> {
        self.state.lock().map_err(|_| Error::Unavailable)?.browser_work =
            Some(BrowserRemote::new(settings)?);
        Ok(self)
    }

    pub(crate) async fn browser_work(&self, session: Session, context: RequestContext, request: Value) -> Value {
        let id = request["correlation_id"].clone();
        let result = self
            .work(move |s| {
                if context.local != s.hub
                    || (context.local, context.peer) != (session.local(), session.peer())
                    || context.deadline <= tokio::time::Instant::now()
                {
                    return Err(Error::Denied);
                }
                let result = s.browser_work
                    .as_mut()
                    .ok_or(Error::Unavailable)?
                    .operation(&mut s.store, &session, &request, (s.clock)());
                match result {
                    Err(Error::Denied | Error::Invalid | Error::DeadlineExceeded)
                        if request["params"]["operation"] == "poll.begin" =>
                        Ok(json!({"refused": request["params"]["body"]["poll"]})),
                    other => other,
                }
            })
            .await;
        match result {
            Ok(result) => json!({"type":"reply","correlation_id":id,"result":result}),
            Err(error) => failure(id, error),
        }
    }
}
