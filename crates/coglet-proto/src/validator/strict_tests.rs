use super::*;
use crate::validator::{Limits, pack};
use flate2::{Compression, write::ZlibEncoder};
use sha1::{Digest, Sha1};
use std::io::Write;

fn id(kind: &str, bytes: &[u8]) -> [u8; 20] {
    let mut hash = Sha1::new();
    hash.update(format!("{kind} {}\0", bytes.len()));
    hash.update(bytes);
    hash.finalize().into()
}
fn objects(input: &[(&str, &[u8])]) -> Objects {
    let mut raw = b"PACK\0\0\0\x02".to_vec();
    raw.extend_from_slice(&(input.len() as u32).to_be_bytes());
    for (kind, bytes) in input {
        let kind = match *kind {
            "commit" => 1,
            "tree" => 2,
            "blob" => 3,
            "tag" => 4,
            _ => panic!(),
        };
        let mut n = bytes.len();
        let mut first = (kind << 4) | (n as u8 & 15);
        n >>= 4;
        if n != 0 {
            first |= 128;
        }
        raw.push(first);
        while n != 0 {
            let mut byte = n as u8 & 127;
            n >>= 7;
            if n != 0 {
                byte |= 128;
            }
            raw.push(byte);
        }
        let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
        zip.write_all(bytes).unwrap();
        raw.extend(zip.finish().unwrap());
    }
    let checksum = Sha1::digest(&raw);
    raw.extend_from_slice(&checksum);
    pack::decode(&raw, Limits::default()).unwrap()
}
fn entry(mode: &str, name: &str, oid: [u8; 20]) -> Vec<u8> {
    let mut raw = format!("{mode} {name}\0").into_bytes();
    raw.extend_from_slice(&oid);
    raw
}
// Independent oracle: exact loose bytes, not Git's object constructors.
fn git_fsck(input: &[(&str, &[u8])], tip: [u8; 20]) -> bool {
    use std::{fs, process::Command};
    let path = std::env::temp_dir().join(format!(
        "strict-differential-{}",
        iroh::SecretKey::generate().public()
    ));
    fs::create_dir(&path).unwrap();
    let git = |args: &[&str]| {
        Command::new("/usr/bin/git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(&path)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "--bare"]).status.success());
    for (kind, bytes) in input {
        let name = hex::encode(id(kind, bytes));
        let dir = path.join("objects").join(&name[..2]);
        fs::create_dir_all(&dir).unwrap();
        let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
        write!(zip, "{kind} {}\0", bytes.len()).unwrap();
        zip.write_all(bytes).unwrap();
        fs::write(dir.join(&name[2..]), zip.finish().unwrap()).unwrap();
    }
    let output = git(&[
        "fsck",
        "--full",
        "--strict",
        "--no-reflogs",
        "--no-dangling",
        &hex::encode(tip),
    ]);
    fs::remove_dir_all(path).unwrap();
    output.status.success()
}

#[test]
fn d5c2b_git_differential_commit_headers_and_identity() {
    let valid = valid_commit();
    let text = String::from_utf8(valid.clone()).unwrap();
    let end = valid.windows(2).position(|w| w == b"\n\n").unwrap();
    let mut cases = vec![
        valid.clone(),
        valid[..end + 1].to_vec(),
        valid[..end].to_vec(),
    ];
    for ident in [
        " <> 0 -0000",
        "Test <> \t 123 +9999",
        "Test <> 9223372036854775807 +0000",
        "<a> 1 +0000",
        "Test<a> 1 +0000",
        "Test >a< 1 +0000",
        "Test <a<b> 1 +0000",
        "Test <a> -1 +0000",
        "Test <a> 01 +0000",
        "Test <a> 9223372036854775808 +0000",
        "Test <a> 1 +000",
        "Test <a> 1 +0000 extra",
    ] {
        cases.push(
            text.replace("Test <test@example.invalid> 1 +0000", ident)
                .into_bytes(),
        );
    }
    for (from, to) in [
        ("tree ", "parent "),
        ("author ", "unknown "),
        ("committer ", "author "),
        ("\n\nmessage", "\n\nmes\0sage"),
        (
            "\n\nmessage",
            "\ngpgsig opaque\n continuation\nencoding ISO-8859-1\n\nmessage",
        ),
    ] {
        cases.push(text.replacen(from, to, 1).into_bytes());
    }
    for bytes in cases {
        let input = [("tree", b"".as_slice()), ("commit", bytes.as_slice())];
        assert_eq!(
            check(&objects(&input)).is_ok(),
            git_fsck(&input, id("commit", &bytes)),
            "{:?}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

#[test]
fn d5c2b_git_differential_tree_order_duplicates_and_references() {
    let blob = id("blob", b"payload");
    let empty = id("tree", b"");
    let mut sorted = entry("100644", "foo.bar", blob);
    sorted.extend(entry("40000", "foo", empty));
    let mut reversed = entry("40000", "foo", empty);
    reversed.extend(entry("100644", "foo.bar", blob));
    let mut duplicate = entry("100644", "foo", blob);
    duplicate.extend_from_slice(&sorted);
    for raw in [
        sorted,
        reversed,
        duplicate,
        entry("100644", "a", [0; 20]),
        entry("100644", "a", [1; 20]),
        entry("100644", "a", empty),
    ] {
        let commit = String::from_utf8(valid_commit())
            .unwrap()
            .replace(&hex::encode(empty), &hex::encode(id("tree", &raw)));
        let input = [
            ("blob", b"payload".as_slice()),
            ("tree", b"".as_slice()),
            ("tree", raw.as_slice()),
            ("commit", commit.as_bytes()),
        ];
        assert_eq!(
            check(&objects(&input)).is_ok(),
            git_fsck(&input, id("commit", commit.as_bytes())),
            "tree bytes {raw:?}"
        );
    }
}

#[test]
fn d5c2b_module_only_fallback_dispatch() {
    for name in [
        "ordinary",
        "gitmod~1",
        "gi7d29~1",
        "~1234567",
        "ordinary~file",
        "gitmod~1\u{200c}",
    ] {
        let tree = entry("100644", name, id("blob", b"# harmless\n"));
        check(&objects(&[("blob", b"# harmless\n"), ("tree", &tree)])).unwrap();
        assert_eq!(
            metadata::classify(name).modules,
            matches!(name, "gitmod~1" | "~1234567"),
            "{name:?}"
        );
    }
    for c in (0x200c..=0x200f)
        .chain(0x202a..=0x202e)
        .chain(0x206a..=0x206f)
        .chain(std::iter::once(0xfeff))
    {
        let name = format!("ordinary{}name", char::from_u32(c).unwrap());
        let tree = entry("100644", &name, id("blob", b"x"));
        check(&objects(&[("blob", b"x"), ("tree", &tree)])).unwrap();
        assert!(!metadata::classify(&name).modules);
    }
}

fn metadata_oracle(name: &str, payload: &[u8], directory: bool) -> (bool, bool) {
    let target = if directory {
        id("tree", b"")
    } else {
        id("blob", payload)
    };
    let raw = entry(if directory { "40000" } else { "100644" }, name, target);
    let commit = String::from_utf8(valid_commit()).unwrap().replace(
        &hex::encode(id("tree", b"")),
        &hex::encode(id("tree", &raw)),
    );
    let input = [
        ("blob", payload),
        ("tree", b"".as_slice()),
        ("tree", raw.as_slice()),
        ("commit", commit.as_bytes()),
    ];
    (
        check(&objects(&input)).is_ok(),
        git_fsck(&input, id("commit", commit.as_bytes())),
    )
}

#[test]
fn d5c2b_metadata_names_and_attribute_bounds_match_git() {
    // This corpus separates names without module semantics from independent
    // attribute checks; module callback behavior has its own differential below.
    for name in [
        "ordinary~file",
        "git~2",
        "git~1x",
        "gitatt~1",
        "gitatt~4",
        "gitatt~5",
        "gi7d29~1",
        "gi7d2~12",
        "gi7d~123",
        "~0123456",
        "~12345678",
        "gi7d29~0",
        "gi7d29~01",
        "x~123456",
        "gitatt~1\u{200c}",
        ".g\u{200b}it",
        ".git\u{2060}",
        ".g\u{200c}it",
    ] {
        for payload in [
            b"*.x filter=external\n".to_vec(),
            vec![b'x'; 2047],
            vec![b'x'; 2048],
        ] {
            let (actual, expected) = metadata_oracle(name, &payload, false);
            assert_eq!(actual, expected, "{name:?} length {}", payload.len());
        }
    }
    for payload in [
        vec![],
        b"[invalid\n*.x diff=!exec\n".to_vec(),
        [vec![b'x'; 2047], b"\n".to_vec(), vec![b'x'; 2047]].concat(),
        [vec![b'x'; 2047], b"\r\n".to_vec()].concat(),
        [b"x\0".to_vec(), vec![b'x'; 2048]].concat(),
        [vec![b'x'; 2048], b"\0".to_vec()].concat(),
    ] {
        let (actual, expected) = metadata_oracle("gitatt~1", &payload, false);
        assert_eq!(actual, expected, "attribute bytes {payload:?}");
    }
    for name in [
        "ordinary~file",
        "gitatt~1",
        "gi7d29~1",
        ".g\u{200c}itattributes",
        ".g\u{200c}it",
    ] {
        let (actual, expected) = metadata_oracle(name, b"", true);
        assert_eq!(actual, expected, "directory {name:?}");
    }
}

#[test]
fn d5c2b_hfs_ignored_codepoints_and_ntfs_kinds_are_independent() {
    for cp in (0x200c..=0x200f)
        .chain(0x202a..=0x202e)
        .chain(0x206a..=0x206f)
        .chain(std::iter::once(0xfeff))
    {
        let c = char::from_u32(cp).unwrap();
        for needle in [".git", ".gitattributes", ".gitmodules"] {
            for at in 0..=needle.len() {
                let name = format!("{}{c}{}", &needle[..at], &needle[at..]);
                let kind = metadata::classify(&name);
                assert_eq!(kind.git, needle == ".git", "{name:?}");
                assert_eq!(kind.modules, needle == ".gitmodules", "{name:?}");
                assert_eq!(kind.attributes, needle == ".gitattributes", "{name:?}");
            }
        }
        for name in [format!("gitmod~1{c}"), format!("gitatt~1{c}")] {
            let kind = metadata::classify(&name);
            assert!(!kind.modules && !kind.attributes, "{name:?}");
        }
        for name in [format!(".g{c}it"), format!(".g{c}itattributes")] {
            let (actual, expected) = metadata_oracle(&name, &vec![b'x'; 2048], false);
            assert_eq!(actual, expected, "{name:?}");
        }
    }
    for name in ["~1234567", "g~123456", "gi~12345", "gi7~1234"] {
        let kind = metadata::classify(name);
        assert!(kind.modules && kind.attributes, "{name:?}");
    }
}

#[test]
fn d5c2b_shared_attribute_oid_is_checked_once_after_all_trees() {
    let payload = vec![b'x'; 2048];
    let blob = id("blob", &payload);
    let one = entry("100644", "gitatt~1", blob);
    let two = entry("100644", "~1234567", blob);
    // Both insertion orders; current object set is OID sorted. A shared blob
    // carrying modules AND attributes cannot escape either kind's check.
    for trees in [[&one, &two], [&two, &one]] {
        assert!(
            check(&objects(&[
                ("blob", &payload),
                ("tree", trees[0]),
                ("tree", trees[1])
            ]))
            .is_err()
        );
    }
}

#[test]
fn d5c2b_module_config_warning_callback_and_url_match_git() {
    let head = b"[submodule \"x\"]\n";
    let danger = b"update=!evil\n";
    let mut cases = vec![
        vec![],
        b"[bad\n[submodule \"x\"]\nupdate=!evil\n".to_vec(),
        [head.as_slice(), danger, b"[bad"].concat(),
        [b"\xef\xbb\xbf".as_slice(), head, danger].concat(),
        [b"\xff".as_slice(), head, danger].concat(),
        b"[submodule \"..\"]".to_vec(),
        b"[submodule \"..\"]\nurl ;comment".to_vec(),
        b"[submodule \"..\"]\nurl".to_vec(),
        b"[submodule.x]UPDATE=!evil".to_vec(),
        b"[submodule]update=!evil".to_vec(),
        b"[include]\npath=/missing".to_vec(),
        b"[submodule \"x.url\0hidden\"]\nx=-bad".to_vec(),
    ];
    for value in [
        b"update=!evil\nupdate=checkout".as_slice(),
        b"update=checkout\nupdate=!evil",
        b"update=!\\\nevil",
        b"update=\" !evil\"",
        b"update=\x0b!evil",
        b"update=\x0c!evil",
        b"x=\\q\nupdate=!evil",
        b"x=\xff\nupdate=!evil",
        b"x=\x80\nupdate=!evil",
        b"update=\"!evil\"",
        b"path=-bad",
        b"path=../allowed",
        b"url=-bad",
        b"url=../%0aevil",
        b"url=../..//evil",
        b"url=./:fine",
        b"url=../%00%0aevil",
        b"url=https:///evil",
        b"url=HTTPS:///fine",
        b"url=http::https:///evil",
        b"url=git://host%0abar/x",
        b"url=https://host/a:z%0a",
        b"url=https://user%0a:pw@host",
        b"url=https://host?%0a",
    ] {
        cases.push([head.as_slice(), value].concat());
    }
    for payload in cases {
        let (actual, expected) = metadata_oracle("gitmod~1", &payload, false);
        assert_eq!(actual, expected, "module config {payload:?}");
    }
}

#[test]
fn d5c2b_historical_url_profile_is_not_redefined_by_host_git() {
    let payload = b"[submodule \"x\"]\nurl=https://host/a%0a:z";
    let (historical, host) = metadata_oracle("gitmod~1", payload, false);
    // Retained archives use the pinned 2.43 profile unconditionally. Git 2.44
    // changed URL normalization: the colon no longer hides this encoded LF.
    assert!(
        historical,
        "the historical parser must retain its pinned profile"
    );
    let version = std::process::Command::new("/usr/bin/git")
        .env_clear()
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    let text = String::from_utf8(version.stdout).unwrap();
    let release = text
        .strip_prefix("git version ")
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let mut parts = release.split('.');
    assert_eq!(parts.next(), Some("2"), "unqualified Git oracle: {text}");
    let minor: u32 = parts.next().unwrap().parse().unwrap();
    let expected_host = match minor {
        43 => true,
        44..=56 => false,
        _ => panic!("unqualified Git oracle version: {text}; qualify its URL profile explicitly"),
    };
    assert_eq!(host, expected_host, "host oracle {text}");
}

#[test]
fn d5c2b_module_parser_linear_retained_header_and_value() {
    let mut payload = b"[submodule \"".to_vec();
    payload.extend(vec![b'x'; 100_000]);
    payload.extend_from_slice(b"\"]\n");
    for _ in 0..100_000 {
        payload.extend_from_slice(b"x\n");
    }
    assert!(modules::check(&payload));
    payload.extend_from_slice(b"update=!evil\n");
    assert!(!modules::check(&payload));
}

fn valid_commit() -> Vec<u8> {
    format!("tree {}\nauthor Test <test@example.invalid> 1 +0000\ncommitter Test <test@example.invalid> 1 +0000\n\nmessage\n", hex::encode(id("tree", b""))).into_bytes()
}

#[test]
fn strict_identity_accepts_historical_noncanonical_spacing_and_zones() {
    for identity_bytes in [
        &b"Test <test@example.invalid> 1 +0000"[..],
        b" <> 0 -0000",
        b"Test <> \t 123 +9999",
        b"Test <> 9223372036854775807 +0000",
        b"\xff <> 1 +0000",
    ] {
        identity(identity_bytes).unwrap();
    }
}
#[test]
fn strict_identity_rejects_structure_dates_and_timezone_errors() {
    for raw in [
        "<a> 1 +0000",
        "Test<a> 1 +0000",
        "Test >a< 1 +0000",
        "Test <a<b> 1 +0000",
        "Test <a>1 +0000",
        "Test <a> -1 +0000",
        "Test <a> +1 +0000",
        "Test <a> 01 +0000",
        "Test <a> 00 +0000",
        "Test <a> 9223372036854775808 +0000",
        "Test <a> 18446744073709551616 +0000",
        "Test <a> 1\t+0000",
        "Test <a> 1 +000",
        "Test <a> 1 +00000",
        "Test <a> 1 +00x0",
        "Test <a> 1 +0000 extra",
        "Test <a> \r1 +0000",
    ] {
        assert!(identity(raw.as_bytes()).is_err(), "{raw:?}");
    }
}
#[test]
fn strict_commit_headers_and_opaque_signed_extensions() {
    let valid = valid_commit();
    commit(&valid).unwrap();
    // A message is optional; a final header LF is sufficient.
    let end = valid.windows(2).position(|w| w == b"\n\n").unwrap();
    commit(&valid[..end + 1]).unwrap();
    assert!(commit(&valid[..end]).is_err());
    let signed = String::from_utf8(valid.clone()).unwrap().replace(
        "\n\nmessage", "\ngpgsig -----BEGIN SIGNATURE-----\n opaque\n mergetag data\nencoding ISO-8859-1\n\nmessage");
    commit(signed.as_bytes()).unwrap();
    for (from, to) in [
        ("tree ", "parent "),
        ("author ", "unknown "),
        ("committer ", "author "),
        ("author Test", "author Test <x> 1 +0000\nauthor Test"),
        ("\n\nmessage", "\n\nmes\0sage"),
    ] {
        let bad = String::from_utf8(valid.clone())
            .unwrap()
            .replacen(from, to, 1);
        assert!(commit(bad.as_bytes()).is_err(), "{bad:?}");
    }
}
#[test]
fn strict_checks_references_in_every_stored_object() {
    let valid = valid_commit();
    check(&objects(&[("tree", b""), ("commit", &valid)])).unwrap();
    assert!(check(&objects(&[("commit", &valid)])).is_err());
    let wrong_tree = String::from_utf8(valid.clone())
        .unwrap()
        .replace(&hex::encode(id("tree", b"")), &hex::encode(id("blob", b"")));
    assert!(
        check(&objects(&[
            ("blob", b""),
            ("commit", wrong_tree.as_bytes())
        ]))
        .is_err()
    );
    let missing_parent = String::from_utf8(valid.clone()).unwrap().replace(
        "\nauthor ",
        &format!("\nparent {}\nauthor ", "11".repeat(20)),
    );
    assert!(
        check(&objects(&[
            ("tree", b""),
            ("commit", missing_parent.as_bytes())
        ]))
        .is_err()
    );
    let wrong_parent = String::from_utf8(valid.clone()).unwrap().replace(
        "\nauthor ",
        &format!("\nparent {}\nauthor ", hex::encode(id("tree", b""))),
    );
    assert!(
        check(&objects(&[
            ("tree", b""),
            ("commit", wrong_parent.as_bytes())
        ]))
        .is_err()
    );
    // No tip is supplied to this pass: hidden invalid objects are not skipped.
    assert!(
        check(&objects(&[
            ("tree", b""),
            ("commit", &valid),
            ("commit", b"malformed")
        ]))
        .is_err()
    );
    assert!(
        check(&objects(&[
            ("tree", b""),
            ("commit", &valid),
            ("tag", b"hidden")
        ]))
        .is_err()
    );
}
#[test]
fn strict_tree_order_and_nonadjacent_file_directory_duplicates() {
    let blob = id("blob", b"payload");
    let empty = id("tree", b"");
    let mut good = entry("100644", "foo.bar", blob);
    good.extend(entry("40000", "foo", empty));
    check(&objects(&[
        ("blob", b"payload"),
        ("tree", b""),
        ("tree", &good),
    ]))
    .unwrap();
    let mut bad_order = entry("40000", "foo", empty);
    bad_order.extend(entry("100644", "foo.bar", blob));
    assert!(
        check(&objects(&[
            ("blob", b"payload"),
            ("tree", b""),
            ("tree", &bad_order)
        ]))
        .is_err()
    );
    let mut duplicates = entry("100644", "foo", blob);
    duplicates.extend_from_slice(&good);
    assert!(
        check(&objects(&[
            ("blob", b"payload"),
            ("tree", b""),
            ("tree", &duplicates)
        ]))
        .is_err()
    );
    let mut adjacent = entry("100644", "foo", blob);
    adjacent.extend(entry("100755", "foo", blob));
    assert!(check(&objects(&[("blob", b"payload"), ("tree", &adjacent)])).is_err());
}
#[test]
fn strict_tree_null_missing_wrong_type_modes_and_aliases() {
    for raw in [
        entry("100644", "a", [0; 20]),
        entry("100644", "a", [1; 20]),
        entry("100644", "a", id("tree", b"")),
        entry("040000", "a", id("tree", b"")),
        entry("120000", "a", id("tree", b"")),
        entry("160000", "a", id("tree", b"")),
        entry("100644", ".g\u{200c}it", id("tree", b"")),
    ] {
        assert!(check(&objects(&[("tree", b""), ("tree", &raw)])).is_err());
    }
}
