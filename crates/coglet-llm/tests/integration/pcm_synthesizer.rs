use coglet_llm::pcm_synthesizer::*;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn config(endpoint: String) -> PcmSynthesizerConfig {
    let mut c = PcmSynthesizerConfig::new(endpoint, "fixture-secret");
    c.connect_timeout = Duration::from_millis(500);
    c.first_sample_timeout = Duration::from_millis(400);
    c.timeout = Duration::from_secs(5);
    c
}

fn key(_: &str) -> coglet_llm::Result<String> {
    Ok("PRIVATE-FIXTURE-KEY".into())
}

/// Serve one request: record head+body, answer `status`, then write `pieces` with delays
/// (chunked transfer-encoding so each piece is its own HTTP chunk).
async fn fixture(
    status: u16,
    pieces: Vec<(Vec<u8>, Duration)>,
    keep_open: bool,
) -> (String, tokio::sync::oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1/audio/speech", listener.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(s.read_u8().await.unwrap());
        }
        let text = String::from_utf8(head.clone()).unwrap();
        let len: usize = text
            .lines()
            .find_map(|l| {
                l.to_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0; len];
        s.read_exact(&mut body).await.unwrap();
        let _ = tx.send(format!("{text}{}", String::from_utf8_lossy(&body)));
        let _ = s
            .write_all(format!("HTTP/1.1 {status} X\r\nTransfer-Encoding: chunked\r\nContent-Type: audio/pcm\r\nLocation: /sink\r\n\r\n").as_bytes())
            .await;
        for (bytes, delay) in pieces {
            tokio::time::sleep(delay).await;
            let _ = s
                .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
                .await;
            let _ = s.write_all(&bytes).await;
            let _ = s.write_all(b"\r\n").await;
            let _ = s.flush().await;
        }
        if keep_open {
            tokio::time::sleep(Duration::from_secs(3)).await;
        } else {
            let _ = s.write_all(b"0\r\n\r\n").await;
        }
    });
    (endpoint, rx)
}

#[tokio::test]
async fn streams_aligned_chunks_and_sends_exact_request() {
    let pieces = vec![
        (vec![1u8], Duration::ZERO),
        (vec![2, 3, 4], Duration::ZERO),
        (vec![5; 6], Duration::from_millis(10)),
    ];
    let (endpoint, request) = fixture(200, pieces, false).await;
    let synth = PcmSynthesizer::new(config(endpoint)).unwrap();
    let mut stream = synth
        .request(&mut key, "hello there")
        .unwrap()
        .await
        .unwrap();
    let mut all = Vec::new();
    while let Some(chunk) = stream.next_chunk(4).await.unwrap() {
        assert!(!chunk.is_empty() && chunk.len() % 2 == 0 && chunk.len() <= 4);
        all.extend(chunk);
    }
    assert_eq!(all, vec![1, 2, 3, 4, 5, 5, 5, 5, 5, 5]);
    let request = request.await.unwrap();
    assert!(request.starts_with("POST /v1/audio/speech HTTP/1.1"));
    assert!(request.contains("Bearer PRIVATE-FIXTURE-KEY"));
    for field in [
        "\"model\":\"gpt-4o-mini-tts\"",
        "\"input\":\"hello there\"",
        "\"voice\":\"coral\"",
        "\"response_format\":\"pcm\"",
        "\"speed\":1.15",
    ] {
        assert!(request.contains(field), "missing {field}: {request}");
    }
}

#[tokio::test]
async fn trailing_odd_byte_at_eof_is_an_error() {
    let (endpoint, _) = fixture(200, vec![(vec![1, 2, 3], Duration::ZERO)], false).await;
    let synth = PcmSynthesizer::new(config(endpoint)).unwrap();
    let mut stream = synth.request(&mut key, "x").unwrap().await.unwrap();
    assert_eq!(stream.next_chunk(100).await.unwrap(), Some(vec![1, 2]));
    assert!(stream.next_chunk(100).await.is_err());
}

#[tokio::test]
async fn refusals_are_redacted_single_attempts() {
    for status in [302, 401, 403, 429, 500] {
        let (endpoint, _) = fixture(
            status,
            vec![(b"PRIVATE-FIXTURE-KEY".to_vec(), Duration::ZERO)],
            false,
        )
        .await;
        let synth = PcmSynthesizer::new(config(endpoint)).unwrap();
        let err = match synth.request(&mut key, "x").unwrap().await {
            Err(e) => e,
            Ok(_) => panic!("{status} accepted"),
        };
        assert!(!err.contains("PRIVATE"), "{err}");
    }
}

#[tokio::test]
async fn first_sample_timeout_and_empty_stream_fail() {
    let (endpoint, _) = fixture(200, vec![(vec![1, 2], Duration::from_millis(900))], true).await;
    let synth = PcmSynthesizer::new(config(endpoint)).unwrap();
    assert!(synth.request(&mut key, "x").unwrap().await.is_err());
    let (endpoint, _) = fixture(200, vec![(vec![1], Duration::ZERO)], false).await;
    let synth = PcmSynthesizer::new(config(endpoint)).unwrap();
    assert!(
        synth.request(&mut key, "x").unwrap().await.is_err(),
        "one byte is not a sample"
    );
}

#[tokio::test]
async fn stream_ceiling_is_enforced() {
    let big = vec![0u8; MAX_PCM_STREAM_BYTES / 2 + 2];
    let (endpoint, _) = fixture(
        200,
        vec![(big.clone(), Duration::ZERO), (big, Duration::ZERO)],
        false,
    )
    .await;
    let synth = PcmSynthesizer::new(config(endpoint)).unwrap();
    let mut stream = synth.request(&mut key, "x").unwrap().await.unwrap();
    let mut failed = false;
    for _ in 0..1000 {
        match stream.next_chunk(4800).await {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    assert!(failed);
}

#[tokio::test]
async fn invalid_input_never_touches_the_network_or_secret() {
    let synth = PcmSynthesizer::new(config("http://127.0.0.1:9/v1/audio/speech".into())).unwrap();
    let mut asked = false;
    let mut spy = |_: &str| {
        asked = true;
        Ok("k".to_owned())
    };
    assert!(synth.request(&mut spy, "   ").is_err());
    assert!(
        synth
            .request(&mut spy, &"a".repeat(MAX_TTS_TEXT_BYTES + 1))
            .is_err()
    );
    assert!(!asked);
    for url in [
        "http://localhost:80/x",
        "http://192.168.1.1/x",
        "http://user@127.0.0.1/x",
        "https://api.openai.com/x?q=1",
        "https://api.openai.com/x#f",
        "ftp://127.0.0.1/x",
    ] {
        assert!(PcmSynthesizer::new(config(url.into())).is_err(), "{url}");
    }
    assert!(PcmSynthesizer::new(config("https://api.openai.com/v1/audio/speech".into())).is_ok());
    assert!(PcmSynthesizer::new(config("http://[::1]:1/x".into())).is_ok());
    let mut c = config("https://api.openai.com/x".into());
    c.speed_milli = 2001;
    assert!(PcmSynthesizer::new(c).is_err());
    let mut c = config("https://api.openai.com/x".into());
    c.timeout = Duration::from_secs(600);
    c.first_sample_timeout = Duration::from_secs(600);
    let s = PcmSynthesizer::new(c).unwrap();
    assert_eq!(s.config().timeout, Duration::from_secs(60));
    assert_eq!(s.config().first_sample_timeout, Duration::from_secs(10));
}
