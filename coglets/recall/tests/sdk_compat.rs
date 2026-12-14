use coglet_guest_rust::HostError;
use coglet_memory::recall::Outcome;
use coglet_recall::commands::Reply;

#[test]
fn sdk_diff_outcome_is_not_a_supported_guest_reply() {
    assert_eq!(
        Reply::try_from(Outcome::Diff(None)),
        Err(HostError::InvalidArgument)
    );
}
