use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use coglet_cli::{
    checked, enrollment, inspect, package_setup, private_file, read, read_json, replay, run_daemon,
    sandbox_job,
};
use serde_json::{Value, json};
use std::{net::SocketAddr, path::PathBuf, process::Command};

#[derive(Parser)]
#[command(
    name = "coglet",
    version,
    about = "Build, run and replay private local Wasm sandboxes; enroll device identities",
    long_about = "Coglet sandbox CLI. Runs real Wasm under cogletd with explicit local grants; never dispatches effects or contacts providers during replay. Local packages are unsigned, not hub publications."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
    /// Offline pinned JSON view authoring and snapshot-only index preview
    #[command(subcommand)]
    ViewCatalog(coglet_cli::view_catalog::Command),
    /// Validate and R3-rewrite a Wasm + manifest into a new unsigned package
    Build {
        #[arg(long)]
        wasm: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        source_tree: String,
        #[arg(long)]
        recipe: PathBuf,
        #[arg(long)]
        policy: PathBuf,
        #[arg(long)]
        output: PathBuf,
        /// Optionally compile this trusted local Cargo project before packaging --wasm
        #[arg(long)]
        cargo_manifest: Option<PathBuf>,
        #[arg(long, default_value = "wasm32-unknown-unknown")]
        target: String,
    },
    /// Run explicit event batches in a child cogletd; save a private frozen trace
    Run {
        package: PathBuf,
        #[arg(long)]
        events: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        catalog: Option<PathBuf>,
        #[arg(long)]
        grants: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        seed: u64,
        /// Default: cogletd alongside this executable (not an ambient PATH binary)
        #[arg(long)]
        cogletd: Option<PathBuf>,
    },
    /// Independently re-execute a journal with package-pinned real Wasm
    Replay {
        trace: PathBuf,
        #[arg(long)]
        package: PathBuf,
    },
    /// Validate a trace and print only run metadata, not private files or events
    Inspect { trace: PathBuf },
    /// Start a private stdio MCP session on a supervisor-selected MOCK fixture only
    DevMcp {
        #[arg(long)]
        fixture: PathBuf,
        /// Explicit process-local development grant; never inferred from fixture contents
        #[arg(long)]
        dev_grant: bool,
        /// Atomically publish private committed recordings after successful changes
        #[arg(long)]
        checkpoint_out: Option<PathBuf>,
        /// Independently verify and continue a private recording of this exact fixture
        #[arg(long)]
        resume: Option<PathBuf>,
    },
    /// Query step metadata in ONE frozen trace (16 MiB/4096 steps max); no payloads
    JournalQuery {
        trace: PathBuf,
        #[command(flatten)]
        query: coglet_cli::journal_query::Query,
    },
    /// List metadata for *.json frozen traces in a local directory (sorted by name)
    List { directory: PathBuf },
    /// Create a new private device key; print its public node ID
    Identity { path: PathBuf },
    /// Enroll this device with a pinned hub; invite is read from a private file
    Enroll {
        #[arg(long)]
        identity: PathBuf,
        #[arg(long)]
        hub: String,
        #[arg(long)]
        address: SocketAddr,
        #[arg(long)]
        invite_file: Option<PathBuf>,
    },
    /// Provision a NEW receiver Authority from explicit public pins and signed delegations
    ProvisionReceiver {
        /// Private JSON plan; no private keys, invitation tokens or implicit grants
        #[arg(long)]
        plan: PathBuf,
        /// New database path in a private directory; never replaces existing state
        #[arg(long)]
        output: PathBuf,
    },
    /// Repair only omitted hub.receipt using a higher retained-key delegation
    RecoverReceiverReceipt {
        #[arg(long)]
        plan: PathBuf,
        #[arg(long)]
        authority: PathBuf,
    },
    /// Build/sign, transfer, install and start through the router's local admin socket
    Deploy(Deployment),
    /// Build/sign and transfer only; does not install or start
    Push(Deployment),
    /// Obtain a durable runtime status observation (fresh ID for a fresh sample)
    Status(Lifecycle),
    /// Stop at a confirmed runtime boundary
    Stop(Lifecycle),
    /// Quiesced host backup (daemon stopped): WAL-locked, SQLite online backup, manifest digest
    Backup {
        #[arg(long)]
        config: PathBuf,
        /// New archive directory; never overwritten
        #[arg(long)]
        output: PathBuf,
        /// New private file for the manifest digest; keep it outside the archive
        #[arg(long)]
        digest_out: PathBuf,
    },
    /// Restore an archive into a NEW isolated root and replay its traces; never activates it
    VerifyBackup {
        #[arg(long)]
        archive: PathBuf,
        /// File holding the trusted manifest digest written by `backup`
        #[arg(long)]
        digest_file: PathBuf,
        #[arg(long)]
        restore_root: PathBuf,
    },
    /// Live-hub state export and offline replica (never blocks writers, never exports secrets)
    #[command(subcommand)]
    Hub(HubCommand),
    /// Read-only manage observations through the router (ADR-0047 local-2); no write or control
    #[command(subcommand)]
    Attach(Attach),
}

#[derive(Subcommand)]
enum HubCommand {
    /// WAL-safe snapshot of a running hub into a NEW archive; secrets are denied and listed
    Export {
        #[arg(long)]
        config: PathBuf,
        /// New archive file; never overwritten
        #[arg(long)]
        output: PathBuf,
        /// Wrap the unchanged archive in a streaming zstd frame (plain by default)
        #[arg(long)]
        zstd: bool,
    },
    /// Unpack an export into a NEW isolated offline root, then re-check and replay it
    Replica {
        archive: PathBuf,
        /// New private replica directory
        #[arg(long)]
        root: PathBuf,
    },
}

#[derive(Subcommand)]
enum Attach {
    /// One bounded manage.read; a retry with the same ID returns the original observation
    Read {
        #[command(flatten)]
        local: Lifecycle,
        #[arg(long)]
        path: String,
        #[arg(long, default_value_t = 0)]
        offset: u64,
        #[arg(long, default_value_t = 65536)]
        limit: u64,
    },
    /// One bounded manage.tail_log from an explicit cursor; advance only to next_offset
    Tail {
        #[command(flatten)]
        local: Lifecycle,
        #[arg(long, default_value_t = 0)]
        from_offset: u64,
    },
}

#[derive(clap::Args)]
struct Lifecycle {
    /// Local ADR-0018 socket on the router host; never a forwarded socket
    #[arg(long)]
    operator_socket: PathBuf,
    /// Stable 32-hex ID; retain and retry the SAME ID/intent after unknown outcomes
    #[arg(long)]
    operation_id: String,
    #[arg(long)]
    device: String,
    #[arg(long)]
    target: String,
    #[arg(long, default_value_t = 30000, value_parser = clap::value_parser!(u64).range(1..=300000))]
    timeout_ms: u64,
}
#[derive(clap::Args)]
struct Deployment {
    #[command(flatten)]
    local: Lifecycle,
    #[arg(long)]
    source_tree: String,
    /// Trusted router-provisioned recipe reference, not a local path or command
    #[arg(long)]
    build_profile: String,
    #[arg(long)]
    delegation_id: String,
}
async fn operator(
    op: &str,
    local: Lifecycle,
    build: Option<(String, String, String)>,
) -> Result<Value> {
    let mut params = json!({"device":local.device,"target":local.target});
    if let Some((commit, profile, delegation)) = build {
        params["source_tree"] = json!(commit);
        params["build_profile"] = json!(profile);
        params["delegation_id"] = json!(delegation);
    }
    let request = coglet_cli::operator::request(op, &local.operation_id, local.timeout_ms, params)?;
    coglet_cli::operator::call(&local.operator_socket, &request).await
}

async fn execute(cli: Cli) -> Result<Value> {
    match cli.command {
        Commands::Build {
            wasm,
            manifest,
            source_tree,
            recipe,
            policy,
            output,
            cargo_manifest,
            target,
        } => {
            // Fail before launching arbitrary trusted build scripts on a bad manifest.
            let m = read_json(&manifest)?;
            checked("manifest", &m)?;
            checked("hub-hash", &json!(source_tree))?;
            ensure!(!output.exists(), "output already exists");
            read(&recipe, 1024 * 1024)?;
            read(&policy, 1024 * 1024)?;
            if let Some(cargo_manifest) = cargo_manifest {
                ensure!(
                    ["wasm32-unknown-unknown", "wasm32-wasip1"].contains(&target.as_str()),
                    "unsupported Wasm target"
                );
                let pages = m["budgets"]["memory_pages"].as_u64().unwrap();
                let maximum = pages.checked_mul(65536).context("memory limit overflow")?;
                let flags = format!("-C link-arg=--max-memory={maximum}");
                let result = Command::new("cargo")
                    .args([
                        "build",
                        "--locked",
                        "--release",
                        "--lib",
                        "--message-format=json-render-diagnostics",
                        "--target",
                        &target,
                        "--manifest-path",
                    ])
                    .arg(cargo_manifest)
                    .env_remove("CARGO_ENCODED_RUSTFLAGS")
                    .env("RUSTFLAGS", flags)
                    .stderr(std::process::Stdio::inherit())
                    .output()
                    .context("compile trusted Cargo guest")?;
                ensure!(result.status.success(), "Cargo guest build failed");
                let expected = wasm
                    .canonicalize()
                    .context("compiled --wasm path missing")?;
                let mut matching = false;
                for line in std::str::from_utf8(&result.stdout)?.lines() {
                    let message: Value =
                        serde_json::from_str(line).context("Cargo JSON message")?;
                    if message["reason"] == "compiler-artifact" {
                        for file in message["filenames"]
                            .as_array()
                            .context("Cargo artifact filenames")?
                        {
                            if let Some(file) = file.as_str()
                                && file.ends_with(".wasm")
                                && std::path::Path::new(file).canonicalize()? == expected
                            {
                                matching = true;
                            }
                        }
                    }
                }
                ensure!(matching, "--wasm is not an artifact of this Cargo build");
            }
            coglet_cli::build(&wasm, &manifest, &source_tree, &recipe, &policy, &output)
        }
        Commands::Run {
            package,
            events,
            output,
            catalog,
            grants,
            seed,
            cogletd,
        } => {
            ensure!(!output.exists(), "trace output already exists");
            let setup = package_setup(&package)?;
            let catalog = catalog
                .map(|p| read_json(&p))
                .transpose()?
                .unwrap_or(json!([]));
            let grants = grants.map(|p| read_json(&p)).transpose()?.unwrap_or(
                json!({"coglet":setup["manifest"]["id"],"operations":[],"resources":[]}),
            );
            let id = hex::encode(&iroh::SecretKey::generate().to_bytes()[..16]);
            let job = sandbox_job(setup, read_json(&events)?, catalog, grants, &id, seed)?;
            let daemon = cogletd.unwrap_or(std::env::current_exe()?.with_file_name("cogletd"));
            let trace = run_daemon(&daemon, &job)?;
            private_file(&output, &serde_json::to_vec(&trace)?)?;
            let mut summary = inspect(&trace)?;
            summary["trace"] = json!(output);
            Ok(summary)
        }
        Commands::Replay { trace, package } => replay(&package, &read_json(&trace)?),
        Commands::Inspect { trace } => inspect(&read_json(&trace)?),
        Commands::ViewCatalog(command) => command.execute(),
        Commands::DevMcp {
            fixture,
            dev_grant,
            checkpoint_out,
            resume,
        } => {
            ensure!(dev_grant, "dev grant required");
            if let Some(path) = &checkpoint_out
                && path.exists()
            {
                ensure!(
                    path.canonicalize()? != fixture.canonicalize()?,
                    "checkpoint output must not replace the supervisor fixture"
                );
            }
            let mut session = coglet_cli::dev_surface::Session::new(
                serde_json::from_slice(&read(&fixture, 16 * 1024 * 1024)?)?,
                dev_grant,
            )?;
            if let Some(path) = resume {
                session.resume_checkpoint(&path)?;
            }
            if let Some(path) = checkpoint_out {
                session.checkpoint_out(&path);
            }
            coglet_cli::dev_surface::serve(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
                &mut session,
            )?;
            // MCP owns stdout; do not append the ordinary CLI summary.
            std::process::exit(0);
        }
        Commands::JournalQuery { trace, query } => {
            coglet_cli::journal_query::query_file(&trace, &query)
        }
        Commands::List { directory } => {
            let mut paths = std::fs::read_dir(&directory)
                .with_context(|| format!("read trace directory {}", directory.display()))?
                .map(|e| e.map(|e| e.path()))
                .collect::<std::io::Result<Vec<_>>>()
                .with_context(|| {
                    format!("read entries in trace directory {}", directory.display())
                })?;
            paths.sort();
            let mut results = Vec::new();
            for path in paths {
                if path.extension().is_some_and(|e| e == "json") && path.is_file() {
                    // Do not silently omit corrupted runs.
                    let mut item = inspect(&read_json(&path)?)
                        .with_context(|| format!("invalid run {}", path.display()))?;
                    item["trace"] = json!(path);
                    results.push(item);
                }
            }
            Ok(json!(results))
        }
        Commands::Identity { path } => enrollment::identity(&path),
        Commands::Enroll {
            identity,
            hub,
            address,
            invite_file,
        } => {
            checked("node-id", &json!(hub))?;
            let invite = invite_file
                .map(|p| -> Result<String> {
                    let raw = coglet_cli::read_private(&p, 65)?;
                    let value = std::str::from_utf8(&raw)?
                        .strip_suffix('\n')
                        .unwrap_or(std::str::from_utf8(&raw)?)
                        .to_owned();
                    // Exact token; no case/whitespace normalization.
                    checked("hub-secret", &json!(value))
                        .map_err(|_| anyhow::anyhow!("invalid invitation format (redacted)"))?;
                    Ok(value)
                })
                .transpose()?;
            enrollment::enroll(&identity, hub.parse()?, address, invite.as_deref()).await
        }
        Commands::RecoverReceiverReceipt { plan, authority } => {
            coglet_cli::receiver_recovery::recover(&plan, &authority)
        }
        Commands::ProvisionReceiver { plan, output } => {
            coglet_cli::receiver::provision(&plan, &output)
        }
        Commands::Deploy(d) => {
            operator(
                "deploy",
                d.local,
                Some((d.source_tree, d.build_profile, d.delegation_id)),
            )
            .await
        }
        Commands::Push(d) => {
            operator(
                "push",
                d.local,
                Some((d.source_tree, d.build_profile, d.delegation_id)),
            )
            .await
        }
        Commands::Status(local) => operator("status", local, None).await,
        Commands::Stop(local) => operator("stop", local, None).await,
        Commands::Attach(a) => {
            let (op, local, observation) = match a {
                Attach::Read {
                    local,
                    path,
                    offset,
                    limit,
                } => (
                    "manage.read",
                    local,
                    json!({"path":path,"offset":offset,"limit":limit}),
                ),
                Attach::Tail { local, from_offset } => {
                    ("manage.tail_log", local, json!({"from_offset":from_offset}))
                }
            };
            let request = coglet_cli::operator::attach_request(
                op,
                &local.operation_id,
                local.timeout_ms,
                &local.device,
                &local.target,
                observation,
            )?;
            coglet_cli::operator::call(&local.operator_socket, &request).await
        }
        Commands::Backup {
            config,
            output,
            digest_out,
        } => {
            let config = coglet_cli::backup::load_config(&config)?;
            let digest = coglet_cli::backup::backup(&config, &output)?;
            private_file(&digest_out, format!("{digest}\n").as_bytes())?;
            Ok(json!({"archive": output, "manifest_sha256": digest}))
        }
        Commands::Hub(HubCommand::Export {
            config,
            output,
            zstd,
        }) => coglet_cli::hub_export::export_with_compression(
            &coglet_cli::hub_export::load_config(&config)?,
            &output,
            zstd,
        ),
        Commands::Hub(HubCommand::Replica { archive, root }) => {
            coglet_cli::hub_export::replica(&archive, &root)
        }
        Commands::VerifyBackup {
            archive,
            digest_file,
            restore_root,
        } => {
            let raw = read(&digest_file, 128)?;
            let digest = std::str::from_utf8(&raw)?.trim_end_matches('\n');
            coglet_cli::backup::verify(&archive, digest, &restore_root)
        }
    }
}
#[tokio::main]
async fn main() {
    match execute(Cli::parse()).await {
        Ok(value) => {
            println!("{}", serde_json::to_string(&value).expect("JSON value"));
            if value["version"]
                .as_str()
                .is_some_and(|v| v.starts_with("local-"))
                && !coglet_cli::operator::applied(&value)
            {
                eprintln!(
                    "coglet: operator operation not applied; retain this receipt and retry identical intent with the SAME operation ID (fresh ID only for a new operation)"
                );
                std::process::exit(if value["receipt"]["state"] == "queued" {
                    3
                } else {
                    1
                });
            }
        }
        Err(error) => {
            eprintln!("coglet: {error:#}");
            std::process::exit(1);
        }
    }
}
