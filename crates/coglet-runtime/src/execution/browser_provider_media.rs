//! Closed ordinary media vocabulary for the original installed connection.
//! No caller-supplied provider envelope, tool result, text injection or raw writer.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeBrowserMediaCommand {
    Setup {
        model: String,
        instructions: String,
        voice: Option<String>,
    },
    Begin {},
    Audio {
        pcm16: String,
    },
    Commit {},
    Cancel {},
    Truncate {
        item: String,
        played_ms: u32,
    },
}
impl NativeBrowserMediaCommand {
    pub(super) fn envelopes(&self, provider: &str) -> crate::Result<Vec<Value>> {
        let openai = match provider {
            "openai" => true,
            "gemini" => false,
            _ => return Err("invalid_argument".into()),
        };
        Ok(match self {
            Self::Setup {
                model,
                instructions,
                voice,
            } => {
                if model.is_empty()
                    || model.len() > 256
                    || !model.bytes().all(|b| b.is_ascii_graphic())
                    || instructions.len() > 8192
                    || instructions.contains('\0')
                    || voice.as_ref().is_some_and(|s| {
                        s.is_empty()
                            || s.len() > 64
                            || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    || (!openai && voice.is_some())
                {
                    return Err("invalid_argument".into());
                }
                // This finite browser composition exposes no unrelated Face tools.
                let tool = json!({"name":"face.do","description":"Propose a bounded browser task; admission is not success.",
                    "parameters":{"type":"object","properties":{"app":{"type":"string","enum":["browser"]},
                    "request":{"type":"string"}},"required":["app","request"],"additionalProperties":false}});
                if openai {
                    let mut audio = json!({"input":{"format":{"type":"audio/pcm","rate":24000},"turn_detection":null,
                        "transcription":{"model":"gpt-4o-mini-transcribe"}},"output":{"format":{"type":"audio/pcm","rate":24000}}});
                    if let Some(voice) = voice {
                        audio["output"]["voice"] = json!(voice);
                    }
                    let mut tool = tool;
                    tool["type"] = json!("function");
                    vec![
                        json!({"type":"session.update","session":{"type":"realtime","instructions":instructions,
                        "audio":audio,"tools":[tool],"tool_choice":"auto"}}),
                    ]
                } else {
                    let model = if model.starts_with("models/") {
                        model.clone()
                    } else {
                        format!("models/{model}")
                    };
                    vec![
                        json!({"setup":{"model":model,"generationConfig":{"responseModalities":["AUDIO"]},
                        "systemInstruction":{"parts":[{"text":instructions}]},"tools":[{"functionDeclarations":[tool]}],
                        "inputAudioTranscription":{},"outputAudioTranscription":{}}}),
                    ]
                }
            }
            Self::Begin {} if openai => vec![json!({"type":"input_audio_buffer.clear"})],
            // Constrained Gemini sessions retain server VAD; explicit activity closes them.
            Self::Begin {} => vec![],
            Self::Audio { pcm16 } => {
                let bytes = STANDARD.decode(pcm16).map_err(|_| "invalid_argument")?;
                if bytes.is_empty()
                    || bytes.len() > 9600
                    || bytes.len() % 2 != 0
                    || STANDARD.encode(&bytes) != *pcm16
                {
                    return Err("invalid_argument".into());
                }
                if openai {
                    vec![json!({"type":"input_audio_buffer.append","audio":pcm16})]
                } else {
                    vec![
                        json!({"realtimeInput":{"audio":{"data":pcm16,"mimeType":"audio/pcm;rate=16000"}}}),
                    ]
                }
            }
            Self::Commit {} if openai => vec![
                json!({"type":"input_audio_buffer.commit"}),
                json!({"type":"response.create"}),
            ],
            Self::Commit {} => vec![json!({"realtimeInput":{"audioStreamEnd":true}})],
            Self::Cancel {} if openai => vec![json!({"type":"response.cancel"})],
            Self::Cancel {} => vec![],
            Self::Truncate { item, played_ms } if openai => {
                if item.is_empty()
                    || item.len() > 256
                    || !item
                        .bytes()
                        .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
                    || *played_ms > 120_000
                {
                    return Err("invalid_argument".into());
                }
                vec![
                    json!({"type":"conversation.item.truncate","item_id":item,"content_index":0,"audio_end_ms":played_ms}),
                ]
            }
            Self::Truncate { .. } => return Err("invalid_argument".into()),
        })
    }
    pub(super) fn is_setup(&self) -> bool {
        matches!(self, Self::Setup { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_vocabulary_cannot_encode_result_or_arbitrary_provider_content() {
        for raw in [
            r#"{"kind":"tool_result","call":"x","output":"secret"}"#,
            r#"{"kind":"raw","text":"secret"}"#,
            r#"{"kind":"begin","text":"secret"}"#,
            r#"{"kind":"setup","model":"m","instructions":"","tools":[]}"#,
        ] {
            assert!(serde_json::from_str::<NativeBrowserMediaCommand>(raw).is_err());
        }
        for provider in ["openai", "gemini"] {
            let setup = NativeBrowserMediaCommand::Setup {
                model: "m".into(),
                instructions: "fixed".into(),
                voice: None,
            }
            .envelopes(provider)
            .unwrap();
            let text = serde_json::to_string(&setup).unwrap();
            assert!(text.contains("face.do"));
            assert!(!text.contains("function_call_output"));
            assert!(!text.contains("toolResponse"));
            for cmd in [
                NativeBrowserMediaCommand::Begin {},
                NativeBrowserMediaCommand::Commit {},
                NativeBrowserMediaCommand::Cancel {},
                NativeBrowserMediaCommand::Audio {
                    pcm16: STANDARD.encode([0, 0]),
                },
            ] {
                let local_only = provider == "gemini"
                    && matches!(
                        cmd,
                        NativeBrowserMediaCommand::Begin {} | NativeBrowserMediaCommand::Cancel {}
                    );
                assert_eq!(cmd.envelopes(provider).unwrap().is_empty(), local_only);
            }
        }
    }
    #[test]
    fn media_original_tls_writes_are_closed_and_setup_is_once_only() {
        for provider in ["openai", "gemini"] {
            let (mut connection, peer) =
                super::super::browser_provider_native::fixture::pair(provider);
            peer.start.send(false).unwrap();
            assert!(
                connection
                    .send_media(NativeBrowserMediaCommand::Begin {})
                    .is_err()
            );
            let setup = || NativeBrowserMediaCommand::Setup {
                model: "m".into(),
                instructions: "fixed".into(),
                voice: None,
            };
            connection.send_media(setup()).unwrap();
            assert!(connection.send_media(setup()).is_err());
            for cmd in [
                NativeBrowserMediaCommand::Begin {},
                NativeBrowserMediaCommand::Audio {
                    pcm16: STANDARD.encode([0, 0]),
                },
                NativeBrowserMediaCommand::Commit {},
                NativeBrowserMediaCommand::Cancel {},
            ] {
                connection.send_media(cmd).unwrap();
            }
            assert!(
                connection
                    .send_media(NativeBrowserMediaCommand::Audio {
                        pcm16: "bad".into()
                    })
                    .is_err()
            );
            connection.close();
            let captured = peer.done.join().unwrap();
            let mut wire = captured.as_slice();
            let mut values = Vec::new();
            while !wire.is_empty() {
                assert_eq!(wire[0], 0x81);
                assert_ne!(wire[1] & 128, 0);
                let (len, header) = match wire[1] & 127 {
                    126 => (
                        u16::from_be_bytes(wire[2..4].try_into().unwrap()) as usize,
                        4,
                    ),
                    n @ 0..=125 => (n as usize, 2),
                    _ => panic!("unexpected oversized fixture frame"),
                };
                let mask = &wire[header..header + 4];
                let bytes: Vec<_> = wire[header + 4..header + 4 + len]
                    .iter()
                    .enumerate()
                    .map(|(i, b)| b ^ mask[i % 4])
                    .collect();
                values.push(serde_json::from_slice::<Value>(&bytes).unwrap());
                wire = &wire[header + 4 + len..];
            }
            assert_eq!(values.len(), if provider == "openai" { 6 } else { 3 });
            for value in values {
                assert_ne!(value["type"], "conversation.item.create");
                assert!(value.get("toolResponse").is_none());
                assert!(value.get("clientContent").is_none());
            }
        }
    }
    #[test]
    fn gemini_constrained_turns_use_server_vad_and_audio_stream_end() {
        let setup = NativeBrowserMediaCommand::Setup {
            model: "m".into(),
            instructions: "brief".into(),
            voice: None,
        }
        .envelopes("gemini")
        .unwrap();
        assert!(setup[0]["setup"].get("realtimeInputConfig").is_none());
        for _ in 0..2 {
            assert!(
                NativeBrowserMediaCommand::Begin {}
                    .envelopes("gemini")
                    .unwrap()
                    .is_empty()
            );
            assert!(
                NativeBrowserMediaCommand::Cancel {}
                    .envelopes("gemini")
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                NativeBrowserMediaCommand::Commit {}
                    .envelopes("gemini")
                    .unwrap(),
                vec![json!({"realtimeInput":{"audioStreamEnd":true}})]
            );
        }
    }
    #[test]
    fn media_validation_is_bounded_and_pcm_only() {
        for bytes in [vec![], vec![0], vec![0; 9602]] {
            assert!(
                NativeBrowserMediaCommand::Audio {
                    pcm16: STANDARD.encode(bytes)
                }
                .envelopes("openai")
                .is_err()
            );
        }
        assert!(
            NativeBrowserMediaCommand::Audio {
                pcm16: "AA==\n".into()
            }
            .envelopes("gemini")
            .is_err()
        );
        assert!(
            NativeBrowserMediaCommand::Truncate {
                item: "x".into(),
                played_ms: 120001
            }
            .envelopes("openai")
            .is_err()
        );
        assert!(
            NativeBrowserMediaCommand::Truncate {
                item: "x".into(),
                played_ms: 1
            }
            .envelopes("gemini")
            .is_err()
        );
    }
}
