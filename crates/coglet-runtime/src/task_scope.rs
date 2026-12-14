//! Host-local scope composition. No task envelope is accepted from guest data.
pub use coglet_types::task_scope::*;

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
