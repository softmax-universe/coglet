//! `prepare_factory_admit`: digest verification, tamper rejection, and metadata-only commands.

use std::fs;

use coglet_skills::{
    MemStore, SkillKind, SkillOrigin, SkillsCoglet, SkillsConfig, SkillsIn, SkillsOut,
};
use coglet_skills_host::{FactoryAdmitError, prepare_factory_admit};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const CODE: &str = "async function run(ctx, params) { await ctx.act('nav', params); }";

fn digest(code: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(code.as_bytes())))
}

fn script_proposal(code: &str, declared: &str) -> Value {
    json!({
        "format": "memory.skills.script.v1",
        "kind": "script",
        "id": "learned_visit",
        "skill_id": "abc",
        "skill_name": "visit",
        "description": "Visit the waypoint",
        "params_schema": {"type": "object", "properties": {"x": {"type": "number"}}},
        "target": "js-sandbox-v1",
        "code": code,
        "digest": declared,
        "max_trial_steps": 256,
        "catalog": "cat",
    })
}

fn recipe_proposal() -> Value {
    json!({
        "format": "memory.skills.recipe.v1",
        "target": "memory/skills",
        "skill_id": "r1",
        "skill_name": "inspect",
        "catalog": "cat",
        "steps": [
            {"primitive": "navigate", "args": {"point": "a"}},
            {"primitive": "scan", "args": {"deep": true}},
        ],
    })
}

fn habit_proposal() -> Value {
    json!({
        "format": "memory.skills.habit.v1",
        "kind": "habit",
        "skill_id": "h1",
        "skill_name": "inspect-habit",
        "catalog": "cat",
        "request_kind": "inspect",
        "parameter_types": {"site": "text", "deep": "boolean", "n": "integer"},
        "state_predicates": [],
        "steps": [],
    })
}

#[test]
fn script_is_verified_written_as_a_blob_and_admitted_without_raw_js() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("blobs");
    let d = digest(CODE);
    let admit = prepare_factory_admit(
        "prop-1",
        &script_proposal(CODE, &d),
        "nav/visit",
        None,
        None,
        &blobs,
    )
    .unwrap();

    // Blob is content-addressed and holds exactly the verified code.
    let hex = d.strip_prefix("sha256:").unwrap();
    let blob = blobs.join(format!("{hex}.js"));
    assert_eq!(admit.blob_path.as_deref(), Some(blob.as_path()));
    assert_eq!(fs::read_to_string(&blob).unwrap(), CODE);

    // The command is metadata only: the JS never appears in what goes to /data/inbox.jsonl.
    let wire = serde_json::to_string(&admit.command).unwrap();
    assert!(
        !wire.contains("async function"),
        "raw JS leaked into the command: {wire}"
    );
    assert!(!wire.contains("ctx.act"));
    let SkillsIn::PutSkill {
        record,
        expected_revision,
    } = &admit.command
    else {
        panic!("expected PutSkill");
    };
    assert_eq!(*expected_revision, None);
    assert_eq!(record.kind, SkillKind::Script);
    assert_eq!(record.code_sha256.as_deref(), Some(d.as_str()));
    assert_eq!(record.runtime_target.as_deref(), Some("js-sandbox-v1"));
    assert_eq!(record.inline_payload, None);
    assert_eq!(record.path, "nav/visit");
    assert_eq!(record.revision, 1);
    assert_eq!(record.params_schema["type"], "object");
    assert_eq!(
        record.origin,
        SkillOrigin::Factory {
            proposal_id: "prop-1".into(),
            legacy_id: Some("learned_visit".into())
        }
    );
    record.validate().unwrap();

    // The coglet accepts the command end to end.
    let coglet = SkillsCoglet::new(SkillsConfig::new(coglet_actors::CogAddr::new(
        "cog://test/skills",
    )));
    let mut store = MemStore::new();
    let ev = coglet_actors::Event::msg("e1", 1, 10, 1, None, admit.command.clone());
    let fx = coglet
        .handle_with_store(
            &[ev],
            &mut store,
            coglet_skills::StepMeta {
                step: 1,
                logical_time: 10,
                seed: 1,
            },
        )
        .unwrap();
    assert!(
        fx.outputs
            .iter()
            .any(|o| matches!(o, SkillsOut::Put { path, revision: 1 } if path == "nav/visit"))
    );
    for bytes in store.files.values() {
        assert!(!String::from_utf8_lossy(bytes).contains("async function"));
    }
}

#[test]
fn tampered_or_malformed_digests_fail_closed_and_write_no_blob() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("blobs");
    let good = digest(CODE);
    let tampered_code = format!("{CODE} /* evil */");
    let cases = [
        // Code swapped after the digest was computed.
        script_proposal(&tampered_code, &good),
        // Digest of different code.
        script_proposal(CODE, &digest("other")),
        // No `sha256:` prefix, uppercase hex, truncated.
        script_proposal(CODE, good.strip_prefix("sha256:").unwrap()),
        script_proposal(CODE, &good.to_uppercase()),
        script_proposal(CODE, &good[..20]),
        script_proposal(CODE, ""),
    ];
    for p in cases {
        let err = prepare_factory_admit("p", &p, "nav/visit", None, None, &blobs).unwrap_err();
        assert!(
            matches!(err, FactoryAdmitError::DigestMismatch { .. }),
            "{err}"
        );
    }
    assert!(
        !blobs.exists(),
        "a rejected proposal must not create a blob"
    );

    // Missing digest / code fields are malformed, also without side effects.
    for field in ["digest", "code", "params_schema", "target"] {
        let mut p = script_proposal(CODE, &good);
        p.as_object_mut().unwrap().remove(field);
        let err = prepare_factory_admit("p", &p, "nav/visit", None, None, &blobs).unwrap_err();
        assert!(
            matches!(err, FactoryAdmitError::Malformed(_)),
            "{field}: {err}"
        );
    }
    assert!(!blobs.exists());
}

#[test]
fn script_that_would_make_an_invalid_record_leaves_no_orphan_blob() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("blobs");
    let mut p = script_proposal(CODE, &digest(CODE));
    p["params_schema"] = json!({"type": "array"});
    assert!(matches!(
        prepare_factory_admit("p", &p, "nav/visit", None, None, &blobs),
        Err(FactoryAdmitError::Invalid(_))
    ));
    // Illegal skill addresses (including the local/ namespace) are refused before any write.
    for bad in ["local/nav/visit", "visit", "Nav/visit", "../x/y"] {
        assert!(
            prepare_factory_admit(
                "p",
                &script_proposal(CODE, &digest(CODE)),
                bad,
                None,
                None,
                &blobs
            )
            .is_err(),
            "{bad}"
        );
    }
    assert!(!blobs.exists());
}

#[test]
fn script_blob_write_is_idempotent_and_oversized_code_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("blobs");
    for _ in 0..2 {
        prepare_factory_admit(
            "p",
            &script_proposal(CODE, &digest(CODE)),
            "nav/visit",
            None,
            None,
            &blobs,
        )
        .unwrap();
    }
    assert_eq!(fs::read_dir(&blobs).unwrap().count(), 1);
    let big = "x".repeat(16 * 1024 + 1);
    assert!(matches!(
        prepare_factory_admit(
            "p",
            &script_proposal(&big, &digest(&big)),
            "nav/big",
            None,
            None,
            &blobs
        ),
        Err(FactoryAdmitError::TooLarge(_))
    ));
}

#[test]
fn optimistic_revision_is_threaded_through() {
    let dir = tempfile::tempdir().unwrap();
    let admit = prepare_factory_admit(
        "p",
        &script_proposal(CODE, &digest(CODE)),
        "nav/visit",
        Some("Override description"),
        Some(4),
        dir.path(),
    )
    .unwrap();
    let SkillsIn::PutSkill {
        record,
        expected_revision,
    } = admit.command
    else {
        panic!()
    };
    assert_eq!(expected_revision, Some(4));
    assert_eq!(record.revision, 5);
    assert_eq!(record.description, "Override description");
}

#[test]
fn recipe_requires_a_caller_description_and_carries_an_inert_payload() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        prepare_factory_admit(
            "p",
            &recipe_proposal(),
            "ops/inspect",
            None,
            None,
            dir.path()
        ),
        Err(FactoryAdmitError::Malformed(_))
    ));
    let admit = prepare_factory_admit(
        "p",
        &recipe_proposal(),
        "ops/inspect",
        Some("Navigate then scan"),
        None,
        dir.path(),
    )
    .unwrap();
    assert_eq!(admit.blob_path, None);
    let SkillsIn::PutSkill { record, .. } = admit.command else {
        panic!()
    };
    assert_eq!(record.kind, SkillKind::Recipe);
    assert_eq!(record.params_schema, json!({"type": "object"}));
    assert_eq!(record.description, "Navigate then scan");
    assert_eq!(record.code_sha256, None);
    let payload: Value = serde_json::from_str(record.inline_payload.as_deref().unwrap()).unwrap();
    assert_eq!(payload, recipe_proposal());
    assert!(
        fs::read_dir(dir.path()).unwrap().next().is_none(),
        "recipes write no blobs"
    );
}

#[test]
fn habit_schema_is_derived_from_parameter_types() {
    let dir = tempfile::tempdir().unwrap();
    let admit =
        prepare_factory_admit("p", &habit_proposal(), "ops/habit", None, None, dir.path()).unwrap();
    let SkillsIn::PutSkill { record, .. } = admit.command else {
        panic!()
    };
    assert_eq!(record.kind, SkillKind::Habit);
    assert_eq!(record.params_schema["type"], "object");
    assert_eq!(record.params_schema["properties"]["site"]["type"], "string");
    assert_eq!(
        record.params_schema["properties"]["deep"]["type"],
        "boolean"
    );
    assert_eq!(record.params_schema["properties"]["n"]["type"], "integer");
    assert!(record.description.contains("inspect"));
    record.validate().unwrap();

    let mut bad = habit_proposal();
    bad["parameter_types"] = json!({"site": "float"});
    assert!(matches!(
        prepare_factory_admit("p", &bad, "ops/habit", None, None, dir.path()),
        Err(FactoryAdmitError::Malformed(_))
    ));
}

#[test]
fn inert_payloads_are_bounded_to_six_kib() {
    let dir = tempfile::tempdir().unwrap();
    let mut big = recipe_proposal();
    big["steps"] = json!([{"primitive": "navigate", "args": {"point": "x".repeat(7000)}}]);
    assert!(matches!(
        prepare_factory_admit("p", &big, "ops/inspect", Some("d"), None, dir.path()),
        Err(FactoryAdmitError::TooLarge(_))
    ));
    let mut big_habit = habit_proposal();
    big_habit["steps"] = json!(["x".repeat(7000)]);
    assert!(matches!(
        prepare_factory_admit("p", &big_habit, "ops/habit", None, None, dir.path()),
        Err(FactoryAdmitError::TooLarge(_))
    ));
    // Over-long caller descriptions are refused rather than truncated.
    assert!(matches!(
        prepare_factory_admit(
            "p",
            &recipe_proposal(),
            "ops/inspect",
            Some(&"d".repeat(385)),
            None,
            dir.path()
        ),
        Err(FactoryAdmitError::TooLarge(_))
    ));
}

#[test]
fn unknown_formats_and_non_objects_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    for p in [
        json!(null),
        json!([1]),
        json!({}),
        json!({"format": "memory.skills.other.v9"}),
    ] {
        assert!(matches!(
            prepare_factory_admit("p", &p, "ops/x", Some("d"), None, dir.path()),
            Err(FactoryAdmitError::Malformed(_))
        ));
    }
    // A script body smuggled into a recipe/habit as a declared `kind` mismatch is refused.
    let mut p = habit_proposal();
    p["kind"] = json!("script");
    assert!(prepare_factory_admit("p", &p, "ops/habit", None, None, dir.path()).is_err());
}
