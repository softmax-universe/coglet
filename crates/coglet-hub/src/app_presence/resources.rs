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
pub(super) fn validate_catalog(domain: &str, catalog: &[Value]) -> Result<(), String> {
    let computer = domain == "computer";
    let max = if computer {
        coglet_llm::computer::CAPABILITIES.len() + 1
    } else {
        64
    };
    if catalog.len() > max
        || (!computer
            && serde_json::to_vec(catalog)
                .map_err(|_| "invalid catalog")?
                .len()
                > 65_536)
    {
        return Err("catalog too large".into());
    }
    let mut names = BTreeSet::new();
    for cap in catalog {
        let name = cap["name"].as_str().ok_or("invalid capability")?;
        let allowed = if computer {
            coglet_llm::computer::CAPABILITIES.contains(&name) || name == super::chrome::PRESS
        } else {
            capability_name(name) && !matches!(name, "docs.read" | "skills.read")
        };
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
