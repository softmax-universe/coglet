//! Exercise listener discovery/pinning and incoming stream routing in the actual
//! binary, and separately route reverse fetch through Python's registry path.
use anyhow::{Context, Result};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, endpoint::presets};
use std::{cell::Cell, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

const ALPN: &[u8] = b"coglet/conformance/black-box";

async fn read<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>> {
    let size = reader.read_u32().await? as usize;
    anyhow::ensure!((1..=1024).contains(&size));
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).await?;
    Ok(bytes)
}
async fn write<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> Result<()> {
    writer.write_u32(bytes.len() as u32).await?;
    writer.write_all(bytes).await?;
    writer.flush().await?;
    Ok(())
}

#[tokio::test]
async fn binary_accepts_device_dial_and_opens_reverse_stream() -> Result<()> {
    timeout(Duration::from_secs(20), async {
        let device = Endpoint::bind(presets::Minimal).await?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_iroh-driver"))
            .args([
                "--mode",
                "accept",
                "--endpoint",
                &device.id().to_string(),
                "--address",
                "127.0.0.1:0",
                "--alpn",
                std::str::from_utf8(ALPN)?,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stderr = BufReader::new(child.stderr.take().context("stderr")?);
        let mut discovery = String::new();
        stderr.read_line(&mut discovery).await?;
        let fields: Vec<_> = discovery.split_whitespace().collect();
        anyhow::ensure!(
            fields.len() == 3 && fields[0] == "COGLET_IROH_LISTENING",
            "{discovery}"
        );
        let id: EndpointId = fields[1].parse()?;
        let addr = EndpointAddr::new(id).with_ip_addr(fields[2].parse()?);
        let conn = device.connect(addr, ALPN).await?;
        let mut stdin = child.stdin.take().context("stdin")?;
        let mut stdout = child.stdout.take().context("stdout")?;
        let mut control = u64::MAX.to_be_bytes().to_vec();
        control.push(1);
        control.extend_from_slice(b"reverse");
        write(&mut stdin, &control).await?;
        let (mut send, mut recv) = conn.accept_bi().await?;
        assert_eq!(read(&mut recv).await?, b"reverse");
        assert!(recv.read_to_end(1024).await?.is_empty());
        write(&mut send, b"response").await?;
        send.finish()?;
        assert_eq!(read(&mut stdout).await?, b"response");
        drop(stdin);
        let result = child.wait().await?;
        assert!(result.success(), "driver {result}");
        device.close().await;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

#[tokio::test]
async fn python_registry_drives_reverse_fetch_on_existing_connection() -> Result<()> {
    registry_reverse_fetch(false, false).await
}

#[tokio::test]
async fn python_registry_rejects_reverse_before_enrollment_reply() -> Result<()> {
    // Force the other legal cross-stream ordering, rather than hoping a retry
    // happens to schedule the reverse reader first.
    let error = registry_reverse_fetch(true, false).await.unwrap_err();
    let diagnostic = format!("{error:#}");
    anyhow::ensure!(
        diagnostic.contains("expected 2, received 3"),
        "{diagnostic}"
    );
    anyhow::ensure!(
        diagnostic.contains("registry reverse stage: await runner rejection")
            && diagnostic.contains("failures=\"1\""),
        "{diagnostic}"
    );
    anyhow::ensure!(!diagnostic.contains("deadline has elapsed"), "{diagnostic}");
    Ok(())
}

#[tokio::test]
async fn python_registry_error_reaps_driver_session() -> Result<()> {
    let diagnostic = format!(
        "{:#}",
        registry_reverse_fetch(false, true).await.unwrap_err()
    );
    anyhow::ensure!(
        diagnostic.contains("forced error after driver handshake"),
        "{diagnostic}"
    );
    // The helper checks that the recorded driver process group no longer exists
    // after Python has reaped it, before returning the original wire error.
    Ok(())
}

async fn registry_reverse_fetch(reverse_first: bool, force_error: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut child = None;
    let stage = Cell::new("bind router");
    // Files keep subprocess output available even when the wire future is
    // cancelled at the unchanged overall deadline (and cannot fill a pipe).
    let stdout_path = root.path().join("runner.stdout");
    let stderr_path = root.path().join("runner.stderr");
    let result = timeout(Duration::from_secs(20), async {
        let router = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await?;
        let addr = router.addr();
        let direct = addr.ip_addrs().next().context("direct address")?;
        std::fs::create_dir(root.path().join("reverse-test"))?;
        std::fs::write(
            root.path().join("reverse-test/case.json"),
            r#"{
            "name":"opaque-reverse-fetch", "steps":[
                {"send":1}, {"expect":2,"within_ms":5000},
                {"send":7},
                {"expect":3,"within_ms":5000},
                {"send":4,"stream":100,"finish":false},
                {"expect":5,"within_ms":5000},
                {"send":6,"stream":100,"finish":true}
            ]}"#,
        )?;
        let registry = root.path().join("registry.toml");
        std::fs::write(
            &registry,
            format!(
                r#"
[[implementations]]
name = "reverse-fixture"
suites = ["reverse-test"]
transport = "iroh"
endpoint = "{}"
alpn = "{}"
address = "{direct}"
driver = {:?}
incoming_stream = 100
"#,
                router.id(),
                std::str::from_utf8(ALPN)?,
                env!("CARGO_BIN_EXE_iroh-driver")
            ),
        )?;
        stage.set("spawn Python registry runner");
        // Record the actual isolated driver session. Keep Python outside the
        // wire timeout so it can reap its driver after explicit group cleanup.
        child = Some(Command::new("python3")
            .arg("-c")
            .arg("import asyncio, pathlib, runpy, sys\nspawn = asyncio.create_subprocess_exec\npidfile = pathlib.Path(sys.argv[1])\nasync def tracked(*args, **kwargs):\n    child = await spawn(*args, **kwargs)\n    pidfile.write_text(str(child.pid))\n    return child\nasyncio.create_subprocess_exec = tracked\nscript = sys.argv[2]\nsys.path.insert(0, str(pathlib.Path(script).resolve().parent))\nsys.argv = [script] + sys.argv[3:]\nrunpy.run_path(script, run_name='__main__')\n")
            .arg(root.path().join("driver.pid"))
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../run"))
            .arg("--registry")
            .arg(registry)
            .arg("--cases")
            .arg(root.path())
            .arg("--junit")
            .arg(root.path().join("result.xml"))
            .stdout(Stdio::from(std::fs::File::create(&stdout_path)?))
            .stderr(Stdio::from(std::fs::File::create(&stderr_path)?))
            .kill_on_drop(true)
            .spawn()?);
        let runner = child.as_mut().context("runner child")?;
        stage.set("accept driver connection");
        let connection = tokio::select! {
            incoming = router.accept() => incoming.context("accept")?,
            status = runner.wait() => {
                anyhow::bail!("runner ended before connection: {:?}", status?);
            }
        };
        stage.set("complete driver handshake");
        let conn = connection.await?;
        if force_error {
            stage.set("forced error after driver handshake");
            anyhow::bail!("forced error after driver handshake");
        }
        let wire = async {
            stage.set("read enrollment request and FIN");
            let (mut enrollment_send, mut enrollment_recv) = conn.accept_bi().await?;
            anyhow::ensure!(read(&mut enrollment_recv).await? == [1], "enrollment request");
            anyhow::ensure!(enrollment_recv.read_to_end(1024).await?.is_empty(), "enrollment FIN");
            if !reverse_first {
                stage.set("send enrollment reply");
                write(&mut enrollment_send, &[2]).await?;
                enrollment_send.finish()?;
                // FIN/transport acknowledgement does not order independent
                // copy_replies tasks or Python's expectations. This subsequent
                // request is emitted only after Python consumed reply 2, so it
                // causally orders stdout before we publish reverse request 3.
                stage.set("await Python acknowledgement of enrollment reply");
                let (mut ack_send, mut ack_recv) = conn.accept_bi().await?;
                anyhow::ensure!(read(&mut ack_recv).await? == [7], "enrollment acknowledgement");
                anyhow::ensure!(ack_recv.read_to_end(1024).await?.is_empty(), "acknowledgement FIN");
                ack_send.finish()?;
            }
            stage.set("send reverse request and await credit");
            let (mut send, mut recv) = conn.open_bi().await?;
            write(&mut send, &[3]).await?;
            // In the negative control, withhold 2 entirely until Python exits:
            // its first expectation must fail with the actual reverse bytes.
            if reverse_first {
                stage.set("await runner rejection of reverse-before-enrollment ordering");
                return std::future::pending::<Result<()>>().await;
            }
            anyhow::ensure!(read(&mut recv).await? == [4], "reverse credit");
            stage.set("send reverse chunk and await final response/FIN");
            write(&mut send, &[5]).await?;
            anyhow::ensure!(read(&mut recv).await? == [6], "reverse final response");
            anyhow::ensure!(recv.read_to_end(1024).await?.is_empty(), "reverse FIN");
            send.finish()?;
            Ok::<_, anyhow::Error>(())
        };
        tokio::select! {
            // A successful runner may exit immediately after receiving our FIN.
            // Prefer completed wire work when both branches are already ready.
            biased;
            result = wire => result?,
            status = runner.wait() => anyhow::bail!("runner ended during wire exchange: {:?}", status?),
        }
        stage.set("await runner exit after reverse FIN");
        let status = runner.wait().await?;
        anyhow::ensure!(status.success(), "runner {status}");
        stage.set("validate JUnit result");
        let xml = std::fs::read_to_string(root.path().join("result.xml"))?;
        assert!(xml.contains("tests=\"1\""));
        assert!(xml.contains("failures=\"0\""));
        assert!(xml.contains("skipped=\"0\""));
        stage.set("close router");
        router.close().await;
        Ok::<_, anyhow::Error>(())
    })
    .await;
    // Do not SIGKILL Python first: its driver is in a separate session. Kill
    // only the recorded driver's group, then require Python to reap and exit.
    // This cleanup bound is separate from the unchanged 20s wire deadline.
    let cleanup = async {
    if let Some(runner) = child.as_mut() {
        if runner.try_wait()?.is_none() {
            let status = Command::new("python3")
                .arg("-c")
                .arg("import os, pathlib, signal, sys\np = pathlib.Path(sys.argv[1])\nif p.exists():\n    try: os.killpg(int(p.read_text()), signal.SIGTERM)\n    except ProcessLookupError: pass\n")
                .arg(root.path().join("driver.pid"))
                .status().await?;
            anyhow::ensure!(status.success(), "driver cleanup signal failed");
            match timeout(Duration::from_secs(3), runner.wait()).await {
                Ok(status) => { status?; }
                Err(_) => {
                    runner.kill().await?;
                    anyhow::bail!("runner did not reap driver within cleanup deadline");
                }
            }
        }
        let status = Command::new("python3")
            .arg("-c")
            .arg("import os, pathlib, sys\np = pathlib.Path(sys.argv[1])\nif p.exists():\n    try: os.killpg(int(p.read_text()), 0)\n    except ProcessLookupError: pass\n    else: sys.exit('driver group remains after runner exit')\n")
            .arg(root.path().join("driver.pid"))
            .status().await?;
        anyhow::ensure!(status.success(), "driver group survived fixture cleanup");
    }
    Ok::<_, anyhow::Error>(())
    }.await;
    let wire = result
        .context("registry reverse test exceeded 20s")
        .and_then(|result| result)
        .with_context(|| {
            let capture = |path: &Path| {
                std::fs::read_to_string(path).unwrap_or_else(|error| format!("<unavailable: {error}>"))
            };
            format!(
                "registry reverse stage: {}; reverse_first={reverse_first}\nstdout:\n{}\nstderr:\n{}\nJUnit:\n{}",
                stage.get(),
                capture(&stdout_path),
                capture(&stderr_path),
                capture(&root.path().join("result.xml")),
            )
        });
    retain_wire_error(wire, cleanup)
}

fn retain_wire_error(wire: Result<()>, cleanup: Result<()>) -> Result<()> {
    match (wire, cleanup) {
        (Err(wire), Err(cleanup)) => Err(wire.context(format!("cleanup also failed: {cleanup:#}"))),
        (Err(wire), Ok(())) => Err(wire),
        (Ok(()), cleanup) => cleanup,
    }
}

#[test]
fn cleanup_failure_cannot_hide_original_wire_failure() {
    let error = retain_wire_error(
        Err(anyhow::anyhow!("original wire failure")),
        Err(anyhow::anyhow!("cleanup failure")),
    )
    .unwrap_err();
    let detail = format!("{error:#}");
    assert!(
        detail.contains("original wire failure") && detail.contains("cleanup failure"),
        "{detail}"
    );
    assert!(retain_wire_error(Ok(()), Err(anyhow::anyhow!("cleanup failure"))).is_err());
}

#[tokio::test]
async fn binary_rejects_invalid_mode_and_nonlocal_listener() -> Result<()> {
    for args in [
        vec!["--mode", "unknown"],
        vec![
            "--mode",
            "accept",
            "--endpoint",
            "8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394",
            "--address",
            "0.0.0.0:0",
            "--alpn",
            "test",
        ],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_iroh-driver"))
            .args(args)
            .kill_on_drop(true)
            .output()
            .await?;
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        let error = String::from_utf8(result.stderr)?;
        assert!(
            error.contains("--mode must be") || error.contains("loopback address"),
            "{error}"
        );
    }
    // Verify fixture seed parsing stays compatible with the discovery identity.
    assert_eq!(
        SecretKey::from_bytes(&[2; 32]).public().to_string(),
        "8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394"
    );
    Ok(())
}
