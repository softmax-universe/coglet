use super::*;
use std::sync::Arc;

fn png() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap()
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
