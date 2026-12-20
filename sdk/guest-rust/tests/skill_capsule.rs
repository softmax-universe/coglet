use coglet_guest_rust::skill_capsule::SkillCapsule;
use serde_json::{Value, json};
const TRACE: &[u8] = include_bytes!("../examples/skill_capsule_trace.json");
const PARAMS: &[u8] = br#"{"item":"birch"}"#;
const STATE: &[u8] = br#"{"available":"birch","selected":null,"staged":null,"ready":true}"#;
fn changed(f: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(TRACE).unwrap();
    f(&mut v);
    serde_json::to_vec(&v).unwrap()
}
fn compile() -> SkillCapsule {
    SkillCapsule::compile(TRACE).unwrap()
}
#[test]
fn grounded_trace_replay() {
    let mut trace = TRACE.to_vec();
    let original = trace.clone();
    let capsule = SkillCapsule::compile(&trace).unwrap();
    assert_eq!(trace, original);
    trace.fill(b' ');
    assert_eq!(
        capsule.trace_digest(),
        "sha256:c38314738ccd3fb4fce7118635a26a4a786b68621e77afbe9d2433eaf312800a"
    );
    let params = PARAMS.to_vec();
    let state = STATE.to_vec();
    let result = capsule.replay(&params, &state).unwrap();
    assert_eq!(result.status, "completed");
    assert_eq!(result.actions.len(), 2);
    assert_eq!(result.actions[0].op, "inventory.select");
    assert_eq!(result.actions[1].args, json!({"item":"birch"}));
    assert_eq!(result.state["staged"], "birch");
    assert!(result.residual.is_none());
    assert_eq!(params, PARAMS);
    assert_eq!(state, STATE);
    // Every RHS sees entry state, including later writes in the same region.
    let parallel = changed(|v| {
        v["steps"][0]["region"]["writes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":["staged"],"value":{"state":["selected"]}}))
    });
    assert_eq!(
        SkillCapsule::compile(&parallel)
            .unwrap()
            .replay(PARAMS, STATE)
            .unwrap(),
        result
    );
}
#[test]
fn ungrounded_trace_refuses() {
    for pointer in [
        "/steps/0/recorded/args",
        "/steps/0/recorded/before",
        "/steps/0/recorded/after",
        "/steps/1/recorded/before",
    ] {
        let bytes = changed(|v| *v.pointer_mut(pointer).unwrap() = json!({}));
        assert!(SkillCapsule::compile(&bytes).is_err(), "{pointer}");
    }
    for field in ["args", "before", "after"] {
        assert!(
            SkillCapsule::compile(&changed(|v| {
                v["steps"][0]["recorded"]
                    .as_object_mut()
                    .unwrap()
                    .remove(field);
            }))
            .is_err()
        );
    }
    assert!(SkillCapsule::compile(br#"{"instructions":"just guess"}"#).is_err());
}
#[test]
fn failed_guard_is_atomic() {
    let capsule = compile();
    let bad = br#"{"available":"birch","selected":null,"staged":null,"ready":false}"#;
    let result = capsule.replay(PARAMS, bad).unwrap();
    assert!(result.actions.is_empty());
    assert_eq!(result.state, serde_json::from_slice::<Value>(bad).unwrap());
    assert_eq!(result.residual.unwrap().reason, "precondition");
    let bytes =
        changed(|v| v["steps"][1]["region"]["post"][0]["equals"] = json!({"literal":"oak"}));
    let late = SkillCapsule::compile(&bytes)
        .unwrap()
        .replay(PARAMS, STATE)
        .unwrap();
    assert_eq!(late.actions.len(), 1);
    assert_eq!(late.state["selected"], "birch");
    assert_eq!(late.state["staged"], Value::Null);
    assert_eq!(late.residual.as_ref().unwrap().region, 1);
    assert_eq!(late.residual.unwrap().reason, "postcondition");
    // Missing write parents also refuse atomically, even after an earlier write.
    let bytes = changed(|v| {
        v["steps"][0]["region"]["writes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":["nested","x"],"value":{"param":"item"}}));
        for i in 0..2 {
            for s in ["before", "after"] {
                v["steps"][i]["recorded"][s]["nested"] = json!({"x":"oak"});
            }
        }
    });
    let r = SkillCapsule::compile(&bytes)
        .unwrap()
        .replay(PARAMS, STATE)
        .unwrap();
    assert!(r.actions.is_empty());
    assert_eq!(r.state["selected"], Value::Null);
    assert_eq!(r.residual.unwrap().reason, "state binding");
}
#[test]
fn residual_handoff() {
    let capsule = compile();
    let mut r = capsule.replay(PARAMS, br#"{"ready":false}"#).unwrap();
    assert_eq!(r.status, "residual");
    let residual = r.residual.as_mut().unwrap();
    assert_eq!(residual.op, "llm.complete");
    assert_eq!(residual.source_skill, format!("sha256:{}", "a".repeat(64)));
    assert!(!residual.instructions.is_empty());
    assert_eq!(residual.params, json!({"item":"birch"}));
    assert_eq!(residual.state, r.state);
    residual.state["ready"] = json!(true);
    residual.params["item"] = json!("mutation");
    assert_eq!(r.state, json!({"ready":false}));
    assert_eq!(capsule.replay(PARAMS, STATE).unwrap().status, "completed");
}
#[test]
fn digest_and_parameter_validation() {
    for source in [
        "sha256:bad".to_owned(),
        format!("sha256:{}", "A".repeat(64)),
        " ".repeat(71),
    ] {
        assert!(SkillCapsule::compile(&changed(|v| v["sourceSkill"] = json!(source))).is_err());
    }
    for params in [
        br#"{}"#.as_slice(),
        br#"{"item":1}"#,
        br#"{"item":"oak","extra":false}"#,
        b"null",
        br#"{"item":"oak","item":"oak"}"#,
    ] {
        assert!(compile().replay(params, STATE).is_err());
    }
    assert!(
        SkillCapsule::compile(&changed(|v| {
            v["parameters"]["unused"] = json!("string");
            v["bindings"]["unused"] = json!("x");
        }))
        .is_err()
    );
    assert!(
        SkillCapsule::compile(&changed(
            |v| v["steps"][0]["region"]["args"] = json!({"param":"missing"})
        ))
        .is_err()
    );
    for value in [json!(9007199254740992_u64), json!(1.5), json!(true)] {
        assert!(
            SkillCapsule::compile(&changed(|v| {
                v["parameters"]["item"] = json!("integer");
                v["bindings"]["item"] = value;
            }))
            .is_err()
        );
    }
}
#[test]
fn strict_json_and_bounds() {
    for raw in [
        br#"{"a":1,"\u0061":2}"#.as_slice(),
        br#"{"a":"\ud800"}"#,
        br#"{"a":"\udc00"}"#,
        b"{\"a\":\"\xff\"}",
        b"{}{}",
        b"NaN",
        b"1e999",
    ] {
        assert!(compile().replay(PARAMS, raw).is_err(), "{raw:?}");
    }
    let text = String::from_utf8(TRACE.to_vec()).unwrap();
    let duplicate = text.replacen(
        "\"item\":\"string\"",
        "\"item\":\"string\",\"\\u0069tem\":\"string\"",
        1,
    );
    assert!(SkillCapsule::compile(duplicate.as_bytes()).is_err());
    let mut padded = TRACE.to_vec();
    padded.resize(65536, b' ');
    assert!(SkillCapsule::compile(&padded).is_ok());
    padded.push(b' ');
    assert!(SkillCapsule::compile(&padded).is_err());
    assert!(compile().replay(PARAMS, &vec![b' '; 65537]).is_err());
    let deep = format!("{{\"a\":{}0{}}}", "[".repeat(130), "]".repeat(130));
    assert!(compile().replay(PARAMS, deep.as_bytes()).is_err());
    // Canonical expansion exceeds the bound despite fitting the raw byte limit.
    let expanded = format!("{{\"v\":[{}0]}}", "1e20,".repeat(8400));
    assert!(expanded.len() < 65536);
    assert!(compile().replay(PARAMS, expanded.as_bytes()).is_err());
    for (pointer, value) in [
        ("/extra", json!(true)),
        ("/steps/0/extra", json!(true)),
        ("/steps/0/region/extra", json!(true)),
        ("/steps/0/recorded/extra", json!(true)),
        ("/residual/extra", json!(true)),
        ("/residual/op", json!("manage.patch")),
        ("/residual/instructions", json!(" ")),
        ("/residual/instructions", json!("😀".repeat(2001))),
        ("/steps/0/region/pre", json!([])),
        ("/steps/0/region/post", json!([])),
        ("/steps/0/region/writes", json!([])),
        ("/steps/0/region/op", json!("manage.patch")),
        ("/steps/0/region/op", json!("factory.request")),
        ("/steps/0/region/op", json!("llm.complete")),
        ("/steps/0/region/op", json!("bad-op")),
        ("/steps/0/region/args", json!({"param":"item","literal":0})),
        ("/steps/0/region/args", json!({"eval":"code"})),
        ("/steps/0/region/pre/0/path", json!(["constructor"])),
        ("/steps/0/region/pre/0/path", json!(vec!["a"; 17])),
    ] {
        let bytes = changed(|v| {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            v.pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(key.into(), value);
        });
        assert!(SkillCapsule::compile(&bytes).is_err(), "{pointer}");
    }
    for field in ["pre", "post", "writes"] {
        let bytes = changed(|v| {
            let a = v["steps"][0]["region"][field].as_array_mut().unwrap();
            a.resize(33, a[0].clone());
        });
        assert!(SkillCapsule::compile(&bytes).is_err());
    }
    for n in [0, 1, 65] {
        assert!(
            SkillCapsule::compile(&changed(|v| {
                let a = v["steps"].as_array_mut().unwrap();
                a.resize(n, a[1].clone());
            }))
            .is_err()
        );
    }
    let expression = changed(|v| {
        let mut e = json!({"param":"item"});
        for _ in 0..17 {
            e = json!({"record":{"a":e}});
        }
        v["steps"][0]["region"]["args"] = e;
    });
    assert!(SkillCapsule::compile(&expression).is_err());
    assert!(
        SkillCapsule::compile(&changed(
            |v| v["residual"]["instructions"] = json!("😀".repeat(2000))
        ))
        .is_ok()
    );
}
#[test]
fn deterministic_repeat() {
    let capsule = compile();
    let first = capsule.replay(PARAMS, STATE).unwrap();
    assert_eq!(
        first.state_hash,
        "sha256:7c60eedb7e413e21207aad8b592c982ce7341366bb778340b6d38bd18e954bec"
    );
    for _ in 0..20 {
        assert_eq!(capsule.replay(PARAMS, STATE).unwrap(), first);
    }
    let mut changed = first.clone();
    changed.state["selected"] = json!("mutation");
    changed.actions[0].args["item"] = json!("mutation");
    assert_eq!(capsule.replay(PARAMS, STATE).unwrap(), first);
}
