use std::cell::{Cell, RefCell};

use bus_gateway::{AllOn, Gateway, Grants, Refusals};
use sdk::net;
use sdk::secrets::{self, Secret};
use sdk::settings::{self, LeftRunning, NotifySettings, OnQuit, Provide, QuitSettings};
use sdk::{Capability, Refusal, TEXT_BYTES_MAX, Tier};

use super::*;

/// The settings provider fake: counts calls, keeps the last caller and settings, answers
/// as told.
struct CountingProvider {
    calls: Cell<u32>,
    caller: Cell<Option<&'static str>>,
    last: Cell<Option<QuitSettings>>,
    answer: Result<(), Refusal>,
}

impl CountingProvider {
    /// A provider that answers every call with one result. Input: the result.
    /// Output: the provider, no call seen.
    fn answering(answer: Result<(), Refusal>) -> Self {
        Self {
            calls: Cell::new(0),
            caller: Cell::new(None),
            last: Cell::new(None),
            answer,
        }
    }
}

/// What a verb no row serves answers. Output: the absent refusal.
fn later<T>() -> Result<T, Refusal> {
    Err(Refusal::Failed {
        code: "cap_provider_absent".to_owned(),
    })
}

impl Provide for CountingProvider {
    fn quit(&self, _: &'static str) -> Result<QuitSettings, Refusal> {
        Err(Refusal::Failed {
            code: "cap_provider_absent".to_owned(),
        })
    }

    fn save_quit(&self, caller: &'static str, settings: QuitSettings) -> Result<(), Refusal> {
        self.calls.set(self.calls.get() + 1);
        self.caller.set(Some(caller));
        self.last.set(Some(settings));
        self.answer.clone()
    }

    fn save_notify(&self, _: &'static str, _: NotifySettings) -> Result<(), Refusal> {
        self.answer.clone()
    }

    fn notify(&self, _: &'static str) -> Result<NotifySettings, Refusal> {
        Err(Refusal::Failed {
            code: "cap_provider_absent".to_owned(),
        })
    }

    fn profile(&self, _: &'static str) -> Result<sdk::generated::settings::Profile, Refusal> {
        later()
    }

    fn save_profile(
        &self,
        _: &'static str,
        _: sdk::generated::settings::Profile,
    ) -> Result<(), Refusal> {
        later()
    }

    fn guide(&self, _: &'static str) -> Result<sdk::generated::settings::Guide, Refusal> {
        later()
    }

    fn hide_guide(&self, _: &'static str, _: bool) -> Result<(), Refusal> {
        later()
    }

    fn plugins(
        &self,
        _: &'static str,
        _: Option<std::string::String>,
    ) -> Result<sdk::generated::settings::PluginPage, Refusal> {
        later()
    }

    fn switch_plugin(
        &self,
        _: &'static str,
        _: std::string::String,
        _: bool,
        _: bool,
    ) -> Result<(), Refusal> {
        later()
    }

    fn save_when_off(
        &self,
        _: &'static str,
        _: sdk::generated::settings::TurnOff,
    ) -> Result<(), Refusal> {
        later()
    }

    fn plugin_review(
        &self,
        _: &'static str,
    ) -> Result<Option<sdk::generated::settings::Review>, Refusal> {
        later()
    }

    fn trust_plugin(
        &self,
        _: &'static str,
        _: std::string::String,
        _: std::string::String,
    ) -> Result<(), Refusal> {
        later()
    }

    fn remove_plugin(&self, _: &'static str, _: std::string::String) -> Result<(), Refusal> {
        later()
    }

    fn lock_advanced(&self, _: &'static str) -> Result<(), Refusal> {
        later()
    }

    fn unlock_essential(&self, _: &'static str, _: bool) -> Result<(), Refusal> {
        later()
    }
}

/// The refusal sink fake: keeps every report in order.
#[derive(Default)]
struct RecordingRefusals {
    seen: RefCell<Vec<(&'static str, &'static str, Refusal)>>,
}

impl Refusals for RecordingRefusals {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal) {
        self.seen
            .borrow_mut()
            .push((plugin, capability.name, refusal.clone()));
    }
}

mod unused;

pub(crate) use unused::NoMessageRows;
use unused::*;

/// The settings every row saves.
fn quit() -> QuitSettings {
    QuitSettings {
        on_quit: OnQuit::Stop,
        left_running: LeftRunning::Never,
        hours: 12,
    }
}

/// The grant table of the rows: `agent-quit` (t2, settings.write), `reader` (t2, no
/// write), `low` (t1, test.use), `keeper` (t1, every secrets grant) and `finder` (t1,
/// secrets.find only).
fn grants() -> Grants {
    Grants::new(&[
        ("agent-quit", Tier::T2, &["settings.write"]),
        ("reader", Tier::T2, &["settings.read"]),
        ("low", Tier::T1, &["test.use"]),
        (
            "keeper",
            Tier::T1,
            &["secrets.put", "secrets.find", "secrets.forget"],
        ),
        ("finder", Tier::T1, &["secrets.find"]),
        ("fetcher", Tier::T1, &["net.request"]),
    ])
    .expect("the table builds")
}

/// The refusal of an input over its bound.
fn input_too_large() -> Refusal {
    Refusal::Rejected {
        code: "cap_input_too_large".to_owned(),
    }
}

/// The three secrets calls of one bound plugin, in order. Inputs: the gateway, the
/// providers and the plugin. Output: each call's result, as a refusal or `()`.
fn secrets_calls(
    gateway: &Gateway<'_>,
    providers: &Providers<'_>,
    plugin: &'static str,
) -> [Result<(), Refusal>; 3] {
    let host = Bound::new(gateway.bind(plugin), providers);
    [
        secrets::put_from_owner(&host, "token".to_owned()).map(drop),
        secrets::find(&host, "token".to_owned()).map(drop),
        secrets::forget(&host, Secret::from_kernel(7)),
    ]
}

/// The refusal of a plugin missing one secrets grant. Input: the capability's short
/// name. Output: the refusal.
fn secrets_not_granted(name: &'static str) -> Refusal {
    let (capability, needs) = match name {
        "put_from_owner" => ("secrets.put_from_owner", "secrets.put"),
        "find" => ("secrets.find", "secrets.find"),
        _ => ("secrets.forget", "secrets.forget"),
    };
    Refusal::NotGranted { capability, needs }
}

mod agents_absent;
mod each_absent;
mod project_policy_absent;
mod wire_call;

#[test]
fn a_granted_call_reaches_the_provider_once() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("agent-quit"), &providers), quit()),
        Ok(())
    );
    assert_eq!(provider.calls.get(), 1);
    assert_eq!(provider.last.get(), Some(quit()));
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn an_ungranted_call_is_refused_logged_once_and_never_reaches_the_provider() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let refusal = Refusal::NotGranted {
        capability: "settings.save_quit",
        needs: "settings.write",
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("reader"), &providers), quit()),
        Err(refusal.clone())
    );
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(
        *refusals.seen.borrow(),
        vec![("reader", "settings.save_quit", refusal)]
    );
}

#[test]
fn an_unknown_plugin_is_refused() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let refusal = Refusal::NotGranted {
        capability: "settings.save_quit",
        needs: "settings.write",
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("stranger"), &providers), quit()),
        Err(refusal.clone())
    );
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(
        *refusals.seen.borrow(),
        vec![("stranger", "settings.save_quit", refusal)]
    );
}

#[test]
fn the_provider_rejection_comes_back_unchanged() {
    let rejection = Refusal::Rejected {
        code: "quit_settings_invalid".to_owned(),
    };
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Err(rejection.clone())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("agent-quit"), &providers), quit()),
        Err(rejection)
    );
    assert_eq!(provider.calls.get(), 1);
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn the_settings_provider_gets_the_bound_plugin_as_caller() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        settings::save_quit(&Bound::new(gateway.bind("agent-quit"), &providers), quit()),
        Ok(())
    );
    assert_eq!(provider.caller.get(), Some("agent-quit"));
}

#[test]
fn an_ungranted_secrets_call_never_reaches_the_provider() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        secrets_calls(&gateway, &providers, "low"),
        [
            Err(secrets_not_granted("put_from_owner")),
            Err(secrets_not_granted("find")),
            Err(secrets_not_granted("forget")),
        ]
    );
    assert!(secrets.callers.borrow().is_empty());
    assert_eq!(refusals.seen.borrow().len(), 3);
}

#[test]
fn each_secrets_call_needs_its_own_grant() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        secrets_calls(&gateway, &providers, "finder"),
        [
            Err(secrets_not_granted("put_from_owner")),
            Ok(()),
            Err(secrets_not_granted("forget")),
        ]
    );
    assert_eq!(*secrets.callers.borrow(), vec![("find", "finder")]);
    assert_eq!(refusals.seen.borrow().len(), 2);
}

#[test]
fn the_caller_passed_to_the_secrets_provider_is_the_bound_plugin() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    assert_eq!(
        secrets_calls(&gateway, &providers, "keeper"),
        [Ok(()), Ok(()), Ok(())]
    );
    assert_eq!(
        *secrets.callers.borrow(),
        vec![
            ("put_from_owner", "keeper"),
            ("find", "keeper"),
            ("forget", "keeper"),
        ]
    );
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn a_secrets_input_over_its_bound_never_reaches_the_provider() {
    let (grants, provider, secrets, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        CountingSecrets::default(),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &secrets,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let host = Bound::new(gateway.bind("keeper"), &providers);
    let over = "n".repeat(TEXT_BYTES_MAX + 1);
    assert_eq!(
        secrets::put_from_owner(&host, over.clone()).map(drop),
        Err(input_too_large())
    );
    assert_eq!(secrets::find(&host, over).map(drop), Err(input_too_large()));
    assert!(secrets.callers.borrow().is_empty());
    let at = "n".repeat(TEXT_BYTES_MAX);
    assert!(secrets::find(&host, at).is_ok());
    assert_eq!(*secrets.callers.borrow(), vec![("find", "keeper")]);
    assert!(refusals.seen.borrow().is_empty());
}

/// The net provider the rows that never reach it pass: any call panics.
struct UnusedNet;

/// The one `UnusedNet` the rows pass.
const UNUSED_NET: UnusedNet = UnusedNet;

/// The service provider of rows that never reach it.
struct UnusedService;

/// The one `UnusedService` the rows pass.
const UNUSED_SERVICE: UnusedService = UnusedService;

impl sdk::generated::service::Provide for UnusedService {
    fn status(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::service::ServiceState, Refusal> {
        panic!("the service provider was reached by {caller}");
    }

    fn repair(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the service provider was reached by {caller}");
    }

    fn install(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the service provider was reached by {caller}");
    }

    fn uninstall(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the service provider was reached by {caller}");
    }
}

/// The update provider of rows that never reach it.
struct UnusedUpdate;

/// The one `UnusedUpdate` the rows pass.
const UNUSED_UPDATE: UnusedUpdate = UnusedUpdate;

impl sdk::generated::update::Provide for UnusedUpdate {
    fn settings(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::update::UpdateSettings, Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn check(
        &self,
        caller: &'static str,
    ) -> Result<Option<sdk::generated::update::AvailableUpdate>, Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn set_channel(
        &self,
        caller: &'static str,
        _: sdk::generated::update::UpdateChannel,
    ) -> Result<(), Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn progress(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::update::UpdateProgress, Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn install(&self, caller: &'static str, _: String) -> Result<(), Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn restart(&self, caller: &'static str) -> Result<(), Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn link_cli(&self, caller: &'static str) -> Result<String, Refusal> {
        panic!("the update provider was reached by {caller}");
    }

    fn restart_engine(&self, _: &'static str) -> Result<(), Refusal> {
        unreachable!("no row reaches this verb")
    }
}

impl net::Provide for UnusedNet {
    fn request(&self, _: &'static str, _: net::Request) -> Result<net::Reply, Refusal> {
        panic!("this row never reaches the net provider")
    }
}

/// The net provider fake: records each caller and answers an empty 200 reply.
#[derive(Default)]
struct CountingNet {
    callers: RefCell<Vec<&'static str>>,
}

impl net::Provide for CountingNet {
    fn request(&self, caller: &'static str, _: net::Request) -> Result<net::Reply, Refusal> {
        self.callers.borrow_mut().push(caller);
        Ok(net::Reply {
            status: 200,
            body: Vec::new(),
            headers: Vec::new(),
            captured: Vec::new(),
        })
    }
}

/// A GET request of one URL. Input: the URL. Output: the request.
fn net_get(url: String) -> net::Request {
    net::Request {
        method: net::Method::Get,
        url,
        headers: Vec::new(),
        bearer: None,
        form: Vec::new(),
        secret_form: Vec::new(),
        secret_headers: Vec::new(),
        json: None,
        reply_headers: Vec::new(),
        capture: Vec::new(),
    }
}

#[test]
fn an_ungranted_net_request_never_reaches_egress_allows() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let fetch = CountingNet::default();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &fetch,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    for plugin in ["keeper", "low", "agent-quit", "unknown"] {
        let refused = net::request(
            &Bound::new(gateway.bind(plugin), &providers),
            net_get("https://api.github.com/user".to_owned()),
        );
        assert!(
            matches!(refused, Err(Refusal::NotGranted { .. })),
            "{plugin}"
        );
    }
    assert!(fetch.callers.borrow().is_empty());
    let reply = net::request(
        &Bound::new(gateway.bind("fetcher"), &providers),
        net_get("https://api.github.com/user".to_owned()),
    )
    .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(*fetch.callers.borrow(), vec!["fetcher"]);
}

#[test]
fn net_inputs_over_their_bounds_are_refused() {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let fetch = CountingNet::default();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        net: &fetch,
        process: &UNUSED_PROCESS,
        programs: &crate::generated::Unprovided,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        project_policy: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    };
    let host = Bound::new(gateway.bind("fetcher"), &providers);
    let long = format!("https://api.github.com/{}", "a".repeat(TEXT_BYTES_MAX));
    assert!(matches!(
        net::request(&host, net_get(long)),
        Err(Refusal::Rejected { .. })
    ));
    let mut headers = net_get("https://api.github.com/user".to_owned());
    headers.headers = vec![
        net::Field {
            name: "a".to_owned(),
            value: "b".to_owned(),
        };
        sdk::LIST_ITEMS_MAX + 1
    ];
    assert!(matches!(
        net::request(&host, headers),
        Err(Refusal::Rejected { .. })
    ));
    let mut json = net_get("https://api.github.com/user".to_owned());
    json.json = Some(vec![b'a'; sdk::BYTES_MAX + 1]);
    assert!(matches!(
        net::request(&host, json),
        Err(Refusal::Rejected { .. })
    ));
    assert!(fetch.callers.borrow().is_empty());
}

/// The storage provider of rows that never reach it.
struct UnusedStorage;

/// The one `UnusedStorage` the rows pass.
const UNUSED_STORAGE: UnusedStorage = UnusedStorage;

impl sdk::generated::workflow_graphs::Provide for UnusedStorage {
    fn load(
        &self,
        caller: &'static str,
        _: String,
    ) -> Result<Option<sdk::generated::workflow_graphs::LoadedGraph>, Refusal> {
        panic!("the graphs provider was reached by {caller}");
    }
}

impl sdk::generated::storage::Provide for UnusedStorage {
    fn get(&self, caller: &'static str, _: String) -> Result<Option<Vec<u8>>, Refusal> {
        panic!("the storage provider was reached by {caller}");
    }

    fn put(&self, caller: &'static str, _: String, _: Vec<u8>) -> Result<(), Refusal> {
        panic!("the storage provider was reached by {caller}");
    }

    fn remove(&self, caller: &'static str, _: String) -> Result<bool, Refusal> {
        panic!("the storage provider was reached by {caller}");
    }

    fn keys(
        &self,
        caller: &'static str,
        _: Option<String>,
    ) -> Result<sdk::generated::storage::KeyPage, Refusal> {
        panic!("the storage provider was reached by {caller}");
    }
}

/// The events provider of rows that never reach it.
struct UnusedEvents;

/// The one `UnusedEvents` the rows pass.
const UNUSED_EVENTS: UnusedEvents = UnusedEvents;

impl sdk::generated::events::Provide for UnusedEvents {
    fn read(
        &self,
        caller: &'static str,
        _: u64,
        _: Vec<String>,
    ) -> Result<sdk::generated::events::EventPage, Refusal> {
        panic!("the events provider was reached by {caller}");
    }
}

#[test]
fn a_plugin_without_folders_read_is_refused() {
    let grants = Grants::new(&[
        ("blind", Tier::T2, &["folders.write"]),
        ("sighted", Tier::T2, &["folders.read"]),
    ])
    .expect("the table builds");
    let refusals = RecordingRefusals::default();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers::NONE;
    let files = |plugin: &'static str| {
        sdk::generated::folders::files(&Bound::new(gateway.bind(plugin), &providers), "id".into())
            .map(drop)
    };

    assert_eq!(
        files("blind"),
        Err(Refusal::NotGranted {
            capability: "folders.files",
            needs: "folders.read",
        })
    );
    assert_eq!(
        files("sighted"),
        Err(Refusal::Failed {
            code: "cap_provider_absent".to_owned(),
        })
    );
}
