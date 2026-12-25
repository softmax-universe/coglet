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

    pub fn text(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for secret in self.0.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            out = out.replace(secret, MARK);
        }
        // Bearer strings we never leased (for example echoed by a server).
        let mut from = 0;
        while let Some(found) = out[from..].to_ascii_lowercase().find("bearer ") {
            let start = from + found + 7;
            let len = out[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-._~+/=".contains(c)))
                .unwrap_or(out.len() - start);
            if len >= 8 {
                out.replace_range(start..start + len, MARK);
            }
            from = start;
        }
        out
    }

    pub fn json(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.text(s)),
            Value::Array(a) => a.iter().map(|v| self.json(v)).collect(),
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, v)| (self.text(k), self.json(v)))
                    .collect(),
            ),
            // A numeric secret must not survive as a JSON number.
            Value::Number(n) if self.text(&n.to_string()) != n.to_string() => MARK.into(),
            other => other.clone(),
        }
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
}
