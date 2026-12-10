//! Signed manage/install bootstrap and bounded subprocess ownership.
use super::*;
use std::{io::Write, os::unix::fs::OpenOptionsExt, process::Child};

pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn correlation(n: u64) -> String {
    format!("{n:032x}")
}

pub fn patch_at(
    key: &SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
    tree: &str,
    base: Option<&str>,
    generation: u64,
) -> Vec<u8> {
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value = json!({"revision":tree,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    if let Some(base) = base {
        value["base"] = json!(base);
    }
    let parsed = coglet_proto::manage_patch::Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        key.sign(&parsed.preimage(&key.public().to_string(), coglet).unwrap())
            .to_bytes()
    ));
    wire::encode(&value).unwrap()
}
pub fn identity(path: &Path, key: &SecretKey) {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(&key.to_bytes())
        .unwrap();
}
pub struct Daemon {
    child: Child,
    log: PathBuf,
}
impl Daemon {
    pub fn spawn(binary: &Path, config: &Path, log: &Path) -> Self {
        Self {
            child: Command::new(binary)
                .arg("--router-service")
                .arg(config)
                .env("TOKIO_WORKER_THREADS", "2")
                .env(
                    "COGLET_INSTALLED_TEST_SECRET",
                    "fixture-only-not-a-credential",
                )
                .stdout(Stdio::from(
                    std::fs::File::create(log.with_extension("stdout")).unwrap(),
                ))
                .stderr(std::fs::File::create(log).unwrap())
                .spawn()
                .unwrap(),
            log: log.to_owned(),
        }
    }
    pub fn alive(&mut self) {
        if let Some(status) = self.child.try_wait().unwrap() {
            panic!(
                "actual configured host exited {status}; stderr: {}; stdout: {}",
                std::fs::read_to_string(&self.log).unwrap(),
                std::fs::read_to_string(self.log.with_extension("stdout")).unwrap_or_default()
            );
        }
    }
    pub async fn stopped_after_original_close(&mut self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    assert!(
                        !status.success(),
                        "original closure must end the host lifetime"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("original peer closure must stop the installed host");
    }
    pub fn kill(&mut self) {
        use std::os::unix::process::ExitStatusExt;
        self.child.kill().unwrap();
        assert_eq!(self.child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "actual cogletd stderr: {}",
                std::fs::read_to_string(&self.log).unwrap_or_default()
            );
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub async fn session(hub: &MockHub, device: iroh::EndpointId, child: &mut Daemon) -> Session {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            child.alive();
            if let Some(s) = hub.session(device).await {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("actual cogletd connects")
}
pub struct Rig {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub hub: MockHub,
    pub hub_key: SecretKey,
    pub device: iroh::EndpointId,
    pub coglet: String,
    pub delegation: Value,
    pub config: Value,
    pub config_path: PathBuf,
    n: u64,
}

impl Rig {
    pub async fn new(seed: u8, trace: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("installed-work-")
            .tempdir()
            .unwrap();
        let root = dir.path().to_owned();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let hub_key = SecretKey::from_bytes(&[seed; 32]);
        let device_key = SecretKey::from_bytes(&[seed + 1; 32]);
        let coglet_key = SecretKey::from_bytes(&[seed + 2; 32]);
        let coglet = format!("coglet:{}", coglet_key.public());
        let device = device_key.public();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now + 3600;
        let hub = MockHub::with_clock(hub_key.clone(), Arc::new(move || Some(now)))
            .await
            .unwrap();
        let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.to_string(),
            "coglet":coglet,"generation":9,"expires":expires,"methods":METHODS});
        let delegation = json!({"statement":statement,"signer":coglet_key.public().to_string(),
            "signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .iter()
                .map(|m| Grant {
                    method: (*m).into(),
                    target: Some(coglet.clone()),
                    expires,
                    generation: 7,
                })
                .collect();
            let invite = authority
                .issue_invite(hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(hub.id(), Some(&invite)).unwrap();
            let scope = Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: Some(TICKET.into()),
            };
            for grant in &grants {
                authority.provision_scope(hub.id(), &scope, grant).unwrap();
            }
            authority
                .accept_delegation(hub.id(), device, &coglet, &delegation, || Some(now))
                .unwrap();
        }
        let invite = hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        identity(&root.join("identity"), &device_key);
        std::fs::write(root.join("kill.json"), br#"{"latched":false}"#).unwrap();
        let target = json!({"grant_generation":7,"delegation_generation":9,
            "manage":{"read_paths":["/data/","@step/"],"write_paths":[]},
            "native_schedule":{"trace_id":trace,"seed":1,"runtime_bytes":134_217_728,"stack_bytes":262_144}});
        let config = json!({"hub":hub.id().to_string(),"device":device.to_string(),
            "identity_path":root.join("identity"),"authority_path":authority_path,
            "validator_path":root.join("no-git-validator"),"wal_root":root.join("wal"),
            "quarantine":root.join("quarantine"),"catalog":[],
            "grants":{"coglet":coglet,"operations":["llm.complete"],"resources":[]},
            "kill_switch":root.join("kill.json"),"hub_addr":hub.addr().ip_addrs().next().unwrap(),
            "invite":invite,"targets":{(coglet.clone()):target}});
        let config_path = root.join("router.json");
        let rig = Self {
            _dir: dir,
            root,
            hub,
            hub_key,
            device,
            coglet,
            delegation,
            config,
            config_path,
            n: 0x100,
        };
        rig.write_config();
        rig
    }
    pub fn write_config(&self) {
        std::fs::write(&self.config_path, serde_json::to_vec(&self.config).unwrap()).unwrap();
    }
    pub fn wal(&self) -> PathBuf {
        self.root
            .join("wal")
            .join(coglet_runtime::digest(self.coglet.as_bytes()))
            .join("state.wal")
    }
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.n += 1;
        json!({"correlation_id":correlation(self.n),"method":method,"target":self.coglet,"params":params,
            "context":{"actor":format!("hub:{}",self.hub_key.public()),"ticket":TICKET},"timeout_ms":10000})
    }
    pub async fn call(&mut self, s: &Session, method: &str, params: Value) -> Value {
        let request = self.request(method, params);
        s.request(request).await.unwrap()
    }
    pub async fn patch(&mut self, s: &Session, bytes: &[u8]) -> Value {
        let request = self.request(
            "manage.patch",
            json!({"size":bytes.len(),"sha256":hash(bytes)}),
        );
        let reply = s.patch(request.clone(), &mut &*bytes).await.unwrap();
        assert!(
            matches!(reply["type"].as_str(), Some("reply" | "error")),
            "{reply}"
        );
        json!({"request":request,"reply":reply})
    }
    pub async fn status(&mut self, s: &Session) -> Value {
        let r = self.call(s, "hub.status", json!({})).await;
        assert_eq!(r["type"], "reply", "{r}");
        r["result"].clone()
    }
    pub async fn connect(&self, child: &mut Daemon) -> Session {
        session(&self.hub, self.device, child).await
    }
    pub async fn stop(&mut self, child: &mut Daemon) {
        child.kill();
        tokio::time::timeout(Duration::from_secs(15), async {
            while self.hub.session(self.device).await.is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("killed child enrollment transport retired");
        self.config["invite"] = Value::Null;
        self.write_config();
    }
}
