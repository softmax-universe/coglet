//! Closed, content-free projection for Cogora's native turn-log ingest contract.
//! Never normalize arbitrary text into a code: a private hostname can already be
//! syntactically valid. Only fixed producer identifiers cross this boundary.
use super::{Body, Value, json};

fn millis(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0).min(u32::MAX as u64)
}

fn tool(value: &Value) -> &'static str {
    match value.as_str().unwrap_or_default() {
        "search" => "search",
        "browser.snapshot" => "browser.snapshot",
        "browser.extract" => "browser.extract",
        "browser.click" => "browser.click",
        "browser.type" => "browser.type",
        "browser.scroll" => "browser.scroll",
        "browser.navigate" => "browser.navigate",
        // Other capabilities, including dynamic domain names, are never copied.
        _ => "other",
    }
}

pub(super) fn summary(body: &Body) -> Value {
    let f = &body.fields;
    let ms = millis(f.get("ms").unwrap_or(&Value::Null));
    let prep = body
        .steps
        .iter()
        .find(|s| s["step"] == "preparation_wait")
        .map(|s| millis(&s["at_ms"]))
        .unwrap_or(0)
        .min(ms);
    let route = match f.get("route").and_then(Value::as_str) {
        Some("computer") => "computer",
        Some("chat") => "chat",
        Some(_) => "domain",
        None => "unknown",
    };
    let outcome = match f.get("outcome").and_then(Value::as_str) {
        Some("done" | "ok") => "ok",
        Some("cancelled" | "interrupted" | "stale" | "not_finished") => "cancelled",
        Some("timed_out" | "timeout") => "timeout",
        _ => "error",
    };
    let cogent = match f.get("cogent").and_then(Value::as_str) {
        Some("caught_up") => "caught_up",
        Some("late") => "late",
        Some(_) => "unavailable",
        None => "default",
    };
    let steps: Vec<_> = body.steps.iter()
        .filter(|s| s.get("tool").is_some() || s["step"] == "chrome_failed")
        .take(64)
        .map(|s| {
            // Errors are classified, never scrubbed/copied from error prose or
            // even from a caller-provided, syntactically valid `code` field.
            let failed = s.get("error").is_some_and(|v| !v.is_null())
                || s.get("result").and_then(|v| v.get("error")).is_some_and(|v| !v.is_null())
                || matches!(s["step"].as_str(), Some("tool_failed" | "chrome_failed"));
            json!({"tool": tool(&s["tool"]), "error": if failed { Some("tool_error") } else { None },
                "ms": millis(&s["took_ms"])})
        }).collect();
    // This native router knows its own version, not an extension's version.
    json!({"type": "turn_log", "route": route, "outcome": outcome,
        "ms": ms, "prep_ms": prep, "cogent": cogent, "steps": steps,
        "app_version": env!("CARGO_PKG_VERSION")})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_presence::turn_log::{Logs, SWITCH};
    use std::{
        fs,
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };

    #[test]
    fn projection_is_closed_and_never_turns_content_into_codes() {
        let mut body = Body::default();
        body.fields = json!({"ms": 90, "route": "private.example", "cogent": "private.example",
            "outcome": "done", "text": "private.example", "reply": "secret"})
        .as_object()
        .unwrap()
        .clone();
        body.steps
            .push(json!({"step":"preparation_wait", "at_ms": 1000}));
        for _ in 0..100 {
            body.steps
                .push(json!({"tool":"private.example", "args":{"secret":"secret"},
                "result":{"error":{"code":"private.example"}}, "took_ms": u64::MAX}));
        }
        let out = summary(&body);
        assert_eq!(out["prep_ms"], 90);
        assert_eq!(out["steps"].as_array().unwrap().len(), 64);
        assert_eq!(
            out["steps"][0],
            json!({"tool":"other", "error":"tool_error", "ms":u32::MAX})
        );
        assert_eq!(out["route"], "domain");
        assert_eq!(out["cogent"], "unavailable");
        assert_eq!(out["outcome"], "ok");
        assert!(!out.to_string().contains("private"));
        assert!(!out.to_string().contains("secret"));
        assert_eq!(out.as_object().unwrap().len(), 8);
        for step in out["steps"].as_array().unwrap() {
            assert_eq!(step.as_object().unwrap().len(), 3);
        }
    }

    #[test]
    fn fixed_codes_timings_and_outcomes() {
        for (raw, mapped) in [
            ("done", "ok"),
            ("failed", "error"),
            ("timed_out", "timeout"),
            ("cancelled", "cancelled"),
            ("not_finished", "cancelled"),
            ("unknown", "error"),
        ] {
            let mut body = Body::default();
            body.fields =
                json!({"ms":u64::MAX,"outcome":raw,"route":"computer","cogent":"caught_up"})
                    .as_object()
                    .unwrap()
                    .clone();
            body.steps.push(json!({"tool":"search","took_ms":30}));
            let out = summary(&body);
            assert_eq!(out["outcome"], mapped);
            assert_eq!(out["ms"], u32::MAX);
            assert_eq!(out["prep_ms"], 0);
            assert_eq!(
                out["steps"][0],
                json!({"tool":"search","error":null,"ms":30})
            );
        }
        for raw in [
            "HTTPS://example/path",
            "/Users/name",
            "Error prose!",
            "",
            "Ä",
            &"x".repeat(65),
        ] {
            assert_eq!(tool(&json!(raw)), "other");
        }
    }

    #[test]
    fn offline_streaming_does_not_delay_turns_or_local_files() {
        use crate::app_presence::cogent::{Cogent, Settings};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::write(root.path().join(SWITCH), dir.to_str().unwrap()).unwrap();
        let cogent = Arc::new(Cogent::new(Settings {
            cloudflared: "/missing/cloudflared".into(),
            url: "http://127.0.0.1:9".into(),
            stream_turn_logs: true,
        }));
        let logs = Logs::start(root.path().to_owned(), Some(cogent)).unwrap();
        let began = Instant::now();
        for _ in 0..8 {
            drop(logs.begin("synthetic"));
        }
        assert!(began.elapsed() < Duration::from_secs(1));
        logs.finish(Duration::from_secs(3));
        assert_eq!(super::super::tests::lines(&dir).len(), 8);
    }

    #[test]
    fn held_upload_queue_cannot_hold_local_writer() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::write(root.path().join(SWITCH), dir.to_str().unwrap()).unwrap();
        let path = root.path().to_owned();
        let (send, _held) = mpsc::sync_channel(1);
        let logs = Logs::with(move |body| {
            if let Some(body) = body {
                let summary = summary(&body);
                super::super::write(&path, body);
                let _ = send.try_send(summary);
            }
        })
        .unwrap();
        for _ in 0..8 {
            drop(logs.begin("synthetic"));
        }
        logs.finish(Duration::from_secs(3));
        assert_eq!(super::super::tests::lines(&dir).len(), 8);
    }
}
