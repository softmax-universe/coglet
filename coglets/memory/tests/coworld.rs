use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory_guest::coworld::{
    Error, Memory, Write, cache::LocalCache, guest, skill::*, world::*,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn point(x: i32, y: i32) -> Point {
    Point { x, y, z: 0 }
}
fn voxel(x: i32, y: i32) -> Voxel {
    Voxel {
        at: point(x, y),
        block: Some("stone".into()),
    }
}
fn put(m: &mut Memory, diff: WorldDiff) {
    m.write("arena", m.revision(), Write::World { diff })
        .unwrap();
}
fn air() -> Voxel {
    Voxel {
        block: None,
        ..voxel(0, 0)
    }
}
fn cells(voxels: Vec<Voxel>) -> WorldDiff {
    WorldDiff {
        voxels,
        ..Default::default()
    }
}
fn skill(id: &str) -> Skill {
    serde_json::from_value(json!({"id":id,"scope":{"kind":"general"},"description":"build stone house",
        "parameters":{"properties":{"height":"integer"},"required":["height"]},"requires":["mc.place"],"evidence":[],
        "managed_code_sha256":null,"data":{"kind":"blueprint","palette":["stone"],"voxels":[{"at":{"x":0,"y":0,"z":0},"palette_index":0}]}})).unwrap()
}
fn store(m: &mut Memory, s: Skill) {
    m.write("arena", m.revision(), Write::Skill { skill: s })
        .unwrap();
}
#[test]
fn incremental_diffs_cas_scope_atomic_and_roundtrip() {
    let mut m = Memory::new("arena".into()).unwrap();
    put(&mut m, cells(vec![voxel(0, 0), voxel(1, 0)]));
    put(&mut m, cells(vec![air()]));
    assert_eq!(m.world().occupancy(point(0, 0)), Occupancy::Air);
    assert_eq!(m.world().occupancy(point(1, 0)), Occupancy::Occupied);
    assert_eq!(m.world().occupancy(point(2, 0)), Occupancy::Unknown);
    let before = m.encode().unwrap();
    for (scope, rev, error) in [("other", 2, Error::Scope), ("arena", 1, Error::Conflict)] {
        let empty = Write::World {
            diff: cells(vec![]),
        };
        assert_eq!(m.write(scope, rev, empty), Err(error));
    }
    let duplicate = cells(vec![voxel(3, 0), voxel(3, 0)]);
    assert!(
        m.write("arena", 2, Write::World { diff: duplicate })
            .is_err()
    );
    assert_eq!(before, m.encode().unwrap());
    assert_eq!(m, Memory::decode(&before, "arena").unwrap());
    assert_eq!(Memory::decode(&before, "other"), Err(Error::Scope));
}
#[test]
fn ground_structure_inventory_landmarks_and_removal() {
    let mut m = Memory::new("arena".into()).unwrap();
    let mut diff:WorldDiff = serde_json::from_value(json!({
        "voxels":[],"ground":null,"clear_ground":false,
        "structures":[{"name":"house","bounds":{"min":{"x":4,"y":0,"z":0},"max":{"x":4,"y":3,"z":0}}}],"remove_structures":[],
        "containers":[{"name":"chest","at":{"x":4,"y":1,"z":0},"inventory":[{"item":"stone","count":64}]}],"remove_containers":[],
        "landmarks":[{"name":"claim","at":{"x":5,"y":0,"z":0}}],"remove_landmarks":[]
    })).unwrap();
    diff.voxels = (0..5).map(|x| voxel(x, 0)).collect();
    put(&mut m, diff);
    let ground = m.world().infer_ground().unwrap();
    assert_eq!((ground.y, ground.support), (0, 4));
    put(
        &mut m,
        WorldDiff {
            ground: Some(ground),
            ..Default::default()
        },
    );
    assert_eq!(m.world().occupancy(point(0, 0)), Occupancy::Ground);
    assert_eq!(
        m.world().occupancy(point(4, 0)),
        Occupancy::Structure("house".into())
    );
    assert_eq!(m.world().containers[0].inventory[0].count, 64);
    assert_eq!(m.world().landmarks[0].name, "claim");
    put(
        &mut m,
        WorldDiff {
            remove_structures: vec!["house".into()],
            remove_containers: vec!["chest".into()],
            remove_landmarks: vec!["claim".into()],
            clear_ground: true,
            ..Default::default()
        },
    );
    assert!(
        m.world().ground.is_none()
            && m.world().containers.is_empty()
            && m.world().landmarks.is_empty()
    );
    assert_eq!(m.world().occupancy(point(4, 0)), Occupancy::Occupied);
}
#[test]
fn capability_gated_top_k_with_verified_pass_fail_metadata() {
    let mut m = Memory::new("arena".into()).unwrap();
    for id in ["a", "b", "c"] {
        store(&mut m, skill(id));
    }
    let mut b = skill("b");
    b.evidence = serde_json::from_value(json!([
        {"run_id":"run-1","verifier":"simulator","artifact_sha256":"a".repeat(64),"outcome":"pass"},
        {"run_id":"run-2","verifier":"simulator","artifact_sha256":"b".repeat(64),"outcome":"fail"}
    ]))
    .unwrap();
    store(&mut m, b.clone());
    assert!(m.retrieve("arena", "house", &[], 2).unwrap().is_empty());
    let hits = m
        .retrieve("arena", "HOUSE", &["mc.place".into()], 2)
        .unwrap();
    assert_eq!(
        hits.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["b", "a"]
    );
    assert_eq!(hits[0].evidence, b.evidence);
    assert!(
        m.retrieve("arena", "absent", &["mc.place".into()], 8)
            .unwrap()
            .is_empty()
    );
    assert!(m.retrieve("arena", "house", &[], 9).is_err());
    assert!(m.retrieve("other", "house", &[], 1).is_err());
    let mut foreign = skill("foreign");
    foreign.scope = Scope::Coworld("other".into());
    assert!(
        m.write("arena", m.revision(), Write::Skill { skill: foreign })
            .is_err()
    );
}
#[test]
fn declarative_blueprint_palette_recipes_and_code_refusal() {
    let mut m = Memory::new("arena".into()).unwrap();
    let s = skill("house");
    store(&mut m, s.clone());
    let round = Memory::decode(&m.encode().unwrap(), "arena").unwrap();
    assert_eq!(round.skill("house"), Some(&s));
    let mut v = serde_json::to_value(&s).unwrap();
    v["wasm"] = json!([0, 97, 115, 109]);
    assert!(serde_json::from_value::<Skill>(v).is_err());
    let mut bad = s.clone();
    bad.managed_code_sha256 = Some("a".repeat(64));
    assert!(
        m.write("arena", m.revision(), Write::Skill { skill: bad })
            .is_err()
    );
    let mut palette = s.clone();
    palette.id = "palette".into();
    palette.data = Some(DataSkill::Palette {
        blocks: vec!["oak".into()],
    });
    store(&mut m, palette);
    let mut recipes = s.clone();
    recipes.id = "craft".into();
    let item = |s: &str| Item {
        item: s.into(),
        count: 1,
    };
    let recipe = |out: &str, input: &str| Recipe {
        output: item(out),
        inputs: vec![item(input)],
    };
    recipes.data = Some(DataSkill::RecipeGraph {
        recipes: vec![recipe("plank", "log"), recipe("chest", "plank")],
    });
    store(&mut m, recipes.clone());
    recipes.data = Some(DataSkill::RecipeGraph {
        recipes: vec![recipe("plank", "chest"), recipe("chest", "plank")],
    });
    assert!(
        m.write("arena", m.revision(), Write::Skill { skill: recipes })
            .is_err()
    );
    let mut code = s;
    code.id = "installed".into();
    code.data = None;
    code.managed_code_sha256 = Some("c".repeat(64));
    store(&mut m, code);
}
#[test]
fn local_cache_readthrough_revision_invalidation_and_bounded_misses() {
    let mut m = Memory::new("arena".into()).unwrap();
    let mut c = LocalCache::new("arena".into()).unwrap();
    assert_eq!(c.occupancy(point(0, 0), 0), None);
    for batch in 0..8 {
        put(
            &mut m,
            cells(
                (batch * 1024..(batch + 1) * 1024)
                    .map(|x| voxel(x, 0))
                    .collect(),
            ),
        );
    }
    c.install(&m.encode().unwrap()).unwrap();
    let start = std::time::Instant::now();
    for x in 0..128 {
        assert_eq!(c.occupancy(point(x, 0), 8), Some(Occupancy::Occupied));
    }
    println!("128 bounded local cache reads: {:?}", start.elapsed());
    let mut offset = 0;
    let mut count = 0;
    loop {
        let page = m.world().page(offset, 64).unwrap();
        count += page["records"].as_array().unwrap().len();
        match page["next_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    assert_eq!(count, 8192);
    let old = m.encode().unwrap();
    put(&mut m, cells(vec![air()]));
    assert_eq!(c.occupancy(point(0, 0), 9), None);
    c.install(&m.encode().unwrap()).unwrap();
    assert_eq!(c.occupancy(point(0, 0), 9), Some(Occupancy::Air));
    assert!(c.install(&old).is_err());
    c.invalidate();
    assert_eq!(c.occupancy(point(0, 0), 9), None);
}
#[derive(Clone, Default)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
    fail: bool,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no effects")
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert!(
            [guest::CONFIG, guest::STATE].contains(&p),
            "inbox must use bounded reads"
        );
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        assert_eq!(p, "/data/inbox.jsonl");
        assert!(limit <= 65537 || (offset == 0 && limit == 1024 * 1024 + 1));
        Ok(self.files.get(p).map(|bytes| {
            let start = usize::try_from(offset).unwrap().min(bytes.len());
            bytes[start..bytes.len().min(start + limit)].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert_eq!(p, guest::STATE);
        if self.fail {
            return Err(HostError::ResourceExhausted);
        }
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
fn command(h: &mut Overlay, n: u64, payload: Value) -> Event {
    let source = format!("coglet:{}", "a".repeat(64));
    let id = format!("{n:032x}");
    let event = json!({"source":source,"seq":n,"logical_time":n,"kind":"memory.command","payload":payload,"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":source,"event":event});
    let bytes = h.files.entry("/data/inbox.jsonl".into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"source":source,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap()
}
fn run(h: &mut Overlay, events: &[Event]) -> Result<(), HostError> {
    let mut staged = h.clone();
    guest::wake(&mut Context::new(&mut staged, 0, 0, 0), events)?;
    *h = staged;
    Ok(())
}
#[test]
fn provenance_guest_old_wal_reload_summary_and_undo_refusal() {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    // Literal old State/Memory field order, including pre-cursor absence.
    h.files.insert(guest::STATE.into(), br#"{"next_index":0,"memory":{"version":1,"coworld":"arena","revision":0,"world":{"voxels":[],"ground":null,"structures":[],"containers":[],"landmarks":[]},"skills":[]},"replies":[]}"#.to_vec());
    let region = json!({"owner":"player","bounds":{"min":point(0,0),"max":point(1,0)},"materials":[{"item":"stone","count":2}]});
    let commands = [
        json!({"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"record_ownership","regions":[region]}}),
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"owner_summary","bounds":{"min":point(0,0),"max":point(1,0)}}}),
        json!({"method":"memory.write","coworld":"arena","expected_revision":1,"write":{"kind":"scoped_world","scope_id":"large","voxels":(0..97).map(|x|voxel(x,0)).collect::<Vec<_>>()}}),
        json!({"method":"memory.write","coworld":"arena","expected_revision":1,"write":{"kind":"scoped_world","scope_id":"small","voxels":[voxel(0,0)]}}),
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"undo_snapshot","scope_id":"small"}}),
    ];
    for (n, payload) in commands.into_iter().enumerate() {
        let e = command(&mut h, n as u64, payload);
        run(&mut h, std::slice::from_ref(&e)).unwrap();
        let state: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
        match n {
            1 => assert_eq!(state["replies"][0]["value"]["advisory"], true),
            2 => {
                assert_eq!(state["replies"][0]["value"]["error"], "too_large_for_undo");
                assert_eq!(state["memory"]["revision"], 1);
            }
            4 => assert_eq!(state["replies"][0]["value"]["scope_id"], "small"),
            _ => (),
        }
        let before = h.files[guest::STATE].clone();
        run(&mut h, &[e]).unwrap();
        assert_eq!(h.files[guest::STATE], before);
    }
}
#[test]
fn growing_inbox_does_not_wedge_memory_and_replay_preserves_receipts() {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    for n in 0..2700 {
        let e = command(
            &mut h,
            n,
            json!({"method":"memory.query","coworld":"arena","query":{"kind":"safety"}}),
        );
        run(&mut h, &[e]).unwrap();
    }
    assert!(h.files["/data/inbox.jsonl"].len() > 1024 * 1024);
    let w = command(
        &mut h,
        2700,
        json!({"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"skill","skill":skill("house")}}),
    );
    run(&mut h, std::slice::from_ref(&w)).unwrap();
    let q = command(
        &mut h,
        2701,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"skills","intent":"house","capabilities":["mc.place"],"k":1}}),
    );
    run(&mut h, std::slice::from_ref(&q)).unwrap();
    let state: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    assert_eq!(state["replies"][0]["value"][0]["id"], "house");
    let before = h.files[guest::STATE].clone();
    run(&mut h, &[w, q]).unwrap();
    assert_eq!(h.files[guest::STATE], before);
    // Reopening uses only retained files, not process-local cursor/cache state.
    let mut reopened = Overlay {
        files: h.files,
        fail: false,
    };
    let e = command(
        &mut reopened,
        2702,
        json!({"method":"memory.write","coworld":"arena","expected_revision":1,"write":{"kind":"set_aside","entry":{"skill_id":"house","version":1,"reason":"surprise","set_aside_at":1,"rollback_version":null}}}),
    );
    run(&mut reopened, &[e]).unwrap();
    let state: Value = serde_json::from_slice(&reopened.files[guest::STATE]).unwrap();
    assert_eq!(state["next_index"], 2703);
    assert!(state["replies"][0].get("error").is_none(), "{state}");
}
#[test]
fn cursor_migration_preserves_receipts_and_handles_already_large_log() {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    let e = command(
        &mut h,
        0,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"safety"}}),
    );
    run(&mut h, std::slice::from_ref(&e)).unwrap();
    let old = String::from_utf8(h.files[guest::STATE].clone()).unwrap();
    let cursor = serde_json::from_str::<Value>(&old).unwrap()["byte_cursor"]
        .as_u64()
        .unwrap();
    // Old struct encoding: no byte_cursor field, same field order otherwise.
    h.files.insert(
        guest::STATE.into(),
        old.replace(&format!(",\"byte_cursor\":{cursor}"), "")
            .into_bytes(),
    );
    let mut events = vec![];
    for n in 1..2700 {
        events.push(command(
            &mut h,
            n,
            json!({"method":"memory.query","coworld":"arena","query":{"kind":"safety"}}),
        ));
    }
    assert!(h.files["/data/inbox.jsonl"].len() > 1024 * 1024);
    run(&mut h, &[e]).unwrap();
    let migrated: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    assert_eq!(migrated["byte_cursor"], cursor);
    assert_eq!(
        migrated["replies"],
        serde_json::from_str::<Value>(&old).unwrap()["replies"]
    );
    for batch in events.chunks(16) {
        run(&mut h, batch).unwrap();
    }
    let state: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    assert_eq!(state["next_index"], 2700);
    assert_eq!(state["byte_cursor"], h.files["/data/inbox.jsonl"].len());
}
#[test]
fn bounded_cursor_rejects_truncation_gaps_partial_rows_and_rolls_back() {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    let q = json!({"method":"memory.query","coworld":"arena","query":{"kind":"safety"}});
    let e = command(&mut h, 0, q.clone());
    run(&mut h, &[e]).unwrap();
    let first = command(&mut h, 1, q.clone());
    let second = command(&mut h, 2, q);
    let before = h.files[guest::STATE].clone();
    assert!(run(&mut h, std::slice::from_ref(&second)).is_err());
    assert_eq!(h.files[guest::STATE], before);
    let full = h.files["/data/inbox.jsonl"].clone();
    h.files.get_mut("/data/inbox.jsonl").unwrap().pop();
    assert!(run(&mut h, &[first.clone(), second.clone()]).is_err());
    assert_eq!(h.files[guest::STATE], before);
    h.files.insert("/data/inbox.jsonl".into(), full);
    h.fail = true;
    assert!(run(&mut h, &[first.clone(), second.clone()]).is_err());
    assert_eq!(h.files[guest::STATE], before);
    h.fail = false;
    run(&mut h, &[first, second]).unwrap();
    h.files.insert("/data/inbox.jsonl".into(), vec![]);
    let mut manage: Event = serde_json::from_value(json!({"source":"runtime","seq":0,"logical_time":0,"kind":"runtime.manage_step","payload":{},"correlation_id":"0".repeat(32)})).unwrap();
    manage.kind = "runtime.manage_step".into();
    assert!(run(&mut h, &[manage]).is_err());
}
#[test]
fn near_full_query_preserves_write_and_refusal_receipts() {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    let mut a = skill("a");
    let voxels: Vec<_> = (0..800)
        .map(|x| json!({"at":point(x,0),"palette_index":0}))
        .collect();
    a.data = Some(
        serde_json::from_value(json!({"kind":"blueprint","palette":["stone"],"voxels":voxels}))
            .unwrap(),
    );
    let mut b = a.clone();
    b.id = "b".into();
    loop {
        let reply = json!([{"inbox_id":format!("{:032x}", 2),"revision":2,"value":[a,b]}]);
        let size = serde_json::to_vec(&reply).unwrap().len();
        if size <= 59950 {
            assert!(size >= 59917, "boundary fixture");
            break;
        }
        if let Some(DataSkill::Blueprint { voxels, .. }) = &mut b.data {
            voxels.pop().unwrap();
        }
    }
    for (n, s) in [a, b].into_iter().enumerate() {
        let e = command(
            &mut h,
            n as u64,
            json!({"method":"memory.write","coworld":"arena","expected_revision":n,"write":{"kind":"skill","skill":s}}),
        );
        run(&mut h, &[e]).unwrap();
    }
    let query = json!({"method":"memory.query","coworld":"arena","query":{"kind":"skills","intent":"house","capabilities":["mc.place"],"k":2}});
    let q = command(&mut h, 2, query.clone());
    let write = json!({"method":"memory.write","coworld":"arena","expected_revision":2,"write":{"kind":"skill","skill":skill("new")}});
    let w = command(&mut h, 3, write.clone());
    let refused = command(&mut h, 4, write);
    let oversized = command(&mut h, 5, query);
    run(&mut h, &[q, w, refused, oversized]).unwrap();
    let state: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    let replies = &state["replies"];
    let size = serde_json::to_vec(&vec![&replies[0]]).unwrap().len();
    assert!((59917..=59950).contains(&size));
    assert_eq!(replies[1]["value"], json!({"revision":3}));
    assert!(replies[1].get("error").is_none());
    assert_eq!(replies[2]["error"], "command_refused");
    assert_eq!(replies[3]["error"], "reply_too_large");
    assert!(serde_json::to_vec(replies).unwrap().len() <= 65536);
    assert_eq!(state["next_index"], 6);
    let memory: Memory = serde_json::from_value(state["memory"].clone()).unwrap();

    assert_eq!(memory.revision(), 3);
    assert_eq!(memory.skill("new"), Some(&skill("new")));
}
#[test]
fn inbox_write_query_persistence_duplicate_abort_and_scope_refusal() {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    let s = skill("house");
    let w = command(
        &mut h,
        0,
        json!({"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"skill","skill":s}}),
    );
    run(&mut h, std::slice::from_ref(&w)).unwrap();
    let committed = h.files[guest::STATE].clone();
    run(&mut h, &[w]).unwrap();
    assert_eq!(committed, h.files[guest::STATE]);
    let q = command(
        &mut h,
        1,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"skills","intent":"house","capabilities":["mc.place"],"k":1}}),
    );
    h.fail = true;
    assert!(run(&mut h, std::slice::from_ref(&q)).is_err());
    assert_eq!(committed, h.files[guest::STATE]);
    h.fail = false;
    run(&mut h, &[q]).unwrap();
    let state: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    assert_eq!(state["replies"][0]["value"][0]["id"], "house");
    let committed = h.files[guest::STATE].clone();
    let bad = command(
        &mut h,
        2,
        json!({"method":"memory.query","coworld":"other","query":{"kind":"world"}}),
    );
    run(&mut h, &[bad]).unwrap();
    let refused: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    assert_eq!(refused["replies"][0]["error"], "command_refused");
    assert_eq!(
        refused["memory"],
        serde_json::from_slice::<Value>(&committed).unwrap()["memory"]
    );
    let stale = command(
        &mut h,
        3,
        json!({"method":"memory.write","coworld":"arena","expected_revision":0,"write":{"kind":"skill","skill":skill("stale")}}),
    );
    run(&mut h, &[stale]).unwrap();
    let q = command(
        &mut h,
        4,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"world","revision":1,"offset":0,"limit":1}}),
    );
    run(&mut h, &[q]).unwrap();
    let final_state: Value = serde_json::from_slice(&h.files[guest::STATE]).unwrap();
    assert_eq!(final_state["next_index"], 5);
    assert!(final_state["replies"][0]["value"].is_object());
}
