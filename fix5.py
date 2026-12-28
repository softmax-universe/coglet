import pathlib
G='surfaces/browser-runtime/guests/'
def sub(n,o,r):
 p=pathlib.Path(G+n);s=p.read_text();assert s.count(o)==1,(n,o,s.count(o));p.write_text(s.replace(o,r))
sub('form_details.rs','    b["number"] = p.number.clone();','    b["number"] = p.number.clone();\n    b["form_details_delivery"] = json!(ctx.next_id()?);')
sub('babybear.rs','    form_from: Option<String>,','    form_from: Option<String>,\n    #[serde(default)]\n    form_delivery: Value,')
sub('babybear.rs','                    let open = talk.open.take_if(answers);','''                    let delivery = &said["form_details_delivery"];
                    if delivery.is_string() && *delivery == talk.form_delivery {
                        continue;
                    }
                    let open = talk.open.take_if(answers);''')
sub('babybear.rs','                    // Other answers leave it: the form waits through unrelated questions.','''                    talk.form_delivery = delivery.clone();
                    // Other answers leave it: the form waits through unrelated questions.''')
sub('form_details_tests.rs','''        for (number, body) in replies {
            assert_eq!(answered(&mut face, number, body).len(), 1);
        }''','''        for (number, body) in replies {
            let rendered = answered(&mut face, number, body.clone());
            assert_eq!(rendered.len(), 1);
            let args = serde_json::to_value(&rendered[0].args).unwrap();
            let shown: Value = serde_json::from_str(args["text"].as_str().unwrap()).unwrap();
            assert_eq!(shown["say"], body["say"]);
            assert_eq!(shown["chrome_task"], body["chrome_task"]);
            assert!(answered(&mut face, number, body).is_empty());
        }''')
sub('form-details.md',"Babybear shows a form's reply also after later questions, without replacing their answers.","Babybear accepts `form_details_delivery` from the Cogent last asked with Chrome tasks: it shows asynchronous form replies after later questions without replacing their answers, and ignores duplicate delivery IDs.")
