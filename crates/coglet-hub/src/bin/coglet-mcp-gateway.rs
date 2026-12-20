//! Explicitly started hub-side companion service, never a Softmax Mac listener.
//! Secrets come from host-provisioned private files, never CLI values or coglets.
#[cfg(unix)]
mod unix {
    use coglet_hub::mcp_gateway::*;
    use serde::Deserialize;
    use std::{
        collections::BTreeMap,
        fs::OpenOptions,
        io::Read,
        net::SocketAddr,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        bind: SocketAddr,
        public_gateway_url: String,
        composio_api_base_url: String,
        vendor_key_file: Option<String>,
        /// Fixed broker export; mutually exclusive with the private-file source.
        vendor_key_env: Option<String>,
        cleanup_directory: String,
        /// SHA-256 of 256-bit random node credentials, not human passwords.
        node_credential_sha256: BTreeMap<String, String>,
        servers: BTreeMap<String, ServerPolicy>,
        lease_ttl_secs: u64,
    }
    // Open then validate that exact descriptor: no path stat/open substitution.
    fn private_file(path: &Path) -> Result<Vec<u8>, &'static str> {
        if !path.is_absolute() {
            return Err("private file path must be absolute");
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| "cannot open private file")?;
        let meta = file.metadata().map_err(|_| "cannot inspect private file")?;
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o777 != 0o600
            || meta.nlink() != 1
            || meta.len() > 65536
        {
            return Err("private file must be owned regular 0600 single-link and bounded");
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read private file")?;
        if bytes.len() > 65536 {
            return Err("private file too large");
        }
        Ok(bytes)
    }
    fn identifier(s: &str, max: usize) -> bool {
        !s.is_empty()
            && s.len() <= max
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }
    fn policy(config: &Config) -> Result<GatewayPolicy, &'static str> {
        if config.node_credential_sha256.is_empty()
            || config.node_credential_sha256.len() > 4096
            || config.servers.len() > 64
        {
            return Err("policy bounds");
        }
        let mut nodes = BTreeMap::new();
        let mut credentials = std::collections::BTreeSet::new();
        for (node, digest) in &config.node_credential_sha256 {
            if !identifier(node, 128)
                || digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid node policy");
            }
            let digest: [u8; 32] = hex::decode(digest)
                .map_err(|_| "node digest")?
                .try_into()
                .map_err(|_| "node digest")?;
            if !credentials.insert(digest) {
                return Err("duplicate node credential");
            }
            nodes.insert(
                node.clone(),
                NodePolicy {
                    credential_sha256: digest,
                },
            );
        }
        for (server, p) in &config.servers {
            if !identifier(server, 64)
                || !identifier(&p.toolkit, 64)
                || !identifier(&p.vendor_user_id, 128)
                || p.reviewed_tools.is_empty()
                || p.reviewed_tools.len() > 4096
                || p.reviewed_tools.iter().any(|t| !identifier(t, 128))
                || p.required_arguments.len() > p.reviewed_tools.len()
                || p.required_arguments.iter().any(|(tool, fields)| {
                    !p.reviewed_tools.contains(tool)
                        || fields.is_empty()
                        || fields.len() > 64
                        || fields.keys().any(|field| !identifier(field, 128))
                })
                || p.accounts.is_empty()
                || p.accounts.len() > 16
                || p.nodes.is_empty()
                || p.nodes.iter().any(|n| !nodes.contains_key(n))
            {
                return Err("invalid server policy");
            }
            let mut accounts = std::collections::BTreeSet::new();
            for a in &p.accounts {
                if !identifier(&a.id, 128)
                    || !accounts.insert(&a.id)
                    || a.label.len() > 128
                    || !identifier(&a.connected_account_id, 128)
                {
                    return Err("invalid account binding");
                }
            }
        }
        Ok(GatewayPolicy {
            nodes,
            servers: config.servers.clone(),
        })
    }
    pub fn run() -> Result<(), &'static str> {
        let args: Vec<_> = std::env::args_os().collect();
        if args.len() != 2 {
            return Err("usage: coglet-mcp-gateway /absolute/private/config.json");
        }
        let bytes = private_file(Path::new(&args[1]))?;
        let config: Config =
            serde_json::from_slice(&bytes).map_err(|_| "invalid closed gateway config")?;
        if !config.bind.ip().is_loopback() {
            return Err("bind must be loopback behind a trusted TLS terminator");
        }
        let policy = policy(&config)?;
        let key = vendor_key(&config, |name| std::env::var(name).ok())?;
        let vendor = ComposioVendor::new(&config.composio_api_base_url, Secret::new(key), 131072)
            .map_err(|_| "invalid HTTPS vendor configuration")?;
        let mut options = GatewayConfig::new(config.public_gateway_url.clone());
        options.lease_ttl_secs = config.lease_ttl_secs;
        run_gateway(config, policy, vendor, options)
    }
    fn vendor_key(
        config: &Config,
        env: impl FnOnce(&str) -> Option<String>,
    ) -> Result<String, &'static str> {
        let key = match (&config.vendor_key_file, &config.vendor_key_env) {
            (Some(path), None) => String::from_utf8(private_file(Path::new(path))?)
                .map_err(|_| "invalid vendor key")?,
            (None, Some(name)) if name == "COMPOSIO_API_KEY" => {
                env(name).ok_or("broker vendor key unavailable")?
            }
            _ => return Err("choose exactly one vendor key source"),
        };
        let key = key.strip_suffix('\n').unwrap_or(&key);
        if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            return Err("invalid vendor key");
        }
        Ok(key.to_owned())
    }
    fn run_gateway(
        config: Config,
        policy: GatewayPolicy,
        vendor: ComposioVendor,
        options: GatewayConfig,
    ) -> Result<(), &'static str> {
        let journal = Arc::new(
            SessionJournal::open(
                Path::new(&config.cleanup_directory),
                options.max_total_leases,
            )
            .map_err(|_| "cannot open private session journal")?,
        );
        let gateway = Arc::new(
            Gateway::with_journal(policy, Arc::new(vendor), options, None, journal)
                .map_err(|_| "invalid gateway options")?,
        );
        // Install before opening the listener. Handler performs only atomic store.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = stop as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) != 0
                || libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0
            {
                return Err("cannot install termination handlers");
            }
        }
        let server = GatewayServer::bind(config.bind, gateway.clone(), ServerConfig::default())
            .map_err(|_| "cannot bind gateway")?;
        println!(
            "{}",
            serde_json::json!({"listening":server.local_addr().to_string()})
        );
        let mut next_retry = std::time::Instant::now() + Duration::from_secs(30);
        while !STOP.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            // sweep is bounded by per-vendor-request deadlines; all leases also
            // enforce their expiry directly on every request, not just this poll.
            gateway.sweep();
            if std::time::Instant::now() >= next_retry {
                gateway.retry_vendor_deletions();
                next_retry = std::time::Instant::now() + Duration::from_secs(30);
            }
        }
        server.shutdown();
        gateway.update_policy(GatewayPolicy::default()); // also fences in-progress lease issuance
        if gateway.retry_vendor_deletions() != 0 {
            return Err("vendor cleanup pending; operator must reconcile sessions");
        }
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        fn config() -> Config {
            serde_json::from_value(serde_json::json!({
                "bind":"127.0.0.1:0", "public_gateway_url":"https://hub.test/mcp/v1/gateway",
                "composio_api_base_url":"https://backend.composio.dev", "vendor_key_env":"COMPOSIO_API_KEY",
                "cleanup_directory":"/private", "node_credential_sha256":{"node":"a".repeat(64)},
                "servers":{"calendar":{"toolkit":"googlecalendar","vendor_user_id":"user",
                    "reviewed_tools":["GOOGLECALENDAR_FIND_EVENT"],"required_arguments":{"GOOGLECALENDAR_FIND_EVENT":{"calendar_id":"acceptance"}},
                    "accounts":[{"id":"test","label":"Test","connected_account_id":"ca_test"}],"nodes":["node"]}},
                "lease_ttl_secs":300
            })).unwrap()
        }
        #[test]
        fn broker_source_is_explicit_exclusive_and_closed() {
            let mut c = config();
            assert_eq!(
                vendor_key(&c, |n| {
                    assert_eq!(n, "COMPOSIO_API_KEY");
                    Some("test-key\n".into())
                })
                .unwrap(),
                "test-key"
            );
            assert!(vendor_key(&c, |_| None).is_err());
            for key in ["", "with space", "with\nnewline", &"x".repeat(4097)] {
                assert!(vendor_key(&c, |_| Some(key.into())).is_err());
            }
            c.vendor_key_file = Some("/nonexistent".into());
            assert!(vendor_key(&c, |_| panic!("must not read env")).is_err());
            c.vendor_key_file = None;
            c.vendor_key_env = Some("OTHER_KEY".into());
            assert!(vendor_key(&c, |_| panic!("must not read env")).is_err());
            c.vendor_key_env = None;
            assert!(vendor_key(&c, |_| panic!("must not read env")).is_err());
        }
        #[test]
        fn pinned_arguments_require_reviewed_tools_and_bounded_fields() {
            let mut c = config();
            assert!(policy(&c).is_ok());
            c.servers
                .get_mut("calendar")
                .unwrap()
                .required_arguments
                .insert("UNREVIEWED".into(), Default::default());
            assert!(policy(&c).is_err());
            let mut c = config();
            c.servers
                .get_mut("calendar")
                .unwrap()
                .required_arguments
                .get_mut("GOOGLECALENDAR_FIND_EVENT")
                .unwrap()
                .clear();
            assert!(policy(&c).is_err());
        }
    }
}
fn main() {
    #[cfg(unix)]
    if let Err(message) = unix::run() {
        eprintln!("MCP gateway: {message}");
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    {
        eprintln!("MCP gateway requires Unix private-file and termination semantics");
        std::process::exit(1);
    }
}
