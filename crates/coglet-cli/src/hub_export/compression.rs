//! Local transport wrapper only; the inner archive and its digests are unchanged.
use crate::backup::open_regular;
use anyhow::{Result, ensure};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

// Fixed operator-independent ceilings: never trust limits supplied by a manifest.
// Plain archives retain their existing behavior. Compressed input/output are each
// capped at 8 GiB, and zstd's history allocation at 64 MiB (window log 26).
pub(super) const MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const ZSTD_MAGIC: &[u8] = &[0x28, 0xb5, 0x2f, 0xfd];

type Decoder = zstd::stream::read::Decoder<'static, BufReader<File>>;
pub(super) enum Input {
    Plain(BufReader<File>),
    Compressed { decoder: Decoder, remaining: u64 },
}

impl Input {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let file = open_regular(path)?;
        let bytes = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        if reader.fill_buf()?.starts_with(ZSTD_MAGIC) {
            ensure!(
                bytes <= MAX_BYTES,
                "compressed archive input limit exceeded"
            );
            let mut decoder = Decoder::with_buffer(reader)?.single_frame();
            decoder.window_log_max(26)?;
            Ok(Self::Compressed {
                decoder,
                remaining: MAX_BYTES,
            })
        } else {
            Ok(Self::Plain(reader))
        }
    }

    pub(super) fn check_declared_bytes(&self, mut sizes: impl Iterator<Item = u64>) -> Result<()> {
        if matches!(self, Self::Compressed { .. }) {
            let total = sizes.try_fold(0u64, |sum, size| sum.checked_add(size));
            ensure!(
                total.is_some_and(|n| n <= MAX_BYTES),
                "compressed archive output limit exceeded"
            );
        }
        Ok(())
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match self {
            Self::Plain(reader) => reader.read(buf),
            Self::Compressed { decoder, remaining } => {
                // Probe EOF at the ceiling, rather than turning an over-limit
                // decoded stream into an apparently successful short stream.
                let mut probe = [0u8; 1];
                let n = if *remaining == 0 {
                    let n = decoder.read(&mut probe)?;
                    if n != 0 {
                        return Err(io::Error::other("compressed archive output limit exceeded"));
                    }
                    n
                } else {
                    let len = (buf.len() as u64).min(*remaining) as usize;
                    decoder.read(&mut buf[..len])?
                };
                *remaining -= n as u64;
                if n == 0 && !decoder.get_mut().fill_buf()?.is_empty() {
                    return Err(io::Error::other(
                        "trailing data or frame after zstd archive",
                    ));
                }
                Ok(n)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn compressed(bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&zstd::stream::encode_all(bytes, 3).unwrap())
            .unwrap();
        file
    }

    #[test]
    fn compressed_limits_are_not_manifest_controlled() {
        let file = compressed(b"abcd");
        let mut input = Input::open(file.path()).unwrap();
        assert!(
            input
                .check_declared_bytes([MAX_BYTES + 1].into_iter())
                .is_err()
        );
        assert!(
            input
                .check_declared_bytes([u64::MAX, 1].into_iter())
                .is_err()
        );
        if let Input::Compressed { remaining, .. } = &mut input {
            *remaining = 3;
        }
        let mut out = Vec::new();
        assert!(
            input
                .read_to_end(&mut out)
                .unwrap_err()
                .to_string()
                .contains("output limit")
        );
        assert_eq!(out, b"abc");

        let mut file = compressed(b"abc");
        file.as_file_mut().set_len(MAX_BYTES + 1).unwrap();
        assert!(
            Input::open(file.path())
                .err()
                .unwrap()
                .to_string()
                .contains("input limit")
        );
    }

    #[test]
    fn compressed_window_is_bounded() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        // Zstd frame header: no content size, window descriptor log 27 = 128 MiB.
        file.write_all(&[0x28, 0xb5, 0x2f, 0xfd, 0, 0x88, 1, 0, 0])
            .unwrap();
        let mut input = Input::open(file.path()).unwrap();
        assert!(input.read(&mut [0; 1]).is_err());
    }
}
