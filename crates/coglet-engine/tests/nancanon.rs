use coglet_engine::nancanon::canonicalize;

#[test]
fn rewrites_only_nondeterministic_float_results_and_validates() {
    let input = wat::parse_str(
        r#"(module
        (func (param f32 f64) (result f32) (local i64)
            local.get 0 f32.sqrt f32.abs)
        (func (result f64)
            f64.const 0 f64.const 0 f64.div))"#,
    )
    .unwrap();
    let (output, count) = canonicalize(&input).unwrap();
    assert_eq!(count, 2);
    wasmparser::Validator::new().validate_all(&output).unwrap();
    assert_ne!(output, input);
}

#[test]
fn integer_modules_stay_valid_and_malformed_input_is_refused() {
    let input = wat::parse_str("(module (func (param i32) (result i32) local.get 0))").unwrap();
    let (output, count) = canonicalize(&input).unwrap();
    assert_eq!(count, 0);
    wasmparser::Validator::new().validate_all(&output).unwrap();
    assert!(canonicalize(b"not wasm").is_err());
}
