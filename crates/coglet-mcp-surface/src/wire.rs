//! One connection to a server, whatever its transport.
use crate::http;
use crate::rpc::Error;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use crate::stdio;
use serde_json::Value;
use std::time::Instant;

pub enum Wire {
    Http(Box<http::Server>),
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    Stdio(stdio::Server),
}

macro_rules! each {
    ($wire:expr, $server:ident => $http:expr, $stdio:expr) => {
        match $wire {
            Wire::Http($server) => $http,
            #[cfg(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            Wire::Stdio($server) => $stdio,
        }
    };
}

impl Wire {
    /// Queue a request without blocking; this is where an effect starts.
    pub fn start(&mut self, method: &str, params: Value) -> Result<u64, Error> {
        each!(self, s => s.start(method, params), s.start(method, params))
    }

    pub fn wait(
        &mut self,
        id: u64,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<Value, Error> {
        each!(self, s => s.wait(id, deadline, stop), s.wait(id, deadline, stop))
    }

    pub fn notify(
        &mut self,
        method: &str,
        deadline: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), Error> {
        each!(self, s => s.notify(method, deadline, stop), s.notify(method))
    }

    pub fn take_list_changed(&mut self) -> bool {
        each!(self, s => s.take_list_changed(), s.take_list_changed())
    }

    /// The connection is known to be over; an HTTP one never is in advance.
    pub fn closed(&self) -> bool {
        each!(self, _s => false, _s.closed())
    }
}
