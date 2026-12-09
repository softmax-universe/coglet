use super::*;
use crate::mcp_gateway::{NodePolicy, ServerPolicy, UpstreamResponse};
use std::{collections::BTreeMap, sync::mpsc, thread};

const WAIT: Duration = Duration::from_secs(5);

struct ReinitializingVendor {
    reinitializing: mpsc::Sender<()>,
    queued_call: Mutex<mpsc::Receiver<()>>,
    tool_calls: Mutex<Vec<Option<String>>>,
}

impl VendorSessions for ReinitializingVendor {
    fn create_session(&self, _: &SessionSpec) -> Result<VendorSession, VendorError> {
        Ok(VendorSession {
            session_id: "vendor-session".into(),
            mcp_url: "https://vendor.test/mcp".into(),
        })
    }

    fn delete_session(&self, _: &str) -> Result<(), VendorError> {
        Ok(())
    }

    fn forward(
        &self,
        _: &VendorSession,
        request: UpstreamRequest,
    ) -> Result<UpstreamResponse, VendorError> {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let (status, session) = match body["method"].as_str().unwrap() {
            "initialize" if body["id"] == 1 => (200, Some("session-a")),
            "initialize" => {
                self.reinitializing.send(()).unwrap();
                lock(&self.queued_call).recv_timeout(WAIT).unwrap();
                (200, Some("session-b"))
            }
            "tools/call" => {
                let status = if request.mcp_session_id.as_deref() == Some("session-b") {
                    200
                } else {
                    404
                };
                lock(&self.tool_calls).push(request.mcp_session_id);
                (status, None)
            }
            method => panic!("unexpected method {method}"),
        };
        Ok(UpstreamResponse {
            status,
            content_type: Some("application/json".into()),
            mcp_session_id: session.map(str::to_owned),
            body: serde_json::to_vec(&json!({"jsonrpc":"2.0","id":body["id"],"result":{}}))
                .unwrap(),
        })
    }
}

fn request(token: &str, session: Option<&str>, body: Value) -> GatewayRequest {
    let mut headers = vec![
        ("authorization".into(), format!("Bearer {token}")),
        ("content-type".into(), "application/json".into()),
    ];
    if let Some(session) = session {
        headers.push(("mcp-session-id".into(), session.into()));
    }
    GatewayRequest {
        method: "POST".into(),
        headers,
        body: serde_json::to_vec(&body).unwrap(),
    }
}

#[test]
fn queued_old_session_call_cannot_forward_or_clear_reinitialized_session() {
    let (reinitializing, reinitializing_rx) = mpsc::channel();
    let (queued_call, queued_call_rx) = mpsc::channel();
    let vendor = Arc::new(ReinitializingVendor {
        reinitializing,
        queued_call: Mutex::new(queued_call_rx),
        tool_calls: Mutex::new(Vec::new()),
    });
    let gateway = Gateway::new(
        GatewayPolicy {
            nodes: BTreeMap::from([("node".into(), NodePolicy::from_credential("credential"))]),
            servers: BTreeMap::from([(
                "gmail".into(),
                ServerPolicy {
                    required_arguments: Default::default(),
                    toolkit: "gmail".into(),
                    vendor_user_id: "user".into(),
                    reviewed_tools: BTreeSet::from(["GOOD".into()]),
                    accounts: vec![AccountBinding {
                        id: "work".into(),
                        label: "Work".into(),
                        connected_account_id: "vendor-account".into(),
                    }],
                    nodes: BTreeSet::from(["node".into()]),
                },
            )]),
        },
        vendor.clone(),
        GatewayConfig::new("https://hub.test/mcp/v1/gateway"),
        Some(Arc::new(|| 1)),
    )
    .unwrap();
    let grant = gateway
        .issue_lease(
            "credential",
            &LeaseRequest {
                adapter: ADAPTER_NAME.into(),
                server: "gmail".into(),
                account: Some("work".into()),
            },
        )
        .unwrap();
    let token = &grant.secrets[0];
    let initialize = |id| {
        request(
            token,
            None,
            json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{}}),
        )
    };
    let call = |session| {
        request(
            token,
            Some(session),
            json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{"name":"GOOD","arguments":{}}
            }),
        )
    };

    let initial = gateway.handle_gateway(initialize(1)).unwrap();
    assert_eq!(initial.mcp_session_id.as_deref(), Some("session-a"));

    thread::scope(|scope| {
        let reinitialize = scope.spawn(|| gateway.handle_gateway(initialize(2)));
        reinitializing_rx.recv_timeout(WAIT).unwrap();

        // The vendor holds reinitialize inside dispatch until the old call
        // reaches the dispatch gate. No scheduler delay is needed to order them.
        let stale = gateway.handle_gateway_inner(&call("session-a"), || {
            queued_call.send(()).unwrap();
        });
        let fresh = reinitialize.join().unwrap().unwrap();
        assert_eq!(fresh.mcp_session_id.as_deref(), Some("session-b"));
        assert_eq!(stale.unwrap_err(), GatewayError::NotFound);
    });

    let fresh = gateway.handle_gateway(call("session-b"));
    assert_eq!(*lock(&vendor.tool_calls), vec![Some("session-b".into())]);
    assert_eq!(fresh.unwrap().status, 200);
}
