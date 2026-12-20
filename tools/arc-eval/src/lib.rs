//! Bounded offline evaluation of recorded replies, not model execution or provenance attestation.
use coglet_fast_loop::arc::{ArgType, Kit, MAX_BYTES, Program, Verb};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 512 * 1024;
pub const MAX_KIT_BYTES: usize = 128 * 1024;
pub const MAX_CASES: usize = 4096;

/// Intentionally fixed diagnostics: never include serde/parser errors, paths or input text.
#[derive(Debug, PartialEq, Eq)]
pub struct Error(pub &'static str);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}

pub fn read_bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error("input read failed"))?;
    if bytes.len() > limit {
        return Err(Error("input byte limit exceeded"));
    }
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KitFile {
    verbs: Vec<VerbFile>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerbFile {
    name: String,
    impact: u16,
    args: Vec<ArgFile>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArgFile {
    name: String,
    #[serde(rename = "type")]
    kind: ArgType,
}
fn identifier(s: &str) -> bool {
    s.len() <= 64 && label(s)
}
fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:/-".contains(&b))
}

/// Explicit kit with no unknown fields, duplicate verbs/arguments, or implicit defaults.
pub fn parse_kit(bytes: &[u8]) -> Result<Kit, Error> {
    if bytes.len() > MAX_KIT_BYTES {
        return Err(Error("kit byte limit exceeded"));
    }
    // Serde struct derives also accept positional sequences. Check record shapes
    // first, then deserialize original bytes to retain duplicate-field rejection.
    let shape: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| Error("invalid kit JSON"))?;
    let object_records = shape.is_object()
        && shape
            .get("verbs")
            .and_then(|v| v.as_array())
            .is_some_and(|verbs| {
                verbs.iter().all(|verb| {
                    verb.is_object()
                        && verb
                            .get("args")
                            .and_then(|v| v.as_array())
                            .is_some_and(|args| args.iter().all(serde_json::Value::is_object))
                })
            });
    if !object_records {
        return Err(Error("kit records must be JSON objects"));
    }
    let file: KitFile = serde_json::from_slice(bytes).map_err(|_| Error("invalid kit JSON"))?;
    if file.verbs.is_empty() || file.verbs.len() > 256 {
        return Err(Error("kit verb limit"));
    }
    let mut kit = Kit::new();
    for verb in file.verbs {
        if !identifier(&verb.name) || verb.impact > 1000 || verb.args.len() > 64 {
            return Err(Error("invalid kit verb"));
        }
        let mut args = BTreeMap::new();
        for arg in verb.args {
            if !identifier(&arg.name) || args.insert(arg.name, arg.kind).is_some() {
                return Err(Error("invalid or duplicate kit argument"));
            }
        }
        if kit
            .insert(
                verb.name,
                Verb {
                    impact: verb.impact,
                    args,
                },
            )
            .is_some()
        {
            return Err(Error("duplicate kit verb"));
        }
    }
    Ok(kit)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    case_id: String,
    model: String,
    profile: String,
    initial: String,
    // Absent or null means no recorded repair. Arrays/second_repair/duplicate fields refuse input.
    repair: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub cases: u64,
    pub first_attempt_valid: u64,
    pub repair_recorded: u64,
    pub repair_valid: u64,
    pub repaired_from_invalid: u64,
    pub failed_initial_without_repair: u64,
    pub valid_with_at_most_one_repair: u64,
}
#[derive(Debug, Serialize)]
pub struct Rate {
    pub numerator: u64,
    pub denominator: u64,
}
#[derive(Debug, Serialize)]
pub struct Group {
    pub model: String,
    pub profile: String,
    pub counts: Counts,
    pub first_attempt_rate: Rate,
    pub at_most_one_repair_rate: Rate,
}
#[derive(Debug, Serialize)]
pub struct Report {
    pub schema_version: u32,
    pub evaluation: &'static str,
    pub provenance: &'static str,
    pub total_cases: u64,
    pub groups: Vec<Group>,
}

/// All-or-nothing evaluation. Invalid plans count as failures; invalid framing refuses the corpus.
/// Success means only Program::parse accepted the reply with the supplied kit, not goal success.
pub fn evaluate(bytes: &[u8], kit: &Kit) -> Result<Report, Error> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(Error("input byte limit exceeded"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error("input is not UTF-8"))?;
    let mut seen = BTreeSet::new();
    let mut groups: BTreeMap<(String, String), Counts> = BTreeMap::new();
    for line in text.lines() {
        if seen.len() >= MAX_CASES {
            return Err(Error("case limit exceeded"));
        }
        if line.len() > MAX_LINE_BYTES {
            return Err(Error("line byte limit exceeded"));
        }
        if !line.trim_start().starts_with('{') {
            return Err(Error("case must be a JSON object"));
        }
        let case: Case = serde_json::from_str(line).map_err(|_| Error("invalid case JSON"))?;
        if !label(&case.case_id) || !label(&case.model) || !label(&case.profile) {
            return Err(Error("invalid case/model/profile label"));
        }
        if case.initial.len() > MAX_BYTES
            || case.repair.as_ref().is_some_and(|s| s.len() > MAX_BYTES)
        {
            return Err(Error("reply byte limit exceeded"));
        }
        if !seen.insert((case.model.clone(), case.profile.clone(), case.case_id)) {
            return Err(Error("duplicate case"));
        }
        let first = Program::parse(&case.initial, kit).is_ok();
        let repair = case.repair.as_ref().map(|s| Program::parse(s, kit).is_ok());
        let count = groups.entry((case.model, case.profile)).or_default();
        count.cases += 1;
        count.first_attempt_valid += u64::from(first);
        count.repair_recorded += u64::from(repair.is_some());
        count.repair_valid += u64::from(repair == Some(true));
        count.repaired_from_invalid += u64::from(!first && repair == Some(true));
        count.failed_initial_without_repair += u64::from(!first && repair.is_none());
        count.valid_with_at_most_one_repair += u64::from(first || repair == Some(true));
    }
    if seen.is_empty() {
        return Err(Error("empty corpus"));
    }
    Ok(Report {
        schema_version: 1,
        evaluation: "shipped_arc_parse_and_strict_compile_only",
        provenance: "caller_supplied_recordings_not_verified_model_evidence",
        total_cases: seen.len() as u64,
        groups: groups
            .into_iter()
            .map(|((model, profile), counts)| Group {
                model,
                profile,
                first_attempt_rate: Rate {
                    numerator: counts.first_attempt_valid,
                    denominator: counts.cases,
                },
                at_most_one_repair_rate: Rate {
                    numerator: counts.valid_with_at_most_one_repair,
                    denominator: counts.cases,
                },
                counts,
            })
            .collect(),
    })
}
