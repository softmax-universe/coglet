// Cross-language content hashes pinned from Node's existing capsuleDigest.
use coglet_guest_rust::skill_capsule::SkillCapsule;
use serde_json::json;
#[test]
fn expanded_arguments_are_atomic() {
    let region = json!({"op":"offline.copy","args":{"record":{"first":{"param":"value"},"second":{"param":"value"}}},
        "pre":[{"path":["ready"],"equals":{"literal":true}}],
        "post":[{"path":["ready"],"equals":{"literal":true}}],
        "writes":[{"path":["value"],"value":{"param":"value"}}]});
    let before = json!({"ready":true});
    let after = json!({"ready":true,"value":"small"});
    let args = json!({"first":"small","second":"small"});
    let trace = json!({"sourceSkill":format!("sha256:{}","c".repeat(64)),
        "parameters":{"value":"string"},"bindings":{"value":"small"},
        "steps":[{"region":region,"recorded":{"args":args,"before":before,"after":after}},
        {"region":region,"recorded":{"args":args,"before":after,"after":after}}],
        "residual":{"op":"llm.complete","instructions":"Resolve the mismatched observation."}});
    let capsule = SkillCapsule::compile(&serde_json::to_vec(&trace).unwrap()).unwrap();
    for n in [32750, 35000] {
        let params = serde_json::to_vec(&json!({"value":"v".repeat(n)})).unwrap();
        let result = capsule.replay(&params, br#"{"ready":true}"#).unwrap();
        if n == 32750 {
            assert_eq!(result.status, "completed");
        } else {
            assert_eq!(result.state, before);
            assert!(result.actions.is_empty());
            assert_eq!(result.residual.unwrap().reason, "state binding");
        }
    }
}
#[test]
fn canonical_node_parity() {
    let capsule =
        SkillCapsule::compile(include_bytes!("../examples/skill_capsule_trace.json")).unwrap();
    for (state, hash) in [
        (
            r#"{"v":7,"note":"\\u2028"}"#,
            "sha256:f55c6abf39cae2bd4bca1d8b7c24be45ffd68211c317629fb757f65d0587e17b",
        ),
        (
            r#"{"v":7,"note":"\\u2029"}"#,
            "sha256:71e6fd2c2eb77f2249328ea72a4a9b7e6a7f9b43a672712d00bac53af6e16d29",
        ),
    ] {
        let result = capsule
            .replay(br#"{"item":"birch"}"#, state.as_bytes())
            .unwrap();
        assert_eq!(result.state_hash, hash);
    }
}
#[test]
fn correctly_rounded_numeric_grounding() {
    let capsule =
        SkillCapsule::compile(include_bytes!("../examples/skill_capsule_trace.json")).unwrap();
    // All raw spellings are the same IEEE-754 value in the source Node runtime.
    let expected = capsule
        .replay(br#"{"item":"birch"}"#, br#"{"n":333333333.3333333}"#)
        .unwrap();
    for state in [
        br#"{"n":333333333.33333329}"#.as_slice(),
        br#"{"n":333333333.3333333}"#,
    ] {
        assert_eq!(
            capsule.replay(br#"{"item":"birch"}"#, state).unwrap(),
            expected
        );
    }
    let trace =
        std::str::from_utf8(include_bytes!("../examples/skill_capsule_trace.json")).unwrap();
    let trace = trace
        .replace("\"ready\":true", "\"ready\":333333333.33333329")
        .replace("\"literal\":true", "\"literal\":333333333.3333333");
    assert!(SkillCapsule::compile(trace.as_bytes()).is_ok());
}
#[test]
fn numeric_tokens_do_not_alias_private_map_keys() {
    let capsule =
        SkillCapsule::compile(include_bytes!("../examples/skill_capsule_trace.json")).unwrap();
    let state = br#"{"n":{"$serde_json::private::Number":"1.25"}}"#;
    let result = capsule.replay(br#"{"item":"birch"}"#, state).unwrap();
    assert!(result.state["n"].is_object());
    assert_eq!(result.state["n"]["$serde_json::private::Number"], "1.25");
    for state in [
        br#"{"n":1e400}"#.as_slice(),
        br#"{"n":1,"n":2}"#,
        br#"{"n":{"$serde_json::private::Number":"1","$serde_json::private::Number":"2"}}"#,
    ] {
        assert!(capsule.replay(br#"{"item":"birch"}"#, state).is_err());
    }
}
#[test]
fn exact_json_depth_boundary() {
    let capsule =
        SkillCapsule::compile(include_bytes!("../examples/skill_capsule_trace.json")).unwrap();
    for arrays in [126, 127, 128] {
        let state = format!("{{\"v\":{}0{}}}", "[".repeat(arrays), "]".repeat(arrays));
        assert_eq!(
            capsule
                .replay(br#"{"item":"birch"}"#, state.as_bytes())
                .is_ok(),
            arrays <= 127
        );
    }
}
