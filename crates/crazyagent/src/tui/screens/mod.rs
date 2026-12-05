pub mod add_folder;
pub mod add_project;
pub mod app_setup;
pub(in crate::tui) mod changes;
pub mod clone_repo;
pub(in crate::tui) mod console;
pub(in crate::tui) mod demo;
pub(in crate::tui) mod first_run_accounts;
pub(in crate::tui) mod harness_setup;
pub mod home;
pub mod home_folder;
pub(in crate::tui) mod intake;
pub(in crate::tui) mod intake_job;
pub(in crate::tui) mod new_project;
mod new_project_input;
pub(in crate::tui) mod new_project_page;
pub(in crate::tui) mod new_project_publish;
pub(in crate::tui) mod new_project_view;
pub mod onboarding;
pub(in crate::tui) mod planning_line;
pub(in crate::tui) mod process;
pub mod profile_form;
pub(in crate::tui) mod project;
pub(in crate::tui) mod project_access;
pub(in crate::tui) mod project_activity;
pub(in crate::tui) mod project_github;
pub(in crate::tui) use crazyagent_tui::markdown as project_markdown;
pub(in crate::tui) mod project_master;
pub(in crate::tui) mod project_page;
pub(in crate::tui) mod project_plugins;
pub(in crate::tui) mod project_publish;
pub(in crate::tui) mod project_team;
pub(in crate::tui) mod project_time;
pub(in crate::tui) mod project_view;
pub(in crate::tui) mod questions;
pub(in crate::tui) mod recovery_banner;
pub mod restore_recovery;
pub(in crate::tui) mod sessions;
pub mod settings;
pub mod settings_accounts;
pub mod settings_add_account;
pub(in crate::tui) mod settings_github;
pub mod settings_harnesses;
pub mod settings_memory;
pub mod settings_plugins;
pub mod startup;
pub mod team;
pub(in crate::tui) mod team_messages;
pub(in crate::tui) mod team_settings;
pub(in crate::tui) mod usage;
pub mod welcome;

#[cfg(test)]
mod computer_words_tests;
#[cfg(all(test, unix))]
mod github_rules_tests;
#[cfg(all(test, unix))]
mod intake_tests;
#[cfg(all(test, unix))]
mod new_project_frames;
#[cfg(all(test, unix))]
mod new_project_publish_tests;
#[cfg(all(test, unix))]
mod new_project_tests;
#[cfg(all(test, unix))]
mod planning_line_tests;
#[cfg(all(test, unix))]
mod project_access_tests;
#[cfg(all(test, unix))]
mod project_frames;
#[cfg(all(test, unix))]
mod project_page_tests;
#[cfg(all(test, unix))]
mod project_publish_tests;
#[cfg(all(test, unix))]
mod project_tests;
#[cfg(all(test, unix))]
mod questions_tests;

use super::ctx::Ctx;
use super::frame::{Hint, Modal};
use super::keys::Key;
use super::seam::Arrival;
use crate::protocol::{CredentialRef, ProjectId, RequestId};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;

/// A Settings section, in tab order.
/// Input: none. Output: one section; `SettingsSection::ALL` gives the order, and Restore 2.4
/// follows it only for an engine with a 2.4 backup or a restore record (L5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    Accounts,
    Pools,
    Harnesses,
    Plugins,
    Process,
    Memory,
    Profile,
    Restore,
}

impl SettingsSection {
    /// Every section in tab order.
    pub const ALL: [SettingsSection; 7] = [
        Self::Accounts,
        Self::Pools,
        Self::Harnesses,
        Self::Plugins,
        Self::Process,
        Self::Memory,
        Self::Profile,
    ];

    /// The plain label.
    /// Input: none. Output: "Accounts", "Plugins and skills" and so on.
    pub fn label(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Pools => "Pools",
            Self::Harnesses => "Harnesses",
            Self::Plugins => "Plugins and skills",
            Self::Process => "Process",
            Self::Memory => "Memory",
            Self::Profile => "Profile",
            Self::Restore => "Restore 2.4",
        }
    }

    /// The neighbouring section among the shown ones, wrapping at both ends.
    /// Inputs: direction and the shown sections, this one among them. Output: the next or
    /// previous section.
    pub fn step(self, forward: bool, shown: &[Self]) -> Self {
        let index = shown
            .iter()
            .position(|section| *section == self)
            .expect("the section is shown");
        let count = shown.len();
        assert!(count <= Self::ALL.len() + 1);
        shown[if forward {
            (index + 1) % count
        } else {
            (index + count - 1) % count
        }]
    }
}

/// A Project tab, in tab order.
/// Input: none. Output: one tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectTab {
    Overview,
    Conversation,
    Agents,
    Changes,
    Questions,
    Context,
    Settings,
}

impl ProjectTab {
    /// Every tab in order.
    pub const ALL: [ProjectTab; 7] = [
        Self::Overview,
        Self::Conversation,
        Self::Agents,
        Self::Changes,
        Self::Questions,
        Self::Context,
        Self::Settings,
    ];

    /// The plain label.
    /// Input: none. Output: "Overview", "Conversation" and so on.
    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Conversation => "Conversation",
            Self::Agents => "Agents",
            Self::Changes => "Changes",
            Self::Questions => "Questions",
            Self::Context => "Context",
            Self::Settings => "Settings",
        }
    }
}

/// The sentence Quit shows when a New project draft would be lost, whether the
/// wizard is open or its draft was kept after leaving it.
pub const DRAFT_LOSS: &str = "Your new project draft will be lost.";

/// What a screen sentence calls the computer CrazyAgent runs on: "this Mac" on macOS, "this
/// computer" on Linux and Windows, from the same words every joined sentence uses.
const THIS_COMPUTER: &str = on_this_computer!("", "");

/// A place the owner can go to; the registry builds its screen.
/// Input: from Go to, Home and Settings. Output: `open` returns its screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Home,
    Welcome,
    Settings(SettingsSection),
    AddAccount,
    NewPool,
    NewPoolFrom(Vec<CredentialRef>),
    EditPool(CredentialRef),
    NewProject,
    Project {
        id: ProjectId,
        name: String,
        tab: ProjectTab,
    },
    Setup {
        first_run: bool,
    },
    Team {
        id: ProjectId,
        name: String,
    },
    TeamSettings {
        id: ProjectId,
        name: String,
    },
    Master {
        id: ProjectId,
        name: String,
    },
    ProjectProcess {
        id: ProjectId,
        name: String,
    },
    ProjectMemory {
        id: ProjectId,
        name: String,
    },
    HomeFolder {
        first_run: bool,
    },
    HarnessSetup,
    FirstRunAccounts,
    AddProject,
    AddFolder,
    AnswerAdd {
        job: RequestId,
    },
    /// A project's Settings with its remove ask open on Delete everything, as Finish delete or
    /// Try again opens it for a delete job; the exact name is typed again (DEC-177 add.1).
    DeleteAsk {
        id: ProjectId,
        name: String,
    },
    CloneRepo,
    Usage,
    Demo,
    Onboarding {
        path: String,
        name: String,
        project: Option<ProjectId>,
    },
    GitHubDefaults,
    AppPlugins,
    ProjectGitHub {
        id: ProjectId,
        name: String,
    },
}

/// What the shell does after a screen handled a key or an arrival.
/// Input: returned by screens. Output: the shell changes the stack, or applies
/// its default for an ignored key (Esc goes back).
pub enum Flow {
    Handled,
    Ignored,
    Open(Place),
    Replace(Box<dyn Screen>),
    Back,
    Go(Place),
}

impl std::fmt::Debug for Flow {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Handled => formatter.write_str("Handled"),
            Self::Ignored => formatter.write_str("Ignored"),
            Self::Open(place) => write!(formatter, "Open({place:?})"),
            Self::Replace(screen) => write!(formatter, "Replace({:?})", screen.crumbs()),
            Self::Back => formatter.write_str("Back"),
            Self::Go(place) => write!(formatter, "Go({place:?})"),
        }
    }
}

/// One screen of the TUI. The shell draws the frame around it, routes keys and
/// engine arrivals to it, and keeps a stack of screens.
/// Input: keys after the global keys, arrivals from the engine. Output: body
/// drawing, header crumbs and status, help-line hints, an optional modal.
///
/// The rebuilt shell is the default; `CRAZYAGENT_TUI=classic` keeps the
/// tabbed shell. The design is
/// `docs/design/tui/DESIGN.md` and `tui/frames/` holds its text renders.
///
/// Adding a screen:
/// 1. Implement this trait. Add a `Place` when Go to or another screen opens
///    it, and build it in `open`.
/// 2. Move with `Flow`: `Open(place)` pushes, `Replace(screen)` swaps the top,
///    `Back` pops, `Go(place)` leaves for Home with the place on top. An `Esc`
///    returned as `Ignored` goes back.
/// 3. Ask for engine data with `ctx.request(Request::..)` in `shown`. Shared
///    data lands in `ctx.store`; every open screen sees each `Arrival`.
/// 4. Add key tests next to the screen and a render test against a design
///    frame in `render_tests.rs`.
///
/// Shared parts: colors only from `theme`, symbols only from `glyphs`;
/// `widgets::TextField` (plain, multiline, secret with wipe and
/// `take_secret`), `buttons`, `radio`, `checkbox`, `menu_item`;
/// `frame::Modal`, `frame::tab_strip`, `settings::draw_page`;
/// `text::list_row`, `text::cells`, `text::with_bar` and `text::thumb` for
/// long lists. A status is a glyph and a word. Never show invented data:
/// missing engine support shows "Not ready yet".
pub trait Screen {
    /// Breadcrumbs after "CrazyAgent", such as ["Settings", "Accounts"].
    fn crumbs(&self) -> Vec<String>;

    /// The status at the right of the header; empty by default.
    fn status(&self, _ctx: &Ctx) -> Line<'static> {
        Line::default()
    }

    /// Keys for the help line, in priority order.
    fn hints(&self, ctx: &Ctx) -> Vec<Hint>;

    /// True when the help line wraps to more rows instead of dropping hints, as every
    /// settings screen's does, so each key stays in view from 80 columns up.
    fn wraps_hints(&self) -> bool {
        false
    }

    /// Keys for "This screen" in the Keys overlay; the help line by default.
    fn keys(&self, ctx: &Ctx) -> Vec<Hint> {
        self.hints(ctx)
    }

    /// True while a text field has focus, so letters type instead of acting.
    fn typing(&self) -> bool {
        false
    }

    /// True while an agent terminal has focus: every key, Ctrl-C and Esc
    /// included, goes to the screen and the shell's own keys wait.
    fn raw(&self) -> bool {
        false
    }

    /// Handles one key the shell did not take as a global key.
    fn key(&mut self, key: &Key, ctx: &mut Ctx) -> Flow;

    /// Moves to the previous or next tab, section or step (Shift-←→).
    fn step(&mut self, _forward: bool, _ctx: &mut Ctx) -> Flow {
        Flow::Ignored
    }

    /// Reacts to engine data; every open screen sees every arrival.
    fn arrive(&mut self, _arrival: &Arrival, _ctx: &mut Ctx) -> Flow {
        Flow::Handled
    }

    /// Called when the screen comes to the top of the stack, to refresh data.
    fn shown(&mut self, _ctx: &mut Ctx) {}

    /// Called when the window size changed while the screen is on top.
    fn resized(&mut self, _ctx: &mut Ctx) {}

    /// Draws the body and returns the cursor position for a focused field.
    fn draw(&mut self, frame: &mut Frame, area: Rect, ctx: &Ctx) -> Option<Position>;

    /// A modal the screen shows over itself, with its help-line keys.
    fn modal(&self, _ctx: &Ctx) -> Option<(Modal, Vec<Hint>)> {
        None
    }

    /// True while a spinner shows, so the shell ticks every 100 ms.
    fn busy(&self, _ctx: &Ctx) -> bool {
        false
    }

    /// True while the screen follows engine work that can move with no engine.db commit, such
    /// as a sign-in, an install or a creation, so the shell reads again every few seconds and
    /// not only on a watch delivery. Input: the context. Output: whether it follows.
    fn follows(&self, ctx: &Ctx) -> bool {
        self.busy(ctx)
    }

    /// True while leaving would lose typed work, so Quit asks first.
    fn draft(&self) -> bool {
        false
    }

    /// The sentence Quit shows for this screen's unsaved work.
    /// Input: none. Output: a plain sentence; read only while `draft` is true.
    fn loss(&self) -> &'static str {
        DRAFT_LOSS
    }

    /// The place this screen stands for, used by Go to to avoid duplicates.
    fn place(&self) -> Option<Place> {
        None
    }

    /// The project this screen belongs to, so the header can tell that project's waiting
    /// change sets from the rest. Input: none. Output: the project of `place`, or None
    /// outside a project.
    fn project(&self) -> Option<ProjectId> {
        match self.place()? {
            Place::Project { id, .. }
            | Place::Team { id, .. }
            | Place::TeamSettings { id, .. }
            | Place::Master { id, .. }
            | Place::ProjectProcess { id, .. }
            | Place::ProjectMemory { id, .. }
            | Place::DeleteAsk { id, .. }
            | Place::ProjectGitHub { id, .. } => Some(id),
            Place::Onboarding { project, .. } => project,
            Place::Home
            | Place::Welcome
            | Place::Settings(_)
            | Place::AddAccount
            | Place::NewPool
            | Place::NewPoolFrom(_)
            | Place::EditPool(_)
            | Place::NewProject
            | Place::Setup { .. }
            | Place::HomeFolder { .. }
            | Place::HarnessSetup
            | Place::FirstRunAccounts
            | Place::AddProject
            | Place::AddFolder
            | Place::AnswerAdd { .. }
            | Place::CloneRepo
            | Place::Usage
            | Place::Demo
            | Place::GitHubDefaults
            | Place::AppPlugins => None,
        }
    }
}

/// Builds the screen for a place.
/// Inputs: the place and the context. Output: a fresh screen; places whose
/// screens are not built yet return the "Not ready yet" screen.
pub fn open(place: &Place, ctx: &mut Ctx) -> Box<dyn Screen> {
    let screen: Box<dyn Screen> = match place {
        Place::Home => Box::new(home::Home::new()),
        Place::Welcome => Box::new(welcome::Welcome::new(ctx)),
        Place::Settings(section) => settings::open(*section, ctx),
        Place::AddAccount => settings::open_add_account(ctx),
        Place::NewPool => Box::new(settings::pool_editor::PoolEditor::new(None, ctx)),
        Place::NewPoolFrom(ids) => {
            Box::new(settings::pool_editor::PoolEditor::with_members(ids, ctx))
        }
        Place::EditPool(id) => Box::new(settings::pool_editor::PoolEditor::new(Some(id), ctx)),
        Place::NewProject => Box::new(new_project_page::NewProjectPage::new(ctx)),
        Place::Setup { first_run } => Box::new(app_setup::AppSetup::new(*first_run)),
        Place::Team { id, name } => Box::new(team::Team::new(id.clone(), name.clone())),
        Place::TeamSettings { id, name } => {
            Box::new(team_settings::TeamSettings::new(id.clone(), name.clone()))
        }
        Place::Master { id, name } => Box::new(team::Team::master(id.clone(), name.clone())),
        Place::ProjectProcess { id, name } => {
            Box::new(process::ProcessPage::new(process::Scope::Project {
                id: id.clone(),
                name: name.clone(),
            }))
        }
        Place::ProjectMemory { id, name } => Box::new(settings_memory::Memory::for_project(
            id.clone(),
            name.clone(),
        )),
        Place::HomeFolder { first_run } => Box::new(home_folder::HomeFolder::new(*first_run, ctx)),
        Place::HarnessSetup => Box::new(harness_setup::HarnessSetup::new()),
        Place::FirstRunAccounts => Box::new(first_run_accounts::FirstRunAccounts::new()),
        Place::AddProject => Box::new(add_project::AddProject::new()),
        Place::AddFolder => Box::new(add_folder::AddFolder::new(ctx)),
        Place::AnswerAdd { job } => Box::new(add_folder::AddFolder::answering(ctx, job)),
        Place::CloneRepo => Box::new(clone_repo::CloneRepo::new()),
        Place::Usage => Box::new(usage::UsagePage::new()),
        Place::Demo => Box::new(demo::DemoPage::new()),
        Place::Onboarding {
            path,
            name,
            project,
        } => Box::new(onboarding::OnboardingPage::new(
            path.clone(),
            name.clone(),
            project.clone(),
        )),
        Place::Project { id, name, tab } => Box::new(project_page::ProjectPage::new(
            id.clone(),
            name.clone(),
            *tab,
            ctx,
        )),
        Place::DeleteAsk { id, name } => Box::new(project_page::ProjectPage::deleting(
            id.clone(),
            name.clone(),
            ctx,
        )),
        Place::GitHubDefaults => Box::new(settings_github::GitHubDefaults::new()),
        Place::AppPlugins => Box::new(settings::app_plugins::AppPluginsPage::new()),
        Place::ProjectGitHub { id, name } => {
            Box::new(project_github::ProjectGitHub::new(id.clone(), name.clone()))
        }
    };
    screen
}

/// The text render a frame test compares against, for screens whose words name the computer:
/// on macOS the frame's `<name>.macos.txt` twin when there is one, else `<name>.txt`. Input:
/// the frame name. Output: the file's path.
#[cfg(test)]
pub(in crate::tui) fn frame_path(name: &str) -> String {
    let base = format!("{}/src/tui/frames/{name}", env!("CARGO_MANIFEST_DIR"));
    let twin = format!("{base}.macos.txt");
    if cfg!(target_os = "macos") && std::path::Path::new(&twin).is_file() {
        twin
    } else {
        format!("{base}.txt")
    }
}

/// Reads one desktop string literal as the desktop shows it: the text between one matching
/// pair of double quotes or backticks, with `${thisComputer()}` filled in with this
/// computer's word. Input: the literal with its quotes. Output: the shown text, or None when
/// it is not one quoted literal.
#[cfg(test)]
pub(in crate::tui) fn desktop_literal(text: &str) -> Option<String> {
    let quoted = |mark| text.strip_prefix(mark)?.strip_suffix(mark);
    match (quoted('"'), quoted('`')) {
        (Some(plain), _) => Some(plain.to_owned()),
        (None, Some(template)) => Some(template.replace("${thisComputer()}", THIS_COMPUTER)),
        (None, None) => None,
    }
}

/// Reads the text a desktop source file shows for one key of an object literal, from its
/// `key: literal,` line ([`desktop_literal`]). Inputs: the file's text and the key.
/// Output: the shown text, or None when no line holds the key with one quoted literal.
#[cfg(test)]
pub(in crate::tui) fn desktop_entry(source: &str, key: &str) -> Option<String> {
    let entry = format!("{key}: ");
    let text = source
        .lines()
        .find_map(|line| line.trim().strip_prefix(entry.as_str()))?;
    desktop_literal(text.strip_suffix(',')?)
}
