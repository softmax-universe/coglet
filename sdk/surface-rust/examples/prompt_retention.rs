//! Run with: cargo run --locked -p coglet-surface-rust --example prompt_retention
use coglet_surface_rust::{prefix_compaction as prefix, run_compaction as run};

fn main() {
    // Caller owns text separately; selector sees metadata only.
    let text = ["old run\n", "recent run\n", "newest run\n"];
    let batches: Vec<_> = ["a", "b", "c"]
        .into_iter()
        .map(|id| run::Batch {
            run_id: id.into(),
            seq: 0,
            cost: 4,
        })
        .collect();
    let cut = run::select_cut(&batches, 1, 4).unwrap();
    assert_eq!(cut, 2);
    // Convert the run boundary to a UTF-8 byte cut in the caller's exact assembly.
    let cut_bytes = text[..cut].iter().map(|s| s.len()).sum();
    let mut controller = prefix::Controller::new(text.concat(), cut_bytes, 0, 100, 9000).unwrap();
    let binding = controller.binding();
    assert_eq!(binding.input().unwrap(), "old run\nrecent run\n");
    // Produced by the caller, not by this library. No provider calls are made.
    controller
        .stage(
            1,
            prefix::Summary {
                binding,
                text: "summary\n".into(),
            },
        )
        .unwrap();
    let occupancy = prefix::Occupancy {
        used: 80,
        capacity: 100,
    };
    assert_eq!(
        controller.observe(99, occupancy),
        Ok(prefix::Decision::Preserved)
    );
    assert_eq!(controller.prefix(), text.concat());
    // Caller persists restart data in its own trusted storage.
    let bytes = serde_json::to_vec(&controller.snapshot()).unwrap();
    let mut restored =
        prefix::Controller::restore(serde_json::from_slice(&bytes).unwrap()).unwrap();
    assert_eq!(
        restored.observe(100, occupancy),
        Ok(prefix::Decision::Activated)
    );
    assert_eq!(restored.prefix(), "summary\nnewest run\n");
    println!(
        "retained from batch {cut}; activated prefix: {:?}",
        restored.prefix()
    );
}
