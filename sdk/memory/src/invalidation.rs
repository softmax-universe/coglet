//! Caller-owned, off-fast-loop graph analysis. No storage, receipts or authority
//! state is mutated. IDs/edges are declarations, not proof of provenance or consent.
//! A returned target/head MUST still pass the embedding store's live admission,
//! quarantine and revocation checks. Omitting an invalidation cannot restore data.
//!
//! All edges point from older/source to newer/dependent. `Provenance` and
//! `Reachability` have identical dependency semantics; `Supersedes` additionally
//! defines evolution. For each explicit invalidation we report every transitively
//! reachable target not *already explicitly invalidated*. These are pending
//! invalidation targets, NOT globally authorized reads. Traversal continues through
//! invalidated intermediates. No implicit deletion or cascading write occurs.
//!
//! Evolution maps every node to its unique terminal supersedes descendant. A
//! fork with distinct terminals refuses, even if a terminal is invalidated; a
//! diamond converging on one terminal is unambiguous. An explicitly invalidated
//! terminal has no eligible head (never fall back to an old receipt).
//!
//! The entire graph, including disconnected components and all edge kinds, must
//! be a DAG. Empty/oversized IDs, duplicate IDs/edges/invalidations, unknown
//! references, cycles, ambiguous heads and exceeded budgets refuse atomically.
//! No partial result escapes. Input order does not affect successful results;
//! vectors are lexicographically sorted by IDs. Error precedence is unspecified.
//!
//! ```
//! use coglet_memory::invalidation::{analyze, Edge, Kind, Limits};
//! let nodes = ["draft", "revision", "summary"];
//! let edges = [Edge { from: "draft", to: "revision", kind: Kind::Supersedes },
//!              Edge { from: "revision", to: "summary", kind: Kind::Provenance }];
//! let result = analyze(&nodes, &edges, &["draft"], Limits::default())?;
//! assert_eq!(result.targets, vec![("draft", "revision"), ("draft", "summary")]);
//! assert_eq!(result.heads, vec![("draft", Some("revision")),
//!     ("revision", Some("revision")), ("summary", Some("summary"))]);
//! # Ok::<(), coglet_memory::invalidation::Error>(())
//! ```

use std::collections::{BTreeMap, BTreeSet};

/// Hard ceilings apply even when the caller supplies larger budgets.
pub const MAX_NODES: usize = 2048;
pub const MAX_EDGES: usize = 8192;
pub const MAX_DEPTH: usize = 256;
pub const MAX_WORK: usize = 1_000_000;
pub const MAX_OUTPUT: usize = 16384;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Provenance,
    Reachability,
    Supersedes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub kind: Kind,
}

/// Depth counts edges on the longest path across ALL kinds. Work counts input
/// entries validated, nodes removed by topological sort, edges scanned there,
/// supersedes edges resolved, and nodes/edges visited per invalidation traversal.
/// Ordered-container comparisons are bounded by node/edge ceilings and 128-byte
/// IDs, rather than individually metered. Output counts target pairs + head rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub nodes: usize,
    pub edges: usize,
    pub depth: usize,
    pub work: usize,
    pub output: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: MAX_NODES,
            edges: MAX_EDGES,
            depth: MAX_DEPTH,
            work: MAX_WORK,
            output: MAX_OUTPUT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Malformed,
    Duplicate,
    Dangling,
    Cycle,
    AmbiguousHead,
    Nodes,
    Edges,
    Depth,
    Work,
    Output,
}

/// Borrowed ID-only plan; original dated receipts remain owned by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis<'a> {
    /// (explicit trigger, reachable not-yet-invalidated target), unique and sorted.
    pub targets: Vec<(&'a str, &'a str)>,
    /// (node, unique evolutionary terminal), None if that terminal is invalidated.
    pub heads: Vec<(&'a str, Option<&'a str>)>,
}

struct Budget {
    work: usize,
    output: usize,
}

impl Budget {
    fn step(&mut self) -> Result<(), Error> {
        self.work = self.work.checked_sub(1).ok_or(Error::Work)?;
        Ok(())
    }
    fn emit(&mut self) -> Result<(), Error> {
        self.output = self.output.checked_sub(1).ok_or(Error::Output)?;
        Ok(())
    }
}

/// Pure bounded snapshot computation. No callbacks, I/O, grants, writes or global
/// state; refusal leaves every caller-owned input and receipt unchanged.
pub fn analyze<'a>(
    nodes: &[&'a str],
    edges: &[Edge<'a>],
    invalidated: &[&str],
    limits: Limits,
) -> Result<Analysis<'a>, Error> {
    if nodes.len() > limits.nodes.min(MAX_NODES) || invalidated.len() > nodes.len() {
        return Err(Error::Nodes);
    }
    if edges.len() > limits.edges.min(MAX_EDGES) {
        return Err(Error::Edges);
    }
    let mut budget = Budget {
        work: limits.work.min(MAX_WORK),
        output: limits.output.min(MAX_OUTPUT),
    };
    let mut ids = BTreeMap::new();
    for &id in nodes {
        budget.step()?;
        if id.is_empty() || id.len() > crate::MAX_ID_BYTES {
            return Err(Error::Malformed);
        }
        if ids.insert(id, 0).is_some() {
            return Err(Error::Duplicate);
        }
    }
    for (index, value) in ids.values_mut().enumerate() {
        *value = index;
    }
    let names: Vec<_> = ids.keys().copied().collect();
    // Check length before lookup, including dangling references, to bound comparisons.
    let lookup = |id: &str| -> Result<usize, Error> {
        if id.is_empty() || id.len() > crate::MAX_ID_BYTES {
            return Err(Error::Malformed);
        }
        ids.get(id).copied().ok_or(Error::Dangling)
    };
    let mut invalid = BTreeSet::new();
    for id in invalidated {
        budget.step()?;
        if !invalid.insert(lookup(id)?) {
            return Err(Error::Duplicate);
        }
    }
    let mut outgoing = vec![Vec::new(); nodes.len()];
    let mut evolution = vec![Vec::new(); nodes.len()];
    let mut incoming = vec![0usize; nodes.len()];
    let mut unique = BTreeSet::new();
    for edge in edges {
        budget.step()?;
        let from = lookup(edge.from)?;
        let to = lookup(edge.to)?;
        if !unique.insert((from, to, edge.kind)) {
            return Err(Error::Duplicate);
        }
        outgoing[from].push(to);
        incoming[to] += 1;
        if edge.kind == Kind::Supersedes {
            evolution[from].push(to);
        }
    }
    let mut ready: BTreeSet<_> = incoming
        .iter()
        .enumerate()
        .filter_map(|(i, &count)| (count == 0).then_some(i))
        .collect();
    let mut order = Vec::new();
    let mut depths = vec![0usize; nodes.len()];
    while let Some(node) = ready.pop_first() {
        budget.step()?;
        order.push(node);
        for &to in &outgoing[node] {
            budget.step()?;
            depths[to] = depths[to].max(depths[node] + 1);
            if depths[to] > limits.depth.min(MAX_DEPTH) {
                return Err(Error::Depth);
            }
            incoming[to] -= 1;
            if incoming[to] == 0 {
                ready.insert(to);
            }
        }
    }
    if order.len() != nodes.len() {
        return Err(Error::Cycle);
    }
    let mut terminals: Vec<_> = (0..nodes.len()).collect();
    for &node in order.iter().rev() {
        let mut head = None;
        for &to in &evolution[node] {
            budget.step()?;
            let terminal = terminals[to];
            if head.is_some_and(|old| old != terminal) {
                return Err(Error::AmbiguousHead);
            }
            head = Some(terminal);
        }
        if let Some(head) = head {
            terminals[node] = head;
        }
    }
    let mut heads = Vec::new();
    for (node, &terminal) in terminals.iter().enumerate() {
        budget.emit()?;
        heads.push((
            names[node],
            (!invalid.contains(&terminal)).then_some(names[terminal]),
        ));
    }
    let mut targets = Vec::new();
    for &trigger in &invalid {
        let mut seen = BTreeSet::from([trigger]);
        let mut pending = vec![trigger];
        while let Some(node) = pending.pop() {
            budget.step()?;
            for &to in &outgoing[node] {
                budget.step()?;
                if seen.insert(to) {
                    pending.push(to);
                    if !invalid.contains(&to) {
                        budget.emit()?;
                        targets.push((names[trigger], names[to]));
                    }
                }
            }
        }
    }
    targets.sort_unstable();
    Ok(Analysis { targets, heads })
}
