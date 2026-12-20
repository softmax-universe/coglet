//! Shared stateless helpers; policy and persistence remain with callers.
pub mod hash;
#[cfg(feature = "http-tls")]
pub mod http;
#[cfg(feature = "ed25519")]
pub mod signing;
#[cfg(feature = "sqlite")]
pub mod sqlite;

/// A borrowed recorded message. No parsing, normalization or reserialization occurs.
///
/// `metadata` must contain everything except the output payload (including tool,
/// call/run identity, status and any provider fields). Callers retain ownership of
/// the original journal and decide which messages are safe to expose together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordedMessage<'a> {
    Other(&'a [u8]),
    ToolOutput {
        metadata: &'a [u8],
        output: &'a [u8],
    },
}

/// An exact output or a byte-prefix of a retained full output in the same tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldedOutput<'a> {
    Bytes(&'a [u8]),
    /// Zero-based message index, never a reference chain. `byte_len` permits
    /// lossless sharing of cumulative/superseded snapshots without dropping them.
    Reference {
        message_index: usize,
        byte_len: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldedMessage<'a> {
    Other(&'a [u8]),
    ToolOutput {
        metadata: &'a [u8],
        output: FoldedOutput<'a>,
    },
}

/// A deterministic, lossless view of a cold recorded-message tail.
///
/// Fields are private so references can only be constructed by the folder. This
/// is not a provider wire format: consumers must explicitly render references or
/// expand them. It neither rewrites a journal nor claims tokenizer/cost savings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldedTail<'a> {
    messages: Vec<FoldedMessage<'a>>,
}

impl<'a> FoldedTail<'a> {
    pub fn messages(&self) -> &[FoldedMessage<'a>] {
        &self.messages
    }

    /// Reconstruct every original message, in order, with byte-identical fields.
    pub fn expand(&self) -> Vec<RecordedMessage<'a>> {
        self.messages
            .iter()
            .map(|message| match *message {
                FoldedMessage::Other(bytes) => RecordedMessage::Other(bytes),
                FoldedMessage::ToolOutput { metadata, output } => {
                    let bytes = match output {
                        FoldedOutput::Bytes(bytes) => bytes,
                        FoldedOutput::Reference {
                            message_index,
                            byte_len,
                        } => match self.messages[message_index] {
                            FoldedMessage::ToolOutput {
                                output: FoldedOutput::Bytes(bytes),
                                ..
                            } => &bytes[..byte_len],
                            _ => unreachable!("folder only emits direct full-output references"),
                        },
                    };
                    RecordedMessage::ToolOutput {
                        metadata,
                        output: bytes,
                    }
                }
            })
            .collect()
    }
}

/// Fold only the supplied cold tail; never pass a warm prompt prefix here.
///
/// Identical outputs share the earliest full copy. A cumulative snapshot may
/// share a later, longer output only when its bytes are an exact prefix of it.
/// The longest matching output wins, with earliest message index as tie-breaker.
/// This yields direct references, including forward references, and deterministic
/// replay independent of hashes, clocks, models or process-local state. Metadata,
/// non-tool messages, order and multiplicity are never removed. Merely sharing a
/// tool/run identity is NOT evidence of supersession: changed bytes are retained.
///
/// Borrowing avoids copying payloads. Worst-case work is quadratic in message
/// count times compared payload length; callers must bound their tail and must
/// not combine disclosure scopes. No matching or references cross the prefix
/// boundary. An empty payload remains inline (a reference would save no bytes).
pub fn fold_tool_outputs<'a>(tail: &[RecordedMessage<'a>]) -> FoldedTail<'a> {
    let messages = tail
        .iter()
        .enumerate()
        .map(|(index, message)| match *message {
            RecordedMessage::Other(bytes) => FoldedMessage::Other(bytes),
            RecordedMessage::ToolOutput { metadata, output } => {
                let mut anchor = index;
                let mut longest = output.len();
                if !output.is_empty() {
                    for (candidate, message) in tail.iter().enumerate() {
                        if let RecordedMessage::ToolOutput { output: bytes, .. } = message
                            && bytes.starts_with(output)
                            && (bytes.len() > longest
                                || (bytes.len() == longest && candidate < anchor))
                        {
                            anchor = candidate;
                            longest = bytes.len();
                        }
                    }
                }
                FoldedMessage::ToolOutput {
                    metadata,
                    output: if anchor == index {
                        FoldedOutput::Bytes(output)
                    } else {
                        FoldedOutput::Reference {
                            message_index: anchor,
                            byte_len: output.len(),
                        }
                    },
                }
            }
        })
        .collect();
    FoldedTail { messages }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool<'a>(metadata: &'a [u8], output: &'a [u8]) -> RecordedMessage<'a> {
        RecordedMessage::ToolOutput { metadata, output }
    }

    #[test]
    fn duplicate_tool_outputs_fold_losslessly() {
        let large = vec![b'x'; 4096];
        let tail = [
            tool(b"read/call-1/ok", &large),
            RecordedMessage::Other(b"user: keep the earlier result"),
            tool(b"read/call-2/ok", &large),
            tool(b"run/1/pending", b"line 1\n"),
            tool(b"run/1/done", b"line 1\nline 2\n"),
            tool(b"run/1/error", b"different"),
            tool(b"other/call-3/error", &large),
        ];
        let folded = fold_tool_outputs(&tail);
        assert_eq!(folded.expand(), tail);
        assert_eq!(folded, fold_tool_outputs(&tail));
        assert_eq!(folded, fold_tool_outputs(&folded.expand()));
        for index in [2, 6] {
            assert!(matches!(
                folded.messages()[index],
                FoldedMessage::ToolOutput {
                    output: FoldedOutput::Reference {
                        message_index: 0,
                        byte_len: 4096
                    },
                    ..
                }
            ));
        }
        assert!(matches!(
            folded.messages()[3],
            FoldedMessage::ToolOutput {
                output: FoldedOutput::Reference {
                    message_index: 4,
                    byte_len: 7
                },
                ..
            }
        ));
        let retained: usize = folded
            .messages()
            .iter()
            .map(|message| match message {
                FoldedMessage::ToolOutput {
                    output: FoldedOutput::Bytes(bytes),
                    ..
                } => bytes.len(),
                _ => 0,
            })
            .sum();
        assert!(retained < large.len() * 2);
    }

    #[test]
    fn warm_prefix_bytes_unchanged() {
        let prefix = b"{  \"role\":\"tool\", \"content\":\"same\" }\r\n\x00\xff";
        let before = prefix.to_vec();
        let tail = [tool(b"a", b"same"), tool(b"b", b"same")];
        let folded = fold_tool_outputs(&tail);
        assert_eq!(prefix.as_slice(), before);
        assert_eq!(folded.expand(), tail);
        // Even a payload present in the prefix must have its own tail anchor.
        assert!(matches!(
            folded.messages()[0],
            FoldedMessage::ToolOutput {
                output: FoldedOutput::Bytes(b"same"),
                ..
            }
        ));
    }

    #[test]
    fn empty_or_single_output_is_identity() {
        assert!(fold_tool_outputs(&[]).messages().is_empty());
        for output in [b"".as_slice(), b"one", b"\x00\xff\r\n"] {
            let tail = [
                RecordedMessage::Other(b"assistant"),
                tool(b"id/status", output),
            ];
            let folded = fold_tool_outputs(&tail);
            assert_eq!(folded.expand(), tail);
            assert_eq!(
                folded.messages(),
                &[
                    FoldedMessage::Other(b"assistant"),
                    FoldedMessage::ToolOutput {
                        metadata: b"id/status",
                        output: FoldedOutput::Bytes(output)
                    },
                ]
            );
        }
    }

    #[test]
    fn distinct_outputs_and_message_boundaries_survive() {
        let tail = [
            tool(b"same id", b"abc"),
            tool(b"same id", b"abd"),
            tool(b"third", b"zabc"),
            tool(b"fourth", b""),
            tool(b"fifth", b""),
            RecordedMessage::Other(b"abc"),
        ];
        let folded = fold_tool_outputs(&tail);
        assert_eq!(folded.expand(), tail);
        assert!(folded.messages().iter().all(|message| !matches!(
            message,
            FoldedMessage::ToolOutput {
                output: FoldedOutput::Reference { .. },
                ..
            }
        )));
    }

    #[test]
    fn prefix_chains_choose_one_longest_anchor() {
        let tail = [
            tool(b"1", b"a"),
            tool(b"2", b"ab"),
            tool(b"3", b"abc"),
            tool(b"4", b"abc"),
        ];
        let folded = fold_tool_outputs(&tail);
        assert_eq!(folded.expand(), tail);
        for index in [0, 1, 3] {
            assert!(matches!(
                folded.messages()[index],
                FoldedMessage::ToolOutput {
                    output: FoldedOutput::Reference {
                        message_index: 2,
                        ..
                    },
                    ..
                }
            ));
        }
    }
}
