//! ABI 1.1 storage. Point reads on the primary key cannot mint a paging
//! cursor. A page fits one statement in either direction, including framing.
use super::{
    Memory, Write,
    guest::{Command, Query, State, Storage, wake_storage},
    safety::{OwnedRegion, region_key, validate_ownership_deltas},
    world::Bounds,
};
use coglet_guest_rust::{Context, Event, Host, HostError, database::DbHost};
use coglet_types::{DatabaseDbStatement, Value as Wire};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};

const PAGE: usize = 15 * 4093; // leave room for a UTF-8 scalar across each cut
type Result<T> = std::result::Result<T, HostError>;
fn invalid<T>(_: T) -> HostError {
    HostError::InvalidArgument
}
fn encode(v: &impl Serialize) -> Result<String> {
    serde_json::to_string(v).map_err(invalid)
}
fn decode<T: DeserializeOwned + Serialize>(raw: &str) -> Result<T> {
    let value = serde_json::from_str(raw).map_err(invalid)?;
    if encode(&value)? != raw {
        return Err(HostError::InvalidArgument);
    }
    Ok(value)
}
fn key(name: &str, i: usize) -> String {
    format!("{name}/{i:016x}")
}

#[derive(Default, Serialize, Deserialize)]
struct Directory {
    core: usize,
    voxels: usize,
    undo: usize,
    regions: BTreeMap<String, Extent>,
    next: u64,
}
#[derive(Serialize, Deserialize, PartialEq)]
struct Extent {
    first: String,
    last: String,
    bounds: Bounds,
}
impl Extent {
    fn new(rows: &[OwnedRegion]) -> Result<Self> {
        let first = rows.first().ok_or(HostError::InvalidArgument)?;
        Ok(Self {
            first: first.owner.clone(),
            last: rows.last().unwrap().owner.clone(),
            bounds: rows
                .iter()
                .fold(first.bounds.clone(), |b, r| b.union(&r.bounds)),
        })
    }
}
#[derive(Default)]
struct Sqlite {
    dir: Directory,
    original: BTreeMap<String, String>,
    loaded: BTreeSet<String>,
    calls: usize,
    world_loaded: bool,
    undo_loaded: bool,
    ownership_write: bool,
}
impl Sqlite {
    fn call<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        statement: &str,
        params: Vec<Wire>,
    ) -> Result<Vec<Vec<Wire>>> {
        if self.calls == 32 {
            return Err(HostError::ResourceExhausted);
        }
        self.calls += 1;
        let page = ctx
            .database()
            .statement(&DatabaseDbStatement {
                operation: "statement".into(),
                statement: statement.into(),
                mode: if statement == "memory_get" {
                    "read"
                } else {
                    "write"
                }
                .into(),
                params,
                cursor: None,
                max_rows: 1,
                max_bytes: 65536,
            })
            .map_err(|_| HostError::Conflict)?;
        if page.next_cursor != Wire::Null {
            return Err(HostError::Conflict);
        }
        Ok(page.rows)
    }
    fn get<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        id: &str,
    ) -> Result<Option<String>> {
        let rows = self.call(ctx, "memory_get", vec![Wire::Text(id.into())])?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        if row.len() != 16 || row[0].as_text() != Some(id) {
            return Err(HostError::InvalidArgument);
        }
        let mut data = String::new();
        for cell in &row[1..] {
            data.push_str(cell.as_text().ok_or(HostError::InvalidArgument)?);
        }
        self.original.insert(id.into(), data.clone());
        Ok(Some(data))
    }
    fn put<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        id: &str,
        mut data: &str,
    ) -> Result<()> {
        if self.original.get(id).is_some_and(|old| old == data) {
            return Ok(());
        }
        let mut args = vec![Wire::Text(id.into())];
        for _ in 0..15 {
            let (part, rest) = data.split_at(data.floor_char_boundary(4096));
            args.push(Wire::Text(part.into()));
            data = rest;
        }
        if !data.is_empty() {
            return Err(HostError::ResourceExhausted);
        }
        self.call(ctx, "memory_put", args)?;
        Ok(())
    }
    fn delete<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        start: String,
        end: String,
    ) -> Result<()> {
        self.call(
            ctx,
            "memory_delete",
            vec![Wire::Text(start), Wire::Text(end)],
        )?;
        Ok(())
    }
    fn read<H: Host + DbHost, T: DeserializeOwned + Serialize>(
        &mut self,
        ctx: &mut Context<'_, H>,
        name: &str,
        count: usize,
    ) -> Result<T> {
        let mut data = String::new();
        for i in 0..count {
            data.push_str(
                &self
                    .get(ctx, &key(name, i))?
                    .ok_or(HostError::InvalidArgument)?,
            );
        }
        decode(&data)
    }
    fn write<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        name: &str,
        old: usize,
        value: &impl Serialize,
    ) -> Result<usize> {
        let data = encode(value)?;
        let mut rest = data.as_str();
        let mut i = 0;
        while !rest.is_empty() {
            let (part, next) = rest.split_at(rest.floor_char_boundary(PAGE));
            self.put(ctx, &key(name, i), part)?;
            rest = next;
            i += 1;
        }
        if i < old {
            self.delete(ctx, key(name, i), key(name, old))?;
        }
        Ok(i)
    }
    fn load_regions<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        m: &mut Memory,
        ids: Vec<String>,
    ) -> Result<()> {
        for id in ids {
            if !self.loaded.insert(id.clone()) {
                continue;
            }
            let data = self.get(ctx, &id)?.ok_or(HostError::InvalidArgument)?;
            let rows: Vec<OwnedRegion> = decode(&data)?;
            if Extent::new(&rows)? != self.dir.regions[&id]
                || !rows.is_sorted_by(|a, b| region_key(a) <= region_key(b))
            {
                return Err(HostError::InvalidArgument);
            }
            for row in &rows {
                row.validate().map_err(invalid)?;
            }
            m.owned_regions.extend(rows);
        }
        m.owned_regions
            .sort_by(|a, b| region_key(a).cmp(&region_key(b)));
        Ok(())
    }
    // Conservatively follow the spatial closure of each owner's deltas.
    // A bridge can extend a box into another page. Recheck after each
    // expansion, including edits already made earlier in this wake.
    fn affected_pages(&self, m: &Memory, deltas: &[OwnedRegion]) -> Vec<String> {
        let mut areas = BTreeMap::<&str, Bounds>::new();
        for delta in deltas {
            areas
                .entry(&delta.owner)
                .and_modify(|b| *b = b.union(&delta.bounds))
                .or_insert_with(|| delta.bounds.clone());
        }
        for region in &m.owned_regions {
            if let Some(area) = areas.get_mut(region.owner.as_str()) {
                *area = area.union(&region.bounds);
            }
        }
        let mut ids = BTreeSet::new();
        loop {
            let mut expanded = false;
            for (id, e) in &self.dir.regions {
                for (&owner, area) in &mut areas {
                    if e.first.as_str() <= owner
                        && owner <= e.last.as_str()
                        && area.near(&e.bounds, 2)
                    {
                        ids.insert(id.clone());
                        let union = area.union(&e.bounds);
                        expanded |= union != *area;
                        *area = union;
                    }
                }
            }
            if !expanded {
                break;
            }
        }
        // A disjoint append can share the tail page.
        if ids.is_empty()
            && let Some(id) = self.dir.regions.keys().next_back()
        {
            ids.insert(id.clone());
        }
        ids.into_iter().collect()
    }
    fn save_regions<H: Host + DbHost>(
        &mut self,
        ctx: &mut Context<'_, H>,
        rows: &[OwnedRegion],
    ) -> Result<()> {
        // Repack only the pages participating in this wake, preserving all
        // other keys. Reuse their ids before allocating any new ones.
        let mut ids = std::mem::take(&mut self.loaded).into_iter();
        let mut start = 0;
        while start < rows.len() {
            let mut size = 1;
            let mut end = start;
            for r in &rows[start..] {
                size += encode(r)?.len() + 1;
                if size > PAGE {
                    break;
                }
                end += 1;
            }
            if end == start {
                return Err(HostError::ResourceExhausted);
            }
            let id = if let Some(id) = ids.next() {
                id
            } else {
                let id = format!("region/{:016x}", self.dir.next);
                self.dir.next = self
                    .dir
                    .next
                    .checked_add(1)
                    .ok_or(HostError::ResourceExhausted)?;
                id
            };
            let page = &rows[start..end];
            self.dir.regions.insert(id.clone(), Extent::new(page)?);
            self.put(ctx, &id, &encode(&page)?)?;
            start = end;
        }
        for id in ids {
            self.dir.regions.remove(&id);
            self.delete(ctx, id.clone(), format!("{id}!"))?;
        }
        Ok(())
    }
}
impl<H: Host + DbHost> Storage<H> for Sqlite {
    const SQLITE: bool = true;
    fn load(&mut self, ctx: &mut Context<'_, H>) -> Result<Option<State>> {
        let Some(raw) = self.get(ctx, "directory")? else {
            if ctx.read_file(super::guest::STATE)?.is_some()
                || self.get(ctx, &key("core", 0))?.is_some()
            {
                return Err(HostError::Conflict);
            }
            return Ok(None);
        };
        let pages: usize = decode(&raw)?;
        self.dir = self.read(ctx, "index", pages)?;
        let state: State = self.read(ctx, "core", self.dir.core)?;
        if state.byte_cursor.is_none()
            || !state.memory.owned_regions.is_empty()
            || !state.memory.undo.is_empty()
            || !state.memory.world.voxels.is_empty()
        {
            return Err(HostError::InvalidArgument);
        }
        Ok(Some(state))
    }
    fn prepare(&mut self, ctx: &mut Context<'_, H>, m: &mut Memory, cmd: &Command) -> Result<()> {
        let (world, undo) = match cmd {
            Command::Write {
                coworld,
                expected_revision,
                ..
            } if coworld != m.coworld() || *expected_revision != m.revision() => return Ok(()),
            Command::Query { coworld, .. } if coworld != m.coworld() => return Ok(()),
            Command::Write { write, .. } => {
                if let Write::RecordOwnership { regions } = write {
                    // Let command handling refuse invalid input before a broad
                    // spatial read can exhaust the wake's statement budget.
                    if validate_ownership_deltas(regions).is_err() {
                        return Ok(());
                    }
                    self.ownership_write = true;
                    let ids = self.affected_pages(m, regions);
                    self.load_regions(ctx, m, ids)?;
                }
                let spatial = matches!(
                    write,
                    Write::World { .. }
                        | Write::VerifiedWorld { .. }
                        | Write::ScopedWorld { .. }
                        | Write::Undo { .. }
                );
                (
                    spatial
                        || !m.agent_blocks.is_empty()
                        || matches!(write, Write::AgentBlock { .. }),
                    spatial,
                )
            }
            Command::Query { query, .. } => {
                if let Query::OwnerSummary { bounds } = query {
                    let ids = self
                        .dir
                        .regions
                        .iter()
                        .filter(|(_, e)| e.bounds.near(bounds, 0))
                        .map(|(id, _)| id.clone())
                        .collect();
                    self.load_regions(ctx, m, ids)?;
                }
                (
                    matches!(
                        query,
                        Query::World { .. } | Query::Voxel { .. } | Query::Safety
                    ),
                    matches!(query, Query::UndoSnapshot { .. }),
                )
            }
        };
        if world && !self.world_loaded {
            if self.dir.voxels > 0 {
                m.world.voxels = self.read(ctx, "voxels", self.dir.voxels)?;
            }
            self.world_loaded = true;
        }
        if undo && !self.undo_loaded {
            if self.dir.undo > 0 {
                m.undo = self.read(ctx, "undo", self.dir.undo)?;
            }
            self.undo_loaded = true;
        }
        m.validate().map_err(invalid)
    }
    fn save(&mut self, ctx: &mut Context<'_, H>, mut state: State) -> Result<()> {
        let m = &mut state.memory;
        if self.ownership_write {
            self.save_regions(ctx, &m.owned_regions)?;
        }
        m.owned_regions.clear();
        if self.world_loaded && (self.dir.voxels > 0 || !m.world.voxels.is_empty()) {
            self.dir.voxels = self.write(ctx, "voxels", self.dir.voxels, &m.world.voxels)?;
        }
        m.world.voxels.clear();
        if self.undo_loaded && (self.dir.undo > 0 || !m.undo.is_empty()) {
            self.dir.undo = self.write(ctx, "undo", self.dir.undo, &m.undo)?;
        }
        m.undo.clear();
        self.dir.core = self.write(ctx, "core", self.dir.core, &state)?;
        let old = self
            .original
            .get("directory")
            .map(|v| decode(v))
            .transpose()?
            .unwrap_or(0);
        let dir = std::mem::take(&mut self.dir);
        let pages = self.write(ctx, "index", old, &dir)?;
        self.put(ctx, "directory", &pages.to_string())
    }
}
#[cfg_attr(feature = "coworld", coglet_guest_rust::coglet)]
pub fn wake<H: Host + DbHost>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<()> {
    wake_storage(ctx, events, &mut Sqlite::default())
}
