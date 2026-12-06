//! In-memory transport observations for the original dispatch attempt. Recording
//! never supplies a reply, mutates authority or performs diagnostic disk I/O.
use super::*;
use std::pin::Pin;

pub(super) struct ObservedReceiver {
    pub(super) handler: DeviceHandler,
    observations: Mutex<Vec<Value>>,
}
impl ObservedReceiver {
    pub(super) fn new(handler: DeviceHandler) -> Self {
        Self {
            handler,
            observations: Mutex::new(Vec::new()),
        }
    }
    fn record(&self, request: &Value, result: Option<Value>, elapsed: Option<u128>) {
        self.observations
            .lock()
            .unwrap()
            .push(json!({"request":request,
            "result":result,"elapsed_micros":elapsed}));
    }
    pub(super) fn observations(&self) -> Vec<Value> {
        self.observations.lock().unwrap().clone()
    }
}
impl OperationHandler for ObservedReceiver {
    fn publication(
        &self,
        context: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn coglet_proto::transport::ReplyPublication>> {
        self.handler.publication(context, request, reply)
    }
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.record(&request, None, None);
            let start = std::time::Instant::now();
            let result = self.handler.handle(context, request.clone()).await;
            self.record(
                &request,
                Some(result.clone()),
                Some(start.elapsed().as_micros()),
            );
            result
        })
    }
    fn handle_manage<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
        stream: coglet_proto::transport::ManageStream<'a>,
    ) -> Pin<
        Box<
            dyn std::future::Future<Output = Result<Value, coglet_proto::transport::ManageError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.record(&request, None, None);
            let start = std::time::Instant::now();
            let result = self
                .handler
                .handle_manage(context, request.clone(), stream)
                .await;
            let retained = match &result {
                Ok(value) => json!({"ok":value}),
                Err(error) => json!({"error":format!("{error:?}")}),
            };
            self.record(&request, Some(retained), Some(start.elapsed().as_micros()));
            result
        })
    }
}

pub(super) fn retain(
    root: &Path,
    db: &rusqlite::Connection,
    receiver: &ObservedReceiver,
    operation: &str,
    result: &coglet_hub::Result<Value>,
    signer_calls: usize,
) {
    let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") else {
        return;
    };
    let path = std::path::PathBuf::from(evidence).join("same-owner-dispatch");
    std::fs::create_dir_all(&path).unwrap();
    // Selected public control rows, never raw authority DB, private keys or data.
    let mut tables = serde_json::Map::new();
    for table in [
        "promotion_dispatch_signing_v1",
        "promotion_dispatch_attempts",
        "promotion_dispatch_receipts",
        "promotion_state",
        "promotion_signing_reservations",
        "audit",
    ] {
        let mut query = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let names: Vec<String> = query
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let rows: Vec<Value> = query
            .query_map([], |row| {
                let mut out = serde_json::Map::new();
                for (index, name) in names.iter().enumerate() {
                    use rusqlite::types::ValueRef;
                    let value = match row.get_ref(index)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(value) => json!({"integer":value.to_string()}),
                        ValueRef::Real(value) => json!({"real":value.to_string()}),
                        ValueRef::Text(value) => json!({"text_hex":hex::encode(value)}),
                        ValueRef::Blob(value) => json!({"blob_hex":hex::encode(value)}),
                    };
                    out.insert(name.clone(), value);
                }
                Ok(Value::Object(out))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        tables.insert(table.into(), json!(rows));
    }
    let device = rusqlite::Connection::open(root.join("device.db")).unwrap();
    let applied: Option<String> = device
        .query_row(
            "SELECT receipt FROM proto_patch_operations WHERE operation_id=?1",
            [operation],
            |row| row.get(0),
        )
        .optional()
        .unwrap();
    write(
        &path.join("dispatch.json"),
        &json!({"operation":operation,
        "outcome":format!("{result:?}"),"signer_calls":signer_calls,
        "receiver":receiver.observations(),"hub":tables,"device_applied":applied,
        "limitation":"post-outcome diagnostic reads; no retry/reconciliation or claim to explain older uninstrumented failure"}),
    );
}
use rusqlite::OptionalExtension;
