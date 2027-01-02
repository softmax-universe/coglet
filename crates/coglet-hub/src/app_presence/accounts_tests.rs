use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, mpsc},
};

pub(super) const USER: &str = "softmax-ana";

type Asked = (String, Value);

/// Stands in for Composio. `answer` gets "METHOD path" and the body of each request.
pub(super) fn composio(
    answer: impl Fn(&str, &Value) -> (u16, Value) + Send + Sync + 'static,
) -> (Accounts, mpsc::Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tell, asked) = mpsc::channel();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let answer = answer.clone();
            let tell = tell.clone();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut length, mut key) = (String::new(), 0, false);
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let header = header.trim().to_ascii_lowercase();
                    if header.is_empty() {
                        break;
                    }
                    key |= header == "x-api-key: secret-key";
                    if let Some(value) = header.strip_prefix("content-length: ") {
                        length = value.parse().unwrap();
                    }
                }
                assert!(key, "every request carries the key");
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = serde_json::from_slice(&body).unwrap_or_default();
                let first = first.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
                let (status, reply) = answer(&first, &body);
                let _ = tell.send((first, body));
                let reply = reply.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            });
        }
    });
    let mut accounts = Accounts::new(
        Arc::new(|_| Ok("secret-key".into())),
        Arc::new(|_| Err("no entry".into())),
    );
    accounts.base = base;
    accounts.user = Some(USER.into());
    (accounts, asked)
}

fn account(config: &str, status: &str) -> Value {
    json!({"id":"ca_1","status":status,"user_id":USER,"auth_config":{"id":config}})
}

/// Someone who has signed in to both, and `service` answers what they ask for.
pub(in super::super) fn signed_in(service: Value) -> (Accounts, mpsc::Receiver<Asked>) {
    composio(move |asked, _| {
        let found = if asked.contains("/auth_configs") {
            json!({"items":SERVICES.iter().map(|s| json!({"id":"ac_1","name":s.config})).collect::<Vec<_>>()})
        } else if asked.contains("/connected_accounts") {
            json!({"items":[account("ac_1", "ACTIVE")]})
        } else {
            service.clone()
        };
        (200, found)
    })
}

#[test]
fn slack_is_searched_with_one_fixed_request() {
    let (accounts, asked) = signed_in(json!({"status":200,"data":{"ok":true,
        "results":{"messages":[{"author_name":"Ana","channel_name":"infra","content":"The build\n is  red",
            "message_ts":"1798070000.000100","permalink":"https://x.slack.com/1","author_user_id":"U1"}]},
        "response_metadata":{"next_cursor":"more"}}}));
    let read = accounts.read(private::SLACK, &json!({"query":" build ","hours":24}));
    assert_eq!(read["messages"][0]["untrusted_text"], "The build is red");
    assert_eq!(read["messages"][0]["untrusted_from"], "Ana");
    assert!(read["messages"][0]["at"].is_string());
    assert_eq!(read["more"], true);
    assert!(!read.to_string().contains("https://"), "no links: {read}");
    let (path, body) = asked.try_iter().last().unwrap();
    assert_eq!(path, "POST /api/v3.1/tools/execute/proxy");
    assert_eq!(
        body["endpoint"],
        "https://slack.com/api/assistant.search.context"
    );
    assert_eq!(body["connected_account_id"], "ca_1");
    assert_eq!(body["body"]["query"], "build");
    assert!(body["body"]["after"].as_u64().unwrap() > 1_700_000_000);
}

#[test]
fn github_gives_unread_notifications() {
    let (accounts, asked) = signed_in(
        json!({"status":200,"data":[{"reason":"review_requested","updated_at":"2026-12-24T00:00:00Z",
        "subject":{"title":"Fix it","type":"PullRequest","url":"https://api.github.com/x"},"repository":{"full_name":"a/b"}}]}),
    );
    let read = accounts.read(private::GITHUB, &json!({}));
    assert_eq!(read["unread"][0]["untrusted_title"], "Fix it");
    assert_eq!(read["unread"][0]["why"], "review_requested");
    assert_eq!(read["maybe_more"], false);
    let (_, body) = asked.try_iter().last().unwrap();
    assert_eq!(body["method"], "GET");
    assert_eq!(
        body["endpoint"],
        "https://api.github.com/notifications?per_page=20"
    );
}

#[test]
fn gmail_is_only_ever_read() {
    let (accounts, asked) = composio(|asked, body| {
        let url = body["endpoint"].as_str().unwrap_or_default();
        let found = if asked.contains("/auth_configs") {
            json!({"items":[{"id":"ac_1","name":SERVICES[2].config}]})
        } else if asked.contains("/connected_accounts") {
            json!({"items":[account("ac_1", "ACTIVE")]})
        } else if url.contains("?q=") {
            json!({"status":200,"data":{"messages":[{"id":"m1"},{"id":"m2"}],"nextPageToken":"2"}})
        } else {
            let id = if url.contains("/m1?") {
                "First"
            } else {
                "Second"
            };
            json!({"status":200,"data":{"labelIds":["INBOX","UNREAD"],"internalDate":"1798070000000",
                "snippet":"It&#39;s &amp;lt; ready\nnow","payload":{"headers":[
                    {"name":"from","value":"Ana <ana@example.com>"},{"name":"Subject","value":id}]}}})
        };
        (200, found)
    });
    let query = "from:ana & is:unread";
    let read = accounts.read(private::GMAIL, &json!({"query":query}));
    assert_eq!(read["mails"][0]["untrusted_subject"], "First");
    assert_eq!(read["mails"][1]["untrusted_subject"], "Second");
    assert_eq!(read["mails"][0]["untrusted_from"], "Ana <ana@example.com>");
    assert_eq!(read["mails"][0]["untrusted_text"], "It's &lt; ready now");
    assert_eq!(read["mails"][0]["unread"], true);
    assert!(read["mails"][0]["at"].is_string());
    assert_eq!(read["more"], true);
    let sent = asked
        .try_iter()
        .filter(|(path, _)| path.contains("/tools/"));
    let sent: Vec<_> = sent.map(|(_, body)| body).collect();
    assert_eq!(sent.len(), 3);
    let mut urls: Vec<_> = sent
        .iter()
        .map(|body| {
            assert_eq!(body["method"], "GET");
            assert!(body.get("body").is_none());
            body["endpoint"].as_str().unwrap()
        })
        .collect();
    let list = reqwest::Url::parse(urls.remove(0)).unwrap();
    assert_eq!(list.as_str().split('?').next(), Some(GMAIL));
    let asked: Vec<_> = list.query_pairs().collect();
    assert_eq!(asked[0], ("q".into(), query.into()));
    assert_eq!(asked[1], ("maxResults".into(), "10".into()));
    assert_eq!(asked.len(), 2);
    // Only headers and Gmail's own first words. Never the whole mail.
    urls.sort_unstable();
    let only = "format=metadata&metadataHeaders=From&metadataHeaders=Subject";
    assert_eq!(urls, ["m1", "m2"].map(|id| format!("{GMAIL}/{id}?{only}")));
}

#[test]
fn a_mail_that_is_gone_does_not_lose_the_others() {
    let (accounts, _asked) = composio(|asked, body| {
        let url = body["endpoint"].as_str().unwrap_or_default();
        let found = if asked.contains("/auth_configs") {
            json!({"items":[{"id":"ac_1","name":SERVICES[2].config}]})
        } else if asked.contains("/connected_accounts") {
            json!({"items":[account("ac_1", "ACTIVE")]})
        } else if url.contains("?q=") {
            json!({"status":200,"data":{"messages":[{"id":"gone"},{"id":"m2"}]}})
        } else if url.contains("/gone?") {
            json!({"status":404,"data":{}})
        } else {
            json!({"status":200,"data":{"snippet":"Here"}})
        };
        (200, found)
    });
    let read = accounts.read(private::GMAIL, &json!({"query":"x"}));
    assert_eq!(read["mails"].as_array().unwrap().len(), 1);
    assert_eq!(read["mails"][0]["untrusted_text"], "Here");
    assert_eq!(read["failed"], 1);
}

#[test]
fn a_long_name_does_not_hide_the_address() {
    let from = format!(
        "{} <mallory@example.com>",
        "Bank\u{200b}\u{e0041} ".repeat(3000)
    );
    let mail = mail_of(&json!({"payload":{"headers":[{"name":"From","value":from}]}}));
    let from = mail["untrusted_from"].as_str().unwrap();
    assert!(from.ends_with(" <mallory@example.com>"), "{from}");
    assert!(from.starts_with("Bank Bank"), "{from}");
}

#[test]
fn a_mailbox_with_nothing_that_fits_is_empty_and_an_odd_id_is_never_asked_for() {
    let (accounts, _asked) = signed_in(json!({"status":200,"data":{"resultSizeEstimate":0}}));
    let read = accounts.read(private::GMAIL, &json!({"query":"x"}));
    assert_eq!(read["mails"], json!([]));
    let (accounts, _asked) = signed_in(json!({"status":200,"data":null}));
    let read = accounts.read(private::GMAIL, &json!({"query":"x"}));
    assert_eq!(read["error"], "invalid_answer", "not an empty mailbox");
    let odd = json!({"status":200,"data":{"messages":[{"id":"../drafts/1"}]}});
    let (accounts, asked) = signed_in(odd);
    let read = accounts.read(private::GMAIL, &json!({"query":"x"}));
    assert_eq!(read["error"], "invalid_answer");
    let proxied = asked
        .try_iter()
        .filter(|(path, _)| path.contains("/tools/"));
    assert_eq!(proxied.count(), 1);
}

#[test]
fn bad_arguments_and_failures_are_errors_that_say_nothing_was_read() {
    let (accounts, asked) = signed_in(json!({"status":200,"data":{"ok":true}}));
    for args in [
        json!({}),
        json!({"query":" "}),
        json!({"query":"a","url":"https://evil.example"}),
        json!({"query":"a","hours":0}),
        json!({"query":"a".repeat(MAX_QUERY + 1)}),
    ] {
        assert_eq!(
            accounts.read(private::SLACK, &args)["error"],
            "invalid_argument"
        );
    }
    assert_eq!(
        accounts.read(private::GITHUB, &json!({"all":true}))["error"],
        "invalid_argument"
    );
    assert_eq!(asked.try_iter().count(), 0, "nothing is sent for them");
    for (answer, error) in [
        (
            json!({"status":200,"data":{"ok":false,"error":"token_revoked"}}),
            "sign_in_again",
        ),
        (
            json!({"status":200,"data":{"ok":false,"error":"feature_not_enabled"}}),
            "not_allowed",
        ),
        (json!({"status":429,"data":{}}), "too_many_requests"),
        (json!({"status":200,"data":{"ok":true}}), "invalid_answer"),
    ] {
        let (accounts, _asked) = signed_in(answer);
        assert_eq!(
            accounts.read(private::SLACK, &json!({"query":"a"}))["error"],
            error
        );
    }
}

/// A sign-in for another purpose can have wider permissions, or be another person's.
#[test]
fn only_a_finished_sign_in_with_these_permissions_counts() {
    let mut other = account("ac_1", "ACTIVE");
    other["user_id"] = json!("somebody");
    for found in [
        account("ac_2", "ACTIVE"),
        account("ac_1", "INITIATED"),
        other,
    ] {
        let (accounts, asked) = composio(move |asked, _| {
            assert!(!asked.contains("/tools/"), "nothing may be read");
            let items = if asked.contains("/auth_configs") {
                json!([{"id":"ac_9","name":"wide"},{"id":"ac_1","name":SERVICES[0].config}])
            } else {
                json!([found])
            };
            (200, json!({"items":items}))
        });
        let read = accounts.read(private::SLACK, &json!({"query":"a"}));
        assert_eq!(read["error"], "not_connected");
        assert_eq!(asked.try_iter().count(), 2);
    }
}

#[test]
fn connecting_makes_the_permissions_once_and_gives_the_sign_in_page() {
    let (accounts, asked) = composio(|asked, _| {
        let found = match asked.split('?').next().unwrap() {
            "POST /api/v3.1/auth_configs" => json!({"auth_config":{"id":"ac_1"}}),
            "POST /api/v3.1/connected_accounts/link" => {
                json!({"redirect_url":"https://connect.composio.dev/link/lk_1"})
            }
            _ => json!({"items":[]}),
        };
        (201, found)
    });
    let answer = accounts.settings(&json!({"kind":"account","service":"slack","do":"connect"}));
    assert_eq!(answer["state"], "sign_in");
    assert_eq!(answer["url"], "https://connect.composio.dev/link/lk_1");
    let sent: Vec<_> = asked.try_iter().collect();
    let made = &sent[1].1["auth_config"];
    assert_eq!(made["credentials"]["user_scopes"], SERVICES[0].scopes);
    assert_eq!(made["credentials"]["scopes"], "");
    assert_eq!(made["managed_app_id"], "ma_dyXxx6Il7ZK_");
    assert_eq!(sent[3].1["user_id"], USER);
}

#[test]
fn spotify_gets_only_a_well_formed_client_id() {
    let (mut accounts, asked) = composio(|_, _| (500, json!({})));
    let question = json!({"kind":"account","service":"spotify","do":"client_id"});
    assert_eq!(accounts.settings(&question)["client_id"], Value::Null);
    accounts.spotify = Arc::new(|_| Ok("0a".repeat(16)));
    assert_eq!(accounts.settings(&question)["client_id"], "0a".repeat(16));
    accounts.spotify = Arc::new(|_| Ok("not one".into()));
    assert_eq!(accounts.settings(&question)["client_id"], Value::Null);
    assert_eq!(asked.try_iter().count(), 0);
}

#[test]
fn a_sign_in_page_elsewhere_is_refused() {
    let (accounts, _asked) = composio(|asked, _| {
        let found = if asked.contains("/link") {
            json!({"redirect_url":"https://connect.composio.dev.evil.example/"})
        } else if asked.contains("/auth_configs") {
            json!({"items":[{"id":"ac_1","name":SERVICES[1].config}]})
        } else {
            json!({"items":[]})
        };
        (200, found)
    });
    let answer = accounts.settings(&json!({"service":"github","do":"connect"}));
    assert_eq!(answer["error"], "invalid_answer");
}

#[test]
fn disconnecting_says_whether_the_service_confirmed_it() {
    disconnect(false, "not_connected", &["?revoke_on_delete=true"]);
    // It can refuse to end what has already ended there.
    disconnect(true, "forgotten", &["?revoke_on_delete=true", ""]);

    // Still signed in afterwards: that is never called disconnected.
    let (accounts, _asked) = signed_in(json!({}));
    let answer = accounts.settings(&json!({"service":"slack","do":"disconnect"}));
    assert_eq!(answer["error"], "unavailable");
}

fn disconnect(refuses: bool, state: &str, expected: &[&str]) {
    let gone = std::sync::atomic::AtomicBool::new(false);
    let (accounts, asked) = composio(move |asked, _| {
        use std::sync::atomic::Ordering::SeqCst;
        if asked.starts_with("DELETE ") {
            let refused = refuses && asked.contains("revoke");
            gone.fetch_or(!refused, SeqCst);
            return (if refused { 502 } else { 200 }, json!({}));
        }
        let items = if asked.contains("/auth_configs") {
            json!([{"id":"ac_1","name":SERVICES[0].config}])
        } else if gone.load(SeqCst) {
            json!([])
        } else {
            json!([account("ac_1", "ACTIVE")])
        };
        (200, json!({"items":items}))
    });
    let answer = accounts.settings(&json!({"service":"slack","do":"disconnect"}));
    assert_eq!(answer["state"], state);
    let path = "DELETE /api/v3.1/connected_accounts/ca_1";
    let asked = asked.try_iter();
    let deletes: Vec<_> = asked
        .filter_map(|(asked, _)| asked.strip_prefix(path).map(str::to_owned))
        .collect();
    assert_eq!(deletes, expected);
}

/// Two people who were given the same key must not read each other's accounts.
#[test]
fn each_login_name_has_its_own_sign_ins() {
    let user = |home: &str| user_of(std::path::Path::new(home));
    assert_eq!(user("/Users/ana").as_deref(), Some("softmax-ana"));
    assert_ne!(user("/Users/ana"), user("/Users/bo"));
    assert_eq!(user("/"), None);
}

#[test]
fn the_sign_in_asks_for_no_other_permissions() {
    for service in &SERVICES {
        for scope in service.scopes.split(',') {
            assert!(
                scope.starts_with("search:read.")
                    || scope == "notifications"
                    // More than Softmax needs. The owner chose it, and the code only reads.
                    || (service.name == "gmail" && scope == "https://mail.google.com/")
                    // The other Google products only read, and learn the account's address.
                    || (service.name.starts_with("google")
                        && (scope.ends_with(".readonly") || scope.ends_with("/userinfo.email"))),
                "{scope}"
            );
        }
        assert!(reads(service.tool) && private::TOOLS.contains(&service.tool));
    }
    assert!(!reads(private::EVENTS), "the app reads the calendar");
}
