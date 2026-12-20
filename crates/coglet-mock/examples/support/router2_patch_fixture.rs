//! Fixed shared fixture expansion; never used by product protocol decoding.
use serde_json::Value;

type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn expand(mut value: Value) -> Result<Value, Error> {
    let shared: Value = serde_json::from_str(include_str!(
        "../../../../conformance/fixtures/router2-patch.fixture"
    ))?;
    fn visit(value: &mut Value, shared: &Value) -> Result<(), Error> {
        match value {
            Value::Object(map) if map.contains_key("$router2_patch") => {
                if map.len() != 1 {
                    return Err("invalid router2 patch reference".into());
                }
                let key = map["$router2_patch"]
                    .as_str()
                    .ok_or("invalid fixture key")?;
                *value = shared.get(key).ok_or("missing fixture string")?.clone();
                if let Some(parts) = value.as_array() {
                    let mut text = String::new();
                    for part in parts {
                        if let Some(literal) = part.as_str() {
                            text.push_str(literal);
                        } else {
                            let unit = part["repeat"].as_str().ok_or("invalid repeat")?;
                            let count = part["count"].as_u64().ok_or("invalid count")?;
                            text.push_str(&unit.repeat(count.try_into()?));
                        }
                    }
                    *value = Value::String(text);
                }
            }
            Value::Object(map) => {
                for item in map.values_mut() {
                    visit(item, shared)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, shared)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    visit(&mut value, &shared)?;
    Ok(value)
}
