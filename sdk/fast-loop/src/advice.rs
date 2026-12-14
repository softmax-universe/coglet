//! Lasting policy advice, independent of transient observations.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_ADVICE_CHARS: usize = 6_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advice {
    since: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AdviceReport {
    pub shown: Vec<String>,
    /// Factory-facing diagnostics; never injected as advice for the planner.
    pub dropped: Vec<String>,
    pub set_aside: Vec<String>,
}

impl Advice {
    /// Preserve the first version of unchanged text; deletion forgets its age.
    pub fn update(&mut self, statements: &[String], version: u64) {
        self.since.retain(|s, _| statements.contains(s));
        for s in statements.iter().filter(|s| advice_text(s).is_some()) {
            self.since.entry(s.clone()).or_insert(version);
        }
    }

    pub fn report(&self, statements: &[String], set_aside: &[String]) -> AdviceReport {
        let mut ranked: Vec<_> = statements
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((i, s, *self.since.get(s)?, advice_text(s)?)))
            .collect();
        ranked.sort_by_key(|(i, _, version, _)| (std::cmp::Reverse(*version), *i));
        let mut report = AdviceReport::default();
        let mut used = 0;
        for (_, statement, version, text) in ranked {
            if set_aside.contains(statement) {
                report.set_aside.push(statement.clone());
                continue;
            }
            let line = format!("For Logos (since version {version}): {text}");
            // Include the separator used when rendering multiple advice lines.
            let size = line.chars().count() + usize::from(!report.shown.is_empty());
            if size > MAX_ADVICE_CHARS - used {
                report.dropped.push(statement.clone());
            } else {
                used += size;
                report.shown.push(line);
            }
        }
        report
    }
}
fn advice_text(s: &str) -> Option<&str> {
    s.strip_prefix("For Logos:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_age_rewrite_delete_and_order() {
        let mut a = Advice::default();
        let old = "For Logos: old".to_string();
        a.update(std::slice::from_ref(&old), 1);
        let all = vec![
            old.clone(),
            "For Logos: new".into(),
            "For Logos: newer tie".into(),
        ];
        a.update(&all, 9);
        let report = a.report(&all, &[]);
        assert!(report.shown[0].contains("version 9): new"));
        assert!(report.shown[1].contains("newer tie"));
        assert!(report.shown[2].contains("version 1): old"));
        a.update(&[], 10);
        a.update(std::slice::from_ref(&old), 12);
        assert!(a.report(&[old], &[]).shown[0].contains("version 12"));
    }
    #[test]
    fn budget_counts_unicode_and_headers_and_reports_exclusions() {
        let mut a = Advice::default();
        let old = format!("For Logos: {}", "é".repeat(MAX_ADVICE_CHARS - 30));
        a.update(std::slice::from_ref(&old), 1);
        let aside = "For Logos: do not show".to_string();
        let all = vec![
            old.clone(),
            "For Logos: new advice".into(),
            aside.clone(),
            "unrelated".into(),
        ];
        a.update(&all, 2);
        let r = a.report(&all, std::slice::from_ref(&aside));
        assert_eq!(r.shown.len(), 1);
        assert_eq!(r.dropped, [old]);
        assert_eq!(r.set_aside, [aside]);
        assert!(r.shown.iter().map(|s| s.chars().count()).sum::<usize>() <= MAX_ADVICE_CHARS);
    }
}
