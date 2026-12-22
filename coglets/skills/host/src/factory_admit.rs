//! Bridge from `coglets/factory` capability proposals to the skills coglet.
//!
//! [`prepare_factory_admit`] turns one retained proposal (`memory.skills.script.v1`,
//! `memory.skills.recipe.v1` or `memory.skills.habit.v1`, as JSON) into a metadata-only
//! [`SkillsIn::PutSkill`]. Executable JavaScript never travels through `/data/inbox.jsonl`: it is
//! verified against its declared digest (fail-closed) and written once, atomically, to a
//! content-addressed blob `<blobs_dir>/<64 hex>.js`; the record carries only `code_sha256`.

use std::path::{Path, PathBuf};

use coglet_skills::model::{
    MAX_DESCRIPTION_BYTES, MAX_INLINE_PAYLOAD_BYTES, MAX_PARAMS_SCHEMA_BYTES,
};
use coglet_skills::{
    ModelError, ScopeProfile, SkillKind, SkillOrigin, SkillPath, SkillRecord, SkillStatus, SkillsIn,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::guard::atomic_write;

pub const SCRIPT_FORMAT: &str = "memory.skills.script.v1";
pub const RECIPE_FORMAT: &str = "memory.skills.recipe.v1";
pub const HABIT_FORMAT: &str = "memory.skills.habit.v1";

/// Largest script body the host will persist (Factory's own ceiling is 16 KiB).
const MAX_CODE_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactoryAdmitError {
    /// Not an object, unknown `format`, or a field has the wrong shape.
    Malformed(String),
    /// The script body does not hash to its declared digest (tampered or corrupt proposal).
    DigestMismatch { declared: String, actual: String },
    /// A size ceiling was exceeded (inert payload, code, description or schema).
    TooLarge(&'static str),
    /// The resulting record failed `SkillRecord::validate`.
    Invalid(ModelError),
    /// The blob could not be written.
    Blob(String),
}

impl std::fmt::Display for FactoryAdmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(m) => write!(f, "malformed factory proposal: {m}"),
            Self::DigestMismatch { declared, actual } => {
                write!(
                    f,
                    "script digest mismatch: declared {declared}, actual {actual}"
                )
            }
            Self::TooLarge(w) => write!(f, "{w} exceeds its byte ceiling"),
            Self::Invalid(e) => write!(f, "{e}"),
            Self::Blob(m) => write!(f, "blob write failed: {m}"),
        }
    }
}

impl std::error::Error for FactoryAdmitError {}

impl From<ModelError> for FactoryAdmitError {
    fn from(e: ModelError) -> Self {
        Self::Invalid(e)
    }
}

/// Result of a successful preparation.
#[derive(Clone, Debug, PartialEq)]
pub struct FactoryAdmit {
    /// Ready to deliver to the skills coglet; carries no script source.
    pub command: SkillsIn,
    /// Blob holding the script body (`Script` only).
    pub blob_path: Option<PathBuf>,
}

/// Prepares the admission of one Factory proposal.
///
/// * `proposal_id` — the retained row key reported by Factory's completion log.
/// * `proposal` — the proposal JSON as serialized by Factory.
/// * `path` — canonical skill address chosen by the host (`<cat>/<name>[/<sub>]`, never `local/..`).
/// * `description` — required for recipes (they carry none); optional override for habits; scripts
///   use their own description unless one is supplied.
/// * `expected_revision` — optimistic concurrency token for `PutSkill` (`None` creates).
/// * `blobs_dir` — where script bodies are persisted.
pub fn prepare_factory_admit(
    proposal_id: &str,
    proposal: &Value,
    path: &str,
    description: Option<&str>,
    expected_revision: Option<u64>,
    blobs_dir: &Path,
) -> Result<FactoryAdmit, FactoryAdmitError> {
    let bad = |m: &str| FactoryAdmitError::Malformed(m.to_owned());
    let obj = proposal
        .as_object()
        .ok_or_else(|| bad("proposal is not an object"))?;
    let format = str_field(obj, "format")?;
    let sp = SkillPath::canonical(path)?;
    let revision = expected_revision.map_or(1, |r| r + 1);
    let legacy_id = obj.get("id").and_then(Value::as_str).map(str::to_owned);
    let origin = SkillOrigin::Factory {
        proposal_id: proposal_id.to_owned(),
        legacy_id,
    };
    let base =
        |title: String, description: String, kind: SkillKind, params_schema: Value| SkillRecord {
            path: sp.full(),
            canonical_path: sp.canonical_path().to_owned(),
            category: sp.category().to_owned(),
            title,
            description,
            tags: Vec::new(),
            kind,
            params_schema,
            scope: ScopeProfile::default(),
            optional_ops: Vec::new(),
            deps: Vec::new(),
            origin: origin.clone(),
            status: SkillStatus::Active,
            revision,
            code_sha256: None,
            runtime_target: None,
            inline_payload: None,
        };
    let title = title_of(obj, &sp);

    let (record, blob_path) = match format {
        SCRIPT_FORMAT => {
            if obj.get("kind").and_then(Value::as_str) != Some("script") {
                return Err(bad("script proposal must have kind `script`"));
            }
            let code = str_field(obj, "code")?;
            let declared = str_field(obj, "digest")?;
            if code.len() > MAX_CODE_BYTES {
                return Err(FactoryAdmitError::TooLarge("script code"));
            }
            let hex = hex::encode(Sha256::digest(code.as_bytes()));
            let actual = format!("sha256:{hex}");
            if actual != declared {
                return Err(FactoryAdmitError::DigestMismatch {
                    declared: declared.to_owned(),
                    actual,
                });
            }
            let desc = description
                .map(str::to_owned)
                .or_else(|| {
                    obj.get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .ok_or_else(|| bad("script proposal has no description"))?;
            let schema = obj
                .get("params_schema")
                .cloned()
                .ok_or_else(|| bad("script proposal has no params_schema"))?;
            let mut rec = base(title, desc, SkillKind::Script, schema);
            rec.code_sha256 = Some(actual);
            rec.runtime_target = Some(str_field(obj, "target")?.to_owned());
            // Validate the whole record before touching the disk: no orphan blob for a bad record.
            check_record(&rec)?;
            let blob = blobs_dir.join(format!("{hex}.js"));
            atomic_write(&blob, code.as_bytes())
                .map_err(|e| FactoryAdmitError::Blob(e.to_string()))?;
            (rec, Some(blob))
        }
        RECIPE_FORMAT => {
            let desc = description
                .ok_or_else(|| bad("recipe proposals carry no description; supply one"))?
                .to_owned();
            let payload = inert_payload(proposal)?;
            let mut rec = base(title, desc, SkillKind::Recipe, json!({ "type": "object" }));
            rec.inline_payload = Some(payload);
            (rec, None)
        }
        HABIT_FORMAT => {
            if obj.get("kind").and_then(Value::as_str) != Some("habit") {
                return Err(bad("habit proposal must have kind `habit`"));
            }
            let desc = description.map(str::to_owned).unwrap_or_else(|| {
                let req = obj
                    .get("request_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("request");
                format!("Verified habit for `{req}` requests")
            });
            let payload = inert_payload(proposal)?;
            let mut rec = base(title, desc, SkillKind::Habit, habit_schema(obj)?);
            rec.inline_payload = Some(payload);
            (rec, None)
        }
        other => return Err(bad(&format!("unknown proposal format `{other}`"))),
    };
    check_record(&record)?;
    Ok(FactoryAdmit {
        command: SkillsIn::PutSkill {
            record,
            expected_revision,
        },
        blob_path,
    })
}

fn check_record(rec: &SkillRecord) -> Result<(), FactoryAdmitError> {
    if rec.description.len() > MAX_DESCRIPTION_BYTES {
        return Err(FactoryAdmitError::TooLarge("description"));
    }
    let schema_len = serde_json::to_vec(&rec.params_schema)
        .map_err(|e| FactoryAdmitError::Malformed(e.to_string()))?
        .len();
    if schema_len > MAX_PARAMS_SCHEMA_BYTES {
        return Err(FactoryAdmitError::TooLarge("params_schema"));
    }
    rec.validate().map_err(FactoryAdmitError::from)
}

/// Compact JSON of the proposal, bounded to `MAX_INLINE_PAYLOAD_BYTES` (6 KiB).
fn inert_payload(proposal: &Value) -> Result<String, FactoryAdmitError> {
    let text =
        serde_json::to_string(proposal).map_err(|e| FactoryAdmitError::Malformed(e.to_string()))?;
    if text.len() > MAX_INLINE_PAYLOAD_BYTES {
        return Err(FactoryAdmitError::TooLarge("inert payload"));
    }
    Ok(text)
}

/// `{"type":"object","properties":{<name>:{"type":<t>}},"required":[..]}` from `parameter_types`.
fn habit_schema(obj: &Map<String, Value>) -> Result<Value, FactoryAdmitError> {
    let types = obj
        .get("parameter_types")
        .and_then(Value::as_object)
        .ok_or_else(|| FactoryAdmitError::Malformed("habit has no parameter_types".into()))?;
    let mut props = Map::new();
    let mut required = Vec::new();
    for (name, ty) in types {
        let json_ty = match ty.as_str() {
            Some("boolean") => "boolean",
            Some("integer") => "integer",
            Some("text") => "string",
            _ => {
                return Err(FactoryAdmitError::Malformed(format!(
                    "parameter `{name}` has an unknown type"
                )));
            }
        };
        props.insert(name.clone(), json!({ "type": json_ty }));
        required.push(Value::String(name.clone()));
    }
    Ok(json!({ "type": "object", "properties": props, "required": required }))
}

fn str_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, FactoryAdmitError> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| FactoryAdmitError::Malformed(format!("missing string field `{key}`")))
}

/// Title: the proposal's `skill_name` when present, else the last path segment; clamped to 96 bytes.
fn title_of(obj: &Map<String, Value>, sp: &SkillPath) -> String {
    let raw = obj
        .get("skill_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .unwrap_or_else(|| sp.canonical_path().rsplit('/').next().unwrap_or_default());
    let mut end = raw.len().min(coglet_skills::model::MAX_TITLE_BYTES);
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_owned()
}
