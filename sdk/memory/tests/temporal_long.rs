use coglet_memory::*;
use std::io::Write;
use std::process::{Command, Stdio};

fn coverage(t: &TemporalTimeline) -> Vec<TemporalEvent> {
    t.l2()
        .iter()
        .chain(t.l1())
        .flat_map(|s| t.events_for(&s.id).unwrap())
        .chain(t.l0().iter().cloned())
        .collect()
}

#[test]
fn generated_32000_events_roundtrip_and_continue_across_js_and_rust() {
    let mut t = TemporalTimeline::default();
    for i in 0..32000 {
        t.append(i, &format!("event {i}")).unwrap();
    }
    assert!(t.l2().iter().any(|s| s.depth > 256));
    let json = t.to_json().unwrap();
    let mut back = TemporalTimeline::from_json(&json).unwrap();
    assert_eq!(back.to_json().unwrap(), json);
    let events = coverage(&back);
    assert_eq!(events, back.query_events(None, None));
    assert_eq!(events.len(), 32000);
    for (i, e) in events.iter().enumerate() {
        assert_eq!(e.seq, i as u64 + 1);
        assert_eq!(e.text, format!("event {i}"));
    }
    assert_eq!(back.events_for("e1").unwrap()[0], events[0]);
    assert_eq!(back.events_for("e32000").unwrap()[0], events[31999]);

    // Exercise the actual JS decoder, full drill-down, re-encoder and append path
    // on a Rust-produced long snapshot, without checking a multi-MB fixture in.
    let mut child = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            r#"
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { TemporalTimeline } from './temporal-compression.mjs';
const json = readFileSync(0, 'utf8');
const t = TemporalTimeline.deserialize(json);
assert.equal(t.serialize(), json);
const events = [...t.l2, ...t.l1].flatMap(s => t.eventsFor(s.id)).concat(t.l0);
assert.deepEqual(events, t.queryEvents());
assert.equal(events.length, 32000);
for (let i = 32000; i < 32100; i++) t.append(i, `event ${i}`);
process.stdout.write(t.serialize());
"#,
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("node required for long-snapshot interoperability test");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(json.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for i in 32000..32100 {
        t.append(i, &format!("event {i}")).unwrap();
        back.append(i, &format!("event {i}")).unwrap();
    }
    let js_json = String::from_utf8(out.stdout).unwrap();
    assert_eq!(js_json, t.to_json().unwrap());
    assert_eq!(back, TemporalTimeline::from_json(&js_json).unwrap());
    assert_eq!(coverage(&back).len(), 32100);
}

#[test]
fn cycles_duplicate_coverage_and_dangling_links_are_rejected() {
    let mut t = TemporalTimeline::default();
    for i in 0..700 {
        t.append(i, &format!("event {i}")).unwrap();
    }
    let original: serde_json::Value = serde_json::from_str(&t.to_json().unwrap()).unwrap();
    for kind in 0..4 {
        let mut o = original.clone();
        let root = o["l2"][0]["id"].clone();
        let child = o["l2"][0]["children"][0].as_str().unwrap().to_owned();
        match kind {
            0 => o["l2"][0]["children"][0] = root,
            1 => o["summary_archive"][&child]["children"][0] = root,
            2 => o["l2"][0]["children"]
                .as_array_mut()
                .unwrap()
                .push(child.into()),
            _ => o["l2"][0]["children"][0] = "missing-summary".into(),
        }
        assert!(
            TemporalTimeline::from_json(&o.to_string()).is_err(),
            "mutation {kind}"
        );
    }
}
