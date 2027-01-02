//! Bounded adapter reference indices. These are data, never cogent policy.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) const MAX_RESOURCE_REPLY: usize = 262_144;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AdapterResource {
    pub id: String,
    pub name: String,
    pub summary: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}
fn text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn resource_id(s: &str) -> bool {
    text(s, 128)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn capability_name(s: &str) -> bool {
    s.len() <= 128
        && s.contains('.')
        && s.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}
/// Maximum pre-filter catalog entries accepted from a newer `computer` peer before
/// unknown capabilities are stripped for mixed-version compatibility.
const MAX_COMPUTER_PREFILTER: usize = 256;

/// What every tool of a `planner: true` domain starts with.
pub(super) fn planner_prefix(domain: &str) -> String {
    domain.replace('-', "_") + "."
}

/// A planner domain's tools stand next to the Mac's, so its name must not be one of theirs.
fn validate_planner(domain: &str, catalog: &[Value]) -> Result<(), String> {
    let prefix = planner_prefix(domain);
    let mut reserved = coglet_llm::computer::CAPABILITIES
        .iter()
        .filter_map(|cap| cap.split('.').next())
        .chain(["computer", "chrome", "app", "docs", "skills"]);
    if !domain.starts_with(|c: char| c.is_ascii_lowercase())
        || reserved.any(|name| name == prefix.trim_end_matches('.'))
    {
        return Err("reserved planner domain".into());
    }
    let fits = |cap: &Value| {
        cap["name"]
            .as_str()
            .is_some_and(|name| name.starts_with(&prefix) && name.len() <= 64)
            && cap["parameters"]["type"] == "object"
            && cap.to_string().len() <= 8192
    };
    if !catalog.iter().all(fits) {
        return Err("unsupported planner capability".into());
    }
    Ok(())
}

pub(super) fn validate_and_filter_catalog(
    domain: &str,
    catalog: &mut Vec<Value>,
    planner: bool,
) -> Result<(), String> {
    if planner {
        validate_planner(domain, catalog)?;
    }
    let computer = domain == "computer";
    if computer {
        if catalog.len() > MAX_COMPUTER_PREFILTER {
            return Err("catalog too large".into());
        }
        let mut filtered = Vec::with_capacity(catalog.len());
        let mut dropped = Vec::new();
        let mut names = BTreeSet::new();
        for cap in catalog.drain(..) {
            let name = cap["name"].as_str().ok_or("invalid capability")?;
            let known =
                coglet_llm::computer::CAPABILITIES.contains(&name) || name == super::chrome::PRESS;
            if !known {
                dropped.push(name.to_owned());
                continue;
            }
            if !names.insert(name.to_owned()) || cap["parameters"]["type"] != "object" {
                return Err("unsupported capability".into());
            }
            filtered.push(cap);
        }
        if !dropped.is_empty() {
            eprintln!(
                "app_presence: filtered {} unknown computer capabilities: {}",
                dropped.len(),
                dropped.join(", ")
            );
        }
        if filtered.len() > coglet_llm::computer::CAPABILITIES.len() + 1 {
            return Err("catalog too large".into());
        }
        *catalog = filtered;
        return Ok(());
    }
    if catalog.len() > 64
        || serde_json::to_vec(catalog)
            .map_err(|_| "invalid catalog")?
            .len()
            > 65_536
    {
        return Err("catalog too large".into());
    }
    let mut names = BTreeSet::new();
    for cap in catalog.iter() {
        let name = cap["name"].as_str().ok_or("invalid capability")?;
        let allowed = capability_name(name) && !matches!(name, "docs.read" | "skills.read");
        if !allowed || !names.insert(name) || cap["parameters"]["type"] != "object" {
            return Err("unsupported capability".into());
        }
    }
    Ok(())
}
pub(super) fn validate_resources(resources: &[AdapterResource]) -> Result<(), String> {
    if resources.len() > 64
        || serde_json::to_vec(resources)
            .map_err(|_| "invalid resources")?
            .len()
            > 65_536
    {
        return Err("resource index too large".into());
    }
    let mut ids = BTreeSet::new();
    for r in resources {
        if !resource_id(&r.id)
            || !ids.insert(&r.id)
            || !text(&r.name, 128)
            || !text(&r.summary, 512)
            || r.triggers.len() > 16
            || r.triggers.iter().any(|s| !text(s, 128))
            || r.version.as_ref().is_some_and(|s| !text(s, 64))
            || r.sha256.as_ref().is_some_and(|s| {
                s.len() != 64
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err("invalid resource manifest".into());
        }
    }
    Ok(())
}
