use super::*;
use serde_json::json;

fn step(n: u64, input: Value, output: Value) -> Value {
    json!({"step":n,"status":"committed","events":[{"seq":n}],
        "input_files":input,"output_files":output,"record_hash":format!("{n:064x}")})
}

#[test]
fn split_records_restore_to_the_exact_value_and_bytes() {
    let code = "ab".repeat(4096);
    let records = [
        step(
            0,
            json!({"/code/a":code,"/data/x":"00"}),
            json!({"/code/a":code,"/data/x":"01"}),
        ),
        step(
            1,
            json!({"/code/a":code,"/data/x":"01"}),
            json!({"/code/a":code}),
        ),
        // A boundary record has one snapshot; other shapes stay in the head.
        json!({"boundary":[{"path":"/data/y"}],"output_files":{"/code/a":code,"/data/y":""}}),
        json!({"input_files":["not","a","tree"],"output_files":null}),
        json!({"step":4,"input_files":{},"output_files":{"/data/n":7,"/data/o":{"k":[1]}}}),
        json!("not a record"),
    ];
    let mut journal = Journal::default();
    for record in &records {
        journal.push(record.clone());
    }
    assert_eq!(journal.whole(), records);
    assert_eq!(journal.len(), records.len());
    for (index, record) in records.iter().enumerate() {
        let rebuilt = journal.record(index).unwrap();
        assert_eq!(&rebuilt, record);
        assert_eq!(
            serde_json::to_vec(&rebuilt).unwrap(),
            serde_json::to_vec(record).unwrap()
        );
        assert_eq!(crate::cbor(&rebuilt).unwrap(), crate::cbor(record).unwrap());
    }
    assert!(journal.record(records.len()).is_none());
    // Heads keep every other field and only drop snapshot objects.
    assert_eq!(journal.heads()[0]["events"], records[0]["events"]);
    assert!(journal.heads()[0].get("input_files").is_none());
    assert!(journal.heads()[0].get("output_files").is_none());
    assert_eq!(journal.heads()[3], records[3]);
    assert_eq!(journal.heads()[5], records[5]);
    let tail = journal.rows.tail(1);
    let adopted: Vec<_> = (0..tail.len()).map(|i| tail.record(i).unwrap()).collect();
    assert_eq!(adopted, records[1..]);
}

#[cfg(unix)]
#[test]
fn spilled_records_read_back_exactly_and_only_the_newest_stays() {
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal::beside(&dir.path().join("state.wal"));
    let code = "ab".repeat(4096);
    let records = [
        step(
            0,
            json!({"/a":code,"/n":7}),
            json!({"/a":code,"/n":{"k":[1]}}),
        ),
        json!({"boundary":[],"output_files":{"/a":code}}),
        json!("not a record"),
        step(3, json!({}), json!({"/a":""})),
    ];
    for record in &records {
        journal.push(record.clone());
    }
    assert!((0..3).all(|index| journal.rows.resident(index).is_none()));
    assert!(journal.rows.resident(3).is_some());
    assert_eq!(journal.whole(), records);
    assert_eq!(journal.heads()[0]["events"], records[0]["events"]);
    assert!(journal.heads()[0].get("input_files").is_none());
    // The scratch file has no name, so nothing is left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn unchanged_files_and_trees_are_stored_once_across_records() {
    let code = "ab".repeat(1024 * 1024);
    let mut journal = Journal::default();
    let mut data = String::new();
    let steps = 16;
    for n in 0..steps {
        let input = json!({"/code/bin/step.wasm":code,"/data/log":data});
        if n % 2 == 0 {
            data.push_str("00");
        }
        let output = json!({"/code/bin/step.wasm":code,"/data/log":data});
        journal.push(step(n, input, output));
    }
    let mut seen = Vec::new();
    let retained = journal.rows.unshared_bytes(&mut seen);
    // One copy of the code, plus each distinct version of the changed file.
    assert_eq!(
        retained,
        code.len() + (0..=steps / 2).sum::<u64>() as usize * 2
    );
    // A step that wrote nothing shares its whole output tree with its input,
    // and every step shares its input tree with the preceding output.
    let trees = |index: usize| {
        let snapshots = journal.rows.resident(index).unwrap();
        snapshots.0.clone().map(Option::unwrap)
    };
    assert!(Arc::ptr_eq(&trees(1)[0], &trees(1)[1]));
    assert!(!Arc::ptr_eq(&trees(2)[0], &trees(2)[1]));
    for index in 1..steps as usize {
        assert!(Arc::ptr_eq(&trees(index - 1)[1], &trees(index)[0]));
    }
}

#[test]
fn whole_slice_is_rebuilt_on_demand_and_dropped_by_append_or_clone() {
    let mut journal = Journal::default();
    journal.push(step(0, json!({"/a":"00"}), json!({"/a":"01"})));
    assert!(!journal.is_whole());
    assert_eq!(journal.whole().len(), 1);
    assert!(journal.is_whole());
    assert!(!journal.clone().is_whole());
    journal.push(step(1, json!({"/a":"01"}), json!({"/a":"01"})));
    assert!(!journal.is_whole());
    assert_eq!(journal.whole()[1]["output_files"]["/a"], "01");
    journal.release();
    assert!(!journal.is_whole());
}

/// What services ask on their step and request paths comes from memory, and a
/// scan of whole records reads an unchanged file once.
#[cfg(unix)]
#[test]
fn summaries_and_scans_read_back_only_what_they_need() {
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal::beside(&dir.path().join("state.wal"));
    let code = "ab".repeat(4096);
    let count = 8;
    for n in 0..count {
        let tree = json!({"/code":code});
        let mut record = step(n, tree.clone(), tree);
        record["trace_id"] = json!("t");
        record["actions"] = if n == 2 {
            json!([{"id":"a"}])
        } else {
            json!([])
        };
        journal.push(record);
    }
    let reads = |journal: &Journal| journal.rows.spill().unwrap().reads();
    assert_eq!(reads(&journal), 0);
    assert_eq!(*journal.origins, [json!({"trace_id":"t"})]);
    assert_eq!(journal.meta.iter().filter(|m| m.acted).count(), 1);
    assert_eq!(
        journal.rows.records(0..count as usize).count(),
        count as usize
    );
    // A head and an index for each written row, and the one file they share.
    assert_eq!(reads(&journal), 2 * (count - 1) + 1);
}
