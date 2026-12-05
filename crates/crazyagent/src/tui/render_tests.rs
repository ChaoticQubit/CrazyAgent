use super::clock;
use super::ctx::{Ctx, Link, Load};
use super::frame::Message;
use super::glyphs::{ASCII, Glyphs, UNICODE};
use super::keys::Key;
use super::screens::home::tests::tools;
use super::screens::new_project_page::kept_draft;
use super::screens::{Flow, Place, ProjectTab, Screen, SettingsSection, open};
use super::seam::{Activity, ProjectCard, ResearchCounts};
use super::shell::Shell;
use super::theme::{Appearance, Colors, Depth};
use crate::accounts::{AccountStatus, AccountView, Provider, SignInMethod};
use crate::owner_profile::{AnswerDetail, Initiative, OwnerProfile, WorkingStyle};
use crate::pools::{MemberKind, MemberStatus, PoolMember, PoolSummary};
use crate::project_setup::Platform;
use crate::protocol::{CredentialRef, ProjectId};
use crate::setup::Dependency;
use ratatui::Terminal;
use ratatui::backend::{Backend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Color;

const DAY_MS: i64 = 86_400_000;
/// 2025-10-19 00:00 UTC in epoch milliseconds: the day the old project was created.
const OCT_19_2025_UTC_MS: i64 = 1_760_832_000_000;

/// The old project's creation time: noon of Oct 19 2025 on the local clock the Home card
/// reads, so the card says "Oct 19" on every later date and at any UTC offset.
/// Output: epoch milliseconds.
fn oct_19_local_ms() -> i64 {
    let offset_s = clock::local_offset();
    assert!(offset_s.abs() < DAY_MS / 1000);
    let ms = OCT_19_2025_UTC_MS + DAY_MS / 2 - offset_s * 1000;
    assert_eq!(
        (ms / 1000 + offset_s).div_euclid(86_400),
        OCT_19_2025_UTC_MS / DAY_MS
    );
    ms
}

fn ctx(width: u16, height: u16) -> Ctx {
    let mut ctx = Ctx::new(
        Depth::NoColor,
        Colors::Dark,
        Appearance::Dark,
        &UNICODE,
        "/Users/mira/.crazyagent/engine.sock".into(),
    );
    ctx.home = Some("/Users/mira".into());
    ctx.width = width;
    ctx.height = height;
    ctx.tick = 4;
    ctx.store.learning = Load::NotReady;
    ctx
}

pub(in crate::tui) fn ready(width: u16, height: u16) -> Ctx {
    let mut ctx = ctx(width, height);
    ctx.link = Link::Ready;
    ctx.store.setup = Load::Ready(tools(&[]));
    ctx
}

pub(in crate::tui) fn render(shell: &mut Shell, width: u16, height: u16) -> Vec<String> {
    draw_rows(width, height, |frame| shell.draw(frame))
}

/// Paints one frame on a test terminal and reads it back as text rows, the cursor cell shown
/// as a block. Inputs: the size and the painter. Output: one string per row.
pub(in crate::tui) fn draw_rows(
    width: u16,
    height: u16,
    paint: impl FnOnce(&mut ratatui::Frame),
) -> Vec<String> {
    let away = Position::new(u16::MAX, u16::MAX);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.backend_mut().set_cursor_position(away).unwrap();
    terminal.draw(paint).unwrap();
    let cursor = terminal.backend_mut().get_cursor_position().ok();
    let shown = cursor != Some(away);
    let buffer = terminal.backend().buffer().clone();
    let mut rows = Vec::new();
    for y in 0..height {
        let mut line = String::new();
        let mut skip = 0;
        for x in 0..width {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let symbol = buffer[(x, y)].symbol();
            if shown && cursor == Some(Position::new(x, y)) {
                line.push('█');
            } else {
                line.push_str(symbol);
            }
            skip = super::text::width(symbol).saturating_sub(1);
        }
        rows.push(line);
    }
    rows
}

fn fixture(name: &str, swaps: &[(&str, &str)]) -> Vec<String> {
    let path = super::screens::frame_path(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing fixture {path}"));
    text.lines()
        .map(|row| {
            let mut row = row.to_owned();
            for (from, to) in swaps {
                let from_width = super::text::width(from);
                let to_width = super::text::width(to);
                if row.contains(from) && to_width <= from_width {
                    row = row.replacen(
                        from,
                        &format!("{to}{}", " ".repeat(from_width - to_width)),
                        1,
                    );
                }
            }
            row
        })
        .collect()
}

fn save(name: &str, rows: &[String]) {
    if let Ok(folder) = std::env::var("TUI_FRAMES_OUT") {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(format!("{folder}/{name}.txt"), rows.join("\n") + "\n").unwrap();
    }
}

pub(in crate::tui) fn check(name: &str, actual: &[String], swaps: &[(&str, &str)]) {
    save(name, actual);
    let expected = fixture(name, swaps);
    let wrong: Vec<String> = expected
        .iter()
        .zip(actual)
        .enumerate()
        .filter(|(_, (want, got))| want != got)
        .map(|(row, (want, got))| format!("row {row}\n want |{want}|\n got  |{got}|"))
        .collect();
    assert_eq!(expected.len(), actual.len(), "{name}: row count");
    assert!(wrong.is_empty(), "{name} differs:\n{}", wrong.join("\n"));
}

fn chars(row: &str, from: usize, to: usize) -> String {
    row.chars().skip(from).take(to - from).collect()
}

pub(in crate::tui) fn check_modal(name: &str, actual: &[String], title: &str) {
    save(name, actual);
    let expected = fixture(name, &[]);
    let top = expected
        .iter()
        .position(|row| row.contains(&format!("┌─ {title} ")))
        .unwrap_or_else(|| panic!("{name}: no modal {title}"));
    let left = expected[top].chars().position(|c| c == '┌').unwrap();
    let right = expected[top].chars().position(|c| c == '┐').unwrap() + 1;
    let bottom = (top..expected.len())
        .find(|row| chars(&expected[*row], left, left + 1) == "└")
        .unwrap();
    let mut wrong = Vec::new();
    for row in (top..=bottom).chain([expected.len() - 1]) {
        let (from, to) = if row == expected.len() - 1 {
            (0, expected[row].chars().count())
        } else {
            (left, right)
        };
        let want = chars(&expected[row], from, to);
        let got = chars(&actual[row], from, to);
        if want != got {
            wrong.push(format!("row {row}\n want |{want}|\n got  |{got}|"));
        }
    }
    assert!(wrong.is_empty(), "{name} differs:\n{}", wrong.join("\n"));
}

fn keys(shell: &mut Shell, text: &str) {
    for character in text.chars() {
        shell.key(Key::Char(character));
    }
}

fn member(index: usize, status: MemberStatus) -> PoolMember {
    PoolMember {
        id: CredentialRef::new(format!("member-{index}")).unwrap(),
        kind: MemberKind::Chatgpt,
        provider: "ChatGPT".into(),
        status,
        status_label: status.label().into(),
    }
}

fn pool(name: &str, ready: usize, waiting: usize, projects: usize) -> PoolSummary {
    PoolSummary {
        id: CredentialRef::new(format!("pool-{}", name.replace(' ', "-").to_lowercase())).unwrap(),
        name: name.into(),
        summary: String::new(),
        members: (0..ready)
            .map(|index| member(index, MemberStatus::SignedIn))
            .chain((0..waiting).map(|index| member(ready + index, MemberStatus::NotSignedIn)))
            .collect(),
        project_count: projects,
        provider_quota_policy: crate::config::ProviderQuotaPolicy::default(),
    }
}

pub(in crate::tui) fn pools() -> Vec<PoolSummary> {
    vec![
        pool("Main", 6, 1, 2),
        pool("Research", 3, 1, 0),
        pool("Local only", 1, 1, 0),
    ]
}

fn card(
    name: &str,
    about: &str,
    platforms: &[Platform],
    pool: Option<&str>,
    research: ResearchCounts,
    created_ms: i64,
) -> ProjectCard {
    ProjectCard {
        id: ProjectId::new(format!(
            "project-{}",
            name.split(' ').next().unwrap().to_lowercase()
        ))
        .unwrap(),
        name: name.into(),
        about: about.into(),
        platforms: platforms.to_vec(),
        pool: pool.map(Into::into),
        pool_id: pool.map(|name| {
            CredentialRef::new(format!("pool-{}", name.replace(' ', "-").to_lowercase())).unwrap()
        }),
        research,
        created_ms: Some(created_ms),
        activity: Default::default(),
    }
}

pub(in crate::tui) fn projects() -> Vec<ProjectCard> {
    vec![
        card(
            "Tidepool",
            "Live dashboard for marine sensor buoys.",
            &[Platform::Website],
            Some("Main"),
            ResearchCounts {
                done: 2,
                running: 2,
                ..Default::default()
            },
            clock::now_ms() - (4 * 60_000 + 5_000),
        ),
        card(
            "Ledgerline",
            "Invoicing for small design studios.",
            &[Platform::Website, Platform::DesktopApp],
            Some("Main"),
            ResearchCounts {
                done: 3,
                ..Default::default()
            },
            clock::now_ms() - DAY_MS,
        ),
        card(
            "Fieldnotes Mobile",
            "Offline field notes for ecologists.",
            &[Platform::MobileApp],
            None,
            ResearchCounts {
                needs_pool: 1,
                ..Default::default()
            },
            oct_19_local_ms(),
        ),
    ]
}

fn profile() -> OwnerProfile {
    OwnerProfile {
        name: "Mira Okafor".into(),
        role: "Founder and full-stack developer".into(),
        bio: "Building tools for marine researchers. Ten years of TypeScript, learning Rust."
            .into(),
        preferred_stack: ["TypeScript", "React", "Rust", "Postgres"]
            .map(Into::into)
            .to_vec(),
        working_style: WorkingStyle {
            detail: AnswerDetail::Terse,
            initiative: Initiative::AskFirst,
        },
    }
}

const BIO_80: [(&str, &str); 2] = [
    (
        "Building tools for marine researchers. Ten years of                      ",
        "Building tools for marine researchers. Ten years of TypeScript, learning ",
    ),
    ("TypeScript, learning Rust.", "Rust.                     "),
];

pub(in crate::tui) fn old_date() -> String {
    let old = clock::ago(oct_19_local_ms(), clock::now_ms(), clock::local_offset());
    assert_eq!(old, "Oct 19");
    old
}

pub(in crate::tui) fn project_swaps(old: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "Research: 2 done, 1 running",
            "Research: 2 done, 2 running".into(),
        ),
        ("Updated 4 min ago", "Created 4 min ago".into()),
        ("Updated yesterday", "Created yesterday".into()),
        (
            "Updated Oct 19",
            format!("{:>1$}", format!("Created {old}"), "Updated Oct 19".len()),
        ),
    ]
}

pub(in crate::tui) fn swapped<'a>(
    swaps: &'a [(&'static str, String)],
) -> Vec<(&'static str, &'a str)> {
    swaps
        .iter()
        .map(|(from, to)| (*from, to.as_str()))
        .collect()
}

pub(in crate::tui) fn shell_at(ctx: Ctx, place: Place) -> Shell {
    let mut ctx = ctx;
    let screen = open(&place, &mut ctx);
    Shell::with(ctx, screen)
}

#[test]
fn startup_frames_match_the_design() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut shell = Shell::new(ctx(width, height));
        check(
            &format!("startup-connecting-{width}"),
            &render(&mut shell, width, height),
            &[],
        );
        shell.ctx.link = Link::Down("engine_unavailable".into());
        check(
            &format!("startup-down-{width}"),
            &render(&mut shell, width, height),
            &[],
        );
    }
    let mut shell = Shell::new(ctx(50, 12));
    check("too-small", &render(&mut shell, 50, 12), &[]);
}

/// DS-118: the engine-down screen of a TUI with no engine of its own to start, as one opened
/// on an explicit socket, asks for the engine to be started and names no command, as the
/// desktop's does.
#[test]
fn the_engine_down_screen_asks_to_start_the_engine_and_names_no_command() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut shell = Shell::new(ctx(width, height));
        shell.ctx.link = Link::Down("engine_unavailable".into());
        let text = render(&mut shell, width, height).join("\n");
        assert!(
            text.contains("Start it, then press r to try again."),
            "{text}"
        );
        assert!(!text.contains("crazyagent service start"), "{text}");
    }
}

/// L5 F1: the engine-down screen names a restore that holds the engine in the restore's own
/// sentence, wrapped to the screen, as the desktop's engine-down view shows its problem.
#[test]
fn the_engine_down_screen_says_a_restore_holds_the_engine() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut shell = Shell::new(ctx(width, height));
        shell.ctx.starts_engine = true;
        shell.ctx.link = Link::Down(crate::restore::ENGINE_RESTORED.into());
        let text = render(&mut shell, width, height).join("\n");
        assert!(text.contains("  Your 2.4 data is back."), "{text}");
        assert!(text.contains("Install CrazyAgent 2.4.2"), "{text}");
        assert!(
            text.contains("Press r to go back to 2.5 instead."),
            "{text}"
        );
        shell.ctx.link = Link::Down(crate::restore::ENGINE_RESTORING.into());
        let text = render(&mut shell, width, height).join("\n");
        assert!(
            text.contains("  CrazyAgent is bringing back your 2.4 data"),
            "{text}"
        );
        assert!(!text.contains("Your 2.4 data is back."), "{text}");
        assert!(
            text.contains("Press r to start it and try again."),
            "{text}"
        );
    }
}

/// A restore that did not finish shows the recovery screen in place of the engine-down one:
/// its sentence, and no key that starts the engine, whose start the restore refuses.
#[test]
fn the_engine_down_screen_for_a_broken_restore_is_the_recovery_screen() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut shell = Shell::new(ctx(width, height));
        shell.ctx.link = Link::Down(crate::restore::ENGINE_RESTORE_BROKEN.into());
        let text = render(&mut shell, width, height).join("\n");
        assert!(text.contains("Restore did not finish."), "{text}");
        assert!(!text.contains("press r to try again"), "{text}");
        assert!(!text.contains("Press r to start it"), "{text}");
    }
}

/// DS-118: on a TUI with the default engine the engine-down screen says `r` starts it, and
/// `r` asks for the start with its reconnect, as the desktop's Try again starts it; with no
/// engine of its own `r` only reconnects.
#[test]
fn r_on_the_engine_down_screen_starts_the_default_engine_and_only_reconnects_without_one() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut shell = Shell::new(ctx(width, height));
        shell.ctx.link = Link::Down("engine_unavailable".into());
        shell.ctx.starts_engine = true;
        let text = render(&mut shell, width, height).join("\n");
        assert!(
            text.contains("Press r to start it and try again."),
            "{text}"
        );
        shell.key(Key::Char('r'));
        assert_eq!(shell.ctx.link, Link::Connecting);
        assert!(shell.ctx.take_start() && shell.ctx.take_reconnect());
    }
    let mut shell = Shell::new(ctx(80, 24));
    shell.ctx.link = Link::Down("engine_unavailable".into());
    shell.key(Key::Char('r'));
    assert!(!shell.ctx.take_start());
    assert!(shell.ctx.take_reconnect(), "a plain reconnect");
}

#[test]
fn welcome_frames_match_the_design() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut shell = shell_at(ready(width, height), Place::Welcome);
        keys(&mut shell, "Mira Ok");
        check(
            &format!("welcome-{width}"),
            &render(&mut shell, width, height),
            &[],
        );
    }
    let mut shell = shell_at(ready(80, 24), Place::Welcome);
    for _ in 0..6 {
        shell.key(Key::Tab);
    }
    shell.key(Key::Enter);
    check("welcome-error-80", &render(&mut shell, 80, 24), &[]);

    let fill = |shell: &mut Shell| {
        keys(shell, "Mira Okafor");
        shell.key(Key::Tab);
        keys(shell, "Founder and full-stack developer");
        shell.key(Key::Tab);
        keys(
            shell,
            "Building tools for marine researchers. Ten years of TypeScript, learning Rust.",
        );
        shell.key(Key::Tab);
        keys(shell, "TypeScript, React, Rust, Postgres");
        for _ in 0..3 {
            shell.key(Key::Tab);
        }
    };
    let mut shell = shell_at(ready(120, 36), Place::Welcome);
    fill(&mut shell);
    check("welcome-filled-120", &render(&mut shell, 120, 36), &[]);

    let mut shell = shell_at(ready(80, 24), Place::Welcome);
    fill(&mut shell);
    shell.key(Key::Enter);
    assert!(shell.busy());
    check("welcome-saving-80", &render(&mut shell, 80, 24), &BIO_80);
}

/// DEC-159 S7: with a folder being added, Home lists the job first and picked, Enter stops
/// it, and the header shows its brief beside the running agents; every frame without a job
/// stays as it was.
#[test]
fn home_frame_with_an_intake_job_matches_the_design() {
    use crate::projects_home::icloud::Progress;
    use crate::projects_home::job::{JobState, JobView};
    let old = old_date();
    let swaps = project_swaps(&old);
    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(projects());
    ctx.store.pools = Load::Ready(pools());
    ctx.store.accounts = Load::Ready(accounts());
    ctx.store.intake = vec![JobView {
        left: Vec::new(),
        left_more: None,
        id: crate::protocol::RequestId::new("add-1").unwrap(),
        kind: crate::projects_home::job::JobKind::Add,
        project_id: None,
        source: "/Users/mira/Library/Mobile Documents/com~apple~CloudDocs/shop".into(),
        mode: crate::projects_home::AddMode::Move,
        overrides: Vec::new(),
        stopping: false,
        state: JobState::Downloading {
            progress: Progress {
                total: 3000,
                done: 12,
                ..Default::default()
            },
        },
    }];
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
    check("home-job-80", &render(&mut shell, 80, 24), &swapped(&swaps));
}

#[test]
fn home_frames_match_the_design() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut ctx = ready(width, height);
        ctx.store.projects = Load::Ready(Vec::new());
        ctx.store.pools = Load::Ready(Vec::new());
        ctx.store.accounts = Load::Ready(Vec::new());
        ctx.store.setup = Load::Ready(tools(&[Dependency::Uv, Dependency::Graphify]));
        let mut shell = shell_at(ctx, Place::Home);
        shell.arrive(super::seam::Arrival::Pools(Ok(Vec::new())));
        check(
            &format!("home-first-{width}"),
            &render(&mut shell, width, height),
            &[
                ("[x] Check your harnesses", "[ ] Check your harnesses"),
                ("2 of 9 harnesses ready", "Harness checks are not"),
                ("on this computer.", "ready yet."),
            ],
        );
    }

    let old = old_date();
    let swaps = project_swaps(&old);
    for (width, height) in [(120, 36), (80, 24)] {
        let mut ctx = ready(width, height);
        ctx.store.projects = Load::Ready(projects());
        ctx.store.pools = Load::Ready(pools());
        ctx.store.accounts = Load::Ready(accounts());
        let mut shell = shell_at(ctx, Place::Home);
        shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
        check(
            &format!("home-projects-{width}"),
            &render(&mut shell, width, height),
            &swapped(&swaps),
        );
    }

    let mut shell = shell_at(ready(80, 24), Place::Home);
    check("home-loading-80", &render(&mut shell, 80, 24), &[]);

    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(projects());
    ctx.store.pools = Load::Ready(pools());
    ctx.store.accounts = Load::Ready(accounts());
    ctx.store.projects_seen = Some("10:42".into());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Disconnected(
        "trusted_connection_lost".into(),
    ));
    check(
        "home-disconnected-80",
        &render(&mut shell, 80, 24),
        &swapped(&swaps),
    );

    let loaded = |statuses: &[AccountStatus]| {
        super::seam::Arrival::Owner(Box::new(super::client::OwnerEvent::Settings(Box::new(
            super::client::settings::SettingsEvent::AllAccounts(Ok(statuses
                .iter()
                .enumerate()
                .map(|(index, status)| AccountView {
                    id: CredentialRef::new(format!("account-{index}")).unwrap(),
                    name: format!("Claude {index}"),
                    provider: Provider::Claude,
                    provider_name: "Claude".into(),
                    method: SignInMethod::Subscription,
                    method_label: String::new(),
                    url: None,
                    model: None,
                    status: *status,
                    status_label: status.label().into(),
                })
                .collect())),
        ))))
    };
    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(Vec::new());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(loaded(&[
        AccountStatus::NotSignedIn,
        AccountStatus::NotSignedIn,
    ]));
    shell.arrive(super::seam::Arrival::Pools(Ok(vec![pool("Main", 2, 0, 0)])));
    shell.arrive(loaded(&[AccountStatus::SignedIn, AccountStatus::SignedIn]));
    check("home-ready-80", &render(&mut shell, 80, 24), &[]);
}

#[test]
fn a_home_card_whose_research_waits_out_a_rate_limit_says_so_not_needs_a_pool() {
    let mut cards = projects();
    cards[2].pool = Some("Main".into());
    cards[2].research = ResearchCounts {
        rate_limited: 1,
        ..Default::default()
    };
    let mut ctx = ready(120, 36);
    ctx.store.projects = Load::Ready(cards);
    ctx.store.pools = Load::Ready(pools());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
    let shown = render(&mut shell, 120, 36).join("\n");
    assert!(shown.contains("Fieldnotes Mobile"), "{shown}");
    assert!(shown.contains("! Rate limited"), "{shown}");
    assert!(shown.contains("Research: rate limited"), "{shown}");
    assert!(!shown.contains("Needs a pool"), "{shown}");
}

#[test]
fn a_project_name_with_a_direction_override_is_drawn_without_it() {
    let mut cards = projects();
    cards[0].name = "Ada\u{202e}txt.exe".into();
    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(cards);
    ctx.store.pools = Load::Ready(pools());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
    let shown = render(&mut shell, 80, 24).join("\n");
    assert!(!shown.contains('\u{202e}'), "{shown:?}");
    assert!(shown.contains("Ada"), "{shown}");
    assert!(shown.contains("txt.exe"), "{shown}");
}

#[test]
fn home_cards_show_team_work_and_suggested_memories_and_m_opens_memory() {
    let mut cards = projects();
    cards[0].activity = Activity {
        working: Some(1),
        suggestions: 3,
        notifications: 0,
    };
    cards[1].activity = Activity {
        working: Some(0),
        suggestions: 1,
        notifications: 0,
    };
    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(cards);
    ctx.store.pools = Load::Ready(pools());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
    let shown = render(&mut shell, 80, 24).join("\n");
    assert!(shown.contains("Tidepool"), "{shown}");
    assert_eq!(shown.matches("3 agents running").count(), 2, "{shown}");
    assert!(shown.contains("3 suggested memories"), "{shown}");
    assert!(shown.contains("1 suggested memory"), "{shown}");
    assert!(!shown.contains("Updated 4 min ago"), "{shown}");
    assert_eq!(
        shown.lines().last(),
        Some(" n New project  a Add project  Enter Open  m Review memories             ? Help "),
        "s Settings no longer fits at 80 columns once m shows: {shown}"
    );
    shell.key(Key::Char('m'));
    assert_eq!(
        shell.place(),
        Some(Place::Settings(SettingsSection::Memory))
    );
}

#[test]
fn home_cards_put_new_team_notifications_before_suggested_memories() {
    let mut cards = projects();
    cards[0].activity = Activity {
        working: Some(0),
        suggestions: 3,
        notifications: 2,
    };
    cards[1].activity = Activity {
        working: Some(0),
        suggestions: 0,
        notifications: 1,
    };
    for (width, height) in [(80, 24), (120, 36)] {
        let mut ctx = ready(width, height);
        ctx.store.projects = Load::Ready(cards.clone());
        ctx.store.pools = Load::Ready(pools());
        let mut shell = shell_at(ctx, Place::Home);
        shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
        let shown = render(&mut shell, width, height).join("\n");
        assert!(shown.contains("2 new team notifications"), "{shown}");
        assert_eq!(shown.matches("new team notification").count(), 2, "{shown}");
        assert!(!shown.contains("1 new team notifications"), "{shown}");
        assert!(shown.contains("3 suggested memories"), "{shown}");
    }
}

#[test]
fn home_cards_show_suggested_memories_beside_new_team_notifications() {
    let mut cards = projects();
    cards[0].activity = Activity {
        working: Some(0),
        suggestions: 3,
        notifications: 2,
    };
    cards[1].activity = Activity {
        working: Some(0),
        suggestions: 1,
        notifications: 1,
    };
    for (width, height, narrow) in [(80, 24, false), (120, 36, false), (80, 24, true)] {
        let mut ctx = ready(width, height);
        if narrow {
            ctx.store.setup = Load::Ready(tools(&[Dependency::Uv]));
            ctx.store.accounts = Load::Ready(accounts());
        }
        ctx.store.projects = Load::Ready(cards.clone());
        ctx.store.pools = Load::Ready(pools());
        let mut shell = shell_at(ctx, Place::Home);
        shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
        let rows = render(&mut shell, width, height);
        let shown = rows.join("\n");
        if narrow {
            assert!(
                shown.contains("Get set up"),
                "the setup panel narrows the cards: {shown}"
            );
        }
        for (notifications, memories) in [(2, "3 suggested memories"), (1, "1 suggested memory")] {
            let row = rows
                .iter()
                .find(|row| row.contains(memories))
                .unwrap_or_else(|| {
                    panic!("{memories} shows on its card at {width}x{height}: {shown}")
                });
            let notice = row
                .find(&format!("{notifications} new team notification"))
                .or_else(|| row.find(&format!("{notifications} notification")));
            assert!(
                notice.is_some_and(|at| at < row.find(memories).unwrap()),
                "the card shows its unseen notifications first, then its suggested memories, at {width}x{height}: {shown}"
            );
        }
        assert!(!shown.contains("1 new team notifications"), "{shown}");
        assert!(!shown.contains("1 notifications"), "{shown}");
        assert!(
            rows.iter().all(|row| row.chars().count() <= width as usize),
            "{shown}"
        );
    }
}

#[test]
fn home_lists_a_kept_new_project_draft_first_and_enter_continues_it() {
    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(projects());
    ctx.store.pools = Load::Ready(pools());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
    shell.key(Key::Char('n'));
    keys(&mut shell, "Saltmarsh");
    shell.key(Key::Esc);
    shell.key(Key::Esc);
    assert_eq!(shell.place(), Some(Place::Home));
    assert_eq!(kept_draft().as_deref(), Some("Saltmarsh"));

    let rows = render(&mut shell, 80, 24);
    assert!(rows[2].starts_with("  Projects  3 "), "{}", rows[2]);
    assert!(rows[4].starts_with("  ▌ Saltmarsh "), "{}", rows[4]);
    assert!(rows[4].trim_end().ends_with(" Draft"), "{}", rows[4]);
    assert_eq!(rows[5].trim_end(), "  ▌ Not created yet.");
    assert_eq!(rows[6].trim_end(), "  ▌ Enter continues the draft.");
    assert!(rows[8].starts_with("    Tidepool "), "{}", rows[8]);

    shell.key(Key::Char('/'));
    keys(&mut shell, "ledger");
    let rows = render(&mut shell, 80, 24);
    assert!(
        !rows.iter().any(|row| row.contains("Saltmarsh")),
        "the filter hides a draft it does not match"
    );
    assert!(rows.iter().any(|row| row.contains("Ledgerline")));
    shell.key(Key::Esc);

    shell.key(Key::Enter);
    assert_eq!(shell.place(), Some(Place::NewProject));
    assert_eq!(kept_draft(), None, "the wizard took the draft back");
    let rows = render(&mut shell, 80, 24);
    assert!(rows.iter().any(|row| row.contains("Saltmarsh")));
}

#[test]
fn home_shows_a_kept_draft_instead_of_the_empty_state() {
    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(Vec::new());
    ctx.store.pools = Load::Ready(pools());
    let mut shell = shell_at(ctx, Place::Home);
    shell.arrive(super::seam::Arrival::Pools(Ok(pools())));
    shell.key(Key::Char('n'));
    keys(&mut shell, "Saltmarsh");
    shell.key(Key::Esc);
    shell.key(Key::Esc);

    let rows = render(&mut shell, 80, 24);
    assert_eq!(
        rows[2].trim_end(),
        format!("  Projects{}Most recent first", " ".repeat(51))
    );
    assert!(rows[4].starts_with("  ▌ Saltmarsh "), "{}", rows[4]);
    assert!(!rows.iter().any(|row| row.contains("No projects yet.")));
}

const UNCOUNTED: [(&str, &str); 2] = [
    (
        "@ Accounts 240   ⊞ Pools 3   ❯ Harnesses 2 of 9   ✦ Plugins and skills   § Process   ⁂ Memory 41   ◉ Profile",
        "@ Accounts   ⊞ Pools 3   ❯ Harnesses   ✦ Plugins and skills   § Process   ⁂ Memory   ◉ Profile",
    ),
    (
        "───────────────────━━━━━━━━━",
        "───────────────━━━━━━━━━────",
    ),
];

#[test]
fn settings_frames_match_the_design() {
    let reach = [
        UNCOUNTED[0],
        UNCOUNTED[1],
        ("1 can't be reached", "1 not signed in"),
    ];
    for (width, height) in [(120, 36), (80, 24)] {
        let mut ctx = ready(width, height);
        ctx.store.pools = Load::Ready(pools());
        let mut projects = projects();
        projects[2].pool = None;
        ctx.store.projects = Load::Ready(projects);
        let mut shell = shell_at(ctx, Place::Settings(SettingsSection::Pools));
        check(
            &format!("pools-{width}"),
            &render(&mut shell, width, height),
            &reach,
        );
    }
    let mut ctx = ready(80, 24);
    ctx.store.pools = Load::Ready(Vec::new());
    let mut shell = shell_at(ctx, Place::Settings(SettingsSection::Pools));
    check("pools-empty-80", &render(&mut shell, 80, 24), &[]);

    for (width, height) in [(120, 36), (80, 24)] {
        let mut ctx = ready(width, height);
        ctx.colors = Colors::FollowSystem;
        ctx.store.profile = Load::Ready(Some(profile()));
        ctx.store.pools = Load::Ready(pools());
        if width == 80 {
            ctx.say(Message::success("Saved.", ""));
        }
        let mut shell = shell_at(ctx, Place::Settings(SettingsSection::Profile));
        let from = format!("{}{}", "─".repeat(101), "━".repeat(9));
        let to = format!("{}{}{}", "─".repeat(87), "━".repeat(9), "─".repeat(14));
        let swaps = [
            UNCOUNTED[0],
            (from.as_str(), to.as_str()),
            BIO_80[0],
            BIO_80[1],
        ];
        let frame = if cfg!(target_os = "macos") {
            format!("profile-{width}")
        } else {
            format!("profile-{width}-system")
        };
        check(&frame, &render(&mut shell, width, height), &swaps);
    }
}

struct Draft;

impl Screen for Draft {
    fn crumbs(&self) -> Vec<String> {
        vec!["Home".into(), "New project".into(), "Review".into()]
    }

    fn hints(&self, _ctx: &Ctx) -> Vec<super::frame::Hint> {
        Vec::new()
    }

    fn key(&mut self, _key: &Key, _ctx: &mut Ctx) -> Flow {
        Flow::Ignored
    }

    fn draw(&mut self, _frame: &mut ratatui::Frame, _area: Rect, _ctx: &Ctx) -> Option<Position> {
        None
    }

    fn draft(&self) -> bool {
        true
    }
}

#[test]
fn overlay_frames_match_the_design() {
    for (width, height) in [(120, 36), (80, 24)] {
        let mut ctx = ready(width, height);
        ctx.store.projects = Load::Ready(projects());
        ctx.store.pools = Load::Ready(pools());
        let mut shell = shell_at(ctx, Place::Home);
        shell.key(Key::Char('?'));
        check_modal(
            &format!("help-{width}"),
            &render(&mut shell, width, height),
            "Keys",
        );
        shell.key(Key::Esc);
        shell.key(Key::Ctrl('k'));
        keys(&mut shell, "tide");
        check_modal(
            &format!("goto-{width}"),
            &render(&mut shell, width, height),
            "Go to",
        );
        shell.key(Key::Down);
        shell.key(Key::Down);
        shell.key(Key::Enter);
        assert_eq!(shell.depth(), 2);
        assert_eq!(
            shell.place(),
            Some(Place::Project {
                id: ProjectId::new("project-tidepool").unwrap(),
                name: "Tidepool".into(),
                tab: ProjectTab::Agents,
            })
        );
    }

    let mut ctx = ready(80, 24);
    ctx.store.projects = Load::Ready(
        projects()
            .into_iter()
            .map(|mut card| {
                card.research.running = if card.name == "Tidepool" { 3 } else { 0 };
                card
            })
            .collect(),
    );
    let mut shell = Shell::with(ctx, Box::new(Draft));
    shell.key(Key::Ctrl('q'));
    assert!(!shell.quitting());
    check_modal("quit-80", &render(&mut shell, 80, 24), "Quit CrazyAgent?");
    shell.key(Key::Left);
    shell.key(Key::Enter);
    assert!(shell.quitting());
}

const POOL_ROWS: [(&str, &str, &str); 23] = [
    ("Anthropic API - team", "Anthropic API", "Key saved"),
    ("ChatGPT Plus - spare 1", "ChatGPT / Codex", "Signed in"),
    ("ChatGPT Plus - spare 2", "ChatGPT / Codex", "Signed in"),
    ("ChatGPT Plus - spare 3", "ChatGPT / Codex", "Signed in"),
    ("ChatGPT Plus - spare 4", "ChatGPT / Codex", "Not signed in"),
    ("ChatGPT Pro - main", "ChatGPT / Codex", "Signed in"),
    ("ChatGPT Team - seat 01", "ChatGPT / Codex", "Signed in"),
    ("ChatGPT Team - seat 02", "ChatGPT / Codex", "Signed in"),
    ("ChatGPT Team - seat 03", "ChatGPT / Codex", "Signed in"),
    ("Claude Max - work", "Claude", "Signed in"),
    ("Claude Max - work 2", "Claude", "Signed in"),
    ("Claude Pro - personal", "Claude", "Not signed in"),
    ("Claude Team - seat 01", "Claude", "Signed in"),
    ("Claude Team - seat 02", "Claude", "Signed in"),
    ("Claude Team - seat 03", "Claude", "Signed in"),
    ("Claude Team - seat 04", "Claude", "Signed in"),
    ("Claude Team - seat 05", "Claude", "Signed in"),
    ("Claude Team - seat 06", "Claude", "Signed in"),
    ("Claude Team - seat 07", "Claude", "Signed in"),
    ("LM Studio on mini", "Local model", "Can't reach this URL"),
    ("Ollama on this Mac", "Local model", "Connected"),
    ("OpenAI API - billing", "OpenAI API", "Key saved"),
    ("OpenRouter - shared", "OpenRouter", "Key saved"),
];

pub(in crate::tui) fn accounts() -> Vec<super::seam::AccountRow> {
    (0..240)
        .map(|index| {
            let (name, provider, status) = POOL_ROWS
                .get(index)
                .map(|(name, provider, status)| (name.to_string(), *provider, *status))
                .unwrap_or_else(|| (format!("Zeta seat {index:03}"), "Claude", "Signed in"));
            super::seam::AccountRow {
                id: CredentialRef::new(format!("account-{index:03}")).unwrap(),
                name,
                provider: provider.into(),
                status: status.into(),
                no_window: None,
            }
        })
        .collect()
}

fn same_bar(rows: &[String], column: usize) -> Vec<String> {
    rows.iter()
        .map(|row| {
            row.chars()
                .enumerate()
                .map(|(index, character)| {
                    if index == column && character == '█' {
                        '│'
                    } else {
                        character
                    }
                })
                .collect()
        })
        .collect()
}

fn check_without_thumb(name: &str, actual: &[String], width: u16, added: &[(usize, &str)]) {
    save(name, actual);
    let column = width as usize - 3;
    let mut design = fixture(name, &[]);
    for (row, text) in added {
        assert!(
            design[*row].trim().is_empty(),
            "{name}: row {row} is blank in the design"
        );
        design[*row] = format!("{text:<0$}", width as usize);
    }
    let expected = same_bar(&design, column);
    let actual = same_bar(actual, column);
    let wrong: Vec<String> = expected
        .iter()
        .zip(&actual)
        .enumerate()
        .filter(|(_, (want, got))| want != got)
        .map(|(row, (want, got))| format!("row {row}\n want |{want}|\n got  |{got}|"))
        .collect();
    assert_eq!(expected.len(), actual.len(), "{name}: row count");
    assert!(wrong.is_empty(), "{name} differs:\n{}", wrong.join("\n"));
}

fn pick(shell: &mut Shell, indexes: &[usize]) {
    shell.key(Key::Home);
    let mut at = 0;
    for index in indexes {
        while at < *index {
            shell.key(Key::Down);
            at += 1;
        }
        shell.key(Key::Char(' '));
    }
}

fn pool_editor(width: u16, height: u16) -> Shell {
    let mut ctx = ready(width, height);
    ctx.store.accounts = Load::Ready(accounts());
    ctx.store.pools = Load::Ready(pools());
    ctx.store.harnesses = Load::Ready((2, 9));
    ctx.store.memory = Load::Ready(41);
    let mut shell = shell_at(ctx, Place::NewPool);
    render(&mut shell, width, height);
    keys(&mut shell, "Build team");
    shell.key(Key::Tab);
    shell
}

const POLICY_LINE: &str = "  Provider quota policy: bounded_attempt | p switches";

#[test]
fn pool_editor_frames_match_the_design() {
    for (width, height, policy) in [(120, 36, 8), (80, 24, 7)] {
        let mut shell = pool_editor(width, height);
        pick(&mut shell, &[0, 1, 5, 6, 9, 12, 13]);
        shell.key(Key::Home);
        shell.key(Key::Down);
        shell.key(Key::Down);
        check_without_thumb(
            &format!("pool-editor-{width}"),
            &render(&mut shell, width, height),
            width,
            &[(policy, POLICY_LINE)],
        );
    }

    let mut shell = pool_editor(80, 24);
    pick(&mut shell, &(0..16).collect::<Vec<_>>());
    check_without_thumb(
        "pool-editor-full-80",
        &render(&mut shell, 80, 24),
        80,
        &[(7, POLICY_LINE)],
    );
}

fn styled(
    depth: Depth,
    colors: Colors,
    appearance: Appearance,
    glyphs: &'static Glyphs,
    width: u16,
    height: u16,
) -> Ctx {
    let mut ctx = Ctx::new(
        depth,
        colors,
        appearance,
        glyphs,
        "/Users/mira/.crazyagent/engine.sock".into(),
    );
    ctx.home = Some("/Users/mira".into());
    ctx.width = width;
    ctx.height = height;
    ctx.tick = 4;
    ctx.link = Link::Ready;
    ctx.store.projects = Load::Ready(projects());
    ctx.store.pools = Load::Ready(pools());
    ctx.store.profile = Load::Ready(Some(profile()));
    ctx.store.setup = Load::Ready(tools(&[]));
    ctx.store.learning = Load::NotReady;
    ctx
}

fn buffer(shell: &mut Shell, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| shell.draw(frame)).unwrap();
    terminal.backend().buffer().clone()
}

fn scenes(make: impl Fn() -> Ctx) -> Vec<(&'static str, Shell)> {
    let mut connecting = make();
    connecting.link = Link::Connecting;
    let mut down = make();
    down.link = Link::Down("engine_unavailable".into());
    let mut welcome = shell_at(make(), Place::Welcome);
    keys(&mut welcome, "Mira Ok");
    let mut home = make();
    home.say(Message::error(
        "Lost the connection to the engine.",
        "Retrying in 3 s.",
    ));
    let mut help = shell_at(make(), Place::Home);
    help.key(Key::Char('?'));
    let mut go = shell_at(make(), Place::Home);
    go.key(Key::Ctrl('k'));
    keys(&mut go, "po");
    let mut delete = shell_at(make(), Place::Settings(SettingsSection::Pools));
    delete.key(Key::Down);
    delete.key(Key::Char('d'));
    let mut saved = make();
    saved.say(Message::success("Saved.", ""));
    vec![
        ("startup-connecting", Shell::new(connecting)),
        ("startup-down", Shell::new(down)),
        ("welcome", welcome),
        ("home", shell_at(home, Place::Home)),
        ("help", help),
        ("goto", go),
        (
            "pools",
            shell_at(make(), Place::Settings(SettingsSection::Pools)),
        ),
        ("pool-delete", delete),
        (
            "profile",
            shell_at(saved, Place::Settings(SettingsSection::Profile)),
        ),
        ("pool-editor", shell_at(make(), Place::NewPool)),
    ]
}

fn non_ascii(cells: &Buffer, width: u16) -> Vec<String> {
    cells
        .content()
        .iter()
        .enumerate()
        .filter(|(_, cell)| !cell.symbol().is_ascii())
        .map(|(index, cell)| {
            let width = usize::from(width);
            format!("({}, {}) {:?}", index % width, index / width, cell.symbol())
        })
        .collect()
}

#[test]
fn ascii_terminals_get_only_ascii_on_every_screen() {
    for (width, height) in [(120, 36), (80, 24)] {
        let scenes = scenes(|| {
            styled(
                Depth::NoColor,
                Colors::Dark,
                Appearance::Dark,
                &ASCII,
                width,
                height,
            )
        });
        assert_eq!(scenes.len(), 10);
        for (name, mut shell) in scenes {
            let cells = buffer(&mut shell, width, height);
            let wrong = non_ascii(&cells, width);
            assert!(
                wrong.is_empty(),
                "{name} at {width}: non-ASCII cells {wrong:?}"
            );
            let drawn = cells
                .content()
                .iter()
                .filter(|cell| cell.symbol() != " ")
                .count();
            assert!(drawn > 40, "{name} at {width} drew almost nothing");
        }
    }
    let mut unicode = shell_at(
        styled(
            Depth::NoColor,
            Colors::Dark,
            Appearance::Dark,
            &UNICODE,
            80,
            24,
        ),
        Place::Home,
    );
    assert!(
        !non_ascii(&buffer(&mut unicode, 80, 24), 80).is_empty(),
        "the check must see Unicode glyphs when they are drawn"
    );
}

fn theme_colors(ctx: &Ctx) -> Vec<Color> {
    let theme = &ctx.theme;
    let mut styles = vec![
        theme.text,
        theme.heading,
        theme.muted,
        theme.accent,
        theme.mark,
        theme.success,
        theme.warning,
        theme.error,
        theme.running,
        theme.selection,
        theme.selection_dim,
        theme.backdrop,
    ];
    styles.extend(theme.paint);
    let mut colors = vec![Color::Reset];
    for style in styles {
        colors.extend(style.fg);
        colors.extend(style.bg);
    }
    colors
}

#[test]
fn every_cell_uses_only_theme_colors_at_every_depth() {
    let cases = [
        (Depth::TrueColor, Colors::Dark, Appearance::Dark),
        (Depth::TrueColor, Colors::Light, Appearance::Dark),
        (Depth::TrueColor, Colors::Terminal, Appearance::Dark),
        (Depth::Ansi256, Colors::Dark, Appearance::Dark),
        (Depth::Ansi256, Colors::FollowSystem, Appearance::Light),
        (Depth::Ansi16, Colors::Dark, Appearance::Dark),
        (Depth::NoColor, Colors::Light, Appearance::Light),
    ];
    for (depth, colors, appearance) in cases {
        for (name, mut shell) in scenes(|| styled(depth, colors, appearance, &UNICODE, 80, 24)) {
            let allowed = theme_colors(&shell.ctx);
            let painted = shell.ctx.theme.paint.is_some();
            assert_eq!(
                painted,
                matches!(depth, Depth::TrueColor | Depth::Ansi256) && colors != Colors::Terminal
            );
            let cells = buffer(&mut shell, 80, 24);
            for (index, cell) in cells.content().iter().enumerate() {
                let label = format!(
                    "{name} {depth:?} {colors:?} {appearance:?} at ({}, {})",
                    index % 80,
                    index / 80
                );
                for color in [cell.fg, cell.bg] {
                    assert!(
                        allowed.contains(&color),
                        "{label}: {color:?} is not a theme color"
                    );
                    let fits = match depth {
                        Depth::NoColor => color == Color::Reset,
                        Depth::Ansi16 => !matches!(color, Color::Rgb(..) | Color::Indexed(_)),
                        Depth::Ansi256 => !matches!(color, Color::Rgb(..)),
                        Depth::TrueColor => !matches!(color, Color::Indexed(_)),
                    };
                    assert!(fits, "{label}: {color:?} does not fit the depth");
                }
                if painted {
                    assert_ne!(cell.bg, Color::Reset, "{label}: cell left unpainted");
                }
            }
        }
    }
}

fn pool_rows(rows: &[String]) -> Vec<String> {
    rows.iter()
        .filter(|row| row.contains("Pool "))
        .cloned()
        .collect()
}

fn bar(rows: &[String]) -> String {
    pool_rows(rows)
        .iter()
        .map(|row| row.chars().nth(77).unwrap())
        .collect()
}

#[test]
fn a_long_pool_list_scrolls_with_the_selection_and_shows_a_bar() {
    let many: Vec<PoolSummary> = (0..30)
        .map(|index| pool(&format!("Pool {index:02}"), 1, 0, 0))
        .collect();
    let mut ctx = ready(80, 24);
    ctx.store.pools = Load::Ready(many);
    ctx.store.projects = Load::Ready(Vec::new());
    let mut shell = shell_at(ctx, Place::Settings(SettingsSection::Pools));

    let rows = render(&mut shell, 80, 24);
    let shown = pool_rows(&rows);
    assert_eq!(shown.len(), 14, "the body holds 14 rows under the heading");
    assert!(shown[0].contains("> Pool 00"));
    assert!(shown[13].contains("Pool 13"));
    assert_eq!(bar(&rows), format!("{}{}", "█".repeat(7), "│".repeat(7)));

    shell.key(Key::PageDown);
    let rows = render(&mut shell, 80, 24);
    let shown = pool_rows(&rows);
    assert!(shown[13].contains("> Pool 13"), "a page is 13 rows");
    assert!(shown[0].contains("Pool 00"));

    shell.key(Key::Down);
    let rows = render(&mut shell, 80, 24);
    let shown = pool_rows(&rows);
    assert!(shown[0].contains("Pool 01"), "the window follows down");
    assert!(shown[13].contains("> Pool 14"));

    shell.key(Key::End);
    let rows = render(&mut shell, 80, 24);
    let shown = pool_rows(&rows);
    assert_eq!(shown.len(), 14);
    assert!(shown[0].contains("Pool 16"));
    assert!(shown[13].contains("> Pool 29"));
    assert_eq!(bar(&rows), format!("{}{}", "│".repeat(7), "█".repeat(7)));

    shell.key(Key::PageUp);
    let rows = render(&mut shell, 80, 24);
    let shown = pool_rows(&rows);
    assert!(shown[0].contains("> Pool 16"), "PgUp moves 13 rows up");

    shell.key(Key::Home);
    let rows = render(&mut shell, 80, 24);
    assert!(pool_rows(&rows)[0].contains("> Pool 00"));
}

#[test]
fn a_profile_read_failure_is_not_shown_as_a_stopped_engine() {
    let mut shell = Shell::new(ready(80, 24));
    shell.arrive(super::seam::Arrival::Connected(None));
    shell.arrive(super::seam::Arrival::Profile(Err(
        "owner_profile_read".into()
    )));
    let text = render(&mut shell, 80, 24).join("\n");
    assert!(text.contains("Could not read your profile"));
    assert!(text.contains("Press r to try again."));
    assert!(text.contains("r Try again"));
    assert!(!text.contains("engine isn't running"));
    assert!(!text.contains("Engine not running"));
}

#[test]
fn a_tab_in_a_classic_status_line_shows_as_spaces_so_later_text_keeps_its_column() {
    let mut app = super::app::App::new();
    app.notice("step\tdone");
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| super::views::draw(frame, &app))
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert!(
        buffer
            .content
            .iter()
            .all(|cell| !cell.symbol().contains(char::is_control))
    );
    let rows: Vec<String> = (0..40u16)
        .map(|y| (0..120u16).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    assert!(rows.iter().any(|row| row.contains("step    done")));
}
