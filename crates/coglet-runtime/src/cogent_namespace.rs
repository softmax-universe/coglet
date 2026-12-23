//! The operator's cogent namespace file and address resolution
//! (`spec/cogent-namespace.md`, sections A, B and D). Nothing here sends a
//! message. Delivery is in `execution/cogent_messages.rs`.

use coglet_types::mail_routing::{
    ErlangMailTable, HeadPattern, MailClause, RouteTarget, TermPat,
    is_reserved_nondivertible_domain,
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const MAX_CHILDREN_PER_MEMBER: usize = 64;
/// Host receipt and model reply domains a message name may not use, on top of
/// the reserved nondivertible domains.
const HOST_DOMAINS: &[&str] = &["hub", "llm", "manage", "presence", "intent"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    messages: Vec<String>,
    members: Vec<FileMember>,
    routes: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMember {
    path: String,
    coglet: String,
    domains: Vec<String>,
}

#[derive(Debug)]
struct Member {
    coglet: String,
    domains: BTreeSet<String>,
}

/// One validated namespace file. It is read once and never changes afterwards.
#[derive(Debug)]
pub struct CogentNamespace {
    name: String,
    messages: BTreeSet<String>,
    /// Keyed by `owner` or `owner/child`.
    members: BTreeMap<String, Member>,
    /// Coglet ID to its key in `members`.
    paths: BTreeMap<String, String>,
    /// The cogent's own route table.
    routes: Option<ErlangMailTable>,
}

/// What an address names. A name grants nothing: the caller still checks grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Address<'a> {
    /// The coglet ID of a member.
    Member(&'a str),
    /// The cogent itself.
    Cogent,
    /// A member addressed by ID. Valid only as a reply: before delivery the
    /// caller MUST check that this coglet sent the sender a message with the
    /// same `correlation_id`, and fail with `permission_denied` otherwise.
    ReplyCandidate(&'a str),
}

/// Deliberately carries no detail, so an unknown and a private name look alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressError {
    NotFound,
    Unavailable,
    PermissionDenied,
}

impl AddressError {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Unavailable => "unavailable",
            Self::PermissionDenied => "permission_denied",
        }
    }
}

fn component(text: &str) -> bool {
    text.len() <= 32
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn coglet_id(text: &str) -> bool {
    text.strip_prefix("coglet:")
        .is_some_and(coglet_types::mail_routing::valid_sha256_hex)
}

pub(crate) fn adapter_operation(name: &str) -> String {
    format!("message name {name:?} is an adapter operation")
}

fn message_name(name: &str) -> Result<(), String> {
    let Some((domain, verb)) = name.split_once('.') else {
        return Err(format!("message name {name:?} is not a capability name"));
    };
    if !component(domain) || !component(verb) {
        return Err(format!("message name {name:?} is not a capability name"));
    }
    if name == "slow.route"
        || is_reserved_nondivertible_domain(domain)
        || HOST_DOMAINS.contains(&domain)
    {
        return Err(format!("message name {name:?} is reserved"));
    }
    if crate::catalog::is_operation(name) {
        return Err(adapter_operation(name));
    }
    Ok(())
}

fn unique(
    values: Vec<String>,
    check: impl Fn(&str) -> Result<(), String>,
) -> Result<BTreeSet<String>, String> {
    let mut set = BTreeSet::new();
    for value in values {
        check(&value)?;
        if let Some(value) = set.replace(value) {
            return Err(format!("duplicate entry {value:?}"));
        }
    }
    Ok(set)
}

impl CogentNamespace {
    /// Read and validate the file. `hosted` says whether this runtime hosts a
    /// coglet ID. Any error must stop startup.
    pub fn load(path: &Path, hosted: impl Fn(&str) -> bool) -> Result<Self, String> {
        std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| Self::parse(&bytes, hosted))
            .map_err(|e| format!("cogent namespace: {e}"))
    }

    pub fn parse(bytes: &[u8], hosted: impl Fn(&str) -> bool) -> Result<Self, String> {
        let shape: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        // Serde structs also accept arrays; the file uses objects only.
        if !shape.is_object()
            || shape["members"]
                .as_array()
                .is_some_and(|members| !members.iter().all(Value::is_object))
        {
            return Err("the file and each member must be objects".into());
        }
        if shape
            .get("routes")
            .is_some_and(|routes| !routes.is_string())
        {
            return Err("`routes` must be a string".into());
        }
        // Parse the bytes again: `Value` silently drops duplicate fields.
        let file: File = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if !component(&file.name) {
            return Err(format!("invalid cogent name {:?}", file.name));
        }
        let messages = unique(file.messages, message_name)?;
        let mut members = BTreeMap::new();
        let mut paths = BTreeMap::new();
        for member in file.members {
            let FileMember {
                path,
                coglet,
                domains,
            } = member;
            let mut parts = path.split('/');
            if !parts.by_ref().take(2).all(component) || parts.next().is_some() {
                return Err(format!("invalid member path {path:?}"));
            }
            if !coglet_id(&coglet) {
                return Err(format!("invalid coglet ID for {path:?}"));
            }
            if !hosted(&coglet) {
                return Err(format!(
                    "{path:?} names a coglet this runtime does not host"
                ));
            }
            let domains = unique(domains, |domain| {
                component(domain)
                    .then_some(())
                    .ok_or_else(|| format!("invalid domain {domain:?}"))
            })?;
            if paths.insert(coglet.clone(), path.clone()).is_some() {
                return Err(format!("{path:?} lists a coglet a second time"));
            }
            if members
                .insert(path.clone(), Member { coglet, domains })
                .is_some()
            {
                return Err(format!("duplicate member path {path:?}"));
            }
        }
        let mut children = BTreeMap::<&str, usize>::new();
        for path in members.keys() {
            if let Some((owner, _)) = path.split_once('/') {
                if !members.contains_key(owner) {
                    return Err(format!("{path:?} is listed without its owner"));
                }
                let count = children.entry(owner).or_default();
                *count += 1;
                if *count > MAX_CHILDREN_PER_MEMBER {
                    return Err(format!(
                        "{owner:?} has more than {MAX_CHILDREN_PER_MEMBER} children"
                    ));
                }
            }
        }
        let mut names = Self {
            name: file.name,
            messages,
            members,
            paths,
            routes: None,
        };
        if let Some(source) = file.routes {
            let table = ErlangMailTable::parse(&source).map_err(|e| format!("routes: {e}"))?;
            for clause in table.clauses() {
                names
                    .check_clause(None, clause)
                    .map_err(|code| format!("routes: {code}: {}", clause.to_erlang()))?;
            }
            names.routes = Some(table);
        }
        Ok(names)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The message names the operator listed.
    pub fn messages(&self) -> &BTreeSet<String> {
        &self.messages
    }

    /// The domains the file lists for the member at `owner` or `owner/child`.
    pub fn domains(&self, path: &str) -> Option<&BTreeSet<String>> {
        self.members.get(path).map(|member| &member.domains)
    }

    /// The cogent's own route table, from `routes`.
    pub fn routes(&self) -> Option<&ErlangMailTable> {
        self.routes.as_ref()
    }

    pub fn is_listed(&self, coglet: &str) -> bool {
        self.paths.contains_key(coglet)
    }

    /// A member with children. It alone has a route table of its own.
    pub fn is_owner(&self, coglet: &str) -> bool {
        self.paths.get(coglet).is_some_and(|path| {
            let prefix = format!("{path}/");
            self.members
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(child, _)| child.starts_with(&prefix))
        })
    }

    pub fn has_owners(&self) -> bool {
        self.members.keys().any(|path| path.contains('/'))
    }

    /// The coglet that owns `coglet`, when it is a child.
    pub fn owner_of(&self, coglet: &str) -> Option<&str> {
        let (owner, _) = self.paths.get(coglet)?.split_once('/')?;
        self.members.get(owner).map(|member| member.coglet.as_str())
    }

    /// What `worker(name)` means in the table of `owner`, or in the cogent's
    /// own table when `owner` is `None`.
    fn target(&self, owner: Option<&str>, name: &str) -> Option<&Member> {
        if !component(name) {
            return None;
        }
        match owner {
            Some(owner) => self
                .members
                .get(&format!("{}/{name}", self.paths.get(owner)?)),
            None => self.members.get(name),
        }
    }

    /// The coglet ID that `worker(name)` names in that table.
    pub fn worker(&self, owner: Option<&str>, name: &str) -> Option<&str> {
        self.target(owner, name)
            .map(|member| member.coglet.as_str())
    }

    /// Whether the table of `owner` may hold `clause`. The error is the code a
    /// refused change fails with.
    pub fn check_clause(
        &self,
        owner: Option<&str>,
        clause: &MailClause,
    ) -> Result<(), &'static str> {
        let RouteTarget::Worker(name) = &clause.target else {
            // The cogent is not a coglet, so it has no `self`.
            return owner.map(drop).ok_or("invalid_argument");
        };
        let child = self.target(owner, name).ok_or("invalid_argument")?;
        let listed = matches!(
            &clause.pattern,
            HeadPattern::Tuple { segments, .. }
                if matches!(
                    segments.first(),
                    Some(TermPat::Atom { value })
                        if !is_reserved_nondivertible_domain(value)
                            && child.domains.contains(value)
                )
        );
        listed.then_some(()).ok_or("permission_denied")
    }

    /// The stored table of `owner` with every clause the file no longer allows
    /// turned into `self`, or `None` when the file still allows them all.
    pub fn scrub(
        &self,
        owner: &str,
        table: &ErlangMailTable,
    ) -> Result<Option<ErlangMailTable>, String> {
        let mut clauses = table.clauses().to_vec();
        let mut changed = false;
        for clause in &mut clauses {
            if clause.target != RouteTarget::SelfSupervisor
                && self.check_clause(Some(owner), clause).is_err()
            {
                clause.target = RouteTarget::SelfSupervisor;
                changed = true;
            }
        }
        changed.then(|| ErlangMailTable::new(clauses)).transpose()
    }

    /// Resolve a `to` value written by `sender` (a coglet ID).
    pub fn resolve(&self, sender: &str, to: &str) -> Result<Address<'_>, AddressError> {
        let from = self.paths.get(sender);
        if to.starts_with("coglet:") {
            return from
                .and_then(|_| self.paths.get_key_value(to))
                .map(|(id, _)| Address::ReplyCandidate(id))
                .ok_or(AddressError::PermissionDenied);
        }
        let absolute = if let Some(rest) = to.strip_prefix("cog://") {
            let (cogent, path) = match rest.split_once('/') {
                Some((cogent, path)) => (cogent, Some(path)),
                None => (rest, None),
            };
            if cogent != self.name {
                return Err(AddressError::Unavailable);
            }
            match path {
                Some(path) => Some(path),
                None => {
                    return from.map(|_| Address::Cogent).ok_or(AddressError::NotFound);
                }
            }
        } else {
            to.strip_prefix('/')
        };
        let from = from.ok_or(AddressError::NotFound)?;
        let member = match absolute {
            // Children are private to their owner and its other children.
            Some(path) => match path.split_once('/') {
                Some((owner, _)) if from.split('/').next() != Some(owner) => None,
                _ => self.members.get(path),
            },
            // A bare name starts at the sender's own children.
            None => self.members.get(&format!("{from}/{to}")),
        };
        member
            .map(|member| Address::Member(&member.coglet))
            .ok_or(AddressError::NotFound)
    }
}
