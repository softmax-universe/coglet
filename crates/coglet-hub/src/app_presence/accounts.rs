//! Reads the person's accounts at other services, once they have signed in to them.
//!
//! Composio keeps each sign-in, and the hub holds only the key of the person's own project
//! there. Every request to a service is one of the few written here, and all of them only
//! read, also where the sign-in would allow more. The model picks the words to search for and
//! never an address, a method or an account.
use crate::face_presence::SecretResolver;
use coglet_llm::computer::{browser::clip, local_stamp, private};
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[path = "accounts_gmail.rs"]
mod gmail;
#[path = "accounts_google.rs"]
mod google;

const COMPOSIO: &str = "https://backend.composio.dev";
/// The page where the person signs in.
const SIGN_IN: &str = "https://connect.composio.dev/";
const REQUEST: Duration = Duration::from_secs(12);
/// A read takes the key and at most four rounds of requests: which permissions, which sign-in,
/// the list and what is on it. After that the planner needs time to answer.
pub(super) const LONGEST: Duration = Duration::from_secs(58 + 40);
const MAX_REPLY: u64 = 2 * 1024 * 1024;
const MAX_ITEMS: usize = 20;
const MAX_QUERY: usize = 500;
/// Gmail takes one more request for each mail.
const MAX_MAILS: usize = 10;
const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me/messages";

struct Service {
    name: &'static str,
    tool: &'static str,
    /// Names the permissions below at Composio. Change it whenever they change, so that a
    /// sign-in with other permissions is never used.
    config: &'static str,
    /// Composio has more than one app at some services.
    app: Option<&'static str>,
    scopes: &'static str,
    /// Slack keeps what the app may do as the person apart from what it may do as itself.
    scopes_field: &'static str,
}
const SERVICES: [Service; 10] = [
    Service {
        name: "slack",
        tool: private::SLACK,
        config: "softmax-slack-search-1",
        // The one that Slack has approved.
        app: Some("ma_dyXxx6Il7ZK_"),
        scopes: "search:read.public,search:read.private,search:read.im,search:read.mpim",
        scopes_field: "user_scopes",
    },
    Service {
        name: "github",
        tool: private::GITHUB,
        config: "softmax-github-notifications-1",
        app: None,
        // `repo` would also let Softmax write, and GitHub has no smaller one for private
        // repositories. Notifications name them without it.
        scopes: "notifications",
        scopes_field: "scopes",
    },
    Service {
        name: "gmail",
        tool: private::GMAIL,
        config: "softmax-gmail-full-1",
        app: None,
        // Full access to the mailbox. Composio's own Google app has no smaller one, and the
        // owner chose it over making a Google app for reading only.
        scopes: "https://mail.google.com/",
        scopes_field: "scopes",
    },
    google::service(
        "googlecalendar",
        private::CALENDAR,
        "softmax-googlecalendar-read-1",
        "https://www.googleapis.com/auth/calendar.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
    google::service(
        "googledrive",
        private::DRIVE,
        "softmax-googledrive-read-1",
        "https://www.googleapis.com/auth/drive.metadata.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
    google::service(
        "googledocs",
        private::DOCS,
        "softmax-googledocs-read-1",
        "https://www.googleapis.com/auth/documents.readonly,https://www.googleapis.com/auth/drive.metadata.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
    google::service(
        "googlesheets",
        private::SHEETS,
        "softmax-googlesheets-read-1",
        "https://www.googleapis.com/auth/spreadsheets.readonly,https://www.googleapis.com/auth/drive.metadata.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
    google::service(
        "googleslides",
        private::SLIDES,
        "softmax-googleslides-read-1",
        "https://www.googleapis.com/auth/presentations.readonly,https://www.googleapis.com/auth/drive.metadata.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
    google::service(
        "googlecontacts",
        private::CONTACTS,
        "softmax-googlecontacts-read-1",
        "https://www.googleapis.com/auth/contacts.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
    google::service(
        "googletasks",
        private::TASKS,
        "softmax-googletasks-read-1",
        "https://www.googleapis.com/auth/tasks.readonly,https://www.googleapis.com/auth/userinfo.email",
    ),
];

/// How long a read with this tool can take.
pub(super) fn longest(tool: &str) -> Duration {
    match tool {
        private::DOCS | private::SHEETS | private::SLIDES => google::LONGEST_FILE,
        _ => LONGEST,
    }
}

/// Whether the hub answers this tool itself.
pub(super) fn reads(tool: &str) -> bool {
    SERVICES.iter().any(|s| s.tool == tool)
}

fn is_client_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

type Outcome<T> = Result<T, &'static str>;

pub(super) struct Accounts {
    base: String,
    key: SecretResolver,
    spotify: SecretResolver,
    /// Whose sign-ins these are, within the Composio project. It has the login name on this Mac, so
    /// that another person who is given the same key does not find these accounts signed in. That is
    /// no lock: whoever has the key can reach every sign-in in the project.
    user: Option<String>,
    client: Mutex<Option<reqwest::blocking::Client>>,
    gmail: Mutex<gmail::Memory>,
    /// The other Google products, each with its own sign-ins, choice and switch.
    google: [Mutex<gmail::Memory>; google::PRODUCTS],
}

impl Accounts {
    pub fn new(key: SecretResolver, spotify: SecretResolver) -> Self {
        Self {
            base: COMPOSIO.into(),
            key,
            spotify,
            user: std::env::home_dir().and_then(|home| user_of(&home)),
            client: Mutex::default(),
            gmail: Mutex::default(),
            google: Default::default(),
        }
    }

    fn user(&self) -> Outcome<&str> {
        self.user.as_deref().ok_or("unavailable")
    }

    /// Answers Settings: `status`, `connect` or `disconnect`. Blocks.
    pub fn settings(&self, asked: &Value) -> Value {
        // The Mac signs in to Spotify itself. It needs only the client ID from here.
        if asked["service"] == "spotify" {
            let id = (self.spotify)("spotify").ok().filter(|id| is_client_id(id));
            return json!({"kind":"account","service":"spotify","client_id":id});
        }
        let service = SERVICES.iter().find(|s| asked["service"] == s.name);
        let Some(service) = service else {
            return json!({"kind":"account","error":"unknown_service"});
        };
        let answer = match asked["do"].as_str() {
            _ if is_google(service) => self.google_settings(service, asked),
            Some("status") => self.status(service),
            Some("connect") => self.connect(service),
            Some("disconnect") => self.disconnect(service),
            _ => Err("unknown_request"),
        };
        let mut answer = answer.unwrap_or_else(|error| json!({"error": error}));
        answer["kind"] = json!("account");
        answer["service"] = json!(service.name);
        if self.product(service).is_some() {
            answer["enabled"] = json!(self.enabled(service));
        }
        answer
    }

    /// Runs one of the tools that `reads` names. Errors are data for the model. Blocks.
    pub fn read(&self, tool: &str, args: &Value) -> Value {
        let result = match tool {
            private::SLACK => self.slack(args, SystemTime::now()),
            private::GITHUB => self.github(args),
            private::GMAIL => self.gmail(args),
            _ => self.google(tool, args),
        };
        result.unwrap_or_else(|error| match note(error) {
            Some(note) => json!({"error": error, "note": note}),
            None => json!({"error": error}),
        })
    }

    fn status(&self, service: &Service) -> Outcome<Value> {
        let state = match self.signed_in(service)? {
            Some(_) => "connected",
            None => "not_connected",
        };
        Ok(json!({"state": state}))
    }

    /// Gives the page to sign in on. The app opens it, because the person pressed the button.
    fn connect(&self, service: &Service) -> Outcome<Value> {
        let config = match self.config(service)? {
            Some(id) => id,
            None => self.create_config(service)?,
        };
        if !self.accounts(&config, true)?.is_empty() {
            return Ok(json!({"state": "connected"}));
        }
        self.link(&config)
    }

    /// A new sign-in under these permissions, beside any there already are.
    fn link(&self, config: &str) -> Outcome<Value> {
        let link = self.call(
            "POST",
            "/connected_accounts/link",
            &[],
            Some(&json!({"auth_config_id": config, "user_id": self.user()?})),
        )?;
        let url = link["redirect_url"].as_str().unwrap_or_default();
        if !url.starts_with(SIGN_IN) || url.len() > 2048 {
            return Err("invalid_answer");
        }
        Ok(json!({"state": "sign_in", "url": url}))
    }

    /// Ends the sign-in at the service too, if the service lets Composio do that.
    fn disconnect(&self, service: &Service) -> Outcome<Value> {
        if let Some(config) = self.config(service)? {
            let mut accounts = self.accounts(&config, true)?;
            let mut ended = true;
            let unfinished = self.accounts(&config, false)?;
            accounts.extend(unfinished.into_iter().filter(|a| a["status"] != "ACTIVE"));
            for account in &accounts {
                ended &= self.end(account)?;
            }
            if !self.accounts(&config, true)?.is_empty() {
                return Err("unavailable");
            }
            if !ended {
                return Ok(json!({"state": "forgotten"}));
            }
        }
        Ok(json!({"state": "not_connected"}))
    }

    /// Ends one sign-in, and says whether the service confirmed it.
    fn end(&self, account: &Value) -> Outcome<bool> {
        let path = format!("/connected_accounts/{}", id_of(account)?);
        let revoke = [("revoke_on_delete", "true")];
        // A service can refuse to end a sign-in that has already ended there. Composio
        // still has to forget it, or the person could never sign in again.
        if self.call("DELETE", &path, &revoke, None).is_err() {
            let _ = self.call("DELETE", &path, &[], None);
            return Ok(account["status"] != "ACTIVE");
        }
        Ok(true)
    }

    fn signed_in(&self, service: &Service) -> Outcome<Option<String>> {
        let Some(config) = self.config(service)? else {
            return Ok(None);
        };
        let active = self.accounts(&config, true)?;
        if is_google(service) {
            return self.chosen(service, &config, active);
        }
        active.first().map(id_of).transpose()
    }

    /// The set of permissions at Composio that has this service's name.
    fn config(&self, service: &Service) -> Outcome<Option<String>> {
        let query = [
            ("toolkit_slug", service.name),
            ("search", service.config),
            ("limit", "50"),
        ];
        let found = self.call("GET", "/auth_configs", &query, None)?;
        let found = found["items"].as_array().ok_or("invalid_answer")?;
        let mut same = found.iter().filter(|c| c["name"] == service.config);
        same.next().map(id_of).transpose()
    }

    fn create_config(&self, service: &Service) -> Outcome<String> {
        // Nothing for the app itself, unless it is what the service grants the person.
        let mut credentials = json!({"scopes": ""});
        credentials[service.scopes_field] = json!(service.scopes);
        let mut config = json!({"type": "use_composio_managed_auth", "name": service.config,
            "credentials": credentials});
        if let Some(app) = service.app {
            config["managed_app_id"] = json!(app);
        }
        let body = json!({"toolkit": {"slug": service.name}, "auth_config": config});
        let made = self.call("POST", "/auth_configs", &[], Some(&body))?;
        id_of(&made["auth_config"])
    }

    /// This person's sign-ins with these permissions: the ones that work, or any.
    fn accounts(&self, config: &str, active: bool) -> Outcome<Vec<Value>> {
        let user = self.user()?;
        let mut query = vec![
            ("auth_config_ids", config),
            ("user_ids", user),
            ("limit", "50"),
        ];
        if active {
            query.push(("statuses", "ACTIVE"));
        }
        let mut accounts = Vec::new();
        let mut cursors = Vec::new();
        // Absence is meaningful only after every page. Bound the work, but never
        // return a partial list as if it proved a saved connection was removed.
        for _ in 0..20 {
            let mut page_query = query.clone();
            if let Some(cursor) = cursors.last() {
                page_query.push(("cursor", String::as_str(cursor)));
            }
            let page = self.call("GET", "/connected_accounts", &page_query, None)?;
            let found = page["items"].as_array().ok_or("invalid_answer")?;
            // Asked for above, and checked on every page: another sign-in may
            // belong to someone else or have wider permissions.
            accounts.extend(
                found
                    .iter()
                    .filter(|a| {
                        a["auth_config"]["id"] == config
                            && a["user_id"] == user
                            && (!active || a["status"] == "ACTIVE")
                    })
                    .cloned(),
            );
            let cursor = match page.get("next_cursor") {
                None | Some(Value::Null) => return Ok(accounts),
                Some(Value::String(cursor)) if cursor.is_empty() => return Ok(accounts),
                Some(Value::String(cursor)) => cursor,
                _ => return Err("invalid_answer"),
            };
            if cursors.contains(cursor) {
                return Err("invalid_answer");
            }
            cursors.push(cursor.clone());
        }
        Err("unavailable")
    }

    fn slack(&self, args: &Value, now: SystemTime) -> Outcome<Value> {
        let fields = args.as_object().ok_or("invalid_argument")?;
        if fields.keys().any(|k| k != "query" && k != "hours") {
            return Err("invalid_argument");
        }
        let query = query_of(args)?;
        let mut body = json!({"query": query, "limit": MAX_ITEMS,
            "content_types": ["messages"],
            "channel_types": ["public_channel", "private_channel", "mpim", "im"]});
        if let Some(hours) = args.get("hours") {
            let hours = hours.as_u64().filter(|h| (1..=8760).contains(h));
            let hours = hours.ok_or("invalid_argument")?;
            let since = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            body["after"] = json!(since.saturating_sub(hours * 3600));
            body["sort"] = json!("timestamp");
        }
        let url = "https://slack.com/api/assistant.search.context";
        let answer = self.fetch(private::SLACK, "POST", url, Some(body))?;
        if answer["ok"] != true {
            return Err(match answer["error"].as_str().unwrap_or_default() {
                "token_revoked" | "token_expired" | "invalid_auth" | "account_inactive"
                | "not_authed" | "missing_scope" => "sign_in_again",
                "ratelimited" | "rate_limited" => "too_many_requests",
                "feature_not_enabled" | "restricted_action" | "access_denied" => "not_allowed",
                _ => "unavailable",
            });
        }
        let found = answer["results"]["messages"].as_array();
        let messages: Vec<Value> = found.ok_or("invalid_answer")?.iter().take(MAX_ITEMS).map(|m| {
            json!({"untrusted_from": line(text(&m["author_name"]), 100), "untrusted_channel": line(text(&m["channel_name"]), 100),
                "untrusted_text": line(text(&m["content"]), 800), "at": slack_time(&m["message_ts"])})
        }).collect();
        let more = answer["response_metadata"]["next_cursor"]
            .as_str()
            .is_some_and(|c| !c.is_empty());
        Ok(json!({"messages": messages, "more": more}))
    }

    fn github(&self, args: &Value) -> Outcome<Value> {
        if !args.as_object().is_some_and(serde_json::Map::is_empty) {
            return Err("invalid_argument");
        }
        let url = "https://api.github.com/notifications?per_page=20";
        let answer = self.fetch(private::GITHUB, "GET", url, None)?;
        let found = answer.as_array().ok_or("invalid_answer")?;
        let unread: Vec<Value> = found.iter().take(MAX_ITEMS).map(|n| {
            json!({"untrusted_title": line(text(&n["subject"]["title"]), 300), "repository": line(text(&n["repository"]["full_name"]), 150),
                "about": line(text(&n["subject"]["type"]), 40), "why": line(text(&n["reason"]), 40), "at_utc": line(text(&n["updated_at"]), 40)})
        }).collect();
        let more = unread.len() == MAX_ITEMS;
        Ok(json!({"unread": unread, "maybe_more": more}))
    }

    /// Who wrote, the subject and the first words of each mail. Not whole mails or attachments.
    fn gmail(&self, args: &Value) -> Outcome<Value> {
        let fields = args.as_object().ok_or("invalid_argument")?;
        if fields.keys().any(|k| k != "query") {
            return Err("invalid_argument");
        }
        let query = query_of(args)?;
        let most = MAX_MAILS.to_string();
        let list = reqwest::Url::parse_with_params(GMAIL, [("q", query), ("maxResults", &most)])
            .map_err(|_| "unavailable")?;
        let account = self.account(private::GMAIL)?;
        let list = self.proxy(&account, "GET", list.as_str(), None)?;
        let found = match list["messages"].as_array() {
            Some(found) => found.as_slice(),
            // Gmail leaves the list out when nothing fits.
            None if list["resultSizeEstimate"].is_u64() => &[],
            None => return Err("invalid_answer"),
        };
        let read: Vec<Outcome<Value>> = std::thread::scope(|scope| {
            let read = |mail| {
                let id = id_of(mail)?;
                let url = format!(
                    "{GMAIL}/{id}?format=metadata&metadataHeaders=From&metadataHeaders=Subject"
                );
                self.proxy(&account, "GET", &url, None)
            };
            let reads: Vec<_> = found
                .iter()
                .take(MAX_MAILS)
                .map(|mail| scope.spawn(move || read(mail)))
                .collect();
            reads
                .into_iter()
                .map(|read| Ok(mail_of(&read.join().map_err(|_| "unavailable")??)))
                .collect()
        });
        // One can be gone since the list was made. Without any of them it is a failure.
        let asked = read.len();
        let failure = read.iter().find_map(|r| r.as_ref().err().copied());
        let mails: Vec<Value> = read.into_iter().flatten().collect();
        if let (true, Some(error)) = (mails.is_empty(), failure) {
            return Err(error);
        }
        let more = list["nextPageToken"].is_string();
        Ok(json!({"mails": mails, "more": more, "failed": asked - mails.len()}))
    }

    /// The person's sign-in for this tool.
    fn account(&self, tool: &str) -> Outcome<String> {
        let service = SERVICES.iter().find(|s| s.tool == tool);
        self.signed_in(service.ok_or("unknown_tool")?)?
            .ok_or("not_connected")
    }

    fn fetch(&self, tool: &str, method: &str, url: &str, body: Option<Value>) -> Outcome<Value> {
        self.proxy(&self.account(tool)?, method, url, body)
    }

    /// One request to a service as the person.
    fn proxy(&self, account: &str, method: &str, url: &str, body: Option<Value>) -> Outcome<Value> {
        let mut asked = json!({"endpoint": url, "method": method,
            "connected_account_id": account, "user_id": self.user()?});
        if let Some(body) = body {
            asked["body"] = body;
        }
        let mut answer = self.call("POST", "/tools/execute/proxy", &[], Some(&asked))?;
        match answer["status"].as_u64() {
            Some(200) => Ok(answer["data"].take()),
            Some(401) => Err("sign_in_again"),
            Some(403) => Err("not_allowed"),
            Some(429) => Err("too_many_requests"),
            _ => Err("unavailable"),
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Outcome<Value> {
        let key = (self.key)("composio").map_err(|_| "no_key")?;
        let mut url = reqwest::Url::parse(&format!("{}/api/v3.1{path}", self.base))
            .map_err(|_| "unavailable")?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let method = method.parse().map_err(|_| "unavailable")?;
        let mut request = self.client()?.request(method, url).header("x-api-key", key);
        if let Some(body) = body {
            request = request.json(body);
        }
        let answer = request.send().map_err(|_| "unavailable")?;
        match answer.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err("no_key"),
            429 => return Err("too_many_requests"),
            _ => return Err("unavailable"),
        }
        let mut bytes = Vec::new();
        let read = answer.take(MAX_REPLY + 1).read_to_end(&mut bytes);
        if read.map_err(|_| "unavailable")? as u64 > MAX_REPLY {
            return Err("invalid_answer");
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| "invalid_answer")
    }

    fn client(&self) -> Outcome<reqwest::blocking::Client> {
        let mut client = self.client.lock().map_err(|_| "unavailable")?;
        if client.is_none() {
            let made = coglet_common::http::direct_client_builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(REQUEST)
                .build();
            *client = Some(made.map_err(|_| "unavailable")?);
        }
        client.clone().ok_or("unavailable")
    }
}

fn user_of(home: &std::path::Path) -> Option<String> {
    let name = home.file_name()?.to_str()?;
    (name.len() <= 64).then(|| format!("softmax-{name}"))
}

/// Google's services can have several accounts, and the person chooses which one is read.
fn is_google(service: &Service) -> bool {
    service.name == "gmail" || service.name.starts_with("google")
}

/// Goes into a path, so only the letters that Composio's ids have.
fn id_of(value: &Value) -> Outcome<String> {
    let id = value["id"].as_str().unwrap_or_default();
    let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    if id.is_empty() || id.len() > 64 || !id.bytes().all(valid) {
        return Err("invalid_answer");
    }
    Ok(id.into())
}

fn query_of(args: &Value) -> Outcome<&str> {
    let query = args["query"].as_str().map(str::trim);
    query
        .filter(|q| !q.is_empty() && q.chars().count() <= MAX_QUERY)
        .ok_or("invalid_argument")
}

fn mail_of(mail: &Value) -> Value {
    let headers = mail["payload"]["headers"].as_array();
    let header = |name: &str| {
        let found = headers.into_iter().flatten().find(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        found.map_or("", |h| text(&h["value"]))
    };
    // A sender chooses the name, so a long one must not push out the address.
    let from = match header("From").rsplit_once('<') {
        Some((name, address)) => format!("{} <{}", line(name, 100).trim(), line(address, 200)),
        None => line(header("From"), 200),
    };
    // Gmail writes these first words as HTML.
    let mut first = text(&mail["snippet"]).to_owned();
    for (code, letter) in [
        ("&#39;", "'"),
        ("&quot;", "\""),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        first = first.replace(code, letter);
    }
    let labels = mail["labelIds"].as_array();
    let unread = labels.is_some_and(|l| l.iter().any(|label| label == "UNREAD"));
    let at = mail["internalDate"].as_str().and_then(|ms| ms.parse().ok());
    let at = at.and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms)));
    json!({"untrusted_from": from, "untrusted_subject": line(header("Subject"), 300),
        "untrusted_text": line(&first, 400), "at": at.and_then(local_stamp), "unread": unread})
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Words that somebody else wrote: short, and on one line.
fn line(text: &str, most: usize) -> String {
    let text = text.replace(is_invisible, "");
    let words: Vec<_> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    clip(&words.join(" "), most).to_owned()
}

/// Shows nothing, but takes up room, turns the text around or hides words in it. Without the two
/// joiners, which some scripts and emoji need.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// Slack writes a time as seconds since 1970, with more digits after a point.
fn slack_time(ts: &Value) -> Option<String> {
    let seconds = ts.as_str()?.split('.').next()?.parse().ok()?;
    local_stamp(UNIX_EPOCH.checked_add(Duration::from_secs(seconds))?)
}

fn note(error: &str) -> Option<&'static str> {
    Some(match error {
        "not_connected" => {
            "Nothing was read. The person has not signed in to this account. They can, in Softmax Settings, under Plugins."
        }
        "sign_in_again" => {
            "Nothing was read. The sign-in has ended. The person can sign in to it again, or disconnect and connect it, in Softmax Settings, under Plugins."
        }
        "not_allowed" => {
            "Nothing was read. The service does not allow this for the person's account or workspace."
        }
        "no_key" => "Nothing was read. Softmax has no access to Composio on this Mac.",
        "too_many_requests" => "Nothing was read. Try again in a minute.",
        "invalid_argument" => "Nothing was read. The arguments do not fit the tool.",
        "switched_off" => {
            "Nothing was read. Reading this is off on this Mac. The person can switch it on, or off and on again, in Softmax Settings, under Plugins, Google."
        }
        _ => return None,
    })
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
pub(super) mod tests;
