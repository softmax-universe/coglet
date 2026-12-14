use super::*;

fn source_a() -> String {
    format!("surface:{}", "ab".repeat(32))
}

fn source_b() -> String {
    format!("surface:{}", "cd".repeat(32))
}

// Step zero contains A/other and B/tick: neither is A/tick. Later steps
// alternate A/tick and B/tick; every payload mentions A, even when absent.
fn source_recording(steps: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
    recording_with_events(steps, |step, inputs| {
        let mut event = inputs["events"][0].clone();
        event["source"] = json!(if step % 2 == 0 {
            source_b()
        } else {
            source_a()
        });
        event["kind"] = json!("sensor.tick");
        event["payload"] = json!({"source": source_a(), "kind": "sensor.other"});
        inputs["events"] = if step == 0 {
            let mut other = event.clone();
            other["source"] = json!(source_a());
            other["kind"] = json!("sensor.other");
            json!([other, event])
        } else {
            json!([event])
        };
    })
}

fn assert_projection(bytes: &[u8], query: Query<'_>, expected: &[&[u8]], lim: Limits) {
    let actual = jq::records(bytes, query, lim).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(jq::count(bytes, query, lim).unwrap(), expected.len());
    for raw in actual {
        let offset = raw.as_ptr() as usize - bytes.as_ptr() as usize;
        assert_eq!(raw, &bytes[offset..offset + raw.len()]);
    }
}

#[test]
fn exact_envelope_source_not_payload_and_same_event_kind() {
    let (bytes, originals) = source_recording(6);
    let a = source_a();
    let lim = limits(&bytes, 6);
    let q = Query {
        event_source: Some(&a),
        ..Query::default()
    };
    assert_projection(
        &bytes,
        q,
        &[&originals[0], &originals[1], &originals[3], &originals[5]],
        lim,
    );
    let both = Query {
        event_kind: Some("sensor.tick"),
        ..q
    };
    assert_projection(
        &bytes,
        both,
        &[&originals[1], &originals[3], &originals[5]],
        lim,
    );
    // A and tick occur in distinct events at step zero; independent any()s
    // would incorrectly include this record.
    assert_projection(
        &bytes,
        Query {
            step_range: Some((0, 0)),
            ..both
        },
        &[],
        lim,
    );
    assert_projection(
        &bytes,
        Query {
            step_range: Some((2, 2)),
            ..q
        },
        &[],
        lim,
    );
    assert_projection(
        &bytes,
        Query {
            step_range: Some((2, 5)),
            literal: Some("sensor.tick"),
            ..both
        },
        &[&originals[3], &originals[5]],
        lim,
    );
    for source in ["", "surface:", &a[..a.len() - 1], &a.to_uppercase()] {
        assert_projection(
            &bytes,
            Query {
                event_source: Some(source),
                ..Query::default()
            },
            &[],
            lim,
        );
    }
    // Explicitly unrestricted source and default queries retain original tokens.
    assert_projection(
        &bytes,
        Query::default(),
        &originals.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        lim,
    );
    assert_projection(
        &bytes,
        Query {
            event_source: None,
            event_kind: Some("sensor.tick"),
            ..Query::default()
        },
        &originals.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        lim,
    );
    // Source filtering does not add event cardinality to a record count.
    let (bytes, originals) = recording_with_events(1, |_, inputs| {
        let mut event = inputs["events"][0].clone();
        event["seq"] = json!(1);
        inputs["events"].as_array_mut().unwrap().push(event);
    });
    let trace: Value = serde_json::from_slice(&bytes).unwrap();
    let source = trace["records"][0]["events"][0]["source"].as_str().unwrap();
    assert_projection(
        &bytes,
        Query {
            event_source: Some(source),
            ..Query::default()
        },
        &[&originals[0]],
        limits(&bytes, 1),
    );
}

#[test]
fn source_selection_still_validates_nonmatching_records_and_header() {
    let (bytes, _) = source_recording(3);
    let a = source_a();
    let query = Query {
        event_source: Some(&a),
        step_range: Some((1, 1)),
        ..Query::default()
    };
    let original: Value = serde_json::from_slice(&bytes).unwrap();
    for outside in [false, true] {
        let mut bad = original.clone();
        if outside {
            // This record is outside both the selected source and step range.
            bad["records"][2]["events"][0]["payload"] = json!({"tampered": true});
        } else {
            bad["final_hash"] = json!("00".repeat(32));
        }
        let bad = serde_json::to_vec(&bad).unwrap();
        for q in [
            query,
            Query {
                event_source: Some("absent"),
                ..Query::default()
            },
        ] {
            assert!(matches!(
                jq::records(&bad, q, limits(&bad, 3)),
                Err(Error::InvalidArchive(_))
            ));
            assert!(matches!(
                jq::count(&bad, q, limits(&bad, 3)),
                Err(Error::InvalidArchive(_))
            ));
        }
    }
}

#[test]
fn source_filters_keep_whole_scan_and_atomic_output_limits() {
    let (bytes, originals) = source_recording(6);
    let a = source_a();
    let q = Query {
        event_source: Some(&a),
        event_kind: Some("sensor.tick"),
        ..Query::default()
    };
    let lim = limits(&bytes, 6);
    let expected: Vec<&[u8]> = [1, 3, 5].map(|i| originals[i].as_slice()).to_vec();
    let output: usize = expected.iter().map(|r| r.len()).sum();
    assert_projection(
        &bytes,
        q,
        &expected,
        Limits {
            output_bytes: output,
            ..lim
        },
    );
    assert_eq!(
        jq::records(
            &bytes,
            q,
            Limits {
                output_bytes: output - 1,
                ..lim
            }
        ),
        Err(Error::OutputByteLimit)
    );
    assert_eq!(
        jq::count(
            &bytes,
            q,
            Limits {
                output_bytes: 1,
                ..lim
            }
        ),
        Ok(3)
    );
    assert_eq!(
        jq::count(
            &bytes,
            q,
            Limits {
                output_bytes: 0,
                ..lim
            }
        ),
        Err(Error::OutputByteLimit)
    );
    for query in [
        q,
        Query {
            event_source: Some("absent"),
            ..Query::default()
        },
    ] {
        for (limited, error) in [
            (
                Limits {
                    scan_bytes: bytes.len() - 1,
                    ..lim
                },
                Error::ScanByteLimit,
            ),
            (
                Limits {
                    scan_records: 5,
                    ..lim
                },
                Error::ScanRecordLimit,
            ),
            (
                Limits {
                    scan_records: 0,
                    ..lim
                },
                Error::InvalidBounds,
            ),
            (
                Limits {
                    scan_bytes: 0,
                    ..lim
                },
                Error::InvalidBounds,
            ),
        ] {
            assert_eq!(jq::records(&bytes, query, limited).unwrap_err(), error);
            assert_eq!(jq::count(&bytes, query, limited).unwrap_err(), error);
        }
    }
}
