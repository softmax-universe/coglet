//! Shared consumer checks for schema-valid authenticated local attest replies.
//! Shape/consistency is not signature authentication: the producer re-verifies
//! retained signatures against its pinned router/target before replying.
use serde_json::{Value, json};

pub fn validate(r: &Value) -> Result<(), String> {
    macro_rules! need {
        ($cond:expr, $why:expr) => {
            if !$cond {
                return Err($why.to_owned());
            }
        };
    }
    let generation = |code: &Value| {
        code.get("patch")
            .map_or(
                &code["signed_ref"]["statement"]["generation"],
                |p| &p["generation"],
            )
            .as_u64()
    };
    for code in [&r["code"], &r["initial"]["code"]] {
        if let Some(patch) = code.get("patch") {
            need!(code["signed_ref"].is_null(), "patch relabeled as ref");
            let mut previous: Option<&str> = None;
            for file in patch["files"].as_array().ok_or("missing patch files")? {
                let path = file["path"].as_str().ok_or("missing path")?;
                let parts: Vec<_> = path.split('/').collect();
                need!(
                    parts.len() <= 32
                        && parts.iter().all(|p| !p.is_empty()
                            && p.len() <= 128
                            && *p != "."
                            && *p != ".."
                            && !p.eq_ignore_ascii_case(".git")
                            && p.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))),
                    "invalid patch path"
                );
                need!(
                    previous.is_none_or(|p| p < path),
                    "patch paths not sorted unique"
                );
                previous = Some(path);
            }
        } else {
            let signed = &code["signed_ref"];
            need!(
                signed["statement"]["coglet"] == r["target"],
                "statement.coglet != target"
            );
            need!(
                signed["statement"]["hub"] == r["router"] && signed["signer"] == r["router"],
                "router identity differs"
            );
        }
    }
    let code = &r["code"];
    let (revision, code_generation) = if let Some(patch) = code.get("patch") {
        (&patch["revision"], &patch["generation"])
    } else {
        (
            &code["signed_ref"]["statement"]["new"],
            &code["signed_ref"]["statement"]["generation"],
        )
    };
    need!(*revision == r["commit"], "admitted revision != commit");
    need!(
        *code_generation == r["generation"],
        "admitted generation differs"
    );
    need!(
        r["initial"]["router"] == r["router"],
        "initial router differs"
    );
    let (initial, install) = (&r["initial"]["code"], &r["initial"]["install"]);
    need!(
        install["operation_id"] != initial["operation_id"],
        "install reuses code op"
    );
    let boundary = &r["boundary"];
    match boundary["kind"].as_str() {
        Some("install") => {
            need!(*code == *initial, "install attests the original admission");
            need!(
                r["receipt"]["operation_id"] == install["operation_id"]
                    && boundary["operation_id"] == install["operation_id"],
                "install receipt/boundary differs"
            );
            need!(
                r["receipt"]["step"] == json!(0) && r["record_offset"] == json!(0),
                "install step"
            );
        }
        Some("code") => {
            need!(
                r["receipt"]["operation_id"] == code["operation_id"]
                    && boundary["operation_id"] == code["operation_id"],
                "code receipt/boundary differs"
            );
            need!(
                code["operation_id"] != initial["operation_id"],
                "code op repeats install admission"
            );
            need!(
                r["generation"].as_u64() > generation(initial),
                "code generation did not advance"
            );
        }
        _ => return Err("boundary kind".into()),
    }
    Ok(())
}
