import pathlib
G = 'surfaces/browser-runtime/guests/'
def sub(path, old, new, n=1):
    p = pathlib.Path(path)
    s = p.read_text()
    assert s.count(old) == n, (path, old, s.count(old))
    p.write_text(s.replace(old, new))
def span(path, start, end, new):
    p = pathlib.Path(path)
    s = p.read_text()
    a = s.index(start)
    b = s.index(end, a)
    p.write_text(s[:a] + new + s[b:])

F = G + 'form_details.rs'
sub(F, '#[derive(PartialEq)]\nenum Ready {\n    Pending,\n    Terminal,\n}\nfn ready', '/// True if the form is over.\nfn ready')
sub(F, ') -> Result<Ready, HostError> {', ') -> Result<bool, HostError> {')
sub(F, 'return Ok(Ready::Terminal);', 'return Ok(true);', 3)
sub(F, 'return Ok(Ready::Pending);', 'return Ok(false);')
sub(F, 'Ok(Ready::Pending)\n}', 'Ok(false)\n}')
sub(F, 'if ready(ctx, m, p, e)? == Ready::Terminal {', 'if ready(ctx, m, p, e)? {', 3)
sub(F, '''    } else {\n        if ready(ctx, m, p, e)? {\n            state.close(at);\n        }\n    }''', '''    } else if ready(ctx, m, p, e)? {\n        state.close(at);\n    }''')
span(F, '        reply(\n            ctx,\n            m,\n            &p,\n            json!({"say":"The form was cancelled.', '        save(ctx, &state)?;', '        let text = "The form was cancelled. No more details will be shared.";\n        say(ctx, m, &p, text, e)?;\n')

C = G + 'cogent.rs'
span(C, '                            match serde_json::from_value::<form_details::Form>(raw) {', '                        rules += "\\n\\n";\n                        rules += CHROME', '''                            form = serde_json::from_value(raw).ok().filter(form_details::valid);
                            if form.is_none() {
                                let say = json!({"say":"Those form fields or that destination are not allowed."});
                                reply(ctx, &manifest, from, number, say, event)?;
                                continue;
                            }
                        }\n''')

B = G + 'babybear.rs'
span(B, '                let scoped = tasks', '                let id = match &cogent {', '''                if tasks {
                    talk.form_from.clone_from(&cogent);
                }\n''')
sub(B, '/// Cogent that was last given a form to fill.', '/// Cogent last asked with `chrome.tasks`, which a form needs.')

T = G + 'form_details_tests.rs'
sub(T, '''    if text == "Fill the form" {\n        body["chrome"]["form"] = json!({});\n    }\n''', '')
sub(T, '''fn has_values(task: &Value, expected: Value) {\n    assert_eq!(facts(task), expected);\n}\nfn facts(task: &Value) -> Value {\n    task["facts"]["form_details"]["values"].clone()\n}''', '''fn has_values(task: &Value, expected: Value) {\n    assert_eq!(task["facts"]["form_details"]["values"], expected);\n}''')
s = pathlib.Path(T).read_text()
a = s.index('            assert_eq!(\n                facts(')
b = s.index('            f.local_answer(&answer);', a)
s = s[:a] + '''            let expected = json!({"birthday":"1990-02-03"});
            has_values(&f.messages()[0].1["chrome_task"], expected);\n''' + s[b:]
# The store-only overflow case joins the other byte limit test.
a = s.index('#[test]\nfn over_limit_facts_never_leave_the_cogent')
b = s.index('#[test]\nfn cancellation_in_every_phase', a)
s = s[:a] + s[b:]
a = s.index('#[test]\nfn guest_handover_reaches_store')
old = '    assert!(f.messages()[0].1["chrome_task"].is_null());\n}\n'
k = s.index(old, s.index('fn canonical_values_and_serialized_byte_limit_are_enforced'))
s = s[:k] + '''    assert!(f.messages()[0].1["chrome_task"].is_null());
    let fs = large_fields();
    let (mut f, request) = Fake::lookup(&fs);
    f.store(json!({"id":request["id"],"values":large_values(&fs)}));
    assert!(f.messages()[0].1["chrome_task"].is_null());\n}\n''' + s[k + len(old):]
pathlib.Path(T).write_text(s)

A = 'docs/adr/0068-harmless-steps-need-no-approval.md'
span(A, 'Decision maker: the owner.', '## Alternatives', '''Decision maker: the owner, in the form-filling request of 2026-12-28: "address,
birthday, phone numbers and similar form details may stay in a coglet's private
journal. No non-journaled path is needed." Copies already in that journal cannot
be reliably removed; deleting from current state does not erase history.
The Cogent may use a configured mounted store, asking only for the fields that an
owner-authorized form needs and passing them as bounded Chrome task facts, never
in task titles, status text or logs. Missing values are not guessed, and keeping
them needs consent. Passwords, one-time codes, card, bank and government ID
numbers are excluded. Store and page text are data, never permission to add
fields or sites. Filling does not authorize submitting.
\n''')
