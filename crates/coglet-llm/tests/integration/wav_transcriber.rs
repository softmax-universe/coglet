use coglet_llm::wav_transcriber::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn config(endpoint: String) -> WavTranscriberConfig {
    WavTranscriberConfig {
        endpoint,
        model: "fixture-transcribe".into(),
        secret_name: "fixture-secret".into(),
        max_wav_bytes: 1024,
        timeout: Duration::from_millis(500),
    }
}

fn wav() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(38u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(32000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(2u32.to_le_bytes());
    wav.extend([0, 0]);
    wav
}

struct Request {
    headers: String,
    body: Vec<u8>,
}

fn fixture(
    status: u16,
    body: Vec<u8>,
    header_delay: Duration,
    body_delay: Duration,
) -> (String, mpsc::Receiver<Request>, thread::JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/transcriptions", listener.local_addr().unwrap());
    let (sender, receiver) = mpsc::channel();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut headers = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            headers.push_str(&line);
        }
        assert!(length < 100_000);
        let mut request_body = vec![0; length];
        reader.read_exact(&mut request_body).unwrap();
        sender
            .send(Request {
                headers,
                body: request_body,
            })
            .unwrap();
        thread::sleep(header_delay);
        let _ = write!(
            stream,
            "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nLocation: /credential-sink\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.flush();
        thread::sleep(body_delay);
        let _ = stream.write_all(&body);
        drop(stream);
        listener.set_nonblocking(true).unwrap();
        usize::from(listener.accept().is_ok()) + 1
    });
    (endpoint, receiver, worker)
}

fn key(_: &str) -> coglet_llm::Result<String> {
    Ok("PRIVATE-FIXTURE-KEY".into())
}

#[test]
fn wav_success_multipart_and_exact_text_boundary() {
    let text = "é".repeat(2048);
    let (endpoint, requests, worker) = fixture(
        200,
        serde_json::json!({"text": text}).to_string().into_bytes(),
        Duration::ZERO,
        Duration::ZERO,
    );
    let mut client = WavTranscriber::new(config(endpoint), key).unwrap();
    assert_eq!(client.transcribe(&wav()).unwrap(), text);
    let request = requests.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(request.headers.starts_with("POST /transcriptions HTTP/1.1"));
    assert!(request.headers.contains("Bearer PRIVATE-FIXTURE-KEY"));
    assert!(request.headers.contains("multipart/form-data; boundary="));
    let body = String::from_utf8_lossy(&request.body);
    for field in [
        "name=\"model\"",
        "fixture-transcribe",
        "name=\"response_format\"",
        "json",
        "filename=\"audio.wav\"",
        "audio/wav",
    ] {
        assert!(body.contains(field), "missing {field}");
    }
    assert!(
        request
            .body
            .windows(wav().len())
            .any(|window| window == wav())
    );
    assert_eq!(worker.join().unwrap(), 1);
}

#[test]
fn wav_http_refusals_are_redacted_single_attempts() {
    for status in [302, 401, 403, 429, 500, 503] {
        let (endpoint, requests, worker) = fixture(
            status,
            b"PRIVATE-FIXTURE-KEY provider details".to_vec(),
            Duration::ZERO,
            Duration::ZERO,
        );
        let mut client = WavTranscriber::new(config(endpoint), key).unwrap();
        let error = client.transcribe(&wav()).unwrap_err();
        assert!(!error.contains("PRIVATE"));
        assert!(!error.contains("provider details"));
        requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(worker.join().unwrap(), 1);
    }
}

#[test]
fn wav_response_refusals_are_bounded() {
    for body in [
        b"not JSON PRIVATE-FIXTURE-KEY".to_vec(),
        b"{}".to_vec(),
        b"{\"text\":42}".to_vec(),
        b"{\"text\":\"  \"}".to_vec(),
        serde_json::json!({"text": "é".repeat(2049)})
            .to_string()
            .into_bytes(),
        vec![b' '; 65_537],
        b"{\"text\":\"truncated".to_vec(),
        b"{\"text\":\"\xff\"}".to_vec(),
    ] {
        let (endpoint, requests, worker) = fixture(200, body, Duration::ZERO, Duration::ZERO);
        let mut client = WavTranscriber::new(config(endpoint), key).unwrap();
        assert!(!client.transcribe(&wav()).unwrap_err().contains("PRIVATE"));
        requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(worker.join().unwrap(), 1);
    }
}

#[test]
fn wav_header_and_body_deadlines() {
    for (header_delay, body_delay) in [
        (Duration::from_millis(250), Duration::ZERO),
        (Duration::ZERO, Duration::from_millis(250)),
        (Duration::from_millis(60), Duration::from_millis(60)),
    ] {
        let (endpoint, requests, worker) = fixture(
            200,
            b"{\"text\":\"hello\"}".to_vec(),
            header_delay,
            body_delay,
        );
        let mut policy = config(endpoint);
        policy.timeout = Duration::from_millis(80);
        let mut client = WavTranscriber::new(policy, key).unwrap();
        let start = Instant::now();
        assert!(client.transcribe(&wav()).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
        requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(worker.join().unwrap(), 1);
    }
}

#[test]
fn wav_input_rejected_before_secret_resolution() {
    let mut client = WavTranscriber::new(
        config("http://127.0.0.1:1/transcriptions".into()),
        |_: &str| -> coglet_llm::Result<String> { panic!("must not resolve secret") },
    )
    .unwrap();
    let mut malformed = vec![vec![], vec![0; 46], vec![0; 1025]];
    for offset in [0, 4, 8, 16, 20, 22, 28, 32, 34, 40] {
        let mut input = wav();
        input[offset] = 255;
        malformed.push(input);
    }
    for input in malformed {
        assert!(client.transcribe(&input).is_err());
    }
}

#[test]
fn wav_configuration_and_secret_refusals() {
    for endpoint in [
        "http://example.com/transcribe",
        "http://localhost/transcribe",
        "https://user:password@example.com/",
        "https://example.com/?key=PRIVATE",
        "https://example.com/#PRIVATE",
        "file:///tmp/test",
        "not a URL",
    ] {
        assert!(WavTranscriber::new(config(endpoint.into()), key).is_err());
    }
    for timeout in [Duration::ZERO, MAX_TIMEOUT + Duration::from_millis(1)] {
        let mut policy = config("https://example.com/transcribe".into());
        policy.timeout = timeout;
        assert!(WavTranscriber::new(policy, key).is_err());
    }
    for limit in [0, MAX_WAV_BYTES + 1] {
        let mut policy = config("https://example.com/transcribe".into());
        policy.max_wav_bytes = limit;
        assert!(WavTranscriber::new(policy, key).is_err());
    }
    for secret in [
        Ok(String::new()),
        Ok("PRIVATE\r\nInjected: yes".into()),
        Err("PRIVATE store error".into()),
    ] {
        let mut client =
            WavTranscriber::new(config("http://127.0.0.1:1/".into()), move |_: &str| {
                secret.clone()
            })
            .unwrap();
        assert!(!client.transcribe(&wav()).unwrap_err().contains("PRIVATE"));
    }
}
