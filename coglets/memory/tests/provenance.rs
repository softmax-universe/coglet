use coglet_memory_guest::coworld::{Error, Memory, Write, safety::*, world::*};
use serde_json::{Value, json};
fn point(x: i32) -> Point {
    Point { x, y: 0, z: 0 }
}
fn bounds(a: i32, b: i32) -> Bounds {
    Bounds {
        min: point(a),
        max: point(b),
    }
}
fn region(owner: &str, a: i32, b: i32) -> OwnedRegion {
    OwnedRegion {
        owner: owner.into(),
        bounds: bounds(a, b),
        materials: vec![Item {
            item: "stone".into(),
            count: 1,
        }],
    }
}
fn write(m: &mut Memory, w: Write) {
    m.write("arena", m.revision(), w).unwrap();
}
fn record(m: &mut Memory, regions: Vec<OwnedRegion>) {
    write(m, Write::RecordOwnership { regions });
}
fn summary(m: &Memory) -> Value {
    m.owner_summary(&bounds(i32::MIN, i32::MAX)).unwrap()
}
fn voxel(x: i32) -> Voxel {
    Voxel {
        at: point(x),
        block: Some("stone".into()),
    }
}
fn build(scope: &str, voxels: Vec<Voxel>) -> Write {
    Write::ScopedWorld {
        scope_id: scope.into(),
        voxels,
    }
}
#[test]
fn coalesces_bridges_overlap_gap_and_owner_deterministically() {
    let deltas = vec![
        region("player", 0, 1),
        region("player", 5, 6),
        region("player", 3, 3),
        region("other", 0, 6),
        region("player", 10, 11),
    ];
    let mut a = Memory::new("arena".into()).unwrap();
    let mut b = a.clone();
    record(&mut a, deltas.clone());
    record(&mut b, deltas.into_iter().rev().collect());
    assert_eq!(a.encode().unwrap(), b.encode().unwrap());
    let s = summary(&a);
    assert_eq!(s["regions"].as_array().unwrap().len(), 3);
    assert_eq!(s["regions"][1]["bounds"], json!(bounds(0, 6)));
    assert_eq!(s["regions"][1]["materials"][0]["count"], 3);
    record(
        &mut a,
        vec![
            region("player", i32::MIN, i32::MIN),
            region("player", i32::MAX, i32::MAX),
        ],
    );
    assert_eq!(summary(&a)["regions"].as_array().unwrap().len(), 5);
}
#[test]
fn top_k_materials_counts_ties_and_saturation() {
    let mut m = Memory::new("arena".into()).unwrap();
    let mut deltas = Vec::new();
    for i in 0..12 {
        let mut r = region("p", 0, 0);
        r.materials[0] = Item {
            item: format!("m{i:02}"),
            count: 1,
        };
        deltas.push(r);
    }
    // A late repeat must count before pruning this batch's merged top K.
    deltas.push(deltas[11].clone());
    record(&mut m, deltas);
    let s = summary(&m);
    let items = s["regions"][0]["materials"].as_array().unwrap();
    assert_eq!(items.len(), MAX_MATERIALS);
    assert_eq!(items[0], json!({"item":"m11","count":2}));
    assert_eq!(items[1]["item"], "m00");
    let mut r = region("p", 0, 0);
    r.materials[0] = Item {
        item: "m11".into(),
        count: u32::MAX,
    };
    record(&mut m, vec![r]);
    assert_eq!(summary(&m)["regions"][0]["materials"][0]["count"], u32::MAX);
}
#[test]
fn owner_summary_filters_bounds_and_is_small_and_advisory() {
    let mut m = Memory::new("arena".into()).unwrap();
    for batch in 0..2 {
        record(
            &mut m,
            (batch * 64..(batch + 1) * 64)
                .map(|i| region(&format!("owner{i:03}"), i * 10, i * 10 + 1))
                .collect(),
        );
    }
    let s = m.owner_summary(&bounds(10, 10)).unwrap();
    assert_eq!(s["regions"].as_array().unwrap().len(), 1);
    assert_eq!(s["regions"][0]["owner"], "owner001");
    assert!(
        m.owner_summary(&bounds(2, 9)).unwrap()["regions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let s = summary(&m);
    assert_eq!(s["advisory"], true);
    assert!(s["omitted"].as_u64().unwrap() > 0);
    assert!(serde_json::to_vec(&s).unwrap().len() < 4096);
    // Provenance does not refuse a different owner's ordinary world update.
    write(
        &mut m,
        Write::World {
            diff: WorldDiff {
                voxels: vec![voxel(10)],
                ..Default::default()
            },
        },
    );
    let before = m.encode().unwrap();
    assert_eq!(
        m.write(
            "arena",
            m.revision(),
            Write::RecordOwnership {
                regions: vec![region("new", 2000, 2000)]
            }
        ),
        Err(Error::Limit)
    );
    assert_eq!(m.encode().unwrap(), before);
}
#[test]
fn legacy_canonical_memory_decode_preserves_exact_bytes() {
    let bytes=br#"{"version":1,"coworld":"arena","revision":0,"world":{"voxels":[],"ground":null,"structures":[],"containers":[],"landmarks":[]},"skills":[]}"#;
    let mut m = Memory::decode(bytes, "arena").unwrap();
    assert_eq!(m.encode().unwrap(), bytes);
    record(&mut m, vec![region("p", 0, 0)]);
    write(&mut m, build("s", vec![voxel(0)]));
    let bytes = m.encode().unwrap();
    assert_eq!(
        Memory::decode(&bytes, "arena").unwrap().encode().unwrap(),
        bytes
    );
    assert!(
        Memory::decode(
            &serde_json::to_vec(&serde_json::from_slice::<Value>(&bytes).unwrap()).unwrap(),
            "arena"
        )
        .is_err()
    );
}
#[test]
fn undo_eviction_same_scope_first_image_and_unknown_vs_air() {
    let mut m = Memory::new("arena".into()).unwrap();
    write(
        &mut m,
        Write::World {
            diff: WorldDiff {
                voxels: vec![Voxel {
                    at: point(0),
                    block: None,
                }],
                ..Default::default()
            },
        },
    );
    write(&mut m, build("s0", vec![voxel(0), voxel(1)]));
    write(&mut m, build("s0", vec![voxel(1), voxel(2)]));
    assert_eq!(m.undo_snapshot("s0").unwrap().cells.len(), 3);
    write(
        &mut m,
        Write::Undo {
            scope_id: "s0".into(),
        },
    );
    assert_eq!(m.world().occupancy(point(0)), Occupancy::Air);
    assert_eq!(m.world().occupancy(point(1)), Occupancy::Unknown);
    for i in 0..9 {
        write(&mut m, build(&format!("s{i}"), vec![voxel(10 + i)]));
    }
    assert!(m.undo_snapshot("s0").is_err());
    for i in 1..9 {
        assert!(m.undo_snapshot(&format!("s{i}")).is_ok());
    }
    let round = Memory::decode(&m.encode().unwrap(), "arena").unwrap();
    assert_eq!(
        round.undo_snapshot("s8").unwrap(),
        m.undo_snapshot("s8").unwrap()
    );
}
#[test]
fn later_writers_invalidate_overlapping_undo_not_unrelated_scopes() {
    let mut m = Memory::new("arena".into()).unwrap();
    write(&mut m, build("a", vec![voxel(0)]));
    write(&mut m, build("b", vec![voxel(1)]));
    write(&mut m, build("c", vec![voxel(0)]));
    assert!(m.undo_snapshot("a").is_err());
    assert!(m.undo_snapshot("b").is_ok());
    write(
        &mut m,
        Write::World {
            diff: WorldDiff {
                voxels: vec![voxel(0)],
                ..Default::default()
            },
        },
    );
    assert!(m.undo_snapshot("c").is_err());
    assert!(m.undo_snapshot("b").is_ok());
}
#[test]
fn undo_cells_bytes_and_cumulative_scope_limits_are_atomic() {
    let mut m = Memory::new("arena".into()).unwrap();
    write(&mut m, build("s", (0..96).map(voxel).collect()));
    let before = m.encode().unwrap();
    assert_eq!(
        m.write("arena", m.revision(), build("s", vec![voxel(96)])),
        Err(Error::TooLargeForUndo)
    );
    assert_eq!(m.encode().unwrap(), before);
    assert_eq!(
        m.write(
            "arena",
            m.revision(),
            build("large", (0..97).map(voxel).collect())
        ),
        Err(Error::TooLargeForUndo)
    );
    let long: Vec<_> = (100..196)
        .map(|x| Voxel {
            at: point(x),
            block: Some("b".repeat(128)),
        })
        .collect();
    write(
        &mut m,
        Write::World {
            diff: WorldDiff {
                voxels: long,
                ..Default::default()
            },
        },
    );
    let before = m.encode().unwrap();
    assert_eq!(
        m.write(
            "arena",
            m.revision(),
            build("bytes", (100..196).map(voxel).collect())
        ),
        Err(Error::TooLargeForUndo)
    );
    assert_eq!(m.encode().unwrap(), before);
    assert!(
        serde_json::to_vec(m.undo_snapshot("s").unwrap())
            .unwrap()
            .len()
            <= MAX_UNDO_BYTES
    );
}
