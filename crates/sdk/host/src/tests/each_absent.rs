use std::cell::Cell;

use sdk::{Refusal, Tier};

use super::{agents_absent, project_policy_absent};

/// The shared none base answers every kernel capability with the provider-absent refusal:
/// each method of each `Providers::NONE` field, one call per kernel-tier capability.
#[test]
fn each_none_provider_answers_provider_absent() {
    let none = crate::generated::Providers::NONE;
    let absent = Refusal::Failed {
        code: "cap_provider_absent".to_owned(),
    };
    let calls = Cell::new(0_usize);
    let seen = |answer: Result<(), Refusal>| {
        assert_eq!(answer, Err(absent.clone()));
        calls.set(calls.get() + 1);
    };
    let questions = none.questions;
    let question = sdk::generated::questions::NewQuestion {
        project: String::new(),
        key: String::new(),
        run: 1,
        workflow: String::new(),
        question: String::new(),
        kind: sdk::generated::questions::QuestionKind::Single,
        options: Vec::new(),
        recommended: None,
        context: None,
    };
    seen(sdk::generated::questions::Provide::ask(questions, "plugin", question).map(drop));
    seen(sdk::generated::questions::Provide::withdraw(questions, "plugin", 1, 1).map(drop));
    seen(
        sdk::generated::questions::Provide::list(questions, "plugin", String::new(), None)
            .map(drop),
    );
    seen(sdk::generated::questions::Provide::counts(questions, "plugin", None).map(drop));
    seen(
        sdk::generated::questions::Provide::answer(questions, "plugin", 1, 1, Vec::new(), None)
            .map(drop),
    );
    seen(sdk::generated::questions::Provide::dismiss(questions, "plugin", 1, 1).map(drop));
    seen(
        sdk::generated::questions::Provide::dismiss_many(questions, "plugin", Vec::new()).map(drop),
    );
    seen(
        sdk::generated::agents::Provide::activity(none.agents, "plugin", String::new(), 0)
            .map(drop),
    );
    seen(
        sdk::generated::agents::Provide::changes(none.agents, "plugin", String::new(), 0).map(drop),
    );
    agents_absent::calls(&none, &seen);
    seen(
        sdk::generated::git_publish::Provide::inspect(
            none.git_publish,
            "plugin",
            String::new(),
            false,
        )
        .map(drop),
    );
    seen(
        sdk::generated::git_publish::Provide::scan(
            none.git_publish,
            "plugin",
            String::new(),
            Vec::new(),
            false,
        )
        .map(drop),
    );
    seen(
        sdk::generated::git_publish::Provide::prepare(
            none.git_publish,
            "plugin",
            String::new(),
            String::new(),
            false,
            false,
            false,
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::git_publish::Provide::commit(
            none.git_publish,
            "plugin",
            String::new(),
            Vec::new(),
            false,
            sdk::generated::git_publish::Approved {
                head: None,
                older_count: 0,
                digest: None,
            },
            String::new(),
            1,
        )
        .map(drop),
    );
    seen(sdk::generated::git_publish::Provide::drop(
        none.git_publish,
        "plugin",
        String::new(),
    ));
    seen(
        sdk::generated::git_publish::Provide::attach(
            none.git_publish,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::git_remote::Provide::clone(
            none.git_remote,
            "plugin",
            String::new(),
            String::new(),
            sdk::generated::secrets::Secret::from_kernel(1),
        )
        .map(drop),
    );
    seen(
        sdk::generated::git_remote::Provide::push(
            none.git_remote,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            sdk::generated::secrets::Secret::from_kernel(1),
        )
        .map(drop),
    );
    seen(sdk::generated::git_remote::Provide::keep_cli_token(none.git_remote, "plugin").map(drop));
    seen(sdk::generated::settings::Provide::notify(none.settings, "plugin").map(drop));
    seen(
        sdk::generated::settings::Provide::save_notify(
            none.settings,
            "plugin",
            sdk::generated::settings::NotifySettings {
                questions: true,
                finished: true,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::context_rows::Provide::texts(
            none.context_rows,
            "plugin",
            String::new(),
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::context_rows::Provide::settings(none.context_rows, "plugin", String::new())
            .map(drop),
    );
    seen(
        sdk::generated::context_rows::Provide::save_settings(
            none.context_rows,
            "plugin",
            String::new(),
            sdk::generated::context_rows::Order {
                mode: sdk::generated::context_rows::Mode::ProjectOnly,
                repeated: sdk::generated::context_rows::Repeated::LeaveOut,
                edits: sdk::generated::context_rows::Edits::NextMessage,
                budget: 0,
            },
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::editor::Provide::spawn(
            none.editor,
            "plugin",
            sdk::generated::editor::EditorLaunch {
                project: String::new(),
            },
        )
        .map(drop),
    );
    {
        use sdk::generated::editor::Provide;
        let editor = none.editor;
        seen(Provide::extensions(editor, "plugin", String::new()).map(drop));
        let (project, id, version) = (String::new(), String::new(), String::new());
        seen(Provide::approve_extension(editor, "plugin", project, id, version).map(drop));
    }
    {
        use sdk::generated::folders::Provide;
        let folders = none.folders;
        seen(Provide::files(folders, "plugin", String::new()).map(drop));
        seen(Provide::read(folders, "plugin", String::new(), String::new(), 0).map(drop));
        seen(Provide::found(folders, "plugin", String::new(), 0).map(drop));
        seen(Provide::drop(folders, "plugin", String::new()).map(drop));
        seen(Provide::shipped(folders, "plugin", String::new()).map(drop));
        seen(Provide::keep_found(folders, "plugin", String::new(), String::new()).map(drop));
        seen(Provide::look_found(folders, "plugin", String::new(), String::new()).map(drop));
    }
    project_policy_absent::calls(&none, &seen);
    seen(
        sdk::generated::project_policy::Provide::shell(
            none.project_policy,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(sdk::generated::events::Provide::read(none.events, "plugin", 0, Vec::new()).map(drop));
    seen(sdk::generated::programs::Provide::find(none.programs, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::programs::Provide::elsewhere(none.programs, "plugin", String::new())
            .map(drop),
    );
    seen(
        sdk::generated::programs::Provide::refused(none.programs, "plugin", String::new())
            .map(drop),
    );
    seen(sdk::generated::programs::Provide::pin(none.programs, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::exec::Provide::start(
            none.exec,
            "plugin",
            sdk::generated::exec::Launch {
                kind: sdk::generated::exec::LaunchKind::Pipe,
                program: String::new(),
                args: Vec::new(),
                folder: String::new(),
                env: Vec::new(),
                terminal: false,
                rows: 0,
                cols: 0,
            },
        )
        .map(drop),
    );
    let run = sdk::generated::exec::Run::from_kernel(1);
    seen(sdk::generated::exec::Provide::read(none.exec, "plugin", run, 0).map(drop));
    seen(sdk::generated::exec::Provide::write(none.exec, "plugin", run, Vec::new()).map(drop));
    seen(sdk::generated::exec::Provide::resize(none.exec, "plugin", run, 0, 0).map(drop));
    seen(sdk::generated::exec::Provide::stop(none.exec, "plugin", run).map(drop));
    seen(sdk::generated::fs::Provide::watch_home(none.fs, "plugin", None, 0).map(drop));
    seen(
        sdk::generated::fs::Provide::move_project(none.fs, "plugin", String::new(), String::new())
            .map(drop),
    );
    seen(sdk::generated::fs::Provide::end_home_move(
        none.fs, "plugin", true,
    ));
    seen(
        sdk::generated::fs::Provide::move_home(
            none.fs,
            "plugin",
            sdk::generated::fs::Pick::from_kernel(1),
        )
        .map(drop),
    );
    seen(
        sdk::generated::landing::Provide::diff(
            none.landing,
            "plugin",
            String::new(),
            String::new(),
            String::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::send(
            none.message_rows,
            "plugin",
            sdk::generated::message_rows::NewMessage {
                project: String::new(),
                from: sdk::generated::message_rows::Party {
                    kind: sdk::generated::message_rows::PartyKind::Owner,
                    agent: None,
                },
                to: sdk::generated::message_rows::Party {
                    kind: sdk::generated::message_rows::PartyKind::Owner,
                    agent: None,
                },
                kind: sdk::generated::message_rows::MessageKind::Prompt,
                question_for: None,
                severity: None,
                work: None,
                reply_to: None,
                body: String::new(),
                idempotency_key: None,
            },
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::reply(
            none.message_rows,
            "plugin",
            sdk::generated::message_rows::Party {
                kind: sdk::generated::message_rows::PartyKind::Owner,
                agent: None,
            },
            0,
            String::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::withdraw(none.message_rows, "plugin", 0, 0)
            .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::pending(none.message_rows, "plugin", 0, 0).map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::unread(none.message_rows, "plugin", 0, 0).map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::unseen(none.message_rows, "plugin", 0, 0, 0)
            .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::outbox(none.message_rows, "plugin", 0, 0).map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::mark(
            none.message_rows,
            "plugin",
            0,
            sdk::generated::message_rows::Receipt::Sent,
            0,
        )
        .map(drop),
    );
    seen(sdk::generated::message_rows::Provide::message(none.message_rows, "plugin", 0).map(drop));
    seen(
        sdk::generated::message_rows::Provide::requeue_dead(none.message_rows, "plugin", 0, 0)
            .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::delivered_into(
            none.message_rows,
            "plugin",
            Vec::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::message_rows::Provide::requeue_aborted(
            none.message_rows,
            "plugin",
            0,
            0,
            String::new(),
            0,
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_rows::Provide::accounts(none.model_rows, "plugin", None, 0).map(drop),
    );
    seen(
        sdk::generated::model_rows::Provide::choice(none.model_rows, "plugin", String::new(), None)
            .map(drop),
    );
    seen(sdk::generated::model_rows::Provide::usage(none.model_rows, "plugin", 0, 0).map(drop));
    seen(sdk::generated::model_store::Provide::account(none.model_store, "plugin", 0).map(drop));
    seen(sdk::generated::model_store::Provide::resets(none.model_store, "plugin").map(drop));
    seen(sdk::generated::model_store::Provide::request_reset(
        none.model_store,
        "plugin",
        0,
        String::new(),
    ));
    seen(
        sdk::generated::model_store::Provide::insert(
            none.model_store,
            "plugin",
            sdk::generated::model_store::NewAccount {
                provider: String::new(),
                method: String::new(),
                name: String::new(),
                url: None,
                model: String::new(),
                keyed: false,
                signed_in: false,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::rename(none.model_store, "plugin", 0, String::new())
            .map(drop),
    );
    seen(sdk::generated::model_store::Provide::discard(none.model_store, "plugin", 0).map(drop));
    seen(sdk::generated::model_store::Provide::pools(none.model_store, "plugin").map(drop));
    seen(
        sdk::generated::model_store::Provide::discard_pool(
            none.model_store,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(sdk::generated::model_store::Provide::settings(none.model_store, "plugin").map(drop));
    seen(
        sdk::generated::model_store::Provide::set_setting(
            none.model_store,
            "plugin",
            String::new(),
            None,
        )
        .map(drop),
    );
    seen(sdk::generated::model_store::Provide::plans(none.model_store, "plugin").map(drop));
    seen(
        sdk::generated::model_store::Provide::save_pool(
            none.model_store,
            "plugin",
            sdk::generated::model_store::PoolRow {
                id: String::new(),
                name: String::new(),
                members: Vec::new(),
                projects: Vec::new(),
                strategy: None,
                fallback_allowed: false,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::usage_table(none.model_store, "plugin", 0).map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::project_usage(
            none.model_store,
            "plugin",
            "p".into(),
            0,
        )
        .map(drop),
    );
    seen(sdk::generated::model_store::Provide::limit_reads(none.model_store, "plugin").map(drop));
    seen(sdk::generated::model_store::Provide::ask_limits(
        none.model_store,
        "plugin",
    ));
    seen(
        sdk::generated::model_store::Provide::set_reset(
            none.model_store,
            "plugin",
            0,
            String::new(),
            None,
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::set_plan(
            none.model_store,
            "plugin",
            sdk::generated::model_store::PlanRow {
                account: 0,
                rank: None,
                reserve_percent: 0,
                pin: None,
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::model_store::Provide::probe_local(
            none.model_store,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::net::Provide::request(
            none.net,
            "plugin",
            sdk::generated::net::Request {
                method: sdk::generated::net::Method::Get,
                url: String::new(),
                headers: Vec::new(),
                bearer: None,
                form: Vec::new(),
                secret_form: Vec::new(),
                secret_headers: Vec::new(),
                json: None,
                reply_headers: Vec::new(),
                capture: Vec::new(),
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::process::Provide::install(
            none.process,
            "plugin",
            sdk::generated::process::InstallRecipe {
                installer: sdk::generated::process::Installer::UvRelease,
                name: String::new(),
                verb: None,
                version: None,
                target: None,
                python: None,
                lock: None,
                sha256: None,
                manager: None,
                args: Vec::new(),
                flags: Vec::new(),
            },
        )
        .map(drop),
    );
    seen(
        sdk::generated::project_rows::Provide::page(none.project_rows, "plugin", None, 0).map(drop),
    );
    seen(
        sdk::generated::sandbox::Provide::save_settings(
            none.sandbox,
            "plugin",
            sdk::generated::sandbox::SandboxSettings {
                linux_sockets: sdk::generated::sandbox::LinuxSockets::TcpOnly,
                linux_supervisor: sdk::generated::sandbox::LinuxSupervisor::On,
                linux_strict: sdk::generated::sandbox::LinuxStrict::Off,
            },
            0,
        )
        .map(drop),
    );
    seen(sdk::generated::sandbox::Provide::settings(none.sandbox, "plugin").map(drop));
    seen(
        sdk::generated::secrets::Provide::put_from_owner(none.secrets, "plugin", String::new())
            .map(drop),
    );
    seen(sdk::generated::secrets::Provide::find(none.secrets, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::secrets::Provide::forget(
            none.secrets,
            "plugin",
            sdk::generated::secrets::Secret::from_kernel(1),
        )
        .map(drop),
    );
    seen(sdk::generated::service::Provide::status(none.service, "plugin").map(drop));
    seen(sdk::generated::service::Provide::repair(none.service, "plugin").map(drop));
    seen(sdk::generated::service::Provide::install(none.service, "plugin").map(drop));
    seen(sdk::generated::service::Provide::uninstall(none.service, "plugin").map(drop));
    seen(sdk::generated::settings::Provide::quit(none.settings, "plugin").map(drop));
    seen(
        sdk::generated::settings::Provide::save_quit(
            none.settings,
            "plugin",
            sdk::generated::settings::QuitSettings {
                on_quit: sdk::generated::settings::OnQuit::KeepRunning,
                left_running: sdk::generated::settings::LeftRunning::AfterHours,
                hours: 0,
            },
        )
        .map(drop),
    );
    seen(sdk::generated::storage::Provide::get(none.storage, "plugin", String::new()).map(drop));
    seen(
        sdk::generated::storage::Provide::put(none.storage, "plugin", String::new(), Vec::new())
            .map(drop),
    );
    seen(sdk::generated::storage::Provide::remove(none.storage, "plugin", String::new()).map(drop));
    seen(sdk::generated::storage::Provide::keys(none.storage, "plugin", None).map(drop));
    seen(sdk::generated::update::Provide::settings(none.update, "plugin").map(drop));
    seen(sdk::generated::update::Provide::progress(none.update, "plugin").map(drop));
    seen(sdk::generated::update::Provide::install(
        none.update,
        "plugin",
        String::new(),
    ));
    seen(sdk::generated::update::Provide::restart(
        none.update,
        "plugin",
    ));
    seen(sdk::generated::update::Provide::link_cli(none.update, "plugin").map(drop));
    seen(sdk::generated::update::Provide::check(none.update, "plugin").map(drop));
    seen(
        sdk::generated::update::Provide::set_channel(
            none.update,
            "plugin",
            sdk::generated::update::UpdateChannel::Stable,
        )
        .map(drop),
    );
    seen(
        sdk::generated::workflow_graphs::Provide::load(
            none.workflow_graphs,
            "plugin",
            String::new(),
        )
        .map(drop),
    );
    let profile = sdk::generated::settings::Profile {
        name: String::new(),
        role: String::new(),
        bio: String::new(),
        preferred_stack: Vec::new(),
        detail: sdk::generated::settings::AnswerDetail::Terse,
        initiative: sdk::generated::settings::Initiative::AskFirst,
    };
    seen(sdk::generated::settings::Provide::profile(none.settings, "plugin").map(drop));
    seen(
        sdk::generated::settings::Provide::save_profile(none.settings, "plugin", profile).map(drop),
    );
    seen(sdk::generated::settings::Provide::guide(none.settings, "plugin").map(drop));
    seen(sdk::generated::settings::Provide::hide_guide(none.settings, "plugin", true).map(drop));
    seen(sdk::generated::settings::Provide::plugins(none.settings, "plugin", None).map(drop));
    seen(
        sdk::generated::settings::Provide::switch_plugin(
            none.settings,
            "plugin",
            String::new(),
            true,
            false,
        )
        .map(drop),
    );
    seen(
        sdk::generated::settings::Provide::save_when_off(
            none.settings,
            "plugin",
            sdk::generated::settings::TurnOff::RefuseCalls,
        )
        .map(drop),
    );
    seen(sdk::generated::settings::Provide::plugin_review(none.settings, "plugin").map(drop));
    seen(
        sdk::generated::settings::Provide::trust_plugin(
            none.settings,
            "plugin",
            String::new(),
            String::new(),
        )
        .map(drop),
    );
    seen(
        sdk::generated::settings::Provide::remove_plugin(none.settings, "plugin", String::new())
            .map(drop),
    );
    seen(sdk::generated::settings::Provide::lock_advanced(none.settings, "plugin").map(drop));
    seen(
        sdk::generated::settings::Provide::unlock_essential(none.settings, "plugin", true)
            .map(drop),
    );
    seen(sdk::generated::update::Provide::restart_engine(
        none.update,
        "plugin",
    ));
    let kernel = sdk::generated::CAPABILITIES
        .iter()
        .filter(|capability| capability.tier == Tier::Kernel)
        .count();
    assert_eq!(calls.get(), kernel);
    assert_eq!(kernel, 168);
}
