use std::time::Duration;

use pyhost::SecurityPolicy;

#[test]
fn security_policy_builder_preserves_age() {
    let policy = SecurityPolicy::default().minimum_release_age(Duration::from_secs(86400));
    assert_eq!(policy.minimum_release_age, Some(Duration::from_secs(86400)));
}
