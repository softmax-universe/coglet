// Profile coverage is kept in the named acceptance target via a child module.
use super::*;

#[test]
fn database_archive_requires_exact_blob_and_keeps_original_json_projection() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["version"] = json!("1.1");
    setup["manifest"]["database"] =
        json!({"schema_min":1,"schema_max":1,"catalog_hash":"aa".repeat(32)});
    setup["initial_db_revision"] = json!(3);
    let mut live = Runtime::from_fixture(&setup).unwrap();
    live.step(
        &setup["inputs"],
        &mut MockEngine::new(setup["guest_script"].clone()),
    )
    .unwrap();
    let mut record = live.records()[0].clone();
    record["version"] = json!("1.1");
    record["db_before"] = json!(3);
    record["db_after"] = json!(3);
    record["db_schema_version"] = json!(1);
    record["db_catalog_hash"] = json!("aa".repeat(32));
    record.as_object_mut().unwrap().remove("record_hash");
    record["record_hash"] = json!(coglet_runtime::digest(
        &coglet_runtime::cbor(&record).unwrap()
    ));
    let raw = coglet_runtime::cbor(&record).unwrap();
    let mut trace = Runtime::from_fixture(&setup)
        .unwrap()
        .export_trace(&setup["inputs"]["trace_id"])
        .unwrap();
    trace["records"] = json!([record.clone()]);
    trace["blobs"][coglet_runtime::digest(&raw)] = json!(hex::encode(&raw));
    let bytes = serde_json::to_vec_pretty(&trace).unwrap();
    assert!(Runtime::import_trace(&trace).is_ok());
    let result = jq::records(&bytes, Query::default(), limits(&bytes, 1)).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(serde_json::from_slice::<Value>(result[0]).unwrap(), record);
    trace["blobs"]
        .as_object_mut()
        .unwrap()
        .remove(&coglet_runtime::digest(&raw));
    let bytes = serde_json::to_vec(&trace).unwrap();
    assert!(matches!(
        jq::count(&bytes, Query::default(), limits(&bytes, 1)),
        Err(Error::InvalidArchive(_))
    ));
}

#[test]
fn frozen_archive_corpus_keeps_boundary_order_and_import_refusals() {
    let mut boundaries = 0;
    let mut accepted = 0;
    let mut rejected = 0;
    for text in [
        include_str!("../../../../conformance/abi/boundary-receipts.json"),
        include_str!("../../../../conformance/abi/provenance.json"),
        include_str!("../../../../conformance/abi/heard-archive.json"),
    ] {
        let cases: Value = serde_json::from_str(text).unwrap();
        for case in cases.as_array().unwrap() {
            let trace = &case["steps"][0]["send"]["trace"];
            let bytes = serde_json::to_vec_pretty(trace).unwrap();
            let lim = limits(&bytes, 1000);
            if Runtime::import_trace(trace).is_err() {
                rejected += 1;
                assert!(
                    matches!(
                        jq::count(&bytes, Query::default(), lim),
                        Err(Error::InvalidArchive(_))
                    ),
                    "{}",
                    case["name"]
                );
                continue;
            }
            accepted += 1;
            let records = trace["records"].as_array().unwrap();
            let actual = jq::records(&bytes, Query::default(), lim).unwrap();
            assert_eq!(actual.len(), records.len());
            for (raw, expected) in actual.iter().zip(records) {
                assert_eq!(serde_json::from_slice::<Value>(raw).unwrap(), *expected);
            }
            boundaries += records.iter().filter(|r| r.get("step").is_none()).count();
            let steps_only = Query {
                step_range: Some((0, u64::MAX)),
                ..Query::default()
            };
            assert_eq!(
                jq::count(&bytes, steps_only, lim).unwrap(),
                records.iter().filter(|r| r.get("step").is_some()).count()
            );
        }
    }
    assert!(
        accepted > 0 && rejected > 0,
        "accepted={accepted} rejected={rejected} boundaries={boundaries}"
    );
}
