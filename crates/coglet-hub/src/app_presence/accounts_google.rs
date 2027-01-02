//! Reading Calendar, Drive, Docs, Sheets, Slides, Contacts and Tasks.
//!
//! Each product has its own read-only sign-in, its own accounts and its own switch, which is off
//! until the person turns it on. Every request is a `GET` written here. The model picks search
//! words and a number of days, never an address or a file.
use super::*;

pub(super) const PRODUCTS: usize = 7;
/// Which address a sign-in is for.
pub(super) const PROFILE: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const API: &str = "https://www.googleapis.com";
/// A document's text takes one round of requests more than a list does.
pub(super) const LONGEST_FILE: Duration = Duration::from_secs(70 + 40);
const MAX_TEXT: usize = 6000;

pub(super) const fn service(
    name: &'static str,
    tool: &'static str,
    config: &'static str,
    scopes: &'static str,
) -> Service {
    Service {
        name,
        tool,
        config,
        app: None,
        scopes,
        scopes_field: "scopes",
    }
}

impl Accounts {
    pub(super) fn google(&self, tool: &str, args: &Value) -> Outcome<Value> {
        let service = SERVICES.iter().find(|s| s.tool == tool);
        let service = service.ok_or("unknown_tool")?;
        // Checked here too, whatever the app offers.
        if !self.enabled(service) {
            return Err("switched_off");
        }
        let fields = args.as_object().ok_or("invalid_argument")?;
        let allowed: &[&str] = match tool {
            private::CALENDAR => &["query", "days"],
            private::TASKS => &[],
            _ => &["query"],
        };
        if fields.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err("invalid_argument");
        }
        let read = match tool {
            private::CALENDAR => self.google_calendar(args, SystemTime::now()),
            private::DRIVE => self.google_drive(args),
            private::DOCS => self.google_file(tool, args, "document"),
            private::SHEETS => self.google_file(tool, args, "spreadsheet"),
            private::SLIDES => self.google_file(tool, args, "presentation"),
            private::CONTACTS => self.google_contacts(args),
            private::TASKS => self.google_tasks(),
            _ => Err("unknown_tool"),
        }?;
        // Switched off while the request was on its way: nothing is handed over.
        if !self.enabled(service) {
            return Err("switched_off");
        }
        Ok(read)
    }

    fn get(&self, account: &str, path: &str, query: &[(&str, &str)]) -> Outcome<Value> {
        let mut url = reqwest::Url::parse(path).map_err(|_| "unavailable")?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let answer = self.proxy(account, "GET", url.as_str(), None)?;
        answer.is_object().then_some(answer).ok_or("invalid_answer")
    }

    /// The main calendar, from now on.
    fn google_calendar(&self, args: &Value, now: SystemTime) -> Outcome<Value> {
        let days = match args.get("days") {
            Some(days) => days.as_u64().filter(|d| (1..=31).contains(d)),
            None => Some(7),
        };
        let days = days.ok_or("invalid_argument")?;
        let now = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let (from, to) = (rfc3339(now), rfc3339(now + days * 86_400));
        let mut query = vec![
            ("singleEvents", "true"),
            ("orderBy", "startTime"),
            ("maxResults", "20"),
            ("timeMin", &from),
            ("timeMax", &to),
        ];
        if args.get("query").is_some() {
            query.push(("q", query_of(args)?));
        }
        let account = self.account(private::CALENDAR)?;
        let url = format!("{API}/calendar/v3/calendars/primary/events");
        let answer = self.get(&account, &url, &query)?;
        let events = items(&answer, "items")?.map(|e| {
            let when = |key: &str| {
                let at = e[key]["dateTime"].as_str().or(e[key]["date"].as_str());
                line(at.unwrap_or_default(), 40)
            };
            json!({"untrusted_title": line(text(&e["summary"]), 300), "untrusted_place": line(text(&e["location"]), 200),
                "start": when("start"), "end": when("end")})
        });
        Ok(
            json!({"events": events.collect::<Vec<_>>(), "more": answer["nextPageToken"].is_string()}),
        )
    }

    /// Files by a part of their name, of one kind or of any.
    fn google_files(&self, account: &str, words: &str, kind: Option<&str>) -> Outcome<Value> {
        let words = words.replace('\\', "\\\\").replace('\'', "\\'");
        let mut search = format!("name contains '{words}' and trashed = false");
        if let Some(kind) = kind {
            search += &format!(" and mimeType = 'application/vnd.google-apps.{kind}'");
        }
        let query = [
            ("q", search.as_str()),
            ("orderBy", "modifiedTime desc"),
            ("pageSize", "20"),
            (
                "fields",
                "nextPageToken,files(id,name,mimeType,modifiedTime)",
            ),
        ];
        self.get(account, &format!("{API}/drive/v3/files"), &query)
    }

    fn google_drive(&self, args: &Value) -> Outcome<Value> {
        let words = query_of(args)?;
        let answer = self.google_files(&self.account(private::DRIVE)?, words, None)?;
        let files = items(&answer, "files")?.map(|f| {
            json!({"untrusted_name": line(text(&f["name"]), 200), "kind": line(text(&f["mimeType"]), 100),
                "modified_utc": line(text(&f["modifiedTime"]), 40)})
        });
        Ok(json!({"files": files.collect::<Vec<_>>(), "more": answer["nextPageToken"].is_string()}))
    }

    /// The words of the file changed last among those whose name fits, and the other names.
    fn google_file(&self, tool: &str, args: &Value, kind: &str) -> Outcome<Value> {
        let words = query_of(args)?;
        let account = self.account(tool)?;
        let list = self.google_files(&account, words, Some(kind))?;
        let mut files = items(&list, "files")?;
        let Some(file) = files.next() else {
            return Ok(json!({"found": false}));
        };
        let others: Vec<String> = files.map(|f| line(text(&f["name"]), 200)).collect();
        let id = file["id"].as_str().unwrap_or_default();
        // Goes into a path.
        let safe = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if id.is_empty() || id.len() > 128 || !id.bytes().all(safe) {
            return Err("invalid_answer");
        }
        const RUNS: &str = "textElements/textRun/content";
        let (url, query) = match tool {
            private::DOCS => (
                format!("https://docs.googleapis.com/v1/documents/{id}"),
                vec![("fields", "body.content(paragraph/elements/textRun/content,table/tableRows/tableCells/content/paragraph/elements/textRun/content)".to_owned())],
            ),
            // A range without a sheet's name is on the first sheet.
            private::SHEETS => (
                format!("https://sheets.googleapis.com/v4/spreadsheets/{id}"),
                vec![
                    ("ranges", "A1:Z200".to_owned()),
                    ("fields", "sheets.data.rowData.values.formattedValue".to_owned()),
                ],
            ),
            _ => (
                format!("https://slides.googleapis.com/v1/presentations/{id}"),
                vec![("fields", format!("slides.pageElements(shape/text/{RUNS},table/tableRows/tableCells/text/{RUNS})"))],
            ),
        };
        let query: Vec<_> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let answer = self.get(&account, &url, &query)?;
        let mut read = String::new();
        match tool {
            private::SHEETS => cells_of(&answer, &mut read),
            _ => words_of(&answer, &mut read),
        }
        let short = line(&read, MAX_TEXT);
        let cut = short.len() < line(&read, usize::MAX).len();
        Ok(
            json!({"found": true, "untrusted_name": line(text(&file["name"]), 200), "untrusted_text": short,
            "cut": cut, "untrusted_other_names": others}),
        )
    }

    fn google_contacts(&self, args: &Value) -> Outcome<Value> {
        let words = query_of(args)?;
        let account = self.account(private::CONTACTS)?;
        let url = "https://people.googleapis.com/v1/people:searchContacts";
        let mask = ("readMask", "names,emailAddresses,phoneNumbers");
        // Google asks for an empty search first, which fills its cache.
        self.get(&account, url, &[("query", ""), mask])?;
        let query = [("query", words), ("pageSize", "10"), mask];
        let answer = self.get(&account, url, &query)?;
        // Google leaves the list out when nobody fits.
        let found = answer["results"].as_array();
        let people = found.into_iter().flatten().take(10).map(|r| {
            let all = |list: &str, field: &str| -> Vec<String> {
                let found = r["person"][list].as_array().into_iter().flatten();
                found.take(5).map(|v| line(text(&v[field]), 200)).collect()
            };
            json!({"untrusted_names": all("names", "displayName"), "untrusted_mails": all("emailAddresses", "value"),
                "untrusted_phones": all("phoneNumbers", "value")})
        });
        Ok(json!({"contacts": people.collect::<Vec<_>>()}))
    }

    /// The open tasks of the default list.
    fn google_tasks(&self) -> Outcome<Value> {
        let account = self.account(private::TASKS)?;
        let url = "https://tasks.googleapis.com/tasks/v1/lists/@default/tasks";
        let query = [("showCompleted", "false"), ("maxResults", "20")];
        let answer = self.get(&account, url, &query)?;
        // Google leaves the list out when it is empty.
        if answer["kind"] != "tasks#tasks" {
            return Err("invalid_answer");
        }
        let found = answer["items"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_ITEMS);
        let tasks = found.map(|t| {
            json!({"untrusted_title": line(text(&t["title"]), 300), "untrusted_notes": line(text(&t["notes"]), 300),
                "due": line(text(&t["due"]), 40)})
        });
        Ok(json!({"tasks": tasks.collect::<Vec<_>>(), "more": answer["nextPageToken"].is_string()}))
    }
}

/// A list that an answer must have, at most as long as what is handed on.
fn items<'a>(answer: &'a Value, key: &str) -> Outcome<impl Iterator<Item = &'a Value>> {
    let found = answer[key].as_array().ok_or("invalid_answer")?;
    Ok(found.iter().take(MAX_ITEMS))
}

/// Every run of text, in the order of the file.
fn words_of(value: &Value, out: &mut String) {
    match value {
        Value::Array(list) => list.iter().for_each(|v| words_of(v, out)),
        Value::Object(fields) => {
            for (key, value) in fields {
                match (key.as_str(), value.as_str()) {
                    ("content", Some(run)) => out.push_str(run),
                    _ => words_of(value, out),
                }
            }
        }
        _ => {}
    }
}

/// Every filled cell behind its address, as `C2: 4 |`. The range starts at A1 and ends in column
/// Z, and Google keeps the place of an empty cell or row before a filled one.
fn cells_of(answer: &Value, out: &mut String) {
    let rows = answer["sheets"][0]["data"][0]["rowData"].as_array();
    for (row, cells) in rows.into_iter().flatten().enumerate() {
        let cells = cells["values"].as_array().into_iter().flatten();
        for (column, cell) in ('A'..='Z').zip(cells) {
            if let Some(value) = cell["formattedValue"].as_str() {
                out.push_str(&format!("{column}{}: {value} | ", row + 1));
            }
        }
    }
}

/// Seconds since 1970 as Google takes a time, in UTC.
fn rfc3339(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // The calendar date of a day number, after Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
#[path = "accounts_google_tests.rs"]
mod tests;
