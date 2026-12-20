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
    let adopted: Vec<_> = journal.rows(1).map(|(h, s)| s.restore(&h)).collect();
    assert_eq!(adopted, records[1..]);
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
    let retained: usize = (journal.snapshots.iter())
        .map(|snapshots| snapshots.unshared_bytes(&mut seen))
        .sum();
    // One copy of the code, plus each distinct version of the changed file.
    assert_eq!(
        retained,
        code.len() + (0..=steps / 2).sum::<u64>() as usize * 2
    );
    // A step that wrote nothing shares its whole output tree with its input,
    // and every step shares its input tree with the preceding output.
    let trees = |index: usize| journal.snapshots[index].0.clone().map(Option::unwrap);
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
