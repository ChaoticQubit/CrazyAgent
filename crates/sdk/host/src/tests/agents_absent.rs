use sdk::Refusal;

/// Calls every `agents` capability of a provider set, each answer handed to `seen`.
pub(super) fn calls(none: &crate::generated::Providers<'_>, seen: &dyn Fn(Result<(), Refusal>)) {
    seen(
        sdk::generated::project_policy::Provide::choices(
            none.project_policy,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::agents::Provide::repository(none.agents, "plugin", String::new()).map(drop),
    );
    seen(
        sdk::generated::agents::Provide::create_repository(
            none.agents,
            "plugin",
            String::new(),
            Vec::new(),
            Vec::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(sdk::generated::agents::Provide::diff(none.agents, "plugin", String::new(), 0).map(drop));
    seen(sdk::generated::agents::Provide::landing(none.agents, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::agents::Provide::save_landing(
            none.agents,
            "plugin",
            String::new(),
            sdk::generated::agents::Landing {
                branch: None,
                mode: sdk::generated::agents::LandingMode::Squash,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::agents::Provide::accept(
            none.agents,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::agents::Provide::accept_unshown(
            none.agents,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(sdk::generated::agents::Provide::discard(
        none.agents,
        "plugin",
        String::new(),
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::unkept(none.agents, "plugin", String::new()).map(drop));
    seen(sdk::generated::agents::Provide::discard_without(
        none.agents,
        "plugin",
        String::new(),
        String::new(),
        Vec::new(),
    ));
    seen(sdk::generated::agents::Provide::restore(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::undo(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::update(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::branches(none.agents, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::agents::Provide::commit_owner_files(
            none.agents,
            "plugin",
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::agents::Provide::finished(none.agents, "plugin", String::new(), 0)
            .map(drop),
    );
    seen(sdk::generated::agents::Provide::counts(none.agents, "plugin").map(drop));
    seen(
        sdk::generated::agents::Provide::open(
            none.agents,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(sdk::generated::agents::Provide::remove(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::graph(none.agents, "plugin", String::new()).map(drop));
    seen(sdk::generated::agents::Provide::save_graph(
        none.agents,
        "plugin",
        String::new(),
        true,
    ));
    seen(sdk::generated::agents::Provide::cleanup(none.agents, "plugin").map(drop));
    seen(sdk::generated::agents::Provide::save_cleanup(
        none.agents,
        "plugin",
        sdk::generated::agents::CleanupSettings {
            mode: sdk::generated::agents::CleanupMode::Manual,
            days: 1,
        },
    ));
    seen(
        sdk::generated::agents::Provide::leftovers(none.agents, "plugin", String::new(), 0)
            .map(drop),
    );
    seen(sdk::generated::agents::Provide::remove_leftover(
        none.agents,
        "plugin",
        String::new(),
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::stop(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::interrupt(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::restart(
        none.agents,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::list(none.agents, "plugin", String::new(), 0).map(drop));
    seen(sdk::generated::agents::Provide::given(none.agents, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::agents::Provide::output(none.agents, "plugin", String::new(), 0).map(drop),
    );
    seen(sdk::generated::agents::Provide::send(
        none.agents,
        "plugin",
        String::new(),
        String::new(),
    ));
    seen(
        sdk::generated::agents::Provide::start(
            none.agents,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    let harness = String::new;
    seen(
        sdk::generated::agents::Provide::sign_in(none.agents, "plugin", harness(), 1, false)
            .map(drop),
    );
    seen(
        sdk::generated::agents::Provide::sign_in_status(none.agents, "plugin", harness(), 1)
            .map(drop),
    );
    seen(sdk::generated::agents::Provide::sign_in_code(
        none.agents,
        "plugin",
        harness(),
        1,
        String::new(),
    ));
    seen(sdk::generated::agents::Provide::sign_in_cancel(
        none.agents,
        "plugin",
        harness(),
        1,
    ));
    seen(sdk::generated::agents::Provide::sign_out(
        none.agents,
        "plugin",
        harness(),
        1,
    ));
}
