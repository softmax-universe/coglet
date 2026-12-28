import pathlib
G = 'surfaces/browser-runtime/guests/'
p = pathlib.Path(G+'form_details.rs')
s = p.read_text().replace('/// Faces whose last form closed, newest last, and when it was last active.\n    expired_faces: Vec<(String, u64)>,','/// Faces whose last form closed, newest last.\n    expired_faces: Vec<String>,').replace('self.expired_faces.retain(|(face, _)| *face != p.to);\n        self.expired_faces.push((p.to.clone(), p.at));','self.expired_faces.retain(|face| *face != p.to);\n        self.expired_faces.push(p.to.clone());').replace('state.expired_faces.retain(|(face, _)| face != to);','state.expired_faces.retain(|face| face != to);')
a=s.index('    // An answer to a closed form must not')
b=s.index('    // A continuation for a form this face had',a)
s=s[:a]+'''    // Apply the same fail-closed recognition after every terminal outcome.
    let closed = state.expired_faces.iter().any(|face| face == from);
    let late_answer = !state.pending.iter().any(|p| p.to == from)
        && closed
        && b["ask"]["seen"] != true
        && b["ask"]["text"].as_str().is_some_and(crate::talk::detail_answer);
'''+s[b:]
s=s.replace('closed.is_some()','closed')
p.write_text(s)
p=pathlib.Path(G+'form_details_tests.rs');s=p.read_text();a=s.index('        // Much later, pasted code is an ordinary question again.');b=s.index('        f.wake_owner(json!({"number":11',a);s=s[:a]+s[b:];p.write_text(s)
p=pathlib.Path(G+'form-details.md');s=p.read_text().replace('Every terminal outcome retains bounded closure metadata: missing-fields results remain local, and so does, for one hour after the form\'s last activity, any text an active form would hold back (later only answers naming `"values"`).','Every terminal outcome retains bounded closure metadata: missing-fields results and any text an active form would hold back remain local, using the same structured-answer recognition.');p.write_text(s)
