// Real DEV-CI compiled replay, not protected-world semantic/native acceptance.
// Every case owns one independent Store/attempt. No failed candidate is repaired
// or re-evaluated, and a positive review is a protected fixture ASSERTION only.
#[tokio::test]
async fn compiled_replay_cannot_replace_explicit_state_review_and_retains_decision() {
    use coglet_hub::build::operator::PrivateStateDecision;
    for mode in ["missing", "uncertain", "undo", "foreign", "positive"] {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("kernel.db");
        let mut store = Store::open(&database).unwrap();
        let f = r3_fixture(&float_wat(), false);
        let (candidate, episode) = setup(&f);
        let rebuild = || candidate.optimizer_build("repo:game", Some("11".repeat(32)), &"aa".repeat(16)).unwrap();
        let mut pin = pins(rebuild().scope().clone(), &suite(&episode));
        match mode {
            "missing" => pin.state_preservation = None,
            "uncertain" => pin.state_preservation.as_mut().unwrap().decision = PrivateStateDecision::Uncertain,
            "undo" => pin.state_preservation.as_mut().unwrap().decision = PrivateStateDecision::RequiresDataUndo,
            "foreign" => pin.state_preservation.as_mut().unwrap().scope.manifest_sha256 = "99".repeat(32),
            _ => (),
        }
        let expected = serde_json::to_value(&pin.state_preservation).unwrap();
        let scope = pin.scope.clone();
        let epoch = Arc::new(AuthorityEpoch::open(&mut store, "optimizer").unwrap());
        let operator = Operator::new(
            pin,
            ed25519_dalek::SigningKey::from_bytes(&[67; 32]).verifying_key(),
            epoch,
            Arc::new(|| Ok(100)),
        ).unwrap();
        let (peer, _remote) = tokio::net::UnixStream::pair().unwrap();
        let a = operator.evaluate(&mut store, &peer, rebuild(), suite(&episode), None).unwrap();
        assert_eq!(a.report().status, "passed", "the actual replay passed in {mode}");
        let b = binding(&scope);
        let built = a.built_candidate(&b).unwrap();
        a.verify(a.report(), &b).unwrap();
        assert_eq!(a.compatibility(&b, &built).is_ok(), mode == "positive", "{mode}");
        // Read the original retained CBOR through a separate connection. The
        // assertion/absence must commit atomically with the actual native report.
        let db = rusqlite::Connection::open(&database).unwrap();
        let read = || db.query_row("SELECT report FROM optimizer_native_evaluations_v1", [], |r| r.get::<_,Vec<u8>>(0)).unwrap();
        let before = read();
        let record = coglet_proto::wire::decode(&before).unwrap();
        assert_eq!(record["private_state_review"], expected, "{mode}");
        let recompiled = f.builder.compile(&f.request).unwrap();
        assert!(a.qualify_installed(recompiled).is_err(),
            "{mode}: compiled replay/state review without an actual receiver admission is not installed qualification");
        assert_eq!(before, read(), "no report refresh in {mode}");
        // A changed protected decision cannot be attached later to rearm this
        // burned attempt. There is intentionally no state-review attachment API.
        assert!(operator.evaluate(&mut store, &peer, rebuild(), suite(&episode), None).is_err(), "one burn in {mode}");
    }
}
