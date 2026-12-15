use arc_eval::{
    MAX_CASES, MAX_INPUT_BYTES, MAX_KIT_BYTES, MAX_LINE_BYTES, evaluate, parse_kit, read_bounded,
};
use coglet_fast_loop::arc::{MAX_BYTES, Program};
use serde_json::{Value, json};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const KIT: &str =
    r#"{"verbs":[{"name":"move","impact":100,"args":[{"name":"target","type":"String"}]}]}"#;
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(std::path::PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn cli(input: &[u8], kit: &[u8]) -> Output {
    let dir = Temp(std::env::temp_dir().join(format!(
        "arc-eval-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    std::fs::create_dir(&dir.0).unwrap();
    let input_path = dir.0.join("cases.jsonl");
    let kit_path = dir.0.join("kit.json");
    std::fs::write(&input_path, input).unwrap();
    std::fs::write(&kit_path, kit).unwrap();
    Command::new(env!("CARGO_BIN_EXE_arc-eval"))
        .arg("--kit")
        .arg(kit_path)
        .arg("--input")
        .arg(input_path)
        .output()
        .unwrap()
}
fn case(id: &str, initial: &str, repair: Option<&str>) -> Value {
    json!({"case_id":id,"model":"synthetic-a","profile":"fixture","initial":initial,"repair":repair})
}
fn corpus(cases: &[Value]) -> Vec<u8> {
    cases
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>()
        .into_bytes()
}
fn report(cases: &[Value]) -> Value {
    let out = cli(&corpus(cases), KIT.as_bytes());
    assert!(out.status.success(), "{:?}", out);
    assert!(out.stderr.is_empty());
    serde_json::from_slice(&out.stdout).unwrap()
}
fn refuses(bytes: &[u8]) {
    let out = cli(bytes, KIT.as_bytes());
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(!out.stderr.is_empty());
}

#[test]
fn cli_reports_first_attempt_and_one_repair_denominators() {
    let cases = [
        case("a", "move(home)", None),
        case("b", "unknown()", Some("move(home)")),
        case("c", "unknown()", Some("move(42)")),
        case("d", "unknown()", None),
    ];
    let r = report(&cases);
    assert_eq!(r["total_cases"], 4);
    let g = &r["groups"][0];
    assert_eq!(
        g["first_attempt_rate"],
        json!({"numerator":1,"denominator":4})
    );
    assert_eq!(
        g["at_most_one_repair_rate"],
        json!({"numerator":2,"denominator":4})
    );
    assert_eq!(g["counts"]["repair_recorded"], 2);
    assert_eq!(g["counts"]["repair_valid"], 1);
    assert_eq!(g["counts"]["repaired_from_invalid"], 1);
    assert_eq!(g["counts"]["failed_initial_without_repair"], 1);
    assert_eq!(
        cli(&corpus(&cases), KIT.as_bytes()).stdout,
        cli(
            &corpus(&cases.iter().rev().cloned().collect::<Vec<_>>()),
            KIT.as_bytes()
        )
        .stdout
    );
}

#[test]
fn evaluation_uses_shipped_parser_and_strict_kit_checks() {
    let kit = parse_kit(KIT.as_bytes()).unwrap();
    let replies = [
        "move(home)",
        "<think>private</think>move(home",
        "move(42)",
        "unknown()",
        "move()",
        "move(home, extra)",
        r#"{"body":[{"op":"Act","verb":"move","args":{"target":{"op":"Literal","value":"home"}}}]}"#,
    ];
    for (i, reply) in replies.iter().enumerate() {
        let r = evaluate(&corpus(&[case(&i.to_string(), reply, None)]), &kit).unwrap();
        assert_eq!(
            r.groups[0].counts.first_attempt_valid,
            u64::from(Program::parse(reply, &kit).is_ok())
        );
    }
    assert!(Program::parse("move(home)", &kit).is_ok());
    assert!(Program::parse(replies[6], &kit).is_ok());
    let dotted = parse_kit(br#"{"verbs":[{"name":"world.move","impact":0,"args":[]}]}"#).unwrap();
    assert!(Program::parse("world.move()", &dotted).is_ok());
    for reply in [
        "move(42)",
        "unknown()",
        "move()",
        r#"move({"extra":"home"})"#,
    ] {
        assert!(Program::parse(reply, &kit).is_err());
    }
    for bad in [
        r#"{"verbs":[]}"#,
        r#"{"verbs":[{"name":"move","impact":1001,"args":[]}]}"#,
        r#"{"verbs":[{"name":"move","impact":0,"args":[]},{"name":"move","impact":0,"args":[]}]}"#,
        r#"{"verbs":[{"name":"move","impact":0,"args":[{"name":"x","type":"String"},{"name":"x","type":"String"}]}]}"#,
    ] {
        assert!(parse_kit(bad.as_bytes()).is_err());
    }
}

#[test]
fn missing_repair_is_not_counted_as_success() {
    let r = report(&[case("a", "unknown()", None)]);
    assert_eq!(
        r["groups"][0]["at_most_one_repair_rate"],
        json!({"numerator":0,"denominator":1})
    );
    // A recorded but failed repair cannot erase an initial success either.
    let r = report(&[case("a", "move(home)", Some("unknown()"))]);
    assert_eq!(r["groups"][0]["counts"]["valid_with_at_most_one_repair"], 1);
}

#[test]
fn duplicate_case_or_second_repair_refuses_entire_input() {
    let c = case("a", "move(home)", None);
    refuses(&corpus(&[c.clone(), c.clone()]));
    let mut second = c.clone();
    second["second_repair"] = json!("move(home)");
    refuses(&corpus(&[c.clone(), second]));
    let mut array = c;
    array["repair"] = json!(["move(home)", "move(home)"]);
    refuses(&corpus(&[array]));
    refuses(br#"{"case_id":"a","model":"m","profile":"p","initial":"move(home)","repair":"move(home)","repair":"move(home)"}"#);
}

#[test]
fn model_groups_remain_separate() {
    let a = case("same", "move(home)", None);
    let mut b = case("same", "unknown()", None);
    b["model"] = json!("synthetic-b");
    let mut c = b.clone();
    c["profile"] = json!("other");
    let r = report(&[c, b, a]);
    let groups = r["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0]["model"], "synthetic-a");
    assert_eq!(groups[0]["counts"]["first_attempt_valid"], 1);
    assert_eq!(groups[1]["profile"], "fixture");
    assert_eq!(groups[1]["counts"]["first_attempt_valid"], 0);
    assert_eq!(groups[2]["profile"], "other");
}

#[test]
fn report_never_echoes_private_replies() {
    const PRIVATE: &str = "PRIVATE_REPLY_MARKER";
    for initial in [
        format!("unknown({PRIVATE})"),
        format!("move({PRIVATE})"),
        format!("<think>{PRIVATE}</think>move(home)"),
    ] {
        let out = cli(
            &corpus(&[case("a", &initial, Some(PRIVATE))]),
            KIT.as_bytes(),
        );
        assert!(out.status.success());
        assert!(!String::from_utf8(out.stdout).unwrap().contains(PRIVATE));
        assert!(out.stderr.is_empty());
    }
    for input in [
        format!("{{{PRIVATE}"),
        format!("{{\"{PRIVATE}\":true}}"),
        format!("{{\"initial\":\"{PRIVATE}\",\"model\":false}}"),
    ] {
        let out = cli(input.as_bytes(), KIT.as_bytes());
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8(out.stderr).unwrap().contains(PRIVATE));
    }
    let out = cli(b"", format!("{{{PRIVATE}").as_bytes());
    assert!(!String::from_utf8(out.stderr).unwrap().contains(PRIVATE));
}

#[test]
fn positional_records_refuse_without_partial_report() {
    let valid = corpus(&[case("a", "move(home)", None)]);
    let mut positional_case = valid.clone();
    positional_case.extend_from_slice(br#"["b","m","p","unknown()","move(home)"]"#);
    refuses(&positional_case);
    for kit in [
        r#"[[["move",100,[]]]]"#,
        r#"{"verbs":[["move",100,[]]]}"#,
        r#"{"verbs":[{"name":"move","impact":100,"args":[["target","String"]]}]}"#,
        r#"{"verbs":[{"name":"move","name":"move","impact":100,"args":[]}]}"#,
    ] {
        let out = cli(&valid, kit.as_bytes());
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn finite_budgets_and_malformed_framing_refuse() {
    refuses(&vec![b' '; MAX_INPUT_BYTES + 1]);
    refuses(&vec![b' '; MAX_LINE_BYTES + 1]);
    refuses(&corpus(&[case("a", &"x".repeat(MAX_BYTES + 1), None)]));
    refuses(&corpus(&[case(
        "a",
        "move(home)",
        Some(&"x".repeat(MAX_BYTES + 1)),
    )]));
    refuses(b"");
    refuses(b"\n");
    refuses(b"\xff");
    let cases: Vec<_> = (0..=MAX_CASES)
        .map(|i| case(&i.to_string(), "move(home)", None))
        .collect();
    refuses(&corpus(&cases));
    assert!(parse_kit(&vec![b' '; MAX_KIT_BYTES + 1]).is_err());
    assert!(read_bounded(&b"1234"[..], 3).is_err());
    assert_eq!(read_bounded(&b"123"[..], 3).unwrap(), b"123");
}
