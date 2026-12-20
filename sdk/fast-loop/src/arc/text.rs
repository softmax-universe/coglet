//! Bounded text-to-Source lowering; execution remains entirely in `Machine`.
//!
//! Grammar: `if(EXPR) { ... } else { ... }`, `loop(N) { ... }`,
//! `group { ... }`, and calls optionally prefixed by `if_ok:`, `always:`,
//! or `if_failed:`. EXPR is a JSON watch AST or a JSON literal. Call arguments
//! retain the simple-call literal syntax. Blocks must close; only a final
//! top-level call may omit its closing parenthesis (the legacy repair rule).
use super::*;

pub(super) fn parse(text: &str, kit: &Kit) -> Result<Source, Error> {
    let mut parser = Parser {
        rest: text,
        kit,
        nodes: 0,
    };
    Ok(Source {
        body: parser.body(0, false)?,
        until: None,
    })
}

struct Parser<'a> {
    rest: &'a str,
    kit: &'a Kit,
    nodes: usize,
}
impl<'a> Parser<'a> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start();
    }
    fn take(&mut self, token: &str) -> bool {
        self.space();
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, token: &str) -> Result<(), Error> {
        if self.take(token) {
            Ok(())
        } else {
            Err(invalid("text delimiter"))
        }
    }
    fn ident(&mut self) -> Result<&'a str, Error> {
        self.space();
        // Kit names are not restricted to Rust identifiers. Preserve the old
        // complete verb-before-`(` vocabulary, including dots and hyphens.
        let call = self.rest.find('(');
        let end = if let Some(open) =
            call.filter(|open| self.kit.contains_key(self.rest[..*open].trim()))
        {
            open
        } else {
            self.rest
                .find(['(', ':', '{', '}'])
                .unwrap_or(self.rest.len())
        };
        let name = self.rest[..end].trim();
        if name.is_empty() {
            return Err(invalid("text identifier"));
        }
        self.rest = &self.rest[end..];
        Ok(name)
    }
    fn body(&mut self, depth: usize, block: bool) -> Result<Vec<Node>, Error> {
        if depth > MAX_DEPTH {
            return Err(invalid("program depth"));
        }
        let mut body = vec![];
        loop {
            self.rest = self.rest.trim_start_matches(|c: char| {
                c.is_whitespace() || ",;".contains(c) || (!block && c == ')')
            });
            if self.rest.is_empty() {
                return if block {
                    Err(invalid("unclosed block"))
                } else {
                    Ok(body)
                };
            }
            if self.rest.starts_with('}') {
                if !block {
                    return Err(invalid("unexpected block end"));
                }
                self.rest = &self.rest[1..];
                return Ok(body);
            }
            self.nodes += 1;
            if self.nodes > MAX_CODE {
                return Err(invalid("instruction limit"));
            }
            let word = self.ident()?;
            // A colon makes joins explicit, not an executable verb or expression.
            let (verb, then) = if self.take(":") {
                let join = match word {
                    "if_ok" => Join::IfOk,
                    "always" => Join::Always,
                    "if_failed" => Join::IfFailed,
                    _ => return Err(invalid("unknown join")),
                };
                (self.ident()?, Some(join))
            } else {
                (word, None)
            };
            let node = match (verb, then) {
                ("group", None) if self.rest.trim_start().starts_with('{') => {
                    self.expect("{")?;
                    Node::Group {
                        body: self.body(depth + 1, true)?,
                    }
                }
                ("if", None) if self.block_follows_call() => {
                    let raw = self.parens(false)?;
                    let value: Value =
                        serde_json::from_str(raw).map_err(|_| invalid("condition"))?;
                    let cond = if value.is_object() {
                        serde_json::from_value(value).map_err(|_| invalid("condition AST"))?
                    } else {
                        Expr::Literal { value }
                    };
                    self.expect("{")?;
                    let body = self.body(depth + 1, true)?;
                    self.space();
                    // Match the whole keyword, not an `elsewhere()` call.
                    let otherwise = if self.rest.strip_prefix("else").is_some_and(|r| {
                        r.starts_with(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    }) {
                        self.rest = &self.rest[4..];
                        self.expect("{")?;
                        self.body(depth + 1, true)?
                    } else {
                        vec![]
                    };
                    Node::If {
                        cond,
                        body,
                        otherwise,
                    }
                }
                ("loop", None) if self.block_follows_call() => {
                    let raw = self.parens(false)?;
                    let times = raw.parse::<u32>().map_err(|_| invalid("repeat count"))?;
                    self.expect("{")?;
                    Node::Loop {
                        times,
                        body: self.body(depth + 1, true)?,
                    }
                }
                (_, then) => {
                    let raw = self.parens(!block)?.trim().trim_end_matches(',').trim();
                    let values: BTreeMap<String, Value> = if raw.is_empty() {
                        BTreeMap::new()
                    } else if raw.starts_with('{') {
                        serde_json::from_str(raw).map_err(|_| invalid("call arguments"))?
                    } else {
                        let spec = self.kit.get(verb).ok_or_else(|| invalid("unknown verb"))?;
                        if spec.args.len() != 1 {
                            return Err(invalid("single argument"));
                        }
                        let value = serde_json::from_str(raw).unwrap_or_else(|_| json!(raw));
                        BTreeMap::from([(spec.args.keys().next().unwrap().clone(), value)])
                    };
                    Node::Act {
                        verb: verb.into(),
                        args: values
                            .into_iter()
                            .map(|(k, value)| (k, Expr::Literal { value }))
                            .collect(),
                        then: then.unwrap_or_default(),
                        bind: None,
                    }
                }
            };
            body.push(node);
        }
    }
    // Control keywords are special only when followed by a block. Otherwise
    // they remain callable kit verbs, as in the legacy text grammar.
    fn block_follows_call(&self) -> bool {
        let mut look = Self {
            rest: self.rest,
            kit: self.kit,
            nodes: self.nodes,
        };
        look.parens(false).is_ok() && look.rest.trim_start().starts_with('{')
    }
    // JSON strings hide all delimiters. A small explicit stack also rejects
    // mismatched containers before serde or any recursive block descent.
    fn parens(&mut self, allow_eof: bool) -> Result<&'a str, Error> {
        self.expect("(")?;
        let raw = self.rest;
        let mut stack = vec![];
        let mut quoted = false;
        let mut escape = false;
        for (i, c) in raw.char_indices() {
            if escape {
                escape = false;
                continue;
            }
            if quoted && c == '\\' {
                escape = true;
                continue;
            }
            if c == '"' {
                quoted = !quoted;
                continue;
            }
            if quoted {
                continue;
            }
            match c {
                '{' | '[' => {
                    stack.push(c);
                    if stack.len() > 64 {
                        return Err(invalid("value/depth limit"));
                    }
                }
                '}' | ']' => {
                    if stack.pop() != Some(if c == '}' { '{' } else { '[' }) {
                        return Err(invalid("argument delimiter"));
                    }
                }
                ')' if stack.is_empty() => {
                    self.rest = &raw[i + 1..];
                    return Ok(raw[..i].trim());
                }
                '(' | ')' => return Err(invalid("nested call")),
                _ => {}
            }
        }
        if allow_eof && !quoted && stack.is_empty() {
            self.rest = "";
            Ok(raw.trim())
        } else {
            Err(invalid("unclosed arguments"))
        }
    }
}
