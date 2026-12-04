//! Real encrypted transport + durable patch store. Synthetic executable policy:
//! this does not qualify a daemon/install or the deploy pipeline.
use coglet_proto::{
    authority::{
        Authority, Grant, Scope,
        patches::{PatchOperation, PatchPins, PatchStore},
    },
    manage_patch::{Patch, code_tree_hash},
    transport::{
        ALPN, ManageError, ManageStream, OperationHandler, RequestContext, Role, Session,
        TransportError,
    },
    wire,
};
use ed25519_dalek::{Signer, SigningKey};
use iroh::{Endpoint, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc, time::Duration};

struct Receiver {
    store: PatchStore,
    hub: iroh::EndpointId,
    device: iroh::EndpointId,
    root: std::path::PathBuf,
}
impl OperationHandler for Receiver {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(req["method"], "hub.enroll");
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
    fn handle_manage<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
        mut stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            let op =
                PatchOperation::new(ctx.peer, &req).map_err(|e| TransportError(e.to_string()))?;
            let pins = PatchPins {
                hub: self.hub,
                device: self.device,
                grant_generation: 7,
                delegation_generation: 9,
            };
            let authorize = || {
                self.store
                    .precheck(&op, &pins, || Some(10))
                    .map_err(|e| TransportError(e.to_string()))
            };
            let patch = stream.receive_patch(&self.root, &authorize).await?;
            let queued = self
                .store
                .admit(&op, &patch, &pins, || Some(10), || Ok(()))
                .map_err(|e| TransportError(e.to_string()))?;
            let result = if queued["state"] == "queued" {
                self.store
                    .complete_preinstall(&op, &pins, || Some(10), || Ok(true), |_| Ok(()))
                    .map_err(|e| TransportError(e.to_string()))?
            } else {
                queued
            };
            Ok(json!({"type":"reply","correlation_id":req["correlation_id"],"result":result}))
        })
    }
}

#[tokio::test]
async fn manage_patch_session_stages_signed_bytes_and_retries_original_receipt() {
    let root = std::env::temp_dir().join(format!(
        "manage-session-{}",
        iroh::SecretKey::generate().public()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let hub_secret = iroh::SecretKey::from_bytes(&[2; 32]);
    let device_secret = iroh::SecretKey::from_bytes(&[4; 32]);
    let hub = Endpoint::builder(presets::Minimal)
        .secret_key(hub_secret.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(device_secret.clone())
        .bind()
        .await
        .unwrap();
    let listening = hub.clone();
    let accepted = tokio::spawn(async move { listening.accept().await.unwrap().await.unwrap() });
    let conn = device.connect(hub.addr(), ALPN).await.unwrap();
    let hub_session = Session::new(accepted.await.unwrap(), hub.id(), Role::Hub).unwrap();
    let device_session = Session::new(conn, device.id(), Role::Device).unwrap();
    let authority = Authority::open(root.join("authority.db")).unwrap();
    let key = SigningKey::from_bytes(&[3; 32]);
    let coglet = format!("coglet:{}", hex::encode(key.verifying_key().as_bytes()));
    authority.open_window(Duration::from_secs(30)).unwrap();
    let grant = Grant {
        method: "manage.patch".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    };
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    authority
        .provision_scope(
            hub.id(),
            &Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: None,
            },
            &grant,
        )
        .unwrap();
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["manage.patch"]});
    let sig = key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub.id(),device.id(),&coglet,&json!({"statement":statement,"signer":hex::encode(key.verifying_key().as_bytes()),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
    let store = PatchStore::new(authority.clone()).unwrap();
    let handler = Arc::new(Receiver {
        store: store.clone(),
        hub: hub.id(),
        device: device.id(),
        root: root.clone(),
    });
    let h = handler.clone();
    let serving_hub = tokio::spawn(hub_session.clone().serve(h));
    let serving_device = tokio::spawn(device_session.clone().serve(handler));
    let old = json!({"correlation_id":"06".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":["0.1"]}},"timeout_ms":5000});
    assert_eq!(
        device_session.request(old.clone()).await.unwrap()["error"]["code"],
        "unsupported_version"
    );
    let enroll = json!({"correlation_id":"01".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":5000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    let signing = SigningKey::from_bytes(&[2; 32]);
    let files = BTreeMap::from([
        ("bin/step.wasm".into(), "0061736d01000000".into()),
        ("payload".into(), hex::encode(vec![9; 80000])),
    ]);
    let mut value = json!({"revision":code_tree_hash(&files).unwrap(),"generation":1,"files":[{"path":"bin/step.wasm","bytes":files["bin/step.wasm"]},{"path":"payload","bytes":files["payload"]}],"signature":"00".repeat(64)});
    let patch = Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        signing
            .sign(&patch.preimage(&hub.id().to_string(), &coglet).unwrap())
            .to_bytes()
    ));
    let bytes = wire::encode(&value).unwrap();
    let request = json!({"correlation_id":"02".repeat(16),"method":"manage.patch","target":coglet,"params":{"size":bytes.len(),"sha256":hex::encode(Sha256::digest(&bytes))},"context":{"actor":format!("hub:{}",hub.id())},"timeout_ms":5000});
    let terminal = hub_session
        .patch(request.clone(), &mut bytes.as_slice())
        .await
        .unwrap();
    assert_eq!(terminal["result"]["state"], "applied");
    assert_eq!(
        hub_session
            .patch(request.clone(), &mut bytes.as_slice())
            .await
            .unwrap(),
        terminal
    );
    // A different operation cannot borrow an applied generation.
    let mut replay = request.clone();
    replay["correlation_id"] = json!("03".repeat(16));
    let rejected = hub_session
        .patch(replay.clone(), &mut bytes.as_slice())
        .await
        .unwrap();
    assert_eq!(rejected["result"]["state"], "failed");
    assert_eq!(rejected["result"]["error"]["code"], "conflict");
    assert_eq!(
        store
            .staged(&hub.id(), &coglet)
            .unwrap()
            .unwrap()
            .generation(),
        1
    );

    let mut forged = value.clone();
    forged["signature"] = json!("00".repeat(64));
    let forged = wire::encode(&forged).unwrap();
    let mut forgery = request.clone();
    forgery["correlation_id"] = json!("04".repeat(16));
    forgery["params"] = json!({"size":forged.len(),"sha256":hex::encode(Sha256::digest(&forged))});
    assert_eq!(
        hub_session
            .patch(forgery.clone(), &mut forged.as_slice())
            .await
            .unwrap()["error"]["code"],
        "unauthenticated"
    );
    assert!(
        store
            .receipt(&PatchOperation::new(hub.id(), &forgery).unwrap(), || Some(
                10
            ))
            .unwrap()
            .is_none()
    );

    let mut wrong_hash = request.clone();
    wrong_hash["correlation_id"] = json!("05".repeat(16));
    wrong_hash["params"]["sha256"] = json!("00".repeat(32));
    assert!(
        hub_session
            .patch(wrong_hash.clone(), &mut bytes.as_slice())
            .await
            .is_err()
    );
    assert!(
        store
            .receipt(&PatchOperation::new(hub.id(), &wrong_hash).unwrap(), || {
                Some(10)
            })
            .unwrap()
            .is_none()
    );

    let mut oversize = request.clone();
    oversize["params"]["size"] = json!(67108865u64);
    assert!(
        hub_session
            .patch(oversize, &mut bytes.as_slice())
            .await
            .is_err()
    );

    // Removed Git methods and post-enrollment version downgrade cannot enter handlers.
    let mut removed = request.clone();
    removed["method"] = json!(coglet_proto::retired_method::RetiredMethod::CodePush.as_str());
    assert!(hub_session.request(removed).await.is_err());
    assert!(device_session.request(old).await.is_err());

    assert_eq!(
        store.staged(&hub.id(), &coglet).unwrap().unwrap().files(),
        &files
    );
    // Revoke real scoped authority AFTER credit but before the first chunk.
    // The source cannot be polled until Session has received that credit.
    struct RevokingSource<'a> {
        bytes: &'a [u8],
        authority: Authority,
        peer: iroh::EndpointId,
        revoked: bool,
    }
    impl tokio::io::AsyncRead for RevokingSource<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buffer: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if !self.revoked {
                self.authority.revoke_peer(self.peer).unwrap();
                self.revoked = true;
            }
            let count = buffer.remaining().min(self.bytes.len());
            buffer.put_slice(&self.bytes[..count]);
            self.bytes = &self.bytes[count..];
            std::task::Poll::Ready(Ok(()))
        }
    }
    let mut revoked_request = request.clone();
    revoked_request["correlation_id"] = json!("07".repeat(16));
    let mut revoking = RevokingSource {
        bytes: &bytes,
        authority: authority.clone(),
        peer: hub.id(),
        revoked: false,
    };
    assert_eq!(
        hub_session
            .patch(revoked_request.clone(), &mut revoking)
            .await
            .unwrap()["error"]["code"],
        "permission_denied"
    );
    assert!(
        revoking.revoked,
        "source must be polled only after initial authorization and credit"
    );
    assert!(store.pending(hub.id(), &coglet, 0).unwrap().is_empty());
    // Scope remains revoked: read retained SQL via a separate reopen control
    // below only after explicitly restoring the original enrollment grants.
    authority.open_window(Duration::from_secs(30)).unwrap();
    let restored = authority
        .issue_invite(hub.id(), Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub.id(), Some(&restored)).unwrap();
    authority
        .provision_scope(
            hub.id(),
            &Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: None,
            },
            &grant,
        )
        .unwrap();
    let op = PatchOperation::new(hub.id(), &request).unwrap();
    assert_eq!(
        store.receipt(&op, || Some(10)).unwrap().unwrap(),
        terminal["result"]
    );
    assert!(
        std::fs::read_dir(&root).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("git-"))
    );
    serving_hub.abort();
    serving_device.abort();
    let _ = serving_hub.await;
    let _ = serving_device.await;
    device.close().await;
    hub.close().await;
    drop(store);
    drop(authority);
    let reopened = PatchStore::new(Authority::open(root.join("authority.db")).unwrap()).unwrap();
    assert_eq!(
        reopened.receipt(&op, || Some(10)).unwrap().unwrap(),
        terminal["result"]
    );
    std::fs::remove_dir_all(root).unwrap();
}
