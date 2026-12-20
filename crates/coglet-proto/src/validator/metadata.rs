//! Read-only historical protected-name checks. Existing tree policy excludes
//! separators/ADS, trailing dots/spaces, and literal metadata names. HFS matching
//! and NTFS short-name matching are independent over the ORIGINAL component;
//! normalizing one before the other would widen historical rejection.
use super::{Result, invalid};

pub(super) struct Kind {
    pub(super) git: bool,
    pub(super) modules: bool,
    pub(super) attributes: bool,
}

pub(super) fn classify(name: &str) -> Kind {
    let hfs = |needle: &[u8]| {
        name.chars()
            .filter(|c| {
                !matches!(*c as u32,
                0x200c..=0x200f | 0x202a..=0x202e | 0x206a..=0x206f | 0xfeff)
            })
            .map(|c| c.to_ascii_lowercase() as u32)
            .eq(needle.iter().map(|b| u32::from(*b)))
    };
    Kind {
        // NTFS .git spellings are already refused by tree::entries.
        git: hfs(b".git"),
        modules: hfs(b".gitmodules") || ntfs(name.as_bytes(), b"gitmod", b"gi7eba"),
        attributes: hfs(b".gitattributes") || ntfs(name.as_bytes(), b"gitatt", b"gi7d29"),
    }
}

fn ntfs(name: &[u8], ordinary: &[u8], fallback: &[u8]) -> bool {
    // Existing path policy excludes all recognized suffixes (spaces/dots/ADS).
    if name.len() != 8 {
        return false;
    }
    if name[..6].eq_ignore_ascii_case(ordinary) && name[6] == b'~' && matches!(name[7], b'1'..=b'4')
    {
        return true;
    }
    // A ZERO-length prefix is intentional: ~1234567 aliases both metadata
    // kinds. Do not use a mutually exclusive enum or assume six prefix bytes.
    let Some(tilde) = name.iter().position(|b| *b == b'~') else {
        return false;
    };
    tilde <= 6
        && name[..tilde].eq_ignore_ascii_case(&fallback[..tilde])
        && matches!(name[tilde + 1], b'1'..=b'9')
        && name[tilde + 2..].iter().all(u8::is_ascii_digit)
}

pub(super) fn attributes(bytes: &[u8]) -> Result<()> {
    // fsck does NOT interpret attributes or execute filters; only these bounds.
    // It scans a C string: NUL terminates scanning, not validation of total size.
    if bytes.len() > 100 * 1024 * 1024 {
        return Err(invalid("strict fsck"));
    }
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    if bytes[..end]
        .split(|b| *b == b'\n')
        .any(|line| line.len() >= 2048)
    {
        return Err(invalid("strict fsck"));
    }
    Ok(())
}
