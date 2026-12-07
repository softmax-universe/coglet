//! Pure host-side ingestion of static `io.modelcontextprotocol/skills` manifests.
//!
//! No network, filesystem, approval, or signing authority lives here. Retain the
//! original manifest for content-bound approval; `stage_mcp_skill_patch` verifies
//! raw fetched bytes, not frontmatter claims or server tool annotations. The
//! returned statement still needs a manager signature and boundary-owned
//! `Patch::prepare` (including executable verification and generation/CAS checks).
use crate::manage_patch::{MAX_PATCH, Patch, PatchError, code_path, code_tree_hash};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_SKILL_FILES: usize = 4096;

/// A `skills/list` or `skills/get` entry. Unknown metadata is not trusted or used.
/// Deserializing `resources: "dynamic"`, missing resources, or negative sizes
/// fails: this bridge deliberately accepts only complete static manifests.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SkillManifest {
    pub uri: String,
    pub resources: Vec<SkillResource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SkillResource {
    pub uri: String,
    pub digest: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileChange {
    pub path: String,
    /// Lowercase hex of the verified raw content, including empty files.
    pub bytes: String,
}

/// Unsigned `manage.patch` statement. `base` always identifies the supplied live
/// /code snapshot (even an empty one); this is not pre-install staging.
#[derive(Clone, Debug, Serialize)]
pub struct StagedSkillPatch {
    pub base: String,
    pub revision: String,
    pub generation: u64,
    pub files: Vec<FileChange>,
}

impl StagedSkillPatch {
    /// Use a zero signature to obtain `Patch::preimage`, then replace it with
    /// the manager's real signature. A placeholder never passes `prepare`.
    pub fn with_signature(&self, signature: &str) -> Result<Patch, PatchError> {
        let mut value = serde_json::to_value(self).map_err(|_| PatchError::Invalid("encoding"))?;
        value["signature"] = signature.into();
        Patch::from_value(value)
    }
}

fn hash_segment(bytes: &[u8]) -> String {
    format!("._sha256-{}", hex::encode(Sha256::digest(bytes)))
}

/// Byte-preserving escape grammar for ordinary components. Hash fallbacks are
/// content addressed (subject to SHA-256 collision resistance), not reversible;
/// retain the returned URI->path map rather than trying to decode hash names.
/// Literal sentinels and literal `_x` escapes cannot alias generated names.
pub fn encode_skill_segment(raw: &str) -> String {
    if raw.is_empty() {
        return "._empty".into();
    }
    let reserved =
        raw == "." || raw == ".." || raw.eq_ignore_ascii_case(".git") || raw.starts_with("._");
    let mut out = String::new();
    for (i, b) in raw.bytes().enumerate() {
        if (i == 0 && reserved)
            || (b == b'_' && raw.as_bytes().get(i + 1) == Some(&b'x'))
            || !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            use std::fmt::Write;
            write!(out, "_x{b:02x}").expect("String write");
        } else {
            out.push(b as char);
        }
        // Once too large, the whole original component is the hash input.
        if out.len() > 128 {
            return hash_segment(raw.as_bytes());
        }
    }
    out
}

fn split_uri(uri: &str) -> Result<(&str, &str), PatchError> {
    let (scheme, rest) = uri.split_once(':').ok_or(PatchError::Invalid("uri"))?;
    if !scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        || uri.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(PatchError::Invalid("uri"));
    }
    Ok((scheme, rest))
}

// Reserve a terminal level for ._value. Encode deep tails with length framing,
// not a slash-join that could conflate component boundaries.
fn bound_depth(mut parts: Vec<String>, max: usize) -> Vec<String> {
    if parts.len() > max {
        let tail = parts.split_off(max - 1);
        let mut digest = Sha256::new();
        for part in tail {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
        parts.push(format!("._sha256-{}", hex::encode(digest.finalize())));
    }
    parts
}

fn finish_projection(paths: BTreeMap<String, Vec<String>>) -> BTreeMap<String, String> {
    let directories: BTreeSet<String> = paths
        .values()
        .flat_map(|parts| {
            (1..parts.len())
                .map(|n| parts[..n].join("/"))
                .collect::<Vec<_>>()
        })
        .collect();
    paths
        .into_iter()
        .map(|(uri, parts)| {
            let mut path = parts.join("/");
            if directories.contains(&path) {
                path.push_str("/._value");
            }
            (uri, path)
        })
        .collect()
}

/// Project exact URI spellings without URL normalization or percent decoding.
/// Hierarchical URIs use scheme/authority/path; opaque URIs use
/// scheme/._opaque/body. Query/fragment bytes occupy a reserved ._suffix.
/// component. Empty components remain distinct. Resource/parent collisions use
/// ._value. Output is relative, <=32 levels and <=128 bytes per component.
/// Duplicate identical URIs coalesce; distinct URI collisions fail closed.
pub fn project_uri_paths(uris: &[String]) -> Result<BTreeMap<String, String>, PatchError> {
    if uris.len() > MAX_SKILL_FILES {
        return Err(PatchError::Size);
    }
    let mut paths = BTreeMap::new();
    for uri in uris {
        let (scheme, rest) = split_uri(uri)?;
        let (body, suffix) = rest
            .find(['?', '#'])
            .map_or((rest, None), |i| (&rest[..i], Some(&rest[i..])));
        let mut parts = vec![encode_skill_segment(scheme)];
        if let Some(hierarchical) = body.strip_prefix("//") {
            parts.extend(hierarchical.split('/').map(encode_skill_segment));
        } else {
            parts.push("._opaque".into());
            parts.push(encode_skill_segment(body));
        }
        if let Some(suffix) = suffix {
            let encoded = format!("._suffix.{}", encode_skill_segment(suffix));
            parts.push(if encoded.len() > 128 {
                hash_segment(suffix.as_bytes())
            } else {
                encoded
            });
        }
        paths.insert(uri.clone(), bound_depth(parts, 31));
    }
    checked_projection(finish_projection(paths))
}

fn checked_projection(
    paths: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, PatchError> {
    let mut unique = BTreeSet::new();
    for path in paths.values() {
        if !code_path(path) || !unique.insert(path) {
            return Err(PatchError::Invalid("projection_collision"));
        }
    }
    Ok(paths)
}

/// Namespace each skill by its exact root URI, not untrusted frontmatter.name:
/// equal names on different servers cannot overwrite one another. Long roots
/// use the same reserved SHA-256 component fallback as ordinary segments.
pub fn skill_slug(root: &str) -> Result<String, PatchError> {
    split_uri(root)?;
    Ok(encode_skill_segment(root))
}

fn skill_paths(root: &str, uris: &[String]) -> Result<BTreeMap<String, String>, PatchError> {
    let prefix = format!("{root}/");
    let namespace = format!("skills/{}", skill_slug(root)?);
    let mut paths = BTreeMap::new();
    for uri in uris {
        split_uri(uri)?;
        let relative = uri
            .strip_prefix(&prefix)
            .filter(|s| !s.is_empty())
            .ok_or(PatchError::Invalid("skill_root"))?;
        // No decoding or filesystem resolution: even dot and percent-encoded
        // traversal components become inert literal managed-code names.
        let parts = bound_depth(relative.split('/').map(encode_skill_segment).collect(), 29);
        paths.insert(uri.clone(), parts);
    }
    checked_projection(
        finish_projection(paths)
            .into_iter()
            .map(|(uri, path)| (uri, format!("{namespace}/{path}")))
            .collect(),
    )
}

fn valid_digest(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Stage verified additions/updates only, preserving all other /code files.
/// The fetched URI set must equal the unique manifest URI set: neither missing
/// content nor an unmanifested directory/read response is silently accepted.
/// Repeated identical declarations coalesce; conflicting duplicates refuse.
/// All inputs remain untouched on failure. Generation freshness, authority,
/// signing, executable validation, and atomic commit belong to the caller.
pub fn stage_mcp_skill_patch(
    manifest: &SkillManifest,
    fetched_files: &BTreeMap<String, Vec<u8>>,
    current_code_files: &BTreeMap<String, String>,
    generation: u64,
) -> Result<StagedSkillPatch, PatchError> {
    let root = manifest
        .uri
        .strip_suffix("/SKILL.md")
        .filter(|root| !root.is_empty())
        .ok_or(PatchError::Invalid("skill_entry"))?;
    if !(1..=MAX_SKILL_FILES).contains(&manifest.resources.len()) {
        return Err(PatchError::Size);
    }
    if generation == 0 {
        return Err(PatchError::Invalid("generation"));
    }
    let mut resources = BTreeMap::new();
    let mut total = 0u64;
    for resource in &manifest.resources {
        if !valid_digest(&resource.digest) {
            return Err(PatchError::Invalid("skill_digest"));
        }
        if let Some(old) = resources.insert(resource.uri.clone(), resource) {
            if old != resource {
                return Err(PatchError::Invalid("conflicting_manifest"));
            }
        } else {
            total = total.checked_add(resource.size).ok_or(PatchError::Size)?;
        }
    }
    // Hex doubles raw bytes; reject impossible patches before that allocation.
    if total > MAX_PATCH / 2 {
        return Err(PatchError::Size);
    }
    if !resources.contains_key(&manifest.uri) {
        return Err(PatchError::Invalid("skill_entry"));
    }
    if resources.len() != fetched_files.len() || resources.keys().ne(fetched_files.keys()) {
        return Err(PatchError::Invalid("skill_file_set"));
    }
    let paths = skill_paths(root, &resources.keys().cloned().collect::<Vec<_>>())?;
    let mut changes = BTreeMap::new();
    for (uri, resource) in resources {
        let bytes = &fetched_files[&uri];
        if bytes.len() as u64 != resource.size {
            return Err(PatchError::Invalid("skill_size"));
        }
        if format!("sha256:{}", hex::encode(Sha256::digest(bytes))) != resource.digest {
            return Err(PatchError::Invalid("skill_digest"));
        }
        changes.insert(paths[&uri].clone(), hex::encode(bytes));
    }
    for (path, bytes) in current_code_files {
        if !code_path(path)
            || !bytes.len().is_multiple_of(2)
            || !bytes
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(PatchError::Invalid("code_tree"));
        }
    }
    let base = code_tree_hash(current_code_files)?;
    let mut candidate = current_code_files.clone();
    candidate.extend(changes.clone());
    for path in candidate.keys() {
        for (i, _) in path.match_indices('/') {
            if candidate.contains_key(&path[..i]) {
                return Err(PatchError::Invalid("file_directory_collision"));
            }
        }
    }
    let staged = StagedSkillPatch {
        base,
        revision: code_tree_hash(&candidate)?,
        generation,
        files: changes
            .into_iter()
            .map(|(path, bytes)| FileChange { path, bytes })
            .collect(),
    };
    // Include canonical encoding overhead and a full signature in the bound.
    staged.with_signature(&"00".repeat(64))?;
    Ok(staged)
}
