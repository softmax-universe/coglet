//! Host-only Gemini image tools. No provider credential crosses the app bridge.
use crate::face_presence::SecretResolver;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

pub(super) const LONGEST: Duration = Duration::from_secs(55);
const REQUEST: Duration = Duration::from_secs(40);
const MAX_IMAGE: u64 = 8 * 1024 * 1024;
const MAX_REPLY: u64 = 12 * 1024 * 1024;
const MAX_FILES: usize = 32;
const RETENTION: Duration = Duration::from_secs(24 * 3600);
/// How long a credential probe's answer stands before the next catalog read starts another.
const FOUND_FOR: Duration = Duration::from_secs(15 * 60);
const MISSING_FOR: Duration = Duration::from_secs(60);
const ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-image:generateContent";
pub(super) fn handles(tool: &str) -> bool {
    matches!(tool, "media.generate_image" | "media.edit_image")
}
type Outcome<T> = Result<T, &'static str>;

pub(super) struct Media {
    key: SecretResolver,
    endpoint: String,
    folder: Option<PathBuf>,
    // Serialize requests and filesystem housekeeping; a second caller never queues a paid request.
    gate: Mutex<()>,
    calls: Mutex<Vec<Instant>>,
    probe: Arc<Mutex<Probe>>,
}
/// The last answer on whether there is a credential. A broker read can take ten seconds.
#[derive(Default)]
struct Probe {
    found: bool,
    running: bool,
    due: Option<Instant>,
}
impl Media {
    pub fn new(key: SecretResolver) -> Self {
        Self {
            key,
            endpoint: ENDPOINT.into(),
            folder: std::env::home_dir()
                .map(|h| h.join("Library/Application Support/Softmax/surfaces/generated")),
            gate: Mutex::new(()),
            calls: Mutex::new(Vec::new()),
            probe: Arc::default(),
        }
    }
    /// Never waits for the broker: conversation handling reads the catalog. Answers with what
    /// is known, false at first, and probes on one thread of its own when that is out of date.
    pub fn available(&self) -> bool {
        let Ok(mut probe) = self.probe.lock() else {
            return false;
        };
        if !probe.running && probe.due.is_none_or(|due| Instant::now() >= due) {
            let (key, shared) = (self.key.clone(), self.probe.clone());
            probe.running = std::thread::Builder::new()
                .name("gemini-probe".into())
                .spawn(move || {
                    let found = key("gemini").is_ok();
                    if let Ok(mut probe) = shared.lock() {
                        let stands = if found { FOUND_FOR } else { MISSING_FOR };
                        *probe = Probe {
                            found,
                            running: false,
                            due: Some(Instant::now() + stands),
                        };
                    }
                })
                .is_ok();
        }
        probe.found
    }
    pub fn run(&self, tool: &str, args: &Value, active: impl Fn() -> bool) -> Value {
        self.generate(tool, args, active)
            .unwrap_or_else(|error| json!({"error": error}))
    }
    fn generate(&self, tool: &str, args: &Value, active: impl Fn() -> bool) -> Outcome<Value> {
        let _gate = self.gate.try_lock().map_err(|_| "busy")?;
        let mut body = request(tool, args)?;
        let folder = self.folder.as_deref().ok_or("unavailable")?;
        if tool == "media.edit_image" {
            let root = folder.parent().ok_or("unavailable")?;
            let source = args["path"].as_str().ok_or("invalid_argument")?;
            let bytes = source_bytes(root, Path::new(source))?;
            dimensions(&bytes)?;
            body["contents"][0]["parts"].as_array_mut().ok_or("invalid_argument")?.push(
                json!({"inlineData": {"mimeType": "image/png", "data": STANDARD.encode(bytes)}}));
        }
        if !active() {
            return Err("cancelled");
        }
        let key = (self.key)("gemini").map_err(|_| "no_key")?;
        let client = coglet_common::http::direct_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(REQUEST)
            .build()
            .map_err(|_| "unavailable")?;
        // Count attempts, including provider failures: at most two per minute and twenty per hour.
        admit(
            &mut *self.calls.lock().map_err(|_| "unavailable")?,
            Instant::now(),
        )?;
        if !active() {
            return Err("cancelled");
        }
        let reply = client
            .post(&self.endpoint)
            .header("x-goog-api-key", key)
            .json(&body)
            .send()
            .map_err(|_| "unavailable")?;
        match reply.status().as_u16() {
            200 => {}
            401 | 403 => return Err("no_key"),
            429 => return Err("rate_limited"),
            _ => return Err("unavailable"),
        }
        let mut bytes = Vec::new();
        reply
            .take(MAX_REPLY + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "unavailable")?;
        if bytes.len() as u64 > MAX_REPLY {
            return Err("invalid_answer");
        }
        let answer: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_answer")?;
        let image = image_of(&answer)?;
        let (width, height) = dimensions(&image)?;
        if !active() {
            return Err("cancelled");
        }
        let path = save(folder, &image)?;
        let url = reqwest::Url::from_file_path(&path).map_err(|_| "unavailable")?;
        Ok(json!({"url": url.as_str(), "path": path, "width": width, "height": height}))
    }
}
fn request(tool: &str, args: &Value) -> Outcome<Value> {
    if !handles(tool) {
        return Err("unknown_tool");
    }
    let fields = args.as_object().ok_or("invalid_argument")?;
    let edit = tool == "media.edit_image";
    if fields.keys().any(|k| {
        !matches!(k.as_str(), "prompt" | "aspect_ratio" | "size") && !(edit && k == "path")
    }) {
        return Err("invalid_argument");
    }
    let prompt = args["prompt"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 8000)
        .ok_or("invalid_argument")?;
    // Nano Banana's standard model produces roughly 1K images; do not silently bill a larger model.
    if args.get("size").is_some_and(|s| s != "1K") {
        return Err("invalid_argument");
    }
    let mut config = json!({"responseModalities": ["IMAGE"]});
    if let Some(ratio) = args.get("aspect_ratio") {
        if !ratio.as_str().is_some_and(|s| {
            [
                "1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9",
            ]
            .contains(&s)
        }) {
            return Err("invalid_argument");
        }
        config["imageConfig"] = json!({"aspectRatio": ratio});
    }
    Ok(json!({"contents": [{"parts": [{"text": prompt}]}], "generationConfig": config}))
}
fn admit(calls: &mut Vec<Instant>, now: Instant) -> Outcome<()> {
    calls.retain(|t| now.saturating_duration_since(*t) < Duration::from_secs(3600));
    if calls.len() >= 20
        || calls
            .iter()
            .filter(|t| now.saturating_duration_since(**t) < Duration::from_secs(60))
            .count()
            >= 2
    {
        return Err("rate_limited");
    }
    calls.push(now);
    Ok(())
}
fn source_bytes(root: &Path, source: &Path) -> Outcome<Vec<u8>> {
    if !source.is_absolute() {
        return Err("invalid_source");
    }
    let root = root.canonicalize().map_err(|_| "invalid_source")?;
    let source = source.canonicalize().map_err(|_| "invalid_source")?;
    if !source.starts_with(&root) {
        return Err("invalid_source");
    }
    // Walk relative to an open root directory. A renamed/symlinked ancestor cannot
    // redirect a read outside the admitted directory between check and open.
    use std::os::fd::{AsRawFd, FromRawFd};
    let relative = source.strip_prefix(&root).map_err(|_| "invalid_source")?;
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return Err("invalid_source");
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&root)
        .map_err(|_| "invalid_source")?;
    for (index, part) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = part else {
            return Err("invalid_source");
        };
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(name.as_bytes()).map_err(|_| "invalid_source")?;
        let directory = if index + 1 < components.len() {
            libc::O_DIRECTORY
        } else {
            0
        };
        // SAFETY: file owns a valid directory descriptor and name is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                file.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | directory,
            )
        };
        if fd < 0 {
            return Err("invalid_source");
        }
        // SAFETY: openat returned a new, exclusively owned descriptor.
        file = unsafe { fs::File::from_raw_fd(fd) };
    }
    let meta = file.metadata().map_err(|_| "invalid_source")?;
    if !meta.is_file() || meta.len() > MAX_IMAGE {
        return Err("invalid_source");
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "invalid_source")?;
    if bytes.len() as u64 > MAX_IMAGE {
        return Err("invalid_source");
    }
    Ok(bytes)
}
fn image_of(answer: &Value) -> Outcome<Vec<u8>> {
    let parts = answer["candidates"][0]["content"]["parts"]
        .as_array()
        .ok_or("no_image")?;
    let image = parts
        .iter()
        .find_map(|p| p.get("inlineData"))
        .ok_or("no_image")?;
    if image["mimeType"] != "image/png" {
        return Err("invalid_answer");
    }
    let data = image["data"]
        .as_str()
        .filter(|s| s.len() as u64 <= MAX_REPLY)
        .ok_or("invalid_answer")?;
    let bytes = STANDARD.decode(data).map_err(|_| "invalid_answer")?;
    if bytes.len() as u64 > MAX_IMAGE {
        return Err("invalid_answer");
    }
    Ok(bytes)
}
/// Inspect the PNG header without decoding untrusted pixels or allocating by their dimensions.
fn dimensions(bytes: &[u8]) -> Outcome<(u32, u32)> {
    if bytes.len() < 33
        || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || bytes[8..12] != [0, 0, 0, 13]
        || &bytes[12..16] != b"IHDR"
    {
        return Err("invalid_image");
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().map_err(|_| "invalid_image")?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().map_err(|_| "invalid_image")?);
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || u64::from(width) * u64::from(height) > 8_000_000
    {
        return Err("invalid_image");
    }
    Ok((width, height))
}
fn save(folder: &Path, bytes: &[u8]) -> Outcome<PathBuf> {
    fs::create_dir_all(folder).map_err(|_| "unavailable")?;
    let meta = fs::symlink_metadata(folder).map_err(|_| "unavailable")?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("unavailable");
    }
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).map_err(|_| "unavailable")?;
    cleanup(folder, SystemTime::now())?;
    let path = folder.join(format!(
        "image-{}.png",
        hex::encode(crate::face_presence::random16())
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|_| "unavailable")?;
    if file.write_all(bytes).is_err() {
        let _ = fs::remove_file(&path);
        return Err("unavailable");
    }
    Ok(path)
}
/// Only our random-name PNGs, never other surfaces or user-created files.
fn cleanup(folder: &Path, now: SystemTime) -> Outcome<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).map_err(|_| "unavailable")? {
        let entry = entry.map_err(|_| "unavailable")?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let id = name
            .strip_prefix("image-")
            .and_then(|s| s.strip_suffix(".png"));
        if !id.is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path()).map_err(|_| "unavailable")?;
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().map_err(|_| "unavailable")?;
        if now.duration_since(modified).unwrap_or_default() >= RETENTION {
            fs::remove_file(entry.path()).map_err(|_| "unavailable")?;
        } else {
            files.push((modified, entry.path()));
        }
    }
    files.sort();
    let remove = files.len().saturating_sub(MAX_FILES - 1);
    for (_, path) in files.into_iter().take(remove) {
        fs::remove_file(path).map_err(|_| "unavailable")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
