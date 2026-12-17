use super::code_path;

// Keep the former implementation as a behavioral oracle and opt-in timing
// baseline. It is deliberately not used by production validation.
fn collected_path(path: &str) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    (1..=32).contains(&parts.len())
        && parts.iter().all(|part| {
            (1..=128).contains(&part.len())
                && !matches!(*part, "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

#[test]
fn code_path_boundaries() {
    for path in ["bin/step.wasm", "a", ".gitignore", "a_b-c.d/0"] {
        assert!(code_path(path), "{path:?}");
    }
    for path in [
        "", "/a", "a/", "a//b", ".", "..", "a/../b", ".git", "a/.GiT/b", "a\\b", "a b", "é", "a\0b",
    ] {
        assert!(!code_path(path), "{path:?}");
    }
    assert!(code_path(&"a".repeat(128)));
    assert!(!code_path(&"a".repeat(129)));
    assert!(code_path(&vec!["a"; 32].join("/")));
    assert!(!code_path(&vec!["a"; 33].join("/")));
    assert!(!code_path(&"a/".repeat(100_000)));
}

#[test]
fn code_path_matches_collected_validator() {
    let parts = [
        "a",
        "",
        ".",
        "..",
        ".git",
        ".GIT",
        ".gitignore",
        "_",
        "-",
        "é",
        "a b",
    ];
    for first in parts {
        for second in parts {
            for third in parts {
                let path = format!("{first}/{second}/{third}");
                assert_eq!(code_path(&path), collected_path(&path), "{path:?}");
            }
        }
    }
    for depth in [1, 2, 31, 32, 33, 64] {
        for length in [0, 1, 127, 128, 129] {
            let part = "a".repeat(length);
            let path = vec![part.as_str(); depth].join("/");
            assert_eq!(code_path(&path), collected_path(&path));
        }
    }
    // Check the complete byte alphabet, not just representative punctuation.
    for byte in 0..=127u8 {
        let part = format!("a{}b", char::from(byte));
        assert_eq!(code_path(&part), collected_path(&part));
    }
}

#[test]
#[ignore = "opt-in microbenchmark; timings are not correctness thresholds"]
fn benchmark_code_path() {
    use std::{hint::black_box, time::Instant};
    for (name, path, iterations) in [
        ("ordinary", "bin/step.wasm".to_owned(), 1_000_000),
        ("depth32", vec!["a"; 32].join("/"), 1_000_000),
        ("invalid_deep", vec!["a"; 4096].join("/"), 10_000),
    ] {
        for (label, validate) in [
            ("collected", collected_path as fn(&str) -> bool),
            ("streaming", code_path as fn(&str) -> bool),
        ] {
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(validate(black_box(&path)));
            }
            eprintln!(
                "{name} {label}: {:.1} ns/op",
                start.elapsed().as_nanos() as f64 / f64::from(iterations)
            );
        }
    }
}
