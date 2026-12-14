#![cfg(target_os = "linux")]
use coglet_hub::Store;
use coglet_proto::manage_patch::Patch;
use serde_json::json;
#[allow(dead_code)]
#[path = "../build/fixture.rs"]
mod build_fixture;
#[path = "../build/signing_fixture.rs"]
#[allow(dead_code)]
mod signing_fixture;
use build_fixture::{WAT, fixture_with_version, hash};
use signing_fixture::Signing;
fn fixture() -> build_fixture::Fixture {
    fixture_with_version(WAT, None, "1.0")
}

#[test]
fn compact_tree_retains_exact_recipe_in_sole_store_across_reopen() {
    let f = fixture();
    assert_eq!(
        build_fixture::source_tree(f.dir.path()),
        f.request.source_tree
    );
    let mut s = Signing::new();
    let a = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    let recipe = hex::decode(a.reproduction["recipe"].as_str().unwrap()).unwrap();
    let digest = a.provenance["recipe_sha256"].as_str().unwrap();
    assert_eq!(hash(&recipe), digest);
    assert!(
        recipe.len() > 65536,
        "exercise real full lock/toolchain recipe"
    );
    let files = a.signed["files"].as_array().unwrap();
    assert!(
        !files.iter().any(|file| file["path"] == "build/recipe.lock"),
        "recipe custody belongs to build service, not runtime code"
    );
    assert_eq!(s.store.build_evidence(digest).unwrap().unwrap(), recipe);
    let database = s.root.path().join("kernel.db");
    drop(s.store);
    let reopened = Store::open(database).unwrap();
    assert_eq!(reopened.build_evidence(digest).unwrap().unwrap(), recipe);
    assert_eq!(
        reopened
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        a
    );
}
#[test]
fn embedded_recipe_historical_fixture_recovers_without_compaction() {
    let f = fixture();
    let mut s = Signing::new();
    let mut historical = s
        .sign(f.builder.compile(&f.request).unwrap(), || Some(100))
        .unwrap();
    // Reconstruct the previous publication layout under fixture identities. This
    // is an explicitly labelled historical-format control, not production proof.
    let mut files: std::collections::BTreeMap<String, String> = historical.signed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["path"].as_str().unwrap().to_owned(),
                file["bytes"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    files.insert(
        "build/recipe.lock".into(),
        historical.reproduction["recipe"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    historical.signed["files"] = json!(
        files
            .iter()
            .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
            .collect::<Vec<_>>()
    );
    historical.signed["revision"] =
        json!(coglet_proto::manage_patch::code_tree_hash(&files).unwrap());
    let unsigned = Patch::from_value(historical.signed.clone()).unwrap();
    let coglet = s.provision.signed["statement"]["coglet"].as_str().unwrap();
    historical.signed["signature"] = json!(hex::encode(
        s.hub
            .sign(
                &unsigned
                    .preimage(&s.hub.public().to_string(), coglet)
                    .unwrap()
            )
            .to_bytes()
    ));
    historical.patch = coglet_proto::wire::encode(&historical.signed).unwrap();
    Patch::decode(&historical.patch)
        .unwrap()
        .verify(&s.hub.public().to_string(), coglet)
        .unwrap();
    let database = s.root.path().join("historical.db");
    drop(Store::open(&database).unwrap());
    let metadata = serde_json::to_vec(&historical).unwrap();
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute(
        "INSERT INTO build_artifacts VALUES(?1,?2,?3,?4,?5,?6)",
        rusqlite::params![
            42,
            s.request.operation_id,
            "historical-fixture-intent",
            metadata,
            historical.patch,
            hash(&historical.patch)
        ],
    )
    .unwrap();
    drop(db);
    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .build_artifact(42, &s.request.operation_id)
            .unwrap()
            .unwrap(),
        historical
    );
    let db = rusqlite::Connection::open(&database).unwrap();
    let stored: (Vec<u8>, Vec<u8>) = db
        .query_row("SELECT metadata,bundle FROM build_artifacts", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(stored, (metadata, historical.patch));
}
