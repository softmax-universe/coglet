//! Host-local outbound dispatch containment. These envelopes do not grant capabilities:
//! callers must still perform ordinary Router authorization before submitting work.
//! No envelope is accepted from guest/wire data. A handle can only be attenuated.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Absolute monotonic deadline and cumulative, prepaid outbound limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskBudget {
    pub max_calls: u64,
    pub max_tokens: u64,
    pub deadline: Instant,
}

/// Immutable host-created identity and authority ceiling for one node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskEnvelope {
    pub identity: String,
    pub delegation_chain: Vec<String>,
    pub scopes: BTreeSet<String>,
    pub budget: TaskBudget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskScopeError {
    Widening,
    Cancelled,
    Deadline,
    Calls,
    Tokens,
    UnknownProgram,
    QueueFull,
    InvalidEnvelope,
    Poisoned,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskUsage {
    pub calls: u64,
    /// Reserved upper bounds, not provider-reported estimates. Never refunded.
    pub tokens: u64,
}

struct Node {
    envelope: Arc<TaskEnvelope>,
    parent: Option<usize>,
    usage: TaskUsage,
    cancelled: bool,
}
struct Tree {
    nodes: Vec<Node>,
    weight: u32,
    service: u64,
    active: bool,
}

/// Clones retain the same node and root counters; cloning is not delegation.
#[derive(Clone)]
pub struct TaskScope {
    tree: Arc<Mutex<Tree>>,
    node: usize,
    envelope: Arc<TaskEnvelope>,
}

impl TaskScope {
    pub fn shares_root(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree)
    }

    /// Forwarding must retain the source node in its ancestry, so cancellation
    /// and intermediate budgets cannot be escaped by selecting a sibling.
    pub fn is_attenuation_of(&self, source: &Self) -> Result<bool, TaskScopeError> {
        if !self.shares_root(source) {
            return Ok(false);
        }
        let tree = self.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
        self.check(&tree, Instant::now())?;
        let mut cursor = Some(self.node);
        while let Some(id) = cursor {
            if id == source.node {
                return Ok(true);
            }
            cursor = tree.nodes[id].parent;
        }
        Ok(false)
    }

    /// Root-program virtual service, shared by every descendant and transport.
    pub fn virtual_service(&self) -> Result<(u64, u32), TaskScopeError> {
        let tree = self.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
        Ok((tree.service, tree.weight))
    }

    /// Refresh the scheduling domain's runnable roots before choosing a call.
    /// Idle roots retain service but cannot accumulate catch-up entitlement.
    pub fn refresh_service(all: &[Self], runnable: &[Self]) -> Result<(), TaskScopeError> {
        let mut floor: Option<(u64, u32)> = None;
        for scope in all {
            let tree = scope.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
            if tree.active
                && floor.is_none_or(|(s, w)| {
                    u128::from(tree.service) * u128::from(w)
                        < u128::from(s) * u128::from(tree.weight)
                })
            {
                floor = Some((tree.service, tree.weight));
            }
        }
        if floor.is_none() {
            for scope in all {
                let (s, w) = scope.virtual_service()?;
                if floor.is_none_or(|(v, weight)| {
                    u128::from(s) * u128::from(weight) > u128::from(v) * u128::from(w)
                }) {
                    floor = Some((s, w));
                }
            }
        }
        for scope in all {
            let mut tree = scope.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
            let active = runnable.iter().any(|s| scope.shares_root(s));
            if active && !tree.active {
                if let Some((service, weight)) = floor {
                    let service = (u128::from(service) * u128::from(tree.weight))
                        .div_ceil(u128::from(weight));
                    tree.service = tree
                        .service
                        .max(u64::try_from(service).map_err(|_| TaskScopeError::Calls)?);
                }
            }
            tree.active = active;
        }
        Ok(())
    }

    pub fn envelope(&self) -> &TaskEnvelope {
        &self.envelope
    }

    /// Child identity is appended by the host, not supplied as a replacement chain.
    /// Limits must narrow the immediate parent, not merely the root.
    pub fn child(
        &self,
        identity: String,
        scopes: BTreeSet<String>,
        budget: TaskBudget,
    ) -> Result<Self, TaskScopeError> {
        if identity.is_empty() || scopes.iter().any(String::is_empty) {
            return Err(TaskScopeError::InvalidEnvelope);
        }
        let parent = &self.envelope;
        if !scopes.is_subset(&parent.scopes)
            || budget.max_calls > parent.budget.max_calls
            || budget.max_tokens > parent.budget.max_tokens
            || budget.deadline > parent.budget.deadline
        {
            return Err(TaskScopeError::Widening);
        }
        let mut tree = self.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
        self.check(&tree, Instant::now())?;
        let mut delegation_chain = parent.delegation_chain.clone();
        delegation_chain.push(identity.clone());
        let envelope = Arc::new(TaskEnvelope {
            identity,
            delegation_chain,
            scopes,
            budget,
        });
        let node = tree.nodes.len();
        tree.nodes.push(Node {
            envelope: envelope.clone(),
            parent: Some(self.node),
            usage: TaskUsage::default(),
            cancelled: false,
        });
        Ok(Self {
            tree: self.tree.clone(),
            node,
            envelope,
        })
    }

    /// Cancels this subtree, including queued work. Already-started external effects
    /// cannot be undone; an in-flight operation can use `check_active` cooperatively.
    pub fn cancel(&self) -> Result<(), TaskScopeError> {
        self.tree
            .lock()
            .map_err(|_| TaskScopeError::Poisoned)?
            .nodes[self.node]
            .cancelled = true;
        Ok(())
    }

    pub fn usage(&self) -> Result<TaskUsage, TaskScopeError> {
        Ok(self
            .tree
            .lock()
            .map_err(|_| TaskScopeError::Poisoned)?
            .nodes[self.node]
            .usage)
    }

    pub fn check_active(&self) -> Result<(), TaskScopeError> {
        let tree = self.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
        self.check(&tree, Instant::now())
    }

    fn check(&self, tree: &Tree, now: Instant) -> Result<(), TaskScopeError> {
        let mut cursor = Some(self.node);
        while let Some(id) = cursor {
            let node = &tree.nodes[id];
            if node.cancelled {
                return Err(TaskScopeError::Cancelled);
            }
            if now >= node.envelope.budget.deadline {
                return Err(TaskScopeError::Deadline);
            }
            cursor = node.parent;
        }
        Ok(())
    }

    // Linearization point: check ALL ancestors before charging ANY of them.
    // The same mutex serializes cancellation and admission across every clone.
    /// Reserve one outbound attempt at its final host boundary. `tokens` must be
    /// a caller supplied upper bound including provider output; it is never refunded.
    pub fn admit_outbound(&self, capability: &str, tokens: u64) -> Result<(), TaskScopeError> {
        if !self.envelope.scopes.contains(capability) {
            return Err(TaskScopeError::Widening);
        }
        let mut tree = self.tree.lock().map_err(|_| TaskScopeError::Poisoned)?;
        self.check(&tree, Instant::now())?;
        let mut cursor = Some(self.node);
        while let Some(id) = cursor {
            let node = &tree.nodes[id];
            let budget = &node.envelope.budget;
            if node.usage.calls >= budget.max_calls {
                return Err(TaskScopeError::Calls);
            }
            if tokens > budget.max_tokens - node.usage.tokens {
                return Err(TaskScopeError::Tokens);
            }
            cursor = node.parent;
        }
        tree.service = tree.service.checked_add(1).ok_or(TaskScopeError::Calls)?;
        cursor = Some(self.node);
        while let Some(id) = cursor {
            let node = &mut tree.nodes[id];
            node.usage.calls += 1;
            node.usage.tokens += tokens;
            cursor = node.parent;
        }
        Ok(())
    }
}

struct Pending<T> {
    task: TaskScope,
    capability: String,
    tokens: u64,
    request: T,
}
struct Program<T> {
    root: TaskScope,
    weight: u32,
    service: u64,
    queue: VecDeque<Pending<T>>,
}

/// Outbound LLM/adapter router for host-created task trees. Submit opaque requests
/// after existing grant checks, then call `dispatch_next` at the final outbound
/// boundary (not when merely building a guest intent). All descendant calls share
/// one root queue/service account. Use one instance per scheduling domain.
///
/// Token amounts MUST upper-bound the actual operation (including output); the
/// provider/adapter must enforce that bound. Calls, including failed attempts,
/// are charged once before invoking the transport closure. No retries are hidden.
/// This is an in-memory scope, not a durable cross-router budget protocol.
pub struct TaskScopeRouter<T> {
    programs: BTreeMap<u64, Program<T>>,
    next_program: u64,
    capacity: usize,
    pending: usize,
}

pub struct TaskDispatch<R> {
    pub program: u64,
    /// Refused requests never reach the transport closure.
    pub result: Result<R, TaskScopeError>,
}

impl<T> TaskScopeRouter<T> {
    pub fn new(capacity: usize) -> Result<Self, TaskScopeError> {
        if capacity == 0 {
            return Err(TaskScopeError::QueueFull);
        }
        Ok(Self {
            programs: BTreeMap::new(),
            next_program: 0,
            capacity,
            pending: 0,
        })
    }

    pub fn root(
        &mut self,
        identity: String,
        scopes: BTreeSet<String>,
        budget: TaskBudget,
        weight: u32,
    ) -> Result<(u64, TaskScope), TaskScopeError> {
        if identity.is_empty() || scopes.iter().any(String::is_empty) || weight == 0 {
            return Err(TaskScopeError::InvalidEnvelope);
        }
        let id = self.next_program;
        let next = id.checked_add(1).ok_or(TaskScopeError::InvalidEnvelope)?;
        let envelope = Arc::new(TaskEnvelope {
            delegation_chain: vec![identity.clone()],
            identity,
            scopes,
            budget,
        });
        let root = TaskScope {
            tree: Arc::new(Mutex::new(Tree {
                weight,
                service: 0,
                active: false,
                nodes: vec![Node {
                    envelope: envelope.clone(),
                    parent: None,
                    usage: TaskUsage::default(),
                    cancelled: false,
                }],
            })),
            node: 0,
            envelope,
        };
        // New/returning programs start at the active service floor, not zero.
        let service = self
            .programs
            .values()
            .filter(|p| !p.queue.is_empty())
            .map(|p| (u128::from(p.service) * u128::from(weight)).div_ceil(u128::from(p.weight)))
            .min()
            .unwrap_or(0);
        let service = u64::try_from(service).map_err(|_| TaskScopeError::InvalidEnvelope)?;
        self.programs.insert(
            id,
            Program {
                root: root.clone(),
                weight,
                service,
                queue: VecDeque::new(),
            },
        );
        self.next_program = next;
        Ok((id, root))
    }

    pub fn submit(
        &mut self,
        program: u64,
        task: &TaskScope,
        capability: String,
        tokens: u64,
        request: T,
    ) -> Result<(), TaskScopeError> {
        let p = self
            .programs
            .get(&program)
            .ok_or(TaskScopeError::UnknownProgram)?;
        if !Arc::ptr_eq(&p.root.tree, &task.tree) {
            return Err(TaskScopeError::UnknownProgram);
        }
        task.check_active()?;
        if !task.envelope.scopes.contains(&capability) {
            return Err(TaskScopeError::Widening);
        }
        if self.pending >= self.capacity {
            return Err(TaskScopeError::QueueFull);
        }
        // Rejoining an active schedule cannot bank idle-time entitlement.
        let floor = self
            .programs
            .values()
            .filter(|p| !p.queue.is_empty())
            .map(|other| {
                (u128::from(other.service) * u128::from(p.weight))
                    .div_ceil(u128::from(other.weight))
            })
            .min()
            .unwrap_or(u128::from(p.service));
        let p = self.programs.get_mut(&program).unwrap();
        if p.queue.is_empty() {
            p.service = p
                .service
                .max(u64::try_from(floor).map_err(|_| TaskScopeError::InvalidEnvelope)?);
        }
        p.queue.push_back(Pending {
            task: task.clone(),
            capability,
            tokens,
            request,
        });
        self.pending += 1;
        Ok(())
    }

    /// Deterministic weighted virtual-call service, ties by root registration order.
    /// Rejected requests consume a scheduling turn too, preventing a bad subtree
    /// from monopolizing refusal processing. VTC is per call, not per child.
    pub fn dispatch_next<R>(
        &mut self,
        outbound: impl FnOnce(T, &TaskScope) -> R,
    ) -> Option<TaskDispatch<R>> {
        let (&id, _) = self
            .programs
            .iter()
            .filter(|(_, p)| !p.queue.is_empty())
            .min_by(|(a_id, a), (b_id, b)| {
                (u128::from(a.service) * u128::from(b.weight))
                    .cmp(&(u128::from(b.service) * u128::from(a.weight)))
                    .then_with(|| a_id.cmp(b_id))
            })?;
        let p = self.programs.get_mut(&id).unwrap();
        let pending = p.queue.pop_front().unwrap();
        self.pending -= 1;
        let result = p
            .service
            .checked_add(1)
            .ok_or(TaskScopeError::Calls)
            .and_then(|next| {
                p.service = next;
                pending
                    .task
                    .admit_outbound(&pending.capability, pending.tokens)
            })
            .map(|()| outbound(pending.request, &pending.task));
        Some(TaskDispatch {
            program: id,
            result,
        })
    }

    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Explicit lifecycle cleanup; never remove a program while requests remain.
    pub fn remove(&mut self, program: u64) -> Result<(), TaskScopeError> {
        let p = self
            .programs
            .get(&program)
            .ok_or(TaskScopeError::UnknownProgram)?;
        if !p.queue.is_empty() {
            return Err(TaskScopeError::QueueFull);
        }
        p.root.cancel()?;
        self.programs.remove(&program);
        Ok(())
    }
}
