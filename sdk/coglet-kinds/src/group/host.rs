//! What a group asks its host to do with a coglet.
use super::{LOOK, MAX_BACKOFF, Member, Status};
use crate::contract::Failure;
use crate::manage::{Info, Manage};
use crate::step::{Cx, SECOND};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn tag(step: &str, name: &str, about: &str) -> String {
    serde_json::json!([step, name, about]).to_string()
}

pub(super) fn settle(member: &mut Member, event_id: &str) {
    if let Some(owed) = member.owed.as_mut().filter(|o| o.event_id == event_id) {
        owed.settled = true;
    }
}

/// Stops a coglet that is no longer a member; every beat repeats it until done.
pub(super) fn stop(stopping: &mut BTreeSet<String>, coglet: String, cx: &mut Cx) {
    if !coglet.is_empty() {
        let request = Manage::Stop {
            coglet: coglet.clone(),
        };
        cx.manage(tag("stop", "", &coglet), request);
        stopping.insert(coglet);
    }
}

pub(super) fn info(v: &Value) -> Option<Info> {
    serde_json::from_value(v.clone()).ok()
}

/// The host will never accept this code, so trying again is pointless.
pub(super) fn refused(f: &Failure) -> bool {
    matches!(
        f.code.as_str(),
        "invalid_argument" | "not_found" | "permission_denied"
    )
}

pub(super) fn retry(name: &str, member: &mut Member, cx: &mut Cx) {
    if member.status == Status::Up {
        member.status = Status::Starting;
    }
    let wait = SECOND << member.tries.min(6);
    member.tries += 1;
    cx.timer(format!("{LOOK}{name}"), wait.min(MAX_BACKOFF));
}

pub(super) fn create(name: &str, member: &Member, cx: &mut Cx) {
    cx.manage(
        tag("create", name, ""),
        Manage::Create {
            name: member.host_name.clone(),
            revision: member.want.clone(),
        },
    );
}

/// Everything a stopped member needs to run again: the code it should have, a
/// decision about the event that failed, and a start. The host does them in order.
pub(super) fn resume(name: &str, member: &Member, cx: &mut Cx) {
    let coglet = member.coglet.clone();
    if member.have != member.want {
        set_code(name, member, cx);
    }
    if let Some(owed) = member.owed.clone().filter(|o| !o.settled) {
        let (coglet, event_id) = (coglet.clone(), owed.event_id);
        let tag = tag("keep", name, &event_id);
        let request = if owed.keep {
            Manage::Redeliver { coglet, event_id }
        } else {
            Manage::Drop { coglet, event_id }
        };
        cx.manage(tag, request);
    }
    cx.manage(tag("start", name, ""), Manage::Start { coglet });
}

pub(super) fn read(name: &str, member: &Member, cx: &mut Cx) {
    cx.manage(
        tag("read", name, ""),
        Manage::Read {
            coglet: member.coglet.clone(),
        },
    );
}

pub(super) fn set_code(name: &str, member: &Member, cx: &mut Cx) {
    cx.manage(
        tag("code", name, &member.want),
        Manage::SetCode {
            coglet: member.coglet.clone(),
            revision: member.want.clone(),
            expected: member.have.clone(),
        },
    );
}
