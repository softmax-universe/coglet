#[cfg(feature = "device")]
#[test]
fn guest_read_signed_code_revision_retains_exposure_and_denies_old_reply() {
    signed_code_cut_denies_old_reply(CodeCut::Wasm);
}

#[cfg(feature = "device")]
#[test]
fn guest_read_signed_auxiliary_code_cut_denies_old_reply() {
    signed_code_cut_denies_old_reply(CodeCut::Auxiliary);
}

#[cfg(feature = "device")]
#[test]
fn guest_read_signed_same_code_generation_denies_old_reply() {
    signed_code_cut_denies_old_reply(CodeCut::GenerationOnly);
}

#[cfg(feature = "device")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeCut {
    Wasm,
    Auxiliary,
    GenerationOnly,
}

#[cfg(feature = "device")]
fn signed_code_cut_denies_old_reply(cut: CodeCut) {
    let dir = tempfile::tempdir().unwrap();
    let (mut setup, _, catalog) = fixture(false);
    setup["initial_files"]["/code/aux.txt"] = json!("00");
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .remove("/data/count");
    let path = dir.path().join("wal");
    let key = iroh::SecretKey::from_bytes(&[37; 32]);
    let router = key.public().to_string();
    let sign = |mut patch: Value| {
        let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
            .unwrap()
            .preimage(&router, OWNER)
            .unwrap();
        patch["signature"] = json!(hex::encode(key.sign(&preimage).to_bytes()));
        patch
    };
    let initial_code: BTreeMap<String, String> = setup["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(path, bytes)| {
            Some((
                path.strip_prefix("/code/")?.to_owned(),
                bytes.as_str().unwrap().to_owned(),
            ))
        })
        .collect();
    let initial_tree = coglet_proto::manage_patch::code_tree_hash(&initial_code).unwrap();
    let root_patch = sign(json!({
        "revision":initial_tree,"generation":1,"signature":"0".repeat(128),
        "files":initial_code.iter().map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
            .collect::<Vec<_>>(),
    }));
    // Catalog-pinned installed fixtures must establish their managed binding
    // in the first frame, not adopt an earlier unmanaged pinned bootstrap.
    let original = configured_service(
        RuntimeService::open_for_install_with_catalog(
            &path,
            &setup,
            8,
            catalog.clone(),
            (
                &json!({"live_commit":initial_tree,"initial":initial_tree,
                "target":OWNER,"router":router,"patch":root_patch}),
                &"0".repeat(32),
                &ReceiptScope {
                    actor: "patch-owner".into(),
                    ticket: None,
                    method: "hub.install".into(),
                },
            ),
            None,
            &|| Ok(0),
        )
        .unwrap(),
        &setup,
    );
    original.lock().unwrap().managed_start().unwrap();
    let mut adapter = session(&original, 1);
    adapter.pump_dispatch(0).unwrap();
    let dequeued = adapter.pop().unwrap();

    let mut replacement = if cut == CodeCut::Wasm {
        fixture(true).0
    } else {
        setup.clone()
    };
    replacement["initial_files"]["/code/aux.txt"] = json!(if cut == CodeCut::Auxiliary {
        "01"
    } else {
        "00"
    });
    let new_code: serde_json::Map<String, Value> = replacement["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/code/"))
        .map(|(path, value)| (path.clone(), value.clone()))
        .collect();
    let relative_code = new_code
        .iter()
        .map(|(path, value)| {
            (
                path.strip_prefix("/code/").unwrap().to_owned(),
                value.as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let (second, attempt) = {
        let mut locked = original.lock().unwrap();
        let (_, base, generation) = locked.managed_patch_basis().unwrap();
        assert_eq!(base, initial_tree);
        assert_eq!(generation, 1);
        let original_pin = locked.guest_read_installed_revision().unwrap();
        let changes = new_code
            .iter()
            .filter(|(path, _)| match cut {
                CodeCut::Wasm => true,
                CodeCut::Auxiliary => *path == "/code/aux.txt",
                // A signed patch must have at least one entry. Reapply the
                // identical bytes to advance only the installed generation.
                CodeCut::GenerationOnly => *path == "/code/bin/step.wasm",
            })
            .map(|(path, value)| json!({"path":path.strip_prefix("/code/").unwrap(),"bytes":value}))
            .collect::<Vec<_>>();
        let tree = coglet_proto::manage_patch::code_tree_hash(&relative_code).unwrap();
        assert_eq!(base == tree, cut == CodeCut::GenerationOnly);
        let patch = sign(json!({"base":base,
            "revision":tree,
            "generation":2,"files":changes,"signature":"0".repeat(128)}));
        let revision = CodeRevision::from_patch(
            json!({"contract_profile":setup["contract_profile"],
                "manifest":replacement["manifest"],"initial_files":new_code}),
            patch,
            router.clone(),
            "1".repeat(32),
            "2".repeat(64),
            ReceiptScope {
                actor: "patch-owner".into(),
                ticket: None,
                method: "manage.patch".into(),
            },
        );
        let receipt = locked.complete_code_revision(&revision, &|| Ok(0)).unwrap();
        assert_eq!(receipt["state"], "applied");
        let first = &setup["inputs"]["trace_id"];
        let second = locked.state.runtime.trace_id.clone().unwrap();
        let before = locked
            .export_guest_read_archive(first, &|_, _| Ok(()))
            .unwrap();
        let after = locked
            .export_guest_read_archive(&second, &|_, _| Ok(()))
            .unwrap();
        let decode = |bytes: &[u8]| -> Value {
            coglet_types::decode_profile(bytes)
                .unwrap()
                .deserialized()
                .unwrap()
        };
        let (before, after) = (decode(&before), decode(&after));
        assert_eq!(
            before["code_hash"] != after["code_hash"],
            cut == CodeCut::Wasm
        );
        assert_eq!(before["manifest_hash"], after["manifest_hash"]);
        assert_eq!(before["final_reads"], after["initial_reads"]);
        assert_eq!(
            before["records"][0]["read_context"]["installed_revision"],
            json!(original_pin)
        );
        let pin = &after["initial_reads"]["pending"]["a".repeat(32)]["installed_revision"];
        assert_eq!(pin, &json!(original_pin));
        assert_ne!(pin, &json!(locked.guest_read_installed_revision().unwrap()));
        assert_eq!(
            before["final_read_attempts"],
            after["initial_read_attempts"]
        );
        assert!(after["initial_read_attempts"]["a".repeat(32)].is_object());
        (second, after["initial_read_attempts"].clone())
    };
    use std::io::Read;
    let (mut writer, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
    crate::socket::write_dequeued_frame(&mut writer, &adapter, None, &dequeued).unwrap();
    drop(writer);
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty(), "read escaped after the signed code cut");
    reply(&mut adapter, json!({}));
    {
        let locked = original.lock().unwrap();
        assert_eq!(
            inbox(&locked)[0]["event"]["payload"],
            guest_read::failure(&json!("a".repeat(32)), "permission_denied")
        );
        assert!(locked.state.guest_read_attempts.is_empty());
    }
    drop(adapter);
    drop(original);
    // Recovery validates the predecessor's final bindings and recognizes the
    // successor's durable permission-denied terminal.
    let mut reopened_setup = setup.clone();
    reopened_setup["inputs"]["trace_id"] = second.clone();
    let reopened = service(&path, &reopened_setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    let bytes = locked
        .export_guest_read_archive(&second, &|_, _| Ok(()))
        .unwrap();
    let trace: Value = coglet_types::decode_profile(&bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(trace["initial_read_attempts"], attempt);
    assert_eq!(trace["final_read_attempts"], json!({}));
}
