//! Optional screen facts, fetched alongside conversation catch-up.
use super::*;
/// Facts that took longer describe a later moment than the one the person asked at.
pub(super) const LATE: std::time::Duration = std::time::Duration::from_secs(2);
/// What the person is looking at. Asked of the app as the request arrives, because
/// it may then wait for an earlier one while the person moves on. Any failure only
/// means a turn without it.
pub(super) async fn screen_context(bridge: Arc<Bridge>) -> Value {
    use coglet_llm::computer::context::CAPABILITY;
    let offered = |entry: &Value| entry["name"] == CAPABILITY;
    if !bridge.catalog().is_ok_and(|c| c.iter().any(offered)) {
        return Value::Null;
    }
    let call = json!({"kind":"tool_call","capability":CAPABILITY,"arguments":{}});
    let asked = async {
        bridge
            .request("computer", call)
            .await?
            .next_within(COMPUTER_TURN)
            .await
    };
    // The app answers this beside a step or card it is still working on. If it is late all
    // the same, the person may have moved on.
    match tokio::time::timeout(LATE, asked)
        .await
        .unwrap_or(Err(String::new()))
    {
        Ok(value) if value["kind"] == "tool_result" => value["result"].clone(),
        _ => Value::Null,
    }
}
