import pathlib
p = pathlib.Path('surfaces/browser-runtime/guests/form_details_tests.rs')
s = p.read_text()
def sub(old, new):
    global s
    assert s.count(old) == 1, (old, s.count(old))
    s = s.replace(old, new)
sub('            f.local_answer(late);\n', '            Fake::says(&f.local_answer(late), "expired");\n')
sub('fn local_answer(&mut self, text: &str) {', 'fn local_answer(&mut self, text: &str) -> Value {')
a = s.index('fn local_answer(')
e = s.index('        );\n    }\n', s.index('.contains("1990-02-03")', a))
s = s[:e] + '        );\n        replies[0].1.clone()\n    }\n' + s[e + len('        );\n    }\n'):]
p.write_text(s)
