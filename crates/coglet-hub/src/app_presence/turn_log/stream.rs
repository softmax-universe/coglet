//! What of a turn may leave this Mac: Cogora's closed `turn_log` record. Every text in it is
//! one of the fixed codes below. A shape check is not enough, because a site's name or a
//! file's name can look like a code.
use super::{Body, Value, json};

/// Tools reported by name. Any other is `other`.
const TOOLS: &[&str] = &[
    "apps.launch",
    "apps.quit",
    "applescript.create_note",
    "applescript.finder_selection",
    "applescript.search_notes",
    "applescript.unread_mail",
    "browser.add_bookmark",
    "browser.add_script",
    "browser.aloud",
    "browser.arrange_tabs",
    "browser.attach_file",
    "browser.batch",
    "browser.bookmarks",
    "browser.close",
    "browser.commit",
    "browser.continue_tab",
    "browser.cookies",
    "browser.delete_cookies",
    "browser.downloads",
    "browser.edit",
    "browser.extract",
    "browser.history",
    "browser.keep",
    "browser.kept",
    "browser.list_tabs",
    "browser.load_more",
    "browser.look",
    "browser.media",
    "browser.open",
    "browser.picture",
    "browser.press",
    "browser.print",
    "browser.query",
    "browser.save_text",
    "browser.snapshot",
    "browser.start_download",
    "browser.task",
    "browser.use_open_tab",
    "browser.watch",
    "browser.watches",
    "calendar.events",
    "clipboard.write",
    "context.now",
    "files.find",
    "github.notifications",
    "gmail.search",
    "googlecalendar.events",
    "googlecontacts.search",
    "googledocs.read",
    "googledrive.search",
    "googlesheets.read",
    "googleslides.read",
    "googletasks.list",
    "macos.open_file",
    "media.edit_image",
    "media.generate_audio",
    "media.generate_image",
    "media.generate_video",
    "music.control",
    "music.now_playing",
    "music.play",
    "reminders.cancel",
    "reminders.list",
    "reminders.set",
    "screen.active_window",
    "skills.read",
    "slack.search",
    "system.battery_disk",
    "system.volume",
    "web.fetch",
    "web.search",
    "web.search_images",
    "web.search_videos",
    "window.arrange",
];

/// Error codes reported by name. Any other error is `tool_error`.
const ERRORS: &[&str] = &[
    "cancelled",
    "deadline_exceeded",
    "declined",
    "invalid_argument",
    "invalid_plan",
    "not_found",
    "not_sent",
    "refused",
    "site_blocked",
    "switched_off",
    "tab_lost",
    "tool_budget_exceeded",
    "unavailable",
    "unknown_tool",
];

/// First-party domains reported by name. Any other is `domain`.
const DOMAINS: &[&str] = &[
    "computer",
    "minecraft",
    "mindustry",
    "chrome",
    "browser",
    "primer",
    "mindister",
    "athena",
    "babybear",
];

/// Cogent synchronization states reported by name. Any other string is `other`.
const SYNC: &[&str] = &[
    "caught_up",
    "denied",
    "invalid_answer",
    "late",
    "no_answer",
    "no_tool",
    "nobody",
    "paused",
    "signed_out",
    "stopped",
    "unreachable",
];

fn known(codes: &[&'static str], value: &Value, other: &'static str) -> &'static str {
    let found = codes.iter().find(|code| value.as_str() == Some(**code));
    found.copied().unwrap_or(other)
}

fn millis(value: Option<&Value>) -> u32 {
    let ms = value.and_then(Value::as_u64).unwrap_or(0);
    u32::try_from(ms).unwrap_or(u32::MAX)
}

/// One call, from the steps that stand for one. Others only tell more about these.
fn call(step: &Value) -> Option<Value> {
    let error = match step["step"].as_str()? {
        "tool" | "chrome" => {
            let error = step["result"].get("error").filter(|e| !e.is_null());
            error.map(|e| known(ERRORS, e, "tool_error"))
        }
        "tool_failed" => Some("tool_error"),
        _ => return None,
    };
    Some(
        json!({"tool": known(TOOLS, &step["tool"], "other"), "error": error,
        "ms": millis(step.get("took_ms"))}),
    )
}

pub(super) fn summary(body: &Body) -> Value {
    let field = |name: &str| body.fields.get(name).and_then(Value::as_str);
    let ms = millis(body.fields.get("ms"));
    // From when the request began until the model could be asked.
    let prepared = body.steps.iter().find(|s| s["step"] == "preparation_wait");
    let prep_ms = millis(prepared.and_then(|s| s.get("at_ms"))).min(ms);
    // Any other domain's name is the app's own, so only its kind is told.
    let route = match body.fields.get("route") {
        Some(name) if name.is_string() => known(DOMAINS, name, "domain"),
        _ => "none",
    };
    let outcome = match field("outcome") {
        Some("done") => "ok",
        Some("cancelled" | "interrupted" | "stale" | "not_finished") => "cancelled",
        Some("timed_out") => "timeout",
        _ => "error",
    };
    let cogent_sync = body
        .fields
        .get("cogent")
        .filter(|v| v.is_string())
        .map(|v| known(SYNC, v, "other"));
    let steps: Vec<_> = body.steps.iter().filter_map(call).take(64).collect();
    // Their cogent's name is theirs, and no extension's version is known here.
    let mut record = json!({"type": "turn_log", "route": route, "outcome": outcome, "ms": ms,
        "prep_ms": prep_ms, "cogent": "default", "steps": steps,
        "app_version": env!("CARGO_PKG_VERSION")});
    if let Some(sync) = cogent_sync {
        record["cogent_sync"] = json!(sync);
    }
    record
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_presence::{
        cogent::{Cogent, Settings},
        turn_log::{Logs, SWITCH},
    };
    use std::{
        fs,
        sync::Arc,
        time::{Duration, Instant},
    };

    fn body(fields: Value, steps: Vec<Value>) -> Body {
        Body {
            fields: fields.as_object().unwrap().clone(),
            steps,
            ..Body::default()
        }
    }

    #[test]
    fn nothing_but_fixed_codes_leaves() {
        let step = json!({"step": "tool", "tool": "private.example", "args": {"q": "secret"},
            "result": {"error": "private.example"}, "took_ms": u64::MAX});
        let fields = json!({"ms": 90, "route": "private.example", "cogent": "private.example",
            "outcome": "done", "text": "private.example", "reply": "secret",
            "error": "/Users/secret"});
        let mut steps = vec![json!({"step": "preparation_wait", "at_ms": 1000})];
        steps.extend(std::iter::repeat_n(step, 100));
        let out = summary(&body(fields, steps));
        let call = json!({"tool": "other", "error": "tool_error", "ms": u32::MAX});
        assert_eq!(
            out,
            json!({"type": "turn_log", "route": "domain", "outcome": "ok", "ms": 90,
                "prep_ms": 90, "cogent": "default", "cogent_sync": "other",
                "steps": vec![call; 64], "app_version": env!("CARGO_PKG_VERSION")})
        );
    }

    #[test]
    fn cogent_sync_is_closed_and_optional() {
        for (raw, sent) in [
            ("caught_up", "caught_up"),
            ("late", "late"),
            ("paused", "paused"),
            ("private.example", "other"),
            ("/Users/secret", "other"),
        ] {
            let out = summary(&body(json!({"cogent": raw}), vec![]));
            assert_eq!(out["cogent"], "default");
            assert_eq!(out["cogent_sync"], sent, "{raw}");
        }
        assert!(
            summary(&body(json!({"route": "computer"}), vec![]))
                .get("cogent_sync")
                .is_none()
        );
        assert!(
            summary(&body(json!({"cogent": 123}), vec![]))
                .get("cogent_sync")
                .is_none()
        );
    }

    #[test]
    fn calls_are_counted_once_and_outcomes_are_closed() {
        let steps = vec![
            json!({"step": "model", "text": "prose"}),
            json!({"step": "tool_refused", "tool": "web.search", "reason": "prose"}),
            json!({"step": "tool", "tool": "web.search", "took_ms": 30,
                "result": {"error": "refused"}}),
            json!({"step": "chrome", "tool": "browser.open", "result": {}}),
            json!({"step": "tool_failed", "tool": "apps.launch", "error": "prose"}),
        ];
        let out = summary(&body(json!({"route": "computer"}), steps));
        assert_eq!(
            out["steps"],
            json!([{"tool": "web.search", "error": "refused", "ms": 30},
                {"tool": "browser.open", "error": null, "ms": 0},
                {"tool": "apps.launch", "error": "tool_error", "ms": 0}])
        );
        assert_eq!(
            (&out["route"], &out["prep_ms"]),
            (&json!("computer"), &json!(0))
        );
        for (raw, sent) in [
            ("done", "ok"),
            ("failed", "error"),
            ("no_route", "error"),
            ("timed_out", "timeout"),
            ("cancelled", "cancelled"),
            ("not_finished", "cancelled"),
        ] {
            let out = summary(&body(json!({"outcome": raw}), vec![]));
            assert_eq!(out["outcome"], sent, "{raw}");
        }
        for code in TOOLS.iter().chain(ERRORS).chain(DOMAINS).chain(SYNC) {
            assert!(
                (1..=64).contains(&code.len())
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b"_.".contains(&b)),
                "{code}"
            );
        }
    }

    #[test]
    fn a_domains_steps_are_kept_and_leave_only_as_fixed_codes() {
        let root = tempfile::tempdir().unwrap();
        let logs = Logs::start(root.path().to_owned(), None).unwrap();
        let log = logs.begin("synthetic");
        log.set("route", json!("minecraft"));
        for frame in [
            json!({"tool": "web.search", "error": "invalid_plan", "took_ms": 30}),
            json!({"tool": "mine_block2", "error": "no_path", "args": {"at": "home"}}),
            json!({"tool": "apps.launch", "error": null, "step": "preparation_wait", "at_ms": 7}),
            // Dropped: not short codes and a number.
            json!({}),
            json!({"tool": ""}),
            json!({"tool": "a".repeat(65)}),
            json!({"tool": "/Users/secret"}),
            json!({"tool": 1}),
            json!({"tool": "plan", "error": "could not find it"}),
            json!({"tool": "plan", "error": {"message": "secret"}}),
            json!({"tool": "plan", "took_ms": -1}),
            json!({"tool": "plan", "took_ms": "30"}),
        ] {
            log.domain_step(&frame);
        }
        let body = log.0.body.lock().unwrap();
        // Nothing else of a frame is kept, and it can't pass for another kind of step.
        assert_eq!(body.steps.len(), 3);
        assert!(body.steps.iter().all(|s| s["step"] == "tool"));
        assert!(body.steps.iter().all(|s| s.get("args").is_none()));
        assert_eq!(body.steps[1]["tool"], "mine_block2");
        assert_eq!(body.steps[1]["result"], json!({"error": "no_path"}));
        assert_eq!(
            summary(&body)["steps"],
            json!([{"tool": "web.search", "error": "invalid_plan", "ms": 30},
                {"tool": "other", "error": "tool_error", "ms": 0},
                {"tool": "apps.launch", "error": null, "ms": 0}])
        );
    }

    #[test]
    fn only_first_party_domains_are_named() {
        for (raw, sent) in [
            (Some("minecraft"), "minecraft"),
            (Some("mindustry"), "mindustry"),
            (Some("computer"), "computer"),
            (Some("my-private-app"), "domain"),
            (Some("Minecraft"), "domain"),
            (None, "none"),
        ] {
            let fields = raw.map_or_else(|| json!({}), |route| json!({"route": route}));
            assert_eq!(summary(&body(fields, vec![]))["route"], sent, "{raw:?}");
        }
    }

    #[test]
    fn an_offline_cogora_delays_no_turn_and_loses_no_local_line() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        fs::write(root.path().join(SWITCH), dir.to_str().unwrap()).unwrap();
        // A tool that hangs holds up only the upload.
        let hung = root.path().join("cloudflared");
        fs::write(&hung, "#!/bin/sh\nexec sleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hung, fs::Permissions::from_mode(0o700)).unwrap();
        let cogent = Arc::new(Cogent::new(Settings {
            cloudflared: Some(hung),
            token_socket: None,
            url: "http://127.0.0.1:9".into(),
            stream_turn_logs: true,
        }));
        let logs = Logs::start(root.path().to_owned(), Some(cogent)).unwrap();
        let began = Instant::now();
        for _ in 0..40 {
            drop(logs.begin("synthetic"));
            logs.finish(Duration::from_secs(3));
        }
        assert!(began.elapsed() < Duration::from_secs(3));
        assert_eq!(super::super::tests::lines(&dir).len(), 40);
    }
}
