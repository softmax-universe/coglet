use coglet_runtime::trace::journal_query::{self as jq, Error, Limits, Query};
use coglet_runtime::{MockEngine, Runtime};
use serde_json::{Value, json};

#[path = "journal_query/profiles.rs"]
mod profiles;
#[path = "journal_query/source.rs"]
mod source;

fn recording(steps: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
    recording_with_events(steps, |_, _| {})
}

fn recording_with_events(
    steps: u64,
    mut edit: impl FnMut(u64, &mut Value),
) -> (Vec<u8>, Vec<Vec<u8>>) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut send = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    send["manifest"]["subscriptions"] = json!(["sensor.tick", "sensor.other"]);
    let mut runtime = Runtime::from_fixture(&send).unwrap();
    let mut inputs = send["inputs"].clone();
    for step in 0..steps {
        inputs["step"] = json!(step);
        inputs["logical_time"] = json!(10 + step);
        inputs["events"][0]["seq"] = json!(step);
        inputs["events"][0]["logical_time"] = json!(10 + step);
        inputs["events"][0]["kind"] = json!(if step % 3 == 0 {
            "sensor.other"
        } else {
            "sensor.tick"
        });
        inputs["events"][0]["payload"] =
            json!({"text": if step % 7 == 0 { "needle.*[x] café \" \\ } ]" } else { "haystack" }});
        edit(step, &mut inputs);
        let result = runtime
            .step(&inputs, &mut MockEngine::new(send["guest_script"].clone()))
            .unwrap();
        inputs["previous"] = result["journal"]["record_hash"].clone();
    }
    let trace = runtime.export_trace(&inputs["trace_id"]).unwrap();
    // Deliberately noncanonical whitespace; retain independently assembled record tokens.
    let originals: Vec<Vec<u8>> = trace["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| serde_json::to_vec_pretty(r).unwrap())
        .collect();
    let mut header = trace.as_object().unwrap().clone();
    header.remove("records");
    let mut bytes = serde_json::to_vec(&header).unwrap();
    bytes.pop();
    bytes.extend_from_slice(b", \"records\" : [\n");
    for (i, record) in originals.iter().enumerate() {
        if i > 0 {
            bytes.extend_from_slice(b",\n");
        }
        bytes.extend_from_slice(record);
    }
    bytes.extend_from_slice(b"\n] } \n");
    (bytes, originals)
}

fn limits(bytes: &[u8], records: usize) -> Limits {
    Limits {
        scan_bytes: bytes.len(),
        scan_records: records,
        output_bytes: bytes.len(),
    }
}

#[test]
fn thousand_step_fetched_archive_has_independent_exact_ordered_matches_and_count() {
    let (bytes, originals) = recording(1000);
    let dir = tempfile::tempdir().unwrap();
    let mut store = coglet_runtime::trace::Store::open(
        dir.path().join("archive.sqlite"),
        coglet_runtime::trace::Limits::default(),
    )
    .unwrap();
    let id = store.ingest("authorized-run", 123, &bytes).unwrap();
    let fetched = store.fetch(&id).unwrap(); // caller authorizes export; query never fetches
    assert_eq!(fetched, bytes);
    let query = Query {
        step_range: Some((100, 899)),
        event_kind: Some("sensor.other"),
        literal: Some("needle.*[x] café"),
        ..Query::default()
    };
    // Oracle from fixture construction arithmetic, not the query or parsed predicates.
    let expected: Vec<&[u8]> = (100..=899)
        .filter(|s| s % 3 == 0 && s % 7 == 0)
        .map(|s| originals[s].as_slice())
        .collect();
    let result = jq::records(&fetched, query, limits(&fetched, 1000)).unwrap();
    assert_eq!(result, expected);
    assert_eq!(
        jq::count(&fetched, query, limits(&fetched, 1000)).unwrap(),
        expected.len()
    );
    for record in result {
        let start = record.as_ptr() as usize - fetched.as_ptr() as usize;
        assert_eq!(record, &fetched[start..start + record.len()]);
    }
    let all = jq::records(&fetched, Query::default(), limits(&fetched, 1000)).unwrap();
    assert_eq!(all, originals.iter().map(Vec::as_slice).collect::<Vec<_>>());
}

#[test]
fn inclusive_boundaries_zero_matches_and_literal_not_regex() {
    let (bytes, originals) = recording(3);
    let lim = limits(&bytes, 3);
    for s in [0, 2] {
        let q = Query {
            step_range: Some((s, s)),
            ..Query::default()
        };
        assert_eq!(
            jq::records(&bytes, q, lim).unwrap(),
            vec![originals[s as usize].as_slice()]
        );
    }
    for q in [
        Query {
            step_range: Some((3, u64::MAX)),
            ..Query::default()
        },
        Query {
            event_kind: Some("sensor"),
            ..Query::default()
        },
        Query {
            literal: Some("needle.+"),
            ..Query::default()
        },
    ] {
        assert!(jq::records(&bytes, q, lim).unwrap().is_empty());
        assert_eq!(jq::count(&bytes, q, lim).unwrap(), 0);
    }
    assert_eq!(
        jq::count(
            &bytes,
            Query {
                literal: Some(""),
                ..Query::default()
            },
            lim
        )
        .unwrap(),
        3
    );
    assert_eq!(
        jq::count(
            &bytes,
            Query {
                event_kind: Some("sensor.tick"),
                ..Query::default()
            },
            lim
        )
        .unwrap(),
        2
    );
}

#[test]
fn exact_limits_and_exhaustion_never_silently_truncate() {
    let (bytes, originals) = recording(2);
    let lim = limits(&bytes, 2);
    let all_bytes = originals.iter().map(Vec::len).sum();
    assert_eq!(
        jq::records(
            &bytes,
            Query::default(),
            Limits {
                output_bytes: all_bytes,
                ..lim
            }
        )
        .unwrap()
        .len(),
        2
    );
    assert_eq!(
        jq::records(
            &bytes,
            Query::default(),
            Limits {
                output_bytes: all_bytes - 1,
                ..lim
            }
        ),
        Err(Error::OutputByteLimit)
    );
    let no_match = Query {
        literal: Some("missing"),
        ..Query::default()
    };
    assert_eq!(
        jq::records(
            &bytes,
            no_match,
            Limits {
                scan_bytes: bytes.len() - 1,
                ..lim
            }
        ),
        Err(Error::ScanByteLimit)
    );
    assert_eq!(
        jq::count(
            &bytes,
            no_match,
            Limits {
                scan_records: 1,
                ..lim
            }
        ),
        Err(Error::ScanRecordLimit)
    );
    assert!(
        jq::records(
            &bytes,
            no_match,
            Limits {
                output_bytes: 0,
                ..lim
            }
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        jq::count(
            &bytes,
            no_match,
            Limits {
                output_bytes: 0,
                ..lim
            }
        ),
        Err(Error::OutputByteLimit)
    );
    assert_eq!(
        jq::count(
            &bytes,
            Query::default(),
            Limits {
                output_bytes: 1,
                ..lim
            }
        )
        .unwrap(),
        2
    );
    let reversed = Query {
        step_range: Some((2, 1)),
        ..Query::default()
    };
    assert_eq!(jq::count(&bytes, reversed, lim), Err(Error::InvalidBounds));
    for invalid in [
        Limits {
            scan_bytes: 0,
            ..lim
        },
        Limits {
            scan_records: 0,
            ..lim
        },
    ] {
        assert_eq!(
            jq::records(&bytes, Query::default(), invalid),
            Err(Error::InvalidBounds)
        );
    }
}

#[test]
fn malformed_and_corrupt_archives_are_rejected_even_without_matches() {
    let (bytes, _) = recording(1);
    let mut corrupt: Value = serde_json::from_slice(&bytes).unwrap();
    corrupt["final_hash"] = json!("00".repeat(32));
    let corrupt = serde_json::to_vec(&corrupt).unwrap();
    let mut duplicate = bytes.clone();
    let end = duplicate.iter().rposition(|b| *b == b'}').unwrap();
    duplicate.splice(end..end, b", \"recor\\u0064s\": []".iter().copied());
    for bad in [
        b"not json".to_vec(),
        b"{}".to_vec(),
        b"[]".to_vec(),
        bytes[..bytes.len() - 4].to_vec(),
        corrupt,
        duplicate,
    ] {
        let lim = Limits {
            scan_bytes: bad.len(),
            scan_records: 10,
            output_bytes: 100,
        };
        assert!(matches!(
            jq::records(
                &bad,
                Query {
                    literal: Some("missing"),
                    ..Query::default()
                },
                lim
            ),
            Err(Error::InvalidArchive(_))
        ));
    }
}

#[test]
fn empty_valid_archive_and_count_digit_ceiling() {
    let (bytes, _) = recording(0);
    assert!(
        jq::records(&bytes, Query::default(), limits(&bytes, 1))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        jq::count(&bytes, Query::default(), limits(&bytes, 1)).unwrap(),
        0
    );
    let (bytes, _) = recording(10);
    assert_eq!(
        jq::count(
            &bytes,
            Query::default(),
            Limits {
                output_bytes: 1,
                ..limits(&bytes, 10)
            }
        ),
        Err(Error::OutputByteLimit)
    );
    assert_eq!(
        jq::count(
            &bytes,
            Query::default(),
            Limits {
                output_bytes: 2,
                ..limits(&bytes, 10)
            }
        )
        .unwrap(),
        10
    );
}
