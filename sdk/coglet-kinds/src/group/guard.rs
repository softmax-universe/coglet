//! Coglets that a group brings back though they are no members of it.
use super::{Member, State, Status};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

/// In front of the id of a guarded coglet, where members have their name. A group
/// that could guard only one kept it under this among the members.
pub(super) const GUARDED: &str = "(guarded)";

/// Paths as a list, as the only one, or none.
pub(super) fn one_or_many<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Guards {
        Many(Vec<String>),
        One(Option<String>),
    }
    Ok(match Guards::deserialize(from)? {
        Guards::Many(paths) => paths,
        Guards::One(path) => path.into_iter().collect(),
    })
}

/// A member or, by its id after [`GUARDED`], a guarded coglet.
pub(super) fn find<'a>(
    name: &str,
    members: &'a mut BTreeMap<String, Member>,
    guarded: &'a mut BTreeMap<String, Member>,
) -> Option<&'a mut Member> {
    match name.strip_prefix(GUARDED) {
        Some(coglet) => guarded.get_mut(coglet),
        None => members.get_mut(name),
    }
}

/// The guarded coglet with this id, from now on if it was not one yet. An empty path
/// is not known.
pub(super) fn guard<'a>(state: &'a mut State, coglet: &str, path: &str) -> &'a mut Member {
    // Another one that was there before is gone.
    let other = |id: &String, m: &Member| id != coglet && m.path == path && !path.is_empty();
    state.guarded.retain(|id, m| !other(id, m));
    let member = state
        .guarded
        .entry(coglet.to_owned())
        .or_insert_with(|| Member {
            status: Status::Up,
            coglet: coglet.to_owned(),
            ..Member::default()
        });
    if !path.is_empty() {
        path.clone_into(&mut member.path);
    }
    member
}
