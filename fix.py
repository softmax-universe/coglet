import pathlib
G = 'surfaces/browser-runtime/guests/'
def sub(name, old, new):
    p = pathlib.Path(G + name)
    s = p.read_text()
    assert s.count(old) == 1, (name, old, s.count(old))
    p.write_text(s.replace(old, new))

F = 'form_details.rs'
sub(F, '''    /// Faces whose last form closed, newest last.
    expired_faces: Vec<String>,''', '''    /// Faces whose last form closed, newest last, and when it was last active.
    expired_faces: Vec<(String, u64)>,''')
sub(F, '''        let face = &p.to;
        self.expired_faces.retain(|known| known != face);
        self.expired_faces.push(face.into());''', '''        self.expired_faces.retain(|(face, _)| *face != p.to);
        self.expired_faces.push((p.to.clone(), p.at));''')
sub(F, 'state.expired_faces.retain(|face| face != to);', 'state.expired_faces.retain(|(face, _)| face != to);')
s = pathlib.Path(G + F).read_text()
a = s.index('    // An answer to a closed form must not')
b = s.index('    // A continuation for a form this face had')
s = s[:a] + '''    // An answer to a closed form must not reach the model either. For an hour that is all
    // that an open form would hold back; later, so that code can be pasted, only `values`.
    let closed = state.expired_faces.iter().find(|(face, _)| face == from);
    let closed = closed.map(|(_, at)| *at);
    let late_answer = !state.pending.iter().any(|p| p.to == from)
        && b["ask"]["seen"] != true
        && closed.zip(b["ask"]["text"].as_str()).is_some_and(|(at, s)| {
            let s = s.trim();
            ctx.logical_time < at.saturating_add(3_600_000_000) && crate::talk::detail_answer(s)
                || s.contains("\\"values\\"")
                    && (s.contains("\\"keep\\"") || s.starts_with('{') || s.starts_with("```"))
        });
''' + s[b:]
s = s.replace('''        && (state.expired_faces.iter().any(|face| face == from)
            || state.pending.iter().any(|p| p.to == from));''', '''        && (closed.is_some() || state.pending.iter().any(|p| p.to == from));''')
pathlib.Path(G + F).write_text(s)

B = 'babybear.rs'
sub(B, '''    details_from: Option<(String, u64)>,
}''', '''    details_from: Option<(String, u64)>,
    /// Cogent that was last given a form to fill.
    #[serde(default)]
    form_from: Option<String>,
}''')
sub(B, '''                talk.asked += 1;
                let id = match &cogent {''', '''                talk.asked += 1;
                let scoped = tasks && chrome.as_ref().is_some_and(|it| !it["form"].is_null());
                let more = |done: &Value| !done["missing_fields"].is_null();
                if scoped || chrome_task_result.as_ref().is_some_and(more) {
                    talk.form_from.clone_from(&cogent);
                }
                let id = match &cogent {''')
s = pathlib.Path(G + B).read_text()
a = s.index('                    let Some(open) = talk.open.take_if(answers) else {')
b = s.index('                    keep(ctx, &talk)?;\n                    match said["say"]')
s = s[:a] + '''                    let open = talk.open.take_if(answers);
                    let waits = said["form_details_waiting"].as_bool();
                    // A form's answer comes once, also after later questions, which stay open.
                    let chrome = match open {
                        Some(open) => open.chrome,
                        None if waits.is_some()
                            && from.is_some()
                            && talk.form_from.as_deref() == from =>
                        {
                            true
                        }
                        None => continue,
                    };
                    // Other answers leave it: the form waits through unrelated questions.
                    match waits {
                        Some(true) => {
                            let until = ctx.logical_time.saturating_add(300_000_000);
                            talk.details_from = from.map(|path| (path.into(), until));
                        }
                        Some(false) => talk.details_from = None,
                        None => {}
                    }
''' + s[b:]
s = s.replace('None if open.chrome && said["chrome_task"]', 'None if chrome && said["chrome_task"]')
pathlib.Path(G + B).write_text(s)

T = 'form_details_tests.rs'
s = pathlib.Path(G + T).read_text()
def cut(s, start, end, new):
    a = s.index(start)
    b = s.index(end, a)
    return s[:a] + new + s[b:]
names = ['legal_name', 'preferred_name', 'employer'] + [f'addresses.{k}.{p}' for k in ['home', 'work'] for p in ['line1', 'line2', 'city', 'region', 'postal_code', 'country']] + ['addresses.shipping.line1', 'addresses.shipping.line2']
s = cut(s, 'fn large_fields()', 'fn owner_values', 'fn large_fields() -> Vec<&\'static str> {\n    "%s"\n        .split(\' \')\n        .collect()\n}\n' % ' '.join(names))
s = cut(s, '    for banned in [\n', '        let mut f = Fake::configured();\n        assert!(f.start(form(&[banned]))', '    let kinds = "password one_time_code card_number bank_account government_id addresses.home.password";\n    for banned in kinds.split(\' \') {\n')
# Cancelled and expired forms join the other terminal outcomes, which check all that this did.
s = cut(s, '#[test]\nfn late_continuations_and_answers', '#[test]\nfn only_a_consumed_model_outcome', '')
s = s.replace('for terminal in ["scope", "refused", "unavailable", "save_failed", "complete"] {', '''let ends = "scope refused unavailable save_failed complete cancel expiry";
    for terminal in ends.split(' ') {''')
s = s.replace('''        if terminal == "scope" || terminal == "complete" {''', '''        if terminal == "cancel" {
            f.wake_owner(json!({"number":2,"ask":{"text":"Cancel"}}));
        } else if terminal == "expiry" {
            f.expire_at(300_000_001);
        } else if terminal == "scope" || terminal == "complete" {''')
old = '''        f.local_answer(&answer);
        f.wake_owner(
            json!({"number":10,"chrome_task_result":{"id":"task-1","missing_fields":["birthday"]}}),
        );
        f.no_model();
        f.actions.clear();
'''
assert old in s
s = s.replace(old, '''        let bare = r#"{"birthday":"1990-02-03","keep":false}"#;
        for late in [&answer, bare, "{1990-02-03", "```\\n1990-02-03\\n```"] {
            f.local_answer(late);
        }
        f.wake_owner(
            json!({"number":10,"chrome_task_result":{"id":"task-1","missing_fields":["birthday"]}}),
        );
        f.no_model();
        Fake::says(&f.messages()[0].1, "expired");
        // Much later, pasted code is an ordinary question again.
        let code = json!({"number":12,"ask":{"text":"{1}"}});
        assert!(!f.run(|ctx| {
            ctx.logical_time = 4_000_000_000;
            heard(ctx, &manifest(), "/faces/owner", "cogent.ask", &code, &event()).unwrap()
        }));
''')
s = s.replace('''    let mut body = json!({"text":text,"chrome":{"tasks":true}});\n''', '''    let mut body = json!({"text":text,"chrome":{"tasks":true}});
    if text == "Fill the form" {
        body["chrome"]["form"] = json!({});
    }\n''')
s = s.replace('fn answered(face: &mut Fake, number: u64, mut body: Value) {', 'fn answered(face: &mut Fake, number: u64, mut body: Value) -> Vec<Action> {')
s = s.replace('''    face.run(|ctx| crate::babybear::wake(ctx, &[e]).unwrap());
    face.actions.clear();\n''', '''    face.run(|ctx| crate::babybear::wake(ctx, &[e]).unwrap());
    std::mem::take(&mut face.actions)\n''')
s = s.replace('#[test]\nfn only_a_consumed_model_outcome', '''#[cfg(feature = "babybear")]
#[test]
fn babybear_delivers_form_results_once_past_unrelated_questions() {
    for (keep, form_first) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut f, mut request) = Fake::lookup(&["birthday"]);
        let mut face = Fake::default();
        face.with_manifest();
        submit(&mut face, "Fill the form", Some("/cogent"));
        if keep {
            f.store(json!({"id":request["id"],"values":{}}));
            answered(&mut face, 1, f.messages().remove(0).1);
            submit(&mut face, &owner_values(true), Some("/cogent"));
            f.owner(json!({"number":2,"ask":{"text":owner_values(true)}}));
            request = f.messages().remove(0).1;
        }
        submit(&mut face, "What's the weather?", Some("/cogent"));
        assert!(!f.owner(json!({"number":3,"ask":{"text":"What's the weather?"}})));
        if keep {
            f.saved(&request["id"]);
        } else {
            f.store(json!({"id":request["id"],"values":{"birthday":"1990-02-03"}}));
        }
        let result = f.messages().remove(0).1;
        let weather = (asked(&face), json!({"say":"Sunny"}));
        let mut replies = [(result["number"].as_u64().unwrap(), result), weather];
        if !form_first {
            replies.reverse();
        }
        for (number, body) in replies {
            assert_eq!(answered(&mut face, number, body).len(), 1);
        }
        assert!(answered(&mut face, 1, json!({"say":"old"})).is_empty());
    }
}
#[test]
fn only_a_consumed_model_outcome''')
pathlib.Path(G + T).write_text(s)

sub('form-details.md', 'Every terminal outcome retains bounded closure metadata, so late values answers and missing-fields results remain local, never model input.', "Every terminal outcome retains bounded closure metadata: missing-fields results remain local, and so does, for one hour after the form's last activity, any text an active form would hold back (later only answers naming `\"values\"`). Babybear shows a form's reply also after later questions, without replacing their answers.")
