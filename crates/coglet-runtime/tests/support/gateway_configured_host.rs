//! Explicit two-production-binary composition control. The WAT guest is a
//! synthetic native boundary probe, NOT the compiled product guest acceptance.
use super::*;
#[path = "gateway_configured_product.rs"]
mod product;
#[path = "gateway_shared_adapter.rs"]
mod shared_adapter;
use std::{
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct Host(std::process::Child, PathBuf);
impl Host {
    fn alive(&mut self) {
        if let Some(s) = self.0.try_wait().unwrap() {
            panic!(
                "configured host exited {s}: {}",
                std::fs::read_to_string(&self.1).unwrap()
            );
        }
    }
    fn kill(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
            self.0.wait().unwrap();
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Pool {
    endpoint: String,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Pool {
    fn start(canary: String) -> Self {
        Self::with_mode(canary, 0)
    }
    // 0 success, 1 reflected rejection, 2 a partial response beyond the host's
    // fixed 15-second transport deadline. Synthetic local provider only.
    fn with_mode(canary: String, mode: u8) -> Self {
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        tcp.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1/complete", tcp.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, s) = (hits.clone(), stop.clone());
        let join = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let (mut stream, _) = match tcp.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut chunk = [0; 1024];
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&chunk[..n]);
                    assert!(raw.len() < 65536);
                    if let Some(p) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&raw[..p]).to_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .unwrap()
                            .parse()
                            .unwrap();
                        if raw.len() >= p + 4 + len {
                            assert!(
                                headers.contains(&format!(
                                    "authorization: bearer {}",
                                    canary.to_lowercase()
                                )),
                                "dispatch-time synthetic credential missing"
                            );
                            break;
                        }
                    }
                }
                h.fetch_add(1, Ordering::SeqCst);
                if mode == 2 {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\n{canary}"
                    );
                    std::thread::sleep(Duration::from_secs(16));
                    continue;
                }
                let (status, body) = if mode == 1 {
                    (401, json!({"error":{"message":canary}}).to_string())
                } else {
                    (200, json!({"choices":[{"message":{"content":"{\"text\":\"Synthetic configured answer\",\"expression\":\"neutral\"}"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1}}).to_string())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            endpoint,
            hits,
            stop,
            join: Some(join),
        }
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap();
    }
}
fn private_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
fn start_host(rig: &Rig, config: &Value, fake: &Path, canary: &str, iteration: u8) -> Host {
    let state = rig.root.join("host");
    std::fs::create_dir_all(&state).unwrap();
    let key = state.join("hub.key");
    if !key.exists() {
        std::fs::write(&key, hex::encode(rig.hub_key.to_bytes())).unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config_path = rig.root.join("host.json");
    private_json(&config_path, config);
    let output = rig.root.join(format!("host-{iteration}.out"));
    let error = rig.root.join(format!("host-{iteration}.err"));
    let path = format!("{}:{}", fake.display(), std::env::var("PATH").unwrap());
    let child = Command::new(
        std::env::var_os("COGLET_GATEWAY_HOST_BIN")
            .expect("explicit production host binary required"),
    )
    .arg("serve")
    .arg(state)
    .arg(config_path)
    .env("PATH", path)
    .env("SYNTHETIC_CANARY", canary)
    .env("SYNTHETIC_COUNT", rig.root.join("aws-count"))
    .env("TOKIO_WORKER_THREADS", "2")
    .env("AWS_EC2_METADATA_DISABLED", "true")
    .stdout(std::fs::File::create(output).unwrap())
    .stderr(std::fs::File::create(&error).unwrap())
    .spawn()
    .unwrap();
    Host(child, error)
}
async fn bootstrap(rig: &Rig, host: &mut Host, iteration: u8) -> Value {
    let output = rig.root.join(format!("host-{iteration}.out"));
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            host.alive();
            let bytes = std::fs::read(&output).unwrap();
            if bytes.contains(&b'\n') {
                return serde_json::from_slice::<Value>(&bytes).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("actual serve bootstrap")
}
fn ip(info: &Value) -> std::net::SocketAddr {
    let debug = info["address"].as_str().unwrap();
    debug
        .split("Ip(")
        .filter_map(|x| {
            x.split(')')
                .next()
                .unwrap()
                .parse::<std::net::SocketAddr>()
                .ok()
        })
        .find(|x| x.is_ipv4())
        .unwrap_or_else(|| panic!("no IPv4 bootstrap address: {debug}"))
}
async fn confirmation(rig: &Rig, host: &mut Host) -> Vec<u8> {
    let ledger = rig.root.join("host/llm-gateway.db");
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            host.alive();
            if ledger.exists() {
                let sql = rusqlite::Connection::open(&ledger).unwrap();
                if let Ok(Some(line)) = sql.query_row(
                    "SELECT inbox FROM requests WHERE inbox IS NOT NULL LIMIT 1",
                    [],
                    |r| r.get::<_, Option<Vec<u8>>>(0),
                ) {
                    return line;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        for (database, tables) in [
            (ledger, vec!["requests", "driver_bindings"]),
            (
                rig.root.join("host/kernel.db"),
                vec!["proto_peers", "audit"],
            ),
        ] {
            if let Ok(sql) = rusqlite::Connection::open(database) {
                for table in tables {
                    let count = sql.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                        r.get::<_, i64>(0)
                    });
                    eprintln!("synthetic diagnostic {table} rows: {count:?}");
                }
            }
        }
        let sql=rusqlite::Connection::open(rig.root.join("host/llm-gateway.db")).unwrap();
        let state=sql.query_row("SELECT state, reply IS NOT NULL, inbox IS NOT NULL, typeof(inbox) FROM requests LIMIT 1",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?)));
        eprintln!("synthetic request custody: {state:?}");
        if let Some(dest)=std::env::var_os("COGLET_GATEWAY_EVIDENCE_DIR") {
            fn copy(root:&Path,dest:&Path) {
                std::fs::create_dir_all(dest).unwrap();
                for item in std::fs::read_dir(root).unwrap() {
                    let item=item.unwrap(); let kind=item.file_type().unwrap(); let to=dest.join(item.file_name());
                    if kind.is_dir() { copy(&item.path(),&to); } else if kind.is_file() { std::fs::copy(item.path(),to).unwrap(); }
                }
            }
            copy(&rig.root,Path::new(&dest));
        }
        panic!("actual worker did not confirm runtime allocated inbox line")
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit separately-built coglet-hub production binary; synthetic native composition, not product qualification"]
async fn configured_host_native_success_restart_exact_inbox() {
    configured_host_native_success_restart_exact_inbox_profile(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit separately-built coglet-hub production binary; synthetic Surface02 composition, not product qualification"]
async fn configured_host_surface02_native_success_restart_exact_inbox() {
    configured_host_native_success_restart_exact_inbox_profile(true).await;
}

async fn configured_host_native_success_restart_exact_inbox_profile(surface02: bool) {
    tokio::time::timeout(Duration::from_secs(160), async {
        // Keep independent in-process transport identities for concurrent controls.
        let (trace, seed) = if surface02 { ("82".repeat(16), 0xb1) } else { ("81".repeat(16), 0xa1) };
        let (wasm,request)=guest("synthetic configured host request");
        let probe=Rig::new(seed,&trace,None).await; let base=files(&probe.coglet,&wasm,100_000,None); let mut pin=origin(&probe.coglet,&trace,&base); drop(probe);
        if surface02 {
            pin["contract_profile"] = json!(coglet_runtime::ContractProfile::Surface02);
        }
        let mut rig=Rig::new(seed,&trace,Some(pin.clone())).await;
        if surface02 {
            rig.config["targets"][&rig.coglet]["contract_profile"] = json!(coglet_runtime::ContractProfile::Surface02);
            shared_adapter::configure(&mut rig, 1);
        }
        let _retain = product::Retain(rig.root.clone(), if surface02 { 11 } else { 10 });
        rig.config["targets"][&rig.coglet]["manage"]["read_paths"] = json!(["/data/", "@step/", "/logs/events.jsonl"]);
        let ready=rig.root.join("r/s");
        rig.config["readiness"]=json!({"socket":ready,"uid":unsafe{libc::geteuid()},"target":rig.coglet}); rig.write_config();
        let actor=format!("hub:{}",SecretKey::from_bytes(&[0xa9;32]).public());
        {
            let authority=Authority::open(rig.root.join("authority.sqlite")).unwrap();
            for method in ["hub.inbox","manage.read","hub.receipt"] { authority.provision_scope(rig.hub_key.public(),&Scope {actor:actor.clone(),ticket:None},&Grant {method:method.into(),target:Some(rig.coglet.clone()),expires:SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+3600,generation:7}).unwrap(); }
        }
        let mut native=Daemon::spawn(&rig.config_path,&rig.root.join("setup.log")); let session=rig.connect(&mut native).await;
        let up=bring_up(&mut rig,&session,base).await; assert_pending_record(&up,&trace,&wasm,&request);
        let public_log = rig.read(&session, "/logs/events.jsonl").await;
        assert!(public_log.contains("synthetic origin control"), "natural Host::log positive control");
        let log_record: Value = serde_json::from_str(&rig.read(&session, &format!("@step/{}",up.step)).await).unwrap();
        assert_eq!(hex::decode(log_record["output_files"]["/logs/events.jsonl"].as_str().unwrap()).unwrap(), public_log.as_bytes());
        eprintln!("actual committed pending step: {}",up.step);
        if surface02 { shared_adapter::negotiated(&rig, &mut native).await; }
        native.kill(); drop(session);
        tokio::time::timeout(Duration::from_secs(50),async{while rig.hub.session(rig.device).await.is_some(){tokio::time::sleep(Duration::from_millis(10)).await;}}).await.unwrap();
        let canary=format!("synthetic-native-{}",SecretKey::generate().public()); let pool=Pool::start(canary.clone());
        let fake=rig.root.join("fake"); std::fs::create_dir(&fake).unwrap();
        let aws=fake.join("token-broker"); std::fs::write(&aws,b"#!/usr/bin/python3\nimport os,sys\nassert sys.argv[1:4]==['exec','--scope','user/synthetic'] and sys.argv[6]=='--'\nos.environ['SYNTHETIC_SECRET']=os.environ['SYNTHETIC_CANARY']\nos.execv(sys.argv[7],sys.argv[7:])\n").unwrap(); std::fs::set_permissions(aws,std::fs::Permissions::from_mode(0o700)).unwrap();
        let config=json!({"peers":[{"device":rig.device.to_string(),"grants":[{"method":"hub.health","expires":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+3600,"generation":0}]}],
            "gateway":{"device":rig.device.to_string(),"actor":actor,"origin":pin,"authority_file":rig.root.join("authority.sqlite"),"readiness_socket":ready,"runtime_uid":unsafe{libc::geteuid()},"grant_generation":7,"delegation_generation":9,"budget":100000,"route":"subscription","provider":"pool","endpoint":pool.endpoint,"model":"synthetic","secret_name":"synthetic","broker_scope":"user/synthetic","broker_env":"SYNTHETIC_SECRET","ceiling":10000,"max_output_tokens":64,"max_prompt_bytes":4096,"input_micro_per_token":1,"output_micro_per_token":1}});
        // Production startup requires the receiver file itself to be private;
        // a private containing directory alone is not that precondition.
        let authority_file=rig.root.join("authority.sqlite");
        std::fs::set_permissions(&authority_file,std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::metadata(&authority_file).unwrap().permissions().mode() & 0o777,0o600);
        let mut host=start_host(&rig,&config,&fake,&canary,1); let info=bootstrap(&rig,&mut host,1).await;
        rig.config["hub_addr"]=json!(ip(&info)); rig.config["invite"]=info["invites"][rig.device.to_string()].clone();
        if surface02 { shared_adapter::configure(&mut rig, 2); }
        rig.write_config();
        let mut native=Daemon::spawn(&rig.config_path,&rig.root.join("configured.log"));
        let first=confirmation(&rig,&mut host).await; native.alive(); assert_eq!(pool.hits.load(Ordering::SeqCst),1);
        if surface02 { shared_adapter::negotiated(&rig, &mut native).await; }
        let line:Value=serde_json::from_slice(&first).unwrap(); assert!(line["index"].is_u64()); assert_eq!(line["event"]["kind"],"llm.reply"); assert_eq!(line["event"]["payload"]["request_id"],request["id"]);
        eprintln!("first actual configured native inbox confirmation verified; one provider call");
        host.kill(); native.kill();
        let mut host=start_host(&rig,&config,&fake,&canary,2); let info=bootstrap(&rig,&mut host,2).await;
        // The original host committed enrollment before the restart. Recovery
        // uses the existing identity, not a new one-use invitation.
        rig.config["hub_addr"]=json!(ip(&info)); rig.config["invite"]=Value::Null;
        if surface02 { shared_adapter::configure(&mut rig, 3); }
        rig.write_config();
        let mut native=Daemon::spawn(&rig.config_path,&rig.root.join("restart.log"));
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                host.alive(); native.alive();
                if std::fs::read_to_string(&host.1).unwrap().lines().any(|line| line == "gateway committed origin bound") { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("restart selected live session and rebound actual committed origin");
        let second=confirmation(&rig,&mut host).await; assert_eq!(first,second);
        if surface02 { shared_adapter::negotiated(&rig, &mut native).await; }
        host.alive(); native.alive(); assert_eq!(pool.hits.load(Ordering::SeqCst),1);
        host.kill(); native.kill();
        // This WAT control naturally emits logs; the immutable product does
        // not. Scan its committed trace record, decoded log bytes and stable
        // retained files, with raw/hex detection controls, without fabricating
        // product logs or claiming a settled trace receipt for a pending step.
        product::inspect("natural configured log", public_log.as_bytes(), &canary);
        product::scan_record(&log_record, &canary);
        assert!(product::scan(&rig.root, &canary) > 10);
        rig.config["hub_addr"]=json!(rig.hub.addr().ip_addrs().next().unwrap());
        rig.config["invite"]=Value::Null;
        if surface02 { shared_adapter::configure(&mut rig, 4); }
        rig.write_config();
        let mut native=Daemon::spawn(&rig.config_path,&rig.root.join("logs-reopen.log"));
        let session=rig.connect(&mut native).await;
        if surface02 { shared_adapter::negotiated(&rig, &mut native).await; }
        assert_eq!(rig.read(&session,"/logs/events.jsonl").await,public_log);
        let retained:Value=serde_json::from_str(&rig.read(&session,&format!("@step/{}",up.step)).await).unwrap();
        assert_eq!(retained,log_record,"exact committed log trace after both restarts");
        product::scan_record(&retained,&canary);
        native.kill(); drop(session);
        assert!(product::scan(&rig.root, &canary) > 10);
        assert_eq!(pool.hits.load(Ordering::SeqCst),1);
        eprintln!("natural /logs + committed trace/raw/hex retention controls passed before/after restart; zero canary/actions");
    }).await.expect("bounded configured host composition");
}
