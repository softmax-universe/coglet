//! Unread companion updates as the device shows them, and dismissing single ones.
use super::{AppPresenceBackend, domain_badge};
use crate::{
    Error, Store,
    face_presence::{PresenceBackend, Result},
};
use coglet_proto::conversation::{
    MAX_FRAME, MAX_UNREAD_ITEMS, PendingDomainUpdate, UnreadUpdate, valid_companion_domain,
};

/// Encoded bytes all `items` may take, leaving room for eight summaries and the
/// `PresenceUpdate` around them.
const ITEM_BUDGET: usize = MAX_FRAME * 5 / 8;

/// What is said when the person asks for the updates of the app `label`.
pub(super) fn spoken(label: &str, items: &[String]) -> String {
    let raw = match items {
        [] => format!("No new updates from {label}."),
        [only] => format!("Update from {label}: {only}"),
        many => {
            let numbered = many
                .iter()
                .enumerate()
                .map(|(idx, text)| format!("{}: {text}", idx + 1))
                .collect::<Vec<_>>()
                .join(" ");
            format!("{} updates from {label}. {numbered}", many.len())
        }
    };
    if raw.len() <= 3800 {
        return raw;
    }
    let mut end = 3800;
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].trim_end().to_owned()
}

pub(super) fn pending(s: &Store, cogent: &str) -> crate::Result<Vec<PendingDomainUpdate>> {
    Ok(summaries(
        s.domain_pending_updates(cogent)?,
        s.domain_unread_items(cogent)?,
    ))
}

/// `rows` are newest first. Every domain gets its newest item before any gets a second,
/// so one busy app cannot crowd out the text of the others.
fn summaries(
    counts: Vec<(String, u32)>,
    rows: Vec<(String, String, String)>,
) -> Vec<PendingDomainUpdate> {
    let mut pending: Vec<_> = counts
        .into_iter()
        .filter(|(domain, count)| valid_companion_domain(domain) && (1..=256).contains(count))
        .take(8)
        .map(|(domain, count)| PendingDomainUpdate {
            badge: domain_badge(&domain),
            domain,
            count,
            items: vec![],
        })
        .collect();
    let mut queues: Vec<Vec<UnreadUpdate>> = pending
        .iter()
        .map(|p| {
            rows.iter()
                .filter(|(domain, ..)| *domain == p.domain)
                .map(|(_, id, text)| UnreadUpdate {
                    id: id.clone(),
                    text: text.clone(),
                })
                .filter(UnreadUpdate::valid)
                .take(MAX_UNREAD_ITEMS.min(p.count as usize))
                .collect()
        })
        .collect();
    let mut left = ITEM_BUDGET;
    for rank in 0..MAX_UNREAD_ITEMS {
        for (entry, queue) in pending.iter_mut().zip(&mut queues) {
            // A gap would show an older update as if it were next, so stop at the first miss.
            let Some(item) = queue.get(rank) else {
                continue;
            };
            let size = serde_json::to_vec(item).map_or(usize::MAX, |v| v.len() + 1);
            if size > left {
                queue.truncate(rank);
                continue;
            }
            left -= size;
            entry.items.push(item.clone());
        }
    }
    pending
}

impl AppPresenceBackend {
    /// Keep updates the user has heard or seen for follow-up questions.
    pub(super) fn retain_read_updates(
        &self,
        domain: &str,
        updates: Vec<(String, String)>,
    ) -> Vec<String> {
        updates
            .into_iter()
            .map(|(delivery_id, text)| {
                let order = u128::from_str_radix(&delivery_id, 16)
                    .unwrap_or_else(|_| self.next_update_order());
                self.retain_domain_update(order, domain.to_owned(), text.clone());
                text
            })
            .collect()
    }

    /// Drop unread updates the user closed. Nothing is spoken; unknown ids are ignored,
    /// and the device always gets the current list back.
    pub async fn dismiss_domain_updates(&self, domain: &str, ids: Vec<String>) -> Result<()> {
        if !valid_companion_domain(domain) || ids.is_empty() || ids.len() > MAX_UNREAD_ITEMS {
            return Err(Error::Invalid.into());
        }
        let _writer = self.writer.lock().await;
        let (cogent, domain_owned, domain_coglet) = (
            self.cogent.clone(),
            domain.to_owned(),
            Self::domain_id(domain),
        );
        let (dismissed, pending) = self
            .store(move |s| {
                let dismissed =
                    s.domain_dismiss_unread_updates(&cogent, &domain_owned, &domain_coglet, &ids)?;
                Ok((dismissed, pending(s, &cogent)?))
            })
            .await?;
        self.retain_read_updates(domain, dismissed);
        let revision = self.get_snapshot().revision;
        self.publish_presence_update(revision, pending).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coglet_proto::conversation::Message;

    #[test]
    fn items_share_the_frame_fairly_and_always_fit_it() {
        // Worst case: every domain full, every byte escaped.
        let text = "\"".repeat(512);
        let domains: Vec<_> = (0..8).map(|d| format!("{d}{}", "a-".repeat(31))).collect();
        let rows = (0..16)
            .rev()
            .flat_map(|i| {
                domains
                    .iter()
                    .map(move |d| (d.clone(), format!("{i:0128}"), i))
            })
            .map(|(d, id, _)| (d, id, text.clone()))
            .collect();
        let counts = domains.iter().map(|d| (d.clone(), 16)).collect();
        let update = Message::PresenceUpdate {
            revision: u64::MAX,
            active_app: "a".repeat(64),
            badge: Some(domain_badge(&domains[0])),
            pending_updates: summaries(counts, rows),
        };
        assert!(update.valid());
        assert!(serde_json::to_vec(&update).unwrap().len() <= MAX_FRAME);
        let Message::PresenceUpdate {
            pending_updates, ..
        } = update
        else {
            unreachable!()
        };
        assert!(pending_updates.iter().all(|p| p.items.len() == 1));
        assert_eq!(pending_updates[7].items[0].id, format!("{:0128}", 15));
    }

    #[test]
    fn a_busy_app_leaves_room_for_a_quiet_one() {
        let mut rows: Vec<_> = (0..16)
            .rev()
            .map(|i| ("busy".to_owned(), format!("b{i}"), "x".repeat(512)))
            .collect();
        rows.push(("quiet".into(), "q0".into(), "Hello".into()));
        let out = summaries(vec![("busy".into(), 16), ("quiet".into(), 1)], rows);
        assert_eq!(out[1].items[0].text, "Hello");
        assert!((10..=16).contains(&out[0].items.len()));
        assert_eq!(out[0].items[0].id, "b15", "newest first");
        assert_eq!(out[0].count, 16);
    }
}
