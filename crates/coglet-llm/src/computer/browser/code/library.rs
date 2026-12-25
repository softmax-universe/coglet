//! What a script can do with text, lists and maps. Rhai's own functions for them
//! can build values far over the engine's limits, because the engine checks a
//! value only after the function that made it returns. Those run inside the hub,
//! so these take their place, and each works out the size first.
use super::{Fault, number, to_json};
use crate::computer::browser::clip;
use rhai::{
    Array, Dynamic, Engine, FnPtr, INT, ImmutableString, Map, NativeCallContext,
    packages::{
        ArithmeticPackage, BasicIteratorPackage, BasicMathPackage, BasicStringPackage,
        LogicPackage, Package,
    },
};
use serde_json::Value;
use std::{cell::Cell, collections::HashSet};

/// All the text in one value.
pub const MAX_TEXT: usize = 256 * 1024;
/// Items in one list or map, with those inside it.
pub const MAX_ITEMS: usize = 10_000;
/// How much of a text decides its place in a sorted list.
const SORT_BYTES: usize = 256;
/// Uses of variables between two checks of their sizes.
const CHECK_EVERY: usize = 64;

type Made<T> = std::result::Result<T, Fault>;

/// Rhai does not check what `list[i] = x` and `map.key = x` add to. This does, often
/// enough that little can be added in between.
#[allow(deprecated)] // Not deprecated, only open to change. The version is pinned.
fn watch(engine: &mut Engine) {
    let used = Cell::new(0);
    engine.on_var(move |_, _, context| {
        used.set((used.get() + 1) % CHECK_EVERY);
        if used.get() == 0 {
            let variables = context.scope().iter_raw().map(|(_, _, value)| value);
            for value in variables.chain(context.this_ptr()) {
                let (text, items) = size(value);
                fits(text, MAX_TEXT)?;
                fits(items, MAX_ITEMS)?;
            }
        }
        Ok(None)
    });
}

fn fits(size: usize, limit: usize) -> Made<()> {
    if size > limit {
        return Err("the text or list is too large".into());
    }
    Ok(())
}

/// Text and items in a value, with all that is inside it.
fn size(value: &Dynamic) -> (usize, usize) {
    let total = |values: &mut dyn Iterator<Item = &Dynamic>| {
        values.fold((0, 0), |(text, items), value| {
            let (more_text, more_items) = size(value);
            (text + more_text, items + more_items + 1)
        })
    };
    if let Some(list) = value.read_lock::<Array>() {
        total(&mut list.iter())
    } else if let Some(map) = value.read_lock::<Map>() {
        let keys: usize = map.keys().map(|key| key.len()).sum();
        let (text, items) = total(&mut map.values());
        (text + keys, items)
    } else if let Some(text) = value.read_lock::<ImmutableString>() {
        (text.len(), 0)
    } else {
        (0, 0)
    }
}

/// Collects a list, and stops before it grows too large.
#[derive(Default)]
struct Growing {
    list: Array,
    text: usize,
    items: usize,
}
impl Growing {
    fn push(&mut self, value: Dynamic) -> Made<()> {
        let (text, items) = size(&value);
        self.text += text;
        self.items += items + 1;
        fits(self.text, MAX_TEXT)?;
        fits(self.items, MAX_ITEMS)?;
        self.list.push(value);
        Ok(())
    }
    fn collect(values: impl Iterator<Item = Dynamic>) -> Made<Array> {
        let mut out = Self::default();
        for value in values {
            out.push(value)?;
        }
        Ok(out.list)
    }
}

pub fn register(engine: &mut Engine) {
    ArithmeticPackage::new().register_into_engine(engine);
    BasicIteratorPackage::new().register_into_engine(engine);
    BasicMathPackage::new().register_into_engine(engine);
    BasicStringPackage::new().register_into_engine(engine);
    LogicPackage::new().register_into_engine(engine);
    watch(engine);
    text(engine);
    lists(engine);
    maps(engine);
}

fn text(engine: &mut Engine) {
    fn join(a: &str, b: &str) -> Made<String> {
        fits(a.len() + b.len(), MAX_TEXT)?;
        Ok(format!("{a}{b}"))
    }
    fn part(text: &str, from: INT, count: usize) -> String {
        let from = match usize::try_from(from) {
            Ok(from) => from,
            Err(_) => {
                let back = usize::try_from(from.unsigned_abs()).unwrap_or(usize::MAX);
                text.chars().count().saturating_sub(back)
            }
        };
        text.chars().skip(from).take(count).collect()
    }
    fn split(text: &str, by: &str) -> Made<Array> {
        if by.is_empty() {
            return Err("split needs a separator".into());
        }
        Growing::collect(text.split(by).map(|part| part.to_owned().into()))
    }
    engine
        .register_fn("+", |a: &str, b: Dynamic| join(a, &super::display(&b)))
        .register_fn("+", |a: Dynamic, b: &str| join(&super::display(&a), b))
        .register_fn("+", join)
        .register_fn("len", |s: &str| s.chars().count() as INT)
        .register_get("len", |s: &mut ImmutableString| s.chars().count() as INT)
        .register_fn("is_empty", |s: &str| s.is_empty())
        .register_fn("trim", |s: &str| s.trim().to_owned())
        .register_fn("to_lower", |s: &str| s.to_lowercase())
        .register_fn("to_upper", |s: &str| s.to_uppercase())
        .register_fn("contains", |s: &str, part: &str| s.contains(part))
        .register_fn("contains", |s: &str, part: char| s.contains(part))
        .register_fn("starts_with", |s: &str, part: &str| s.starts_with(part))
        .register_fn("ends_with", |s: &str, part: &str| s.ends_with(part))
        .register_fn("index_of", |s: &str, part: &str| {
            s.find(part).map_or(-1, |at| s[..at].chars().count() as INT)
        })
        .register_fn("sub_string", |s: &str, from: INT| part(s, from, usize::MAX))
        .register_fn("sub_string", |s: &str, from: INT, count: INT| {
            part(s, from, usize::try_from(count).unwrap_or(0))
        })
        .register_fn("replace", |s: &str, from: &str, to: &str| {
            if from.is_empty() {
                return Err("replace needs a text to look for".into());
            }
            let found = s.matches(from).count();
            fits(
                s.len() - found * from.len() + found.saturating_mul(to.len()),
                MAX_TEXT,
            )?;
            Ok::<_, Fault>(s.replace(from, to))
        })
        .register_fn("split", split)
        .register_fn("split", |s: &str| {
            Growing::collect(s.split_whitespace().map(|part| part.to_owned().into()))
        })
        .register_fn("parse_float", |s: &str| {
            number(s).map_or(Dynamic::UNIT, Dynamic::from)
        })
        .register_fn("parse_int", |s: &str| {
            number(s).map_or(Dynamic::UNIT, |n| Dynamic::from(n as INT))
        });
}

/// Lists are passed by value: only `push`, `pop`, `shift` and `+=` change one.
fn lists(engine: &mut Engine) {
    type Calls<'a> = NativeCallContext<'a>;
    fn holds(calls: &Calls, test: &FnPtr, item: &Dynamic) -> Made<bool> {
        test.call_within_context(calls, (item.clone(),))
    }
    fn at(list: &[Dynamic], wanted: &Dynamic) -> Option<usize> {
        let wanted = to_json(wanted);
        list.iter().position(|item| to_json(item) == wanted)
    }
    fn both(mut a: Array, b: Array) -> Made<Array> {
        let mut out = Growing::default();
        for item in a.drain(..).chain(b) {
            out.push(item)?;
        }
        Ok(out.list)
    }
    engine
        .register_fn("len", |list: &mut Array| list.len() as INT)
        .register_get("len", |list: &mut Array| list.len() as INT)
        .register_fn("is_empty", |list: &mut Array| list.is_empty())
        .register_fn("push", |list: &mut Array, item: Dynamic| {
            fits(list.len() + 1, MAX_ITEMS)?;
            list.push(item);
            Ok::<_, Fault>(())
        })
        .register_fn("pop", |list: &mut Array| list.pop().unwrap_or_default())
        .register_fn("shift", |list: &mut Array| {
            if list.is_empty() {
                Dynamic::UNIT
            } else {
                list.remove(0)
            }
        })
        .register_fn("+=", |list: &mut Array, more: Array| {
            *list = both(std::mem::take(list), more)?;
            Ok::<_, Fault>(())
        })
        .register_fn("+", both)
        .register_fn("contains", |list: &mut Array, item: Dynamic| {
            at(list, &item).is_some()
        })
        .register_fn("index_of", |list: &mut Array, item: Dynamic| {
            at(list, &item).map_or(-1, |at| at as INT)
        })
        .register_fn("reverse", |list: Array| {
            list.into_iter().rev().collect::<Array>()
        })
        .register_fn("slice", |list: Array, from: INT, count: INT| {
            let from = usize::try_from(from).unwrap_or(0);
            let count = usize::try_from(count).unwrap_or(0);
            list.into_iter().skip(from).take(count).collect::<Array>()
        })
        .register_fn("join", |list: Array, by: &str| {
            let mut out = String::new();
            for (at, item) in list.iter().enumerate() {
                let item = super::display(item);
                fits(out.len() + by.len() + item.len(), MAX_TEXT)?;
                if at > 0 {
                    out += by;
                }
                out += &item;
            }
            Ok::<_, Fault>(out)
        })
        .register_fn("unique", |list: Array| {
            let mut seen = HashSet::new();
            let mut new = |item: &Dynamic| seen.insert(to_json(item).to_string());
            list.into_iter().filter(|item| new(item)).collect::<Array>()
        })
        .register_fn("sum", |list: Array| {
            if list.iter().all(|x| x.is_int() || x.is_unit()) {
                let sum = list.iter().filter_map(|x| x.as_int().ok());
                return Dynamic::from(sum.fold(0, INT::saturating_add));
            }
            let value = |x: &Dynamic| x.as_float().or(x.as_int().map(|n| n as f64)).ok();
            Dynamic::from(list.iter().filter_map(value).sum::<f64>())
        })
        .register_fn("filter", |calls: Calls, list: Array, test: FnPtr| {
            let mut out = Array::new();
            for item in list {
                if holds(&calls, &test, &item)? {
                    out.push(item);
                }
            }
            Ok::<_, Fault>(out)
        })
        .register_fn("map", |calls: Calls, list: Array, change: FnPtr| {
            let mut out = Growing::default();
            for item in list {
                out.push(change.call_within_context(&calls, (item,))?)?;
            }
            Ok::<_, Fault>(out.list)
        })
        .register_fn("find", |calls: Calls, list: Array, test: FnPtr| {
            for item in list {
                if holds(&calls, &test, &item)? {
                    return Ok(item);
                }
            }
            Ok::<_, Fault>(Dynamic::UNIT)
        })
        .register_fn("some", |calls: Calls, list: Array, test: FnPtr| {
            for item in list {
                if holds(&calls, &test, &item)? {
                    return Ok(true);
                }
            }
            Ok::<_, Fault>(false)
        })
        .register_fn("all", |calls: Calls, list: Array, test: FnPtr| {
            for item in list {
                if !holds(&calls, &test, &item)? {
                    return Ok(false);
                }
            }
            Ok::<_, Fault>(true)
        })
        .register_fn("sort", |list: Array| {
            let keyed = list.into_iter().map(|item| (sort_key(&item), item));
            sorted(keyed.collect())
        })
        .register_fn("sort_by", |calls: Calls, list: Array, key: FnPtr| {
            let mut keyed = Vec::with_capacity(list.len());
            for item in list {
                let by = key.call_within_context::<Dynamic>(&calls, (item.clone(),))?;
                keyed.push((sort_key(&by), item));
            }
            Ok::<_, Fault>(sorted(keyed))
        });
}

fn maps(engine: &mut Engine) {
    engine
        .register_fn("len", |map: &mut Map| map.len() as INT)
        .register_fn("is_empty", |map: &mut Map| map.is_empty())
        .register_fn("contains", |map: &mut Map, key: &str| map.contains_key(key))
        .register_fn("remove", |map: &mut Map, key: &str| {
            map.remove(key).unwrap_or_default()
        })
        .register_fn("keys", |map: &mut Map| {
            Growing::collect(map.keys().map(|key| Dynamic::from(key.to_string())))
        })
        .register_fn("values", |map: &mut Map| {
            map.values().cloned().collect::<Array>()
        });
}

/// A table as text. Cells that a spreadsheet would run as a formula stay text.
pub fn sheet(name: &str, rows: &[Dynamic], columns: &[Dynamic]) -> Made<String> {
    let between = match name.rsplit('.').next() {
        Some("csv") => ',',
        Some("tsv") => '\t',
        _ => return Err("rows and columns go in a .csv or .tsv file; give a text instead".into()),
    };
    fn line(out: &mut String, between: char, cells: impl Iterator<Item = String>) -> Made<()> {
        for (n, cell) in cells.enumerate() {
            if n > 0 {
                out.push(between);
            }
            let formula = cell.starts_with(['=', '+', '-', '@', '\t', '\r'])
                && cell.replace(',', "").parse::<f64>().is_err();
            // Where a comma is the decimal mark, spreadsheets split at semicolons, and there
            // the quotes below only count for the first cell of a row.
            let cell = ["=", "+", "-", "@"].iter().fold(cell, |cell, sign| {
                cell.replace(&format!(";{sign}"), &format!(";'{sign}"))
            });
            let cell = if formula { format!("'{cell}") } else { cell };
            if cell.contains([',', ';', '\t', '"', '\n', '\r']) {
                *out += &format!("\"{}\"", cell.replace('"', "\"\""));
            } else {
                *out += &cell;
            }
            fits(out.len(), MAX_TEXT)?;
        }
        out.push('\n');
        Ok(())
    }
    let show = |value: Option<&Dynamic>| match value {
        Some(value) if !value.is_unit() => super::display(value),
        _ => String::new(),
    };
    let names: Vec<String> = columns.iter().map(super::display).collect();
    let mut out = String::new();
    line(&mut out, between, names.iter().cloned())?;
    for row in rows {
        let Some(row) = row.read_lock::<Map>() else {
            return Err("each row must be a map".into());
        };
        line(
            &mut out,
            between,
            names.iter().map(|name| show(row.get(name.as_str()))),
        )?;
    }
    Ok(out)
}

fn sort_key(value: &Dynamic) -> Value {
    match value.read_lock::<ImmutableString>() {
        Some(text) => clip(&text, SORT_BYTES).into(),
        None => match to_json(value) {
            number @ Value::Number(_) => number,
            _ => Value::Null,
        },
    }
}

/// Numbers first, then text, then what has no value.
fn sorted(mut keyed: Vec<(Value, Dynamic)>) -> Array {
    let rank = |v: &Value| match v {
        Value::Number(_) => 0,
        Value::String(_) => 1,
        _ => 2,
    };
    keyed.sort_by(|(a, _), (b, _)| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| match (a.as_f64(), b.as_f64()) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                _ => a.as_str().cmp(&b.as_str()),
            })
    });
    keyed.into_iter().map(|(_, item)| item).collect()
}
