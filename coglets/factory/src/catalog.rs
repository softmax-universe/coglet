//! Deployment catalog data, never SQL accepted from a guest call.
//! Host approval pins these exact types, names, SQL and unique ordering.

/// Bounded installed habit catalog. The embedding admits retained proposals using
/// its existing installation authority, and supplies current SetAside rule IDs.
/// No SQL statement or host effect is synthesized by habit compilation.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HabitCatalog {
    pub habits: Vec<super::capability::SkillHabit>,
}
impl HabitCatalog {
    /// Invoke the slow planner exactly once if no unique habit matches. Ambiguous
    /// matches abstain rather than choosing effects by catalog insertion order.
    pub fn decide<T>(
        &self,
        request: &super::capability::HabitRequest,
        state: &serde_json::Value,
        set_aside: &[String],
        slow_planner: impl FnOnce() -> T,
    ) -> std::result::Result<super::capability::HabitRun, T> {
        if self.habits.len() > 16 {
            return Err(slow_planner());
        }
        let mut matches = self
            .habits
            .iter()
            .filter_map(|h| h.decide(request, state, set_aside));
        match (matches.next(), matches.next()) {
            (Some(run), None) => Ok(run),
            _ => Err(slow_planner()),
        }
    }
}
#[derive(Clone, Copy)]
pub struct Statement {
    pub id: &'static str,
    pub sql: &'static str,
    pub mode: &'static str,
    pub expected_affected: Option<u64>,
    pub parameters: &'static [&'static str],
    pub columns: &'static [(&'static str, &'static str)],
    pub table: &'static str,
    pub read_dependencies: &'static [&'static str],
    pub order: &'static [&'static str],
}
const OBJECT_COLUMNS: &[(&str, &str)] = &[
    ("id", "text"),
    ("type", "text"),
    ("status", "text"),
    ("data_json", "text"),
    ("version", "int64"),
    ("created_at", "int64"),
    ("updated_at", "int64"),
];
pub const STATEMENTS: &[Statement] = &[
    Statement {
        id: "relations_create",
        sql: "INSERT INTO relations(id, source_id, target_id, type, data_json, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        mode: "write",
        expected_affected: Some(1),
        parameters: &["text", "text", "text", "text", "text", "int64"],
        columns: &[],
        table: "relations",
        read_dependencies: &["objects"],
        order: &[],
    },
    Statement {
        id: "objects_query",
        sql: "SELECT id, type, status, data_json, version, created_at, updated_at FROM objects WHERE type=?1 AND status=?2 ORDER BY id",
        mode: "read",
        expected_affected: None,
        parameters: &["text", "text"],
        columns: OBJECT_COLUMNS,
        table: "objects",
        read_dependencies: &[],
        order: &["id"],
    },
    Statement {
        id: "relations_get",
        sql: "SELECT id, source_id, target_id, type, data_json, version FROM relations WHERE source_id=?1 AND type=?2 ORDER BY id",
        mode: "read",
        expected_affected: None,
        parameters: &["text", "text"],
        columns: &[
            ("id", "text"),
            ("source_id", "text"),
            ("target_id", "text"),
            ("type", "text"),
            ("data_json", "text"),
            ("version", "int64"),
        ],
        table: "relations",
        read_dependencies: &[],
        order: &["id"],
    },
    Statement {
        id: "objects_get",
        sql: "SELECT id, type, status, data_json, version, created_at, updated_at FROM objects WHERE id=?1 ORDER BY id",
        mode: "read",
        expected_affected: None,
        parameters: &["text"],
        columns: OBJECT_COLUMNS,
        table: "objects",
        read_dependencies: &[],
        order: &["id"],
    },
    Statement {
        id: "objects_update",
        sql: "UPDATE objects SET status=?1, data_json=?2, updated_at=?3, version=version+1 WHERE id=?4 AND version=?5",
        mode: "write",
        expected_affected: Some(1),
        parameters: &["text", "text", "int64", "text", "int64"],
        columns: &[],
        table: "objects",
        read_dependencies: &[],
        order: &[],
    },
    Statement {
        id: "events_append",
        sql: "INSERT INTO events(id, object_id, event_type, payload_json, created_at, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        mode: "write",
        expected_affected: Some(1),
        parameters: &["text", "nullable_text", "text", "text", "int64", "int64"],
        columns: &[],
        table: "events",
        read_dependencies: &["objects"],
        order: &[],
    },
    Statement {
        id: "objects_create",
        sql: "INSERT INTO objects(id, type, status, data_json, version, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        mode: "write",
        expected_affected: Some(1),
        parameters: &["text", "text", "text", "text", "int64", "int64", "int64"],
        columns: &[],
        table: "objects",
        read_dependencies: &[],
        order: &[],
    },
    Statement {
        id: "work_queue_get",
        sql: "SELECT task_id, state, priority, lease_owner, lease_until, attempt, version FROM work_queue WHERE task_id=?1 ORDER BY task_id",
        mode: "read",
        expected_affected: None,
        parameters: &["text"],
        columns: &[
            ("task_id", "text"),
            ("state", "text"),
            ("priority", "int64"),
            ("lease_owner", "nullable_text"),
            ("lease_until", "nullable_int64"),
            ("attempt", "int64"),
            ("version", "int64"),
        ],
        table: "work_queue",
        read_dependencies: &[],
        order: &["task_id"],
    },
];
