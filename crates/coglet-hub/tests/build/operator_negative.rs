
#[tokio::test]
async fn rejected_native_evaluation_is_terminal_and_wrong_environment_refuses() {
    let root=tempfile::tempdir().unwrap();let mut store=Store::open(root.path().join("kernel.db")).unwrap();
    let f=r3_fixture(&float_wat(),false);let (candidate,episode)=setup(&f);
    let build=||candidate.optimizer_build("repo:game",Some("11".repeat(32)),&"aa".repeat(16)).unwrap();
    let mut prediction=native::prediction();prediction.expect[0].expect[0].value=coglet_hub::gate::statements::Scalar::String("not-a-tick".into());
    let failing=||NativeReplaySuite::new("rejecting-native".into(),vec![episode.clone()],prediction.clone()).unwrap();
    let key=ed25519_dalek::SigningKey::from_bytes(&[67;32]);
    let epoch=Arc::new(AuthorityEpoch::open(&mut store,"optimizer").unwrap());
    let pin=pins(build().scope().clone(),&failing());
    let operator=Operator::new(pin.clone(),key.verifying_key(),epoch.clone(),Arc::new(||Ok(100))).unwrap();
    let(peer,_remote)=tokio::net::UnixStream::pair().unwrap();
    let authority=operator.evaluate(&mut store,&peer,build(),failing(),None).unwrap();
    assert_eq!(authority.report().status,"rejected");
    assert!(authority.qualify_installed(f.builder.compile(&f.request).unwrap()).is_err());
    assert!(operator.evaluate(&mut store,&peer,build(),failing(),None).is_err());
    let renamed=NativeReplaySuite::new("renamed-after-failure".into(),vec![episode.clone()],prediction).unwrap();
    let mut renamed_pin=pin;renamed_pin.replay=renamed.pin().unwrap();
    let renamed_operator=Operator::new(renamed_pin,key.verifying_key(),epoch.clone(),Arc::new(||Ok(100))).unwrap();
    assert!(renamed_operator.evaluate(&mut store,&peer,build(),renamed,None).is_err());
    // Same Wasm with an unexecuted different manifest/code tree is not qualified.
    let mut other=episode;other.archive["initial_files"]["/code/extra.txt"]=json!("00");
    let other=suite(&other);let pin=pins(build().scope().clone(),&other);
    let operator=Operator::new(pin,key.verifying_key(),epoch,Arc::new(||Ok(100))).unwrap();
    assert!(operator.evaluate(&mut store,&peer,build(),other,None).is_err());
}
