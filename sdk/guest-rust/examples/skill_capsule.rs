//! Run: cargo run --locked -p coglet-guest-rust --example skill_capsule
//! Synthetic caller assertion only; not authentic proof or an installation.
use coglet_guest_rust::skill_capsule::SkillCapsule;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let capsule = SkillCapsule::compile(include_bytes!("skill_capsule_trace.json"))?;
    let result = capsule.replay(
        br#"{"item":"birch"}"#,
        br#"{"available":"birch","selected":null,"staged":null,"ready":true}"#,
    )?;
    assert_eq!(result.status, "completed");
    assert_eq!(result.state["staged"], "birch");
    assert_eq!(result.actions.len(), 2);
    assert!(result.residual.is_none());
    println!(
        "{} {} {}",
        result.status,
        result.actions.len(),
        result.state_hash
    );
    Ok(())
}
