//! Guest-side Factory spawn workflow tests over real SQLite `0001.sql`.
use coglet_factory::{
    Object, Repository,
    spawn::{
        AUTHORITY_ID, OUTBOX_KIND, SpawnAuthority, SpawnBudgets, SpawnCode, SpawnProposal,
        SpawnRequest, SpawnResult, apply_code, apply_result, apply_submit, object_key,
        proposal_intent_id,
    },
};
use coglet_guest_rust::{HostError, database::DbHost};
use coglet_types::{
    DatabaseDbEnqueue, DatabaseDbEnqueued, DatabaseDbPage, DatabaseDbStatement, Value,
};

struct SqliteHost {
    db: rusqlite::Connection,
}

impl SqliteHost {
    fn new() -> Self {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        db.execute_batch(coglet_factory::SCHEMA_SQL).unwrap();
        Self { db }
    }

    fn seed_authority(&mut self, auth: &SpawnAuthority) {
        let mut repo = Repository::new(self);
        repo.create_object(&Object {
            id: AUTHORITY_ID.into(),
            object_type: "policy".into(),
            status: "active".into(),
            data_json: serde_json::to_string(auth).unwrap(),
            version: 1,
            created_at: 1,
            updated_at: 1,
        })
        .unwrap();
    }
}

impl DbHost for SqliteHost {
    fn db(&mut self, input: &[u8], output: &mut [u8]) -> i32 {
        if let Ok(req) =
            coglet_types::decode_typed::<DatabaseDbEnqueue>("database::db-enqueue", input)
        {
            let payload_cbor = coglet_types::encode_profile(&Value::Map(
                req.payload
                    .into_iter()
                    .map(|(k, v)| (Value::Text(k), v))
                    .collect(),
            ))
            .unwrap();
            self.db
                .execute(
                    "INSERT INTO outbox(intent_id, idempotency_key, kind, payload_cbor_hex, correlation_id, state, attempt, version)
                     VALUES(?1, ?2, ?3, ?4, ?5, 'pending', 0, 1)",
                    rusqlite::params![
                        req.intent_id,
                        req.idempotency_key,
                        req.kind,
                        hex::encode(payload_cbor),
                        req.correlation_id,
                    ],
                )
                .unwrap();
            let reply = DatabaseDbEnqueued {
                status: "enqueued".into(),
                intent_id: req.intent_id,
                duplicate: false,
            };
            let raw = reply.to_cbor().unwrap();
            output[..4].copy_from_slice(&(raw.len() as u32).to_be_bytes());
            output[4..4 + raw.len()].copy_from_slice(&raw);
            return 0;
        }
        let request: DatabaseDbStatement =
            coglet_types::decode_typed("database::db-statement", input).unwrap();
        let definition = coglet_factory::catalog::STATEMENTS
            .iter()
            .find(|s| s.id == request.statement)
            .unwrap();
        let params: Vec<rusqlite::types::Value> = request
            .params
            .into_iter()
            .map(|v| match v {
                Value::Null => rusqlite::types::Value::Null,
                Value::Text(s) => {
                    assert!(
                        s.len() <= 4096,
                        "coglet-db Cell::Text bound exceeded: {} bytes",
                        s.len()
                    );
                    s.into()
                }
                Value::Integer(n) => i64::try_from(i128::from(n)).unwrap().into(),
                _ => panic!("invalid param"),
            })
            .collect();
        let mut stmt = self.db.prepare(definition.sql).unwrap();
        let page = if request.mode == "write" {
            let affected = stmt.execute(rusqlite::params_from_iter(params)).unwrap() as u64;
            if definition.expected_affected.is_some_and(|n| n != affected) {
                return 4;
            }
            DatabaseDbPage {
                status: "page".into(),
                columns: vec![],
                rows: vec![],
                affected,
                revision: 0,
                next_cursor: Value::Null,
            }
        } else {
            let columns: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
            let mut cursor = stmt.query(rusqlite::params_from_iter(params)).unwrap();
            let mut rows = vec![];
            while let Some(row) = cursor.next().unwrap() {
                let mut cells = vec![];
                for i in 0..columns.len() {
                    cells.push(match row.get_ref(i).unwrap() {
                        rusqlite::types::ValueRef::Null => Value::Null,
                        rusqlite::types::ValueRef::Integer(n) => Value::Integer(n.into()),
                        rusqlite::types::ValueRef::Text(s) => {
                            Value::Text(std::str::from_utf8(s).unwrap().into())
                        }
                        _ => panic!("unexpected value"),
                    });
                }
                rows.push(cells);
            }
            DatabaseDbPage {
                status: "page".into(),
                columns,
                rows,
                affected: 0,
                revision: 0,
                next_cursor: Value::Null,
            }
        };
        let raw = page.to_cbor().unwrap();
        output[..4].copy_from_slice(&(raw.len() as u32).to_be_bytes());
        output[4..4 + raw.len()].copy_from_slice(&raw);
        0
    }
}

fn sample_request(ticket: &str, inline_wat: Option<&str>) -> SpawnRequest {
    SpawnRequest {
        ticket: ticket.into(),
        device: "b".repeat(64),
        name: "helper-coglet".into(),
        goal: "Process helper events".into(),
        operations: vec!["expression.set_expression".into()],
        resources: vec![],
        methods: vec![
            "manage.patch".into(),
            "hub.install".into(),
            "hub.start".into(),
            "hub.status".into(),
        ],
        budgets: SpawnBudgets {
            compute: 10_000,
            memory_pages: 2,
            wall_time_us: 2_000_000,
            max_events: 16,
            host_bytes: 65_536,
        },
        expires_at: 500,
        source_wat: inline_wat.map(str::to_owned),
    }
}

#[test]
fn two_stage_spawn_submit_code_outbox_and_terminal_result() {
    let mut host = SqliteHost::new();
    let coglet_a = format!("coglet:{}", "1".repeat(64));
    let provisioner = format!("hub:{}", "2".repeat(64));
    host.seed_authority(&SpawnAuthority {
        requesters: vec![coglet_a.clone()],
        provisioners: vec![provisioner.clone()],
        max_operations: 8,
        max_resources: 4,
    });

    let ticket = "aa".repeat(16);
    let req = sample_request(&ticket, None);
    let wat = "(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))";

    // Unauthorized requester fails closed.
    {
        let mut repo = Repository::new(&mut host);
        assert_eq!(
            apply_submit(&mut repo, &format!("coglet:{}", "9".repeat(64)), &req, 100),
            Err(HostError::InvalidArgument)
        );
    }

    // Step 1: Coglet A submits spawn ticket -> queued (no outbox row yet).
    {
        let mut repo = Repository::new(&mut host);
        let rec = apply_submit(&mut repo, &coglet_a, &req, 100).unwrap();
        assert_eq!(rec.state, "queued");
        // Identical retry is idempotent; conflicting request returns Conflict.
        assert_eq!(apply_submit(&mut repo, &coglet_a, &req, 101).unwrap(), rec);
        let mut conflict = req.clone();
        conflict.goal = "different".into();
        assert_eq!(
            apply_submit(&mut repo, &coglet_a, &conflict, 101),
            Err(HostError::Conflict)
        );
    }
    let outbox_count: i64 = host
        .db
        .query_row("SELECT COUNT(*) FROM outbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(outbox_count, 0);

    // Step 2: Factory attaches generated WAT -> proposed + durable factory.spawn_proposal outbox row!
    {
        let mut repo = Repository::new(&mut host);
        let rec = apply_code(
            &mut repo,
            &coglet_a,
            &SpawnCode {
                owner: coglet_a.clone(),
                ticket: ticket.clone(),
                source_wat: wat.into(),
            },
            110,
        )
        .unwrap();
        assert_eq!(rec.state, "proposed");
    }
    let (intent_id, kind, payload_hex): (String, String, String) = host
        .db
        .query_row(
            "SELECT intent_id, kind, payload_cbor_hex FROM outbox WHERE state='pending'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(intent_id, proposal_intent_id(&coglet_a, &ticket));
    assert_eq!(kind, OUTBOX_KIND);
    let decoded = coglet_types::decode_profile(&hex::decode(payload_hex).unwrap()).unwrap();
    let proposal_json = decoded
        .as_map()
        .unwrap()
        .iter()
        .find_map(|(k, v)| {
            (k.as_text() == Some("proposal_json"))
                .then(|| v.as_text())
                .flatten()
        })
        .unwrap();
    let proposal: SpawnProposal = serde_json::from_str(proposal_json).unwrap();
    assert_eq!(proposal.owner, coglet_a);
    assert_eq!(proposal.ticket, ticket);
    assert_eq!(proposal.source_wat, wat);

    // Unauthorized sender cannot report spawn_result.
    let coglet_z = format!("coglet:{}", "c".repeat(64));
    let rev = "d".repeat(64);
    let res = SpawnResult {
        owner: coglet_a.clone(),
        ticket: ticket.clone(),
        status: "running".into(),
        coglet_id: Some(coglet_z.clone()),
        revision: Some(rev.clone()),
        reason: None,
    };
    {
        let mut repo = Repository::new(&mut host);
        assert_eq!(
            apply_result(&mut repo, &coglet_a, &res, 120),
            Err(HostError::InvalidArgument)
        );
        // Authorized provisioner reports terminal running outcome.
        let done = apply_result(&mut repo, &provisioner, &res, 120).unwrap();
        assert_eq!(done.state, "running");
        assert_eq!(done.coglet_id.as_deref(), Some(coglet_z.as_str()));
        assert_eq!(done.revision.as_deref(), Some(rev.as_str()));
        // Exact retry is idempotent; conflicting terminal result returns Conflict.
        assert_eq!(
            apply_result(&mut repo, &provisioner, &res, 121).unwrap(),
            done
        );
        assert_eq!(
            apply_result(
                &mut repo,
                &provisioner,
                &SpawnResult {
                    owner: coglet_a.clone(),
                    ticket: ticket.clone(),
                    status: "failed".into(),
                    coglet_id: None,
                    revision: None,
                    reason: Some("late".into()),
                },
                122,
            ),
            Err(HostError::Conflict)
        );
    }

    // Semantic event was recorded for the spawned coglet.
    let ev_type: String = host
        .db
        .query_row(
            "SELECT event_type FROM events WHERE object_id=?1",
            [object_key(&coglet_a, &ticket)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_type, "factory.spawn.running");
}

#[test]
fn deadline_expiry_and_forbidden_methods_fail_closed() {
    let mut host = SqliteHost::new();
    let coglet_a = format!("coglet:{}", "1".repeat(64));
    let coglet_b = format!("coglet:{}", "3".repeat(64));
    let provisioner = format!("hub:{}", "2".repeat(64));
    host.seed_authority(&SpawnAuthority {
        requesters: vec![coglet_a.clone(), coglet_b.clone()],
        provisioners: vec![provisioner],
        max_operations: 8,
        max_resources: 4,
    });

    // `hub.provision`, malformed capability names, and >65536 memory pages fail closed.
    let mut bad = sample_request(&"bb".repeat(16), None);
    bad.methods.push("hub.provision".into());
    let mut bad_cap = sample_request(&"b1".repeat(16), None);
    bad_cap.operations = vec!["1bad..op".into()];
    let mut bad_pages = sample_request(&"b2".repeat(16), None);
    bad_pages.budgets.memory_pages = 65_537;
    {
        let mut repo = Repository::new(&mut host);
        assert_eq!(
            apply_submit(&mut repo, &coglet_a, &bad, 100),
            Err(HostError::InvalidArgument)
        );
        assert_eq!(
            apply_submit(&mut repo, &coglet_a, &bad_cap, 100),
            Err(HostError::InvalidArgument)
        );
        assert_eq!(
            apply_submit(&mut repo, &coglet_a, &bad_pages, 100),
            Err(HostError::InvalidArgument)
        );
    }

    // Cross-owner hijacking: co-requester B cannot attach code to A's queued ticket.
    let ticket = "cc".repeat(16);
    let req = sample_request(&ticket, None);
    {
        let mut repo = Repository::new(&mut host);
        apply_submit(&mut repo, &coglet_a, &req, 100).unwrap();
        assert_eq!(
            apply_code(
                &mut repo,
                &coglet_b,
                &SpawnCode {
                    owner: coglet_a.clone(),
                    ticket: ticket.clone(),
                    source_wat: "(module)".into(),
                },
                105,
            ),
            Err(HostError::InvalidArgument)
        );
        // Attaching code past `expires_at` transitions to terminal failed + appends semantic event.
        let expired = apply_code(
            &mut repo,
            &coglet_a,
            &SpawnCode {
                owner: coglet_a.clone(),
                ticket: ticket.clone(),
                source_wat: "(module)".into(),
            },
            500,
        )
        .unwrap();
        assert_eq!(expired.state, "failed");
        assert_eq!(expired.failure.as_deref(), Some("deadline_exceeded"));
    }
    let outbox_count: i64 = host
        .db
        .query_row("SELECT COUNT(*) FROM outbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(outbox_count, 0);
    let ev_type: String = host
        .db
        .query_row(
            "SELECT event_type FROM events WHERE object_id=?1",
            [object_key(&coglet_a, &ticket)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_type, "factory.spawn.failed");

    // Large inline WAT (> 5 KB) fits under coglet-db's 4096-byte Cell::Text bound
    // because raw WAT flows only via outbox and objects store only its SHA-256 hash.
    let large_wat = format!("(module ;; {}\n)", "x".repeat(5000));
    let big_req = sample_request(&"dd".repeat(16), Some(&large_wat));
    {
        let mut repo = Repository::new(&mut host);
        let rec = apply_submit(&mut repo, &coglet_a, &big_req, 120).unwrap();
        assert_eq!(rec.state, "proposed");
        assert!(rec.source_wat_sha256.is_some());
    }
}
