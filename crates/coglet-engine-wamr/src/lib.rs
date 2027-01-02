//! Pinned WAMR metered-interpreter admission. AOT is deliberately fail-closed.
use coglet_engine::{
    Admission, Engine, Error, Host, Instance as InstanceTrait, Limits, Metadata, Result, StepInput,
    StepOutcome, admit_with,
};
mod native;
use std::sync::Arc;
pub const COMPUTE_MODE: &str = "wamr-2.4.3-fast-cumulative-v1";
pub const BUILD: &str = "0e47872fb4e57833dbeccf7c312a406fa2dac2bc+cumulative-v1";
#[derive(Clone, Copy)]
pub struct Wamr {
    aot: bool,
    allow_db: bool,
    allow_read: bool,
}
#[derive(Clone)]
pub struct Module {
    lease: Arc<native::ModuleLease>,
    /// Static admission proof key. Mode, dynamic compute and deadline are never
    /// cached: they are checked again on every instantiate.
    memory_pages: u32,
    runtime_bytes: u32,
    allow_db: bool,
    allow_read: bool,
}
pub struct WamrInstance {
    module: Module,
    limits: Limits,
    allow_db: bool,
    allow_read: bool,
}
impl Engine for Wamr {
    type Module = Module;
    type Instance = WamrInstance;
    fn metadata(&self) -> Metadata {
        Metadata {
            engine: "wamr",
            build: BUILD,
            compute_mode: COMPUTE_MODE,
            deterministic_compute: !self.aot && cfg!(feature = "interpreter"),
            deadline_interrupt: !self.aot && cfg!(feature = "interpreter"),
        }
    }
    fn load(&self, wasm: &[u8], limits: &Limits) -> Result<Module> {
        self.check_limits(limits)?;
        admit_with(wasm, limits, self.admission())?;
        Ok(Module {
            lease: native::ModuleLease::new(wasm),
            memory_pages: limits.memory_pages,
            runtime_bytes: limits.runtime_bytes,
            allow_db: self.allow_db,
            allow_read: self.allow_read,
        })
    }
    fn instantiate(&self, module: &Module, limits: Limits) -> Result<WamrInstance> {
        self.check_limits(&limits)?;
        // The proof is reusable only under the exact static policy it was made for.
        if module.memory_pages != limits.memory_pages
            || module.runtime_bytes != limits.runtime_bytes
            || module.allow_db != self.allow_db
            || module.allow_read != self.allow_read
        {
            admit_with(&module.lease.bytes, &limits, self.admission())?;
        }
        Ok(WamrInstance {
            module: module.clone(),
            limits,
            allow_db: self.allow_db,
            allow_read: self.allow_read,
        })
    }
}
impl InstanceTrait for WamrInstance {
    fn handle(self, input: StepInput, host: &mut dyn Host) -> StepOutcome {
        match self.handle_at_entry(input, host, || Ok::<_, std::convert::Infallible>(())) {
            Ok(outcome) => outcome,
            Err(EntryError::Setup(error)) => StepOutcome {
                result: Err(error),
                compute_used: 0,
                host_bytes_used: 0,
            },
            Err(EntryError::Refused(never)) => match never {},
        }
    }
}

/// Failure before any guest code ran.
#[derive(Debug)]
pub enum EntryError<E> {
    Setup(Error),
    Refused(E),
}

impl WamrInstance {
    /// Whether the module loads and instantiates within these limits, which
    /// neither `load` nor `instantiate` tries. Runs no guest code and drops the
    /// native module and instance before it returns.
    pub fn preflight(self) -> Result<()> {
        native::preflight(&self.module.lease, &self.limits, self.import_policy())
    }
    fn import_policy(&self) -> i32 {
        i32::from(self.allow_db) | (i32::from(self.allow_read) << 1)
    }

    /// Run the entry fence during this module's turn, immediately before the
    /// first guest call. The fence must not reenter WAMR.
    pub fn handle_at_entry<E>(
        self,
        input: StepInput,
        host: &mut dyn Host,
        enter: impl FnOnce() -> std::result::Result<(), E>,
    ) -> std::result::Result<StepOutcome, EntryError<E>> {
        let import_policy = self.import_policy();
        native::execute(
            &self.module.lease,
            self.limits,
            input,
            host,
            import_policy,
            enter,
        )
    }
}
#[allow(clippy::derivable_impls)]
impl Default for Wamr {
    fn default() -> Self {
        Self {
            aot: cfg!(feature = "aot"),
            allow_db: false,
            allow_read: false,
        }
    }
}
impl Wamr {
    pub fn interpreter() -> Self {
        Self {
            aot: false,
            allow_db: false,
            allow_read: false,
        }
    }
    pub fn aot() -> Self {
        Self {
            aot: true,
            allow_db: false,
            allow_read: false,
        }
    }
    /// Explicit ABI 0.2 `coglet_v0.db` import. Frozen ABI 0.1 engines never set this.
    #[must_use]
    pub fn allow_db(self) -> Self {
        Self {
            allow_db: true,
            ..self
        }
    }
    /// Explicit ABI 1.2 staged-read import; does not enable runtime dispatch.
    #[must_use]
    pub fn allow_read(self) -> Self {
        Self {
            allow_read: true,
            ..self
        }
    }
    pub fn admission(&self) -> Admission {
        Admission {
            allow_db: self.allow_db,
            allow_read: self.allow_read,
        }
    }
    fn check_limits(&self, l: &Limits) -> Result<()> {
        if self.aot || !cfg!(feature = "interpreter") || l.compute_mode != COMPUTE_MODE {
            return Err(Error::UnsupportedMode);
        }
        if l.compute == 0
            || l.compute > i32::MAX as u64
            || l.host_bytes == 0
            || l.memory_pages == 0
            || l.memory_pages > 65536
            || l.runtime_bytes < 1024 * 1024
            || l.runtime_bytes > 256 * 1024 * 1024
            || l.stack_bytes < 16384
            || l.stack_bytes > 1024 * 1024
        {
            return Err(Error::InvalidArgument);
        }
        if std::time::Instant::now() >= l.deadline {
            return Err(Error::DeadlineExceeded);
        }
        Ok(())
    }
}
