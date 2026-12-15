//! Canonical lowercase SHA-256 text for byte-identical content pins.
use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}

/// Hash the canonical folded tail, not the warm prefix or a provider rendering.
///
/// Versioned binary framing: domain, message count, then tagged messages. Byte
/// strings have u64 big-endian lengths; references have u64 big-endian message
/// index and byte length. Metadata and non-tool bytes are included verbatim.
/// Calling the folder here prevents alternate anchor choices from changing pins.
/// This is a representation hash, not the original journal/state hash.
pub fn folded_tail_sha256(tail: &[crate::RecordedMessage<'_>]) -> String {
    use crate::{FoldedMessage, FoldedOutput};
    let folded = crate::fold_tool_outputs(tail);
    let mut hash = Sha256::new();
    hash.update(b"coglet-common/folded-tail/v1\0");
    hash.update((folded.messages().len() as u64).to_be_bytes());
    for message in folded.messages() {
        match message {
            FoldedMessage::Other(bytes) => {
                hash.update([0]);
                hash_bytes(&mut hash, bytes);
            }
            FoldedMessage::ToolOutput { metadata, output } => {
                hash.update([1]);
                hash_bytes(&mut hash, metadata);
                match output {
                    FoldedOutput::Bytes(bytes) => {
                        hash.update([0]);
                        hash_bytes(&mut hash, bytes);
                    }
                    FoldedOutput::Reference {
                        message_index,
                        byte_len,
                    } => {
                        hash.update([1]);
                        hash.update((*message_index as u64).to_be_bytes());
                        hash.update((*byte_len as u64).to_be_bytes());
                    }
                }
            }
        }
    }
    format!("{:x}", hash.finalize())
}

fn hash_bytes(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RecordedMessage::{Other, ToolOutput};

    #[test]
    fn canonical_folded_tail_hash_is_framed_and_replay_stable() {
        let tail = [
            Other(b"assistant"),
            ToolOutput {
                metadata: b"call-1",
                output: b"abc",
            },
            ToolOutput {
                metadata: b"call-2",
                output: b"abc",
            },
        ];
        assert_eq!(
            folded_tail_sha256(&tail),
            folded_tail_sha256(&crate::fold_tool_outputs(&tail).expand())
        );
        let mut changed = tail;
        changed[2] = ToolOutput {
            metadata: b"call-3",
            output: b"abc",
        };
        assert_ne!(folded_tail_sha256(&tail), folded_tail_sha256(&changed));
        changed[2] = ToolOutput {
            metadata: b"call-2",
            output: b"abd",
        };
        assert_ne!(folded_tail_sha256(&tail), folded_tail_sha256(&changed));
        assert_ne!(
            folded_tail_sha256(&[Other(b"ab"), Other(b"c")]),
            folded_tail_sha256(&[Other(b"a"), Other(b"bc")])
        );
        assert_ne!(
            folded_tail_sha256(&[Other(b"abc")]),
            folded_tail_sha256(&[ToolOutput {
                metadata: b"",
                output: b"abc"
            }])
        );
        assert_ne!(folded_tail_sha256(&[]), folded_tail_sha256(&[Other(b"")]));
    }
}
