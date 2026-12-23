use coglet_factory_host::patch_only::{
    BuildRequest, Failure, NativeWorldSuite, PatchOnly, Profile, Refusal, Target, TicketResult,
    WorldCase, WorldDeployment,
};
use coglet_runtime::digest;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};
const OWNER: &str = "optimizer-local";
const COGLET: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
fn deployment() -> WorldDeployment {
    let env = |name| PathBuf::from(std::env::var_os(name).expect("run scripts/check_m3_world.sh"));
    let python = env("COGLET_WORLD_PYTHON");
    let mut tools = WorldDeployment {
        root: env("COGLET_WORLD_ROOT"),
        environment: python.parent().unwrap().parent().unwrap().into(),
        python,
        daemon: env("COGLET_SANDBOX_DAEMON"),
        proof: env("COGLET_SANDBOX_PROOF"),
        sha256: String::new(),
    };
    tools.sha256 = tools.identity().unwrap();
    tools
}
struct Fixture {
    root: tempfile::TempDir,
    service: PatchOnly,
    submit: Value,
    wasm: Vec<u8>,
}
fn fixture(trap: bool, minimum_actions: u32) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("guest.wat");
    if trap {
        let code = r#"(module (memory (export "memory") 1 2)
            (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
            (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) unreachable))"#;
        fs::write(&path, wat::parse_str(code).unwrap()).unwrap();
    } else {
        let args = "--edition=2024 --crate-type=cdylib --target=wasm32-unknown-unknown -Copt-level=z -Clto=fat -Cpanic=abort -Cstrip=symbols -Clink-arg=--max-memory=131072 -Clink-arg=-zstack-size=16384 ../../sim/guests/bounded_pilot.rs -o";
        let status = Command::new("rustc")
            .args(args.split_whitespace())
            .arg(&path)
            .env("COGLET_PILOT_ID", COGLET)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let source = fs::read(&path).unwrap();
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut manifest =
        cases.iter().find(|c| c["name"] == "no-effects").unwrap()["steps"][0]["send"]["manifest"]
            .clone();
    manifest["id"] = json!(COGLET);
    manifest["subscriptions"] = json!(["sim.cartpole_state"]);
    manifest["required_capabilities"] = json!(["sim.cartpole_force"]);
    manifest["exclusive_outputs"] = json!([]);
    manifest["budgets"]["compute_mode"] = json!("wamr-2.4.3-fast-cumulative-v1");
    manifest["budgets"]["compute"] = json!(100_000_000);
    manifest["budgets"]["wall_time_us"] = json!(2_000_000);
    manifest["budgets"]["host_bytes"] = json!(1_000_000);
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    fs::write(root.path().join("manifest.json"), &manifest_bytes).unwrap();
    let files = BTreeMap::from([
        ("guest.wat".into(), hex::encode(&source)),
        ("manifest.json".into(), hex::encode(&manifest_bytes)),
    ]);
    let base = "b".repeat(64);
    let (w, m) = (digest(&source), digest(&manifest_bytes));
    let profile = Profile::integer_wat("reviewed", w.clone(), m, w);
    let case = serde_json::from_value::<WorldCase>(
        json!({"world":"cartpole", "seed":42, "max_steps":1, "minimum_actions":minimum_actions}),
    )
    .unwrap();
    let simulation = NativeWorldSuite::new("fsf-simulation".into(), deployment(), case).unwrap();
    let service = PatchOnly::new(
        OWNER.into(),
        base.clone(),
        Target {
            source_root: root.path().to_owned(),
            coglet: COGLET.into(),
            device: "d".repeat(64),
        },
        profile,
        BuildRequest {
            source_tree: coglet_proto::manage_patch::code_tree_hash(&files).unwrap(),
            profile_id: "reviewed".into(),
        },
        simulation,
    )
    .unwrap();
    Fixture {
        root,
        service,
        wasm: source,
        submit: json!({"ticket":"1".repeat(32),
        "purpose":"engineering", "target":COGLET, "base":base, "goal":"Return a tested patch only"}),
    }
}
impl Fixture {
    fn failed(&mut self, error: Failure) {
        let result = submit(&mut self.service, &self.submit);
        assert_eq!(result.outcome.as_ref().err(), Some(&error));
    }
    fn refused(&mut self, source: &str, method: &str, error: Refusal) {
        let result = self.service.handle(source, method, &request(&self.submit));
        assert_eq!(result.err(), Some(error));
    }
}
fn request(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}
fn submit<'a>(s: &'a mut PatchOnly, v: &Value) -> &'a TicketResult {
    s.handle(OWNER, "ticket.submit", &request(v)).unwrap()
}
#[test]
fn engineering_ticket_returns_native_tested_candidate_without_live_or_self_apply_authority() {
    let mut f = fixture(false, 1);
    let original = fs::read(f.root.path().join("guest.wat")).unwrap();
    let result = submit(&mut f.service, &f.submit);
    assert_eq!(result.kind, "ticket.result");
    assert_eq!(result.ticket, f.submit["ticket"]);
    assert_eq!(result.target, COGLET);
    assert_eq!(result.base, f.submit["base"]);
    let c = result.outcome.as_ref().expect("fresh-world simulation");
    assert_eq!(c.compiled().wasm(), f.wasm);
    let r = &c.evidence["result"];
    assert_eq!(r["rewritten_sha256"], digest(&f.wasm));
    assert_eq!(
        c.compiled().provenance()["rewritten_sha256"],
        r["rewritten_sha256"]
    );
    assert_eq!(r["code_tree"], c.revision);
    assert_eq!(r["independent_guest_reexecution"], true);
    assert_eq!(r["action_count"], 1);
    assert_ne!(r["world_hashes"][0], r["world_hashes"][1]);
    assert_eq!(c.compiled().signing_invocations().count(), 0);
    let evidence = c.evidence.clone();
    assert_eq!(fs::read(f.root.path().join("guest.wat")).unwrap(), original);
    fs::remove_file(f.root.path().join("guest.wat")).unwrap();
    let cached = submit(&mut f.service, &f.submit).outcome.as_ref().unwrap();
    assert_eq!(cached.evidence, evidence);
    assert_eq!(cached.compiled().signing_invocations().count(), 0);
}
#[test]
fn traps_and_changed_source_never_publish_tested_candidates_or_retry_to_green() {
    for (trap, minimum, error) in [
        (true, 1, Failure::Simulation),
        (false, 2, Failure::Rejected),
    ] {
        let mut f = fixture(trap, minimum);
        f.failed(error);
        fs::write(f.root.path().join("guest.wat"), b"changed").unwrap();
        f.failed(error);
        f.submit["ticket"] = json!("2".repeat(32));
        f.failed(Failure::Build);
    }
}
#[test]
fn engineering_entry_refuses_world_tools_self_apply_untrusted_sources_and_conflicting_retries() {
    let mut f = fixture(false, 1);
    f.refused("world-worker", "ticket.submit", Refusal::Unauthorized);
    for method in "factory.ticket mc.place manage.patch manage.write ticket.done ticket.result"
        .split_whitespace()
    {
        f.refused(OWNER, method, Refusal::Invalid);
    }
    for (key, value) in [
        ("purpose", json!("world_job")),
        (
            "target",
            json!("coglet:".to_owned() + "a".repeat(64).as_str()),
        ),
        ("base", json!("a".repeat(64))),
        ("ticket", json!("ABC")),
        ("tools", json!(["mc.place"])),
        ("apply", json!(true)),
        ("source_root", json!("/live")),
        ("passed", json!(true)),
    ] {
        let original = f.submit.clone();
        f.submit[key] = value;
        f.refused(OWNER, "ticket.submit", Refusal::Invalid);
        f.submit = original;
    }
    submit(&mut f.service, &f.submit);
    f.submit["goal"] = json!("Different engineering goal");
    f.refused(OWNER, "ticket.submit", Refusal::Conflict);
    f.submit = json!({"ticket":f.submit["ticket"]});
    f.refused("world-worker", "ticket.result", Refusal::Unauthorized);
}
