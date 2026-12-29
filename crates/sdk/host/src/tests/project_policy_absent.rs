use sdk::Refusal;

/// Calls the stored-policy and file capabilities of `project_policy` on a provider set.
/// Inputs: the set and a receiver. Output: each call's answer, handed to `seen`.
pub(super) fn calls(none: &crate::generated::Providers<'_>, seen: &dyn Fn(Result<(), Refusal>)) {
    seen(
        sdk::generated::project_policy::Provide::get(none.project_policy, "plugin", String::new())
            .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::instruction_file(
            none.project_policy,
            "plugin",
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::save_full_access(
            none.project_policy,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
            Vec::new(),
            Vec::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::save(
            none.project_policy,
            "plugin",
            String::new(),
            None,
            Vec::new(),
            Vec::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::readme(
            none.project_policy,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::placed_outside(
            none.project_policy,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_policy::Provide::move_state(
            none.project_policy,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
}
