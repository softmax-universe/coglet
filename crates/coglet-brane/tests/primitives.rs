use coglet_brane::{BranePolicy, carry_from_bits, carry_to_bits};
use serde_json::json;

fn run(
    op: &str,
    input: &[f32],
    carry: &[f32],
    shape: &[usize],
    params: serde_json::Value,
    args: &[usize],
) -> Vec<f32> {
    let p = json!({"version":1,"input_shape":[input.len()],"carry_shape":[carry.len()],"const_shapes":[],"eqns":[{"primitive":op,"invars":args,"shape":shape,"params":params}],"logits":2,"next_carry":1});
    let policy = BranePolicy::load(&serde_json::to_vec(&p).unwrap(), b"BRN1\0\0\0\0").unwrap();
    policy.step(input, carry).unwrap().0
}

#[test]
fn binary_primitives() {
    for (op, expected) in [
        ("add", vec![4., 6.]),
        ("sub", vec![-2., -2.]),
        ("mul", vec![3., 8.]),
        ("max", vec![3., 4.]),
    ] {
        assert_eq!(
            run(op, &[1., 2.], &[3., 4.], &[2], json!({}), &[0, 1]),
            expected
        );
    }
}

#[test]
fn unary_primitives() {
    for (op, expected) in [("exp", 1.), ("tanh", 0.), ("logistic", 0.5)] {
        assert_eq!(run(op, &[0.], &[0.], &[1], json!({}), &[0]), vec![expected]);
    }
}

#[test]
fn layout_primitives() {
    assert_eq!(
        run(
            "reshape",
            &[1., 2., 3., 4.],
            &[0.],
            &[2, 2],
            json!({}),
            &[0]
        ),
        vec![1., 2., 3., 4.]
    );
    assert_eq!(
        run(
            "broadcast_in_dim",
            &[1., 2.],
            &[0.],
            &[3, 2],
            json!({"dimensions":[1]}),
            &[0]
        ),
        vec![1., 2., 1., 2., 1., 2.]
    );
    assert_eq!(
        run(
            "slice",
            &[1., 2., 3., 4.],
            &[0.],
            &[2],
            json!({"starts":[1],"limits":[4],"strides":[2]}),
            &[0]
        ),
        vec![2., 4.]
    );
    assert_eq!(
        run(
            "concatenate",
            &[1., 2.],
            &[3., 4.],
            &[4],
            json!({"axis":0}),
            &[0, 1]
        ),
        vec![1., 2., 3., 4.]
    );
    assert_eq!(
        run("select", &[0., 1.], &[7., 8.], &[2], json!({}), &[0, 0, 1]),
        vec![7., 1.]
    );
}

#[test]
fn nan_and_carry_bits() {
    let x = f32::from_bits(0xff80_0001);
    assert_eq!(
        run("add", &[x], &[1.], &[1], json!({}), &[0, 1])[0].to_bits(),
        0x7fc0_0000
    );
    assert_eq!(
        carry_to_bits(&carry_from_bits(&[0x8000_0000, 0xff80_0001])),
        vec![0x8000_0000, 0x7fc0_0000]
    );
}

#[test]
fn refuses_unknown_at_load() {
    let p = br#"{"version":1,"input_shape":[1],"carry_shape":[1],"const_shapes":[],"eqns":[{"primitive":"fft","invars":[0],"shape":[1]}],"logits":2,"next_carry":1}"#;
    assert!(BranePolicy::load(p, b"BRN1\0\0\0\0").is_err());
}
