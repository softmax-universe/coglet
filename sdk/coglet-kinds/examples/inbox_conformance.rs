//! Isolated in-memory test double, not a deployed inbox or rule engine.
use coglet_kinds::contract::{Failure, Outcome};
use coglet_kinds::inbox::{Inbox, InboxEntry, InboxQuery, InboxReply, InboxRules};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut entries = BTreeMap::<String, InboxEntry>::new();
    let mut rules = InboxRules::default();
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut size = [0; 4];
        if input.read(&mut size[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut size[1..])?;
        let size = u32::from_be_bytes(size) as usize;
        if size == 0 || size > 4 * 1024 * 1024 {
            return Err("invalid frame length".into());
        }
        let mut bytes = vec![0; size];
        input.read_exact(&mut bytes)?;
        let value = coglet_types::decode_profile(&bytes)?;
        let Inbox::Ask { id, query } = value.deserialized()? else {
            return Err("expected inbox.ask".into());
        };
        let reply = match query {
            InboxQuery::Put { entry } if entry.id.is_empty() => None,
            InboxQuery::Put { entry } => {
                entries.insert(entry.id.clone(), entry.clone());
                Some(InboxReply::Entry { entry: Some(entry) })
            }
            InboxQuery::Get { entry_id } => Some(InboxReply::Entry {
                entry: entries.get(&entry_id).cloned(),
            }),
            InboxQuery::List { limit, .. } if !(1..=100).contains(&limit) => None,
            InboxQuery::List { after, limit } => Some(InboxReply::Entries {
                entries: entries
                    .values()
                    .filter(|entry| after.as_ref().is_none_or(|id| entry.id > *id))
                    .take(limit as usize)
                    .cloned()
                    .collect(),
            }),
            InboxQuery::Remove { entry_id } => Some(InboxReply::Removed {
                existed: entries.remove(&entry_id).is_some(),
            }),
            InboxQuery::GetRules => Some(InboxReply::Rules {
                rules: rules.clone(),
            }),
            InboxQuery::SetRules { rules: next } => {
                rules = next;
                Some(InboxReply::Rules {
                    rules: rules.clone(),
                })
            }
        };
        let result = reply.map(Outcome::Ok).unwrap_or_else(|| {
            Outcome::Error(Failure {
                code: "invalid_request".into(),
                message: "invalid inbox input".into(),
                retryable: false,
            })
        });
        let value = coglet_types::Value::serialized(&Inbox::Answer { id, result })?;
        let bytes = coglet_types::encode_profile(&value)?;
        output.write_all(&(bytes.len() as u32).to_be_bytes())?;
        output.write_all(&bytes)?;
        output.flush()?;
    }
}
