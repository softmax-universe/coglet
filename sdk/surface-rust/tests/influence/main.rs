//! Influence ledger integration tests, grouped by concern.

use coglet_surface_rust::influence::Candidate;

mod bounds;
mod feedback;
mod snapshot;

fn cand(id: &str, revision: u64) -> Candidate {
    Candidate {
        id: id.into(),
        revision,
    }
}
