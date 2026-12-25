//! Remove leased secrets and bearer strings from anything about to be emitted.
use serde_json::Value;
use std::sync::Mutex;

const MARK: &str = "[redacted]";

#[derive(Default)]
pub struct Scrubber(Mutex<Vec<String>>);

impl Scrubber {
    /// Register a leased secret. Very short ones cannot be scrubbed safely.
    pub fn lease(&self, secret: &str) -> Result<(), String> {
        if secret.len() < 8 {
            return Err("secret is shorter than 8 bytes".into());
        }
        let mut secrets = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !secrets.iter().any(|s| s == secret) {
            secrets.push(secret.to_owned());
            // Longest first, so a secret containing another leaves no tail.
            secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
        Ok(())
    }

    /// Replace leased secrets only.
    pub fn leased(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for secret in self.0.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            out = out.replace(secret, MARK);
        }
        out
    }

    /// Leased secrets, and bearer strings we never leased (for example echoed
    /// by a server). One pass, whatever the input.
    pub fn text(&self, text: &str) -> String {
        let out = self.leased(text);
        let lower = out.to_ascii_lowercase();
        let (mut clean, mut copied) = (String::with_capacity(out.len()), 0);
        for (found, prefix) in lower.match_indices("bearer ") {
            let start = found + prefix.len();
            let len = out[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-._~+/=".contains(c)))
                .unwrap_or(out.len() - start);
            if len >= 8 {
                clean.push_str(&out[copied..start]);
                clean.push_str(MARK);
                copied = start + len;
            }
        }
        clean.push_str(&out[copied..]);
        clean
    }

    pub fn json(&self, value: &Value) -> Value {
        redact(value, &|s| self.text(s))
    }

    pub fn leased_json(&self, value: &Value) -> Value {
        redact(value, &|s| self.leased(s))
    }
}

fn redact(value: &Value, text: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(s) => Value::String(text(s)),
        Value::Array(a) => a.iter().map(|v| redact(v, text)).collect(),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| (text(k), redact(v, text)))
                .collect(),
        ),
        // A numeric secret must not survive as a JSON number.
        Value::Number(n) if text(&n.to_string()) != n.to_string() => MARK.into(),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scrubs_leased_values_keys_numbers_and_bearer_strings() {
        let s = Scrubber::default();
        s.lease("sk-live-12345").unwrap();
        s.lease("123456789").unwrap();
        assert!(s.lease("short").is_err());
        let out = s
            .json(&json!({"sk-live-12345": ["x sk-live-12345", 123456789, "Bearer abcdefgh.ij y"]}))
            .to_string();
        for secret in ["sk-live", "123456789", "abcdefgh"] {
            assert!(!out.contains(secret), "{out}");
        }
    }

    #[test]
    fn bearer_scan_is_linear_and_previews_keep_unleased_text() {
        let s = Scrubber::default();
        let flood = "bearer ".repeat(600_000);
        let started = std::time::Instant::now();
        assert_eq!(s.text(&flood), flood);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(
            s.text("Bearer abcdefghbearer ijklmnop"),
            "Bearer [redacted] [redacted]"
        );
        assert_eq!(s.leased("bearer account-1234"), "bearer account-1234");
    }
}
