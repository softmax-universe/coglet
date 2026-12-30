use super::super::tests::{USER, composio};
use super::*;
use std::sync::{Arc, mpsc::Receiver};

type World = Arc<Mutex<Vec<Value>>>;
type Asked = Receiver<(String, Value)>;

fn connection(id: &str, status: &str, created: &str, address: &str) -> Value {
    json!({"id":id,"status":status,"user_id":USER,"auth_config":{"id":"ac_1"},
        "created_at":created,"address":address})
}

fn two() -> Vec<Value> {
    vec![
        connection("ca_new", "ACTIVE", "2026-02", "work@example.com"),
        connection("ca_old", "ACTIVE", "2026-01", "home@example.com"),
    ]
}

/// A Composio that keeps these sign-ins and forgets the ones it is told to.
fn keeping(connections: Vec<Value>) -> (Accounts, Asked, World) {
    keeping_with_hook(connections, |_, _| {})
}

fn keeping_with_hook(
    connections: Vec<Value>,
    before: impl Fn(&str, &Value) + Send + Sync + 'static,
) -> (Accounts, Asked, World) {
    let world = Arc::new(Mutex::new(connections));
    let kept = world.clone();
    let (accounts, asked) = composio(move |asked, body| {
        before(asked, body);
        let mut kept = kept.lock().unwrap();
        let found = if asked.contains("/auth_configs") {
            json!({"items":[{"id":"ac_1","name":"softmax-gmail-full-1"}]})
        } else if let Some(path) = asked.strip_prefix("DELETE /api/v3.1/connected_accounts/") {
            let id = path.split('?').next().unwrap();
            kept.retain(|c| c["id"] != id);
            json!({})
        } else if asked.contains("/connected_accounts/link") {
            json!({"redirect_url":"https://connect.composio.dev/link/lk_2"})
        } else if asked.contains("/connected_accounts") {
            let active = asked.contains("statuses=ACTIVE");
            let items: Vec<_> = kept
                .iter()
                .filter(|c| !active || c["status"] == "ACTIVE")
                .collect();
            let offset = asked
                .split("cursor=")
                .nth(1)
                .and_then(|s| s.split('&').next().unwrap().parse::<usize>().ok())
                .unwrap_or(0);
            let next = (offset + 50 < items.len()).then(|| (offset + 50).to_string());
            let page: Vec<_> = items.into_iter().skip(offset).take(50).collect();
            json!({"items":page,"next_cursor":next})
        } else if body["endpoint"] == PROFILE {
            let of = kept
                .iter()
                .find(|c| c["id"] == body["connected_account_id"]);
            json!({"status":200,"data":{"emailAddress":of.unwrap()["address"]}})
        } else {
            json!({"status":200,"data":{"resultSizeEstimate":0}})
        };
        (200, found)
    });
    (accounts, asked, world)
}

fn ask(accounts: &Accounts, action: &str, id: Option<&str>) -> Value {
    let mut asked = json!({"kind":"account","service":"gmail","do":action});
    if let Some(id) = id {
        asked["account"] = json!(id);
    }
    accounts.settings(&asked)
}

/// The account that a search reads, or why none is read.
fn read(accounts: &Accounts, asked: &Asked) -> Result<String, String> {
    let _ = asked.try_iter().count();
    let answer = accounts.read(private::GMAIL, &json!({"query":"x"}));
    if let Some(error) = answer["error"].as_str() {
        return Err(error.into());
    }
    let (_, body) = asked.try_iter().last().unwrap();
    Ok(body["connected_account_id"].as_str().unwrap().into())
}

fn changes(asked: &Asked) -> Vec<String> {
    let all = asked.try_iter().map(|(path, _)| path);
    all.filter(|p| p.starts_with("DELETE ") || p.contains("/link"))
        .collect()
}

#[test]
fn two_accounts_are_listed_and_the_chosen_one_is_read() {
    let (accounts, asked, _) = keeping(two());
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_old", "the first one");
    let listed = ask(&accounts, "status", None);
    assert_eq!(listed["state"], "connected");
    assert_eq!(
        listed["accounts"],
        json!([
            {"id":"ca_old","address":"home@example.com","expired":false,"default":true},
            {"id":"ca_new","address":"work@example.com","expired":false,"default":false},
        ])
    );
    let listed = ask(&accounts, "default", Some("ca_new"));
    assert_eq!(listed["accounts"][1]["default"], true);
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_new");
}

#[test]
fn only_add_makes_a_second_sign_in() {
    let (accounts, asked, _) = keeping(vec![two().remove(1)]);
    assert_eq!(ask(&accounts, "connect", None)["state"], "connected");
    assert_eq!(changes(&asked), Vec::<String>::new());
    let added = ask(&accounts, "add", None);
    assert_eq!(added["state"], "sign_in");
    let sent: Vec<_> = asked
        .try_iter()
        .filter(|(path, _)| path.contains("/link"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, json!({"auth_config_id":"ac_1","user_id":USER}));
}

#[test]
fn an_expired_account_is_not_replaced_by_another_and_can_sign_in_again() {
    let mut connections = two();
    // Never finished, so it was never an account.
    connections.push(connection("ca_never", "EXPIRED", "2025-01", ""));
    let (accounts, asked, world) = keeping(connections);
    ask(&accounts, "status", None);
    world.lock().unwrap()[1]["status"] = json!("EXPIRED");
    let listed = ask(&accounts, "status", None);
    assert_eq!(listed["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(listed["accounts"][0]["expired"], true);
    assert_eq!(listed["accounts"][0]["default"], true);
    assert_eq!(listed["accounts"][0]["address"], "home@example.com");
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    assert_eq!(
        ask(&accounts, "default", Some("ca_old"))["error"],
        "unknown_account"
    );
    let _ = asked.try_iter().count();

    assert_eq!(ask(&accounts, "again", Some("ca_old"))["state"], "sign_in");
    assert_eq!(changes(&asked), ["POST /api/v3.1/connected_accounts/link"]);
    let again = connection("ca_again", "ACTIVE", "2026-03", "Home@example.com");
    world.lock().unwrap().push(again);
    let listed = ask(&accounts, "status", None);
    // Forgotten only: ending it at Google would end the new sign-in too.
    assert_eq!(
        changes(&asked),
        ["DELETE /api/v3.1/connected_accounts/ca_old"]
    );
    assert_eq!(listed["accounts"][1]["id"], "ca_again");
    assert_eq!(listed["accounts"][1]["default"], true);
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_again");
}

#[test]
fn incomplete_account_pages_fail_closed() {
    for cursor in [json!("repeated"), json!(42)] {
        let (accounts, asked) =
            composio(move |_, _| (200, json!({"items":two(),"next_cursor":cursor})));
        assert_eq!(
            accounts.accounts("ac_1", false).unwrap_err(),
            "invalid_answer"
        );
        assert!(asked.try_iter().count() <= 2);
    }
    let (accounts, asked) = composio(|path, _| {
        let next = path.split("cursor=").nth(1).map_or(1, |s| {
            s.split('&').next().unwrap().parse::<usize>().unwrap() + 1
        });
        (200, json!({"items":two(),"next_cursor":next.to_string()}))
    });
    assert_eq!(accounts.accounts("ac_1", false).unwrap_err(), "unavailable");
    assert_eq!(asked.try_iter().count(), 20);
}

#[test]
fn an_expired_default_beyond_the_first_page_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let (accounts, asked, world) = keeping(two());
    let accounts = accounts.kept_at(file.clone());
    assert_eq!(
        ask(&accounts, "default", Some("ca_old"))["state"],
        "connected"
    );
    {
        let mut connections = world.lock().unwrap();
        connections[1]["status"] = json!("EXPIRED");
        for index in 0..50 {
            connections.insert(
                1,
                connection(&format!("ca_pending_{index}"), "INITIATED", "2026-03", ""),
            );
        }
    }
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    let listed = ask(&accounts, "status", None);
    assert_eq!(listed["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(listed["accounts"][0]["id"], "ca_old");
    assert_eq!(listed["accounts"][0]["expired"], true);
    assert_eq!(listed["accounts"][0]["default"], true);
    assert_eq!(listed["accounts"][1]["default"], false);
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    let (restarted, asked, _) = keeping(world.lock().unwrap().clone());
    let restarted = restarted.kept_at(file);
    assert_eq!(read(&restarted, &asked).unwrap_err(), "sign_in_again");
    assert_eq!(
        ask(&restarted, "default", Some("ca_new"))["state"],
        "connected"
    );
    assert_eq!(read(&restarted, &asked).unwrap(), "ca_new");
}

#[test]
fn an_older_active_duplicate_does_not_hide_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let connections = vec![
        connection("ca_duplicate", "ACTIVE", "2026-01", "home@example.com"),
        connection("ca_expiring", "ACTIVE", "2026-02", "home@example.com"),
    ];
    let (accounts, asked, world) = keeping(connections);
    let accounts = accounts.kept_at(file.clone());
    ask(&accounts, "default", Some("ca_expiring"));
    world.lock().unwrap()[1]["status"] = json!("EXPIRED");
    let _ = asked.try_iter().count();
    let listed = ask(&accounts, "status", None);
    assert_eq!(listed["accounts"][1]["expired"], true);
    assert_eq!(listed["accounts"][1]["default"], true);
    assert!(
        changes(&asked).is_empty(),
        "an older duplicate is not a replacement"
    );
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    assert_eq!(
        ask(&accounts, "again", Some("ca_expiring"))["state"],
        "sign_in"
    );
    assert_eq!(changes(&asked), ["POST /api/v3.1/connected_accounts/link"]);
    world.lock().unwrap().push(connection(
        "ca_replacement",
        "ACTIVE",
        "2026-03",
        "Home@example.com",
    ));
    let listed = ask(&accounts, "status", None);
    assert_eq!(
        changes(&asked),
        ["DELETE /api/v3.1/connected_accounts/ca_expiring"]
    );
    assert_eq!(
        listed["accounts"],
        json!([
            {"id":"ca_duplicate","address":"home@example.com","expired":false,"default":false},
            {"id":"ca_replacement","address":"Home@example.com","expired":false,"default":true},
        ])
    );
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_replacement");
    let connections = world.lock().unwrap().clone();
    assert_eq!(connections.len(), 2, "both working sign-ins stay");
    let (restarted, asked, _) = keeping(connections);
    assert_eq!(
        read(&restarted.kept_at(file), &asked).unwrap(),
        "ca_replacement"
    );
}

#[test]
fn a_foreign_id_is_never_touched() {
    let mut connections = two();
    let mut other = connection("ca_other", "ACTIVE", "2026-01", "x@example.com");
    other["user_id"] = json!("somebody");
    let mut wider = connection("ca_wider", "ACTIVE", "2026-01", "y@example.com");
    wider["auth_config"]["id"] = json!("ac_2");
    connections.extend([other, wider]);
    let (accounts, asked, _) = keeping(connections);
    for id in [
        "ca_other",
        "ca_wider",
        "ca_gone",
        "../auth_configs/ac_1",
        "",
    ] {
        for action in ["disconnect", "again", "default"] {
            let answer = ask(&accounts, action, Some(id));
            assert_eq!(answer["error"], "unknown_account", "{action} {id}");
        }
    }
    let numbered = json!({"service":"gmail","do":"disconnect","account":1});
    assert_eq!(accounts.settings(&numbered)["error"], "unknown_account");
    assert_eq!(changes(&asked), Vec::<String>::new());
}

#[test]
fn disconnecting_ends_exactly_one() {
    let (accounts, asked, world) = keeping(two());
    ask(&accounts, "status", None);
    assert_eq!(ask(&accounts, "disconnect", None)["error"], "which_account");
    assert_eq!(changes(&asked), Vec::<String>::new());
    let answer = ask(&accounts, "disconnect", Some("ca_old"));
    assert_eq!(answer["state"], "connected");
    assert_eq!(
        changes(&asked),
        ["DELETE /api/v3.1/connected_accounts/ca_old?revoke_on_delete=true"]
    );
    assert_eq!(answer["accounts"][0]["id"], "ca_new");
    assert_eq!(answer["accounts"][0]["default"], true);
    let answer = ask(&accounts, "disconnect", Some("ca_new"));
    assert_eq!(answer["state"], "not_connected");
    assert_eq!(answer["accounts"], json!([]));
    assert!(world.lock().unwrap().is_empty());
}

#[test]
fn one_of_two_sign_ins_of_a_mailbox_is_only_forgotten() {
    let mut connections = two();
    connections[0]["address"] = json!("home@example.com");
    let (accounts, asked, _) = keeping(connections);
    ask(&accounts, "status", None);
    let _ = asked.try_iter().count();
    let answer = ask(&accounts, "disconnect", Some("ca_new"));
    assert_eq!(answer["state"], "connected");
    assert_eq!(
        changes(&asked),
        ["DELETE /api/v3.1/connected_accounts/ca_new"]
    );
}

#[test]
fn a_single_account_that_was_replaced_elsewhere_is_still_read() {
    let (accounts, asked, world) = keeping(vec![two().remove(1)]);
    ask(&accounts, "status", None);
    world.lock().unwrap()[0]["id"] = json!("ca_elsewhere");
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_elsewhere");
}

#[test]
fn status_preserves_a_missing_default_until_an_explicit_choice() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let mut connections = two();
    connections.push(connection(
        "ca_selected",
        "ACTIVE",
        "2026-03",
        "selected@example.com",
    ));
    let (accounts, asked, world) = keeping(connections);
    let accounts = accounts.kept_at(file.clone());
    ask(&accounts, "default", Some("ca_selected"));
    world.lock().unwrap().retain(|a| a["id"] != "ca_selected");
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    for _ in 0..2 {
        let listed = ask(&accounts, "status", None);
        let rows = listed["accounts"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|a| a["default"] == false));
        assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    }
    // Status must also preserve the unresolved choice on disk across a restart.
    let (accounts, asked, _) = keeping(two());
    let accounts = accounts.kept_at(file);
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    let listed = ask(&accounts, "default", Some("ca_new"));
    assert_eq!(listed["accounts"][1]["default"], true);
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_new");
}

#[test]
fn held_status_cannot_restore_the_previous_default() {
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let (entered, held) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let resume = Mutex::new(resume);
    let once = AtomicBool::new(false);
    let (accounts, asked, world) = keeping_with_hook(two(), move |path, _| {
        if path == "DELETE /api/v3.1/connected_accounts/ca_old"
            && !once.swap(true, Ordering::SeqCst)
        {
            entered.send(()).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
    });
    let accounts = accounts.kept_at(file.clone());
    ask(&accounts, "status", None);
    world.lock().unwrap()[1]["status"] = json!("EXPIRED");
    world.lock().unwrap().push(connection(
        "ca_again",
        "ACTIVE",
        "2026-03",
        "home@example.com",
    ));
    std::thread::scope(|scope| {
        let status = scope.spawn(|| ask(&accounts, "status", None));
        // Cleanup is after status snapshots the old choice. The mock serves other
        // requests concurrently while this one exchange is held, without sleeps.
        held.recv_timeout(Duration::from_secs(10)).unwrap();
        let selected = ask(&accounts, "default", Some("ca_new"));
        assert_eq!(selected["accounts"][0]["id"], "ca_new");
        assert_eq!(selected["accounts"][0]["default"], true);
        release.send(()).unwrap();
        let listed = status.join().unwrap();
        assert_eq!(listed["accounts"][0]["default"], true);
        assert_eq!(listed["accounts"][1]["default"], false);
    });
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_new");
    // Reconciliation must also preserve the explicit choice on disk.
    let connections = world.lock().unwrap().clone();
    let (restarted, asked, _) = keeping(connections);
    assert_eq!(read(&restarted.kept_at(file), &asked).unwrap(), "ca_new");
}

#[test]
fn held_status_from_before_a_new_account_keeps_it_chosen() {
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let (entered, held) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let resume = Mutex::new(resume);
    let once = AtomicBool::new(false);
    let first = vec![two().remove(1)];
    let (accounts, asked, world) = keeping_with_hook(first, move |_, body| {
        if body["endpoint"] == PROFILE && !once.swap(true, Ordering::SeqCst) {
            entered.send(()).unwrap();
            let resume = resume.lock().unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    });
    let accounts = accounts.kept_at(file.clone());
    std::thread::scope(|scope| {
        let status = scope.spawn(|| ask(&accounts, "status", None));
        // The status has listed one account only and waits for its address.
        held.recv_timeout(Duration::from_secs(10)).unwrap();
        world.lock().unwrap().push(two().remove(0));
        let selected = ask(&accounts, "default", Some("ca_new"));
        assert_eq!(selected["accounts"][1]["default"], true);
        release.send(()).unwrap();
        let listed = status.join().unwrap();
        assert_eq!(listed["accounts"][1]["id"], "ca_new");
        assert_eq!(listed["accounts"][1]["default"], true);
        assert_eq!(listed["accounts"][0]["default"], false);
    });
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_new");
    let (restarted, asked, _) = keeping(two());
    assert_eq!(read(&restarted.kept_at(file), &asked).unwrap(), "ca_new");
}

#[test]
fn damaged_saved_state_requires_an_explicit_choice_after_restart() {
    for unreadable in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gmail-accounts.json");
        let (accounts, _, _) = keeping(two());
        ask(&accounts.kept_at(file.clone()), "default", Some("ca_new"));
        let saved = std::fs::read(&file).unwrap();
        if unreadable {
            // A directory reliably fails read(), even when tests run as root.
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
        } else {
            std::fs::write(&file, b"{broken").unwrap();
        }
        let (restarted, asked, _) = keeping(two());
        let restarted = restarted.kept_at(file.clone());
        assert_eq!(read(&restarted, &asked).unwrap_err(), "unavailable");
        for _ in 0..2 {
            let listed = ask(&restarted, "status", None);
            let rows = listed["accounts"].as_array().unwrap();
            assert_eq!(
                rows.len(),
                2,
                "accounts remain available for explicit selection"
            );
            assert!(rows.iter().all(|a| a["default"] == false));
            assert_eq!(read(&restarted, &asked).unwrap_err(), "unavailable");
        }
        if unreadable {
            assert!(file.is_dir(), "status must not replace unreadable state");
            assert_eq!(
                ask(&restarted, "default", Some("ca_new"))["error"],
                "unavailable"
            );
            assert_eq!(read(&restarted, &asked).unwrap_err(), "unavailable");
            std::fs::remove_dir(&file).unwrap();
        } else {
            assert_eq!(std::fs::read(&file).unwrap(), b"{broken");
        }
        // Restoring the saved bytes recovers the original choice on restart.
        std::fs::write(&file, &saved).unwrap();
        let (recovered, recovered_asked, _) = keeping(two());
        assert_eq!(
            read(&recovered.kept_at(file.clone()), &recovered_asked).unwrap(),
            "ca_new"
        );
        assert_eq!(
            ask(&restarted, "default", Some("ca_foreign"))["error"],
            "unknown_account"
        );
        assert_eq!(read(&restarted, &asked).unwrap_err(), "unavailable");
        let listed = ask(&restarted, "default", Some("ca_new"));
        assert_eq!(listed["accounts"][1]["default"], true);
        assert_eq!(read(&restarted, &asked).unwrap(), "ca_new");
        let (restarted, asked, _) = keeping(two());
        assert_eq!(read(&restarted.kept_at(file), &asked).unwrap(), "ca_new");
    }
}

#[test]
fn a_failed_default_save_keeps_the_previous_choice() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let (accounts, asked, _) = keeping(two());
    let accounts = accounts.kept_at(file.clone());
    assert_eq!(
        ask(&accounts, "default", Some("ca_old"))["state"],
        "connected"
    );
    let saved = std::fs::read(&file).unwrap();
    let revision = accounts.gmail.lock().unwrap().revision;
    // Block the temporary write without changing the valid saved state; works as root.
    let pending = file.with_extension("new");
    std::fs::create_dir(&pending).unwrap();
    assert_eq!(
        ask(&accounts, "default", Some("ca_new"))["error"],
        "unavailable"
    );
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_old");
    assert_eq!(accounts.gmail.lock().unwrap().revision, revision);
    assert_eq!(std::fs::read(&file).unwrap(), saved);
    let (restarted, restarted_asked, _) = keeping(two());
    assert_eq!(
        read(&restarted.kept_at(file.clone()), &restarted_asked).unwrap(),
        "ca_old"
    );
    std::fs::remove_dir(&pending).unwrap();
    let listed = ask(&accounts, "status", None);
    assert_eq!(listed["accounts"][0]["default"], true);
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_old");
    assert_eq!(
        ask(&accounts, "default", Some("ca_new"))["state"],
        "connected"
    );
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_new");
    let (restarted, asked, _) = keeping(two());
    assert_eq!(read(&restarted.kept_at(file), &asked).unwrap(), "ca_new");
}

#[test]
fn replacement_is_durable_before_cleanup_even_when_later_saves_fail() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let pending = file.with_extension("new");
    let blocked = pending.clone();
    let (accounts, asked, world) = keeping_with_hook(two(), move |path, _| {
        if path == "DELETE /api/v3.1/connected_accounts/ca_old" {
            // Cleanup succeeds, but the final status save will fail.
            std::fs::create_dir_all(&blocked).unwrap();
        }
    });
    let accounts = accounts.kept_at(file.clone());
    ask(&accounts, "status", None);
    let saved = std::fs::read(&file).unwrap();
    world.lock().unwrap()[1]["status"] = json!("EXPIRED");
    world.lock().unwrap().push(connection(
        "ca_again",
        "ACTIVE",
        "2026-03",
        "home@example.com",
    ));
    let _ = asked.try_iter().count();
    // A failed association save must prevent destructive cleanup entirely.
    std::fs::create_dir(&pending).unwrap();
    assert_eq!(ask(&accounts, "status", None)["error"], "unavailable");
    assert!(changes(&asked).is_empty());
    assert_eq!(std::fs::read(&file).unwrap(), saved);
    assert!(world.lock().unwrap().iter().any(|a| a["id"] == "ca_old"));
    assert_eq!(read(&accounts, &asked).unwrap_err(), "sign_in_again");
    std::fs::remove_dir(&pending).unwrap();
    assert_eq!(ask(&accounts, "status", None)["error"], "unavailable");
    assert_eq!(
        changes(&asked),
        ["DELETE /api/v3.1/connected_accounts/ca_old"]
    );
    assert_eq!(
        world.lock().unwrap().len(),
        2,
        "both active mailboxes remain"
    );
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_again");
    let (restarted, restarted_asked, _) = keeping(world.lock().unwrap().clone());
    let restarted = restarted.kept_at(file.clone());
    assert_eq!(read(&restarted, &restarted_asked).unwrap(), "ca_again");
    // The replacement expires before any final status save can recover. Its identity
    // must already be durable, or status would silently select the other mailbox.
    world.lock().unwrap()[1]["status"] = json!("EXPIRED");
    let (restarted, restarted_asked, _) = keeping(world.lock().unwrap().clone());
    let restarted = restarted.kept_at(file.clone());
    assert_eq!(
        read(&restarted, &restarted_asked).unwrap_err(),
        "sign_in_again"
    );
    std::fs::remove_dir(&pending).unwrap();
    let listed = ask(&restarted, "status", None);
    assert_eq!(listed["accounts"][1]["id"], "ca_again");
    assert_eq!(listed["accounts"][1]["default"], true);
    assert_eq!(listed["accounts"][1]["expired"], true);
    assert_eq!(listed["accounts"][1]["address"], "home@example.com");
    assert_eq!(
        read(&restarted, &restarted_asked).unwrap_err(),
        "sign_in_again"
    );
    let (restarted, restarted_asked, _) = keeping(world.lock().unwrap().clone());
    let restarted = restarted.kept_at(file);
    assert_eq!(
        read(&restarted, &restarted_asked).unwrap_err(),
        "sign_in_again"
    );
}

#[test]
fn explicit_choice_identity_survives_failed_status_save_and_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let pending = file.with_extension("new");
    let saved = file.clone();
    let blocked = pending.clone();
    std::fs::write(&file, b"{broken").unwrap();
    let (accounts, _, world) = keeping_with_hook(two(), move |_, _| {
        if std::fs::read(&saved).is_ok_and(|b| serde_json::from_slice::<Kept>(&b).is_ok()) {
            std::fs::create_dir_all(&blocked).unwrap();
        }
    });
    let accounts = accounts.kept_at(file.clone());
    assert_eq!(
        ask(&accounts, "default", Some("ca_new"))["error"],
        "unavailable"
    );
    world.lock().unwrap()[0]["status"] = json!("EXPIRED");
    std::fs::remove_dir(&pending).unwrap();
    for _ in 0..2 {
        let (restarted, asked, _) = keeping(world.lock().unwrap().clone());
        let restarted = restarted.kept_at(file.clone());
        assert_eq!(read(&restarted, &asked).unwrap_err(), "sign_in_again");
        let listed = ask(&restarted, "status", None);
        assert_eq!(
            listed["accounts"][1],
            json!({"id":"ca_new",
            "address":"work@example.com","expired":true,"default":true})
        );
        assert_eq!(read(&restarted, &asked).unwrap_err(), "sign_in_again");
    }
}

#[test]
fn the_choice_outlasts_the_hub() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gmail-accounts.json");
    let (accounts, _asked, _) = keeping(two());
    ask(&accounts.kept_at(file.clone()), "default", Some("ca_new"));
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let (accounts, asked, _) = keeping(two());
    let accounts = accounts.kept_at(file);
    assert_eq!(read(&accounts, &asked).unwrap(), "ca_new");
}
