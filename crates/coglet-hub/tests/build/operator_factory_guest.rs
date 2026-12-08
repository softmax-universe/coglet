//! Shared compiled guest fixture only; native transport acceptance lives in operator_saga.
#![allow(dead_code, unused_imports)]
include!("../../../coglet-runtime/tests/support/factory_database.rs");
#[path = "../../../coglet-runtime/tests/factory_tickets/mod.rs"]
pub(super) mod driver;
