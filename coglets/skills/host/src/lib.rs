//! `coglet-skills-host` — native host plumbing for the Active Self-Managing Skills Coglet (Phase 1b).
//!
//! * [`CaosTreeStore`]: a [`coglet_skills::SkillStore`] over a CAOS/Git working tree (or any local
//!   directory), with a strict path guard, atomic writes, a deterministic [`CaosTreeStore::rebuild_index`]
//!   for post-merge repair, corpus-sync message builders and cohort-aware `TreeDelta` application
//!   (only `CohortTag::Lkg(_)` deltas ever reach the live tree).
//! * [`SnapshotSkillsView`]: a read-only [`coglet_skills::ReadOnlySkillStore`] over a runtime / fs snapshot
//!   or a directory, so local hosts answer skill queries without growing the coglet inbox.
//! * [`prepare_factory_admit`]: turns a Factory capability proposal into a metadata-only
//!   [`coglet_skills::SkillsIn::PutSkill`], persisting script bodies as content-addressed blobs.

mod caos;
mod factory_admit;
mod guard;
mod view;

pub use caos::{CaosTreeStore, TreeDelta};
pub use factory_admit::{FactoryAdmit, FactoryAdmitError, prepare_factory_admit};
pub use view::SnapshotSkillsView;
