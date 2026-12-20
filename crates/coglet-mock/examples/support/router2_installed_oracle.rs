//! Independent read-only observations for the installed-patch tranche. Expected
//! values are produced by `generate_router2_installed_cases.py` (neutral
//! Python/OpenSSL); no wire reply and no receiver/runtime accessor is trusted.
//! SQL is opened READ_ONLY; the ORIGINAL WAL bytes are parsed strictly and never
//! repaired. Synthetic ABI fixture: no native guest or process-death claim.
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn verify(
    authority: &Path,
    wal: &Path,
    expected: &Value,
    global: &Value,
    wal_before: Option<&[u8]>,
) -> Result<(), Error> {
    verify_sql(authority, expected, global)?;
    let raw = std::fs::read(wal)?;
    if let Some(before) = wal_before
        && raw != before
    {
        return Err("oracle observed WAL bytes changed between control points".into());
    }
    verify_wal(&raw, expected, global)
}

pub fn verify_sql(path: &Path, expected: &Value, global: &Value) -> Result<(), Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("BEGIN")?;
    let cancellations: i64 =
        db.query_row("SELECT count(*) FROM proto_patch_cancellations", [], |r| {
            r.get(0)
        })?;
    if cancellations != 0 {
        return Err("unexpected patch cancellation".into());
    }
    let mut st = db.prepare("SELECT peer,actor,ticket,method,target,expires,generation FROM proto_scopes ORDER BY actor,ticket,method,target")?;
    let scopes: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({"peer":r.get::<_,String>(0)?,"actor":r.get::<_,String>(1)?,"ticket":r.get::<_,String>(2)?,"method":r.get::<_,String>(3)?,"target":r.get::<_,String>(4)?,"expires":r.get::<_,String>(5)?,"generation":r.get::<_,String>(6)?}))
        })?
        .collect::<Result<_, _>>()?;
    let wanted_scopes = expected
        .get("authority")
        .map_or(&global["scopes"], |a| &a["scopes"]);
    if json!(scopes) != *wanted_scopes {
        return Err(format!("scoped authority differs: {}", json!(scopes)).into());
    }
    if let Some(authority) = expected.get("authority") {
        verify_receipt_authority(&db, authority, global)?;
    }
    let mut st = db.prepare("SELECT peer,operation_id,target,digest,request,patch,grant_generation,delegation_generation,device,receipt FROM proto_patch_operations ORDER BY operation_id")?;
    let operations: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({"peer":r.get::<_,String>(0)?,"operation_id":r.get::<_,String>(1)?,"target":r.get::<_,String>(2)?,"digest":r.get::<_,String>(3)?,"request":r.get::<_,String>(4)?,"patch_hex":hex::encode(r.get::<_,Vec<u8>>(5)?),"grant_generation":r.get::<_,String>(6)?,"delegation_generation":r.get::<_,String>(7)?,"device":r.get::<_,String>(8)?,"receipt":r.get::<_,String>(9)?}))
        })?
        .collect::<Result<_, _>>()?;
    let hub = global["hub"].as_str().ok_or("hub")?;
    let mut want = Vec::new();
    for op in expected["operations"].as_array().ok_or("operations")? {
        let mut row = op.clone();
        row["peer"] = json!(hub);
        want.push(row);
    }
    let mut got = Vec::new();
    for mut op in operations {
        for field in ["request", "receipt"] {
            op[field] = serde_json::from_str(op[field].as_str().ok_or("not JSON text")?)?;
        }

        got.push(op);
    }
    if got.len() != want.len() {
        return Err(format!("operation count {} != {}", got.len(), want.len()).into());
    }
    for (g, w) in got.iter().zip(&want) {
        if g != w {
            return Err(format!("original operation custody differs:\n got {g}\nwant {w}").into());
        }
    }
    let mut st = db.prepare("SELECT peer,operation_id,target,digest,actor,ticket,generation,revision,outcome,completed_at FROM proto_patch_audit ORDER BY rowid")?;
    let audit: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({"peer":r.get::<_,String>(0)?,"operation_id":r.get::<_,String>(1)?,"target":r.get::<_,String>(2)?,"digest":r.get::<_,String>(3)?,"actor":r.get::<_,String>(4)?,"ticket":r.get::<_,Option<String>>(5)?,"generation":r.get::<_,String>(6)?,"revision":r.get::<_,String>(7)?,"outcome":r.get::<_,String>(8)?,"completed_at":r.get::<_,String>(9)?}))
        })?
        .collect::<Result<_, _>>()?;
    let want_audit: Vec<Value> = expected["audit"]
        .as_array()
        .ok_or("audit")?
        .iter()
        .map(|a| {
            let mut a = a.clone();
            a["peer"] = json!(hub);
            a
        })
        .collect();
    let mut got_audit = Vec::new();
    for mut a in audit {
        a["outcome"] = serde_json::from_str(a["outcome"].as_str().ok_or("not JSON outcome")?)?;

        got_audit.push(a);
    }
    if json!(got_audit) != json!(want_audit) {
        return Err(format!("patch audit differs: {}", json!(got_audit)).into());
    }
    let mut st =
        db.prepare("SELECT hub,target,generation FROM proto_patch_watermarks ORDER BY hub,target")?;
    let marks: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({"hub":r.get::<_,String>(0)?,"target":r.get::<_,String>(1)?,"generation":r.get::<_,String>(2)?}))
        })?
        .collect::<Result<_, _>>()?;
    let want_marks = if expected["watermark"].is_null() {
        json!([])
    } else {
        json!([{"hub":hub,"target":global["target"],"generation":expected["watermark"]}])
    };
    if json!(marks) != want_marks {
        return Err(format!("durable generation watermark differs: {}", json!(marks)).into());
    }
    let mut st = db.prepare(
        "SELECT hub,target,generation,revision,operation_id,files FROM proto_patch_staging",
    )?;
    let staging: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({"hub":r.get::<_,String>(0)?,"target":r.get::<_,String>(1)?,"generation":r.get::<_,String>(2)?,"revision":r.get::<_,String>(3)?,"operation_id":r.get::<_,String>(4)?,"files":serde_json::from_str::<Value>(&r.get::<_,String>(5)?).map_err(|e| rusqlite::Error::FromSqlConversionFailure(5,rusqlite::types::Type::Text,Box::new(e)))?}))
        })?
        .collect::<Result<_, _>>()?;
    if json!(staging) != expected["staging"] {
        return Err(format!("staging custody differs: {}", json!(staging)).into());
    }
    Ok(())
}

/// Current authorization is observed independently of the receipt lookup. In
/// particular the second target and every foreign scope have full method grants;
/// expiry affects only the original method scope, not peer/delegation/receipt.
fn verify_receipt_authority(
    db: &Connection,
    authority: &Value,
    global: &Value,
) -> Result<(), Error> {
    let ended: Vec<Value> = db
        .prepare("SELECT actor,ticket FROM proto_ended_tickets ORDER BY actor,ticket")?
        .query_map([], |r| {
            Ok(json!({"actor":r.get::<_,String>(0)?,"ticket":r.get::<_,String>(1)?}))
        })?
        .collect::<Result<_, _>>()?;
    if json!(ended) != authority["ended_tickets"] {
        return Err("durable ended-ticket custody differs".into());
    }
    let peers: Vec<String> = db
        .prepare("SELECT peer FROM proto_peers ORDER BY peer")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if json!(peers) != json!([global["hub"]]) {
        return Err("receipt peer enrollment differs".into());
    }
    let grants: Vec<Value> = db.prepare("SELECT peer,method,target,expires,generation FROM proto_grants ORDER BY method,target")?
        .query_map([], |r| Ok(json!({"peer":r.get::<_,String>(0)?,"method":r.get::<_,String>(1)?,"target":r.get::<_,String>(2)?,"expires":r.get::<_,String>(3)?,"generation":r.get::<_,String>(4)?})))?
        .collect::<Result<_, _>>()?;
    let mut wanted = Vec::new();
    let mut targets = vec![
        global["target"].as_str().ok_or("target")?,
        authority["second_target"].as_str().ok_or("second target")?,
    ];
    targets.sort();
    for method in ["hub.install", "hub.receipt", "hub.status", "manage.patch"] {
        for target in &targets {
            wanted.push(json!({"peer":global["hub"],"method":method,"target":target,"expires":"1800001000","generation":"7"}));
        }
    }
    if grants != wanted {
        return Err("receipt/original-method peer grants differ".into());
    }
    let rows: Vec<Value> = db.prepare("SELECT hub,coglet,purpose,device,generation,signed,active FROM proto_delegations ORDER BY coglet")?
        .query_map([], |r| Ok(json!({"hub":r.get::<_,String>(0)?,"coglet":r.get::<_,String>(1)?,"purpose":r.get::<_,String>(2)?,"device":r.get::<_,String>(3)?,"generation":r.get::<_,String>(4)?,"signed":r.get::<_,String>(5)?,"active":r.get::<_,i64>(6)?})))?
        .collect::<Result<_, _>>()?;
    let mut wanted = Vec::new();
    for target in targets {
        let signed = if json!(target) == global["target"] {
            &global["delegation"]
        } else {
            &authority["second_delegation"]
        };
        wanted.push(json!({"hub":global["hub"],"coglet":target,"purpose":"delegation","device":global["device"],"generation":"9","signed":signed,"active":1}));
    }
    let mut got = rows;
    for row in &mut got {
        row["signed"] = serde_json::from_str(row["signed"].as_str().ok_or("signed delegation")?)?;
    }
    if got != wanted {
        return Err("live target delegations differ".into());
    }
    Ok(())
}

/// A reply is compared in full, including retained error wording and closed shape.
/// Fixed refusal wording is a fixture expectation of this implementation, not a
/// new normative error vocabulary.
pub fn check_reply(reply: &Value, want: &Value) -> Result<(), Error> {
    if reply != want {
        return Err(format!("complete receipt reply differs: {reply} vs {want}").into());
    }
    Ok(())
}

/// Parse the ORIGINAL WAL, verify every checksum/chain link, return final state.
pub fn read_wal(mut raw: &[u8]) -> Result<Value, Error> {
    let mut previous = Value::Null;
    let mut state = None;
    while !raw.is_empty() {
        if raw.len() < 4 {
            return Err("partial WAL header".into());
        }
        let n = u32::from_be_bytes(raw[..4].try_into()?) as usize;
        raw = &raw[4..];
        if n == 0 || n > raw.len() {
            return Err("partial/empty WAL transaction".into());
        }
        let decoded = coglet_types::decode_profile(&raw[..n])?;
        raw = &raw[n..];
        let coglet_types::Value::Map(mut entries) = decoded else {
            return Err("WAL is not a map".into());
        };
        let at = entries
            .iter()
            .position(|(k, _)| k.as_text() == Some("hash"))
            .ok_or("missing WAL checksum")?;
        let hash = entries.remove(at).1;
        let want = hex::encode(Sha256::digest(coglet_types::encode_profile(
            &coglet_types::Value::Map(entries.clone()),
        )?));
        if hash.as_text() != Some(want.as_str()) {
            return Err("WAL checksum mismatch".into());
        }
        let transaction: Value = coglet_types::Value::Map(entries).deserialized()?;
        if transaction["previous"] != previous {
            return Err("WAL chain mismatch".into());
        }
        previous = json!(want);
        state = Some(transaction.get("state").ok_or("missing WAL state")?.clone());
    }
    state.ok_or_else(|| "empty WAL".into())
}

pub fn verify_wal(raw: &[u8], expected: &Value, global: &Value) -> Result<(), Error> {
    let state = read_wal(raw)?;
    check_wal(&state, expected, global)
}

/// Live /code bytes are exactly the Python-computed tree; private namespaces were
/// never created or touched by patches; installed coglet stays stopped.
pub fn check_wal(state: &Value, expected: &Value, global: &Value) -> Result<(), Error> {
    let runtime = state
        .pointer("/staged_boundary/runtime")
        .unwrap_or(&state["runtime"]);
    if runtime["files"] != expected["code_files"] {
        return Err(format!(
            "live /code (or private namespace) differs: {}",
            runtime["files"]
        )
        .into());
    }
    if state["runtime"]["files"] != expected["code_files"] {
        return Err("committed base files differ".into());
    }
    if state["staged_boundary"].is_object() {
        return Err("unexpected staged boundary left after terminal applied/failed".into());
    }
    if state["managed"]["running"] != json!(false) || state["managed"]["paused"] != json!(false) {
        return Err(format!(
            "installed coglet must stay stopped, not paused: {}",
            state["managed"]
        )
        .into());
    }
    if state["receiver"]
        != json!({"active_step":null,"retired_wakes":[],"cancellations":{},"rejected_actions":{},"operations":{},"pending":[],"messages":{},"audit":[]})
        || state["router"]["queue"] != json!([])
        || state["dispatches"] != json!({})
        || state["dispatch_order"] != json!([])
    {
        return Err("installed patch leaked receiver/dispatch/queue effects".into());
    }
    let managed = &state["managed"];
    let mut scope = expected["operations"][0]["request"]["context"].clone();
    scope["method"] = json!("manage.patch");
    let mut install_scope = expected["install_request"]["context"].clone();
    install_scope["method"] = json!("hub.install");
    let root_patch = &expected["root_patch"];
    let root_tree = &root_patch["revision"];
    let first = &expected["operations"][0];
    let request = &expected["install_request"];
    let intent = &expected["install_intent"];
    let install_id = request["correlation_id"].as_str().ok_or("install id")?;
    let identity = json!({"initial":root_tree,"patch":root_patch,"router":global["hub"],
        "target":global["target"],"delegation":global["delegation"],"live_commit":root_tree,
        "config":{"catalog":[],"grants":{"coglet":global["target"],"operations":[],"resources":[]},
            "wasm_sha256":hex::encode(Sha256::digest(hex::decode(expected["root_files"]["bin/step.wasm"].as_str().ok_or("wasm")?)?))},
        "policy_admission":{"router":global["hub"],
            "code":{"signed_ref":null,"patch":root_patch,"operation_id":first["operation_id"],"intent":first["digest"],"scope":scope},
            "install":{"operation_id":install_id,"intent":intent,"scope":install_scope}}});
    if managed["identity"] != identity
        || managed["install_scope"] != install_scope
        || managed["install_receipt"]
            != json!({"operation_id":install_id,"state":"applied","step":0,"error":null})
        || managed["live_commit"] != expected["live_tree"]
    {
        return Err("original install custody or live pin differs".into());
    }
    for (key, value) in [
        ("code_pending", json!(false)),
        ("recovery", Value::Null),
        ("recovery_fault", Value::Null),
        ("cancellation_pending", json!(false)),
        ("stopped_at", json!(0)),
    ] {
        if managed[key] != value {
            return Err(format!("unexpected managed {key}").into());
        }
    }
    let mut operations = serde_json::Map::new();
    for op in expected["operations"]
        .as_array()
        .ok_or("operations")?
        .iter()
        .skip(1)
    {
        operations.insert(
            op["operation_id"]
                .as_str()
                .ok_or("operation id")?
                .to_owned(),
            json!({"intent":op["digest"],"receipt":op["receipt"],"scope":scope}),
        );
    }
    if managed["operations"] != json!(operations) {
        return Err("full WAL operation/receipt custody differs".into());
    }
    let segments = state["completed_segments"].as_array().ok_or("segments")?;
    let revisions = expected["revisions"].as_array().ok_or("revisions")?;
    if segments.len() != revisions.len() {
        return Err("duplicate/missing code cut".into());
    }
    let root_files: serde_json::Map<String, Value> = expected["root_files"]
        .as_object()
        .ok_or("root files")?
        .iter()
        .map(|(k, v)| (format!("/code/{k}"), v.clone()))
        .collect();
    let mut previous_files = json!(root_files);
    let mut previous_trace = None;
    let mut generation = root_patch["generation"].clone();
    for (segment, revision) in segments.iter().zip(revisions) {
        let mut wanted = revision.clone();
        wanted
            .as_object_mut()
            .ok_or("revision")?
            .remove("code_files");
        let manifest: Value = serde_json::from_slice(&hex::decode(
            revision["code_files"]["/code/manifest.json"]
                .as_str()
                .ok_or("manifest")?,
        )?)?;
        wanted["setup"] = json!({"manifest":manifest,"initial_files":revision["code_files"]});
        wanted["signed_ref"] = Value::Null;
        wanted["router"] = global["hub"].clone();
        wanted["target"] = global["target"].clone();
        let trace = hex::encode(Sha256::digest(
            format!(
                "code:{}:{}",
                revision["operation_id"].as_str().ok_or("op")?,
                revision["intent"].as_str().ok_or("intent")?
            )
            .as_bytes(),
        ))[..32]
            .to_owned();
        if segment["code_revision"] != wanted
            || segment["initial_setup"]["initial_files"] != previous_files
            || segment["successor_trace"] != trace
            || segment["hash_upgrade"] != false
            || segment["end"] != 0
            || previous_trace
                .as_ref()
                .is_some_and(|t| &segment["trace_id"] != t)
        {
            return Err("code transition/history/setup differs".into());
        }
        previous_trace = Some(json!(trace));
        previous_files = revision["code_files"].clone();
        generation = revision["patch"]["generation"].clone();
    }
    if generation != expected["generation"]
        || state["runtime"]["initial_setup"]["initial_files"] != expected["code_files"]
        || previous_trace
            .as_ref()
            .is_some_and(|t| &state["runtime"]["trace_id"] != t)
    {
        return Err("live generation or successor setup differs".into());
    }
    Ok(())
}

/// Exercise the actual observers against committed corruption mutants of an
/// isolated SQLite copy and in-memory ORIGINAL-WAL projections. The source
/// database is opened read-only; mutations never touch the real receiver files.
pub fn corruption_controls(
    path: &Path,
    wal: &Path,
    expected: &Value,
    global: &Value,
    control_root: &Path,
    phase: impl Fn(&str, &Value) -> Result<(), Error>,
) -> Result<(), Error> {
    phase("installed:controls-read-wal", &json!({}))?;
    let raw = std::fs::read(wal)?;
    phase("installed:controls-parse-wal", &json!({"bytes":raw.len()}))?;
    let state = read_wal(&raw)?;
    phase("installed:controls-baseline-wal", &json!({}))?;
    check_wal(&state, expected, global)?;
    let mutations = [
        ("/managed/identity/initial", json!("00".repeat(32))),
        (
            "/managed/identity/policy_admission/install/intent",
            json!("00".repeat(32)),
        ),
        (
            "/managed/install_receipt/operation_id",
            json!("ff".repeat(16)),
        ),
        ("/managed/install_scope/actor", json!("foreign")),
        ("/managed/live_commit", json!("00".repeat(32))),
        ("/managed/operations", json!({})),
        ("/managed/code_pending", json!(true)),
        ("/managed/running", json!(true)),
        ("/managed/paused", json!(true)),
        ("/runtime/files", json!({})),
        ("/runtime/initial_setup/initial_files", json!({})),
        ("/runtime/trace_id", json!("00".repeat(16))),
        ("/completed_segments", json!([])),
        (
            "/completed_segments/0/code_revision/patch/generation",
            json!(0),
        ),
        (
            "/completed_segments/0/code_revision/patch/revision",
            json!("00".repeat(32)),
        ),
        (
            "/completed_segments/0/code_revision/intent",
            json!("00".repeat(32)),
        ),
        (
            "/completed_segments/0/initial_setup/initial_files",
            json!({}),
        ),
        (
            "/completed_segments/0/successor_trace",
            json!("00".repeat(16)),
        ),
    ];
    let mut count = 0;
    for (pointer, value) in mutations {
        phase(
            "installed:controls-wal-mutation",
            &json!({"pointer":pointer,"step":"clone"}),
        )?;
        let mut mutant = state.clone();
        *mutant
            .pointer_mut(pointer)
            .ok_or("missing mutation target")? = value;
        phase(
            "installed:controls-wal-mutation",
            &json!({"pointer":pointer,"step":"verify"}),
        )?;
        if check_wal(&mutant, expected, global).is_ok() {
            return Err(format!("WAL corruption accepted: {pointer}").into());
        }
        count += 1;
    }
    let mut receipt_mutants = Vec::new();
    for (id, op) in state["managed"]["operations"]
        .as_object()
        .ok_or("operations")?
    {
        phase(
            "installed:controls-receipt-mutation",
            &json!({"operation_id":id,"step":"clone"}),
        )?;
        let mut changed = state.clone();
        changed["managed"]["operations"][id]["intent"] = json!("changed");
        receipt_mutants.push(changed);
        for field in ["actor", "ticket", "method"] {
            let mut changed = state.clone();
            changed["managed"]["operations"][id]["scope"][field] = json!("changed");
            receipt_mutants.push(changed);
        }
        if op["receipt"]["state"] == "failed" {
            let mut changed = state.clone();
            changed["managed"]["operations"][id]["receipt"]["error"]["message"] = json!("changed");
            receipt_mutants.push(changed);
        }
    }
    for pointer in [
        "/managed/install_scope",
        "/managed/identity/policy_admission/code/scope",
        "/managed/identity/policy_admission/install/scope",
    ] {
        let mut changed = state.clone();
        changed
            .pointer_mut(pointer)
            .ok_or("scope mutation target")?["ticket"] = json!("changed");
        receipt_mutants.push(changed);
    }
    for (index, mutant) in receipt_mutants.into_iter().enumerate() {
        phase(
            "installed:controls-receipt-mutation",
            &json!({"index":index,"step":"verify"}),
        )?;
        if check_wal(&mutant, expected, global).is_ok() {
            return Err("WAL receipt intent/message mutant accepted".into());
        }
        count += 1;
    }
    phase("installed:controls-duplicate-cut", &json!({}))?;
    let mut duplicate = state.clone();
    let segment = duplicate["completed_segments"][0].clone();
    duplicate["completed_segments"]
        .as_array_mut()
        .ok_or("segments")?
        .push(segment);
    if check_wal(&duplicate, expected, global).is_ok() {
        return Err("duplicate code cut accepted".into());
    }
    count += 1;
    phase("installed:controls-partial-wal", &json!({}))?;
    for mutant in [
        [raw.as_slice(), &[0u8]].concat(),
        raw[..raw.len() - 1].to_vec(),
    ] {
        if read_wal(&mutant).is_ok() {
            return Err("partial original WAL accepted".into());
        }
        count += 1;
    }
    phase("installed:controls-corrupt-wal", &json!({}))?;
    let mut corrupt = raw.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 1;
    let split = 4 + u32::from_be_bytes(raw[..4].try_into()?) as usize;
    for mutant in [corrupt, [&raw[split..], &raw[..split]].concat()] {
        if read_wal(&mutant).is_ok() {
            return Err("corrupt/reordered WAL accepted".into());
        }
        count += 1;
    }
    // Retain partial SQL mutants with the original fixture on error or process
    // death. Only the successful peer removes this entire custody root.
    let dir = control_root.join("installed-oracle-mutants");
    std::fs::create_dir(&dir)?;
    let mut sql_mutations = vec![
        "UPDATE proto_patch_staging SET files='{}'",
        "UPDATE proto_patch_staging SET generation='0'",
        "UPDATE proto_patch_watermarks SET generation='0'",
        "DELETE FROM proto_patch_watermarks",
        "DELETE FROM proto_patch_operations",
        "UPDATE proto_patch_operations SET digest='changed'",
        "UPDATE proto_patch_operations SET request='{}'",
        "UPDATE proto_patch_operations SET receipt='{}'",
        "UPDATE proto_patch_operations SET patch=X'00'",
        "UPDATE proto_patch_operations SET grant_generation='0'",
        "DELETE FROM proto_patch_audit",
        "UPDATE proto_patch_audit SET outcome='{}'",
        "UPDATE proto_patch_audit SET outcome=json_set(outcome,'$.extra',1)",
        "UPDATE proto_patch_operations SET receipt=json_set(receipt,'$.extra',1)",
        "UPDATE proto_patch_audit SET actor='foreign'",
        "UPDATE proto_patch_audit SET rowid=-rowid",
        "UPDATE proto_scopes SET actor='foreign'",
        "UPDATE proto_scopes SET ticket=ticket || 'changed'",
        "UPDATE proto_scopes SET method=method || 'changed'",
        "UPDATE proto_scopes SET expires='0'",
        "UPDATE proto_patch_audit SET ticket='changed'",
    ];
    if expected.get("authority").is_some() {
        sql_mutations.extend([
            "DELETE FROM proto_ended_tickets",
            "UPDATE proto_ended_tickets SET ticket='changed'",
            "UPDATE proto_grants SET expires='0'",
            "DELETE FROM proto_grants WHERE method='hub.receipt'",
            "UPDATE proto_delegations SET active=0",
            "UPDATE proto_delegations SET signed='{}'",
            "DELETE FROM proto_peers",
        ]);
    }
    for (index, sql) in sql_mutations.iter().enumerate() {
        let copy = dir.join(format!("mutant-{index}.db"));
        let detail = |step: &str| json!({"index":index,"sql":sql,"step":step,"copy":copy});
        phase("installed:controls-sql", &detail("open-source"))?;
        let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        phase("installed:controls-sql", &detail("vacuum-copy"))?;
        source.execute("VACUUM main INTO ?1", [copy.to_str().ok_or("copy path")?])?;
        phase("installed:controls-sql", &detail("close-source"))?;
        drop(source);
        phase("installed:controls-sql", &detail("verify-baseline"))?;
        verify_sql(&copy, expected, global)?;
        mutate_copy(&copy, sql, |step, trigger| {
            phase(
                "installed:controls-sql",
                &json!({"index":index,"sql":sql,"step":step,"trigger":trigger,"copy":copy}),
            )
        })?;
        phase("installed:controls-sql", &detail("verify-rejection"))?;
        if verify_sql(&copy, expected, global).is_ok() {
            return Err(format!("SQL corruption accepted: {sql}").into());
        }
        count += 1;
        phase("installed:controls-sql", &detail("completed"))?;
    }
    phase("installed:controls-recheck-original-wal", &json!({}))?;
    if std::fs::read(wal)? != raw {
        return Err("corruption controls modified original WAL".into());
    }
    eprintln!("COGLET_INSTALLED_CORRUPTION_CONTROLS:{count}");
    phase("installed:controls:completed", &json!({"count":count}))?;
    Ok(())
}

/// Mutate ONLY an isolated copy. Commit every corruption before independently
/// reopening it. Trigger removal and mutation need one transaction, not an
/// fsync-heavy autocommit per trigger. Original SQL immutability is untouched.
fn mutate_copy(
    copy: &Path,
    sql: &str,
    phase: impl Fn(&str, Option<&str>) -> Result<(), Error>,
) -> Result<(), Error> {
    phase("open-copy", None)?;
    let mut db = Connection::open(copy)?;
    phase("begin-mutation", None)?;
    let tx = db.transaction()?;
    phase("list-triggers", None)?;
    let triggers: Vec<String> = tx
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger'")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for name in triggers {
        phase("drop-trigger", Some(&name))?;
        tx.execute_batch(&format!("DROP TRIGGER \"{}\"", name.replace('"', "\"\"")))?;
    }
    phase("execute-mutation", None)?;
    tx.execute_batch(sql)?;
    phase("commit-mutation", None)?;
    tx.commit()?;
    phase("close-copy", None)?;
    drop(db);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Observer helper controls, not receiver admission or wire acceptance.
    #[test]
    fn copy_mutation_commits_before_reopen_and_rolls_back_on_phase_failure() {
        for stop in [
            None,
            Some("execute-mutation"),
            Some("commit-mutation"),
            Some("close-copy"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("copy.db");
            let db = Connection::open(&path).unwrap();
            db.execute_batch("CREATE TABLE custody(value TEXT); INSERT INTO custody VALUES('original');
                CREATE TRIGGER \"retain\"\"quoted\" BEFORE UPDATE ON custody BEGIN SELECT RAISE(ABORT,'retained'); END;").unwrap();
            drop(db);
            let phases = std::sync::Mutex::new(Vec::new());
            let result = mutate_copy(
                &path,
                "UPDATE custody SET value='changed'",
                |step, trigger| {
                    phases
                        .lock()
                        .unwrap()
                        .push((step.to_owned(), trigger.map(str::to_owned)));
                    if stop == Some(step) {
                        return Err("injected diagnostic failure".into());
                    }
                    Ok(())
                },
            );
            assert_eq!(result.is_err(), stop.is_some());
            if let Err(error) = result {
                assert_eq!(error.to_string(), "injected diagnostic failure");
            }
            let committed = stop.is_none() || stop == Some("close-copy");
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let value: String = db
                .query_row("SELECT value FROM custody", [], |r| r.get(0))
                .unwrap();
            assert_eq!(value, if committed { "changed" } else { "original" });
            let triggers: i64 = db
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='trigger'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(triggers, if committed { 0 } else { 1 });
            let phases = phases.into_inner().unwrap();
            assert!(phases.contains(&("drop-trigger".into(), Some("retain\"quoted".into()))));
            if let Some(stop) = stop {
                assert_eq!(phases.last().unwrap().0, stop);
            }
        }
    }
    #[test]
    fn receipt_message_retryability_and_extra_fields_cannot_drift() {
        let want = json!({"type":"reply","correlation_id":"01".repeat(16),"result":{"state":"failed","error":{"code":"conflict","message":"original","retryable":false}}});
        check_reply(&want, &want).unwrap();
        for (key, value) in [
            ("message", json!("changed")),
            ("retryable", json!(true)),
            ("extra", json!(1)),
        ] {
            let mut bad = want.clone();
            bad["result"]["error"][key] = value;
            assert!(check_reply(&bad, &want).is_err());
        }
        let denied = json!({"type":"error","correlation_id":"02".repeat(16),
            "error":{"code":"not_found","message":"not_found","retryable":false}});
        check_reply(&denied, &denied).unwrap();
        for pointer in ["/error/message", "/error/retryable", "/correlation_id"] {
            let mut bad = denied.clone();
            *bad.pointer_mut(pointer).unwrap() = json!("private disclosure");
            assert!(check_reply(&bad, &denied).is_err());
        }
        let mut bad = denied.clone();
        bad["result"] = json!({"private":"receipt"});
        assert!(check_reply(&bad, &denied).is_err());
    }
    #[test]
    fn original_wal_checksums_chain_and_partial_tails_are_never_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.wal");
        let state = json!({"runtime":{"files":{}},"managed":null});
        {
            let mut store = coglet_runtime::DurableStore::open(&path).unwrap();
            store.commit(&state, None).unwrap();
            store.commit(&state, None).unwrap();
        }
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(read_wal(&raw).unwrap(), state);
        let split = 4 + u32::from_be_bytes(raw[..4].try_into().unwrap()) as usize;
        let mut corrupt = raw.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 1;
        for mutant in [
            vec![],
            [raw.as_slice(), &[0u8]].concat(),
            raw[..raw.len() - 1].to_vec(),
            [&raw[split..], &raw[..split]].concat(),
            corrupt,
        ] {
            std::fs::write(&path, &mutant).unwrap();
            assert!(read_wal(&std::fs::read(&path).unwrap()).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), mutant);
        }
    }
    #[test]
    fn missing_authority_database_is_refused() {
        assert!(verify_sql(Path::new("/no/such.db"), &json!({}), &json!({})).is_err());
    }
}
