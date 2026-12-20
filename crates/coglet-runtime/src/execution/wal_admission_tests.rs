use super::*;
use std::io::Write;

const RAW: &str = include_str!("../../examples/trusted-extension-catalog.json");

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["version"] = json!("1.0");
    setup
}
fn catalog(raw: &str) -> TrustedExtensionCatalog {
    TrustedExtensionCatalog::from_pinned_bytes(raw.as_bytes(), &digest(raw.as_bytes())).unwrap()
}
fn origin(s: &Value) -> GatewayOriginPin {
    GatewayOriginPin::from_setup(s, s["inputs"]["trace_id"].as_str().unwrap().into()).unwrap()
}
fn open(p: &Path, s: &Value) -> Result<RuntimeService> {
    RuntimeService::open_with_catalog_and_gateway_origin(p, s, 8, catalog(RAW), Some(origin(s)))
}
fn append(p: &Path, tail: &[u8]) {
    std::fs::OpenOptions::new()
        .append(true)
        .open(p)
        .unwrap()
        .write_all(tail)
        .unwrap();
}
fn unchanged(p: &Path, mut attempt: impl FnMut() -> Result<RuntimeService>) {
    let before = std::fs::read(p).unwrap();
    for _ in 0..2 {
        assert!(attempt().is_err(), "unexpected admission: {}", p.display());
        assert_eq!(std::fs::read(p).unwrap(), before);
    }
}

#[test]
fn wal_admission_matching_established_header_and_body_tails_recover() {
    for tail in [&[0, 1][..], &[0, 0, 0, 8, 0xa1, 0x61][..]] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("wal");
        let s = setup();
        let mut service = open(&p, &s).unwrap();
        service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
        drop(service);
        let complete = std::fs::read(&p).unwrap();
        append(&p, tail);
        assert!(RuntimeService::open_completed(&p, &s, 8).is_err());
        assert_eq!(
            std::fs::read(&p).unwrap(),
            [complete.clone(), tail.to_vec()].concat()
        );
        let service = open(&p, &s).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), complete);
        assert_eq!(service.queued(), 1);
        assert!(DurableStore::open(&p).is_err());
        drop(service);
        drop(open(&p, &s).unwrap());
    }
}

#[test]
fn wal_admission_unbound_foreign_and_mismatched_pins_never_repair() {
    let s = setup();
    for mode in [
        "unbound",
        "catalog",
        "origin",
        "setup",
        "missing-origin",
        "missing-catalog",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("wal");
        if mode == "unbound" {
            drop(RuntimeService::open(&p, &s, 8).unwrap());
        } else {
            drop(open(&p, &s).unwrap());
        }
        append(&p, &[0, 0, 0, 7, 0xa1]);
        unchanged(&p, || {
            let mut pin = origin(&s);
            let mut input = s.clone();
            let raw = if mode == "catalog" {
                format!("{RAW}\n")
            } else {
                RAW.to_owned()
            };
            if mode == "origin" {
                pin.trace_id = "e".repeat(32);
            }
            if mode == "setup" {
                input["initial_files"]["/data/foreign"] = json!("00");
            }
            let cat = if mode == "missing-catalog" {
                TrustedExtensionCatalog::without_artifact(crate::ContractProfile::Surface01)
            } else {
                catalog(&raw)
            };
            RuntimeService::open_with_catalog_and_gateway_origin(
                &p,
                &input,
                8,
                cat,
                (mode != "missing-origin").then_some(pin),
            )
        });
    }
}

#[test]
fn wal_admission_empty_torn_first_corrupt_and_unknown_frame_unchanged() {
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    drop(open(&source, &s).unwrap());
    let valid = std::fs::read(&source).unwrap();
    let mut corrupt = valid.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    let unknown = crate::cbor(
        &json!({"state":{}, "journal":null, "previous":null, "hash":"00", "future_schema":1}),
    )
    .unwrap();
    let unknown = [(unknown.len() as u32).to_be_bytes().to_vec(), unknown].concat();
    for (i, bytes) in [
        vec![],
        vec![0],
        vec![0, 0, 0],
        vec![0, 0, 0, 8, 0xa1],
        vec![0, 0, 0, 0],
        corrupt,
        unknown,
    ]
    .into_iter()
    .enumerate()
    {
        let p = dir.path().join(format!("refuse-{i}"));
        std::fs::write(&p, bytes).unwrap();
        unchanged(&p, || open(&p, &s));
    }
}

#[test]
fn wal_admission_unpinned_first_frame_cannot_be_rebound_by_later_frame() {
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("wal");
    let mut service = RuntimeService::open(&p, &s, 8).unwrap();
    service.state.gateway_origin = Some(origin(&s));
    service.state.catalog_pin = catalog(RAW).pin().map(str::to_owned);
    service
        .store
        .commit(&serde_json::to_value(&service.state).unwrap(), None)
        .unwrap();
    drop(service);
    append(&p, &[0, 0]);
    unchanged(&p, || open(&p, &s));
}

#[test]
fn wal_admission_reserved_unpinned_compatibility_cannot_bootstrap_expected_pins() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup();
    let reserved = dir.path().join("unmanaged-reservation");
    std::fs::write(&reserved, []).unwrap();
    drop(RuntimeService::open(&reserved, &s, 8).unwrap());
    assert!(!std::fs::read(&reserved).unwrap().is_empty());
    unchanged(&reserved, || open(&reserved, &s));
    for mode in ["origin", "catalog", "install"] {
        let p = dir.path().join(mode);
        std::fs::write(&p, []).unwrap();
        unchanged(&p, || {
            RuntimeService::open_configured(
                &p,
                &s,
                8,
                if mode == "catalog" {
                    catalog(RAW)
                } else {
                    TrustedExtensionCatalog::without_artifact(crate::ContractProfile::Surface01)
                },
                (mode == "install").then_some((
                    &json!({"live_commit":"0".repeat(40)}),
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    None,
                )),
                (mode == "origin").then_some(origin(&s)),
                &|| Ok(0),
            )
        });
    }
    let torn = dir.path().join("unmanaged-torn");
    std::fs::write(&torn, [0, 1]).unwrap();
    unchanged(&torn, || RuntimeService::open(&torn, &s, 8));
}

#[test]
fn wal_admission_completed_inspection_is_read_only_and_existing_only() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("wal");
    let s = setup();
    assert!(RuntimeService::open_completed(&p, &s, 8).is_err());
    assert!(!p.exists());
    drop(RuntimeService::open(&p, &s, 8).unwrap());
    let before = std::fs::read(&p).unwrap();
    drop(RuntimeService::open_completed(&p, &s, 8).unwrap());
    assert_eq!(std::fs::read(&p).unwrap(), before);
}

#[test]
fn wal_admission_migration_first_frame_retains_original_setup_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("wal");
    let current = setup();
    let mut legacy = current.clone();
    legacy["manifest"]["version"] = json!("0.1");
    drop(historical_scope(true, || RuntimeService::open(&p, &legacy, 8)).unwrap());
    let complete = std::fs::read(&p).unwrap();
    drop(RuntimeService::open(&p, &current, 8).unwrap());
    append(&p, &[0, 1]);
    drop(RuntimeService::open(&p, &current, 8).unwrap());
    assert_eq!(std::fs::read(&p).unwrap(), complete);
}

#[test]
fn wal_admission_pending_original_flock_survives_owned_service_handoff() {
    if let Ok(path) = std::env::var("COGLET_WAL_ADMISSION_COMPETITOR") {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let expect_owned = std::env::var("COGLET_WAL_EXPECT_OWNED").unwrap() == "1";
        assert_eq!(file.try_lock().is_err(), expect_owned);
        println!("EXECUTED_ORIGINAL_WAL_FLOCK_COMPETITOR");
        return;
    }
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("wal");
    drop(open(&p, &s).unwrap());
    append(&p, &[0, 1]);
    let competitor_path = p.clone();
    let compete = move |owned: bool| {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "execution::wal_admission_tests::wal_admission_pending_original_flock_survives_owned_service_handoff", "--nocapture"])
            .env("COGLET_WAL_ADMISSION_COMPETITOR", &competitor_path)
            .env("COGLET_WAL_EXPECT_OWNED", if owned { "1" } else { "0" })
            .output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("EXECUTED_ORIGINAL_WAL_FLOCK_COMPETITOR")
        );
    };
    let mut store = DurableStore::open_pending(&p, false).unwrap();
    compete(true);
    let at_repair = compete.clone();
    let observed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let marker = observed.clone();
    let before = std::fs::read(&p).unwrap();
    let at_path = p.clone();
    store.before_repair = Some(Box::new(move || {
        assert_eq!(std::fs::read(&at_path).unwrap(), before);
        at_repair(true);
        marker.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    let service = RuntimeService::open_configured_store(
        &p,
        &s,
        8,
        catalog(RAW),
        None,
        Some(origin(&s)),
        &|| Ok(0),
        Some(store),
        false,
    )
    .unwrap();
    assert!(observed.load(std::sync::atomic::Ordering::SeqCst));
    compete(true);
    drop(service);
    compete(false);
}
