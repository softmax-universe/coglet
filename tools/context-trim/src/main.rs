use context_trim::{MAX_FILE_BYTES, expand, render};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Opening a FIFO must not wait for a writer before descriptor validation.
        // The descriptor check below also closes path-metadata/open races.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|e| format!("open input: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("input must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read input: {e}"))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err("file byte limit exceeded".into());
    }
    Ok(bytes)
}
struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn publish(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // No replace/rename fallback: hard-link publication is atomic and refuses
    // existing destinations, including input aliases and dangling symlinks.
    for attempt in 0..64 {
        let temp = parent.join(format!(
            ".context-trim-{}-{attempt}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        return Err("private publication currently requires Unix file permissions".into());
        let mut file = match options.open(&temp) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("create private output: {e}")),
        };
        let _cleanup = Temporary(temp.clone());
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("write private output: {e}"))?;
        fs::hard_link(&temp, path).map_err(|e| format!("publish new output: {e}"))?;
        return Ok(());
    }
    Err("temporary output name budget exhausted".into())
}
fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let command = args
        .next()
        .ok_or("usage: context-trim render|expand --input PATH --output NEW_PATH --scope SCOPE")?;
    let mut input = None;
    let mut output = None;
    let mut scope = None;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or("missing option value")?;
        match flag.to_str() {
            Some("--input") if input.is_none() => input = Some(PathBuf::from(value)),
            Some("--output") if output.is_none() => output = Some(PathBuf::from(value)),
            Some("--scope") if scope.is_none() => {
                scope = Some(value.into_string().map_err(|_| "scope is not UTF-8")?)
            }
            _ => return Err("unknown or repeated option".into()),
        }
    }
    let input = input.ok_or("missing --input")?;
    let output = output.ok_or("missing --output")?;
    let scope = scope.ok_or("missing --scope")?;
    let bytes = read_bounded(&input)?;
    let (result, report) = match command.to_str() {
        Some("render") => {
            let (result, report) = render(&bytes, &scope)?;
            (result, Some(report))
        }
        Some("expand") => (expand(&bytes, &scope)?, None),
        _ => return Err("command must be render or expand".into()),
    };
    publish(&output, &result)?;
    if let Some(report) = report {
        eprintln!(
            "input_bytes={} candidate_bytes={} output_bytes={} saved_bytes={} (includes reference/instruction/framing overhead; not tokens)",
            report.input_bytes,
            report.candidate_bytes,
            report.output_bytes,
            report.saved_bytes()
        );
    } else {
        eprintln!("expanded_bytes={}", result.len());
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("context-trim: {error}");
        std::process::exit(1);
    }
}
