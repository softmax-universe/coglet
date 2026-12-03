mod common;
use coglet_brane::BranePolicy;
#[test]
fn recurrent_fixture_golden_bits() {
    let words = common::trajectory();
    let golden: Vec<u32> =
        serde_json::from_slice(include_bytes!("../fixtures/golden.json")).unwrap();
    assert_eq!(words, golden);
    assert_eq!(words, common::trajectory());
}
#[test]
#[ignore = "timing gate: cargo test --release -p coglet-brane --test fixture timing -- --ignored --nocapture"]
fn timing() {
    let p = BranePolicy::load(common::PROGRAM, &common::weights()).unwrap();
    let mut carry = vec![0.0; 4];
    let start = std::time::Instant::now();
    for _ in 0..10_000 {
        let (logits, next) = p
            .step(
                std::hint::black_box(&[0.25; 4]),
                std::hint::black_box(&carry),
            )
            .unwrap();
        std::hint::black_box(logits);
        carry = next;
    }
    let mean = start.elapsed() / 10_000;
    println!("reference GRU mean step: {mean:?} (10,000 iterations, load excluded)");
    assert!(mean < std::time::Duration::from_millis(5));
}
