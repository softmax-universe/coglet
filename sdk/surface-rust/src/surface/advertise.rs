//! What a backend's declared operations become on the wire.
use crate::backend::Backend;
use crate::catalog::{Direction, LinkCatalog, UNQUALIFIED, required_resources, schema_uri};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

/// What the surface advertised and what it refused to advertise (and why).
#[derive(Clone, Debug, Default)]
pub struct Advertisement {
    pub entries: Vec<Json>,
    pub operations: BTreeSet<String>,
    pub resources: BTreeSet<String>,
    /// Backend-declared operations that were NOT advertised, with the reason.
    pub withheld: Vec<(String, &'static str)>,
}

pub(super) fn advertise(
    cat: LinkCatalog<'_>,
    backend: &dyn Backend,
    sole_owner: bool,
) -> Advertisement {
    let declared = backend.operations();
    let mut adv = Advertisement::default();
    let session_ok =
        declared.contains("speech.session_open") && !backend.session_routes().is_empty();
    let mut by_entry: BTreeMap<String, [Vec<String>; 3]> = BTreeMap::new();
    // Per advertised operation: schema URI and the resources it makes exclusive.
    let mut bound: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for name in &declared {
        if let Some((extension, direction)) = cat.extension_op(name) {
            let (slot, wire) = match direction {
                Direction::Event => (0, "event"),
                Direction::Read => (1, "read"),
                _ => (2, "action"),
            };
            // Extension operations are single-owner; the runtime refuses them
            // on a link bound to more than one coglet.
            if !sole_owner {
                adv.withheld
                    .push((name.clone(), "extension needs exactly one bound coglet"));
                continue;
            }
            // Without a declared result the outcome result is `{}`.
            if direction == Direction::Action
                && !backend.returns_result(name)
                && extension.check(name, wire, true, &json!({})).is_err()
            {
                adv.withheld
                    .push((name.clone(), "action output needs a result"));
                continue;
            }
            let Ok((entry, uri)) = extension.binding(name, wire) else {
                adv.withheld
                    .push((name.clone(), "invalid extension binding"));
                continue;
            };
            let resources = extension.resources(name);
            let resources = resources.iter().map(|r| (*r).to_owned()).collect();
            bound.insert(name.clone(), (uri, resources));
            by_entry.entry(entry).or_default()[slot].push(name.clone());
            adv.operations.insert(name.clone());
            continue;
        }
        let Some(op) = cat.core.op(name) else {
            adv.withheld
                .push((name.clone(), "not in the pinned catalog"));
            continue;
        };
        let Some(entry) = &op.entry else {
            adv.withheld.push((name.clone(), "not a surface operation"));
            continue;
        };
        if UNQUALIFIED.contains(&name.as_str()) || op.direction == Direction::Gateway {
            adv.withheld.push((
                name.clone(),
                "unqualified optional operation (open M1 gate)",
            ));
            continue;
        }
        if entry == "speech.session" && !session_ok {
            adv.withheld.push((
                name.clone(),
                "provider session needs session_open and allowlisted routes",
            ));
            continue;
        }
        if name == "speech.config" && backend.speech_config().is_none() {
            adv.withheld
                .push((name.clone(), "no installed speech configuration"));
            continue;
        }
        let slot = match op.direction {
            Direction::Event => 0,
            Direction::Read => 1,
            _ => 2,
        };
        let (rule, resources) = if op.direction == Direction::Read {
            (op.output.as_deref().unwrap_or(&op.input), Vec::new())
        } else {
            let resources = required_resources(name);
            (
                op.input.as_str(),
                resources.iter().map(|s| (*s).to_owned()).collect(),
            )
        };
        bound.insert(name.clone(), (schema_uri(rule), resources));
        by_entry.entry(entry.clone()).or_default()[slot].push(name.clone());
        if op.direction == Direction::FixtureEventAction {
            by_entry.entry(entry.clone()).or_default()[0].push(name.clone());
        }
        adv.operations.insert(name.clone());
    }
    for (entry, [events, reads, actions]) in by_entry {
        let mut exclusive = BTreeSet::new();
        let mut schemas = serde_json::Map::new();
        for n in events.iter().chain(&reads).chain(&actions) {
            let (uri, resources) = &bound[n];
            schemas.insert(n.clone(), json!(uri));
            exclusive.extend(resources.iter().cloned());
        }
        adv.resources.extend(exclusive.iter().cloned());
        adv.entries.push(json!({
            "name": entry, "events": events, "reads": reads, "actions": actions,
            "exclusive": exclusive.into_iter().collect::<Vec<_>>(), "schemas": schemas,
        }));
    }
    adv
}
