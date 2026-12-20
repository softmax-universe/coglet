//! Offline Ann/Bob/Cy departure. All metadata, payloads and names are assumed
//! authorized by the caller BEFORE projection, including excluded records.
use coglet_memory::recall::render;
use coglet_surface_rust::memory_view_projection::{
    MemoryViewGroup, MemoryViewRecord, Sharing, project,
};
use coglet_surface_rust::recall_selection::{RecallQuery, RecallRecord, select_recall};
use std::collections::{BTreeMap, BTreeSet};

pub fn snapshots() -> (Vec<MemoryViewRecord>, Vec<RecallRecord>) {
    let metadata = vec![
        MemoryViewRecord {
            id: "m1".into(),
            writer_id: "ann".into(),
            witness_ids: vec!["ann".into(), "bob".into()],
        },
        MemoryViewRecord {
            id: "m2".into(),
            writer_id: "cy".into(),
            witness_ids: vec![],
        },
    ];
    let payloads = [
        (
            "m1",
            "{ann} gave {bob} the lantern and said \"{ann} is kind\"",
        ),
        ("m2", "lantern oil is stored in the cellar"),
    ]
    .into_iter()
    .map(|(id, text)| RecallRecord {
        id: id.into(),
        text: text.into(),
        tags: vec![],
        weight_permille: 1000,
        pinned: true,
        last_used_ms: 0,
        stability_ms: 1,
    })
    .collect();
    (metadata, payloads)
}

/// Explicit composition only: projection returns IDs, not payloads or authority.
/// Uses the existing pure memory renderer, NOT the memory store or its recall.
pub fn replay(
    metadata: &[MemoryViewRecord],
    payloads: &[RecallRecord],
    reader: &str,
    groups: &[MemoryViewGroup],
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let ids: BTreeSet<_> = project(metadata, reader, groups)?.into_iter().collect();
    // The caller owns payload-ID correspondence and authorization of ALL payloads.
    let visible: Vec<_> = payloads
        .iter()
        .filter(|r| ids.contains(&r.id))
        .cloned()
        .collect();
    let hits = select_recall(
        &visible,
        &RecallQuery {
            text: "lantern".into(),
            tags: vec![],
            seed: 1,
            limit: 8,
            forgetfulness_permille: 1000,
        },
        0,
    )?;
    let names = if reader == "bob" {
        BTreeMap::from([("ann".into(), "Annie".into())])
    } else {
        BTreeMap::new()
    };
    Ok(hits
        .iter()
        .map(|hit| render(&hit.text, reader, Some(&names)))
        .collect())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (metadata, payloads) = snapshots();
    for (label, members) in [
        ("before departure", vec!["ann", "bob", "cy"]),
        ("after Cy leaves", vec!["ann", "bob"]),
    ] {
        let groups = [MemoryViewGroup {
            id: "crew".into(),
            sharing: Sharing::Shared,
            member_ids: members.into_iter().map(String::from).collect(),
        }];
        println!("{label}:");
        for reader in ["ann", "bob", "cy"] {
            println!(
                "  {reader}: {:?}",
                replay(&metadata, &payloads, reader, &groups)?
            );
        }
    }
    assert_eq!(metadata[0].witness_ids, ["ann", "bob"]);
    assert!(metadata[1].witness_ids.is_empty()); // implicit writer was not written back
    Ok(())
}
