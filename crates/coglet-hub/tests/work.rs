// Former binaries intentionally keep independent fixture modules and state.
#![allow(clippy::duplicate_mod)]
// Domain harness: keep each former integration binary in its own namespace.
#[path = "work/installed_work_host.rs"]
mod installed_work_host;
#[path = "work/memory_actor_write.rs"]
mod memory_actor_write;
#[path = "work/memory_boundary.rs"]
mod memory_boundary;
#[path = "work/memory_operator.rs"]
mod memory_operator;
#[path = "work/session_inbox.rs"]
mod session_inbox;
#[path = "work/shared_helpers.rs"]
mod shared_helpers;
#[path = "work/work_adapter.rs"]
mod work_adapter;
#[path = "work/work_adapter_custody.rs"]
mod work_adapter_custody;
#[path = "work/work_router.rs"]
mod work_router;
#[path = "work/work_router_live.rs"]
mod work_router_live;
#[path = "work/work_service.rs"]
mod work_service;
