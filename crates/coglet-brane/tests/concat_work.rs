use coglet_brane::{BranePolicy, Error, MAX_WORK};
use serde_json::json;

fn program(arity: usize) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "version": 1, "input_shape": [1], "carry_shape": [1],
        "const_shapes": [], "eqns": [{"primitive": "concatenate",
        "invars": vec![0; arity], "shape": [arity]}],
        "logits": 2, "next_carry": 1
    }))
    .unwrap()
}

#[test]
fn high_arity_concatenation_cannot_bypass_work_budget() {
    let arity = 20_000;
    assert!(arity < MAX_WORK);
    assert!(arity * arity > MAX_WORK);
    assert!(matches!(
        BranePolicy::load(&program(arity), b"BRN1\0\0\0\0"),
        Err(Error::Limit)
    ));
}

#[test]
fn ordinary_concatenation_preserves_values_and_carry() {
    let p = BranePolicy::load(&program(3), b"BRN1\0\0\0\0").unwrap();
    let (out, carry) = p.step(&[7.0], &[3.0]).unwrap();
    assert_eq!(out, vec![7.0; 3]);
    assert_eq!(carry, [3.0]);
}
