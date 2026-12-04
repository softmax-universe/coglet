use coglet_proto::signing;
use iroh::SecretKey;
use serde_json::{Value, json};

pub const WAT: &str = "(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))";
pub fn sign(key: &SecretKey, statement: Value) -> Value {
    let sig = key.sign(&signing::preimage("delegation", &statement).unwrap());
    json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())})
}
