use super::*;
use std::sync::Arc;

fn png() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap()
}
#[test]
fn mocked_generation_and_edit_return_displayable_files_without_overwrite() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    use std::net::TcpListener;
    let tmp = tempfile::tempdir().unwrap();
    let surfaces = tmp.path().join("surfaces");
    fs::create_dir(&surfaces).unwrap();
    let source = surfaces.join("input.png");
    fs::write(&source, png()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        for edit in [false, true] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut received = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                received.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&received);
                if let Some((headers, body)) = text.split_once("\r\n\r\n") {
                    let length: usize = headers
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .map(str::to_owned)
                        })
                        .unwrap()
                        .parse()
                        .unwrap();
                    if body.len() >= length {
                        break;
                    }
                }
            }
            let text = String::from_utf8(received).unwrap();
            assert!(text.contains("x-goog-api-key: fixture-key"));
            assert_eq!(text.contains("inlineData"), edit);
            let reply = json!({"candidates":[{"content":{"parts":[{"inlineData":{"mimeType":"image/png","data":STANDARD.encode(png())}}]}}]}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", reply.len(), reply).unwrap();
        }
    });
    let mut media = Media::new(Arc::new(|_| Ok("fixture-key".into())));
    media.endpoint = endpoint;
    media.folder = Some(surfaces.join("generated"));
    for tool in ["media.generate_image", "media.edit_image"] {
        let reply = media.run(
            tool,
            &json!({"prompt":"original landscape", "path":source}),
            || true,
        );
        // Generate does not accept a source argument.
        let reply = if tool == "media.generate_image" {
            assert_eq!(reply["error"], "invalid_argument");
            media.run(tool, &json!({"prompt":"original landscape"}), || true)
        } else {
            reply
        };
        assert_eq!(reply["width"], 1, "{reply}");
        assert_eq!(reply["height"], 1);
        let path = Path::new(reply["path"].as_str().unwrap());
        assert_ne!(path, source);
        assert_eq!(fs::read(path).unwrap(), png());
        assert_eq!(
            reqwest::Url::parse(reply["url"].as_str().unwrap())
                .unwrap()
                .to_file_path()
                .unwrap(),
            path
        );
    }
    assert_eq!(fs::read(source).unwrap(), png());
    thread.join().unwrap();
}
#[test]
fn validates_arguments_before_credentials_or_effects() {
    for args in [
        json!({}),
        json!({"prompt":""}),
        json!({"prompt":"x","size":"4K"}),
        json!({"prompt":"x","aspect_ratio":"invalid"}),
        json!({"prompt":"x","url":"https://invalid"}),
        json!({"prompt":"x".repeat(8001)}),
    ] {
        assert!(request("media.generate_image", &args).is_err());
    }
    let body = request(
        "media.generate_image",
        &json!({"prompt":" an original landscape ","aspect_ratio":"16:9","size":"1K"}),
    )
    .unwrap();
    assert_eq!(
        body["contents"][0]["parts"][0]["text"],
        "an original landscape"
    );
    assert_eq!(
        body["generationConfig"]["imageConfig"]["aspectRatio"],
        "16:9"
    );
    assert!(request("other", &json!({"prompt":"x"})).is_err());
}
#[test]
fn bounded_rate_counts_failed_attempts_and_expires() {
    let now = Instant::now();
    let mut calls = Vec::new();
    assert!(admit(&mut calls, now).is_ok());
    assert!(admit(&mut calls, now).is_ok());
    assert_eq!(admit(&mut calls, now), Err("rate_limited"));
    for minute in 1..10 {
        for _ in 0..2 {
            admit(&mut calls, now + Duration::from_secs(minute * 60)).unwrap();
        }
    }
    assert_eq!(
        admit(&mut calls, now + Duration::from_secs(601)),
        Err("rate_limited")
    );
    assert!(admit(&mut calls, now + Duration::from_secs(3600)).is_ok());
}
#[test]
fn png_response_and_dimensions_are_bounded() {
    let bytes = png();
    assert_eq!(dimensions(&bytes), Ok((1, 1)));
    let reply = json!({"candidates":[{"content":{"parts":[{"inlineData":{"mimeType":"image/png","data":STANDARD.encode(&bytes)}}]}}]});
    assert_eq!(image_of(&reply).unwrap(), bytes);
    assert!(image_of(&json!({"error":{"message":"secret provider detail"}})).is_err());
    assert!(dimensions(b"not a PNG").is_err());
    let mut oversized = png();
    oversized[16..20].copy_from_slice(&4097_u32.to_be_bytes());
    assert!(dimensions(&oversized).is_err());
}
#[test]
fn source_containment_rejects_siblings_symlinks_and_nonfiles() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("surfaces");
    fs::create_dir(&root).unwrap();
    let own = root.join("input.png");
    fs::write(&own, png()).unwrap();
    assert_eq!(source_bytes(&root, &own).unwrap(), png());
    let outside = tmp.path().join("private.png");
    fs::write(&outside, png()).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link.png")).unwrap();
    assert!(source_bytes(&root, &outside).is_err());
    assert!(source_bytes(&root, &root.join("link.png")).is_err());
    assert!(source_bytes(&root, &root).is_err());
    assert!(source_bytes(&root, Path::new("input.png")).is_err());
    let large = fs::File::create(root.join("large.png")).unwrap();
    large.set_len(MAX_IMAGE + 1).unwrap();
    assert!(source_bytes(&root, &root.join("large.png")).is_err());
}
#[test]
fn retention_only_removes_owned_files_and_output_is_private() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("generated");
    for _ in 0..40 {
        save(&folder, &png()).unwrap();
    }
    assert_eq!(fs::read_dir(&folder).unwrap().count(), MAX_FILES);
    let kept = folder.join("keep.png");
    fs::write(&kept, png()).unwrap();
    cleanup(&folder, SystemTime::now() + RETENTION).unwrap();
    assert!(kept.exists());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    let path = save(&folder, &png()).unwrap();
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
}
#[test]
fn availability_never_waits_and_probes_the_broker_once_at_a_time() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let (answer, answers) = mpsc::channel::<bool>();
    let (answers, counted) = (Mutex::new(answers), calls.clone());
    let media = Media::new(Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        match answers
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
        {
            Ok(true) => Ok("fixture-key".into()),
            _ => Err("broker down".into()),
        }
    }));
    let settle = || {
        let end = Instant::now() + Duration::from_secs(5);
        while media.probe.lock().unwrap().running {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let asked = Instant::now();
    for _ in 0..100 {
        assert!(!media.available());
    }
    assert!(asked.elapsed() < Duration::from_secs(5));
    answer.send(false).unwrap();
    settle();
    // A failure stands for a while: no broker process for every catalog read.
    assert!(!media.available());
    settle();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    media.probe.lock().unwrap().due = Some(Instant::now());
    assert!(!media.available());
    answer.send(true).unwrap();
    settle();
    assert!(media.available());
    // An old answer is still given at once while the next probe is held.
    media.probe.lock().unwrap().due = Some(Instant::now());
    assert!(media.available());
    answer.send(false).unwrap();
    settle();
    assert!(!media.available());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}
#[test]
fn unavailable_and_cancelled_calls_do_not_write_and_errors_are_redacted() {
    let tmp = tempfile::tempdir().unwrap();
    let mut media = Media::new(Arc::new(|_| Err("private provider error".into())));
    media.folder = Some(tmp.path().join("generated"));
    let args = json!({"prompt":"original landscape"});
    assert_eq!(
        media.run("media.generate_image", &args, || true),
        json!({"error":"no_key"})
    );
    assert_eq!(
        media.run("media.generate_image", &args, || false),
        json!({"error":"cancelled"})
    );
    assert!(!media.folder.as_ref().unwrap().exists());
}
