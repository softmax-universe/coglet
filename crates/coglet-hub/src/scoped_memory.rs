//! Synthetic composed runner only. Not linked into a release/service binary.
//! SQL, compiled guest execution and publication use real implementations; local
//! administrator authentication and durable RuntimeService WAL remain unqualified.
use crate::Store;
use coglet_memory::index::{Index, IndexedRecord, Origin, Provenance};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use coglet_runtime::{NativeEngine, Runtime, digest};
use iroh::{EndpointId, SecretKey};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{future::Future, path::PathBuf, time::Duration};
mod review_regressions;
mod tests;

type Gate<T> = std::result::Result<T, &'static str>;
const DENIED: &str = "permission_denied";
const WASM_PIN: &str = "1a3c64f9c93dde10a88ff3385070dd21a80ff7b751497854105fbc5ec02b72b8";

fn record(id: &str, owner: &str, scope: &str) -> IndexedRecord {
    IndexedRecord {
        id: id.into(),
        text: "synthetic blue moon".into(),
        revision: 1,
        provenance: Provenance {
            origin: Origin::Imported,
            source_id: format!("source-{owner}-{scope}"),
            source_generation: 1,
            owner_principal: owner.into(),
            scope: scope.into(),
        },
    }
}
fn query() -> Value {
    json!({"version":1,"command":{"op":"query","text":"moon blue","limit":8}})
}
fn initialize(store: &Store) {
    store.db.execute_batch("CREATE TABLE memory_sources(source TEXT PRIMARY KEY,target TEXT NOT NULL,owner TEXT NOT NULL,scope TEXT NOT NULL,generation INTEGER NOT NULL);
      CREATE TABLE memory_records(target TEXT,id TEXT,revision INTEGER,record TEXT NOT NULL,text TEXT NOT NULL,PRIMARY KEY(target,id,revision));
      CREATE TABLE memory_dependencies(target TEXT,source TEXT,owner TEXT,scope TEXT,generation INTEGER,PRIMARY KEY(target,source,generation));
      CREATE TABLE memory_grants(target TEXT,actor TEXT,source TEXT,owner TEXT,scope TEXT,purpose TEXT,source_generation INTEGER,generation INTEGER,expires INTEGER,PRIMARY KEY(target,actor,source,owner,scope,purpose));
      CREATE TABLE memory_intents(target TEXT,id TEXT,command TEXT NOT NULL,union_pin TEXT NOT NULL,grants TEXT NOT NULL,deadline INTEGER NOT NULL,PRIMARY KEY(target,id));
      CREATE TABLE memory_results(target TEXT,id TEXT,binding TEXT NOT NULL,candidates BLOB NOT NULL,PRIMARY KEY(target,id));
      CREATE TABLE memory_custody(target TEXT PRIMARY KEY,binding TEXT NOT NULL,pending INTEGER NOT NULL,union_pin TEXT NOT NULL,snapshot BLOB NOT NULL);
      CREATE TABLE memory_clock(id INTEGER PRIMARY KEY CHECK(id=1),high INTEGER NOT NULL);
      INSERT INTO memory_clock VALUES(1,10);").unwrap();
    for table in [
        "memory_sources",
        "memory_records",
        "memory_dependencies",
        "memory_intents",
        "memory_results",
    ] {
        for (operation, suffix) in [("UPDATE", "u"), ("DELETE", "d")] {
            store.db.execute_batch(&format!("CREATE TRIGGER {table}_{suffix} BEFORE {operation} ON {table} BEGIN SELECT RAISE(ABORT,'immutable'); END;")).unwrap();
        }
        let key = match table {
            "memory_sources" => "source=NEW.source",
            "memory_records" => "target=NEW.target AND id=NEW.id AND revision=NEW.revision",
            "memory_dependencies" => {
                "target=NEW.target AND source=NEW.source AND generation=NEW.generation"
            }
            _ => "target=NEW.target AND id=NEW.id",
        };
        store.db.execute_batch(&format!("CREATE TRIGGER {table}_i BEFORE INSERT ON {table} WHEN EXISTS(SELECT 1 FROM {table} WHERE {key}) BEGIN SELECT RAISE(ABORT,'immutable'); END;")).unwrap();
    }
}

struct Eligibility {
    hub: EndpointId,
    device: EndpointId,
    target: String,
    scope: Scope,
    grant: Grant,
}
impl Eligibility {
    fn check(&self, tx: &Transaction<'_>, now: u32) -> Gate<()> {
        Authority::authorize_runtime_in(
            tx,
            self.hub,
            self.device,
            &self.target,
            &self.scope,
            &self.grant,
            13,
            Some(u64::from(now)),
        )
        .map_err(|_| DENIED)
    }
    fn union(&self, tx: &Transaction<'_>, now: u32) -> Gate<(String, String)> {
        self.check(tx, now)?;
        let high: u32 = tx
            .query_row("SELECT high FROM memory_clock WHERE id=1", [], |r| r.get(0))
            .map_err(|_| DENIED)?;
        if now < high {
            return Err(DENIED);
        }
        let mut statement = tx.prepare("SELECT source,owner,scope,generation FROM memory_dependencies WHERE target=?1 ORDER BY source,generation").map_err(|_| DENIED)?;
        let rows = statement
            .query_map([&self.target], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, u32>(3)?,
                ))
            })
            .map_err(|_| DENIED)?;
        let mut dependencies = Vec::new();
        let mut grants = Vec::new();
        for row in rows {
            let (source, owner, scope, generation) = row.map_err(|_| DENIED)?;
            let bound: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM memory_sources WHERE source=?1 AND target=?2 AND owner=?3 AND scope=?4 AND generation=?5)", params![source,self.target,owner,scope,generation], |r| r.get(0)).map_err(|_| DENIED)?;
            let grant: Option<(u32,u32,u32)> = tx.query_row("SELECT source_generation,generation,expires FROM memory_grants WHERE target=?1 AND actor=?2 AND owner=?3 AND scope=?4 AND source=?5 AND purpose='query'", params![self.target,self.scope.actor,owner,scope,source], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|_| DENIED)?;
            let (sg, gg, expiry) = grant.ok_or(DENIED)?;
            if !bound || sg != generation || now >= expiry {
                return Err(DENIED);
            }
            dependencies.push(json!([source, owner, scope, generation]));
            grants.push(json!([source, gg, expiry]));
        }
        if dependencies.is_empty() {
            return Err(DENIED);
        }
        // Every successfully committed authorization observation advances the
        // durable clock floor, including publish and restore, not only compute.
        tx.execute("UPDATE memory_clock SET high=?1 WHERE id=1", [now])
            .map_err(|_| DENIED)?;
        Ok((
            digest(&serde_json::to_vec(&dependencies).unwrap()),
            serde_json::to_string(&grants).unwrap(),
        ))
    }
}

struct Fixture {
    root: tempfile::TempDir,
    store: Store,
    eligibility: Eligibility,
    now: u32,
    steps: usize,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("kernel.db");
        let store = Store::open(&path).unwrap();
        initialize(&store);
        let authority = Authority::open(&path).unwrap();
        let owner = SecretKey::from_bytes(&[1; 32]);
        let hub = SecretKey::from_bytes(&[2; 32]).public();
        let device = SecretKey::from_bytes(&[3; 32]).public();
        let target = format!("coglet:{}", owner.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(target.clone()),
            generation: 7,
            expires: 1000,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":13,"expires":1000,"methods":["hub.inbox"]});
        let signature = owner.sign(&signing::preimage("delegation", &statement).unwrap());
        let signed = json!({"statement":statement,"signer":owner.public().to_string(),"signature":hex::encode(signature.to_bytes())});
        authority
            .accept_delegation(hub, device, &target, &signed, || Some(10))
            .unwrap();
        let mut f = Self {
            root,
            store,
            eligibility: Eligibility {
                hub,
                device,
                target,
                scope,
                grant,
            },
            now: 10,
            steps: 0,
        };
        f.grant(1, 100);
        f
    }
    fn path(&self) -> PathBuf {
        self.root.path().join("kernel.db")
    }
    fn reopen(&mut self) {
        self.store = Store::open(self.path()).unwrap();
    }
    fn grant_in(store: &mut Store, generation: u32, expires: u32) -> Gate<()> {
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| DENIED)?;
        let old: Option<u32> = tx
            .query_row(
                "SELECT generation FROM memory_grants WHERE owner='owner'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| DENIED)?;
        if old.is_some_and(|old| generation <= old) {
            return Err(DENIED);
        }
        let hub = SecretKey::from_bytes(&[2; 32]).public();
        let target = format!("coglet:{}", SecretKey::from_bytes(&[1; 32]).public());
        tx.execute("INSERT INTO memory_grants VALUES(?1,?2,'source-owner-scope','owner','scope','query',1,?3,?4) ON CONFLICT(target,actor,source,owner,scope,purpose) DO UPDATE SET generation=excluded.generation,expires=excluded.expires", params![target,format!("hub:{hub}"),generation,expires]).map_err(|_| DENIED)?;
        crate::audit(
            &tx,
            json!({"method":"memory.grant","generation":generation,"outcome":"retained"}),
        )
        .map_err(|_| DENIED)?;
        tx.commit().map_err(|_| DENIED)
    }
    fn try_grant(&mut self, generation: u32, expires: u32) -> Gate<()> {
        Self::grant_in(&mut self.store, generation, expires)
    }
    fn grant(&mut self, generation: u32, expires: u32) {
        self.try_grant(generation, expires).unwrap();
    }
    fn second_grant(&mut self) {
        self.store
            .db
            .execute(
                "INSERT INTO memory_grants VALUES(?1,?2,'source-other-scope','other','scope','query',1,1,100)",
                params![self.eligibility.target, self.eligibility.scope.actor],
            )
            .unwrap();
    }
    fn local_write(&self, id: &str, text: &str) -> Value {
        let mut r = record(id, "owner", "scope");
        r.text = text.into();
        r.provenance.origin = Origin::Local;
        json!({"version":1,"command":{"op":"write","record":r,"expected_revision":null}})
    }
    fn install(&mut self, records: Vec<IndexedRecord>) -> Gate<Runner> {
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| DENIED)?;
        self.eligibility.check(&tx, self.now)?;
        let target = &self.eligibility.target;
        for record in &records {
            let p = &record.provenance;
            tx.execute(
                "INSERT INTO memory_sources VALUES(?1,?2,?3,?4,?5)",
                params![
                    p.source_id,
                    target,
                    p.owner_principal,
                    p.scope,
                    p.source_generation.to_string()
                ],
            )
            .map_err(|_| DENIED)?;
            tx.execute(
                "INSERT INTO memory_dependencies VALUES(?1,?2,?3,?4,?5)",
                params![
                    target,
                    p.source_id,
                    p.owner_principal,
                    p.scope,
                    p.source_generation.to_string()
                ],
            )
            .map_err(|_| DENIED)?;
            tx.execute(
                "INSERT INTO memory_records VALUES(?1,?2,?3,?4,?5)",
                params![
                    target,
                    record.id,
                    record.revision.to_string(),
                    serde_json::to_string(record).unwrap(),
                    record.text
                ],
            )
            .map_err(|_| DENIED)?;
        }
        let (union, _) = self.eligibility.union(&tx, self.now)?;
        tx.execute(
            "INSERT INTO memory_custody VALUES(?1,'',1,?2,X'')",
            params![target, union],
        )
        .map_err(|_| DENIED)?;
        crate::audit(
            &tx,
            json!({"method":"memory.install","target":target,"outcome":"pending"}),
        )
        .map_err(|_| DENIED)?;
        // Durable union BEFORE seed or runtime exists. A crash here refuses reopen.
        tx.commit().map_err(|_| DENIED)?;
        let runner = Runner::new(records, target);
        self.store
            .db
            .execute(
                "UPDATE memory_custody SET binding=?2,pending=0,snapshot=?3 WHERE target=?1",
                params![target, runner.binding(), runner.encode()],
            )
            .map_err(|_| DENIED)?;
        Ok(runner)
    }
    fn check_binding(&self, binding: &str) -> Gate<()> {
        let matches: bool = self.store.db.query_row("SELECT EXISTS(SELECT 1 FROM memory_custody WHERE target=?1 AND binding=?2 AND pending=0)",params![self.eligibility.target,binding],|r|r.get(0)).map_err(|_|DENIED)?;
        if matches { Ok(()) } else { Err(DENIED) }
    }
    fn compute(&mut self, runner: &mut Runner, id: &str, command: Value) -> Gate<()> {
        self.check_binding(&runner.binding())?;
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| DENIED)?;
        let (union, grants) = self.eligibility.union(&tx, self.now)?;
        let current: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM memory_custody WHERE target=?1 AND binding=?2 AND pending=0 AND union_pin=?3)",params![self.eligibility.target,runner.binding(),union],|r|r.get(0)).map_err(|_|DENIED)?;
        if !current {
            return Err(DENIED);
        }
        let old: Option<String> = tx
            .query_row(
                "SELECT command FROM memory_intents WHERE target=?1 AND id=?2",
                params![self.eligibility.target, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| DENIED)?;
        let command_bytes = serde_json::to_string(&command).unwrap();
        if let Some(old) = old {
            return if old == command_bytes {
                Ok(())
            } else {
                Err(DENIED)
            };
        }
        // Caller cannot choose a provenance label: writes must match the sole Store
        // source binding. Fixture models a locally approved write, NOT remote auth.
        if command["command"]["op"] == "write" {
            let record: IndexedRecord =
                serde_json::from_value(command["command"]["record"].clone()).map_err(|_| DENIED)?;
            let p = &record.provenance;
            let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM memory_sources WHERE source=?1 AND target=?2 AND owner=?3 AND scope=?4 AND generation=?5)",params![p.source_id,self.eligibility.target,p.owner_principal,p.scope,p.source_generation.to_string()],|r|r.get(0)).map_err(|_|DENIED)?;
            if !valid || p.origin != Origin::Local {
                return Err(DENIED);
            }
            tx.execute(
                "INSERT INTO memory_records VALUES(?1,?2,?3,?4,?5)",
                params![
                    self.eligibility.target,
                    record.id,
                    record.revision.to_string(),
                    serde_json::to_string(&record).unwrap(),
                    record.text
                ],
            )
            .map_err(|_| DENIED)?;
        }
        tx.execute(
            "INSERT INTO memory_intents VALUES(?1,?2,?3,?4,?5,90)",
            params![self.eligibility.target, id, command_bytes, union, grants],
        )
        .map_err(|_| DENIED)?;
        tx.execute(
            "UPDATE memory_custody SET pending=1 WHERE target=?1",
            [&self.eligibility.target],
        )
        .map_err(|_| DENIED)?;
        tx.execute("UPDATE memory_clock SET high=?1 WHERE id=1", [self.now])
            .map_err(|_| DENIED)?;
        crate::audit(&tx,json!({"method":"memory.admit","target":self.eligibility.target,"id":id,"outcome":"pending"})).map_err(|_|DENIED)?;
        tx.commit().map_err(|_| DENIED)?;
        // There is no runnable network/service handler and no publication here.
        runner.step(id, command);
        runner.replay();
        self.steps += 1;
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| DENIED)?;
        tx.execute(
            "INSERT INTO memory_results VALUES(?1,?2,?3,?4)",
            params![
                self.eligibility.target,
                id,
                runner.binding(),
                serde_json::to_vec(&runner.candidates()).unwrap()
            ],
        )
        .map_err(|_| DENIED)?;
        tx.execute(
            "UPDATE memory_custody SET binding=?2,pending=0,snapshot=?3 WHERE target=?1 AND pending=1",
            params![self.eligibility.target, runner.binding(), runner.encode()],
        )
        .map_err(|_| DENIED)?;
        crate::audit(&tx,json!({"method":"memory.commit","target":self.eligibility.target,"id":id,"outcome":"bound"})).map_err(|_|DENIED)?;
        tx.commit().map_err(|_| DENIED)
    }
    fn publish(&self, runner: &Runner, id: &str) -> Gate<Vec<String>> {
        // Independent transaction serializes authority, union, custody and final
        // local materialization. No buffer is handed to any external transport.
        let tx = self.store.db.unchecked_transaction().map_err(|_| DENIED)?;
        // Upgrade BEFORE reads to acquire the SQLite writer fence.
        tx.execute("UPDATE memory_clock SET high=high WHERE id=1", [])
            .map_err(|_| DENIED)?;
        let (union, grants) = self.eligibility.union(&tx, self.now)?;
        let intent: Option<(String, String, u32)> = tx
            .query_row(
                "SELECT union_pin,grants,deadline FROM memory_intents WHERE target=?1 AND id=?2",
                params![self.eligibility.target, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|_| DENIED)?;
        let (original_union, original_grants, deadline) = intent.ok_or(DENIED)?;
        if union != original_union || grants != original_grants || self.now >= deadline {
            return Err(DENIED);
        }
        let bound: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM memory_custody WHERE target=?1 AND binding=?2 AND pending=0 AND union_pin=?3)",params![self.eligibility.target,runner.binding(),union],|r|r.get(0)).map_err(|_|DENIED)?;
        if !bound {
            return Err(DENIED);
        }
        let candidates: Vec<u8> = tx
            .query_row(
                "SELECT candidates FROM memory_results WHERE target=?1 AND id=?2 AND binding=?3",
                params![self.eligibility.target, id, runner.binding()],
                |r| r.get(0),
            )
            .map_err(|_| DENIED)?;
        let candidates: Vec<Value> = serde_json::from_slice(&candidates).map_err(|_| DENIED)?;
        if candidates.len() > 8 {
            return Err(DENIED);
        }
        let mut output = Vec::new();
        for candidate in candidates {
            let text: Option<String> = tx
                .query_row(
                    "SELECT text FROM memory_records WHERE target=?1 AND id=?2 AND revision=?3",
                    params![
                        self.eligibility.target,
                        candidate["id"].as_str().ok_or(DENIED)?,
                        candidate["revision"].as_i64().ok_or(DENIED)?
                    ],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|_| DENIED)?;
            output.push(text.ok_or(DENIED)?);
        }
        tx.commit().map_err(|_| DENIED)?;
        Ok(output)
    }
    fn export(&self, _path: &str) -> Gate<()> {
        Err(DENIED)
    }
    fn restore(&mut self) -> Gate<Runner> {
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| DENIED)?;
        let (union, _) = self.eligibility.union(&tx, self.now)?;
        let (binding, snapshot): (String, Vec<u8>) = tx.query_row(
            "SELECT binding,snapshot FROM memory_custody WHERE target=?1 AND pending=0 AND union_pin=?2",
            params![self.eligibility.target,union],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|DENIED)?;
        if digest(&snapshot) != binding {
            return Err(DENIED);
        }
        let runner = Runner::decode(&snapshot)?;
        if runner.binding() != binding {
            return Err(DENIED);
        }
        tx.commit().map_err(|_| DENIED)?;
        Ok(runner)
    }
}

struct Runner {
    setup: Value,
    runtime: Runtime,
    wasm: Vec<u8>,
    files: Value,
    inbox: Vec<u8>,
    records: Vec<Value>,
}
impl Runner {
    fn new(records: Vec<IndexedRecord>, target: &str) -> Self {
        let wasm = std::fs::read(
            std::env::var("COGLET_MEMORY_WASM").expect("set qualified synthetic memory Wasm path"),
        )
        .unwrap();
        assert_eq!(digest(&wasm), WASM_PIN, "artifact pin changed");
        let cases: Value =
            serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["manifest"]["id"] = json!(target);
        setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
        let raw = hex::decode(
            setup["initial_files"]["/code/build/provenance.cbor"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut provenance: Value = coglet_types_current::decode_profile(&raw)
            .unwrap()
            .deserialized()
            .unwrap();
        // The shared no-effects fixture keeps its historical 0.1 build record
        // (ADR-0031: retained roots stay readable); re-encode it under the same
        // closed profile so the runtime admits it through its historical reader.
        assert_eq!(provenance["version"], "0.1");
        provenance["rewritten_sha256"] = json!(digest(&wasm));
        setup["initial_files"]["/code/build/provenance.cbor"] = json!(hex::encode(
            coglet_types_current::encode_profile(
                &coglet_types_current::Value::serialized(&provenance).unwrap()
            )
            .unwrap()
        ));
        setup["manifest"]["budgets"] = json!({"compute":100000000,"compute_mode":"wamr-2.4.3-fast-cumulative-v1","memory_pages":256,"wall_time_us":5000000,"max_events":16,"host_bytes":16000000});
        for field in [
            "required_capabilities",
            "exclusive_outputs",
            "subscriptions",
        ] {
            setup["manifest"][field] = json!([]);
        }
        setup["initial_files"]["/code/memory/seed.json"] = json!(hex::encode(
            Index::build(1, records).unwrap().encode().unwrap()
        ));
        let runtime = Runtime::from_fixture(&setup).unwrap();
        Self {
            files: setup["initial_files"].clone(),
            setup,
            runtime,
            wasm,
            inbox: Vec::new(),
            records: Vec::new(),
        }
    }
    fn binding(&self) -> String {
        // Full serialized runtime state plus exact retained chain: independently
        // retained Store pin detects consistent file-pair AND trace rollback.
        digest(&self.encode())
    }
    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"setup":self.setup,"runtime":self.runtime,
            "records":self.records,"files":self.files,"inbox":self.inbox}))
        .unwrap()
    }
    fn decode(bytes: &[u8]) -> Gate<Self> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| DENIED)?;
        let wasm = std::fs::read(std::env::var("COGLET_MEMORY_WASM").map_err(|_| DENIED)?)
            .map_err(|_| DENIED)?;
        if digest(&wasm) != WASM_PIN {
            return Err(DENIED);
        }
        Ok(Self {
            setup: value["setup"].clone(),
            runtime: serde_json::from_value(value["runtime"].clone()).map_err(|_| DENIED)?,
            records: serde_json::from_value(value["records"].clone()).map_err(|_| DENIED)?,
            files: value["files"].clone(),
            inbox: serde_json::from_value(value["inbox"].clone()).map_err(|_| DENIED)?,
            wasm,
        })
    }
    fn step(&mut self, original_id: &str, command: Value) {
        let n = self.records.len();
        let id = format!("{original_id:0>32}");
        let source = self.setup["manifest"]["id"].clone();
        let event = json!({"source":source,"seq":n,"logical_time":n,"kind":"memory.command","payload":command,"correlation_id":id});
        let row = json!({"index":n,"id":id,"sender":source,"event":event});
        let before = self.files["/data/inbox.jsonl"].clone();
        self.inbox.extend(serde_json::to_vec(&row).unwrap());
        self.inbox.push(b'\n');
        let mut inputs = self.setup["inputs"].clone();
        inputs["coglet"] = source.clone();
        inputs["step"] = json!(n);
        inputs["logical_time"] = json!(10 + n);
        inputs["budgets"] = self.setup["manifest"]["budgets"].clone();
        inputs["grants"] = json!([]);
        inputs["events"] = json!([{"source":source,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id}]);
        inputs["previous"] = self
            .records
            .last()
            .map(|r| r["record_hash"].clone())
            .unwrap_or(Value::Null);
        inputs["boundary"] = json!([{"actor":format!("hub:{}",SecretKey::from_bytes(&[2;32]).public()),"audit_id":id,"ticket":null,"method":"hub.inbox","target":source,"path":"/data/inbox.jsonl","before":before,"after":hex::encode(&self.inbox)}]);
        let mut engine =
            NativeEngine::new(self.wasm.clone(), &inputs["budgets"], 32000000, 262144).unwrap();
        let result = self.runtime.step(&inputs, &mut engine).unwrap();
        let journal = &result["journal"];
        assert_eq!(journal["status"], "committed", "{result}");
        assert!(journal["usage"]["compute"].as_u64().unwrap() > 0);
        for field in ["calls", "actions", "logs", "timers", "llm_requests"] {
            assert!(journal[field].as_array().unwrap().is_empty(), "{field}");
        }
        self.files = journal["output_files"].clone();
        self.records.push(journal.clone());
        println!(
            "compiled scoped step={n} compute={} output_hash={}",
            journal["usage"]["compute"], journal["output_hash"]
        );
    }
    fn candidates(&self) -> Vec<Value> {
        let bytes =
            hex::decode(self.files["/data/memory-candidates.json"].as_str().unwrap()).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        value["replies"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r["candidates"].as_array().unwrap().clone())
            .collect()
    }
    fn replay(&self) {
        let mut replay = Runtime::from_fixture(&self.setup).unwrap();
        let mut engine = NativeEngine::new(
            self.wasm.clone(),
            &self.setup["manifest"]["budgets"],
            32000000,
            262144,
        )
        .unwrap();
        let hashes = replay.replay(&self.records, &mut engine).unwrap();
        assert_eq!(hashes.len(), self.records.len());
        println!("scoped independent compiled replay hashes={hashes:?}");
    }
}
