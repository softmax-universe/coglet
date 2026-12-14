//! FSF-2 acceptance (docs/specs/active/2026-12-09-fast-slow-factory-and-memory-coglets.md
//! sections 2.4 and 3): incremental world data, coworld isolation, capability-gated
//! skill retrieval, data-only skills and a synchronous local cache. Deterministic and
//! offline: the guest runs over an in-memory overlay host, with no network or clock.
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory_guest::coworld::{
    Error, Memory, Write,
    cache::LocalCache,
    guest,
    skill::{DataSkill, Outcome, Recipe, Skill},
    world::{
        Bounds, Container, GroundPlane, Item, Landmark, Occupancy, Point, Structure, Voxel,
        WorldDiff,
    },
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const A: &str = "coworld-a";
const B: &str = "coworld-b";
const INBOX: &str = "/data/inbox.jsonl";

fn p(x: i32, y: i32, z: i32) -> Point {
    Point { x, y, z }
}
fn solid(at: Point, block: &str) -> Voxel {
    Voxel {
        at,
        block: Some(block.into()),
    }
}
fn bounds(min: Point, max: Point) -> Bounds {
    Bounds { min, max }
}

/// First incremental diff: a five-cell stone ground row plus its ground estimate.
fn ground_diff() -> WorldDiff {
    WorldDiff {
        voxels: (0..5).map(|x| solid(p(x, 0, 0), "stone")).collect(),
        ground: Some(GroundPlane {
            y: 0,
            footprint: bounds(p(0, 0, 0), p(4, 0, 0)),
            support: 5,
        }),
        ..Default::default()
    }
}
/// Second incremental diff: a two-block hut on the ground, a chest, a landmark and a
/// floating block outside both the ground footprint and the hut.
fn structure_diff() -> WorldDiff {
    WorldDiff {
        voxels: vec![
            solid(p(2, 1, 0), "oak_planks"),
            solid(p(2, 2, 0), "oak_planks"),
            solid(p(10, 5, 0), "dirt"),
        ],
        structures: vec![Structure {
            name: "hut".into(),
            bounds: bounds(p(2, 1, 0), p(2, 2, 0)),
        }],
        containers: vec![Container {
            name: "chest".into(),
            at: p(3, 1, 0),
            inventory: vec![Item {
                item: "stone".into(),
                count: 64,
            }],
        }],
        landmarks: vec![Landmark {
            name: "claim".into(),
            at: p(4, 1, 0),
        }],
        ..Default::default()
    }
}

fn skill(id: &str, description: &str, requires: &[&str], pass: bool) -> Skill {
    serde_json::from_value(json!({
        "id": id,
        "scope": {"kind": "coworld", "id": A},
        "description": description,
        "parameters": {"properties": {"height": "integer"}, "required": ["height"]},
        "requires": requires,
        "evidence": [{
            "run_id": format!("run-{id}"),
            "verifier": "simulator",
            "artifact_sha256": "a".repeat(64),
            "outcome": if pass { "pass" } else { "fail" },
        }],
        "managed_code_sha256": null,
        "data": {"kind": "blueprint", "palette": ["stone"],
                 "voxels": [{"at": {"x": 0, "y": 0, "z": 0}, "palette_index": 0}]},
    }))
    .unwrap()
}
fn put(m: &mut Memory, write: Write) {
    m.write(m.coworld().to_owned().as_str(), m.revision(), write)
        .unwrap();
}
fn world_a() -> Memory {
    let mut m = Memory::new(A.into()).unwrap();
    put(
        &mut m,
        Write::World {
            diff: ground_diff(),
        },
    );
    put(
        &mut m,
        Write::World {
            diff: structure_diff(),
        },
    );
    m
}
fn ids(skills: &[Skill]) -> Vec<&str> {
    skills.iter().map(|s| s.id.as_str()).collect()
}
fn caps(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

#[test]
fn two_incremental_diffs_distinguish_ground_from_structures() {
    let mut m = Memory::new(A.into()).unwrap();
    put(
        &mut m,
        Write::World {
            diff: ground_diff(),
        },
    );
    assert_eq!(m.revision(), 1);
    // After only the first diff the hut cell is still unknown, not ground or air.
    assert_eq!(m.world().occupancy(p(2, 1, 0)), Occupancy::Unknown);
    assert_eq!(m.world().occupancy(p(2, 0, 0)), Occupancy::Ground);
    put(
        &mut m,
        Write::World {
            diff: structure_diff(),
        },
    );
    assert_eq!(m.revision(), 2);

    // Combined state: the earlier ground voxels survive the second diff.
    let world = m.world();
    assert_eq!(world.voxels.len(), 8);
    assert_eq!(world.occupancy(p(0, 0, 0)), Occupancy::Ground);
    assert_eq!(world.occupancy(p(4, 0, 0)), Occupancy::Ground);
    assert_eq!(world.occupancy(p(2, 0, 0)), Occupancy::Ground);
    // Structure cells are reported as that structure, never as ground.
    assert_eq!(
        world.occupancy(p(2, 1, 0)),
        Occupancy::Structure("hut".into())
    );
    assert_eq!(
        world.occupancy(p(2, 2, 0)),
        Occupancy::Structure("hut".into())
    );
    // Solid outside the ground footprint and all structures is plain occupied.
    assert_eq!(world.occupancy(p(10, 5, 0)), Occupancy::Occupied);
    assert_eq!(world.occupancy(p(7, 0, 0)), Occupancy::Unknown);

    // Inventory and landmark data arrived in the second diff.
    let chest = &world.containers[0];
    assert_eq!((chest.name.as_str(), chest.at), ("chest", p(3, 1, 0)));
    assert_eq!(
        chest.inventory,
        vec![Item {
            item: "stone".into(),
            count: 64
        }]
    );
    assert_eq!(world.landmarks[0].name, "claim");
    assert_eq!(world.landmarks[0].at, p(4, 1, 0));
    assert_eq!(world.structures.len(), 1);

    // Ground inference excludes the hut footprint column: four ground columns remain.
    let inferred = world.infer_ground().unwrap();
    assert_eq!((inferred.y, inferred.support), (0, 4));
    assert_ne!(world.ground, None);

    // A stale writer cannot rewrite history, and a failed write changes nothing.
    let before = m.encode().unwrap();
    assert_eq!(
        m.write(
            A,
            1,
            Write::World {
                diff: structure_diff()
            }
        ),
        Err(Error::Conflict)
    );
    assert_eq!(before, m.encode().unwrap());
    assert_eq!(Memory::decode(&before, A).unwrap(), m);

    // Paged combined query exposes every record kind exactly once.
    let mut kinds = BTreeMap::<String, usize>::new();
    let mut offset = 0;
    loop {
        let page = m.world().page(offset, 4).unwrap();
        for r in page["records"].as_array().unwrap() {
            *kinds.entry(r["kind"].as_str().unwrap().into()).or_default() += 1;
        }
        match page["next_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    let expect = |k: &str| kinds.get(k).copied();
    assert_eq!(expect("voxel"), Some(8));
    for k in ["ground", "structure", "container", "landmark"] {
        assert_eq!(expect(k), Some(1), "{k}");
    }
}

#[derive(Clone, Default)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("memory guest performs no host effects")
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert!([guest::CONFIG, guest::STATE].contains(&path));
        Ok(self.files.get(path).cloned())
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        assert_eq!(path, INBOX);
        Ok(self.files.get(path).map(|bytes| {
            let start = usize::try_from(offset).unwrap().min(bytes.len());
            bytes[start..bytes.len().min(start + limit)].to_vec()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        assert_eq!(path, guest::STATE);
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}
/// Memory guest for one coworld, driven through its real inbox/state files.
struct Guest {
    host: Overlay,
    next: u64,
}
impl Guest {
    fn new(coworld: &str) -> Self {
        let mut host = Overlay::default();
        host.files.insert(
            guest::CONFIG.into(),
            serde_json::to_vec(&json!({ "coworld": coworld })).unwrap(),
        );
        Self { host, next: 0 }
    }
    /// Append one command, wake the guest, and return its terminal reply.
    fn send(&mut self, payload: Value) -> Value {
        let n = self.next;
        self.next += 1;
        let source = format!("coglet:{}", "a".repeat(64));
        let id = format!("{n:032x}");
        let event = json!({"source": source, "seq": n, "logical_time": n,
            "kind": "memory.command", "payload": payload, "correlation_id": id});
        let row = json!({"index": n, "id": id, "sender": source, "event": event});
        let bytes = self.host.files.entry(INBOX.into()).or_default();
        bytes.extend(serde_json::to_vec(&row).unwrap());
        bytes.push(b'\n');
        let wake: Event = serde_json::from_value(json!({"source": source, "seq": n,
            "logical_time": n, "kind": "runtime.inbox",
            "payload": {"index": n, "id": id}, "correlation_id": id}))
        .unwrap();
        let mut staged = self.host.clone();
        guest::wake(&mut Context::new(&mut staged, 0, 0, 0), &[wake]).unwrap();
        self.host = staged;
        let state: Value = serde_json::from_slice(&self.host.files[guest::STATE]).unwrap();
        state["replies"][0].clone()
    }
    fn write(&mut self, coworld: &str, revision: u64, write: Value) -> Value {
        self.send(json!({"method": "memory.write", "coworld": coworld,
            "expected_revision": revision, "write": write}))
    }
    fn query(&mut self, coworld: &str, query: Value) -> Value {
        self.send(json!({"method": "memory.query", "coworld": coworld, "query": query}))
    }
    fn state_bytes(&self) -> Vec<u8> {
        self.host.files[guest::STATE].clone()
    }
}

#[test]
fn coworld_b_sees_no_coworld_a_data_through_the_guest() {
    let mut a = Guest::new(A);
    let mut b = Guest::new(B);
    let first = a.write(
        A,
        0,
        json!({"kind": "world", "diff": serde_json::to_value(ground_diff()).unwrap()}),
    );
    assert_eq!(first["value"], json!({"revision": 1}));
    let second = a.write(
        A,
        1,
        json!({"kind": "world", "diff": serde_json::to_value(structure_diff()).unwrap()}),
    );
    assert_eq!(second["value"], json!({"revision": 2}));
    let hut = a.query(A, json!({"kind": "voxel", "at": p(2, 1, 0)}));
    assert_eq!(hut["value"], json!({"kind": "structure", "name": "hut"}));
    let floor = a.query(A, json!({"kind": "voxel", "at": p(2, 0, 0)}));
    assert_eq!(floor["value"], json!({"kind": "ground"}));
    let page = a.query(
        A,
        json!({"kind": "world", "revision": 2, "offset": 0, "limit": 64}),
    );
    assert_eq!(page["value"]["records"].as_array().unwrap().len(), 12);
    a.write(
        A,
        2,
        json!({"kind": "skill", "skill": skill("place-hut", "build hut", &["mc.place"], true)}),
    );

    // B holds none of A's data at the same coordinates.
    for at in [p(2, 1, 0), p(2, 0, 0), p(10, 5, 0)] {
        let r = b.query(B, json!({"kind": "voxel", "at": at}));
        assert_eq!(r["value"], json!({"kind": "unknown"}), "{at:?}");
        assert_eq!(r["revision"], 0);
    }
    let page = b.query(
        B,
        json!({"kind": "world", "revision": 0, "offset": 0, "limit": 64}),
    );
    assert_eq!(page["value"]["records"], json!([]));
    let skills = b.query(
        B,
        json!({"kind": "skills", "intent": "build hut", "capabilities": ["mc.place"], "k": 8}),
    );
    assert_eq!(skills["value"], json!([]));
    // B cannot be addressed as A, in either direction, and refusals leave no residue.
    for reply in [
        b.query(A, json!({"kind": "voxel", "at": p(2, 1, 0)})),
        b.write(
            A,
            0,
            json!({"kind": "world", "diff": serde_json::to_value(structure_diff()).unwrap()}),
        ),
        a.query(B, json!({"kind": "voxel", "at": p(2, 1, 0)})),
    ] {
        assert_eq!(reply["error"], "command_refused");
        assert!(reply.get("value").is_none());
    }
    let state = String::from_utf8(b.state_bytes()).unwrap();
    for needle in ["hut", "chest", "claim", "oak_planks", "place-hut", A] {
        assert!(!state.contains(needle), "B state leaked {needle}");
    }
    // A snapshot of one coworld cannot be loaded as, or cached for, the other.
    let a_bytes = world_a().encode().unwrap();
    assert_eq!(Memory::decode(&a_bytes, B), Err(Error::Scope));
    assert_eq!(
        LocalCache::new(B.into()).unwrap().install(&a_bytes),
        Err(Error::Scope)
    );
    let mut mb = Memory::new(B.into()).unwrap();
    assert_eq!(
        mb.write(
            A,
            0,
            Write::World {
                diff: ground_diff()
            }
        ),
        Err(Error::Scope)
    );
    assert_eq!(
        mb.retrieve(A, "build", &caps(&["mc.place"]), 1),
        Err(Error::Scope)
    );
    assert_eq!(mb.world().voxels.len(), 0);
}

#[test]
fn mc_goto_only_retrieval_excludes_place_skills_and_keeps_evidence() {
    let mut m = world_a();
    put(
        &mut m,
        Write::Skill {
            skill: skill("goto-hut", "walk to the hut", &["mc.goto"], true),
        },
    );
    put(
        &mut m,
        Write::Skill {
            skill: skill(
                "place-hut",
                "walk to the hut and place planks",
                &["mc.place"],
                true,
            ),
        },
    );
    put(
        &mut m,
        Write::Skill {
            skill: skill(
                "goto-place-hut",
                "walk to the hut then place planks",
                &["mc.goto", "mc.place"],
                true,
            ),
        },
    );
    put(
        &mut m,
        Write::Skill {
            skill: skill("goto-pond", "walk to the pond", &["mc.goto"], false),
        },
    );

    let goto = m
        .retrieve(A, "walk hut place", &caps(&["mc.goto"]), 8)
        .unwrap();
    assert_eq!(ids(&goto), ["goto-hut", "goto-pond"]);
    assert!(goto.iter().all(|s| s.requires == ["mc.goto"]));
    // Verification evidence travels with the retrieved skill, passes and failures.
    assert_eq!(goto[0].evidence.len(), 1);
    assert_eq!(goto[0].evidence[0].outcome, Outcome::Pass);
    assert_eq!(goto[0].evidence[0].run_id, "run-goto-hut");
    assert_eq!(goto[0].evidence[0].artifact_sha256, "a".repeat(64));
    assert_eq!(goto[1].evidence[0].outcome, Outcome::Fail);
    // Top-K bounds the result after gating, so excluded skills never fill a slot.
    let one = m
        .retrieve(A, "walk hut place", &caps(&["mc.goto"]), 1)
        .unwrap();
    assert_eq!(ids(&one), ["goto-hut"]);
    // Without any capability nothing is returned; retrieval never self-grants.
    assert!(m.retrieve(A, "walk hut place", &[], 8).unwrap().is_empty());
    // Granting mc.place as well admits the place skills.
    let both = m
        .retrieve(A, "walk hut place", &caps(&["mc.goto", "mc.place"]), 8)
        .unwrap();
    for id in ["place-hut", "goto-place-hut"] {
        assert!(ids(&both).contains(&id), "{id}");
    }
    assert_eq!(
        m.retrieve(A, "x", &caps(&["mc.goto"]), 9),
        Err(Error::Invalid)
    );

    // The same gate holds through the guest query surface.
    let mut g = Guest::new(A);
    let mut rev = 0;
    for diff in [ground_diff(), structure_diff()] {
        g.write(
            A,
            rev,
            json!({"kind": "world", "diff": serde_json::to_value(diff).unwrap()}),
        );
        rev += 1;
    }
    for id in ["goto-hut", "place-hut", "goto-pond"] {
        let s = m.skill(id).unwrap().clone();
        g.write(A, rev, json!({"kind": "skill", "skill": s}));
        rev += 1;
    }
    let reply = g.query(
        A,
        json!({"kind": "skills", "intent": "walk hut place", "capabilities": ["mc.goto"], "k": 8}),
    );
    let got: Vec<&str> = reply["value"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(got, ["goto-hut", "goto-pond"]);
    assert_eq!(reply["value"][0]["evidence"][0]["outcome"], "pass");
    assert_eq!(reply["value"][1]["evidence"][0]["outcome"], "fail");
}

#[test]
fn blueprint_palette_recipe_roundtrip_as_data_without_changing_installed_code() {
    let mut m = world_a();
    let digest = "c".repeat(64);
    let mut installed = skill("installed-walker", "installed walker", &["mc.goto"], true);
    installed.data = None;
    installed.managed_code_sha256 = Some(digest.clone());
    put(
        &mut m,
        Write::Skill {
            skill: installed.clone(),
        },
    );

    let blueprint = skill("hut-blueprint", "hut blueprint", &["mc.place"], true);
    let mut palette = skill("hut-palette", "hut palette", &["mc.place"], true);
    palette.data = Some(DataSkill::Palette {
        blocks: vec!["oak_planks".into(), "stone".into()],
    });
    let item = |name: &str, count| Item {
        item: name.into(),
        count,
    };
    let mut recipe = skill("hut-recipe", "hut recipe", &["mc.craft"], true);
    recipe.data = Some(DataSkill::RecipeGraph {
        recipes: vec![
            Recipe {
                output: item("oak_planks", 4),
                inputs: vec![item("oak_log", 1)],
            },
            Recipe {
                output: item("chest", 1),
                inputs: vec![item("oak_planks", 8)],
            },
        ],
    });
    let data = [blueprint, palette, recipe];
    for s in &data {
        put(&mut m, Write::Skill { skill: s.clone() });
    }

    // Byte-for-byte canonical round trip preserves each declarative record.
    let bytes = m.encode().unwrap();
    let round = Memory::decode(&bytes, A).unwrap();
    assert_eq!(round, m);
    assert_eq!(round.encode().unwrap(), bytes);
    for s in &data {
        assert_eq!(round.skill(&s.id), Some(s));
        assert_eq!(round.skill(&s.id).unwrap().managed_code_sha256, None);
    }
    // Installed executable code is only a digest and is untouched by the data writes.
    assert_eq!(round.skill("installed-walker"), Some(&installed));
    assert_eq!(
        round.skill("installed-walker").unwrap().managed_code_sha256,
        Some(digest.clone())
    );
    assert!(round.skill("installed-walker").unwrap().data.is_none());

    // Data cannot smuggle code: no executable field parses, and a skill is data XOR code.
    for field in ["wasm", "code", "source", "script"] {
        let mut v = serde_json::to_value(&data[0]).unwrap();
        v[field] = json!("00");
        assert!(serde_json::from_value::<Skill>(v).is_err(), "{field}");
    }
    let before = m.encode().unwrap();
    let mut both = data[0].clone();
    both.managed_code_sha256 = Some(digest.clone());
    assert!(
        m.write(A, m.revision(), Write::Skill { skill: both })
            .is_err()
    );
    // A data record cannot be rewritten into a code record without an explicit install,
    // and a cyclic recipe graph is refused rather than stored.
    let mut cyclic = data[2].clone();
    cyclic.data = Some(DataSkill::RecipeGraph {
        recipes: vec![
            Recipe {
                output: item("plank", 1),
                inputs: vec![item("chest", 1)],
            },
            Recipe {
                output: item("chest", 1),
                inputs: vec![item("plank", 1)],
            },
        ],
    });
    assert!(
        m.write(A, m.revision(), Write::Skill { skill: cyclic })
            .is_err()
    );
    assert_eq!(before, m.encode().unwrap());

    // The guest persists and serves the same data and the same code digest.
    let mut g = Guest::new(A);
    for (rev, s) in std::iter::once(&installed).chain(&data).enumerate() {
        let r = g.write(A, rev as u64, json!({"kind": "skill", "skill": s}));
        assert_eq!(r["value"], json!({"revision": rev + 1}));
    }
    let reply = g.query(
        A,
        json!({"kind": "skills", "intent": "hut walker", "capabilities":
            ["mc.goto", "mc.place", "mc.craft"], "k": 8}),
    );
    let by_id: BTreeMap<String, Value> = reply["value"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap().to_owned(), s.clone()))
        .collect();
    assert_eq!(by_id.len(), 4);
    for s in std::iter::once(&installed).chain(&data) {
        assert_eq!(by_id[&s.id], serde_json::to_value(s).unwrap());
    }
    assert_eq!(by_id["installed-walker"]["managed_code_sha256"], digest);
}

/// A host standing in for an unreachable remote query path: every effect fails.
#[derive(Default)]
struct Unavailable {
    attempts: usize,
}
impl Host for Unavailable {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        self.attempts += 1;
        -1
    }
    fn read_file(&mut self, _: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.attempts += 1;
        Err(HostError::PermissionDenied)
    }
    fn read_file_range(&mut self, _: &str, _: u64, _: usize) -> Result<Option<Vec<u8>>, HostError> {
        self.attempts += 1;
        Err(HostError::PermissionDenied)
    }
    fn write_file(&mut self, _: &str, _: &[u8]) -> Result<(), HostError> {
        self.attempts += 1;
        Err(HostError::PermissionDenied)
    }
}

#[test]
fn local_cached_reads_stay_synchronous_when_remote_query_is_unavailable() {
    let memory = world_a();
    let mut cache = LocalCache::new(A.into()).unwrap();
    // Before hydration a read is an immediate safe miss, not a blocking fetch.
    assert_eq!(cache.occupancy(p(2, 1, 0), 2), None);
    cache.install(&memory.encode().unwrap()).unwrap();
    drop(memory);

    // The remote path fails on every attempt; the guest wake is refused.
    let mut remote = Unavailable::default();
    let wake: Event = serde_json::from_value(json!({"source": "runtime", "seq": 0,
        "logical_time": 0, "kind": "runtime.inbox", "payload": {"index": 0, "id": "0".repeat(32)},
        "correlation_id": "0".repeat(32)}))
    .unwrap();
    assert!(guest::wake(&mut Context::new(&mut remote, 0, 0, 0), &[wake]).is_err());
    assert!(remote.attempts > 0);
    let attempts = remote.attempts;

    // Cache reads are plain synchronous calls: they return values immediately, repeat
    // identically, and never touch the unavailable host.
    let start = std::time::Instant::now();
    for _ in 0..2 {
        assert_eq!(
            cache.occupancy(p(2, 1, 0), 2),
            Some(Occupancy::Structure("hut".into()))
        );
        assert_eq!(cache.occupancy(p(2, 0, 0), 2), Some(Occupancy::Ground));
        assert_eq!(cache.occupancy(p(10, 5, 0), 2), Some(Occupancy::Occupied));
        assert_eq!(cache.occupancy(p(99, 0, 0), 2), Some(Occupancy::Unknown));
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(remote.attempts, attempts);
    // A caller whose committed watermark moved on gets a bounded miss, never a hop.
    assert_eq!(cache.occupancy(p(2, 1, 0), 3), None);
    assert_eq!(remote.attempts, attempts);
    // A failed refresh fails closed and later reads miss immediately.
    assert!(cache.install(b"not a snapshot").is_err());
    assert_eq!(cache.occupancy(p(2, 1, 0), 2), None);
}
