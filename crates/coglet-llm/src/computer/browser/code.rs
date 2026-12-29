//! `chrome_code`: a short script that reads or works through many parts of a page
//! or many pages in one tool call (ADR-0062). The script runs here, in a Rhai
//! engine that has no files, network, clock or modules. It runs inside the hub, so
//! it gets only the functions in `library`, which can't outgrow memory, and its
//! functions can't hold variables, which could nest without limit. Its only way out is the
//! functions that `engine` adds, and each of their calls goes to the app as the
//! same operation, with the same checks, as the tool of that name.
use super::{MAX_PAGE_BYTES, Session, clip, error_code};
use crate::Result;
use rhai::{Array, Dynamic, Engine, EvalAltResult, INT, Map, OptimizationLevel, Position};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

mod library;

pub const TOOL: &str = "chrome_code";
/// What the app must offer for this tool to be offered.
pub const NEEDS: [&str; 6] = [
    "browser.open",
    "browser.snapshot",
    "browser.query",
    "browser.extract",
    "browser.batch",
    "browser.close",
];
/// Calls that all the code of one turn may make.
pub const CALLS: usize = 80;
const MAX_SOURCE_BYTES: usize = 8_192;
/// How long code may compute without calling one of the functions.
const COMPUTE: Duration = Duration::from_secs(3);
const TICK: Duration = Duration::from_millis(50);
/// Values may nest as deep as they may be large, and each level takes stack.
const STACK_BYTES: usize = 64 * 1024 * 1024;
const DESCRIPTION: &str = r##"Run a short Rhai script that calls Chrome tools in a loop. Use it to visit several pages, or to filter, sort, join or add up what is on them. For one step, use the plain tool. Only what you print, or the last value, comes back, at most 12,000 bytes. look_first in the result names tabs that the script opened or moved: take a chrome_snapshot of one before you use refs in it.
Functions: open(url) snapshot(tab) snapshot(tab, text) query(tab, xpath) query(tab, xpath, #{columns: #{name: "xpath"}, ref: "e1", depth: 2}) extract(tab, "article"|"tables"|"links") act(tab, [steps]) close(tab) save("Lamps.csv", rows, ["name", "price"]). They work like the chrome_ tools of the same name. save takes a text, or for a .csv or .tsv a list of maps and the columns in order, and does the quoting. Use it only when the person asked for a file.
open, snapshot and act return a page: p.tab_id, p.url, p.title, p.nodes (each with ref, role, name, value). query returns q.matches (with columns: a map of your names plus ref; else tag, text, attrs, ref), q.matched, q.truncated, q.value. extract returns x.text, x.truncated. Pass the newest page or query result as tab, so that refs fit it. A failed call stops the script unless you catch it with try { } catch (e) { e.error }.
Helpers: number("$1,299.00") gives 1299.0, or () if there is none. print(x) writes lists and maps as JSON. Text: len trim replace split sub_string index_of contains starts_with ends_with to_lower to_upper. Lists: push pop shift len, and these return a new list or value: filter map find some all sort sort_by(list, |x| x.price) reverse slice(from, count) unique sum join contains. Maps: keys values contains remove.
Rhai is close to Rust and JavaScript: let x = 1; maps are #{a: 1}; lists are [1, 2]; for x in list { } (not for_each); if c { } else { }; `text ${x}`. |a| a + 1 and fn f(a) { } see only their arguments, not outer variables: use for with if when you need one. Missing map keys are (). trim() and replace() return the new text.
Example:
let out = [];
let list = open("https://shop.example/lamps");
for m in query(list, "//main//li", #{columns: #{name: ".//h2", url: ".//a/@href"}}).matches {
  let p = open(m.url);
  let price = query(p, "string(//*[contains(@class,'price')])").value;
  out.push(#{name: m.name, price: number(price)});
  close(p);
}
sort_by(out, |x| x.price)"##;

pub fn tool() -> Value {
    json!({"type":"function","function":{
        "name": TOOL,
        "description": DESCRIPTION,
        "parameters": {"type":"object","properties":{"code":{"type":"string"}},"required":["code"],"additionalProperties":false},
    }})
}

/// Why the host ended a script. The script cannot catch these.
#[derive(Clone, Copy, PartialEq)]
pub enum Stop {
    /// The person or the app stopped the turn.
    Cancelled,
    /// Too little of the turn is left.
    Time,
    Compute,
    Calls,
}
impl Stop {
    fn answer(self) -> (&'static str, &'static str) {
        match self {
            Stop::Cancelled => (
                "cancelled",
                "The person or the app stopped this. Stop working and say so.",
            ),
            Stop::Time => (
                "deadline_exceeded",
                "Too little of this turn is left. Answer with what you have.",
            ),
            Stop::Compute => (
                "resource_exhausted",
                "The code computed for too long. Look for a loop that does not end, or do less.",
            ),
            Stop::Calls => (
                "tool_budget_exceeded",
                "Code has used up its calls for this turn. Go on with what you have.",
            ),
        }
    }
}

struct Call {
    capability: &'static str,
    args: Value,
    /// The page that the script's refs come from, if it passed one.
    nav: Option<u64>,
}
enum Ask {
    Call(Call),
    Done(Finished),
}
struct Finished {
    output: String,
    truncated: bool,
    failed: Option<Failed>,
}
struct Failed {
    message: String,
    /// The code of the call that failed, if that is what ended the script.
    code: Option<String>,
}
/// The app's answer, or the error and note that the plain tool would give.
type Answer = std::result::Result<Value, (String, String)>;

/// Runs one script. `left` is what remains of `CALLS`. `Err` only repeats a
/// failure of `execute`, which ends the turn as it does for any other tool.
pub fn run(
    args: &Value,
    session: &mut Session,
    left: &mut usize,
    stop: impl Fn() -> Option<Stop>,
    mut execute: impl FnMut(&str, Value) -> Result<Value>,
) -> Result<Value> {
    run_traced(args, session, left, stop, &mut execute, |_, _| {})
}

/// As `run`, also reporting calls refused before Chrome sees them.
pub fn run_traced(
    args: &Value,
    session: &mut Session,
    left: &mut usize,
    stop: impl Fn() -> Option<Stop>,
    mut execute: impl FnMut(&str, Value) -> Result<Value>,
    mut refused: impl FnMut(&str, &str),
) -> Result<Value> {
    let source = match args["code"].as_str() {
        Some(code) if !code.trim().is_empty() && code.len() <= MAX_SOURCE_BYTES => code.to_owned(),
        _ => {
            refused(TOOL, "code must be a script of 1 to 8192 bytes");
            return Ok(
                json!({"error":"invalid_argument","note":"code must be a script of 1 to 8192 bytes."}),
            );
        }
    };
    session.used = true;
    let by_words = super::hints::by_words(&source);
    session.hints.script();
    let halt = Arc::new(AtomicBool::new(false));
    let (ask, asked) = sync_channel(0);
    let (answer, answers) = sync_channel(1);
    let worker = {
        let halt = halt.clone();
        std::thread::Builder::new()
            .name("chrome-code".into())
            .stack_size(STACK_BYTES)
            .spawn(move || script(&source, ask, answers, halt))
            .map_err(|_| "code worker unavailable")?
    };
    // Refs that the model wrote belong to the pages it had seen before this call.
    // Sibling calls in the same reply must still find those afterwards.
    let shown = session.shown.clone();
    let before = session.tabs.clone();
    let (mut stopped, mut broken, mut advice) = (None, None, None);
    let (mut made, mut since) = (0, Instant::now());
    let finished = loop {
        if stopped.is_none() && broken.is_none() {
            stopped = stop().or((since.elapsed() > COMPUTE).then_some(Stop::Compute));
        }
        if stopped.is_some() || broken.is_some() {
            halt.store(true, Ordering::Release);
        }
        let call = match asked.recv_timeout(TICK) {
            Ok(Ask::Call(call)) => call,
            Ok(Ask::Done(finished)) => break Some(finished),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break None,
        };
        if *left == 0 && stopped.is_none() {
            stopped = Some(Stop::Calls);
        }
        if stopped.is_none() && broken.is_none() {
            stopped = stop();
        }
        // An empty answer is only ever sent with `halt` set, which ends the script.
        let call_cap = call.capability;
        let mut reply = Err(Default::default());
        if stopped.is_none() && broken.is_none() {
            *left -= 1;
            match one(call, session, &mut execute, &mut made, &mut refused) {
                Ok(Err((code, _))) if code == "cancelled" => stopped = Some(Stop::Cancelled),
                Ok(done) => {
                    advice = done.as_ref().err().cloned();
                    reply = done;
                }
                Err(error) => broken = Some(error),
            }
        }
        if let Some(stop) = stopped {
            refused(call_cap, stop.answer().0);
        }
        if stopped.is_some() || broken.is_some() {
            halt.store(true, Ordering::Release);
        }
        let _ = answer.send(reply);
        since = Instant::now();
    };
    let _ = worker.join();
    session.shown = shown;
    // The model has not seen what the script did to a tab. An old ref must not act
    // on a new page, so such a tab needs a fresh look, as one that a step opened does.
    let mut moved = Vec::new();
    for (tab, nav) in &mut session.tabs {
        if before.get(tab) != Some(nav) {
            *nav = 0;
            moved.push(*tab);
        }
    }
    if let Some(error) = broken {
        return Err(error);
    }
    let finished = finished.unwrap_or(Finished {
        output: String::new(),
        truncated: false,
        failed: Some(Failed {
            message: "the code engine failed".into(),
            code: None,
        }),
    });
    let mut out = json!({"calls_made": made});
    if made > 0 || !finished.output.is_empty() {
        out["untrusted_output"] = json!(finished.output);
        out["truncated"] = json!(finished.truncated);
    }
    if !moved.is_empty() {
        out["look_first"] = json!(moved);
    }
    if let Some(stop) = stopped {
        let (code, note) = stop.answer();
        out["error"] = json!(code);
        out["note"] = json!(note);
    } else if let Some(failed) = finished.failed {
        out["error"] = json!("code_failed");
        out["untrusted_error"] = json!(clip(&failed.message, 512));
        // Only our own words may go in the note.
        let note = match (failed.code, advice) {
            (Some(code), Some((last, note))) if code == last => {
                out["failed_call"] = json!(error_code(&json!(code)));
                note
            }
            _ => String::new(),
        };
        out["note"] = json!(format!(
            "{note}{}calls_made counts the calls that already ran. Do not repeat steps that changed something.",
            if note.is_empty() { "" } else { " " }
        ));
    } else if session.hints.guessed() {
        out["note"] = json!(super::hints::MADE_UP);
    } else if by_words && made > 3 {
        out["note"] = json!(super::hints::BY_WORDS);
    }
    Ok(out)
}

/// One call from the script, through the same steps as a call from the model.
fn one(
    call: Call,
    session: &mut Session,
    execute: &mut impl FnMut(&str, Value) -> Result<Value>,
    made: &mut usize,
    refused: &mut impl FnMut(&str, &str),
) -> Result<Answer> {
    let tab = call.args["tab_id"].as_u64();
    if let Some(tab) = tab {
        if let (Some(nav), true) = (call.nav, session.tabs.contains_key(&tab)) {
            session.shown.insert(tab, nav);
        } else if let Some(nav) = session.tabs.get(&tab) {
            // A tab that this script opened.
            session.shown.entry(tab).or_insert(*nav);
        }
    }
    let mut args = match session.request(call.capability, call.args) {
        Ok(args) => args,
        Err(reason) => {
            refused(call.capability, reason);
            return Ok(Err(("invalid_argument".into(), reason.into())));
        }
    };
    // Code can take in more than a prompt can.
    match call.capability {
        "browser.snapshot" | "browser.query" => args["max_nodes"] = json!(512),
        "browser.extract" => args["max_bytes"] = json!(65_536),
        _ => {}
    }
    *made += 1;
    let mut raw = execute(call.capability, args)?;
    let seen = session.result(call.capability, &raw);
    if let Some(code) = seen["error"].as_str() {
        let note = seen["note"].as_str().unwrap_or("");
        return Ok(Err((code.into(), note.into())));
    }
    match (call.capability, tab) {
        ("browser.close", Some(tab)) => {
            session.tabs.remove(&tab);
            session.shown.remove(&tab);
        }
        // The script has this page now, also if it names the tab by number.
        ("browser.open" | "browser.snapshot" | "browser.query", Some(tab)) => {
            session
                .shown
                .extend(session.tabs.get(&tab).map(|nav| (tab, *nav)));
        }
        _ => {}
    }
    match call.capability {
        "browser.batch" => {
            if raw["stop"] == "error" || raw["stop"] == "dialog" {
                return Ok(Err((
                    "failed".into(),
                    "A step in act did not work. The steps before it ran. Take a snapshot and look."
                        .into(),
                )));
            }
            let mut page = raw["snapshot"].take();
            if page.is_object() {
                for key in ["completed", "stop", "opened"] {
                    page[key] = raw[key].take();
                }
            }
            raw = page;
        }
        "browser.query" => raw["matches"] = json!(session.matches(&raw)),
        _ => {}
    }
    if let Some(answer) = raw.as_object_mut()
        && call.capability == "browser.query"
    {
        answer.remove("nodes");
    }
    Ok(Ok(raw))
}

type Fault = Box<EvalAltResult>;

/// The script's side of the two channels.
struct Host {
    ask: SyncSender<Ask>,
    answers: Receiver<Answer>,
    halt: Arc<AtomicBool>,
}
impl Host {
    fn call(
        &self,
        capability: &'static str,
        tab: Option<Dynamic>,
        mut args: Value,
    ) -> std::result::Result<Dynamic, Fault> {
        let mut nav = None;
        if let Some(tab) = tab {
            let tab = to_json(&tab);
            let id = if tab.is_object() {
                nav = tab["nav_seq"].as_u64();
                &tab["tab_id"]
            } else {
                &tab
            };
            if id.as_u64().is_none() {
                return Err("tab must be a page, a query result or a tab_id".into());
            }
            args["tab_id"] = id.clone();
        }
        let ended = || Box::new(EvalAltResult::ErrorTerminated(().into(), Position::NONE));
        let call = Call {
            capability,
            args,
            nav,
        };
        self.ask.send(Ask::Call(call)).map_err(|_| ended())?;
        let answer = self.answers.recv().map_err(|_| ended())?;
        if self.halt.load(Ordering::Acquire) {
            return Err(ended());
        }
        answer.map(|value| from_json(&value)).map_err(|failed| {
            let (error, note) = failed;
            let map = from_json(&json!({"error": error, "note": note}));
            Box::new(EvalAltResult::ErrorRuntime(map, Position::NONE))
        })
    }
}

/// What the script printed, up to the limit.
#[derive(Default)]
struct Printed {
    text: String,
    truncated: bool,
}
impl Printed {
    fn line(&mut self, line: &str) {
        let room = MAX_PAGE_BYTES.saturating_sub(self.text.len());
        let line: String = line
            .chars()
            .map(|c| {
                if c.is_control() && c != '\n' && c != '\t' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let kept = clip(&line, room.saturating_sub(1));
        self.truncated |= kept.len() < line.len();
        if room > 0 {
            self.text += kept;
            self.text.push('\n');
        }
    }
}

fn script(source: &str, ask: SyncSender<Ask>, answers: Receiver<Answer>, halt: Arc<AtomicBool>) {
    let printed = Rc::new(RefCell::new(Printed::default()));
    let engine = engine(
        Rc::new(Host {
            ask: ask.clone(),
            answers,
            halt: halt.clone(),
        }),
        printed.clone(),
        halt,
    );
    let failed = match engine.eval::<Dynamic>(source) {
        Ok(value) => {
            if !value.is_unit() {
                printed.borrow_mut().line(&display(&value));
            }
            None
        }
        Err(error) => Some(explain(*error)),
    };
    let printed = std::mem::take(&mut *printed.borrow_mut());
    let _ = ask.send(Ask::Done(Finished {
        output: printed.text,
        truncated: printed.truncated,
        failed,
    }));
}

fn explain(mut error: EvalAltResult) -> Failed {
    let line = error.position().line();
    let parsing = matches!(error, EvalAltResult::ErrorParsing(..));
    let unknown = matches!(
        error.unwrap_inner(),
        EvalAltResult::ErrorVariableNotFound(..)
    );
    let mut code = None;
    let mut message = match error.unwrap_inner() {
        EvalAltResult::ErrorRuntime(thrown, _) => {
            let thrown = to_json(thrown);
            code = thrown["error"].as_str().map(str::to_owned);
            match (&code, thrown.as_str()) {
                (Some(code), _) => format!("a call failed: {code}"),
                (_, Some(text)) => text.to_owned(),
                _ => thrown.to_string(),
            }
        }
        _ => {
            error.clear_position();
            error.to_string()
        }
    };
    message = clip(&message, 400).to_owned();
    if let Some(line) = line {
        message += &format!(" (line {line})");
    }
    if parsing {
        message +=
            ". This is Rhai: maps are #{a: 1}, closures are |x| x.a, and statements end with ;";
    }
    if unknown {
        message += ". Functions and closures see only their arguments. Use a for loop to work with outer variables";
    }
    Failed { message, code }
}

fn engine(host: Rc<Host>, printed: Rc<RefCell<Printed>>, halt: Arc<AtomicBool>) -> Engine {
    let mut engine = Engine::new_raw();
    library::register(&mut engine);
    engine
        .set_optimization_level(OptimizationLevel::None)
        .set_max_operations(100_000_000)
        .set_max_call_levels(5)
        .set_max_expr_depths(64, 32)
        .set_max_variables(50)
        .set_max_functions(10)
        .set_max_string_size(library::MAX_TEXT)
        .set_max_array_size(library::MAX_ITEMS)
        .set_max_map_size(library::MAX_ITEMS)
        .on_progress(move |_| halt.load(Ordering::Acquire).then_some(Dynamic::UNIT))
        .on_print({
            let printed = printed.clone();
            move |text| printed.borrow_mut().line(text)
        })
        .on_debug(move |text, _, _| printed.borrow_mut().line(text));
    // A function value that holds another could nest without limit.
    for symbol in ["eval", "Fn", "curry", "call"] {
        engine.disable_symbol(symbol);
    }
    // Rhai's own go through a nested value to the end.
    for name in ["print", "debug", "to_string", "to_debug"] {
        engine
            .register_fn(name, |x: Array| display(&x.into()))
            .register_fn(name, |x: Map| display(&x.into()));
    }
    engine
        .register_fn("number", |text: &str| {
            number(text).map_or(Dynamic::UNIT, Dynamic::from)
        })
        .register_fn("number", |n: INT| n as f64)
        .register_fn("number", |n: f64| n)
        .register_fn("number", |_: ()| Dynamic::UNIT)
        .register_fn("sleep", |_: INT| no_sleep())
        .register_fn("sleep", |_: f64| no_sleep());
    let on = |capability: &'static str| {
        let host = host.clone();
        move |tab: Option<Dynamic>, args: Value| host.call(capability, tab, args)
    };
    let open = on("browser.open");
    engine.register_fn("open", move |url: &str| open(None, json!({"url": url})));
    let snapshot = on("browser.snapshot");
    engine.register_fn("snapshot", move |tab: Dynamic| {
        snapshot(Some(tab), json!({}))
    });
    let snapshot = on("browser.snapshot");
    engine.register_fn("snapshot", move |tab: Dynamic, text: &str| {
        snapshot(Some(tab), json!({"query": text}))
    });
    let query = on("browser.query");
    engine.register_fn("query", move |tab: Dynamic, xpath: &str| {
        query(Some(tab), json!({"xpath": xpath}))
    });
    let query = on("browser.query");
    engine.register_fn("query", move |tab: Dynamic, xpath: &str, options: Map| {
        let mut args = to_json(&options.into());
        args["xpath"] = json!(xpath);
        query(Some(tab), args)
    });
    let extract = on("browser.extract");
    engine.register_fn("extract", move |tab: Dynamic, mode: &str| {
        extract(Some(tab), json!({"mode": mode}))
    });
    let act = on("browser.batch");
    engine.register_fn("act", move |tab: Dynamic, steps: Array| {
        act(Some(tab), json!({"steps": to_json(&steps.into())}))
    });
    let save = on("browser.save_text");
    engine.register_fn("save", move |name: &str, text: &str| {
        save(None, json!({"name": name, "text": text}))
    });
    let save = on("browser.save_text");
    engine.register_fn("save", move |name: &str, rows: Array, columns: Array| {
        let text = library::sheet(name, &rows, &columns)?;
        save(None, json!({"name": name, "text": text}))
    });
    let close = on("browser.close");
    engine.register_fn("close", move |tab: Dynamic| close(Some(tab), json!({})));
    engine
}

/// Said in words, because models often write it.
fn no_sleep() -> std::result::Result<(), Fault> {
    Err("there is no sleep; use act with a wait_for step".into())
}

/// The first number in a text such as "$1,299.00 each".
fn number(text: &str) -> Option<f64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, ',' | '.'))
        .filter(|c| *c != ',')
        .collect();
    let value: f64 = digits.trim_end_matches('.').parse().ok()?;
    let before =
        text[..start].trim_end_matches(|c: char| !c.is_alphanumeric() && !"-−".contains(c));
    Some(
        if before.ends_with(['-', '−'])
            && !before[..]
                .trim_end_matches(['-', '−'])
                .ends_with(char::is_alphanumeric)
        {
            -value
        } else {
            value
        },
    )
}

fn display(value: &Dynamic) -> String {
    match to_json(value) {
        Value::String(text) => text,
        value => value.to_string(),
    }
}

fn to_json(value: &Dynamic) -> Value {
    fn walk(value: &Dynamic, depth: usize, left: &mut usize) -> Value {
        if depth == 0 || *left == 0 {
            return json!("…");
        }
        *left -= 1;
        if value.is_unit() {
            return Value::Null;
        }
        if let Ok(flag) = value.as_bool() {
            return json!(flag);
        }
        if let Ok(n) = value.as_int() {
            return json!(n);
        }
        if let Ok(n) = value.as_float() {
            // 1299.0 reads better as 1299.
            return if n.fract() == 0.0 && n.abs() < 1e15 {
                json!(n as i64)
            } else {
                json!(n)
            };
        }
        if let Some(list) = value.read_lock::<Array>() {
            return list.iter().map(|x| walk(x, depth - 1, left)).collect();
        }
        if let Some(map) = value.read_lock::<Map>() {
            let entry = |(key, x): (&_, &_)| (format!("{key}"), walk(x, depth - 1, left));
            return Value::Object(map.iter().map(entry).collect());
        }
        json!(value.to_string())
    }
    walk(value, 16, &mut 20_000)
}

fn from_json(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(flag) => (*flag).into(),
        Value::Number(n) => match n.as_i64() {
            Some(n) => n.into(),
            None => n.as_f64().unwrap_or_default().into(),
        },
        Value::String(text) => text.clone().into(),
        Value::Array(list) => list.iter().map(from_json).collect::<Array>().into(),
        Value::Object(map) => map
            .iter()
            .filter(|(_, x)| !x.is_null())
            .map(|(key, x)| (key.as_str().into(), from_json(x)))
            .collect::<Map>()
            .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_reads_prices() {
        for (text, value) in [
            ("$1,299.00", Some(1299.0)),
            ("from 12.", Some(12.0)),
            ("-3.5 °C", Some(-3.5)),
            ("$-4", Some(-4.0)),
            ("GTX-1080", Some(1080.0)),
            ("free", None),
            ("1.2.3", None),
        ] {
            assert_eq!(number(text), value, "{text}");
        }
    }
}
