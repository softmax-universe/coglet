use coglet_memory::context::pre_expiry::PrefixController;
use coglet_memory::context::trim::{
    Rendered, TrimConfig, TrimEntry, TrimOutcome, TrimReason, stub_line, trim_conservative,
    trim_conservative_after,
};
use sha2_free_digest::digest_hex;

/// Minimal dependency-free SHA-256 (the crate takes pre-hashed digests and has
/// no sha2 dependency), used only to check replay-equal state hashes.
mod sha2_free_digest {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    pub fn digest_hex(data: &[u8]) -> String {
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
        for chunk in msg.chunks(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let mut v = h;
            for i in 0..64 {
                let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
                let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
                let t1 = v[7]
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
                let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
                let t2 = s0.wrapping_add(maj);
                v = [
                    t1.wrapping_add(t2),
                    v[0],
                    v[1],
                    v[2],
                    v[3].wrapping_add(t1),
                    v[4],
                    v[5],
                    v[6],
                ];
            }
            for i in 0..8 {
                h[i] = h[i].wrapping_add(v[i]);
            }
        }
        h.iter().map(|x| format!("{x:08x}")).collect()
    }
}

fn e(id: u64, tool: &str, args: &str, out: &str, bytes: u64) -> TrimEntry {
    TrimEntry {
        id,
        tool: tool.into(),
        args_sha256: args.into(),
        output_sha256: out.into(),
        output_bytes: bytes,
        seq: id,
        pinned: false,
        result_ids: Vec::new(),
        trimmed: false,
    }
}

fn s(id: u64, tool: &str, out: &str, bytes: u64, ids: &[u64]) -> TrimEntry {
    TrimEntry {
        result_ids: ids.to_vec(),
        ..e(id, tool, &format!("q{id}"), out, bytes)
    }
}

fn fold_cfg(keep_recent: usize) -> TrimConfig {
    TrimConfig {
        keep_recent,
        fold_tools: ["search".to_string()].into_iter().collect(),
    }
}

/// 12-entry trace with search results (distinct args/outputs, so rules 1-2
/// never fire) whose result-id sets overlap.
fn search_trace() -> Vec<TrimEntry> {
    vec![
        // subset of 5 -> folded
        s(1, "search", "s1", 900, &[1, 2]),
        e(2, "read", "a", "o1", 400),
        // partial overlap with 5/9 -> kept
        s(3, "search", "s3", 900, &[7, 8, 9]),
        // tool not in fold_tools
        s(4, "list", "l4", 900, &[1, 2]),
        // subset of 9 -> folded
        s(5, "search", "s5", 1200, &[1, 2, 3, 7]),
        e(6, "read", "b", "ob", 300),
        // empty ids never folded
        s(7, "search", "s7", 900, &[]),
        s(8, "list", "l8", 900, &[1, 2, 3, 4, 7]),
        // superset survivor
        s(9, "search", "s9", 1500, &[1, 2, 3, 4, 7, 8]),
        e(10, "read", "c", "oc", 200),
        // recent: protected
        s(11, "search", "s11", 900, &[1]),
        e(12, "read", "d", "od", 100),
    ]
}

/// 14-entry multi-step trace with duplicates and superseded runs.
fn trace() -> Vec<TrimEntry> {
    vec![
        e(1, "read", "a", "o1", 1000),  // dup of 4
        e(2, "ls", "d", "l1", 500),     // superseded by 9
        e(3, "grep", "g", "x1", 800),   // dup of 6
        e(4, "read", "a", "o1", 1000),  // dup of 8
        e(5, "test", "t", "r1", 2000),  // superseded by 12
        e(6, "grep", "g", "x1", 800),   // dup of 10
        e(7, "read", "b", "ob", 700),   // unique
        e(8, "read", "a", "o1", 1000),  // dup of 11
        e(9, "ls", "d", "l2", 500),     // unique latest
        e(10, "grep", "g", "x1", 800),  // dup survivor? newest x1 is 10
        e(11, "read", "a", "o1", 1000), // newest o1
        e(12, "test", "t", "r2", 2000), // newest test
        e(13, "read", "c", "oc", 300),  // unique
        e(14, "read", "a", "o1", 1000), // recent, newest o1
    ]
}

fn cfg() -> TrimConfig {
    TrimConfig {
        keep_recent: 3,
        ..TrimConfig::default()
    }
}

fn state_hash(entries: &[TrimEntry], o: &TrimOutcome) -> String {
    digest_hex(o.render(entries).as_bytes())
}

#[test]
fn collapses_duplicates_and_superseded() {
    let t = trace();
    let o = trim_conservative(&t, &cfg());
    assert!(t.len() >= 12);
    assert!(o.bytes_after < o.bytes_before);
    assert_eq!(
        o.bytes_before,
        t.iter().map(|x| x.output_bytes).sum::<u64>()
    );
    // 2 superseded by 9, 5 superseded by 12; 1,4,8,11 dup of 14 is protected survivor? No:
    // 14 is recent (protected) and the newest o1, so 1,4,8,11 are duplicates of #14.
    assert_eq!(o.trimmed_ids, vec![1, 2, 3, 4, 5, 6, 8, 11]);
    assert_eq!(
        o.rendered[1],
        Rendered::Stub {
            reason: TrimReason::Superseded,
            by: 9
        }
    );
    assert_eq!(stub_line(&o.rendered[1]), "[trimmed superseded by #9]");
    assert_eq!(
        o.rendered[0],
        Rendered::Stub {
            reason: TrimReason::Duplicate,
            by: 14
        }
    );
    assert_eq!(stub_line(&o.rendered[0]), "[trimmed duplicate of #14]");
    // Never reordered or dropped.
    assert_eq!(o.rendered.len(), t.len());
}

#[test]
fn recent_pinned_and_warm_prefix_untouched() {
    let mut t = trace();
    // recent: last 3 (12,13,14) never trimmed, even if duplicates.
    let o = trim_conservative(&t, &cfg());
    for r in &o.rendered[11..14] {
        assert_eq!(*r, Rendered::Kept);
    }
    // pinned
    t[1].pinned = true; // #2 would be superseded
    let o = trim_conservative(&t, &cfg());
    assert_eq!(o.rendered[1], Rendered::Kept);
    assert!(!o.trimmed_ids.contains(&2));
    assert!(o.trimmed_ids.contains(&1));
    // warm prefix: PrefixController cut covers entries 1..=3 (1000+500+800 bytes).
    let t = trace();
    let text = "x".repeat(4000);
    let ctl = PrefixController::new(text, 2300, 0, 100, 9000).unwrap();
    let cut = ctl.binding().cut_bytes() as u64;
    let o = trim_conservative_after(cut, &t, &cfg());
    // Entries starting before byte 2300: #1 (0), #2 (1000), #3 (1500), #4 (2300 is not < 2300).
    for (i, r) in o.rendered.iter().enumerate().take(3) {
        assert_eq!(*r, Rendered::Kept, "entry {} in warm prefix", i + 1);
    }
    assert!(o.trimmed_ids.contains(&4));
    assert!(!o.trimmed_ids.contains(&1) && !o.trimmed_ids.contains(&2));
    // Warm-prefix bytes of rendered text are byte-identical to untrimmed.
    let untrimmed = trim_conservative_after(u64::MAX, &t, &cfg());
    assert!(untrimmed.trimmed_ids.is_empty());
    assert_eq!(untrimmed.bytes_after, untrimmed.bytes_before);
    let a = o.render(&t);
    let b = untrimmed.render(&t);
    let prefix_lines = |s: &str| s.lines().take(3).collect::<Vec<_>>().join("\n");
    assert_eq!(prefix_lines(&a), prefix_lines(&b));
}

#[test]
fn deterministic_and_replay_equal_hash() {
    let t = trace();
    let o1 = trim_conservative(&t, &cfg());
    let o2 = trim_conservative(&t.clone(), &cfg());
    assert_eq!(o1, o2);
    assert_eq!(state_hash(&t, &o1), state_hash(&t, &o2));
    assert_eq!(state_hash(&t, &o1).len(), 64);
    // Different input changes the hash.
    let mut t2 = t.clone();
    t2[6].output_sha256 = "other".into();
    let o3 = trim_conservative(&t2, &cfg());
    assert_ne!(state_hash(&t, &o1), state_hash(&t2, &o3));
    // Known-answer check for the in-test SHA-256.
    assert_eq!(
        digest_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn idempotent() {
    let t = trace();
    let o = trim_conservative(&t, &cfg());
    let applied = o.apply(&t);
    let again = trim_conservative(&applied, &cfg());
    assert!(again.trimmed_ids.is_empty());
    assert_eq!(again.bytes_before, o.bytes_after);
    assert_eq!(again.bytes_after, o.bytes_after);
    // Applying the (empty) second outcome leaves the state unchanged.
    assert_eq!(again.apply(&applied), applied);
    // Same with a warm prefix.
    let o = trim_conservative_after(2300, &t, &cfg());
    let applied = o.apply(&t);
    let again = trim_conservative_after(2300, &applied, &cfg());
    assert!(again.trimmed_ids.is_empty());
    assert_eq!(again.apply(&applied), applied);
}

#[test]
fn stub_never_grows_small_entries() {
    let t = vec![
        e(1, "t", "a", "o", 5),
        e(2, "t", "a", "o", 5),
        e(3, "t", "z", "q", 10),
    ];
    let o = trim_conservative(
        &t,
        &TrimConfig {
            keep_recent: 1,
            ..TrimConfig::default()
        },
    );
    assert!(o.trimmed_ids.is_empty());
    assert_eq!(o.bytes_after, o.bytes_before);
}

#[test]
fn fold_superset_collapses_older_search_output() {
    let t = search_trace();
    assert!(t.len() >= 10);
    let o = trim_conservative(&t, &fold_cfg(3));
    assert!(o.bytes_after < o.bytes_before);
    assert_eq!(o.trimmed_ids, vec![1, 5]);
    for (idx, by) in [(0usize, 9u64), (4, 9)] {
        assert_eq!(
            o.rendered[idx],
            Rendered::Stub {
                reason: TrimReason::Folded,
                by
            }
        );
    }
    assert_eq!(stub_line(&o.rendered[0]), "[trimmed folded into #9]");
    assert_eq!(o.rendered.len(), t.len());
    let stub = "[trimmed folded into #9]".len() as u64;
    assert_eq!(o.bytes_before - o.bytes_after, (900 - stub) + (1200 - stub));
}

#[test]
fn fold_skips_partial_overlap() {
    let t = search_trace();
    let o = trim_conservative(&t, &fold_cfg(3));
    // #3 {7,8,9} partially overlaps #5 and #9 but is a subset of neither.
    assert_eq!(o.rendered[2], Rendered::Kept);
    // Pure partial-overlap trace: nothing folds.
    let t = vec![
        s(1, "search", "s1", 900, &[1, 2, 3]),
        s(2, "search", "s2", 900, &[3, 4, 5]),
        e(3, "read", "a", "o", 100),
    ];
    let o = trim_conservative(&t, &fold_cfg(1));
    assert!(o.trimmed_ids.is_empty());
}

#[test]
fn fold_respects_tools_recent_pinned_and_prefix() {
    let t = search_trace();
    let o = trim_conservative(&t, &fold_cfg(3));
    // other tool (#4 list {1,2}, #8 list superset), empty ids (#7), recent (#11).
    for idx in [3usize, 6, 7, 10] {
        assert_eq!(o.rendered[idx], Rendered::Kept, "entry {}", idx + 1);
    }
    // keep_recent covering #9 protects it from folding but it stays a survivor.
    let o = trim_conservative(&t, &fold_cfg(4));
    assert_eq!(o.rendered[8], Rendered::Kept);
    assert_eq!(o.trimmed_ids, vec![1, 5]);
    // pinned
    let mut p = search_trace();
    p[0].pinned = true;
    let o = trim_conservative(&p, &fold_cfg(3));
    assert_eq!(o.rendered[0], Rendered::Kept);
    assert_eq!(o.trimmed_ids, vec![5]);
    // warm prefix: entries 1 (0) and 2 (900) start before 1000.
    let o = trim_conservative_after(1000, &t, &fold_cfg(3));
    assert_eq!(o.rendered[0], Rendered::Kept);
    assert_eq!(o.trimmed_ids, vec![5]);
    // a newer superset inside the protected recent window still folds older ones.
    let r = vec![
        s(1, "search", "s1", 900, &[1, 2]),
        e(2, "read", "a", "o", 100),
        s(3, "search", "s3", 900, &[1, 2, 3]),
    ];
    let o = trim_conservative(&r, &fold_cfg(2));
    assert_eq!(o.trimmed_ids, vec![1]);
    assert_eq!(o.rendered[2], Rendered::Kept);
}

#[test]
fn fold_idempotent_and_replay_equal() {
    let t = search_trace();
    let o1 = trim_conservative(&t, &fold_cfg(3));
    let o2 = trim_conservative(&t.clone(), &fold_cfg(3));
    assert_eq!(o1, o2);
    assert_eq!(state_hash(&t, &o1), state_hash(&t, &o2));
    assert_eq!(state_hash(&t, &o1).len(), 64);
    let applied = o1.apply(&t);
    let again = trim_conservative(&applied, &fold_cfg(3));
    assert!(again.trimmed_ids.is_empty());
    assert_eq!(again.bytes_before, o1.bytes_after);
    assert_eq!(again.apply(&applied), applied);
}

#[test]
fn empty_fold_tools_matches_legacy_outcome() {
    // With folding off, result_ids are ignored entirely.
    let plain = trace();
    let mut with_ids = trace();
    for (i, x) in with_ids.iter_mut().enumerate() {
        x.result_ids = vec![1, 2, i as u64];
    }
    let a = trim_conservative(&plain, &cfg());
    let b = trim_conservative(&with_ids, &cfg());
    assert_eq!(a, b);
    assert_eq!(a.trimmed_ids, vec![1, 2, 3, 4, 5, 6, 8, 11]);
    let t = search_trace();
    let off = trim_conservative(&t, &cfg());
    assert!(off.trimmed_ids.is_empty());
    // Folding on with legacy trace (no result ids) is also unchanged.
    let on = trim_conservative(&plain, &fold_cfg(3));
    assert_eq!(on.trimmed_ids, a.trimmed_ids);
}
