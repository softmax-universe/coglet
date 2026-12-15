use coglet_llm::sfmd_view::{Bridge, Kind, Operation, View, schema_pin};
use coglet_types::{Capabilities, Grants};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const C: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const ID: &str = "11111111111111111111111111111111";
const SCHEMA: &str = "{\"type\":\"object\"}";
fn views(n: usize) -> Vec<View> {
    (0..n)
        .map(|i| View {
            name: format!("view{i}"),
            requires: Default::default(),
            operations: vec![Operation {
                name: format!("view{i}.read"),
                kind: Kind::Read,
                label: "local fixture".into(),
                schema: SCHEMA.as_bytes().to_vec(),
                requires: Default::default(),
            }],
        })
        .collect()
}
fn catalog(views: &[View]) -> Value {
    json!({"views": views.iter().map(|v| json!({"name":v.name,"requires":v.requires,
        "operations":v.operations.iter().map(|o| json!({"name":o.name,
            "kind":if o.kind == Kind::Read {"read"} else {"act"},"label":o.label,
            "schema":String::from_utf8(o.schema.clone()).unwrap(),"requires":o.requires})).collect::<Vec<_>>()
    })).collect::<Vec<_>>()})
}
struct Fixture {
    dir: TempDir,
    views: Vec<View>,
    caps: Value,
    grants: Value,
}
impl Fixture {
    fn new(views: Vec<View>) -> Self {
        let caps = json!({"revision":1,"clock":0,"correlation_id":ID,"entries":views.iter().map(|v|
            json!({"name":format!("{}.catalog",v.name),"events":[],"exclusive":[],
                "reads":v.operations.iter().filter(|o|o.kind==Kind::Read).map(|o|&o.name).collect::<Vec<_>>(),
                "actions":v.operations.iter().filter(|o|o.kind==Kind::Act).map(|o|&o.name).collect::<Vec<_>>(),
                "schemas":v.operations.iter().map(|o|(o.name.clone(),schema_pin(&o.schema))).collect::<BTreeMap<_,_>>()})
        ).collect::<Vec<_>>()});
        let grants = json!({"epoch":1,"correlation_id":ID,"entries":[{"coglet":C,"expires":100,
            "resources":[],"operations":views.iter().flat_map(|v|v.operations.iter().map(|o|&o.name)).collect::<Vec<_>>() }]});
        let f = Self {
            dir: tempfile::tempdir().unwrap(),
            views,
            caps,
            grants,
        };
        f.save();
        f
    }
    fn save(&self) {
        for (name, value) in [
            ("catalog", catalog(&self.views)),
            ("caps", self.caps.clone()),
            ("grants", self.grants.clone()),
        ] {
            fs::write(
                self.dir.path().join(name),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
    }
    fn pin(&self) -> String {
        schema_pin(&Bridge::document(&self.views).unwrap())
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_coglet"))
            .arg("view-catalog")
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }
    fn build(&self) -> Output {
        self.run(&["build", "--catalog", "catalog"])
    }
    fn preview(&self, pin: &str, page: &str) -> Output {
        self.run(&[
            "preview",
            "--catalog",
            "catalog",
            "--expected-pin",
            pin,
            "--capabilities",
            "caps",
            "--grants",
            "grants",
            "--coglet",
            C,
            "--epoch",
            "1",
            "--logical-time",
            "10",
            "--page",
            page,
        ])
    }
}
fn value(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn refused(out: Output) {
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "partial output");
}
#[test]
fn view_catalog_build_pin_matches_bridge_document() {
    let f = Fixture::new(views(2));
    assert_eq!(value(f.build())["document_pin"], f.pin());
    let mut c = catalog(&f.views);
    // Whitespace and fact-set order are irrelevant; schema text bytes are not.
    c["views"][0]["requires"] = json!(["b", "a"]);
    fs::write(
        f.dir.path().join("catalog"),
        serde_json::to_string_pretty(&c).unwrap(),
    )
    .unwrap();
    let first = value(f.build());
    c["views"][0]["requires"] = json!(["a", "b"]);
    fs::write(
        f.dir.path().join("catalog"),
        serde_json::to_vec(&c).unwrap(),
    )
    .unwrap();
    assert_eq!(first, value(f.build()));
    c["views"][0]["operations"][0]["schema"] = json!(" {\"type\":\"object\"}");
    fs::write(
        f.dir.path().join("catalog"),
        serde_json::to_vec(&c).unwrap(),
    )
    .unwrap();
    assert_ne!(first, value(f.build()));
}
#[test]
fn view_catalog_preview_uses_existing_bridge_index() {
    let f = Fixture::new(views(9));
    let b = Bridge::new(f.views.clone(), &f.pin()).unwrap();
    let caps: Capabilities = serde_json::from_value(f.caps.clone()).unwrap();
    let grants: Grants = serde_json::from_value(f.grants.clone()).unwrap();
    for page in 0..2 {
        let v = value(f.preview(&f.pin(), &page.to_string()));
        assert_eq!(v["root"], b.root());
        assert_eq!(v["index"], b.index(page, &caps, &grants, C, 1, 10).unwrap());
        assert_eq!(v["document_pin"], f.pin());
    }
}
#[test]
fn view_catalog_wrong_pin_and_malformed_tail_emit_no_output() {
    let f = Fixture::new(views(1));
    refused(f.preview("sha256:wrong", "0"));
    for name in ["catalog", "caps", "grants"] {
        f.save();
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(f.dir.path().join(name))
            .unwrap()
            .write_all(b" trailing junk")
            .unwrap();
        refused(f.preview(&f.pin(), "0"));
        if name == "catalog" {
            refused(f.build());
        }
    }
    f.save();
    let mut c = catalog(&f.views);
    c["views"][0]["open"] = json!("not supported");
    fs::write(
        f.dir.path().join("catalog"),
        serde_json::to_vec(&c).unwrap(),
    )
    .unwrap();
    refused(f.build());
}
#[test]
fn view_catalog_ungranted_expired_and_prerequisite_actions_stay_hidden() {
    let mut vs = views(4);
    vs[2].requires.insert("prepare".into());
    vs[3].operations[0].requires.insert("prepare".into());
    let mut action = vs[0].operations[0].clone();
    action.name = "view0.publish".into();
    action.kind = Kind::Act;
    action.requires.insert("prepare".into());
    vs[0].operations.push(action);
    let mut f = Fixture::new(vs);
    f.grants["entries"][0]["operations"] =
        json!(["view0.read", "view2.read", "view3.read", "view0.publish"]);
    f.save();
    let v = value(f.preview(&f.pin(), "0"));
    assert_eq!(v["index"], "# Views\n- /open view0 via view0.read\n");
    assert!(!v["index"].as_str().unwrap().contains("publish"));
    f.grants["entries"][0]["expires"] = json!(10);
    f.save();
    assert_eq!(value(f.preview(&f.pin(), "0"))["index"], "# Views\n");
    f.grants["entries"][0]["expires"] = json!(100);
    f.grants["epoch"] = json!(2);
    f.save();
    assert_eq!(value(f.preview(&f.pin(), "0"))["index"], "# Views\n");
}
#[test]
fn view_catalog_bounds_and_pagination_are_enforced() {
    let f = Fixture::new(views(9));
    let first = value(f.preview(&f.pin(), "0"));
    assert!(first["index"].as_str().unwrap().contains("index:1"));
    assert!(!first["index"].as_str().unwrap().contains("view8"));
    assert!(
        value(f.preview(&f.pin(), "1"))["index"]
            .as_str()
            .unwrap()
            .contains("view8")
    );
    refused(f.preview(&f.pin(), "2"));
    refused(f.preview(&f.pin(), &usize::MAX.to_string()));
    for mut vs in [views(0), views(129), views(1), views(1), views(128)] {
        if vs.len() == 1 {
            vs[0].operations[0].schema = vec![b'x'; 4097];
        }
        if vs.len() == 128 {
            for v in &mut vs {
                v.operations[0].schema = vec![b'x'; 4096];
            }
        }
        fs::write(
            f.dir.path().join("catalog"),
            serde_json::to_vec(&catalog(&vs)).unwrap(),
        )
        .unwrap();
        refused(f.build());
    }
    fs::write(f.dir.path().join("catalog"), vec![b' '; 1024 * 1024 + 1]).unwrap();
    refused(f.build());
    // The complete catalog is validated even if only its first page was requested.
    let mut vs = views(9);
    vs[8].operations[0].name = "local.shell".into();
    fs::write(
        f.dir.path().join("catalog"),
        serde_json::to_vec(&catalog(&vs)).unwrap(),
    )
    .unwrap();
    refused(f.preview(&f.pin(), "0"));
}
#[test]
fn view_catalog_preview_never_dispatches_or_rewrites_inputs() {
    let mut vs = views(1);
    vs[0].operations[0].schema = "https://127.0.0.1:1/never-fetch".into();
    vs[0].operations[0].label = "$(touch marker)".into();
    let f = Fixture::new(vs);
    let before: Vec<_> = ["catalog", "caps", "grants"]
        .map(|p| fs::read(f.dir.path().join(p)).unwrap())
        .into();
    let a = value(f.preview(&f.pin(), "0"));
    assert_eq!(a, value(f.preview(&f.pin(), "0")));
    let after: Vec<_> = ["catalog", "caps", "grants"]
        .map(|p| fs::read(f.dir.path().join(p)).unwrap())
        .into();
    assert_eq!(before, after);
    assert_eq!(fs::read_dir(f.dir.path()).unwrap().count(), 3);
    for verb in ["open", "act"] {
        refused(f.run(&[verb]));
    }
    // No supplied snapshot, time, identity or page is inferred from the environment.
    refused(f.run(&[
        "preview",
        "--catalog",
        "catalog",
        "--expected-pin",
        &f.pin(),
    ]));
    let source = include_str!("../src/view_catalog.rs");
    for forbidden in ["AdapterApi", ".open(", ".act(", "reqwest", "std::process"] {
        assert!(!source.contains(forbidden));
    }
}
