//! Git v2.43.0 strict-fsck acceptance of a recognized .gitmodules blob.
//! Linux signed-char memory reader, not a general-purpose config parser.
//! No includes, I/O, dependencies, unsafe code, or mutation of the input.
//! Syntax errors terminate parsing successfully; emitted security errors fail.
//! O(input length) time and space, including repeated long section names:
//! section callback scope is precomputed once per header, not once per key.

fn cstr(s: &[u8]) -> &[u8] {
    &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]
}
// Git's sane_ctype classifies only HT, LF, CR and SP as whitespace;
// unlike libc/Rust ASCII whitespace, vertical tab and form feed are opaque.
fn space(c: i16) -> bool {
    matches!(c, 9 | 10 | 13 | 32)
}
fn alpha(c: i16) -> bool {
    matches!(c, 65..=90 | 97..=122)
}
fn keychar(c: i16) -> bool {
    alpha(c) || matches!(c, 48..=57 | 45)
}
fn sep(c: u8) -> bool {
    c == b'/' || c == b'\\'
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    eof: bool,
    total: usize,
}
impl Reader<'_> {
    fn raw(&mut self) -> i16 {
        if self.pos == self.bytes.len() {
            return -1;
        }
        let c = self.bytes[self.pos];
        self.pos += 1;
        i16::from(c as i8)
    }
    fn next(&mut self) -> i16 {
        let mut c = self.raw();
        if c == 13 {
            c = self.raw();
            if c != 10 {
                if c != -1 {
                    self.pos -= 1;
                }
                c = 13;
            }
        }
        if c != -1 {
            self.total += 1;
            if self.total > i32::MAX as usize {
                self.eof = true;
                return 0;
            }
        }
        if c == -1 {
            self.eof = true;
            c = 10;
        }
        c
    }
    fn header(&mut self) -> Option<Vec<u8>> {
        let mut name = Vec::new();
        loop {
            let c = self.next();
            if self.eof {
                return None;
            }
            if c == 93 {
                return if name.is_empty() { None } else { Some(name) };
            }
            if space(c) {
                let mut d = c;
                loop {
                    if d == 10 {
                        return None;
                    }
                    d = self.next();
                    if !space(d) {
                        break;
                    }
                }
                if d != 34 {
                    return None;
                }
                name.push(b'.');
                loop {
                    let mut d = self.next();
                    if d == 10 {
                        return None;
                    }
                    if d == 34 {
                        break;
                    }
                    if d == 92 {
                        d = self.next();
                        if d == 10 {
                            return None;
                        }
                    }
                    name.push(d as u8);
                }
                if self.next() != 93 {
                    return None;
                }
                return Some(name);
            }
            if !keychar(c) && c != 46 {
                return None;
            }
            name.push((c as u8).to_ascii_lowercase());
        }
    }
    fn value(&mut self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let (mut quote, mut comment, mut spaces) = (false, false, 0usize);
        loop {
            let mut c = self.next();
            if c == 10 {
                return if quote { None } else { Some(out) };
            }
            if comment {
                continue;
            }
            if space(c) && !quote {
                if !out.is_empty() {
                    spaces += 1;
                }
                continue;
            }
            if !quote && matches!(c, 35 | 59) {
                comment = true;
                continue;
            }
            out.resize(out.len() + spaces, b' ');
            spaces = 0;
            if c == 92 {
                c = self.next();
                c = match c {
                    10 => continue,
                    116 => 9,
                    98 => 8,
                    110 => 10,
                    92 | 34 => c,
                    _ => return None,
                };
                out.push(c as u8);
                continue;
            }
            if c == 34 {
                quote = !quote;
                continue;
            }
            out.push(c as u8);
        }
    }
}

#[derive(Default)]
struct Scope {
    active: bool,
    bad_name: bool,
    fixed_key: Option<Vec<u8>>,
}
impl Scope {
    fn header(mut name: Vec<u8>) -> Self {
        // The parser retains NUL bytes, but parse_config_key uses C strings.
        name.push(b'.');
        let s = cstr(&name);
        if !s.starts_with(b"submodule.") {
            return Self::default();
        }
        let dot = s.iter().rposition(|&c| c == b'.').unwrap();
        if dot == 9 {
            return Self::default();
        }
        let sub = &s[10..dot];
        let bad_name = sub.is_empty() || sub.split(|&c| sep(c)).any(|p| p == b"..");
        Self {
            active: true,
            bad_name,
            fixed_key: if s.len() != name.len() {
                Some(s[dot + 1..].to_vec())
            } else {
                None
            },
        }
    }
    fn callback(&self, key: &[u8], value: Option<&[u8]>) -> bool {
        if !self.active {
            return true;
        }
        if self.bad_name {
            return false;
        }
        let key = self.fixed_key.as_deref().unwrap_or(key);
        let Some(v) = value else {
            return true;
        };
        let v = cstr(v);
        match key {
            b"url" => url_ok(v),
            b"path" => !v.starts_with(b"-"),
            b"update" => !v.starts_with(b"!"),
            _ => true,
        }
    }
}
fn dot_slash(s: &[u8]) -> usize {
    if s.len() >= 3 && s[0] == b'.' && s[1] == b'.' && sep(s[2]) {
        3
    } else if s.len() >= 2 && s[0] == b'.' && sep(s[1]) {
        2
    } else {
        0
    }
}
fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}
// url_decode_mem leaves everything BEFORE the first colon unchanged, and
// decodes positive %HH only. Avoid allocation: only LF detection is needed.
fn decoded_lf(s: &[u8]) -> bool {
    let start = s
        .iter()
        .position(|&c| c == b':')
        .filter(|&i| i > 0)
        .unwrap_or(0);
    if s[..start].contains(&b'\n') {
        return true;
    }
    let mut i = start;
    while i < s.len() {
        if s[i] == b'\n' {
            return true;
        }
        if s[i] == b'%'
            && i + 2 < s.len()
            && let (Some(a), Some(b)) = (hex(s[i + 1]), hex(s[i + 2]))
        {
            let v = a * 16 + b;
            if v > 0 {
                if v == 10 {
                    return true;
                }
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    false
}
fn credential_ok(s: &[u8]) -> bool {
    let Some(proto) = s.windows(3).position(|w| w == b"://") else {
        return false;
    };
    if proto == 0 || s[..proto].contains(&b'\n') {
        return false;
    }
    let rest = &s[proto + 3..];
    let slash = rest
        .iter()
        .position(|&c| matches!(c, b'/' | b'?' | b'#'))
        .unwrap_or(rest.len());
    let at = rest.iter().position(|&c| c == b'@');
    let colon = rest.iter().position(|&c| c == b':');
    let mut host = 0;
    if let Some(at) = at.filter(|&at| at < slash) {
        if let Some(colon) = colon.filter(|&colon| colon < at) {
            if decoded_lf(&rest[..colon]) || decoded_lf(&rest[colon + 1..at]) {
                return false;
            }
        } else if decoded_lf(&rest[..at]) {
            return false;
        }
        host = at + 1;
    }
    // Positive-only percent decoding cannot turn a nonempty host empty.
    if host == slash || decoded_lf(&rest[host..slash]) {
        return false;
    }
    let mut path = slash;
    while path < rest.len() && rest[path] == b'/' {
        path += 1;
    }
    !decoded_lf(&rest[path..])
}
fn url_ok(s: &[u8]) -> bool {
    if s.starts_with(b"-") {
        return false;
    }
    if dot_slash(s) != 0 || s.starts_with(b"git://") {
        if decoded_lf(s) {
            return false;
        }
        let (mut pos, mut parents) = (0, false);
        loop {
            let n = dot_slash(&s[pos..]);
            if n == 0 {
                break;
            }
            parents |= n == 3;
            pos += n;
        }
        return !(parents && matches!(s.get(pos), Some(b':' | b'/')));
    }
    for scheme in [b"http".as_slice(), b"https", b"ftp", b"ftps"] {
        if let Some(rest) = s.strip_prefix(scheme) {
            if let Some(curl) = rest.strip_prefix(b"::") {
                return credential_ok(curl);
            }
            if rest.starts_with(b"://") {
                return credential_ok(s);
            }
        }
    }
    true
}

/// Whether Git 2.43's default strict fsck accepts these .gitmodules blob bytes.
/// Caller is responsible for metadata-name recognition and blob object type.
/// Parse warnings are intentionally accepted, not surfaced as security errors.
pub(super) fn check(bytes: &[u8]) -> bool {
    let mut r = Reader {
        bytes,
        pos: 0,
        eof: false,
        total: 0,
    };
    let mut scope = Scope::default();
    let mut comment = false;
    let mut key = Vec::new();
    loop {
        let c = r.next();
        if c == 10 {
            if r.eof {
                return true;
            }
            comment = false;
            continue;
        }
        if comment || space(c) {
            continue;
        }
        if matches!(c, 35 | 59) {
            comment = true;
            continue;
        }
        if c == 91 {
            let Some(h) = r.header() else {
                return true;
            };
            scope = Scope::header(h);
            continue;
        }
        if !alpha(c) {
            return true;
        }
        key.clear();
        key.push((c as u8).to_ascii_lowercase());
        let mut c;
        loop {
            c = r.next();
            if r.eof || !keychar(c) {
                break;
            }
            key.push((c as u8).to_ascii_lowercase());
        }
        while matches!(c, 32 | 9) {
            c = r.next();
        }
        let value = if c == 10 {
            None
        } else {
            if c != 61 {
                return true;
            }
            let Some(v) = r.value() else {
                return true;
            };
            Some(v)
        };
        if !scope.callback(&key, value.as_deref()) {
            return false;
        }
    }
}
