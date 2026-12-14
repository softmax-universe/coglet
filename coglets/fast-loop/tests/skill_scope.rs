//! Scope-checked skill bundle retrieval, offline. The live tests drive the real
//! exported `wake` lookup path and `Router::bundle`; no network, LLM or clock.
use coglet_fast_loop_reference::routing::skill_scope::{
    self as scope, Bound, Bundle, CATALOG_PATH, Catalog, Installed, Limits, Refusal,
};
use coglet_fast_loop_reference::{USER, live_driver, wake};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn strs(v: &[&str]) -> Value {
    json!(v)
}
fn skill(revision: u64, verified: Option<u64>, adapters: &[&str], domains: &[&str]) -> Value {
    json!({"revision":revision,"verified_revision":verified,
        "scope":{"adapter_kinds":adapters,"domain_tags":domains}})
}
fn composite(members: &[&str], extra: Value) -> Value {
    let mut scope = json!({"adapter_kinds":["body"],"domain_tags":["voxel"]});
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        scope[k] = v;
    }
    json!({"members":members,"scope":scope})
}
/// Installed reference skills: stop, hazard, come here, wait, advance.
fn base() -> Value {
    let ok = || skill(1, Some(1), &["body"], &["voxel"]);
    json!({
        "context":{"adapter_kinds":["body"],"capabilities":["body.advance","body.stop","body.avoid"],
            "domain_tags":["voxel"],"facts":["lease"]},
        "skills":{"stop":ok(),"hazard":ok(),"advance":ok(),"wait":ok()},
        "composites":{
            "rescue":composite(&["hazard","stop"], json!({"required_capabilities":["body.avoid","body.stop"]})),
            "sweep":composite(&["rescue","advance"], json!({"preconditions":["lease"]})),
        }
    })
}
fn catalog(v: Value) -> Catalog {
    let c: Catalog = serde_json::from_value(v).unwrap();
    c.validate().unwrap();
    c
}
fn installed() -> Installed {
    Installed {
        skills: ["stop", "hazard", "come here", "wait", "advance"]
            .map(String::from)
            .into(),
        revisions: Some(
            ["stop", "hazard", "come here", "wait", "advance"]
                .map(|k| (k.into(), 1))
                .into(),
        ),
        ..Default::default()
    }
}
fn pick(v: &Value, root: &str) -> Result<Bundle, Refusal> {
    catalog(v.clone()).select(root, &installed(), Limits::default())
}
fn refused(v: &Value, root: &str) -> Refusal {
    pick(v, root).unwrap_err()
}

#[test]
fn coordinated_bundle_is_ordered_and_deduplicated() {
    let b = pick(&base(), "sweep").unwrap();
    assert_eq!(b.skills, ["hazard", "stop", "advance"]);
    assert_eq!(b.composites, ["rescue", "sweep"]);
    assert_eq!(pick(&base(), "wait").unwrap().skills, ["wait"]);
}

#[test]
fn mismatched_domain_or_adapter_refuses_whole_bundle() {
    let mut v = base();
    v["context"]["domain_tags"] = strs(&["factory"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::DomainMismatch { id: "sweep".into() }
    );
    let mut v = base();
    v["context"]["adapter_kinds"] = strs(&["speaker"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::AdapterMismatch { id: "sweep".into() }
    );
    // One member alone out of scope poisons the composite (atomic), not just itself.
    let mut v = base();
    v["skills"]["advance"] = skill(1, Some(1), &["body"], &["audio"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::DomainMismatch {
            id: "advance".into()
        }
    );
    assert!(pick(&v, "rescue").is_ok());
}

#[test]
fn missing_capability_or_precondition_in_member_or_composite_refuses() {
    let mut v = base();
    v["context"]["capabilities"] = strs(&["body.advance", "body.stop"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::MissingCapability {
            id: "rescue".into(),
            capability: "body.avoid".into()
        }
    );
    let mut v = base();
    v["skills"]["stop"]["scope"]["required_capabilities"] = strs(&["body.teleport"]);
    assert_eq!(
        refused(&v, "rescue"),
        Refusal::MissingCapability {
            id: "stop".into(),
            capability: "body.teleport".into()
        }
    );
    let mut v = base();
    v["context"]["facts"] = strs(&[]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::PreconditionUnmet {
            id: "sweep".into(),
            atom: "lease".into()
        }
    );
}

#[test]
fn negative_exclusions_win_over_matching_scope() {
    let mut v = base();
    v["skills"]["advance"]["scope"]["negative_exclusions"] = strs(&["voxel"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::NegativeMatch {
            id: "advance".into(),
            token: "voxel".into()
        }
    );
    let mut v = base();
    v["skills"]["advance"]["scope"]["negative_exclusions"] = strs(&["body.stop"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::NegativeMatch {
            id: "advance".into(),
            token: "body.stop".into()
        }
    );
    let mut v = base();
    v["composites"]["rescue"]["scope"]["negative_exclusions"] = strs(&["lease"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::NegativeMatch {
            id: "rescue".into(),
            token: "lease".into()
        }
    );
}

#[test]
fn stale_unverified_unknown_and_withheld_members_refuse() {
    let mut v = base();
    v["skills"]["stop"]["verified_revision"] = json!(null);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::Unverified { id: "stop".into() }
    );
    v["skills"]["stop"]["verified_revision"] = json!(0);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::Unverified { id: "stop".into() }
    );

    let revs =
        |n: u64| BTreeMap::from(["stop", "hazard", "advance", "wait"].map(|k| (k.into(), n)));
    let c = catalog(base());
    let current = Installed {
        revisions: Some(revs(1)),
        ..installed()
    };
    assert!(c.select("sweep", &current, Limits::default()).is_ok());
    let newer = Installed {
        revisions: Some(revs(2)),
        ..installed()
    };
    assert_eq!(
        c.select("sweep", &newer, Limits::default()).unwrap_err(),
        Refusal::Stale {
            id: "hazard".into(),
            catalog: 1,
            installed: Some(2)
        }
    );
    let missing = Installed {
        revisions: Some(BTreeMap::new()),
        ..installed()
    };
    assert!(matches!(
        c.select("rescue", &missing, Limits::default()),
        Err(Refusal::Stale {
            installed: None,
            ..
        })
    ));

    let mut v = base();
    v["composites"]["rescue"]["members"] = strs(&["hazard", "ghost"]);
    assert_eq!(
        refused(&v, "sweep"),
        Refusal::UnknownMember { id: "ghost".into() }
    );
    assert_eq!(
        refused(&base(), "nothing"),
        Refusal::UnknownMember {
            id: "nothing".into()
        }
    );
    // Catalogued but not installed on this guest.
    let mut v = base();
    v["skills"]["come here"] = skill(1, Some(1), &["body"], &["voxel"]);
    let without = Installed {
        skills: ["stop".to_string()].into(),
        ..Default::default()
    };
    assert_eq!(
        catalog(v)
            .select("come here", &without, Limits::default())
            .unwrap_err(),
        Refusal::UnknownMember {
            id: "come here".into()
        }
    );
    let absent = Installed {
        revisions: None,
        ..installed()
    };
    assert!(matches!(
        c.select("sweep", &absent, Limits::default()),
        Err(Refusal::Stale {
            installed: None,
            ..
        })
    ));
    let withheld = Installed {
        withheld: ["stop".to_string()].into(),
        ..installed()
    };
    assert_eq!(
        c.select("sweep", &withheld, Limits::default()).unwrap_err(),
        Refusal::Withheld { id: "stop".into() }
    );
}

#[test]
fn cycles_refuse_deterministically_and_diamonds_do_not() {
    let mut v = base();
    v["composites"]["rescue"]["members"] = strs(&["hazard", "sweep"]);
    let path = ["sweep", "rescue", "sweep"].map(String::from).to_vec();
    assert_eq!(refused(&v, "sweep"), Refusal::Cycle { path });
    let mut v = base();
    v["composites"]["self"] = composite(&["self"], json!({}));
    assert_eq!(
        refused(&v, "self"),
        Refusal::Cycle {
            path: vec!["self".into(), "self".into()]
        }
    );

    // Diamond: top -> {left,right} -> shared skill and shared composite.
    let mut v = base();
    v["composites"]["left"] = composite(&["rescue"], json!({}));
    v["composites"]["right"] = composite(&["rescue", "wait"], json!({}));
    v["composites"]["top"] = composite(&["left", "right"], json!({}));
    let b = pick(&v, "top").unwrap();
    assert_eq!(b.skills, ["hazard", "stop", "wait"]);
    assert_eq!(b.composites, ["rescue", "left", "right", "top"]);
}

#[test]
fn walk_and_output_bounds_are_enforced() {
    let c = catalog(base());
    let tight = |max_depth, max_work, max_output| Limits {
        max_depth,
        max_work,
        max_output,
    };
    let run = |l| c.select("sweep", &installed(), l);
    assert_eq!(
        run(tight(8, 512, 4)).unwrap_err(),
        Refusal::Bound {
            limit: Bound::Output
        }
    );
    assert!(run(tight(8, 512, 5)).is_ok());
    assert_eq!(
        run(tight(1, 512, 16)).unwrap_err(),
        Refusal::Bound {
            limit: Bound::Depth
        }
    );
    assert!(run(tight(2, 512, 16)).is_ok());
    assert_eq!(
        run(tight(8, 3, 16)).unwrap_err(),
        Refusal::Bound { limit: Bound::Work }
    );
    // Caller limits only tighten the hard ceilings.
    assert!(run(tight(usize::MAX, usize::MAX, usize::MAX)).is_ok());

    // A long chain stops at the depth ceiling instead of recursing unboundedly.
    let mut v = base();
    for i in 0..40 {
        let next = if i == 39 {
            "wait".to_string()
        } else {
            format!("c{}", i + 1)
        };
        v["composites"][format!("c{i}")] = composite(&[&next], json!({}));
    }
    let huge = Limits {
        max_depth: usize::MAX,
        max_work: usize::MAX,
        max_output: usize::MAX,
    };
    assert_eq!(
        catalog(v).select("c0", &installed(), huge).unwrap_err(),
        Refusal::Bound {
            limit: Bound::Depth
        }
    );
}

#[test]
fn shared_nodes_cannot_hide_dependency_depth() {
    let mut v = base();
    v["composites"]["branch"] = composite(&["wait"], json!({}));
    v["composites"]["root"] = composite(&["wait", "branch"], json!({}));
    let depth_one = Limits {
        max_depth: 1,
        ..Limits::default()
    };
    assert_eq!(
        catalog(v.clone()).select("root", &installed(), depth_one),
        Err(Refusal::Bound {
            limit: Bound::Depth
        })
    );

    // Shared composites must expose the depth of their descendants as well.
    v["composites"]["shared"] = composite(&["wait"], json!({}));
    v["composites"]["branch"] = composite(&["shared"], json!({}));
    v["composites"]["root"] = composite(&["shared", "branch"], json!({}));
    let depth_two = Limits {
        max_depth: 2,
        ..Limits::default()
    };
    assert_eq!(
        catalog(v).select("root", &installed(), depth_two),
        Err(Refusal::Bound {
            limit: Bound::Depth
        })
    );

    // Prime each suffix shallow-first: memoizing admission must not hide the
    // final 18-edge dependency path, even with caller limits set to infinity.
    let mut v = base();
    for n in 0..18 {
        let previous = if n == 0 {
            "wait".to_string()
        } else {
            format!("chain{}", n - 1)
        };
        v["composites"][format!("chain{n}")] = composite(&[&previous], json!({}));
    }
    for n in 1..18 {
        let shorter = if n == 1 {
            "wait".to_string()
        } else {
            format!("chain{}", n - 2)
        };
        let longer = format!("chain{}", n - 1);
        v["composites"][format!("chain{n}")] = composite(&[&shorter, &longer], json!({}));
    }
    let unlimited = Limits {
        max_depth: usize::MAX,
        max_work: usize::MAX,
        max_output: usize::MAX,
    };
    // Exponential path expansion may hit the work ceiling before depth; either
    // refuses atomically instead of returning an over-depth bundle.
    assert!(matches!(
        catalog(v).select("chain17", &installed(), unlimited),
        Err(Refusal::Bound {
            limit: Bound::Depth | Bound::Work
        })
    ));
}

#[test]
fn catalog_structure_is_bounded_and_data_only() {
    let reject = |v: Value| {
        let c: Result<Catalog, _> = serde_json::from_value(v);
        c.map_or(Err(HostError::InvalidArgument), |c| c.validate())
    };
    let mut v = base();
    for i in 0..scope::MAX_NODES {
        v["skills"][format!("s{i}")] = skill(1, Some(1), &["body"], &["voxel"]);
    }
    assert_eq!(reject(v), Err(HostError::ResourceExhausted));
    let mut v = base();
    for i in 0..20 {
        let uniq: Vec<String> = (0..16).map(|j| format!("m{j}")).collect();
        v["composites"][format!("big{i}")] = composite(
            &uniq.iter().map(String::as_str).collect::<Vec<_>>(),
            json!({}),
        );
    }
    assert_eq!(reject(v), Err(HostError::ResourceExhausted));
    // The public selector also validates: callers cannot bypass structural bounds.
    let mut invalid: Catalog = serde_json::from_value(base()).unwrap();
    invalid
        .skills
        .get_mut("stop")
        .unwrap()
        .scope
        .adapter_kinds
        .clear();
    assert_eq!(
        invalid.select("stop", &installed(), Limits::default()),
        Err(Refusal::Catalog)
    );
    assert_eq!(
        catalog(base()).select(&"x".repeat(65), &installed(), Limits::default()),
        Err(Refusal::Catalog)
    );
    // Unknown (executable-looking) fields, empty scopes, bad names, duplicate members, zero revision.
    let mut v = base();
    v["skills"]["stop"]["code"] = json!("rm -rf /");
    assert!(reject(v).is_err());
    let mut v = base();
    v["skills"]["stop"]["scope"]["adapter_kinds"] = strs(&[]);
    assert!(reject(v).is_err());
    let mut v = base();
    v["skills"]["bad/name"] = skill(1, Some(1), &["body"], &["voxel"]);
    assert!(reject(v).is_err());
    let mut v = base();
    v["composites"]["rescue"]["members"] = strs(&["stop", "stop"]);
    assert!(reject(v).is_err());
    let mut v = base();
    v["skills"]["stop"]["revision"] = json!(0);
    assert!(reject(v).is_err());
    let mut v = base();
    v["composites"]["stop"] = composite(&["wait"], json!({}));
    assert!(reject(v).is_err());
}

#[test]
fn snapshot_replays_success_and_refusal_and_detects_drift() {
    let c = catalog(base());
    let i = installed();
    let ok = c.snapshot("sweep", &i, Limits::default()).unwrap();
    assert_eq!(ok, c.snapshot("sweep", &i, Limits::default()).unwrap());
    assert!(ok.outcome.is_ok() && ok.replay(&c, &i).unwrap());
    let json = serde_json::to_string(&ok).unwrap();
    let back: scope::Snapshot = serde_json::from_str(&json).unwrap();
    assert!(back.replay(&c, &i).unwrap());
    let mut drifted = base();
    drifted["context"]["capabilities"] = strs(&[]);
    let drifted = catalog(drifted);
    assert!(!ok.replay(&drifted, &i).unwrap());
    let bad = drifted.snapshot("sweep", &i, Limits::default()).unwrap();
    assert!(bad.outcome.is_err() && bad.replay(&drifted, &i).unwrap());
    assert_ne!(ok.catalog, bad.catalog);
}

// ---- real lookup consumer: the exported guest `wake` and the live Router ----

#[derive(Clone, Default)]
struct Rig {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    seq: u64,
}
impl Host for Rig {
    fn call(&mut self, op: Operation, b: &[u8]) -> i32 {
        assert_eq!(op, Operation::Emit, "no LLM, timer or external calls");
        self.actions
            .push(coglet_types::decode_typed("common::action", b).unwrap());
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(&mut self, p: &str, o: u64, n: usize) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let o = (o as usize).min(b.len());
            b[o..(o + n).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
impl Rig {
    fn install(&mut self, v: &Value) {
        use coglet_fast_loop_reference::routing::{STATE_PATH, State, safety};
        let skills: serde_json::Map<String, Value> =
            ["stop", "hazard", "come here", "wait", "advance"]
                .into_iter()
                .map(|k| {
                    (
                        k.into(),
                        json!({"version":1,"delta":{
                "world":{"predicate":"Equals","pointer":"/position","value":1},"evidence":{}}}),
                    )
                })
                .collect();
        let config =
            serde_json::to_vec(&json!({"memory":"memory:test","coworld":"test","skills":skills}))
                .unwrap();
        self.files.insert(safety::CONFIG.into(), config.clone());
        let mut state = serde_json::to_value(State::default()).unwrap();
        let mut safety_state = safety::State::default();
        safety_state.configure(Some(config)).unwrap();
        safety_state
            .install(safety::Snapshot {
                coworld: "test".into(),
                revision: 1,
                world: json!({"position":0}),
                set_aside: vec![],
                receipt_id: None,
            })
            .unwrap();
        state["safety"] = serde_json::to_value(safety_state).unwrap();
        self.files
            .insert(STATE_PATH.into(), serde_json::to_vec(&state).unwrap());
        self.files
            .insert(CATALOG_PATH.into(), serde_json::to_vec(v).unwrap());
    }
    /// One user request through the exported entry; the host overlay is atomic.
    fn request(&mut self, intent: &str) -> Result<Vec<Value>, HostError> {
        self.seq += 1;
        let e: Event = serde_json::from_value(json!({"source":USER,"seq":self.seq,"kind":"user.request",
            "logical_time":self.seq,"correlation_id":format!("{:032x}",self.seq),"payload":{"intent":intent}}))
        .unwrap();
        let mut next = self.clone();
        next.actions.clear();
        wake(&mut Context::new(&mut next, self.seq, self.seq, 42), &[e])?;
        let out = next.actions.clone();
        *self = next;
        Ok(out)
    }
}
fn caps(actions: &[Value]) -> Vec<String> {
    actions
        .iter()
        .map(|a| a["capability"].as_str().unwrap().into())
        .collect()
}
fn live_catalog() -> Value {
    let mut v = base();
    v["skills"]["come here"] = skill(1, Some(1), &["body"], &["voxel"]);
    v
}

#[test]
fn live_wake_runs_in_scope_skill_and_refuses_out_of_scope_before_any_effect() {
    // No catalog: opt-in is off and behavior is unchanged.
    let mut off = Rig::default();
    assert_eq!(caps(&off.request("advance").unwrap()), ["body.advance"]);

    let mut r = Rig::default();
    r.install(&live_catalog());
    assert_eq!(caps(&r.request("advance").unwrap()), ["body.advance"]);

    // The same installed skill is now out of domain: no body action, only a reason to Slow.
    let mut v = live_catalog();
    v["skills"]["advance"]["scope"]["domain_tags"] = strs(&["audio"]);
    let mut r = Rig::default();
    r.install(&v);
    let out = r.request("advance").unwrap();
    assert_eq!(caps(&out), ["slow.route"]);
    assert_eq!(out[0]["args"]["reason"], "skill_scope_refused");
    assert_eq!(
        out[0]["args"]["scope"],
        json!({"domain_mismatch":{"id":"advance"}})
    );

    // Missing capability and a negative exclusion refuse the same way, with typed reasons.
    for (patch, expect) in [
        (
            ("required_capabilities", strs(&["body.fly"])),
            json!({"missing_capability":{"id":"advance","capability":"body.fly"}}),
        ),
        (
            ("negative_exclusions", strs(&["lease"])),
            json!({"negative_match":{"id":"advance","token":"lease"}}),
        ),
    ] {
        let mut v = live_catalog();
        v["skills"]["advance"]["scope"][patch.0] = patch.1;
        let mut r = Rig::default();
        r.install(&v);
        let out = r.request("advance").unwrap();
        assert_eq!(caps(&out), ["slow.route"]);
        assert_eq!(out[0]["args"]["scope"], expect);
    }

    // A catalog that omits an installed skill refuses it (unknown member); others still run.
    let mut v = live_catalog();
    v["skills"].as_object_mut().unwrap().remove("wait");
    let mut r = Rig::default();
    r.install(&v);
    assert_eq!(
        r.request("wait").unwrap()[0]["args"]["scope"],
        json!({"unknown_member":{"id":"wait"}})
    );
    assert_eq!(caps(&r.request("come here").unwrap()), ["body.come"]);
}

#[test]
fn live_wake_fails_closed_on_malformed_or_oversize_catalog() {
    for bytes in [
        b"{not json".to_vec(),
        vec![b' '; scope::MAX_CATALOG_BYTES + 1],
    ] {
        let mut r = Rig::default();
        r.files.insert(CATALOG_PATH.into(), bytes);
        let out = r.request("advance").unwrap();
        assert_eq!(caps(&out), ["slow.route"]);
        assert_eq!(out[0]["args"]["scope"], json!("catalog"));
    }
    let mut v = live_catalog();
    v["skills"]["advance"]["scope"]["domain_tags"] = strs(&[]);
    let mut r = Rig::default();
    r.install(&v);
    assert_eq!(
        r.request("advance").unwrap()[0]["args"]["scope"],
        json!("catalog")
    );
}

#[test]
fn live_router_bundle_api_is_replayable_and_grants_nothing() {
    let router = live_driver();
    let mut rig = Rig::default();
    let ask = |rig: &mut Rig, root: &str, limits| {
        let state = router.load(&mut Context::new(rig, 1, 1, 42)).unwrap();
        router
            .bundle(&mut Context::new(rig, 1, 1, 42), &state, root, limits)
            .unwrap()
    };
    assert!(
        ask(&mut rig, "sweep", Limits::default()).is_none(),
        "opt-in: no catalog, no result"
    );

    rig.install(&live_catalog());
    let files = rig.files.clone();
    let first = ask(&mut rig, "sweep", Limits::default());
    assert_eq!(
        first,
        ask(&mut rig, "sweep", Limits::default()),
        "deterministic"
    );
    let bundle = first.unwrap().unwrap();
    assert_eq!(bundle.skills, ["hazard", "stop", "advance"]);
    let bounded = Limits {
        max_output: 2,
        ..Limits::default()
    };
    assert_eq!(
        ask(&mut rig, "sweep", bounded).unwrap().unwrap_err(),
        Refusal::Bound {
            limit: Bound::Output
        }
    );
    // Selecting is metadata: no actions, no state file, no catalog rewrite.
    assert!(rig.actions.is_empty());
    assert_eq!(rig.files, files);
}

#[test]
fn live_refusal_is_atomic_across_the_whole_wake() {
    let mut r = Rig::default();
    r.install(&live_catalog());
    let mut bad = live_catalog();
    bad["skills"]["stop"]["scope"]["adapter_kinds"] = strs(&["speaker"]);
    r.install(&bad);
    let out = r.request("stop").unwrap();
    assert_eq!(caps(&out), ["slow.route"]);
    assert!(
        r.actions.iter().all(|a| a["capability"] != "body.stop"),
        "no staged effect"
    );
    // Fixing the catalog restores the same request; refusals leave no sticky state behind.
    r.install(&live_catalog());
    let again = r.request("stop").unwrap();
    assert_eq!(caps(&again), ["body.stop"]);
}
