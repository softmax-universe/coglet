//! Synthetic bytes live in the trusted local corpus, not in metadata-only Store
//! rows. Exercise the production materialization boundary before returning them.
use super::*;
use coglet_hub::memory_boundary::Record;
use sha2::Digest;
use std::cell::Cell;

const WORK: &str = "SYNTHETIC-WORK-SECRET-2bb614";
const PERSONAL: &str = "SYNTHETIC-PERSONAL-SECRET-39a2c7";

fn plant(f: &mut Fixture, name: &str, canary: &str) -> Record {
    f.source.source = format!("{name}-source");
    f.source.owner = format!("{name}-owner");
    f.source.scope = name.into();
    f.access.source = f.source.clone();
    f.configured_at(11);
    let record = Record {
        id: format!("{name}-record"),
        revision: 1,
        source: f.source.clone(),
        text_digest: hex::encode(sha2::Sha256::digest(canary.as_bytes())),
    };
    f.store
        .memory_retain_record(&f.witness, &Purpose::Query, &record, Some(11))
        .unwrap();
    let intent = f.intent();
    f.store.memory_admit(&f.witness, &intent, Some(11)).unwrap();
    record
}

fn refused(f: &mut Fixture, w: &Witness, i: &Intent, record: &Record, canary: &str) {
    let calls = Cell::new(0);
    let result = f.store.memory_materialize(
        w,
        i,
        std::slice::from_ref(record),
        || Some(12),
        || {
            calls.set(calls.get() + 1);
            Ok(canary.to_owned())
        },
    );
    assert!(
        matches!(
            result,
            Err(coglet_hub::Error::Denied | coglet_hub::Error::Authority(_))
        ),
        "expected authority/purpose refusal, got {result:?}"
    );
    assert_eq!(calls.get(), 0, "denied corpus bytes must never be loaded");
    assert!(!format!("{result:?}").contains(canary));
}

#[test]
fn memory_boundary_work_personal_canaries_require_exact_authority_purpose_and_grant() {
    // Independently authorized work/personal targets in the SAME Store database:
    // foreign bytes exist locally, but may not cross the materialization gate.
    let mut work = Fixture::new();
    let work_record = plant(&mut work, "work", WORK);
    let mut personal = Fixture::at(work.root.clone());
    let personal_record = plant(&mut personal, "personal", PERSONAL);
    for (f, own, foreign, canary, other) in [
        (&mut work, &work_record, &personal_record, WORK, PERSONAL),
        (
            &mut personal,
            &personal_record,
            &work_record,
            PERSONAL,
            WORK,
        ),
    ] {
        let intent = f.intent();
        let witness = f.witness.clone();
        let result = f
            .store
            .memory_materialize(
                &witness,
                &intent,
                std::slice::from_ref(own),
                || Some(12),
                || Ok(canary.to_owned()),
            )
            .unwrap();
        assert_eq!(
            result, canary,
            "positive control must load the planted bytes"
        );
        assert!(!result.contains(other));
        refused(f, &witness, &intent, foreign, other);
        for field in 0..5 {
            let mut wrong = witness.clone();
            match field {
                0 => wrong.hub = SecretKey::generate().public(),
                1 => wrong.device = SecretKey::generate().public(),
                2 => wrong.scope.actor = format!("hub:{}", SecretKey::generate().public()),
                3 => wrong.grant.generation -= 1,
                _ => wrong.delegation_generation -= 1,
            }
            refused(f, &wrong, &intent, own, canary);
        }
        for purpose in [
            Purpose::ProviderDisclosure {
                provider: "external".into(),
            },
            Purpose::Write,
        ] {
            let mut wrong = intent.clone();
            wrong.purpose = purpose;
            refused(f, &witness, &wrong, own, canary);
        }
        // Revoke from a second Store, then exercise the already-admitted intent.
        f.second()
            .memory_revoke_grant(&f.access, f.access.generation + 1, Some(12))
            .unwrap();
        refused(f, &witness, &intent, own, canary);
        assert!(
            f.store
                .memory_publication(&witness, &intent, Some(12))
                .is_err()
        );
    }
}
