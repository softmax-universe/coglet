use coglet_proto::manage_patch::{Patch, PatchError, code_tree_hash};
use coglet_proto::mcp_skill_patch::{
    SkillManifest, SkillResource, encode_skill_segment, project_uri_paths, skill_slug,
    stage_mcp_skill_patch,
};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn assert_path(path: &str) {
    let parts: Vec<_> = path.split('/').collect();
    assert!((1..=32).contains(&parts.len()), "{path}");
    for p in parts {
        assert!((1..=128).contains(&p.len()), "{path}");
        assert!(!matches!(p, "." | "..") && !p.eq_ignore_ascii_case(".git"));
        assert!(
            p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        );
    }
}

fn fixture() -> (
    SkillManifest,
    BTreeMap<String, Vec<u8>>,
    BTreeMap<String, String>,
) {
    let fetched: BTreeMap<String, Vec<u8>> = BTreeMap::from([
        (
            "skill://review/SKILL.md".into(),
            b"---\nname: review\n---\nReview safely.\n".to_vec(),
        ),
        (
            "skill://review/references/guide.txt".into(),
            vec![0, 255, 0x80, 10],
        ),
        ("skill://review/empty".into(), Vec::new()),
    ]);
    let manifest = SkillManifest {
        uri: "skill://review/SKILL.md".into(),
        resources: fetched
            .iter()
            .map(|(uri, bytes)| SkillResource {
                uri: uri.clone(),
                digest: format!("sha256:{}", hex::encode(Sha256::digest(bytes))),
                size: bytes.len() as u64,
            })
            .collect(),
    };
    let current = BTreeMap::from([
        ("bin/step.wasm".into(), "0061736d01000000".into()),
        ("skills/local/SKILL.md".into(), hex::encode("local")),
    ]);
    (manifest, fetched, current)
}

#[test]
fn segments_escape_reserved_names_and_preserve_clean_ascii() {
    for name in ["SKILL.md", "guide.txt", "some_name-1", "a..b", "dots."] {
        assert_eq!(encode_skill_segment(name), name);
    }
    let names = [
        "",
        ".",
        "..",
        ".git",
        ".GIT",
        "._value",
        "._empty",
        "._opaque",
        "._suffix.",
        "._sha256-abc",
        "_x2e",
        "_x5f",
        "é",
        "%2f",
        "~",
        "a/b",
        "a b",
        "a:b",
    ];
    let encoded: BTreeSet<_> = names
        .iter()
        .map(|name| encode_skill_segment(name))
        .collect();
    assert_eq!(encoded.len(), names.len());
    for name in &encoded {
        assert_path(name);
    }
    assert_eq!(encode_skill_segment("é"), "_xc3_xa9");
    assert_eq!(encode_skill_segment("%2f"), "_x252f");
    assert_ne!(encode_skill_segment("_x2e"), encode_skill_segment("."));
}

#[test]
fn uri_projection_handles_prefix_opaque_empty_and_suffix_collisions() {
    let uris: Vec<String> = [
        "skill://host/a",
        "skill://host/a/b",
        "skill://host/a/._value",
        "skill://host/a?x=1#f",
        "skill://host/a?x=2",
        "skill://host/a#x=1",
        "urn:example:opaque",
        "urn://._opaque/example:opaque",
        "skill://host//a",
        "skill://host/a/",
        "skill://host/a/._empty",
        "skill://host/._suffix._x3fx_x3d1_x23f",
        "skill://host/%2e%2e",
        "skill://host/..",
        "skill://host/_x2e_x2e",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let paths = project_uri_paths(&uris).unwrap();
    assert!(paths["skill://host/a"].ends_with("/a/._value"));
    assert!(paths["urn:example:opaque"].contains("/._opaque/"));
    assert!(paths["skill://host/a?x=1#f"].contains("/._suffix."));
    assert!(paths["skill://host//a"].contains("/._empty/"));
    assert_eq!(paths.values().collect::<BTreeSet<_>>().len(), uris.len());
    for path in paths.values() {
        assert_path(path);
    }
    let mut reversed = uris.clone();
    reversed.reverse();
    assert_eq!(paths, project_uri_paths(&reversed).unwrap());
    for a in paths.values() {
        for b in paths.values() {
            assert!(
                !b.starts_with(&format!("{a}/")),
                "{a} is a file and parent of {b}"
            );
        }
    }
}

#[test]
fn hashes_overlong_segments_and_deep_tails_without_aliasing_literal_sentinels() {
    assert_eq!(encode_skill_segment(&"a".repeat(128)), "a".repeat(128));
    let long = "a".repeat(129);
    let hashed = encode_skill_segment(&long);
    assert_eq!(
        hashed,
        format!("._sha256-{}", hex::encode(Sha256::digest(long.as_bytes())))
    );
    assert_ne!(hashed, encode_skill_segment(&hashed));
    let uris = vec![
        format!("skill://host/{long}"),
        format!("skill://host/{hashed}"),
        format!("skill://host/{}a", "d/".repeat(64)),
        format!("skill://host/{}b", "d/".repeat(64)),
        format!("skill://host/a?{}", "x".repeat(129)),
    ];
    let paths = project_uri_paths(&uris).unwrap();
    assert_eq!(paths.values().collect::<BTreeSet<_>>().len(), uris.len());
    for path in paths.values() {
        assert_path(path);
    }
    assert!(paths[&uris[2]].contains("._sha256-"));
    assert_ne!(paths[&uris[2]], paths[&uris[3]]);
}

#[test]
fn malformed_uris_and_dynamic_manifests_refuse() {
    for uri in [
        "/local",
        "1bad:thing",
        ":thing",
        "a b:thing",
        "skill://h/a\n",
        "skill://h/a b",
    ] {
        assert!(project_uri_paths(&[uri.into()]).is_err(), "{uri:?}");
    }
    for value in [
        serde_json::json!({"uri":"skill://h/SKILL.md","resources":"dynamic"}),
        serde_json::json!({"uri":"skill://h/SKILL.md"}),
        serde_json::json!({"uri":"skill://h/SKILL.md","resources":[{"uri":"x","digest":"x","size":-1}]}),
    ] {
        assert!(serde_json::from_value::<SkillManifest>(value).is_err());
    }
}

#[test]
fn integrity_refusal_is_exact_and_does_not_mutate_snapshots() {
    let (manifest, fetched, current) = fixture();
    let original = current.clone();
    let mut wrong = fetched.clone();
    wrong.get_mut(&manifest.uri).unwrap()[0] ^= 1;
    assert_eq!(
        stage_mcp_skill_patch(&manifest, &wrong, &current, 1).unwrap_err(),
        PatchError::Invalid("skill_digest")
    );
    wrong.get_mut(&manifest.uri).unwrap().push(1);
    assert_eq!(
        stage_mcp_skill_patch(&manifest, &wrong, &current, 1).unwrap_err(),
        PatchError::Invalid("skill_size")
    );
    for digest in [
        "sha256:aa".to_string(),
        "SHA256:".to_string() + &"00".repeat(32),
        "sha256:".to_string() + &"AB".repeat(32),
        "sha256:".to_string() + &"gg".repeat(32),
    ] {
        let mut bad = manifest.clone();
        bad.resources[0].digest = digest;
        assert_eq!(
            stage_mcp_skill_patch(&bad, &fetched, &current, 1).unwrap_err(),
            PatchError::Invalid("skill_digest")
        );
    }
    assert_eq!(current, original);
}

#[test]
fn manifest_entry_file_set_root_and_conflicting_duplicates_refuse() {
    let (manifest, fetched, current) = fixture();
    let mut duplicate = manifest.clone();
    duplicate.resources.push(duplicate.resources[0].clone());
    assert_eq!(
        stage_mcp_skill_patch(&manifest, &fetched, &current, 1)
            .unwrap()
            .files,
        stage_mcp_skill_patch(&duplicate, &fetched, &current, 1)
            .unwrap()
            .files
    );
    duplicate.resources.last_mut().unwrap().size += 1;
    assert_eq!(
        stage_mcp_skill_patch(&duplicate, &fetched, &current, 1).unwrap_err(),
        PatchError::Invalid("conflicting_manifest")
    );
    let mut missing = fetched.clone();
    missing.remove(&manifest.uri);
    assert!(stage_mcp_skill_patch(&manifest, &missing, &current, 1).is_err());
    let mut extra = fetched.clone();
    extra.insert("skill://review/extra".into(), vec![]);
    assert!(stage_mcp_skill_patch(&manifest, &extra, &current, 1).is_err());
    let mut absent_entry = manifest.clone();
    absent_entry.resources.retain(|r| r.uri != manifest.uri);
    assert_eq!(
        stage_mcp_skill_patch(&absent_entry, &fetched, &current, 1).unwrap_err(),
        PatchError::Invalid("skill_entry")
    );
    for uri in [
        "skill://review-other/file",
        "skill://other/file",
        "/data/private",
        "/logs/events",
        "skill://review/",
    ] {
        let mut bad = manifest.clone();
        let old = bad.resources[0].uri.clone();
        bad.resources[0].uri = uri.into();
        let mut files = fetched.clone();
        let content = files.remove(&old).unwrap();
        files.insert(uri.into(), content);
        assert!(
            stage_mcp_skill_patch(&bad, &files, &current, 1).is_err(),
            "{uri}"
        );
    }
    let mut bad = manifest.clone();
    bad.uri = "skill://review/README.md".into();
    assert!(stage_mcp_skill_patch(&bad, &fetched, &current, 1).is_err());
}

#[test]
fn skill_paths_are_confined_bounded_and_file_parent_safe() {
    let (mut manifest, mut fetched, current) = fixture();
    for tail in [
        "a".into(),
        "a/b".into(),
        "a/._value".into(),
        "../sibling/file".into(),
        "%2e%2e/escape".into(),
        "/absolute".into(),
        "._opaque".into(),
        "._suffix.".into(),
        "a".repeat(129),
        format!("{}file", "d/".repeat(64)),
    ] {
        let uri = format!("skill://review/{tail}");
        manifest.resources.push(SkillResource {
            uri: uri.clone(),
            digest: format!("sha256:{}", hex::encode(Sha256::digest([]))),
            size: 0,
        });
        fetched.insert(uri, vec![]);
    }
    let staged = stage_mcp_skill_patch(&manifest, &fetched, &current, 1).unwrap();
    let prefix = format!("skills/{}/", skill_slug("skill://review").unwrap());
    let paths: BTreeSet<_> = staged.files.iter().map(|f| f.path.as_str()).collect();
    for path in &paths {
        assert_path(path);
        assert!(path.starts_with(&prefix));
    }
    assert!(paths.contains(format!("{prefix}SKILL.md").as_str()));
    assert!(paths.contains(format!("{prefix}references/guide.txt").as_str()));
    assert!(paths.contains(format!("{prefix}a/._value").as_str()));
    assert_ne!(
        skill_slug("skill://one/review").unwrap(),
        skill_slug("skill://two/review").unwrap()
    );
}

#[test]
fn staging_is_sorted_deterministic_and_round_trips_signed_patch_prepare() {
    let (mut manifest, fetched, current) = fixture();
    let staged = stage_mcp_skill_patch(&manifest, &fetched, &current, 8).unwrap();
    manifest.resources.reverse();
    assert_eq!(
        serde_json::to_value(&staged).unwrap(),
        serde_json::to_value(stage_mcp_skill_patch(&manifest, &fetched, &current, 8).unwrap())
            .unwrap()
    );
    assert!(staged.files.windows(2).all(|w| w[0].path < w[1].path));
    let key = SigningKey::from_bytes(&[7; 32]);
    let hub = hex::encode(key.verifying_key().as_bytes());
    let coglet = format!("coglet:{}", "ab".repeat(32));
    let unsigned = staged.with_signature(&"00".repeat(64)).unwrap();
    assert!(
        unsigned
            .prepare(&hub, &coglet, &current, Some(&staged.base), 7, |_| Ok(()))
            .is_err()
    );
    let signature = hex::encode(
        key.sign(&unsigned.preimage(&hub, &coglet).unwrap())
            .to_bytes(),
    );
    let signed = staged.with_signature(&signature).unwrap();
    let bytes = coglet_proto::wire::encode(signed.value()).unwrap();
    let patch = Patch::decode(&bytes).unwrap();
    let candidate = patch
        .prepare(&hub, &coglet, &current, Some(&staged.base), 7, |files| {
            assert_eq!(files["bin/step.wasm"], current["bin/step.wasm"]);
            Ok(())
        })
        .unwrap();
    assert_eq!(candidate.generation(), 8);
    assert_eq!(candidate.revision(), staged.revision);
    assert_eq!(code_tree_hash(candidate.files()).unwrap(), staged.revision);
    assert_eq!(code_tree_hash(&current).unwrap(), staged.base);
    for (path, bytes) in &current {
        assert_eq!(&candidate.files()[path], bytes);
    }
    let slug = skill_slug("skill://review").unwrap();
    for (uri, content) in fetched {
        let path = format!(
            "skills/{slug}/{}",
            uri.strip_prefix("skill://review/").unwrap()
        );
        assert_eq!(candidate.files()[&path], hex::encode(content));
    }
    assert!(
        patch
            .prepare(&hub, &coglet, &current, Some(&staged.base), 8, |_| Ok(()))
            .is_err()
    );
    assert!(
        patch
            .prepare(
                &hub,
                &coglet,
                &BTreeMap::new(),
                Some(&staged.base),
                7,
                |_| Ok(())
            )
            .is_err()
    );
    assert!(
        patch
            .prepare(&hub, &coglet, &current, Some(&staged.base), 7, |_| Err(
                PatchError::Invalid("executable")
            ))
            .is_err()
    );
}

#[test]
fn file_count_size_generation_and_existing_tree_collisions_are_bounded() {
    let (manifest, fetched, mut current) = fixture();
    assert!(stage_mcp_skill_patch(&manifest, &fetched, &current, 0).is_err());
    let mut huge = manifest.clone();
    huge.resources[0].size = u64::MAX;
    assert!(stage_mcp_skill_patch(&huge, &fetched, &current, 1).is_err());
    let mut many = manifest.clone();
    many.resources = vec![manifest.resources[0].clone(); 4097];
    assert!(stage_mcp_skill_patch(&many, &fetched, &current, 1).is_err());
    let slug = skill_slug("skill://review").unwrap();
    current.insert(format!("skills/{slug}"), "00".into());
    assert_eq!(
        stage_mcp_skill_patch(&manifest, &fetched, &current, 1).unwrap_err(),
        PatchError::Invalid("file_directory_collision")
    );
    current.remove(&format!("skills/{slug}"));
    current.insert("/data/no".into(), "00".into());
    assert!(stage_mcp_skill_patch(&manifest, &fetched, &current, 1).is_err());
}

#[test]
fn maximum_unique_manifest_is_accepted_and_one_more_refuses() {
    let (mut manifest, mut fetched, current) = fixture();
    for i in manifest.resources.len()..4096 {
        let uri = format!("skill://review/f{i}");
        manifest.resources.push(SkillResource {
            uri: uri.clone(),
            digest: format!("sha256:{}", hex::encode(Sha256::digest([]))),
            size: 0,
        });
        fetched.insert(uri, vec![]);
    }
    assert_eq!(
        stage_mcp_skill_patch(&manifest, &fetched, &current, 1)
            .unwrap()
            .files
            .len(),
        4096
    );
    manifest.resources.push(manifest.resources[0].clone());
    assert!(stage_mcp_skill_patch(&manifest, &fetched, &current, 1).is_err());
}
