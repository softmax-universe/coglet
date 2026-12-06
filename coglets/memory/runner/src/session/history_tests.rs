//! Grammar-only controls, not authority, native execution or receipt proof.
use super::*;

fn plan(remember: bool, base: u64) -> QueryPlan {
    let writes = vec![LocalWriteInput {
        id: "e6".repeat(16),
        record: IndexedRecord {
            id: "note".into(),
            text: "blue moon".into(),
            revision: 1,
            provenance: coglet_memory::index::Provenance {
                origin: Origin::Local,
                source_id: "source".into(),
                source_generation: 1,
                owner_principal: "owner".into(),
                scope: "scope".into(),
            },
        },
        expected_revision: None,
    }];
    let id = "e5".repeat(16);
    let commands = if remember {
        let w = &writes[0];
        vec![(
            w.id.clone(),
            json!({"version":1,"command":{"op":"write","record":w.record,"expected_revision":w.expected_revision}}),
        )]
    } else {
        command_batch(&writes, &id, "blue moon", 8).unwrap().0
    };
    // Prefix bytes are retained history, not reconstructed by this grammar.
    let mut bytes = b"retained-prefix\n".repeat(base as usize);
    bytes.extend(inbox_rows("target", &commands, base).unwrap());
    QueryPlan {
        setup: json!({"manifest":{"id":"target"},"initial_files":{"/data/inbox.jsonl":hex::encode(bytes)},"initial_inbox_wakes":(base..base+commands.len() as u64).collect::<Vec<_>>()}),
        intent: Intent {
            id,
            command_digest: "digest".into(),
            corpus_revision: "corpus".into(),
            deadline_unix_s: 99,
            purpose: Purpose::Query,
        },
        records: vec![],
        writes,
        actor_generations: Some(vec![1]),
        dependencies: vec![],
        wasm: vec![],
        index: Index::build(1, vec![]).unwrap(),
        epoch: base,
        parent: None,
        inbox_base: base,
    }
}
fn rows(p: &QueryPlan) -> Vec<u8> {
    hex::decode(
        p.setup["initial_files"]["/data/inbox.jsonl"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}
fn set_rows(p: &mut QueryPlan, bytes: Vec<u8>) {
    p.setup["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(bytes));
}
#[test]
fn history_batch_counts_exact_write_only_and_query_batches_without_rewriting() {
    for base in [0, 1, 7] {
        for remember in [true, false] {
            let p = plan(remember, base);
            let before = p.atomic_command().unwrap();
            assert_eq!(
                history_command_count(&p).unwrap(),
                if remember { 1 } else { 2 }
            );
            assert_eq!(p.atomic_command().unwrap(), before);
            assert_eq!(
                request_from_plan(&p).is_err(),
                remember,
                "no synthetic query"
            );
        }
    }
}
#[test]
fn history_batch_refuses_missing_extra_noncanonical_and_mismatched_rows() {
    for remember in [true, false] {
        for mode in [
            "missing",
            "extra",
            "wrong-text",
            "wrong-write-id",
            "wrong-target",
            "wrong-index",
            "unknown-field",
            "missing-prefix",
            "wrong-base",
            "missing-generation",
            "zero-generation",
            "extra-generation",
            "noncanonical",
            "missing-final-newline",
            "missing-wake",
            "extra-wake",
            "wrong-wake",
        ] {
            let mut p = plan(remember, 1);
            let bytes = rows(&p);
            let first_end = bytes.iter().position(|b| *b == b'\n').unwrap() + 1;
            let mut suffix: Vec<Value> = bytes[first_end..]
                .split(|b| *b == b'\n')
                .filter(|r| !r.is_empty())
                .map(|r| serde_json::from_slice(r).unwrap())
                .collect();
            match mode {
                "missing" => {
                    suffix.pop();
                }
                "extra" => suffix.push(suffix[0].clone()),
                "wrong-text" => {
                    suffix[0]["event"]["payload"]["command"]["record"]["text"] = json!("changed")
                }
                "wrong-write-id" => suffix[0]["id"] = json!("other"),
                "wrong-target" => suffix[0]["sender"] = json!("other"),
                "wrong-index" => suffix[0]["index"] = json!(0),
                "unknown-field" => suffix[0]["extra"] = json!(true),
                "wrong-base" => p.inbox_base = 0,
                "missing-generation" => p.actor_generations = None,
                "zero-generation" => p.actor_generations = Some(vec![0]),
                "extra-generation" => p.actor_generations = Some(vec![1, 1]),
                "missing-wake" => {
                    p.setup["initial_inbox_wakes"].as_array_mut().unwrap().pop();
                }
                "extra-wake" => p.setup["initial_inbox_wakes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(9)),
                "wrong-wake" => p.setup["initial_inbox_wakes"][0] = json!(0),
                _ => (),
            }
            let mut changed = if mode == "missing-prefix" {
                vec![]
            } else {
                bytes[..first_end].to_vec()
            };
            for row in suffix {
                changed.extend(serde_json::to_vec(&row).unwrap());
                changed.push(b'\n');
            }
            if mode == "noncanonical" {
                changed.push(b'\n');
            }
            if mode == "missing-final-newline" {
                changed.pop();
            }
            set_rows(&mut p, changed);
            assert!(
                history_command_count(&p).is_err(),
                "remember={remember}: {mode}"
            );
        }
    }
}
