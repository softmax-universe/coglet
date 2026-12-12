//! Actual Aurora patch -> retained snapshot -> pinned key-free Wasm build.
use super::*;
use coglet_hub::build::operator::FactorySourceRecipe;
use coglet_hub::build::{BuildRequest, Builder, Candidate};
#[path = "../build/fixture.rs"]
mod recipe_fixture;

fn build(
    f: &mut Fixture,
    store: &mut Store,
    dispatcher: &FactorySourceDispatcher,
    worker: &AuroraWorker,
    builder: &Builder,
    request: &BuildRequest,
) -> coglet_hub::Result<Option<Candidate>> {
    let (manifest, code) = f.factory.deployment();
    let deployment = FactoryDeployment {
        manifest,
        code,
        source: f.factory.owner.clone(),
    };
    let job = f.job.value().clone();
    let peer = &f.peer;
    f.factory.host(|runtime, db, catalog, grants| {
        dispatcher.build(
            store,
            peer,
            &job,
            &mut LocalFactoryGuest {
                runtime,
                db,
                catalog,
                grants,
                deployment: &deployment,
                engine: &Wamr::interpreter().allow_db(),
                inbox_actor: &format!("hub:{}", "a".repeat(64)),
                runtime_bytes: 32 * 1024 * 1024,
                stack_bytes: 65_536,
            },
            FactorySourceRecipe {
                worker,
                builder,
                request,
            },
        )
    })
}

#[tokio::test]
async fn retained_patch_builds_after_source_removal_and_refuses_replacement_or_wrong_recipe() {
    tokio::task::spawn_blocking(|| {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let mut f = Fixture::new();
        let recipe = recipe_fixture::fixture_with_version(recipe_fixture::WAT, None, "1.0");
        let source = f.root.path().join("source");
        std::fs::remove_file(source.join("skill.txt")).unwrap();
        let mut disclosed = BTreeMap::new();
        for name in ["guest.wat", "manifest.json"] {
            let mut bytes = std::fs::read(recipe.dir.path().join(name)).unwrap();
            if name == "guest.wat" { bytes.extend_from_slice(b"\n;; original admitted source\n"); }
            std::fs::write(source.join(name), &bytes).unwrap();
            disclosed.insert(name, hex::encode(bytes));
        }
        // Untouched context must survive the patch, not be silently dropped.
        std::fs::write(source.join("readonly.txt"), b"retained context").unwrap();
        disclosed.insert("readonly.txt", hex::encode(b"retained context"));
        std::fs::write(recipe.dir.path().join("readonly.txt"), b"retained context").unwrap();
        let expected_tree = recipe_fixture::source_tree(recipe.dir.path());
        let request = BuildRequest { source_tree: expected_tree.clone(), profile_id: "integer-v1".into() };
        let manifest: Value = serde_json::from_slice(&std::fs::read(source.join("manifest.json")).unwrap()).unwrap();
        let mut job = f.job.value().clone();
        job["target"] = manifest["id"].clone();
        job["edit_paths"] = json!(["guest.wat"]);
        f.job = WorkerJob::from_admitted(job).unwrap();
        let server = wire::Server::new();
        let mut store = f.store();
        let mut pin = f.pin(&server.worker());
        pin.disclosure_sha256 = hash(&serde_json::to_vec(&disclosed).unwrap());
        let dispatcher = f.dispatcher(&mut store, pin);
        assert!(build(&mut f, &mut store, &dispatcher, &server.worker(), &recipe.builder, &request).unwrap().is_none());
        let patch = json!({"/code/guest.wat":hex::encode(recipe_fixture::WAT)});
        server.finish_files(&f.job, patch.clone());
        std::fs::remove_dir_all(&source).unwrap();
        // Neither the original path nor the Builder's configured source path is
        // authoritative after capture; both can disappear before compilation.
        std::fs::remove_dir_all(recipe.dir.path()).unwrap();
        let compiled = build(&mut f, &mut store, &dispatcher, &server.worker(), &recipe.builder, &request).unwrap().unwrap();
        assert_eq!(compiled.wasm(), wat::parse_str(recipe_fixture::WAT).unwrap());
        assert_eq!(compiled.provenance()["source_tree"], expected_tree);
        assert_eq!(compiled.signing_invocations().count(), 0);
        drop(store);
        let mut store = f.store();
        assert!(build(&mut f, &mut store, &dispatcher, &server.worker(), &recipe.builder, &request).unwrap().is_some());
        let wrong = BuildRequest { source_tree: "0".repeat(64), profile_id: request.profile_id.clone() };
        assert!(build(&mut f, &mut store, &dispatcher, &server.worker(), &recipe.builder, &wrong).is_err());
        server.finish_files(&f.job, json!({"/code/guest.wat":hex::encode(format!("{}\n;; replacement", recipe_fixture::WAT))}));
        assert!(build(&mut f, &mut store, &dispatcher, &server.worker(), &recipe.builder, &request).is_err());
        server.finish_files(&f.job, patch);
        assert!(build(&mut f, &mut store, &dispatcher, &server.worker(), &recipe.builder, &request).unwrap().is_some());
        let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
        for sql in ["DELETE FROM factory_source_candidates_v1", "UPDATE factory_source_candidates_v1 SET binding='other'", "INSERT OR REPLACE INTO factory_source_candidates_v1 SELECT * FROM factory_source_candidates_v1"] {
            assert!(db.execute(sql, []).is_err());
        }
        assert_eq!(server.posts(), 1);
        let record = f.factory.committed(|_,db| db.factory_ticket_current(&f.factory.owner, f.job.value()["ticket"].as_str().unwrap()).unwrap());
        assert_eq!(serde_json::from_str::<Value>(&record).unwrap()["state"], "building");
    }).await.unwrap();
}
