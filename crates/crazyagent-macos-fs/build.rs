include!("src/team_id.rs");

/// Refuses a build whose release team id is set but is not a Team ID, so a typo can never
/// ship a requirement no signed app meets. An unset or empty id builds, and that build
/// refuses every peer. Output: none; the build fails on a bad id.
fn main() {
    println!("cargo::rerun-if-env-changed=CRAZYAGENT_RELEASE_TEAM_ID");
    if let Ok(team) = std::env::var("CRAZYAGENT_RELEASE_TEAM_ID") {
        assert!(
            team.is_empty() || team_id_valid(&team),
            "CRAZYAGENT_RELEASE_TEAM_ID must be 10 characters, each A-Z or 0-9"
        );
    }
}
