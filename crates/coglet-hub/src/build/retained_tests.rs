use super::*;
#[test]
fn historical_publication_is_not_reinterpreted_or_mutated() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("kernel.db")).unwrap();
    let id = "ad".repeat(16);
    let bytes = b"historical Git bundle custody";
    let legacy = json!({"signed":{"statement":{"purpose":"hub-ref"},"signature":"00"},"provenance":{"version":"0.1"},"reproduction":{}});
    for (uid, metadata) in [
        (7, legacy.clone()),
        (8, {
            let mut v = legacy;
            v["format"] = json!("manage.patch/v1");
            v
        }),
    ] {
        let metadata = serde_json::to_vec(&metadata).unwrap();
        store
            .db
            .execute(
                "INSERT INTO build_artifacts VALUES(?1,?2,'historical-intent',?3,?4,?5)",
                params![uid, id, metadata, bytes.as_slice(), hash(bytes)],
            )
            .unwrap();
        assert!(store.build_artifact(uid, &id).is_err());
        let actual: (Vec<u8>, Vec<u8>, String) = store
            .db
            .query_row(
                "SELECT metadata,bundle,intent FROM build_artifacts WHERE uid=?1 AND id=?2",
                params![uid, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            actual,
            (metadata, bytes.to_vec(), "historical-intent".into())
        );
    }
}
