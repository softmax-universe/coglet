//! A single transient picture for the app's own model turn.
//! Same representation/limit as the Cogent question: `image: {type, data}`.
use serde::{Deserialize, Serialize};

pub const MAX_IMAGE_BASE64: usize = 160 * 1024;
pub const MAX_IMAGE_FRAME: usize = MAX_IMAGE_BASE64 + 32 * 1024;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationImage {
    #[serde(rename = "type")]
    pub mime: String,
    pub data: String,
}
// Never let a debug print of a turn disclose its picture.
impl std::fmt::Debug for ConversationImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConversationImage")
            .field("type", &self.mime)
            .field("base64_bytes", &self.data.len())
            .finish()
    }
}
impl ConversationImage {
    pub fn valid(&self) -> bool {
        if self.data.is_empty() || self.data.len() > MAX_IMAGE_BASE64 {
            return false;
        }
        let Some(bytes) = super::conversation::decode_base64(&self.data) else {
            return false;
        };
        match self.mime.as_str() {
            "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
            "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
            "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
            _ => false,
        }
    }
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pictures_are_bounded_typed_and_redacted() {
        let mut image = ConversationImage {
            mime: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        };
        assert!(image.valid());
        assert!(!format!("{image:?}").contains(&image.data));
        image.mime = "image/jpeg".into();
        assert!(!image.valid());
        image.mime = "image/png".into();
        image.data = "iVBORw0KGgo=".to_owned() + &"A".repeat(MAX_IMAGE_BASE64);
        assert!(!image.valid());
        image.data = "iVBORw0KGg?=".into();
        assert!(!image.valid());
    }
}

#[cfg(test)]
mod framing {
    use super::*;
    use crate::conversation::{self, Message};
    #[tokio::test]
    async fn image_frame_round_trips_without_raising_text_cap() {
        let image = ConversationImage {
            mime: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        };
        let message = Message::ConversationImageTurn {
            text: "What is here?".into(),
            turn_id: "12345678-1234-1234-1234-123456789abc".into(),
            image,
        };
        let (mut tx, mut rx) = tokio::io::duplex(4096);
        conversation::write(&mut tx, &message).await.unwrap();
        assert_eq!(conversation::read(&mut rx).await.unwrap(), message);
        use tokio::io::AsyncWriteExt;
        tx.write_u32((conversation::MAX_FRAME + 1) as u32)
            .await
            .unwrap();
        assert!(conversation::read(&mut rx).await.is_err());
    }
}
