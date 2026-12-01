/// Whether a text is an Apple Developer Team ID: exactly 10 characters, each an uppercase
/// ASCII letter or a digit. The build script and the engine both use this one check.
/// Input: the text. Output: the answer.
pub fn team_id_valid(team: &str) -> bool {
    team.len() == 10
        && team
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}
