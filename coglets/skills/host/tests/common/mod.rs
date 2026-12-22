//! Shared fixtures for the host integration tests.
#![allow(dead_code)]

use coglet_skills::{
    ScopeProfile, SkillKind, SkillOrigin, SkillPath, SkillRecord, SkillStatus, SkillStore,
    SkillsEngine,
};

pub fn rec(path: &str, deps: &[&str]) -> SkillRecord {
    let sp = SkillPath::parse(path).unwrap();
    SkillRecord {
        path: path.to_owned(),
        canonical_path: sp.canonical_path().to_owned(),
        category: sp.category().to_owned(),
        title: format!("Title {}", sp.canonical_path().replace('/', " ")),
        description: format!("does {} things", sp.canonical_path().replace('/', " ")),
        tags: vec![],
        kind: SkillKind::Recipe,
        params_schema: serde_json::json!({"type":"object","properties":{}}),
        scope: ScopeProfile::default(),
        optional_ops: vec![],
        deps: deps.iter().map(|d| (*d).to_owned()).collect(),
        origin: SkillOrigin::Local,
        status: SkillStatus::Active,
        revision: 1,
        code_sha256: None,
        runtime_target: None,
        inline_payload: Some("payload".into()),
    }
}

pub fn put<S: SkillStore>(s: &mut S, path: &str, deps: &[&str]) {
    SkillsEngine::new()
        .put_skill(s, rec(path, deps), None)
        .unwrap();
}
