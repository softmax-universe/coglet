//! Host-local scope composition. No task envelope is accepted from guest data.
pub use coglet_types::task_scope::*;

#[cfg(unix)]
impl crate::SurfaceSession {
    pub(crate) fn outbound_task_scope(&self) -> crate::Result<Option<TaskScope>> {
        self.service
            .as_ref()
            .map(|service| {
                service
                    .lock()
                    .map(|service| service.task_scope())
                    .map_err(|_| "runtime service poisoned".to_owned())
            })
            .transpose()
            .map(Option::flatten)
    }
}

impl crate::RuntimeService {
    /// Attach once to a live coordinator before starting its adapter. Reopening
    /// requires explicit host composition; this is not a durable wire budget.
    pub fn attach_task_scope(&mut self, scope: TaskScope) -> crate::Result<()> {
        scope
            .check_active()
            .map_err(|e| format!("task scope: {e:?}"))?;
        if self.task_scope.is_some() {
            return Err("task scope already attached".into());
        }
        self.task_scope = Some(scope);
        Ok(())
    }

    pub fn task_scope(&self) -> Option<TaskScope> {
        self.task_scope.clone()
    }
}
