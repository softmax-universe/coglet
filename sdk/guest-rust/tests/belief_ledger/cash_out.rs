//! Cash-out obligations, result validation and atomic refusal of failing results.

use crate::support::*;
use coglet_guest_rust::belief_ledger::*;

#[test]
fn cash_out_refusal_is_atomic() {
    for relation in [Relation::Supersedes, Relation::Refutes] {
        let mut l = Ledger::new();
        unchanged(
            &mut l,
            add(vec![verified("a")], vec![]),
            Error::CashOutRequired("a".into()),
        );
        let mut initial = add(vec![verified("a")], vec![]);
        initial.cash_out.push(result("a", "true"));
        l.append(initial).unwrap();
        unchanged(
            &mut l,
            add(vec![claim("b", "hall", 2)], vec![]),
            Error::CashOutRequired("a".into()),
        );
        let mut failing = add(vec![claim("b", "hall", 2)], vec![]);
        failing.cash_out.push(result("a", "false"));
        unchanged(&mut l, failing, Error::CashOutFailed("a".into()));
        // A conflict annotation is not explicit retirement.
        let mut conflict = add(
            vec![claim("b", "hall", 2)],
            vec![edge("b", "a", Relation::Conflicts, 2)],
        );
        conflict.cash_out.push(result("a", "false"));
        unchanged(&mut l, conflict, Error::CashOutFailed("a".into()));
        // Both observations remain even when the obligation is explicitly retired.
        l.append(add(
            vec![claim("b", "hall", 2)],
            vec![edge("b", "a", relation, 2)],
        ))
        .unwrap();
        assert_eq!(l.observations()[0], verified("a"));
        assert!(
            matches!(l.resolve(Some("device:7"), "location", 2), Resolution::Belief(v) if v[0].id == "b")
        );
        l.append(add(vec![claim("c", "hall", 3)], vec![])).unwrap();
        assert_eq!(Ledger::reload(&l.snapshot().unwrap()).unwrap(), l);
    }
}

#[test]
fn results_cannot_be_duplicate_unknown_wrong_check_or_implied_verification() {
    let mut l = Ledger::new();
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out = vec![result("a", "true"), result("a", "true")];
    unchanged(&mut l, b.clone(), Error::Duplicate);
    b.cash_out = vec![result("missing", "true")];
    unchanged(&mut l, b.clone(), Error::Invalid("cash-out claim"));
    b.cash_out = vec![result("a", "true")];
    b.cash_out[0].check = "different".into();
    unchanged(&mut l, b, Error::Invalid("cash-out check"));
    let mut b = add(vec![claim("a", "kitchen", 1)], vec![]);
    b.cash_out = vec![result("a", "true")];
    unchanged(&mut l, b, Error::Invalid("cash-out check"));
    // New verified claims need a passing result even if immediately retired.
    unchanged(
        &mut l,
        add(
            vec![verified("a"), claim("b", "hall", 2)],
            vec![edge("b", "a", Relation::Refutes, 2)],
        ),
        Error::CashOutRequired("a".into()),
    );
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out.push(result("a", "true"));
    l.append(b).unwrap();
    let mut b = add(vec![claim("b", "hall", 2)], vec![]);
    b.cash_out.push(result("a", "true"));
    l.append(b).unwrap(); // Preserved verification, but a read still abstains on conflict.
    assert!(matches!(
        l.resolve(Some("device:7"), "location", 2),
        Resolution::Abstain(Abstain::Conflict(_))
    ));
}

#[test]
fn future_retirement_cash_out_and_new_claim_exception() {
    let mut l = Ledger::new();
    let mut b = add(vec![verified("a")], vec![]);
    b.cash_out = vec![result("a", "true")];
    l.append(b).unwrap();
    let mut b = add(
        vec![claim("b", "hall", 2)],
        vec![edge("b", "a", Relation::Refutes, 100)],
    );
    b.cash_out = vec![result("a", "false")]; // Optional retired evidence need not pass.
    l.append(b).unwrap();
    assert!(matches!(
        l.resolve(Some("device:7"), "location", 2),
        Resolution::Abstain(Abstain::Conflict(_))
    ));
    l.append(add(vec![claim("c", "hall", 3)], vec![])).unwrap();
    let mut b = add(
        vec![verified("d")],
        vec![edge("b", "d", Relation::Supersedes, 100)],
    );
    b.cash_out = vec![result("d", "false")];
    unchanged(&mut l, b, Error::CashOutFailed("d".into()));
    assert_eq!(Ledger::reload(&l.snapshot().unwrap()).unwrap(), l);
}
