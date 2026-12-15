use coglet_surface_rust::watch_expr::*;
use serde_json::{Value, json};

fn run(expr: &Value, obs: &Value, previous: Option<&Value>, limit: u64) -> Result<Value, Error> {
    let old = previous.map(|v| serde_json::to_vec(v).unwrap());
    evaluate_watch_expr(
        &serde_json::to_vec(expr).unwrap(),
        &serde_json::to_vec(obs).unwrap(),
        old.as_deref(),
        &(),
        limit,
    )
    .map(|v| serde_json::from_slice(&v).unwrap())
}
fn lit(v: Value) -> Value {
    json!({"op":"Literal","value":v})
}
fn read(p: &str) -> Value {
    json!({"op":"Read","pointer":p})
}

#[test]
fn shared_fixture_parity() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../fast-loop/tests/fixtures/exprs.json")).unwrap();
    assert!(cases.len() >= 13);
    for c in cases {
        let before = c.clone();
        let result = run(&c["expr"], &c["observation"], None, 100000);
        if c["invalid"] == true {
            assert_eq!(result, Err(Error::Invalid), "{}", c["name"]);
        } else {
            assert_eq!(result, Ok(c["expected"].clone()), "{}", c["name"]);
        }
        assert_eq!(run(&c["expr"], &c["observation"], None, 100000), result);
        assert_eq!(c, before);
    }
}
#[test]
fn budget_exhaustion_refuses() {
    let expr = read("/x");
    for n in 0..7 {
        assert_eq!(
            run(&expr, &json!({"x":"abc"}), None, n),
            Err(Error::Exhausted)
        );
    }
    assert_eq!(run(&expr, &json!({"x":"abc"}), None, 7), Ok(json!("abc")));
    let filter = json!({"op":"Filter","list":lit(json!(0)),"predicate":lit(json!(true))});
    for n in [2, 3] {
        assert_eq!(run(&filter, &json!({}), None, n), Err(Error::Exhausted));
    }
    assert_eq!(run(&filter, &json!({}), None, 4), Err(Error::Invalid));
    assert_eq!(
        run(&lit(json!(0)), &json!({}), None, MAX_OPERATIONS + 1),
        Err(Error::Exhausted)
    );
    // UTF-8 bytes, not characters, and sorted object key/node charges.
    assert_eq!(
        run(&lit(json!({"é":"λ"})), &json!({}), None, 6),
        Err(Error::Exhausted)
    );
    assert_eq!(
        run(&lit(json!({"é":"λ"})), &json!({}), None, 7),
        Ok(json!({"é":"λ"}))
    );
}
#[test]
fn missing_binding_refuses() {
    assert_eq!(
        run(&read("/missing"), &json!({}), None, 100),
        Err(Error::Invalid)
    );
    let call = json!({"op":"Call","name":"distance","args":[]});
    assert_eq!(
        run(&call, &json!({}), None, 100),
        Err(Error::MissingKernel("distance".into()))
    );
    assert_eq!(
        run(&json!({"op":"Act"}), &json!({}), None, 100),
        Err(Error::Invalid)
    );
    assert_eq!(
        run(
            &json!({"op":"Any","exprs":[lit(json!(true)),call]}),
            &json!({}),
            None,
            100
        ),
        Ok(json!(true))
    );
    for p in ["not/a/pointer", "/a/00", "/a/+0", "/a/9"] {
        assert_eq!(
            run(&read(p), &json!({"a":[1]}), None, 100),
            Err(Error::Invalid)
        );
    }
    assert_eq!(
        run(&read("/a~1b/~0/0"), &json!({"a/b":{"~":[7]}}), None, 100),
        Ok(json!(7))
    );
}
#[test]
fn expression_bounds() {
    let mut expr = lit(json!(true));
    for _ in 0..MAX_DEPTH {
        expr = json!({"op":"Not","expr":expr});
    }
    // Serialize with serde's Value (no deserialization recursion limit).
    assert_eq!(run(&expr, &json!({}), None, 1000), Ok(json!(true)));
    expr = json!({"op":"Not","expr":expr});
    assert_eq!(run(&expr, &json!({}), None, 1000), Err(Error::Invalid));
    for over in [0, 1] {
        let expr = br#"{"op":"Literal","value":true}"#;
        let obs = format!(
            "{{}}{}",
            " ".repeat(MAX_INPUT_BYTES - expr.len() - 2 + over)
        );
        let result = evaluate_watch_expr(expr, obs.as_bytes(), None, &(), 10);
        assert_eq!(result.is_ok(), over == 0);
        let n = MAX_NODES - 4 + over;
        let obs = format!("[{}]", vec!["0"; n].join(","));
        let result = evaluate_watch_expr(expr, obs.as_bytes(), None, &(), 10);
        assert_eq!(
            result,
            if over == 0 {
                Ok(b"true".to_vec())
            } else {
                Err(Error::Exhausted)
            }
        );
        let result = run(
            &lit(json!("a".repeat(MAX_OUTPUT_BYTES - 2 + over))),
            &json!({}),
            None,
            100000,
        );
        assert_eq!(result.is_ok(), over == 0);
    }
    for depth in [64, 65] {
        let value = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let expr = format!(r#"{{"op":"Literal","value":{value}}}"#);
        assert_eq!(
            evaluate_watch_expr(expr.as_bytes(), b"{}", None, &(), 1000).is_ok(),
            depth == 64
        );
    }
    for raw in [
        r#"{"op":"Literal"}"#,
        r#"{"op":"Literal","value":1,"extra":2}"#,
        r#"{"op":"Literal","op":"Literal","value":1}"#,
        r#"{"op":"Read","pointer":3}"#,
        r#"{"op":"Literal","value":null} {}"#,
        r#"{"op":"All","exprs":[{"op":"Act"}]}"#,
        r#"{"op":"Literal","value":"\ud800"}"#,
    ] {
        assert_eq!(
            evaluate_watch_expr(raw.as_bytes(), b"{}", None, &(), 1000),
            Err(Error::Invalid),
            "{raw}"
        );
    }
    assert_eq!(
        evaluate_watch_expr(
            br#"{"op":"Literal","value":true}"#,
            br#"{"x":0,"x":1}"#,
            None,
            &(),
            100
        ),
        Err(Error::Invalid)
    );
}
#[test]
fn history_truth_and_numbers() {
    let changed = json!({"op":"Changed","expr":read("/missing")});
    assert_eq!(run(&changed, &json!({}), None, 1), Ok(json!(false)));
    let changed = json!({"op":"Changed","expr":read("")});
    assert_eq!(
        run(&changed, &json!({}), Some(&Value::Null), 100),
        Ok(json!(true))
    );
    assert_eq!(
        run(&changed, &json!({}), Some(&json!({})), 100),
        Ok(json!(false))
    );
    for v in [json!(0), json!(""), json!([]), json!(null)] {
        assert_eq!(
            run(&json!({"op":"Not","expr":lit(v)}), &json!({}), None, 100),
            Err(Error::Invalid)
        );
    }
    for n in ["-0", "1.0", "18446744073709551616", "-9223372036854775809"] {
        let expr = format!(r#"{{"op":"Literal","value":{n}}}"#);
        assert_eq!(
            evaluate_watch_expr(expr.as_bytes(), b"{}", None, &(), 100),
            Err(Error::Invalid)
        );
    }
    assert_eq!(
        run(&lit(json!(u64::MAX)), &json!({}), None, 100),
        Ok(json!(u64::MAX))
    );
    assert_eq!(
        run(
            &json!({"op":"Eq","left":lit(json!(true)),"right":lit(json!(1))}),
            &json!({}),
            None,
            100
        ),
        Ok(json!(false))
    );
    assert_eq!(
        run(&json!({"op":"All","exprs":[]}), &json!({}), None, 1),
        Ok(json!(true))
    );
    assert_eq!(
        run(&json!({"op":"Any","exprs":[]}), &json!({}), None, 1),
        Ok(json!(false))
    );
}
#[test]
fn encoded_output_and_kernel_node_bounds() {
    for ch in ['<', '>', '&', '\u{2028}', '\u{2029}'] {
        // Each character occupies six encoded bytes in the shared Go encoding.
        for n in [10922, 10923] {
            let result = run(
                &lit(json!(ch.to_string().repeat(n))),
                &json!({}),
                None,
                MAX_OPERATIONS,
            );
            assert_eq!(result.is_ok(), n == 10922, "{ch:?} {n}");
            let object = lit(json!({ch.to_string().repeat(n):0}));
            assert_eq!(
                run(&object, &json!({}), None, MAX_OPERATIONS),
                Err(Error::Exhausted)
            );
        }
    }
    struct Nodes(usize);
    impl Kernels for Nodes {
        fn call(&self, _: &str, _: &[Value], _: &mut Budget) -> Result<Value, Error> {
            Ok(Value::Array(vec![json!(0); self.0]))
        }
    }
    let expr = br#"{"op":"Call","name":"nodes","args":[]}"#;
    for n in [MAX_NODES - 1, MAX_NODES, 20000] {
        let result = evaluate_watch_expr(expr, b"{}", None, &Nodes(n), MAX_OPERATIONS);
        assert_eq!(result.is_ok(), n == MAX_NODES - 1, "nodes {n}");
        if n >= MAX_NODES {
            assert_eq!(result, Err(Error::Exhausted));
        }
    }
    assert_eq!(
        evaluate_watch_expr(
            br#"{"op":"Literal","value":"<&>\u2028\u2029"}"#,
            b"{}",
            None,
            &(),
            100
        ),
        Ok(br#""\u003c\u0026\u003e\u2028\u2029""#.to_vec())
    );
}
struct Identity;
impl Kernels for Identity {
    fn call(&self, _: &str, args: &[Value], budget: &mut Budget) -> Result<Value, Error> {
        budget.charge(1)?;
        Ok(args[0].clone())
    }
}
#[test]
fn trusted_kernel_and_refusal_order() {
    let expr = br#"{"op":"Call","name":"identity","args":[{"op":"Read","pointer":""}]}"#;
    let obs = br#"{"n":2}"#;
    assert_eq!(
        evaluate_watch_expr(expr, obs, None, &Identity, 100),
        Ok(obs.to_vec())
    );
    assert_eq!(
        evaluate_watch_expr(expr, obs, None, &Identity, 0),
        Err(Error::Exhausted)
    );
    struct Never;
    impl Kernels for Never {
        fn call(&self, _: &str, _: &[Value], _: &mut Budget) -> Result<Value, Error> {
            panic!("must not call right")
        }
    }
    let expr = br#"{"op":"Lt","left":{"op":"Literal","value":true},"right":{"op":"Call","name":"right","args":[]}}"#;
    assert_eq!(
        evaluate_watch_expr(expr, b"{}", None, &Never, 100),
        Err(Error::Invalid)
    );
    struct Large;
    impl Kernels for Large {
        fn call(&self, _: &str, _: &[Value], _: &mut Budget) -> Result<Value, Error> {
            Ok(json!("x".repeat(MAX_OUTPUT_BYTES)))
        }
    }
    assert_eq!(
        evaluate_watch_expr(
            br#"{"op":"Call","name":"large","args":[]}"#,
            b"{}",
            None,
            &Large,
            MAX_OPERATIONS
        ),
        Err(Error::Exhausted)
    );
}
