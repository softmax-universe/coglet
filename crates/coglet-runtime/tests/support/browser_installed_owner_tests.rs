//! Signed installed construction through the actual common-epoch DeviceHandler.
//! Ephemeral fixture keys and a socket-pair browser peer are NOT deployment
//! credentials, typed S4a enrollment, browser effects, or live provider acceptance.
use super::*;
#[path = "browser_installed_owner_denial.rs"]
mod denial;
use coglet_hub::{Store, memory_boundary::Witness};
use std::io::{Read, Write};

macro_rules! owner_case {
    ($name:ident, $mode:literal, $seed:literal) => {
        #[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            super::run($mode, $seed).await;
        }
    };
}
owner_case!(
    installed_router_constructs_from_signed_common_device,
    "owner-live",
    171
);
owner_case!(
    installed_router_requires_independent_browser_keep_grant,
    "owner-no-keep",
    172
);
owner_case!(installed_router_rechecks_stopped_origin, "owner-stop", 173);
owner_case!(
    installed_router_rechecks_stopped_executor,
    "owner-executor-stop",
    174
);

owner_case!(
    installed_router_denies_unapproved_compiled_request,
    "owner-unapproved",
    175
);

fn witness(env: &Env, target: &str) -> Witness {
    Witness {
        hub: env.hub.id(),
        device: env.endpoint.id(),
        target: target.into(),
        scope: Scope {
            actor: env.actor.clone(),
            ticket: Some(env.ticket.clone()),
        },
        grant: Grant {
            method: "hub.start".into(),
            target: Some(target.into()),
            generation: GRANT_GEN,
            expires: T0 + 100_000,
        },
        delegation_generation: DELEGATION_GEN,
    }
}
fn wire(
    peer: &mut std::os::unix::net::UnixStream,
    browser: &mut coglet_runtime::socket::BrowserWorkAdapterSession,
    message: Value,
) {
    let bytes = coglet_runtime::cbor(&message).unwrap();
    peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    peer.write_all(&bytes).unwrap();
    assert!(
        browser
            .poll_receive()
            .unwrap_or_else(|e| panic!("{} admission: {e}", message["type"]))
            .is_ready()
    );
    assert!(browser.poll_control().unwrap().is_ready());
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_owner(
    mode: &str,
    env: &mut Env,
    handler: &DeviceHandler,
    owner: &str,
    binding: &BrowserBinding,
    mut browser: coglet_runtime::socket::BrowserWorkAdapterSession,
    mut peer: std::os::unix::net::UnixStream,
) {
    let runtime = handler.share_service(&binding.browser_executor).unwrap();
    let now = || {
        runtime
            .lock()
            .unwrap()
            .supervised_clock_mapping()
            .unwrap()
            .0
    };
    wire(
        &mut peer,
        &mut browser,
        json!({"type":"hello","body":{
        "surface":binding.browser_adapter,"offer":{"versions":["0.2","0.1"]},"clock":now(),
        "correlation_id":"a".repeat(32)}}),
    );
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let mut header = [0; 4];
    peer.read_exact(&mut header).unwrap();
    let mut reply = vec![0; u32::from_be_bytes(header) as usize];
    peer.read_exact(&mut reply).unwrap();
    let reply: Value = coglet_types::decode_profile(&reply)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(reply["type"], "hello_reply");
    let catalog: Value = serde_json::from_str(BROWSER).unwrap();
    let mut entries = Vec::new();
    for (name, resources) in catalog["entries"].as_object().unwrap() {
        if name != "browser.control" {
            continue;
        }
        let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
        for (op, spec) in catalog["operations"].as_object().unwrap() {
            if spec["entry"] != *name
                || !matches!(
                    op.as_str(),
                    "browser.open" | "browser.keep" | "browser.stopped"
                )
            {
                continue;
            }
            let direction = match spec["direction"].as_str().unwrap() {
                "event" => "events",
                "read" => "reads",
                _ => "actions",
            };
            entry[direction].as_array_mut().unwrap().push(json!(op));
            entry["schemas"][op] = spec["input"].clone();
        }
        entries.push(entry);
    }
    wire(
        &mut peer,
        &mut browser,
        json!({"type":"capabilities","body":{
        "revision":1,"clock":now(),"entries":entries,"correlation_id":"b".repeat(32)}}),
    );
    let operations = if mode == "owner-no-keep" {
        vec!["browser.open", "browser.stopped"]
    } else {
        vec!["browser.open", "browser.keep", "browser.stopped"]
    };
    wire(
        &mut peer,
        &mut browser,
        json!({"type":"grants","body":{
        "epoch":1,"entries":[{"coglet":binding.browser_executor,"operations":operations,
        "resources":[],"expires":now()+30_000_000}],"correlation_id":"c".repeat(32)}}),
    );
    let store_path = env.root.join("authority.sqlite");
    let origin_witness = witness(env, owner);
    let executor_witness = witness(env, &binding.browser_executor);
    let result = coglet_hub::browser_installed_owner::open(
        Store::open(&store_path).unwrap(),
        handler,
        &"1".repeat(32),
        binding,
        browser,
        origin_witness,
        executor_witness,
        Duration::from_secs(30),
    )
    .await;
    if mode == "owner-no-keep" {
        assert!(
            result.is_err(),
            "intent grants cannot substitute browser.keep"
        );
    } else {
        let mut router = result.expect("actual signed installed construction");
        assert!(
            !router.poll().unwrap(),
            "idle compiled guests manufacture no work/result"
        );
        if mode == "owner-unapproved" {
            denial::deny_without_execution_approval(env, handler, owner, &mut router, &mut peer)
                .await;
        }
        if matches!(mode, "owner-stop" | "owner-executor-stop") {
            env.coglet = if mode == "owner-stop" {
                owner.into()
            } else {
                binding.browser_executor.clone()
            };
            let request = env.request("hub.stop", json!({}));
            let reply = env.call(request).await;
            assert_eq!(reply["result"]["state"], "applied", "{reply}");
            assert!(
                router.poll().is_err(),
                "stopped actual origin retires owner"
            );
            assert!(router.poll().is_err(), "retirement is sticky");
        }
        drop(router);
    }
    // The idle poll can legitimately publish a public health frame. Verify
    // complete frames, not a raw zero-byte assertion that confuses that control
    // traffic with a browser effect. EOF must still follow on this SAME channel.
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    let mut cursor = 0;
    while cursor < bytes.len() {
        assert!(bytes.len() - cursor >= 4, "no partial control header");
        let len = u32::from_be_bytes(bytes[cursor..cursor + 4].try_into().unwrap()) as usize;
        cursor += 4;
        assert!(bytes.len() - cursor >= len, "no partial control body");
        let message: Value = coglet_types::decode_profile(&bytes[cursor..cursor + len])
            .unwrap()
            .deserialized()
            .unwrap();
        assert!(
            matches!(
                message["type"].as_str(),
                Some("health" | "hello_reply" | "error")
            ),
            "no browser act/read after failure or drop"
        );
        cursor += len;
    }
}
