//! Pure, in-memory invoke admission; no dispatch, TaskScope, wire format or clock.
//!
//! Each successful invoke reserves its entire token/cost allowance from its
//! parent, without refunds. Depth limits nesting, not sibling count. All three
//! child limits must be positive and strictly below the parent's remaining
//! limits at admission. Rejected attempts are journaled but never change limits.
//! Integer cost units are chosen by the caller and must be consistent throughout
//! a composition (for example microdollars); there is no floating-point rounding.

/// A limit request, not authority to create a child outside its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvokeBudget {
    pub depth: u32,
    pub tokens: u64,
    pub cost: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvokeError {
    /// At least one requested or remaining dimension is zero.
    Exhausted,
    /// At least one requested dimension is equal to or above its parent limit.
    NotStrictlyDecreasing,
}

/// One deterministic admission record per attempt, including refusals.
/// Target and payload are caller-selected types; replay compares their values.
/// IDs are journal positions, with no clock, randomness or global counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvokeRecord<T, P> {
    pub id: usize,
    pub parent: Option<usize>,
    pub target: T,
    pub payload: P,
    pub inherited: InvokeBudget,
    pub requested: InvokeBudget,
    pub outcome: Result<(), InvokeError>,
}

struct State {
    id: Option<usize>,
    remaining: InvokeBudget,
}

/// Owns one composition's root allowance and append-only admission journal.
/// It cannot be cloned: a copied budget is never a copied allocation.
pub struct InvokeJournal<T, P> {
    root: State,
    records: Vec<InvokeRecord<T, P>>,
}

impl<T, P> InvokeJournal<T, P> {
    pub fn new(budget: InvokeBudget) -> Self {
        Self {
            root: State {
                id: None,
                remaining: budget,
            },
            records: Vec::new(),
        }
    }

    pub fn remaining(&self) -> InvokeBudget {
        self.root.remaining
    }

    pub fn records(&self) -> &[InvokeRecord<T, P>] {
        &self.records
    }

    pub fn invoke(
        &mut self,
        target: T,
        payload: P,
        budget: InvokeBudget,
    ) -> Result<InvokeContext<'_, T, P>, InvokeError> {
        let state = admit(&mut self.root, &mut self.records, target, payload, budget)?;
        Ok(InvokeContext {
            state,
            records: &mut self.records,
        })
    }
}

/// A borrowed child allocation. Nested calls can only draw from this child.
/// The exclusive borrow prevents concurrently reusing an ancestor allocation.
/// Dropping a child does not refund reserved resources, even after failure.
pub struct InvokeContext<'a, T, P> {
    state: State,
    records: &'a mut Vec<InvokeRecord<T, P>>,
}

impl<T, P> InvokeContext<'_, T, P> {
    pub fn remaining(&self) -> InvokeBudget {
        self.state.remaining
    }

    pub fn invoke(
        &mut self,
        target: T,
        payload: P,
        budget: InvokeBudget,
    ) -> Result<InvokeContext<'_, T, P>, InvokeError> {
        let state = admit(&mut self.state, self.records, target, payload, budget)?;
        Ok(InvokeContext {
            state,
            records: self.records,
        })
    }
}

fn admit<T, P>(
    parent: &mut State,
    records: &mut Vec<InvokeRecord<T, P>>,
    target: T,
    payload: P,
    requested: InvokeBudget,
) -> Result<State, InvokeError> {
    let inherited = parent.remaining;
    let outcome = if [
        inherited.tokens,
        inherited.cost,
        requested.tokens,
        requested.cost,
    ]
    .contains(&0)
        || inherited.depth == 0
        || requested.depth == 0
    {
        Err(InvokeError::Exhausted)
    } else if requested.depth >= inherited.depth
        || requested.tokens >= inherited.tokens
        || requested.cost >= inherited.cost
    {
        Err(InvokeError::NotStrictlyDecreasing)
    } else {
        Ok(())
    };
    let id = records.len();
    records.push(InvokeRecord {
        id,
        parent: parent.id,
        target,
        payload,
        inherited,
        requested,
        outcome,
    });
    outcome?;
    // Comparisons above prove subtraction cannot underflow. Reserve before
    // exposing the child; neither sibling calls nor drops can reuse its funds.
    parent.remaining.tokens -= requested.tokens;
    parent.remaining.cost -= requested.cost;
    Ok(State {
        id: Some(id),
        remaining: requested,
    })
}
