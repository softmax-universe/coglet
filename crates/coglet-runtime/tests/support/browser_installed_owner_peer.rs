//! Original-channel browser response fixture. NOT a native enrolled actuator.
//! Only responds to actual compiled consumer actions, never creates a request,
//! completion or report. Private snapshot canaries must not escape into results.
use super::*;
use std::io::{Read, Write};
#[derive(Default)]
pub(super) struct Peer {
    buffer: Vec<u8>,
    pub operations: Vec<String>,
    seq: u64,
}
impl Peer {
    pub fn respond(&mut self, stream: &mut std::os::unix::net::UnixStream, now: u64) {
        stream.set_nonblocking(true).unwrap();
        loop {
            let mut chunk = [0; 8192];
            match stream.read(&mut chunk) {
                Ok(0) => panic!("original browser channel unexpectedly closed"),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("browser fixture read: {e}"),
            }
        }
        stream.set_nonblocking(false).unwrap();
        while self.buffer.len() >= 4 {
            let len = u32::from_be_bytes(self.buffer[..4].try_into().unwrap()) as usize;
            assert!(len < 1_048_576);
            if self.buffer.len() < 4 + len {
                break;
            }
            let message: Value = coglet_types::decode_profile(&self.buffer[4..4 + len])
                .unwrap()
                .deserialized()
                .unwrap();
            self.buffer.drain(..4 + len);
            if message["type"] != "act" {
                assert!(matches!(
                    message["type"].as_str(),
                    Some("hello_reply" | "health")
                ));
                continue;
            }
            let action = &message["body"]["action"];
            let operation = action["capability"].as_str().unwrap();
            let result = match (self.operations.len(), operation) {
                (0, "browser.open") => {
                    assert_eq!(action["args"]["url"], "https://example.com/");
                    json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/","title":"PRIVATE_OWNER_CANARY","nodes":[],"truncated":false})
                }
                (1, "browser.keep") => {
                    assert_eq!(action["args"]["tab_id"], 9);
                    json!({})
                }
                _ => panic!("no duplicate, commit, sensitive or unearned browser action"),
            };
            self.operations.push(operation.into());
            self.seq += 1;
            for frame in [
                json!({"type":"accept","body":{"id":action["id"],"correlation_id":action["correlation_id"],"accepted":true}}),
                json!({"type":"event","body":{"source":format!("surface:{}",key(175,7).public()),"kind":"action.outcome","seq":self.seq,"logical_time":now,"correlation_id":action["correlation_id"],"payload":{"id":action["id"],"correlation_id":action["correlation_id"],"status":"succeeded","result":result}}}),
            ] {
                let bytes = coglet_runtime::cbor(&frame).unwrap();
                stream
                    .write_all(&(bytes.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&bytes).unwrap();
            }
        }
    }
}
