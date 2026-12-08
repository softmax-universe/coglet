//! Bounded trusted-local Factory transport over the EXISTING immutable inbox,
//! compiled guest and DB/WAL coordinator. No draft ticket network operations.
use super::*;
use coglet_db::{Catalog, Database, Grants, Pins};
use coglet_runtime::{
    RuntimeService,
    database::{DatabaseStep, Deployment},
};
use serde_json::json;

/// Provisioned by the embedding host. Own no signing or promotion capability.
/// The caller must serialize this Factory runtime/DB owner and run on a blocking
/// worker. Migration, authenticated source provisioning and scheduling stay with
/// the embedding; this adapter never guesses them or changes source policy.
pub struct LocalFactoryGuest<'a, E: coglet_engine::Engine> {
    pub runtime: &'a mut RuntimeService,
    pub db: &'a mut Database,
    pub engine: &'a E,
    pub catalog: &'a Catalog,
    pub deployment: &'a FactoryDeployment,
    pub grants: &'a [String],
    pub inbox_actor: &'a str,
    pub runtime_bytes: u32,
    pub stack_bytes: u32,
}
impl<E: coglet_engine::Engine> LocalFactoryGuest<'_, E> {
    /// Admit once, consume through the normal compiled guest path and read its
    /// exact committed source/seq receipt. Retries use the original immutable
    /// message, not a renewed sequence, ticket deadline or provisional return.
    pub fn command(&mut self, ticket: &str, command: &Value) -> Result<Value> {
        super::super::super::checked("correlation-id", &json!(ticket))?;
        self.db
            .check_factory_ticket_source(&self.deployment.source)
            .map_err(|_| Error::Denied)?;
        let (trace, now, before) = self
            .runtime
            .database_application_inbox(self.db, &self.deployment.manifest, &self.deployment.code)
            .map_err(|_| Error::Denied)?;
        let payload = json!({"owner":self.deployment.source,"ticket":ticket,"command":command});
        let encoded = serde_json::to_vec(&payload)?;
        if encoded.len() > 16_384 {
            return Err(Error::Full);
        }
        // Reads observe current committed state, not the first historical Result
        // receipt. Mutation identity remains stable across lost replies/reopen.
        let identity = if command == &json!({"op":"result"}) {
            serde_json::to_vec(&(&payload, before.as_ref().map_or(0, String::len)))?
        } else {
            encoded
        };
        let mut id = hash(&identity)[..32].to_owned();
        let mut inbox = match &before {
            Some(s) => String::from_utf8(hex::decode(s).map_err(|_| Error::Invalid)?)
                .map_err(|_| Error::Invalid)?,
            None => String::new(),
        };
        let mut count = 0u64;
        let mut high = 0u64;
        let mut found = None;
        let mut pending_read = None;
        for line in inbox.lines() {
            count += 1;
            if count > 1024 || line.len() > 32_768 {
                return Err(Error::Full);
            }
            let m: Value = serde_json::from_str(line)?;
            if m["event"]["source"] == self.deployment.source {
                let seq = m["event"]["seq"].as_u64().ok_or(Error::Invalid)?;
                high = high.max(seq);
                // Admission already lengthened the inbox before a lost cut.
                // Reuse its last unconsumed read, not a second observation ID.
                if command == &json!({"op":"result"})
                    && m["sender"] == self.deployment.source
                    && m["event"]["kind"] == "factory.ticket"
                    && m["event"]["payload"] == payload
                {
                    pending_read = Some((
                        m["id"].as_str().ok_or(Error::Invalid)?.to_owned(),
                        seq,
                        count,
                    ));
                }
                if m["id"] == id {
                    if m["sender"] != self.deployment.source || m["event"]["payload"] != payload {
                        return Err(Error::Denied);
                    }
                    found = Some((seq, count));
                }
            }
        }
        if let Some((original, seq, at)) = pending_read
            && at == count
            && self
                .db
                .factory_ticket_event(&self.deployment.source, seq)
                .is_err()
        {
            id = original;
            found = Some((seq, at));
        }
        let next_trace = json!(hash(format!("factory-segment:{id}").as_bytes())[..32]);
        let seq =
            if let Some((seq, at)) = found {
                if let Ok(raw) = self.db.factory_ticket_event(&self.deployment.source, seq) {
                    let (_, record): (String, Value) = serde_json::from_str(&raw)?;
                    return Ok(record);
                }
                // If admission committed before the segment cut, complete only that
                // same cut. A consumed older message requires no new guest execution.
                if at == count && trace != next_trace {
                    self.runtime
                        .start_segment(&next_trace)
                        .map_err(|_| Error::Denied)?;
                }
                seq
            } else {
                if count >= 1024 {
                    return Err(Error::Full);
                }
                let seq = high.checked_add(1).ok_or(Error::Full)?;
                let event = json!({"source":self.deployment.source,"seq":seq,"logical_time":now,
                "kind":"factory.ticket","correlation_id":id,"payload":payload});
                let message =
                    json!({"index":count,"id":id,"sender":self.deployment.source,"event":event});
                inbox.push_str(&serde_json::to_string(&message)?);
                inbox.push('\n');
                if inbox.len() > 1_048_576 {
                    return Err(Error::Full);
                }
                self.runtime.seal_boundary(&trace, now, &[json!({
                "actor":self.inbox_actor,"audit_id":id,"ticket":null,"method":"hub.inbox",
                "target":self.deployment.manifest["id"],"path":"/data/inbox.jsonl",
                "before":before,"after":hex::encode(inbox.as_bytes())
            })]).map_err(|_| Error::Denied)?;
                self.runtime
                    .start_segment(&next_trace)
                    .map_err(|_| Error::Denied)?;
                seq
            };
        let wasm = hex::decode(
            self.deployment
                .code
                .get("/code/bin/step.wasm")
                .ok_or(Error::Invalid)?,
        )
        .map_err(|_| Error::Invalid)?;
        for _ in 0..32 {
            if self
                .db
                .factory_ticket_event(&self.deployment.source, seq)
                .is_ok()
            {
                break;
            }
            let (schema_version, schema_hash) =
                self.db.schema_pin().map_err(|_| Error::Unavailable)?;
            let pins = Pins {
                code_hash: hash(&wasm),
                schema_version,
                schema_hash,
                catalog_hash: self.catalog.digest().map_err(|_| Error::Invalid)?,
                grants: Grants {
                    read: self.grants.iter().any(|g| g == "db.read"),
                    write: self.grants.iter().any(|g| g == "db.write"),
                },
                intent_kinds: self
                    .grants
                    .iter()
                    .filter(|g| g.starts_with("factory."))
                    .cloned()
                    .collect(),
            };
            let context = json!({"trace_id":next_trace,"logical_time":now,"seed":7,
                "budgets":self.deployment.manifest["budgets"],"grants":self.grants,"boundary":[]});
            let result = self
                .runtime
                .run_next_database(
                    &context,
                    DatabaseStep {
                        engine: self.engine,
                        code: &wasm,
                        deployment: Deployment {
                            manifest: &self.deployment.manifest,
                            grants: self.grants,
                            pins,
                        },
                        db: self.db,
                        catalog: self.catalog,
                        runtime_bytes: self.runtime_bytes,
                        stack_bytes: self.stack_bytes,
                        gate: None,
                    },
                )
                .map_err(|_| Error::Unavailable)?
                .ok_or(Error::Denied)?;
            if result["journal"]["status"] != "committed" {
                return Err(Error::Denied);
            }
        }
        self.runtime
            .verify_database(self.db)
            .map_err(|_| Error::Denied)?;
        let raw = self
            .db
            .factory_ticket_event(&self.deployment.source, seq)
            .map_err(|_| Error::Denied)?;
        let (_, record): (String, Value) = serde_json::from_str(&raw)?;
        Ok(record)
    }
}
