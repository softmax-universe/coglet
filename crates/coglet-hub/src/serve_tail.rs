//! Trailing `coglet-hub serve` flags and the opt-in parent-death lifeline.
/// Optional trailing `serve` flags: `--secret-fd FD` and `--watch-stdin`, each at most once.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ServeTail {
    pub watch_stdin: bool,
    pub secret_fd: Option<i32>,
}
pub fn parse(tail: &[String]) -> Result<ServeTail, String> {
    let mut parsed = ServeTail::default();
    let mut index = 0;
    while index < tail.len() {
        match tail[index].as_str() {
            "--watch-stdin" if !parsed.watch_stdin => {
                parsed.watch_stdin = true;
                index += 1;
            }
            "--secret-fd" if parsed.secret_fd.is_none() => {
                let value = tail
                    .get(index + 1)
                    .ok_or("--secret-fd requires a descriptor")?;
                parsed.secret_fd = Some(value.parse::<i32>().map_err(|_| "invalid --secret-fd")?);
                index += 2;
            }
            _ => return Err("unknown or duplicate serve flag".into()),
        }
    }
    Ok(parsed)
}
/// Parent-death lifeline: the supervising app holds the write end of our stdin
/// pipe, so EOF means the parent exited (even via SIGKILL). Runs on a detached
/// thread so a quiet pipe never delays runtime shutdown.
pub fn watch_stdin_eof() -> tokio::sync::oneshot::Receiver<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut buffer = [0u8; 256];
        loop {
            // SAFETY: reads into a live local buffer from the inherited stdin fd.
            let n =
                unsafe { libc::read(libc::STDIN_FILENO, buffer.as_mut_ptr().cast(), buffer.len()) };
            if n > 0 {
                continue;
            }
            if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        let _ = tx.send(());
    });
    rx
}
