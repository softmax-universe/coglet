//! Isolated mock/reference wire peers, selected by an explicit subcommand.
#[allow(dead_code)]
#[path = "support/router2_backend.rs"]
mod backend;
#[path = "support/mock_conformance.rs"]
mod conformance;
#[allow(dead_code)]
#[path = "support/router2_oracle.rs"]
mod oracle;
#[path = "support/mock_refusal.rs"]
mod refusal;
#[path = "support/mock_saturation.rs"]
mod saturation;
#[tokio::main]
async fn main() -> coglet_mock::hub::Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .ok_or("expected conformance, refusal or saturation")?;
    if args.next().is_some() {
        return Err("expected exactly one router2_mock_peer subcommand".into());
    }
    match command.as_str() {
        "conformance" => conformance::run().await,
        "refusal" => refusal::run().await,
        "saturation" => saturation::run().await,
        _ => Err("expected conformance, refusal or saturation".into()),
    }
}
