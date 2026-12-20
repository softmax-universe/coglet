//! Offline authoring/preview only. Catalogs are data, not authority or adapters.
use anyhow::{Context, Result};
use clap::Subcommand;
use coglet_llm::sfmd_view::{Bridge, Kind, Operation, View, schema_pin};
use coglet_types::{Capabilities, Grants};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[path = "view_catalog_replay.rs"]
mod replay;

/// JSON framing budget, separate from Bridge's canonical 64 KiB catalog budget.
pub const MAX_INPUT_BYTES: u64 = 1024 * 1024;

#[derive(Subcommand)]
pub enum Command {
    /// Replay only caller-exported bytes; never execute against a live adapter
    Replay(replay::Args),
    /// Validate the complete local JSON catalog and print its canonical document pin
    Build {
        #[arg(long)]
        catalog: PathBuf,
    },
    /// Preview root + one index page using explicit local snapshots; never dispatch
    Preview {
        #[arg(long)]
        catalog: PathBuf,
        #[arg(long)]
        expected_pin: String,
        #[arg(long)]
        capabilities: PathBuf,
        #[arg(long)]
        grants: PathBuf,
        #[arg(long)]
        coglet: String,
        #[arg(long)]
        epoch: u64,
        #[arg(long)]
        logical_time: u64,
        #[arg(long)]
        page: usize,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    views: Vec<JsonView>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonView {
    name: String,
    requires: BTreeSet<String>,
    operations: Vec<JsonOperation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonOperation {
    name: String,
    kind: JsonKind,
    label: String,
    /// Exact UTF-8 schema bytes, not a URI to fetch or JSON to reserialize.
    schema: String,
    requires: BTreeSet<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum JsonKind {
    Read,
    Act,
}

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&crate::read(path, MAX_INPUT_BYTES)?)
        .context("invalid local JSON snapshot")
}
fn views(path: &Path) -> Result<Vec<View>> {
    let catalog: Catalog = load(path)?;
    Ok(catalog
        .views
        .into_iter()
        .map(|v| View {
            name: v.name,
            requires: v.requires,
            operations: v
                .operations
                .into_iter()
                .map(|o| Operation {
                    name: o.name,
                    kind: match o.kind {
                        JsonKind::Read => Kind::Read,
                        JsonKind::Act => Kind::Act,
                    },
                    label: o.label,
                    schema: o.schema.into_bytes(),
                    requires: o.requires,
                })
                .collect(),
        })
        .collect())
}

impl Command {
    /// All reads, parsing, validation and rendering finish before main prints JSON.
    pub fn execute(self) -> Result<Value> {
        match self {
            Self::Replay(args) => args.execute(),
            Self::Build { catalog } => {
                let document = Bridge::document(&views(&catalog)?).map_err(anyhow::Error::msg)?;
                Ok(json!({"document_pin": schema_pin(&document)}))
            }
            Self::Preview {
                catalog,
                expected_pin,
                capabilities,
                grants,
                coglet,
                epoch,
                logical_time,
                page,
            } => {
                let bridge =
                    Bridge::new(views(&catalog)?, &expected_pin).map_err(anyhow::Error::msg)?;
                let caps: Capabilities = load(&capabilities)?;
                let grants: Grants = load(&grants)?;
                // Validate even when every view is causally hidden, so malformed
                // snapshots never become a successful empty preview.
                caps.to_cbor().map_err(anyhow::Error::msg)?;
                grants.to_cbor().map_err(anyhow::Error::msg)?;
                crate::checked("coglet-id", &json!(coglet))?;
                let index = bridge
                    .index(page, &caps, &grants, &coglet, epoch, logical_time)
                    .map_err(anyhow::Error::msg)?;
                Ok(json!({"document_pin": bridge.document_pin(),
                    "root": bridge.root(), "index": index}))
            }
        }
    }
}
