//! Several Gmail accounts under the one Gmail setting and permission.
//!
//! Composio takes a second sign-in through the same link request; its SDKs only guard that
//! on their own side. The person chooses which account is read, never the model. An account
//! is named to this code by Composio's connection ID, and only one that Composio lists for
//! this person and these permissions is accepted.
use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Write, os::unix::fs::OpenOptionsExt, path::PathBuf};

pub(super) const PROFILE: &str = "https://gmail.googleapis.com/gmail/v1/users/me/profile";

/// What the hub remembers on this Mac. Composio has no default account, and it keeps a
/// sign-in that was never finished as an expired one, which only memory tells apart.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// The account that is read.
    chosen: Option<String>,
    /// Accounts that have worked, with their address, or nothing if it isn't known.
    seen: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) struct Memory {
    file: Option<PathBuf>,
    kept: Kept,
    /// An existing file could not be loaded; only an explicit saved choice can recover it.
    load_failed: bool,
    /// Counts the changes to `kept`, so that a list from before one isn't used.
    revision: u64,
}

impl Memory {
    fn save(&self, kept: &Kept) -> Outcome<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let new = file.with_extension("new");
        let written = serde_json::to_vec(kept)
            .map_err(std::io::Error::from)
            .and_then(|bytes| {
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create(true).truncate(true).mode(0o600);
                options.open(&new)?.write_all(&bytes)?;
                std::fs::rename(&new, file)
            });
        written.map_err(|_| "unavailable")
    }

    /// Publish only durable changes, while the caller holds the memory lock.
    fn commit(&mut self, kept: Kept) -> Outcome<()> {
        self.save(&kept)?;
        if self.kept != kept {
            self.revision += 1;
        }
        self.kept = kept;
        Ok(())
    }
}

struct Linked {
    id: String,
    address: String,
    created: String,
    account: Value,
}

impl Linked {
    fn works(&self) -> bool {
        self.account["status"] == "ACTIVE"
    }
}

fn same_address(a: &str, b: &str) -> bool {
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

fn age(account: &Value) -> (&str, &str) {
    (text(&account["created_at"]), text(&account["id"]))
}

impl Accounts {
    /// Keeps the choice of Gmail account in `file`, so that it lasts.
    pub fn kept_at(self, file: PathBuf) -> Self {
        let loaded = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| ()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
            Err(_) => Err(()),
        };
        let load_failed = loaded.is_err();
        let kept = loaded.unwrap_or_default();
        let file = Some(file);
        Self {
            gmail: Mutex::new(Memory {
                file,
                kept,
                load_failed,
                revision: 0,
            }),
            ..self
        }
    }

    pub(super) fn gmail_settings(&self, service: &Service, asked: &Value) -> Outcome<Value> {
        let id = match asked.get("account") {
            Some(id) => Some(id.as_str().ok_or("unknown_account")?),
            None => None,
        };
        match (asked["do"].as_str(), id) {
            (Some("status"), None) => self.gmail_list(service),
            (Some("connect"), None) => {
                let answer = self.connect(service)?;
                if answer["state"] != "connected" {
                    return Ok(answer);
                }
                self.gmail_list(service)
            }
            // Also when an account already works: that is the point of it.
            (Some("add"), None) => {
                // Settles which account is read before there is another one.
                self.gmail_list(service)?;
                let config = match self.config(service)? {
                    Some(id) => id,
                    None => self.create_config(service)?,
                };
                self.link(&config)
            }
            (Some("again"), Some(id)) => {
                let (config, listed) = self.listed_of(service)?;
                listed
                    .iter()
                    .find(|a| a.id == id)
                    .ok_or("unknown_account")?;
                self.link(&config)
            }
            (Some("default"), Some(id)) => {
                let (_, listed) = self.listed_of(service)?;
                let found = listed.iter().find(|a| a.id == id && a.works());
                let found = found.ok_or("unknown_account")?;
                let address = self.address(id);
                {
                    let mut memory = self.gmail.lock().map_err(|_| "unavailable")?;
                    let mut kept = memory.kept.clone();
                    kept.chosen = Some(id.into());
                    kept.seen.insert(
                        id.into(),
                        if address.is_empty() {
                            found.address.clone()
                        } else {
                            address
                        },
                    );
                    memory.commit(kept)?;
                    memory.load_failed = false;
                }
                self.gmail_list(service)
            }
            // Without a name, only where there is nothing to choose between.
            (Some("disconnect"), None) => {
                let listed = match self.config(service)? {
                    Some(config) => self.listed(&config)?,
                    None => Vec::new(),
                };
                match listed.as_slice() {
                    [] => self.gmail_list(service),
                    [only] => self.disconnect_one(service, &only.id),
                    _ => Err("which_account"),
                }
            }
            (Some("disconnect"), Some(id)) => self.disconnect_one(service, id),
            _ => Err("unknown_request"),
        }
    }

    /// The account that reads go to, out of those that work.
    pub(super) fn chosen(&self, config: &str, mut active: Vec<Value>) -> Outcome<Option<String>> {
        let chosen = {
            let memory = self.gmail.lock().map_err(|_| "unavailable")?;
            if memory.load_failed {
                return Err("unavailable");
            }
            memory.kept.chosen.clone()
        };
        if let Some(chosen) = chosen {
            if active.iter().any(|a| a["id"] == chosen.as_str()) {
                return Ok(Some(chosen));
            }
            // While it is still there, no other mailbox is read in its place. When it is
            // gone and one is left (signed in anew on another Mac, say), that one is it.
            let all = self.accounts(config, false)?;
            if all.iter().any(|a| a["id"] == chosen.as_str()) || active.len() > 1 {
                return Err("sign_in_again");
            }
        }
        active.sort_by(|a, b| age(a).cmp(&age(b)));
        active.first().map(id_of).transpose()
    }

    fn listed_of(&self, service: &Service) -> Outcome<(String, Vec<Linked>)> {
        let config = self.config(service)?.ok_or("unknown_account")?;
        let listed = self.listed(&config)?;
        Ok((config, listed))
    }

    /// The accounts that work, and those that once did, oldest first.
    fn listed(&self, config: &str) -> Outcome<Vec<Linked>> {
        // Asked for apart, so that many unfinished sign-ins can't push out one that works.
        let mut found = self.accounts(config, true)?;
        for account in self.accounts(config, false)? {
            if !found.iter().any(|a| a["id"] == account["id"]) {
                found.push(account);
            }
        }
        found.sort_by(|a, b| age(a).cmp(&age(b)));
        let seen = {
            let memory = self.gmail.lock().map_err(|_| "unavailable")?;
            memory.kept.seen.clone()
        };
        let mut listed = Vec::new();
        for account in found {
            let id = id_of(&account)?;
            if account["status"] != "ACTIVE" && !seen.contains_key(&id) {
                continue;
            }
            listed.push(Linked {
                address: seen.get(&id).cloned().unwrap_or_default(),
                created: text(&account["created_at"]).into(),
                id,
                account,
            });
        }
        Ok(listed)
    }

    /// The address of a mailbox, which is all that is taken from its profile.
    fn address(&self, account: &str) -> String {
        let profile = self.proxy(account, "GET", PROFILE, None);
        profile.map_or_else(|_| String::new(), |p| line(text(&p["emailAddress"]), 200))
    }

    fn gmail_list(&self, service: &Service) -> Outcome<Value> {
        let Some(config) = self.config(service)? else {
            return Ok(json!({"state": "not_connected", "accounts": []}));
        };
        // Another request may change what is kept while this one waits on the network.
        // Then the list is read again, a few times at most.
        let mut tries = 0;
        let (listed, chosen) = loop {
            if let Some(read) = self.reconciled(&config)? {
                break read;
            }
            tries += 1;
            if tries == 3 {
                return Err("unavailable");
            }
        };
        let state = match listed.iter().any(Linked::works) {
            true => "connected",
            false => "not_connected",
        };
        let accounts: Vec<Value> = listed
            .iter()
            .map(|a| {
                json!({"id": a.id, "address": a.address, "expired": !a.works(),
                    "default": Some(&a.id) == chosen.as_ref()})
            })
            .collect();
        Ok(json!({"state": state, "accounts": accounts}))
    }

    /// One reading of the accounts and of which one is read, which is saved. Nothing if
    /// what is kept changed meanwhile: a newer choice must not be judged by an older list.
    fn reconciled(&self, config: &str) -> Outcome<Option<(Vec<Linked>, Option<String>)>> {
        // Taken before the first request, so that no change in between goes unnoticed.
        let mut revision = self.gmail.lock().map_err(|_| "unavailable")?.revision;
        let mut listed = self.listed(config)?;
        for account in &mut listed {
            if account.works() && account.address.is_empty() {
                account.address = self.address(&account.id);
            }
        }
        {
            let memory = self.gmail.lock().map_err(|_| "unavailable")?;
            if memory.revision != revision {
                return Ok(None);
            }
            if memory.load_failed {
                // Still list working accounts so the person can choose, but never infer
                // a default or overwrite damaged state just by opening Settings.
                return Ok(Some((listed, None)));
            }
        }
        // Signed in again: the ended sign-in of the same mailbox goes. It is only forgotten,
        // because ending it at Google would end the new one too.
        let mut index = 0;
        while index < listed.len() {
            let old = &listed[index];
            // An older working duplicate is not a replacement, and must not hide
            // a later sign-in for this mailbox in the oldest-first list.
            let new = listed.iter().find(|a| {
                a.works() && a.created >= old.created && same_address(&a.address, &old.address)
            });
            match new {
                Some(new) if !old.works() => {
                    {
                        // Save the association before deleting its only remote evidence.
                        // A failed save leaves the old connection available for retry.
                        let mut memory = self.gmail.lock().map_err(|_| "unavailable")?;
                        if memory.revision != revision {
                            return Ok(None);
                        }
                        if memory.kept.chosen.as_deref() == Some(old.id.as_str()) {
                            let mut kept = memory.kept.clone();
                            kept.chosen = Some(new.id.clone());
                            kept.seen.insert(new.id.clone(), new.address.clone());
                            memory.commit(kept)?;
                            revision = memory.revision;
                        }
                    }
                    let path = format!("/connected_accounts/{}", old.id);
                    if self.call("DELETE", &path, &[], None).is_ok() {
                        listed.remove(index);
                        continue;
                    }
                }
                _ => {}
            }
            index += 1;
        }
        let mut memory = self.gmail.lock().map_err(|_| "unavailable")?;
        if memory.revision != revision {
            return Ok(None);
        }
        let mut chosen = memory.kept.chosen.clone();
        // Status must not resolve a missing saved choice by picking another mailbox.
        // As in chosen(), a replacement is unambiguous only with one active account.
        if chosen.is_none()
            || (!listed.iter().any(|a| Some(&a.id) == chosen.as_ref())
                && listed.iter().filter(|a| a.works()).count() == 1)
        {
            chosen = listed.iter().find(|a| a.works()).map(|a| a.id.clone());
        }
        let seen: BTreeMap<String, String> = listed
            .iter()
            .map(|a| (a.id.clone(), a.address.clone()))
            .collect();
        memory.commit(Kept {
            chosen: chosen.clone(),
            seen,
        })?;
        Ok(Some((listed, chosen)))
    }

    fn disconnect_one(&self, service: &Service, id: &str) -> Outcome<Value> {
        if self.gmail.lock().map_err(|_| "unavailable")?.load_failed {
            return Err("unavailable");
        }
        let (config, listed) = self.listed_of(service)?;
        let target = listed.iter().find(|a| a.id == id);
        let target = target.ok_or("unknown_account")?;
        // Ending a sign-in at Google ends every sign-in of that mailbox. So it is only done
        // when no other account that works can be the same one.
        let others = || listed.iter().filter(|a| a.id != id && a.works());
        let twin = others().any(|a| same_address(&a.address, &target.address));
        let apart = others().all(|a| {
            !a.address.is_empty()
                && !target.address.is_empty()
                && !same_address(&a.address, &target.address)
        });
        let ended = if apart {
            self.end(&target.account)?
        } else {
            let path = format!("/connected_accounts/{}", target.id);
            self.call("DELETE", &path, &[], None)?;
            twin
        };
        if self.listed(&config)?.iter().any(|a| a.id == id) {
            return Err("unavailable");
        }
        {
            let mut memory = self.gmail.lock().map_err(|_| "unavailable")?;
            let mut kept = memory.kept.clone();
            kept.seen.remove(id);
            if kept.chosen.as_deref() == Some(id) {
                kept.chosen = None;
            }
            memory.commit(kept)?;
        }
        let mut answer = self.gmail_list(service)?;
        if !ended {
            answer["state"] = json!("forgotten");
        }
        Ok(answer)
    }
}

#[cfg(test)]
#[path = "accounts_gmail_tests.rs"]
mod tests;
