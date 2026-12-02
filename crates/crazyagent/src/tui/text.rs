pub use crazyagent_tui::text::*;

/// The screen's sentence for a problem it has no copy for, naming the code.
/// Inputs: the sentence and the problem. Output: "<sentence> (code: <code>)",
/// with `UNPLAIN_CODE` in place of a problem that is not a plain code, so raw
/// error text never reaches the screen; a storage answer, the owner-busy code and
/// a version mismatch each read as their own sentence on every screen.
pub fn coded(sentence: &str, problem: &str) -> String {
    if problem == super::seam::OWNER_BUSY {
        return crate::config::OWNER_BUSY_LINE.to_owned();
    }
    if problem == "owner_queue_not_submitted" {
        return crate::config::OWNER_QUEUE_LINE.to_owned();
    }
    if problem == "storage_starting_not_submitted" {
        return crate::config::STORAGE_STARTING_LINE.to_owned();
    }
    if problem == "storage_busy_not_submitted" {
        return crate::config::STORAGE_BUSY_LINE.to_owned();
    }
    if problem == "access_change_pending" {
        return crate::config::ACCESS_CHANGE_PENDING_LINE.to_owned();
    }
    if problem == "engine_version_mismatch" {
        return crate::config::ENGINE_VERSION_LINE.to_owned();
    }
    let code = if plain_code(problem) {
        problem
    } else {
        UNPLAIN_CODE
    };
    format!("{sentence} (code: {code})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_mismatch_reads_as_the_shared_sentence_on_every_screen() {
        assert_eq!(
            coded("Could not read.", "engine_version_mismatch"),
            crate::config::ENGINE_VERSION_LINE
        );
    }

    #[test]
    fn a_problem_without_copy_names_its_code_and_never_its_raw_text() {
        assert_eq!(
            coded("That didn't work. Try again.", "pool_summary_bounds"),
            "That didn't work. Try again. (code: pool_summary_bounds)"
        );
        let longest = "a".repeat(96);
        assert_eq!(coded("No.", &longest), format!("No. (code: {longest})"));
        assert!(plain_code(UNPLAIN_CODE));
        let too_long = "a".repeat(97);
        for raw in [
            "",
            "Permission denied (os error 13)",
            "database is locked",
            "/Users/owner/Projects/secret",
            "Pool_Missing",
            "pool-missing",
            "pool missing",
            "pöol",
            &too_long,
        ] {
            assert!(!plain_code(raw), "{raw:?}");
            assert_eq!(
                coded("Something went wrong. Try again.", raw),
                "Something went wrong. Try again. (code: engine_error_unplain)",
                "{raw:?}"
            );
        }
    }
}
