//! Filesystem-only code validation shared by manage receivers. This establishes
//! structural Wasm/provenance validity, NOT authenticated build qualification or
//! engine instantiation. Those remain separate admission gates at activation.
use crate::manage_patch::PatchError;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Validate the complete candidate, never a patch delta. No host filesystem or
/// Git object store is consulted. The caller supplies its bounded decoded-code
/// budget and must separately check target manifest identity and local grants.
pub fn validate_code(files: &BTreeMap<String, String>, max_bytes: usize) -> Result<(), PatchError> {
    let mut total = 0usize;
    for bytes in files.values() {
        if !bytes.len().is_multiple_of(2)
            || !bytes
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(PatchError::Invalid("file_encoding"));
        }
        total = total
            .checked_add(bytes.len() / 2)
            .filter(|n| *n <= max_bytes)
            .ok_or(PatchError::Size)?;
    }
    let wasm = hex::decode(
        files
            .get("bin/step.wasm")
            .ok_or(PatchError::Invalid("executable"))?,
    )
    .map_err(|_| PatchError::Invalid("executable"))?;
    if !wasm.starts_with(b"\0asm\x01\0\0\0") {
        return Err(PatchError::Invalid("executable"));
    }
    wasmparser::Validator::new()
        .validate_all(&wasm)
        .map_err(|_| PatchError::Invalid("executable"))?;
    let record = files
        .get("build/provenance.cbor")
        .ok_or(PatchError::Invalid("provenance"))?;
    if record.len() > 32768 {
        return Err(PatchError::Invalid("provenance_size"));
    }
    let record = hex::decode(record).map_err(|_| PatchError::Invalid("provenance"))?;
    let parsed = coglet_router_types::HubBuildRecord::from_cbor(&record)
        .map_err(|_| PatchError::Invalid("provenance"))?;
    if parsed
        .to_cbor()
        .map_err(|_| PatchError::Invalid("provenance"))?
        != record
    {
        return Err(PatchError::Invalid("provenance_encoding"));
    }
    if parsed.rewritten_sha256 != hex::encode(Sha256::digest(&wasm)) {
        return Err(PatchError::Invalid("provenance_output"));
    }
    Ok(())
}
