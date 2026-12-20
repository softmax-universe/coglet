//! Strict snapshot replay and reload validation.

use crate::support::*;
use coglet_guest_rust::belief_ledger::*;

#[test]
fn strict_snapshot_replay() {
    let mut l = Ledger::new();
    l.append(add(vec![claim("a", "x", 1)], vec![])).unwrap();
    l.append(add(
        vec![claim("b", "y", 3)],
        vec![edge("b", "a", Relation::Supersedes, 4)],
    ))
    .unwrap();
    let bytes = l.snapshot().unwrap();
    let copy = Ledger::reload(&bytes).unwrap();
    assert_eq!(copy, l);
    assert_eq!(copy.snapshot().unwrap(), bytes);
    for at in [0, 1, 3, 4, u64::MAX] {
        assert_eq!(
            copy.resolve(Some("device:7"), "location", at),
            l.resolve(Some("device:7"), "location", at)
        );
        assert_eq!(copy.contradiction_density(at), l.contradiction_density(at));
    }
    assert_eq!(
        Ledger::reload(&vec![b' '; MAX_SNAPSHOT_BYTES + 1]),
        Err(Error::Limit)
    );
    for bad in [
        b"{}".as_slice(),
        b"{\"version\":2,\"batches\":[]}",
        b"{\"version\":1,\"batches\":[],\"extra\":1}",
        &bytes[..bytes.len() - 1],
    ] {
        assert_eq!(Ledger::reload(bad), Err(Error::Snapshot));
    }
    let mut corrupt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    corrupt["batches"][1]["edges"][0]["to"] = "missing".into();
    assert_eq!(
        Ledger::reload(&serde_json::to_vec(&corrupt).unwrap()),
        Err(Error::MissingEndpoint)
    );
    // Reload must not trust supplied historical verification bytes.
    let mut b = add(vec![verified("v")], vec![]);
    b.cash_out.push(result("v", "true"));
    let mut l = Ledger::new();
    l.append(b).unwrap();
    let mut corrupt: serde_json::Value = serde_json::from_slice(&l.snapshot().unwrap()).unwrap();
    corrupt["batches"][0]["cash_out"][0]["result"] = "false".into();
    assert_eq!(
        Ledger::reload(&serde_json::to_vec(&corrupt).unwrap()),
        Err(Error::CashOutFailed("v".into()))
    );
}

#[test]
fn strict_fields_and_unicode() {
    let mut l = Ledger::new();
    l.append(add(vec![claim("a", "x", u64::MAX)], vec![]))
        .unwrap();
    let bytes = l.snapshot().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    for bad in [
        text.replace(",\"verified\":null", ""),
        text.replace("\"verified\":null", "\"verified\":null,\"verified\":null"),
        text.replace("\"id\":\"a\"", "\"id\":\"a\",\"id\":\"b\""),
        text.replace("\"value\":\"x\"", "\"value\":\"\\ud800\""),
        text.replace("\"edges\":[]", "\"edges\":null"),
        text.replace("\"cash_out\":[]", "\"cash_out\":[],\"extra\":0"),
        text.replace("18446744073709551615", "18446744073709551616"),
    ] {
        assert_eq!(
            Ledger::reload(bad.as_bytes()),
            Err(Error::Snapshot),
            "{bad}"
        );
    }
    let mut malformed = bytes.clone();
    let pos = malformed.iter().position(|b| *b == b'x').unwrap();
    malformed[pos] = 0xff;
    assert_eq!(Ledger::reload(&malformed), Err(Error::Snapshot));
    assert_eq!(
        Ledger::reload(format!(" \n{text}\t").as_bytes()).unwrap(),
        l
    );
}

#[test]
fn positional_structs_are_not_snapshot_objects() {
    for bad in [
        r#"[1,[]]"#,
        r#"{"version":1,"batches":[[[],[],[]]]}"#,
        r#"{"version":1,"batches":[{"observations":[["a","e","p","v","s",0,null]],"edges":[],"cash_out":[]}]}"#,
    ] {
        assert_eq!(Ledger::reload(bad.as_bytes()), Err(Error::Snapshot));
    }
}
