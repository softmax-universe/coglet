#![allow(dead_code, unused_imports)]
//! Shared by native tests and the no_std wasm `replay` example.
extern crate alloc;
use alloc::{format, vec, vec::Vec};
use coglet_brane::{BranePolicy, carry_from_bits, carry_to_bits};

pub const PROGRAM: &[u8] = include_bytes!("../../fixtures/gru.json");

/// Exact dyadic weights. Even tensors use fp16, odd tensors f32.
pub fn weights() -> Vec<u8> {
    let shapes: &[&[u32]] = &[&[8, 4], &[8, 4], &[8, 4], &[4, 3], &[3], &[]];
    let mut bytes = b"BRN1".to_vec();
    bytes.extend_from_slice(&(shapes.len() as u32).to_le_bytes());
    for (t, shape) in shapes.iter().enumerate() {
        let half = t % 2 == 0;
        bytes.extend_from_slice(&[if half { 2 } else { 1 }, shape.len() as u8, 0, 0]);
        for d in *shape {
            bytes.extend_from_slice(&d.to_le_bytes());
        }
        let n: u32 = shape.iter().product();
        for i in 0..n {
            let x = if t == 5 {
                1.0
            } else {
                (((i as usize * 17 + t * 7) % 31) as i32 - 15) as f32 / 32.0
            };
            if half {
                let b = x.to_bits();
                let h = if x == 0.0 {
                    0
                } else {
                    ((b >> 16) as u16 & 0x8000)
                        | (((((b >> 23) & 255) - 112) as u16) << 10)
                        | ((b & 0x7f_ffff) >> 13) as u16
                };
                bytes.extend_from_slice(&h.to_le_bytes());
            } else {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
    }
    bytes
}

pub fn trajectory() -> Vec<u32> {
    let p = BranePolicy::load(PROGRAM, &weights()).unwrap();
    let mut carry = vec![0.0; 4];
    let mut words = Vec::new();
    for i in 0..8 {
        let input = [i as f32 / 8.0, -0.25, 0.75, -((i + 1) as f32) / 16.0];
        let (logits, next) = p.step(&input, &carry).unwrap();
        words.extend(carry_to_bits(&logits));
        let bits = carry_to_bits(&next);
        words.extend_from_slice(&bits);
        carry = carry_from_bits(&bits);
    }
    // Exercise the remaining primitives and exceptional IEEE paths in Wasm too.
    for op in ["exp", "tanh", "logistic", "max", "select", "slice"] {
        let (args, shape, params) = match op {
            "max" => ("[0,1]", "[6]", "{}"),
            "select" => ("[0,0,1]", "[6]", "{}"),
            "slice" => ("[0]", "[3]", r#"{"starts":[0],"limits":[6],"strides":[2]}"#),
            _ => ("[0]", "[6]", "{}"),
        };
        let json = format!(
            r#"{{"version":1,"input_shape":[6],"carry_shape":[6],"const_shapes":[],"eqns":[{{"primitive":"{op}","invars":{args},"shape":{shape},"params":{params}}}],"logits":2,"next_carry":1}}"#
        );
        let p = BranePolicy::load(json.as_bytes(), b"BRN1\0\0\0\0").unwrap();
        let (out, _) = p
            .step(
                &[
                    f32::from_bits(0xff80_0042),
                    -0.0,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    -100.0,
                    0.25,
                ],
                &[0.0; 6],
            )
            .unwrap();
        words.extend(carry_to_bits(&out));
    }
    words
}
