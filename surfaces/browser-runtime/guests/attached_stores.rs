//! Ordered, owner-configured store attachments. Store content is never policy.
use crate::inbox::json_file;
use coglet_guest_rust::{Context, Host, HostError};
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
pub struct Store {
    pub name: String,
    pub path: String,
    #[serde(rename = "use")]
    pub usage: String,
    pub details: bool,
}
#[derive(Default, Deserialize)]
struct Settings {
    stores: Option<Vec<Store>>,
    form_details_store: Option<String>,
}
pub fn configured<H: Host>(ctx: &mut Context<'_, H>) -> Result<Vec<Store>, HostError> {
    let settings: Settings = json_file(ctx, "/code/settings.json")?;
    let stores = settings.stores.unwrap_or_else(|| {
        settings
            .form_details_store
            .into_iter()
            .map(|path| Store {
                name: "form".into(),
                path,
                usage: "Form details.".into(),
                details: true,
            })
            .collect()
    });
    // Reject ambiguity rather than silently retargeting a save or reply.
    if stores.len() > 8
        || stores.iter().enumerate().any(|(i, s)| {
            s.name.is_empty()
                || s.name.len() > 64
                || !s
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                || !s.path.starts_with('/')
                || s.path.len() > 256
                || s.path.split('/').skip(1).any(|p| {
                    p.is_empty() || p == "." || p == ".." || p.chars().any(char::is_control)
                })
                || s.usage.is_empty()
                || s.usage.len() > 300
                || s.usage.chars().any(char::is_control)
                || stores[..i]
                    .iter()
                    .any(|old| old.name == s.name || old.path == s.path)
        })
    {
        return Ok(vec![]);
    }
    Ok(stores)
}
