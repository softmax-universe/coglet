//! Wire command/reply envelope over the ledger.

use super::ledger::Ledger;
use super::model::{Claim, Density, Query, Reject, Resolution};
use super::validate::{MAX_ID, bad, bounded};
use serde::{Deserialize, Serialize};

/// Parsed belief commands; the wire form is the memory guest's `op` envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BeliefCommand {
    Append(Box<Claim>),
    Resolve(Query),
    Density(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum BeliefReply {
    Appended { id: String, claims: usize },
    Rejected { reject: Reject },
    Resolved { resolution: Resolution },
    Density { density: Density },
}

/// Apply one command. Only `BeliefAppend` can mutate, and only atomically.
pub fn apply(ledger: &mut Ledger, command: BeliefCommand) -> BeliefReply {
    match command {
        BeliefCommand::Append(claim) => {
            let claim = *claim;
            let id = claim.id.clone();
            match ledger.append(claim) {
                Ok(()) => BeliefReply::Appended {
                    id,
                    claims: ledger.len(),
                },
                Err(reject) => BeliefReply::Rejected { reject },
            }
        }
        BeliefCommand::Resolve(query) => BeliefReply::Resolved {
            resolution: ledger.resolve(&query),
        },
        BeliefCommand::Density(namespace) => {
            if !bounded(&namespace, MAX_ID, false) {
                return BeliefReply::Rejected {
                    reject: bad("namespace"),
                };
            }
            BeliefReply::Density {
                density: ledger.density(&namespace),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub inbox_id: String,
    pub reply: BeliefReply,
}
