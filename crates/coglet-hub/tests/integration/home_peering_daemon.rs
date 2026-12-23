//! Actual cogletd Device + Home enrollment on one retained native identity.
#![cfg(unix)]
use coglet_hub::{Kernel, Store, peering::PeerLinkPin, peering_service};
use coglet_proto::{
    authority::{Authority, EnrollmentPin, Grant},
    peering::PEERING_ALPN,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::json;
use std::{
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
include!("../../../coglet-runtime/tests/support/runtime_binaries.rs");
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn same_identity_device_and_bilateral_home_then_revocation() {
    if std::env::var_os("COGLET_HOME_PRODUCTION_DAEMON").is_none()
        || std::env::var_os("COGLET_HOME_PRODUCTION_VALIDATOR").is_none()
    {
        runtime_binary("cogletd");
    }
    tokio::time::timeout(Duration::from_secs(30), qualify())
        .await
        .unwrap();
}
async fn qualify() {
    let daemon = std::env::var_os("COGLET_HOME_PRODUCTION_DAEMON")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| runtime_binary("cogletd"));
    let validator = std::env::var_os("COGLET_HOME_PRODUCTION_VALIDATOR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| runtime_binary("coglet-runtime-git-validator"));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let hub_root = root.join("hub");
    std::fs::create_dir(&hub_root).unwrap();
    let key = SecretKey::generate();
    let device = key.public();
    let hub = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .alpns(vec![ALPN.to_vec(), PEERING_ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let kernel = Kernel::open(&hub_root, hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(
            device,
            Duration::from_secs(60),
            vec![Grant {
                method: "hub.health".into(),
                target: None,
                expires: 1000,
                generation: 0,
            }],
        )
        .await
        .unwrap();
    let pin = EnrollmentPin {
        household: "77".repeat(16),
        local_router: format!("hub:{device}"),
        remote_router: format!("hub:{}", hub.id()),
        attending: format!("hub:{}", hub.id()),
    };
    let reverse = PeerLinkPin {
        household: pin.household.clone(),
        local_router: pin.remote_router.clone(),
        remote_router: pin.local_router.clone(),
        attending: pin.attending.clone(),
    };
    Store::open(hub_root.join("kernel.db"))
        .unwrap()
        .peering_pin_link(&reverse)
        .unwrap();
    let peering = Arc::new(
        peering_service::Service::open(
            &hub_root,
            hub.id(),
            peering_service::Settings {
                links: vec![peering_service::Link {
                    household: reverse.household,
                    local_router: reverse.local_router,
                    remote_router: reverse.remote_router,
                    attending: reverse.attending,
                }],
                drive: None,
                work_clock: None,
            },
        )
        .unwrap(),
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let accept_hub = hub.clone();
    let accept = tokio::spawn(async move {
        loop {
            let connection = accept_hub.accept().await.unwrap().await.unwrap();
            let (kernel, peering, tx) = (kernel.clone(), peering.clone(), tx.clone());
            let local = accept_hub.id();
            tokio::spawn(async move {
                if connection.alpn() == PEERING_ALPN {
                    tx.send("peering").await.unwrap();
                    peering.serve(connection).await;
                } else {
                    let session = Session::new(connection, local, Role::Hub).unwrap();
                    let _token = kernel.transport_connected(session.peer()).await.unwrap();
                    tx.send("device").await.unwrap();
                    let _ = session.serve(Arc::new(kernel)).await;
                }
            });
        }
    });
    let identity = root.join("identity");
    std::fs::write(&identity, key.to_bytes()).unwrap();
    std::fs::set_permissions(&identity, std::fs::Permissions::from_mode(0o600)).unwrap();
    let authority_path = root.join("authority.db");
    let authority = Authority::open(&authority_path).unwrap();

    let wal = root.join("wal");
    let quarantine = root.join("quarantine");
    std::fs::create_dir(&wal).unwrap();
    std::fs::create_dir(&quarantine).unwrap();
    let kill = root.join("kill.json");
    std::fs::write(&kill, b"{\"latched\":true}").unwrap();
    let config = root.join("config.json");
    let addr = hub.addr().ip_addrs().next().copied().unwrap();
    let value = json!({"hub":hub.id().to_string(),"device":device.to_string(),"identity_path":identity,"authority_path":authority_path,
        "validator_path":validator,"wal_root":wal,"quarantine":quarantine,
        "catalog":[],"grants":{},"kill_switch":kill,"invite":invite,"hub_addr":addr,"targets":{},
        "home_peering":{"pin":pin,"remote_addr":addr}});
    std::fs::write(&config, serde_json::to_vec(&value).unwrap()).unwrap();
    let log = root.join("daemon.log");
    let refused = Command::new(&daemon)
        .arg("--router-service")
        .arg(&config)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Home peering pin unavailable"));
    assert!(
        Command::new(&daemon)
            .arg("--pin-home-peer")
            .arg(&config)
            .status()
            .unwrap()
            .success()
    );
    let mut child = Child(
        Command::new(&daemon)
            .arg("--router-service")
            .arg(&config)
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    for expected in ["device", "peering"] {
        let accepted = loop {
            tokio::select! {
                accepted = rx.recv() => break accepted,
                () = tokio::time::sleep(Duration::from_millis(10)) => {
                    let status = child.0.try_wait().unwrap();
                    assert!(status.is_none(), "daemon exited before {expected}: {status:?}");
                }
            }
        };
        assert_eq!(accepted, Some(expected));
    }
    loop {
        assert!(child.0.try_wait().unwrap().is_none());
        if std::fs::read_to_string(&log)
            .unwrap()
            .contains("mutually_enrolled")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(std::fs::read(&identity).unwrap(), key.to_bytes());
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("home_health")
    );
    assert_eq!(std::fs::read(&kill).unwrap(), b"{\"latched\":true}");
    authority.revoke_enrollment_pin(&pin).unwrap();
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(authority.pin_enrollment(&pin).is_err());
    accept.abort();
    let _ = accept.await;
    hub.close().await;
}
