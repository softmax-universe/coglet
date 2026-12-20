//! Real cogletd death/restart behind the actual reference Kernel and CLI socket.
use super::*;
use std::{
    io::Write,
    os::unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    path::PathBuf,
    process::{Child, Stdio},
};

pub async fn accept(router: &Endpoint) -> Session {
    let connection = tokio::time::timeout(Duration::from_secs(15), async {
        router.accept().await.unwrap().await.unwrap()
    })
    .await
    .expect("owned daemon connects");
    Session::new(connection, router.id(), Role::Hub).unwrap()
}
pub struct Daemon {
    child: Child,
    config: Value,
    root: PathBuf,
    second_session: Option<Session>,
    second_task: Option<tokio::task::JoinHandle<()>>,
}
impl Daemon {
    fn spawn(root: &Path, config: &Value, log: &str) -> Child {
        std::fs::write(
            root.join("daemon.json"),
            serde_json::to_vec(config).unwrap(),
        )
        .unwrap();
        let executable =
            std::path::PathBuf::from(env!("CARGO_BIN_EXE_coglet")).with_file_name("cogletd");
        assert!(
            executable.is_file(),
            "build external cogletd with native-engine first"
        );
        Command::new(executable)
            .args([
                "--router-service",
                root.join("daemon.json").to_str().unwrap(),
            ])
            .env("TOKIO_WORKER_THREADS", "2")
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(root.join(log)).unwrap())
            .spawn()
            .unwrap()
    }
    pub fn prepare(
        root: &Path,
        router: &Endpoint,
        key: &SecretKey,
        target: &str,
        invite: &str,
    ) -> Self {
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(root.join("device.key"))
            .unwrap()
            .write_all(&key.to_bytes())
            .unwrap();
        let config = json!({"hub":router.id().to_string(),"device":key.public().to_string(),
            "identity_path":root.join("device.key"),"authority_path":root.join("device.db"),
            "validator_path":root.join("must-not-execute-git-validator"),"wal_root":root.join("wal"),
            "quarantine":root.join("quarantine"),"catalog":[],
            "grants":{"coglet":target,"operations":[],"resources":[]},"kill_switch":root.join("kill.json"),
            "hub_addr":router.addr().ip_addrs().next().unwrap(),"invite":invite,
            "targets":{(target):{"grant_generation":1,"delegation_generation":1,
                "manage":{"read_paths":["/logs/"],"write_paths":[]},
                "native_schedule":{"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8388608,"stack_bytes":65536}}}});
        let child = Self::spawn(root, &config, "daemon-first.log");
        Self {
            child,
            config,
            root: root.into(),
            second_session: None,
            second_task: None,
        }
    }
    fn kill(&mut self) {
        self.child.kill().unwrap();
        assert_eq!(self.child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
    fn snapshot(&self, target: &str) -> (Vec<Value>, Value) {
        let path = self
            .root
            .join("wal")
            .join(digest(target.as_bytes()))
            .join("state.wal");
        let store = coglet_runtime::DurableStore::open(&path).unwrap();
        (store.records().to_vec(), store.state().unwrap().clone())
    }
    /// cogletd emits this only after the real enrollment reply was received.
    /// Accepting a QUIC connection is not an enrollment/authority barrier.
    pub async fn ready(&mut self) {
        use tokio::io::AsyncBufReadExt;
        let stdout = self
            .child
            .stdout
            .take()
            .expect("one readiness read per process");
        let fd: std::os::fd::OwnedFd = stdout.into();
        let file = tokio::fs::File::from_std(std::fs::File::from(fd));
        let mut reader = tokio::io::BufReader::new(file);
        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line))
            .await
            .expect("daemon enrollment readiness deadline")
            .expect("daemon readiness output");
        assert!(n > 0, "daemon exited before enrollment readiness");
        let ready: Value = serde_json::from_str(&line).expect("daemon readiness JSON");
        assert_eq!(
            ready,
            json!({"device":self.config["device"],"hub":self.config["hub"]})
        );
    }
    pub async fn qualify(
        &mut self,
        router_root: &Path,
        router: &Endpoint,
        service: &Arc<Service>,
        kernel: &Kernel,
        first_session: &Session,
        target: &str,
    ) {
        let admin = |id: u8, method: &str| json!({"method":method,"target":target,"correlation_id":format!("{id:02x}").repeat(16),"timeout_ms":10000,"context":{"actor":format!("hub:{}",router.id())},"params":{}});
        let paused = first_session
            .request(admin(0x60, "manage.pause"))
            .await
            .unwrap();
        assert_eq!(paused["result"]["state"], "applied", "{paused}");
        let step = first_session
            .request(admin(0x61, "manage.step"))
            .await
            .unwrap();
        assert!(step.get("error").is_none(), "{step}");
        let args = |op: &str, id: u8, offset: u64| {
            let mut a = vec![
                "attach".into(),
                op.into(),
                "--operator-socket".into(),
                router_root.join("operator.sock").to_str().unwrap().into(),
                "--operation-id".into(),
                format!("{id:02x}").repeat(16),
                "--device".into(),
                self.config["device"].as_str().unwrap().into(),
                "--target".into(),
                target.into(),
                "--timeout-ms".into(),
                "5000".into(),
            ];
            if op == "read" {
                a.extend(["--path".into(), "/logs/stdout".into()]);
            } else {
                a.extend(["--from-offset".into(), offset.to_string()]);
            }
            a
        };
        let read_args = args("read", 0x62, 0);
        let tail_args = args("tail", 0x63, 0);
        let next_args = args("tail", 0x64, 0);
        let read = result(cli(read_args.clone()).await);
        assert_eq!(read["result"]["text"], "attach\n");
        let tail = result(cli(tail_args.clone()).await);
        let prefix = hex::decode(tail["result"]["hex"].as_str().unwrap()).unwrap();
        assert!(!prefix.is_empty());
        let cursor = tail["result"]["next_offset"].as_u64().unwrap();
        assert_eq!(cursor, prefix.len() as u64);
        // Actual process death; the original store can now be inspected, not copied.
        self.kill();
        let before = self.snapshot(target);
        let record = before.0.last().unwrap();
        assert_eq!(record["status"], "committed", "{record}");
        assert_eq!(
            record["code_hash"],
            digest(&wat::parse_str(ATTACH_WAT).unwrap())
        );
        assert!(
            record["usage"]["compute"].as_u64().unwrap() > 0,
            "actual native guest"
        );
        assert_eq!(
            record["output_files"]["/logs/stdout"],
            hex::encode(b"attach\n")
        );
        self.config["invite"] = Value::Null;
        self.child = Self::spawn(&self.root, &self.config, "daemon-restart.log");
        let second = accept(router).await;
        let serving = second.clone();
        let connection = service.connection(second.clone(), 1);
        self.second_task = Some(tokio::spawn(async move {
            let _ = serving.serve(connection).await;
        }));
        self.ready().await;
        // New authenticated enrollment is required; an actual uncached status waits
        // for Service::connection to attach it, not an old successful cached status.
        let mut status_args = vec![
            "status".into(),
            "--operator-socket".into(),
            router_root.join("operator.sock").to_str().unwrap().into(),
            "--operation-id".into(),
            "65".repeat(16),
            "--device".into(),
            self.config["device"].as_str().unwrap().into(),
            "--target".into(),
            target.into(),
        ];
        let status = result(cli(std::mem::take(&mut status_args)).await);
        assert_eq!(
            status["result"]["state"], "paused",
            "original explicit pause survives; no restart control"
        );
        assert_eq!(
            result(cli(read_args).await),
            read,
            "original read survives daemon death"
        );
        assert_eq!(
            result(cli(tail_args).await),
            tail,
            "original tail survives daemon death"
        );
        let all = result(cli(next_args).await);
        assert_eq!(
            all["result"], tail["result"],
            "new observation sees exact retained stream"
        );
        // Fresh empty observation at consumed cursor: no skip, rewind or guest step.
        let next = vec![
            "attach".into(),
            "tail".into(),
            "--operator-socket".into(),
            router_root.join("operator.sock").to_str().unwrap().into(),
            "--operation-id".into(),
            "66".repeat(16),
            "--device".into(),
            self.config["device"].as_str().unwrap().into(),
            "--target".into(),
            target.into(),
            "--from-offset".into(),
            cursor.to_string(),
            "--timeout-ms".into(),
            "200".into(),
        ];
        let end = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let out = cli(next.clone()).await;
                let end: Value = serde_json::from_slice(&out.stdout).unwrap();
                if end["receipt"]["state"] != "queued" {
                    break end;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("finite original reaches terminal");
        if end["receipt"]["state"] == "applied" {
            assert_eq!(end["result"], json!({"hex":"","next_offset":cursor}));
        } else {
            assert_eq!(end["error"]["code"], "deadline_exceeded", "{end}");
            assert!(end["result"].is_null());
        }
        // Deterministic cancellation at observed committed admission, NOT a
        // naturally empty highwater response. Retirement wakes the real finite
        // worker; the test does not add a production fault switch or fake peer.
        let mut cancel = next.clone();
        let id_pos = cancel.iter().position(|x| x == "--operation-id").unwrap() + 1;
        let time_pos = cancel.iter().position(|x| x == "--timeout-ms").unwrap() + 1;
        cancel[id_pos] = "67".repeat(16);
        cancel[time_pos] = "5000".into();
        let task = tokio::spawn(cli(cancel.clone()));
        let db = rusqlite::Connection::open_with_flags(
            router_root.join("kernel.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let count:i64 = db.query_row("SELECT count(*) FROM operator_operations WHERE id=?1 AND json_extract(response,'$.receipt.state')='queued'",["67".repeat(16)],|r|r.get(0)).unwrap();
                if count == 1 { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("actual CLI original admitted queued before retirement");
        kernel
            .retire_observation_policy(unsafe { libc::geteuid() })
            .await
            .unwrap();
        let output = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancellation does not wait original five-second deadline")
            .unwrap();
        let cancelled: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(!output.status.success());
        assert_eq!(
            cancelled["error"]["code"], "permission_denied",
            "{cancelled}"
        );
        assert!(cancelled["result"].is_null());
        service.provision_observation().await.unwrap();
        let denied = cli(cancel).await;
        let denied: Value = serde_json::from_slice(&denied.stdout).unwrap();
        assert_eq!(denied["error"]["code"], "permission_denied");
        assert!(
            denied["receipt"].is_null() && denied["result"].is_null(),
            "purged original never resamples"
        );
        // The same peer's next actual tail succeeds: worker/transfer capacity
        // has been released. Never borrow the cancelled ID/cursor.
        let mut recovered = next.clone();
        recovered[id_pos] = "68".repeat(16);
        let offset_pos = recovered.iter().position(|x| x == "--from-offset").unwrap() + 1;
        recovered[offset_pos] = "0".into();
        recovered[time_pos] = "5000".into();
        // Force a separate real transport cancellation exactly after the tail's
        // request write and permit reservation, before credit. This is not a
        // timeout race and uses the production router authorization seam.
        let envelope = |id: u8| {
            json!({"method":"manage.tail_log","target":target,
            "correlation_id":format!("{id:02x}").repeat(16),"timeout_ms":1000,
            "context":{"actor":format!("coglet:{}","33".repeat(32))},"params":{"from_offset":0}})
        };
        let (entered, at_credit) = tokio::sync::oneshot::channel();
        let stream_session = second.clone();
        let req = envelope(0x69);
        let cancelled_stream = tokio::spawn(async move {
            stream_session
                .tail_log_authorized(req, move || async move {
                    entered.send(()).unwrap();
                    std::future::pending().await
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), at_credit)
            .await
            .unwrap()
            .unwrap();
        cancelled_stream.abort();
        assert!(cancelled_stream.await.unwrap_err().is_cancelled());
        // Completion of the next real bounded observation is the asynchronous
        // drain checkpoint; abort() alone acknowledges only sender cancellation.
        assert_eq!(result(cli(recovered).await)["result"], tail["result"]);
        // Both transfer slots must be free simultaneously. Each first-credit
        // callback holds its own real permit until the other has reserved one;
        // a leaked slot cannot pass this barrier by serializing two quick tails.
        let barrier = tokio::sync::Barrier::new(2);
        let pair = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                second.tail_log_authorized(envelope(0x6a), || async {
                    barrier.wait().await;
                    Ok(())
                }),
                second.tail_log_authorized(envelope(0x6b), || async {
                    barrier.wait().await;
                    Ok(())
                })
            )
        })
        .await
        .expect("two simultaneous real transfer permits recovered");
        for reply in [pair.0.unwrap(), pair.1.unwrap()] {
            assert_eq!(reply.terminal["type"], "reply", "{}", reply.terminal);
            assert_eq!(reply.chunks.concat(), prefix);
            assert_eq!(reply.terminal["result"]["next_offset"], cursor);
        }
        self.kill();
        assert_eq!(
            self.snapshot(target),
            before,
            "restart observations/cancellation add no WAL records/logs/guest work"
        );
        // Later enclosing cleanup requires a live device for its explicit stop.
        self.child = Self::spawn(&self.root, &self.config, "daemon-final.log");
        let third = accept(router).await;
        if let Some(task) = self.second_task.take() {
            task.abort();
            let _ = task.await;
        }
        let serving = third.clone();
        let connection = service.connection(third.clone(), 2);
        self.second_task = Some(tokio::spawn(async move {
            let _ = serving.serve(connection).await;
        }));
        self.ready().await;
        let mut fresh_status = vec![
            "status".into(),
            "--operator-socket".into(),
            router_root.join("operator.sock").to_str().unwrap().into(),
            "--operation-id".into(),
            "6c".repeat(16),
            "--device".into(),
            self.config["device"].as_str().unwrap().into(),
            "--target".into(),
            target.into(),
        ];
        assert_eq!(
            result(cli(std::mem::take(&mut fresh_status)).await)["result"]["state"],
            "paused"
        );
        let later = third.request(admin(0x6d, "manage.step")).await.unwrap();
        assert!(
            later.get("error").is_none(),
            "explicit later guest step: {later}"
        );
        let mut suffix_args = next;
        suffix_args[id_pos] = "6e".repeat(16);
        suffix_args[time_pos] = "5000".into();
        let suffix = result(cli(suffix_args).await);
        let suffix_bytes = hex::decode(suffix["result"]["hex"].as_str().unwrap()).unwrap();
        assert!(
            !suffix_bytes.is_empty(),
            "new bytes only after explicit new step"
        );
        assert_eq!(
            suffix["result"]["next_offset"].as_u64().unwrap(),
            cursor + suffix_bytes.len() as u64
        );
        let entries: Vec<Value> = suffix_bytes
            .split_inclusive(|b| *b == b'\n')
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(entries.len(), 2);
        for entry in entries {
            assert_eq!(entry["file_offset"], 7);
            assert_eq!(entry["hex"], hex::encode(b"attach\n"));
        }
        self.second_session = Some(third);
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        if std::thread::panicking() {
            if let Ok(db) = rusqlite::Connection::open_with_flags(
                self.root.join("router/kernel.db"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            ) && let Ok(mut stmt) = db.prepare("SELECT id,response FROM operator_operations")
                && let Ok(rows) = stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
            {
                for row in rows {
                    eprintln!("retained operator response: {row:?}");
                }
            }
            for log in ["daemon-first.log", "daemon-restart.log", "daemon-final.log"] {
                eprintln!(
                    "{log}: {}",
                    std::fs::read_to_string(self.root.join(log)).unwrap_or_default()
                );
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(task) = self.second_task.take() {
            task.abort();
        }
    }
}
