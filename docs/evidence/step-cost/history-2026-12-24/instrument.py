# Adds per-operation timers to a scratch checkout of the base (never committed).
import pathlib, re
R = pathlib.Path('crates/coglet-runtime/src')

def sub(path, old, new, count=1):
    p = R / path
    s = p.read_text()
    assert s.count(old) >= 1, (path, old)
    p.write_text(s.replace(old, new, count))

lib = R / 'lib.rs'
lib.write_text(lib.read_text() + '''
#[doc(hidden)]
#[macro_export]
macro_rules! tm {
    ($l:expr, $e:expr) => {{
        let t = std::time::Instant::now();
        let v = $e;
        eprintln!("T {} {}", $l, t.elapsed().as_nanos());
        v
    }};
}
''')

TO_V = 'serde_json::to_value(&next).map_err(|e| e.to_string())?'
sd = 'execution/service_delivery.rs'
p = R / sd
s = p.read_text()
head, tail = s.split('pub fn enqueue(&mut self, event: Value)', 1)
tail = tail.replace('let mut next = self.state.clone();', 'let mut next = crate::tm!("enqueue.clone", self.state.clone());', 1)
tail = tail.replace('&' + TO_V, '&crate::tm!("enqueue.to_value", ' + TO_V + ')', 1)
p.write_text(head + 'pub fn enqueue(&mut self, event: Value)' + tail)
sub(sd, 'let mut next = self.state.clone();\n        next.runtime.records.spill_to', 'let mut next = crate::tm!("begin.clone", self.state.clone());\n        next.runtime.records.spill_to')
sub(sd, 'let mut next = self.state.clone();\n        let mut due', 'let mut next = crate::tm!("timers.clone", self.state.clone());\n        let mut due')
sub(sd, 'let state = ' + TO_V, 'let state = crate::tm!("step.to_value", ' + TO_V + ')')
sub('execution/mod.rs', '&serde_json::to_value(intent).map_err(|e| e.to_string())?', '&crate::tm!("intent.to_value", serde_json::to_value(intent).map_err(|e| e.to_string())?)')
d = R / 'execution/dispatch.rs'
s = d.read_text()
head, tail = s.split('pub(super) fn prepare_dispatch_guarded(', 1)
tail = tail.replace('let mut next = self.state.clone();', 'let mut next = crate::tm!("dispatch.clone", self.state.clone());', 1)
head2, tail2 = tail.split('fn commit_dispatch(&mut self, next: ServiceState)', 1)
tail2 = tail2.replace('&' + TO_V, '&crate::tm!("dispatch.to_value", ' + TO_V + ')', 1)
d.write_text(head + 'pub(super) fn prepare_dispatch_guarded(' + head2 + 'fn commit_dispatch(&mut self, next: ServiceState)' + tail2)
j = 'journal.rs'
sub(j, 'state_delta::encode(self.state.as_deref(), state, self.min_delta)?;\n            let mut map', 'crate::tm!("wal.state_delta", state_delta::encode(self.state.as_deref(), state, self.min_delta)?);\n            let mut map')
sub(j, 'let hash = digest(&coglet_types::encode_profile(&V::Map(map.clone()))?);', 'let hash = crate::tm!("wal.hash_encode", digest(&coglet_types::encode_profile(&V::Map(map.clone()))?));')
sub(j, 'Ok((coglet_types::encode_profile(&V::Map(map))?, hash))', 'Ok((crate::tm!("wal.frame_encode", coglet_types::encode_profile(&V::Map(map))?), hash))')
sub(j, 'file.sync_all()\n', 'crate::tm!("wal.fsync", file.sync_all())\n')
sub(j, 'self.state = Some(Arc::new(state.clone()));\n        mark(&self.phase, Phase::CacheReturn);', 'crate::tm!("wal.cache_clone_and_drop", self.state = Some(Arc::new(state.clone())));\n        mark(&self.phase, Phase::CacheReturn);')
