//! Which domain adapters are connected.
use super::*;

impl AppPresenceBackend {
    pub async fn connect_domain(
        &self,
        name: String,
        device: EndpointId,
        rules: Vec<MatchRule>,
    ) -> Result<()> {
        self.connect_place(name, device, rules, None, false).await
    }
    pub async fn connect_place(
        &self,
        name: String,
        device: EndpointId,
        rules: Vec<MatchRule>,
        description: Option<super::super::PlaceDescription>,
        planner: bool,
    ) -> Result<()> {
        let description = description.unwrap_or_else(|| super::super::PlaceDescription {
            name: domain_badge(&name).label,
            icon: None,
        });
        if !description.valid() {
            return Err(Error::Invalid.into());
        }
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || matches!(name.as_str(), "face" | "attention")
            || rules.len() > 32
            // An App Bridge without rules is never in front; it only offers tools.
            || (name != "computer" && !planner && rules.is_empty())
            || rules.iter().any(|r| !r.valid())
        {
            return Err(Error::Invalid.into());
        }
        let _writer = self.writer.lock().await;
        if self.local.lock().unwrap().domains.len() >= 32 {
            return Err(Error::Invalid.into());
        }
        if self.local.lock().unwrap().domains.contains_key(&name) {
            return Err(Error::Conflict(0).into());
        }
        self.local.lock().unwrap().domain_turns.remove(&name);
        let id = Self::domain_id(&name);
        let (cogent, id2) = (self.cogent.clone(), id.clone());
        self.store(move |s| s.presence_upsert_member(&cogent, &id2, &device.to_string()))
            .await?;
        self.local.lock().unwrap().domains.insert(
            name.clone(),
            Domain {
                id,
                device,
                rules,
                description,
            },
        );
        if let Err(e) = self.transition("domain connected").await {
            self.local.lock().unwrap().domains.remove(&name);
            return Err(e);
        }
        Ok(())
    }
    pub async fn disconnect_domain(&self, name: &str) -> Result<()> {
        let _writer = self.writer.lock().await;
        self.local.lock().unwrap().domains.remove(name);
        self.local.lock().unwrap().domain_turns.remove(name);
        self.transition("domain disconnected").await?;
        Ok(())
    }
}
