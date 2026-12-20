use coglet_guest_rust::watch_expr::{self as w, Budget, EvalError as E, Kernels};
use serde_json::{Value, json};

fn run(e: Value, obs: Value, prev: Option<Value>, n: u64) -> Result<Value, E> {
    w::evaluate(
        &serde_json::to_vec(&e).unwrap(),
        &serde_json::to_vec(&obs).unwrap(),
        prev.as_ref()
            .map(serde_json::to_vec)
            .transpose()
            .unwrap()
            .as_deref(),
        &(),
        n,
    )
}
fn lit(v: Value) -> Value {
    json!({"op":"Literal","value":v})
}
fn read(p: &str) -> Value {
    json!({"op":"Read","pointer":p})
}
fn item(p: &str) -> Value {
    json!({"op":"Item","pointer":p})
}

#[test]
fn shared_corpus() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../fast-loop/tests/fixtures/exprs.json")).unwrap();
    assert_eq!(cases.len(), 13);
    for c in cases {
        let result = run(
            c["expr"].clone(),
            c["observation"].clone(),
            None,
            w::MAX_OPERATIONS,
        );
        if c["invalid"] == true {
            assert_eq!(result, Err(E::Invalid), "{}", c["name"]);
        } else {
            assert_eq!(result.unwrap(), c["expected"], "{}", c["name"]);
        }
    }
}

#[test]
fn integer_boolean_types() {
    for raw in [
        "-9223372036854775808",
        "9223372036854775807",
        "18446744073709551615",
        "9007199254740993",
    ] {
        let expr = format!(r#"{{"op":"Literal","value":{raw}}}"#);
        let out = w::evaluate(expr.as_bytes(), b"null", None, &(), 100).unwrap();
        assert_eq!(out.to_string(), raw);
    }
    for raw in [
        "-0",
        "1.0",
        "1e0",
        "18446744073709551616",
        "-9223372036854775809",
    ] {
        let expr = format!(r#"{{"op":"Literal","value":{raw}}}"#);
        assert_eq!(
            w::evaluate(expr.as_bytes(), b"null", None, &(), 100),
            Err(E::Invalid)
        );
    }
    assert_eq!(
        run(
            json!({"op":"Eq","left":lit(json!(true)),"right":lit(json!(1))}),
            Value::Null,
            None,
            100
        ),
        Ok(json!(false))
    );
    for v in [json!(1), json!("true"), json!(null), json!([]), json!({})] {
        assert_eq!(
            run(json!({"op":"Not","expr":lit(v)}), Value::Null, None, 100),
            Err(E::Invalid)
        );
    }
    assert_eq!(
        run(
            json!({"op":"Lt","left":lit(json!(u64::MAX)),"right":lit(json!(1))}),
            Value::Null,
            None,
            100
        ),
        Err(E::Invalid)
    );
}

#[test]
fn numeric_tokens_do_not_require_global_serde_features() {
    for raw in ["-0", "1.0", "1e0", "1e9999", "18446744073709551616"] {
        let expr = format!(r#"{{"op":"Literal","value":{raw}}}"#);
        assert_eq!(
            w::evaluate(expr.as_bytes(), b"null", None, &(), 100),
            Err(E::Invalid)
        );
        let obs = format!(r#"{{"unused":{raw},"n":9007199254740993}}"#);
        assert_eq!(
            w::evaluate(
                br#"{"op":"Read","pointer":"/n"}"#,
                obs.as_bytes(),
                None,
                &(),
                100
            )
            .unwrap()
            .to_string(),
            "9007199254740993"
        );
    }
    for raw in ["01", "+1", "1.", ".1", "1e", "1e+", "--1", "NaN"] {
        let obs = format!(r#"{{"unused":{raw}}}"#);
        assert_eq!(
            w::evaluate(
                br#"{"op":"Literal","value":true}"#,
                obs.as_bytes(),
                None,
                &(),
                100
            ),
            Err(E::Invalid)
        );
    }
}

#[test]
fn changed_item() {
    let changed = json!({"op":"Changed","expr":read("")});
    assert_eq!(run(changed.clone(), json!(7), None, 100), Ok(json!(false)));
    assert_eq!(
        run(changed, json!(7), Some(Value::Null), 100),
        Ok(json!(true))
    );
    // Old snapshot keeps the current candidate, not an old list candidate.
    let expr = json!({"op":"Filter","list":read("/items"),"predicate":{
        "op":"Changed","expr":{"op":"Eq","left":item(""),"right":read("/n")}}});
    assert_eq!(
        run(
            expr,
            json!({"items":[1,2,3],"n":1}),
            Some(json!({"items":[9],"n":2})),
            1000
        ),
        Ok(json!([1, 2]))
    );
    assert_eq!(run(item(""), Value::Null, None, 10), Ok(Value::Null));
}

#[test]
fn short_circuit_structure_validation() {
    for (op, first) in [("All", false), ("Any", true)] {
        let mut expr = json!({"op":op,"exprs":[lit(json!(first)),read("/absent")]});
        assert_eq!(run(expr.clone(), Value::Null, None, 3), Ok(json!(first)));
        expr["exprs"][1] = json!({"op":"Read","pointer":"","extra":0});
        assert_eq!(run(expr, Value::Null, None, 0), Err(E::Invalid));
    }
    assert_eq!(
        run(
            json!({"op":"Changed","expr":{"op":"Bogus"}}),
            Value::Null,
            None,
            100
        ),
        Err(E::Invalid)
    );
    assert_eq!(
        run(
            json!({"op":"Some","list":lit(json!([1,2])),"predicate":lit(json!(true))}),
            Value::Null,
            None,
            7
        ),
        Ok(json!(true))
    );
    for (op, expected) in [("All", true), ("Any", false)] {
        assert_eq!(
            run(json!({"op":op,"exprs":[]}), Value::Null, None, 1),
            Ok(json!(expected))
        );
    }
    assert_eq!(
        run(
            json!({"op":"MinBy","list":lit(json!([])),"key":read("/missing")}),
            Value::Null,
            None,
            4
        ),
        Ok(Value::Null)
    );
    assert_eq!(
        run(
            json!({"op":"MinBy","list":lit(json!([{"n":1,"id":0},{"n":1,"id":1}])),"key":item("/n")}),
            Value::Null,
            None,
            100
        ),
        Ok(json!({"n":1,"id":0}))
    );
}

#[test]
fn exact_over_budget() {
    let expr = lit(json!({"ab":["é"]})); // AST=1, value nodes=3, key=2, string=2 => 8
    assert!(run(expr.clone(), Value::Null, None, 8).is_ok());
    assert_eq!(run(expr, Value::Null, None, 7), Err(E::Exhausted));
    assert_eq!(run(lit(json!(0)), Value::Null, None, 0), Err(E::Exhausted));
    assert_eq!(
        run(lit(json!(0)), Value::Null, None, w::MAX_OPERATIONS + 1),
        Err(E::Exhausted)
    );
    let filter = json!({"op":"Filter","list":lit(json!([1,2])),"predicate":lit(json!(true))});
    assert!(run(filter.clone(), Value::Null, None, 12).is_ok());
    assert_eq!(run(filter, Value::Null, None, 11), Err(E::Exhausted));
    for (n, expected) in [
        (w::MAX_OUTPUT_BYTES - 2, true),
        (w::MAX_OUTPUT_BYTES - 1, false),
    ] {
        assert_eq!(
            run(
                lit(json!("x".repeat(n))),
                Value::Null,
                None,
                w::MAX_OPERATIONS
            )
            .is_ok(),
            expected
        );
    }
    // Escaped bytes, not merely UTF-8 payload length.
    assert_eq!(
        run(
            lit(json!("\n".repeat(w::MAX_OUTPUT_BYTES / 2))),
            Value::Null,
            None,
            w::MAX_OPERATIONS
        ),
        Err(E::Exhausted)
    );
    let e = serde_json::to_vec(&lit(Value::Null)).unwrap();
    let mut obs = vec![b' '; w::MAX_INPUT_BYTES - e.len() - 4];
    obs.extend(b"null");
    assert!(w::evaluate(&e, &obs, None, &(), 2).is_ok());
    obs.push(b' ');
    assert_eq!(w::evaluate(&e, &obs, None, &(), 2), Err(E::Exhausted));
    // Expression contributes three nodes; observation array contributes one.
    let obs = format!("[{}]", vec!["0"; w::MAX_NODES - 4].join(","));
    assert!(w::evaluate(&e, obs.as_bytes(), None, &(), 2).is_ok());
    let obs = format!("[{}]", vec!["0"; w::MAX_NODES - 3].join(","));
    assert_eq!(
        w::evaluate(&e, obs.as_bytes(), None, &(), 2),
        Err(E::Exhausted)
    );
}

#[test]
fn depth_limits() {
    fn nested(n: usize, value: &str) -> String {
        format!("{}{}{}", "[".repeat(n), value, "]".repeat(n))
    }
    let e = br#"{"op":"Literal","value":null}"#;
    for n in [w::MAX_JSON_DEPTH, w::MAX_JSON_DEPTH + 1] {
        let out = w::evaluate(e, nested(n, "0").as_bytes(), None, &(), 2);
        if n == w::MAX_JSON_DEPTH {
            assert!(out.is_ok());
        } else {
            assert_eq!(out, Err(E::Exhausted));
        }
    }
    for n in [w::MAX_DEPTH, w::MAX_DEPTH + 1] {
        let expr = format!(r#"{{"op":"Literal","value":{}}}"#, nested(n, "0"));
        let out = w::evaluate(expr.as_bytes(), b"null", None, &(), 1000);
        if n == w::MAX_DEPTH {
            assert!(out.is_ok());
        } else {
            assert_eq!(out, Err(E::Invalid));
        }
        let mut expr = lit(json!(true));
        for _ in 0..n {
            expr = json!({"op":"Not","expr":expr});
        }
        let out = run(expr, Value::Null, None, 1000);
        if n == w::MAX_DEPTH {
            assert!(out.is_ok());
        } else {
            assert_eq!(out, Err(E::Invalid));
        }
    }
}

#[test]
fn duplicate_json_refusal() {
    let e = br#"{"op":"Read","pointer":""}"#;
    for obs in [
        br#"{"a":1,"\u0061":2}"#.as_slice(),
        b"null null",
        b"\"\xff\"",
        br#""\ud800""#,
    ] {
        assert_eq!(w::evaluate(e, obs, None, &(), 100), Err(E::Invalid));
    }
    assert_eq!(
        w::evaluate(
            br#"{"op":"Literal","op":"Literal","value":0}"#,
            b"null",
            None,
            &(),
            100
        ),
        Err(E::Invalid)
    );
    assert_eq!(
        w::evaluate(e, b"null", Some(br#"{"x":0,"x":1}"#), &(), 100),
        Err(E::Invalid)
    );
}

struct Identity;
impl Kernels for Identity {
    fn call(&self, _: &str, args: &[Value], b: &mut Budget) -> Result<Value, E> {
        b.charge(2)?;
        assert_eq!(b.remaining(), 91); // call+name+Read+object+key+array+number, plus kernel=2
        Ok(args[0].clone())
    }
}
#[test]
fn detached_outputs() {
    let e = br#"{"op":"Call","name":"i","args":[{"op":"Read","pointer":""}]}"#;
    let obs = br#"{"a":[1]}"#;
    let original = obs.to_vec();
    let mut out = w::evaluate(e, obs, None, &Identity, 100).unwrap();
    out["a"][0] = json!(9);
    assert_eq!(obs.as_slice(), original.as_slice());
    assert_eq!(
        w::evaluate(e, obs, None, &Identity, 100).unwrap(),
        json!({"a":[1]})
    );
    assert_eq!(
        w::evaluate(e, obs, None, &(), 100),
        Err(E::MissingKernel("i".into()))
    );
}

#[test]
fn kernel_result_limits_and_errors() {
    struct Kernel(Value);
    impl Kernels for Kernel {
        fn call(&self, _: &str, _: &[Value], b: &mut Budget) -> Result<Value, E> {
            b.charge(1)?;
            Ok(self.0.clone())
        }
    }
    let e = br#"{"op":"Call","name":"x","args":[]}"#;
    assert_eq!(
        w::evaluate(e, b"null", None, &Kernel(json!(1.5)), 100),
        Err(E::Invalid)
    );
    assert_eq!(
        w::evaluate(
            e,
            b"null",
            None,
            &Kernel(json!("x".repeat(w::MAX_OUTPUT_BYTES))),
            w::MAX_OPERATIONS
        ),
        Err(E::Exhausted)
    );
    assert_eq!(
        w::evaluate(e, b"null", None, &Kernel(json!(0)), 2),
        Err(E::Exhausted)
    );
}
