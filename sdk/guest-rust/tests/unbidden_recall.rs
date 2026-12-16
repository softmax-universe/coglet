use coglet_guest_rust::unbidden_recall::*;
#[allow(dead_code)]
#[path = "../examples/unbidden_recall.rs"]
mod example;
#[allow(dead_code)]
#[path = "../../memory/src/recall.rs"]
mod reference;

#[test]
fn current_memory_reference_fixed_vectors() {
    use reference::{Config, Kind, NewMemory, Query, Store};
    for seed in [0, 7, u64::MAX] {
        let mut memory = Store::new(Config {
            cooldown_ms: 100,
            ..Config::default()
        })
        .unwrap();
        for (id, text, tags, weight) in [
            ("z", "RED bridge bridge", vec![], 1000),
            ("a", "red bridge", vec!["route".into()], 500),
            ("b", "unrelated", vec!["route".into()], 1000),
        ] {
            memory
                .remember(&NewMemory {
                    id: id.into(),
                    text: text.into(),
                    tags,
                    kind: Kind::Episode,
                    weight_permille: weight,
                    writer: "reader".into(),
                    witnesses: vec![],
                    pinned: false,
                    now_ms: 0,
                })
                .unwrap();
        }
        let mut state = State::default();
        for now in [0, 1, 100, 101, reference::DAY_MS * 10] {
            let records: Vec<_> = ["z", "a", "b"]
                .iter()
                .map(|id| {
                    let m = memory.get(id).unwrap();
                    Record {
                        id: m.id.as_str(),
                        text: m.text.as_str(),
                        tags: if *id == "z" { &[] } else { &["route"] },
                        weight_permille: m.weight_permille,
                        chance_ppm: memory.chance_ppm(id, now).unwrap() as u32,
                    }
                })
                .collect();
            let out = select(
                Perception {
                    text: "red bridge",
                    tags: &["route"],
                    seed,
                    now_ms: now,
                    cooldown_ms: 100,
                },
                &records,
                &state,
            )
            .unwrap();
            let got = out
                .hit
                .map(|h| (h.id.to_string(), h.text.to_string(), h.score));
            state = out.next_state;
            let expected = memory
                .unbidden(
                    &Query {
                        reader: "reader".into(),
                        text: "red bridge".into(),
                        tags: vec!["route".into()],
                        embedding: None,
                        seed,
                        limit: 1,
                    },
                    now,
                )
                .unwrap();
            assert_eq!(
                got,
                expected.map(|h| (h.id, h.text, h.score)),
                "seed={seed}, now={now}"
            );
        }
    }
}

fn record<'a>(id: &'a str, text: &'a str) -> Record<'a> {
    Record {
        id,
        text,
        tags: &[],
        weight_permille: 1000,
        chance_ppm: PPM,
    }
}
fn perception(text: &str, now_ms: u64) -> Perception<'_> {
    Perception {
        text,
        tags: &[],
        seed: 7,
        now_ms,
        cooldown_ms: 100,
    }
}

#[test]
fn no_relevance_and_exact_threshold() {
    let records = [record("a", "RED red bridge!")];
    let state = State::default();
    for text in ["nothing", "red", "réd"] {
        let out = select(perception(text, 10), &records, &state).unwrap();
        assert_eq!(out.hit, None);
        assert_eq!(out.next_state.clock_ms, 10);
        assert!(out.next_state.entries.is_empty());
    }
    let out = select(perception("RED bridge bridge", 10), &records, &state).unwrap();
    assert_eq!(
        out.hit,
        Some(Hit {
            id: "a",
            text: "RED red bridge!",
            score: 2000
        })
    );
    assert_eq!(state, State::default());
}

#[test]
fn cooldown_equality_another_record_and_clock_regression() {
    let records = [record("a", "red bridge"), record("b", "red bridge")];
    let first = select(perception("red bridge", 10), &records, &State::default()).unwrap();
    assert_eq!(first.hit.unwrap().id, "a");
    let second = select(perception("red bridge", 11), &records, &first.next_state).unwrap();
    assert_eq!(second.hit.unwrap().id, "b");
    assert_eq!(
        select(perception("red bridge", 109), &records, &second.next_state)
            .unwrap()
            .hit,
        None
    );
    assert_eq!(
        select(perception("red bridge", 110), &records, &second.next_state)
            .unwrap()
            .hit
            .unwrap()
            .id,
        "a"
    );
    let saved = second.next_state.clone();
    assert_eq!(
        select(perception("red bridge", 10), &records, &saved),
        Err(Error::ClockRegressed)
    );
    assert_eq!(saved, second.next_state);
    let mut zero = perception("red bridge", 11);
    zero.cooldown_ms = 0;
    assert!(select(zero, &records, &saved).unwrap().hit.is_some());
}

#[test]
fn fixed_reference_vectors_seed_draw_weight_tags_and_id_ties() {
    // sdk/memory::recall reference: lexical 1000, tag 2000, weight / 1000;
    // seed LE + ID FNV-1a % 1_000_000. Fixed independent draws for a: seed0
    // 678636, seed7 563801. Not random tie-breaking: equal scores sort by ID.
    let mut a = record("a", "red bridge");
    a.chance_ppm = 600_000;
    let mut p = perception("red bridge", 0);
    p.seed = 7;
    assert!(select(p, &[a], &State::default()).unwrap().hit.is_some());
    p.seed = 0;
    assert!(select(p, &[a], &State::default()).unwrap().hit.is_none());
    a.chance_ppm = 678_636;
    p.seed = 0;
    assert!(select(p, &[a], &State::default()).unwrap().hit.is_none()); // strict <
    a.chance_ppm += 1;
    assert!(select(p, &[a], &State::default()).unwrap().hit.is_some());
    let mut tagged = record("z", "unrelated");
    tagged.tags = &["ROUTE"];
    tagged.weight_permille = 500;
    p.tags = &["route"];
    assert!(
        select(p, &[tagged], &State::default())
            .unwrap()
            .hit
            .is_none()
    );
    tagged.weight_permille = 1000;
    assert_eq!(
        select(p, &[tagged], &State::default())
            .unwrap()
            .hit
            .unwrap()
            .score,
        2000
    );
    let records = [record("z", "red bridge"), record("a", "red bridge")];
    p.tags = &[];
    let first = select(p, &records, &State::default()).unwrap();
    let reverse = [records[1], records[0]];
    assert_eq!(first, select(p, &reverse, &State::default()).unwrap());
    assert_eq!(first.hit.unwrap().id, "a");
}

#[test]
fn offline_replay_text_immutability_and_explicit_planning_usage() {
    let text = String::from("{owner} said \"RED bridge\": 🦀 do not render");
    let records = [record("a", &text)];
    let before = text.clone();
    let replay = || {
        let mut state = State::default();
        let mut hits = Vec::new();
        for now in [0, 1, 100, 101, 200] {
            let result = select(perception("red bridge", now), &records, &state).unwrap();
            hits.push(result.hit);
            state = result.next_state;
        }
        (hits, state)
    };
    let (hits, state) = replay();
    assert_eq!((hits.clone(), state), replay());
    assert_eq!(hits.iter().filter(|h| h.is_some()).count(), 3);
    assert_eq!(hits[0].unwrap().text, before);
    assert_eq!(text, before);
    let (plan, retained) = example::planning_context(&State::default(), 10).unwrap();
    assert!(plan.contains("bridge closed: use the east crossing"));
    let (suppressed, _) = example::planning_context(&retained, 11).unwrap();
    assert!(!suppressed.contains("east crossing"));
    assert_eq!(
        example::planning_context(&State::default(), 10).unwrap().0,
        plan
    );
}

#[test]
fn maximum_scalar_bounds_and_over_refuse_atomically() {
    let text = "x".repeat(MAX_TEXT_BYTES);
    let id = "i".repeat(MAX_ID_BYTES);
    let query = "x".repeat(MAX_QUERY_BYTES);
    let tag = "t".repeat(MAX_TAG_BYTES);
    let tags = vec![tag.as_str(); MAX_TAGS];
    let mut r = record(&id, &text);
    r.tags = &tags;
    r.weight_permille = 100_000;
    let mut p = perception(&query, u64::MAX);
    p.cooldown_ms = u64::MAX;
    p.tags = &tags;
    let state = State::default();
    assert!(select(p, &[r], &state).is_ok());
    let large_text = format!("{text}x");
    assert!(select(p, &[record(&id, &large_text)], &state).is_err());
    let large_id = format!("{id}x");
    assert!(select(p, &[record(&large_id, &text)], &state).is_err());
    let large_query = format!("{query}x");
    assert!(select(perception(&large_query, 0), &[r], &state).is_err());
    let large_tag = format!("{tag}x");
    let large_tags = [large_tag.as_str()];
    r.tags = &large_tags;
    assert!(select(p, &[r], &state).is_err());
    r.tags = &[];
    r.chance_ppm = PPM + 1;
    assert!(select(p, &[r], &state).is_err());
    r.chance_ppm = PPM;
    r.weight_permille = 100_001;
    assert!(select(p, &[r], &state).is_err());
    assert_eq!(state, State::default());
}

#[test]
fn record_count_work_input_and_snapshot_limits() {
    let ids: Vec<_> = (0..MAX_RECORDS)
        .map(|i| format!("{i:03}{}", "x".repeat(MAX_ID_BYTES - 3)))
        .collect();
    let records: Vec<_> = ids.iter().map(|id| record(id, "red bridge")).collect();
    let state = State {
        clock_ms: 0,
        entries: ids
            .iter()
            .map(|id| Cooldown {
                id: id.clone(),
                last_unbidden_ms: 0,
            })
            .collect(),
    };
    assert_eq!(
        12 + state.entries.iter().map(|e| 12 + e.id.len()).sum::<usize>(),
        MAX_SNAPSHOT_BYTES
    );
    assert!(
        select(perception("red bridge", 100), &records, &state)
            .unwrap()
            .hit
            .is_some()
    );
    let mut over = records.clone();
    over.push(record("extra", "red bridge"));
    assert!(select(perception("red bridge", 100), &over, &state).is_err());
    assert_eq!(
        select(
            perception("red bridge", 100),
            &[record("new", "red bridge")],
            &state
        ),
        Err(Error::Limit("next snapshot"))
    );
    let mut state_over = state.clone();
    state_over.entries.push(Cooldown {
        id: "z".into(),
        last_unbidden_ms: 0,
    });
    assert!(select(perception("red bridge", 100), &records, &state_over).is_err());
    let query = "x".repeat(MAX_QUERY_BYTES);
    assert_eq!(
        select(perception(&query, 100), &records, &state),
        Err(Error::Limit("input, work or snapshot"))
    );
    let text = "x".repeat(MAX_TEXT_BYTES);
    let tag = "t".repeat(MAX_TAG_BYTES);
    let tags = [tag.as_str(); MAX_TAGS];
    let huge: Vec<_> = ids
        .iter()
        .map(|id| Record {
            tags: &tags,
            ..record(id, &text)
        })
        .collect();
    // Maximum legal components together remain finite; input/work budget checked
    // independently of whether the first candidate would have been a hit.
    assert!(select(perception(&query, 100), &huge, &state).is_err());
    assert_eq!(state.clock_ms, 0);
}

#[test]
fn exact_aggregate_input_work_and_output_ceilings() {
    let ids: Vec<_> = (0..MAX_RECORDS).map(|i| format!("{i:03}")).collect();
    let text = "x".repeat(2045);
    let mut records: Vec<_> = ids.iter().map(|id| record(id, &text)).collect();
    assert_eq!(
        records
            .iter()
            .map(|r| r.id.len() + r.text.len())
            .sum::<usize>(),
        MAX_INPUT_BYTES
    );
    assert!(select(perception("", 0), &records, &State::default()).is_ok());
    let larger = "x".repeat(2046);
    records[0].text = &larger;
    assert!(select(perception("", 0), &records, &State::default()).is_err());

    let query = "x".repeat(3900);
    let long = "x".repeat(70);
    let longer = "x".repeat(71);
    let mut records: Vec<_> = ids.iter().map(|id| record(id, "xxxxxx")).collect();
    records[0].text = &long;
    assert_eq!(
        2 * (records.len() * query.len() + records.iter().map(|r| r.text.len()).sum::<usize>()),
        MAX_WORK
    );
    assert!(select(perception(&query, 0), &records, &State::default()).is_ok());
    records[0].text = &longer;
    assert!(select(perception(&query, 0), &records, &State::default()).is_err());

    let id = "i".repeat(MAX_ID_BYTES);
    let text = "x".repeat(MAX_TEXT_BYTES);
    let mut r = record(&id, &text);
    r.tags = &["route"];
    let mut p = perception("", 0);
    p.tags = &["route"];
    let records = [r];
    let out = select(p, &records, &State::default()).unwrap();
    let hit = out.hit.unwrap();
    assert_eq!(hit.id.len() + hit.text.len() + 8, MAX_OUTPUT_BYTES);
}

#[test]
fn malformed_irrelevant_tail_duplicate_and_snapshot_refusal_are_atomic() {
    let state = State::default();
    let good = record("a", "red bridge");
    let mut bad = record("b", "irrelevant");
    bad.tags = &["a b c d e f g h i"];
    assert_eq!(
        select(perception("red bridge", 0), &[good, bad], &state),
        Err(Error::Limit("tag terms"))
    );
    assert_eq!(
        select(perception("red bridge", 0), &[good, good], &state),
        Err(Error::DuplicateId)
    );
    let malformed = State {
        clock_ms: 10,
        entries: vec![Cooldown {
            id: "a".into(),
            last_unbidden_ms: 11,
        }],
    };
    assert_eq!(
        select(perception("red bridge", 12), &[good], &malformed),
        Err(Error::Invalid("cooldown"))
    );
    let duplicate = State {
        clock_ms: 10,
        entries: vec![
            Cooldown {
                id: "a".into(),
                last_unbidden_ms: 0
            };
            2
        ],
    };
    assert_eq!(
        select(perception("red bridge", 12), &[good], &duplicate),
        Err(Error::DuplicateId)
    );
    assert_eq!(state, State::default());
}
