use coglet_proto::wire::{FrameError, MAX_FRAME, read_frame, write_frame};
use serde_json::{Value, json};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

// Alternate short I/O with Pending so a successful round trip must retain both
// prefix and body progress across polls, without relying on scheduler timing.
struct Fragmented {
    bytes: Vec<u8>,
    position: usize,
    pending: bool,
    width: usize,
}

impl Fragmented {
    fn new(bytes: Vec<u8>, width: usize) -> Self {
        Self {
            bytes,
            position: 0,
            pending: true,
            width,
        }
    }

    fn pause(&mut self, cx: &Context<'_>) -> bool {
        let pending = self.pending;
        self.pending = !pending;
        if pending {
            cx.waker().wake_by_ref();
        }
        pending
    }
}

impl AsyncRead for Fragmented {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.pause(cx) {
            return Poll::Pending;
        }
        let n = self
            .width
            .min(buf.remaining())
            .min(self.bytes.len() - self.position);
        buf.put_slice(&self.bytes[self.position..self.position + n]);
        self.position += n;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Fragmented {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.pause(cx) {
            return Poll::Pending;
        }
        let n = self.width.min(buf.len());
        self.bytes.extend_from_slice(&buf[..n]);
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.pause(cx) {
            Poll::Pending
        } else {
            Poll::Ready(Ok(()))
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn fragmented_prefix_and_body_preserve_progress_and_next_frame() {
    let values = [json!(null), json!({"text":"fragmented", "value":u64::MAX})];
    let mut expected = Vec::new();
    for value in &values {
        write_frame(&mut expected, value).await.unwrap();
    }
    for width in [1, 2, 3, 7] {
        let mut writer = Fragmented::new(Vec::new(), width);
        for value in &values {
            write_frame(&mut writer, value).await.unwrap();
        }
        assert_eq!(writer.bytes, expected);
        let mut reader = Fragmented::new(writer.bytes, width);
        for value in &values {
            assert_eq!(read_frame(&mut reader).await.unwrap(), *value);
        }
        assert_eq!(reader.position, expected.len());
    }
}

#[tokio::test]
async fn every_truncated_prefix_and_body_returns_unexpected_eof() {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &json!({"text":"short body"}))
        .await
        .unwrap();
    for end in 0..bytes.len() {
        let mut reader = Fragmented::new(bytes[..end].to_vec(), 1);
        assert!(
            matches!(read_frame(&mut reader).await, Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof),
            "truncated at {end}"
        );
    }
}

#[tokio::test]
async fn exact_frame_limits_accept_and_oversize_write_emits_nothing() {
    // A text length above 65535 has a five-byte deterministic CBOR header.
    let maximum = json!("a".repeat(MAX_FRAME - 5));
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &maximum).await.unwrap();
    assert_eq!(&bytes[..4], &(MAX_FRAME as u32).to_be_bytes());
    assert_eq!(bytes.len(), MAX_FRAME + 4);
    assert_eq!(read_frame(&mut bytes.as_slice()).await.unwrap(), maximum);

    let mut output = Vec::new();
    assert!(matches!(
        write_frame(&mut output, &json!("a".repeat(MAX_FRAME - 4))).await,
        Err(FrameError::Length)
    ));
    assert!(output.is_empty());

    let mut minimum = [0, 0, 0, 1, 0xf6].as_slice();
    assert_eq!(read_frame(&mut minimum).await.unwrap(), Value::Null);
    assert!(minimum.is_empty());
}

#[tokio::test]
async fn invalid_lengths_leave_body_unread() {
    for length in [0, (MAX_FRAME + 1) as u32, u32::MAX] {
        let mut bytes = length.to_be_bytes().to_vec();
        bytes.extend_from_slice(b"unread body");
        let mut reader = Fragmented::new(bytes, 1);
        assert!(matches!(
            read_frame(&mut reader).await,
            Err(FrameError::Length)
        ));
        assert_eq!(reader.position, 4, "length {length}");
    }
}

#[tokio::test]
async fn framed_values_round_trip_and_frozen_negatives_fail() {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &json!({"value": u64::MAX}))
        .await
        .unwrap();
    assert_eq!(
        read_frame(&mut bytes.as_slice()).await.unwrap(),
        json!({"value": u64::MAX})
    );
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../../spec/fixtures/hub/framing.json")).unwrap();
    for case in cases {
        let bytes = hex::decode(case["hex"].as_str().unwrap()).unwrap();
        let mut source = bytes.as_slice();
        let result = read_frame(&mut source).await;
        // Trailing bytes are an operation-order violation (not part of this frame).
        if case["name"] == "trailing-frame" {
            assert!(result.is_ok());
            assert!(!source.is_empty());
        } else {
            assert!(result.is_err(), "{}", case["name"]);
        }
    }
    assert!(
        write_frame(&mut Vec::new(), &json!("a".repeat(MAX_FRAME)))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn oversize_is_rejected_without_reading_or_allocating_body() {
    let (mut tx, mut rx) = tokio::io::duplex(8);
    use tokio::io::AsyncWriteExt;
    tx.write_all(&((MAX_FRAME + 1) as u32).to_be_bytes())
        .await
        .unwrap();
    let result =
        tokio::time::timeout(std::time::Duration::from_millis(100), read_frame(&mut rx)).await;
    assert!(result.unwrap().is_err()); // writer stays open without providing body
}
