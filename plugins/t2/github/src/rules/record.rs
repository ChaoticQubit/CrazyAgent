//! What is kept of a published repository's rules, and the jobs that read and change them. The
//! first pass over all rules belongs to the publish that made the repository.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{Ended, RuleReport, RuleStanding, RuleState, Work};
use sdk::json::{self, Json};

use super::{Chosen, Pass, Rule, after, chosen, plain, read, shown};
use crate::CHECKS_MAX;
use crate::account::{Kernel, number, number_of, stored, text_of};
use crate::publish::{Published, flag, known, published, queue, queued, texts, unqueued};
use crate::repos::{Phase, STALE, attempt_of, code_of, rejected, some};

/// The projects whose rules wait to be read or changed.
const QUEUE_KEY: &str = "ruling";

const STANDINGS: [(RuleStanding, &str); 5] = [
    (RuleStanding::Applied, "applied"),
    (RuleStanding::Refused, "refused"),
    (RuleStanding::NotApplicable, "not_applicable"),
    (RuleStanding::Waiting, "waiting"),
    (RuleStanding::Unknown, "unknown"),
];

/// The rules of one project's repository as last read, and the job on them.
struct Row {
    attempt: u64,
    phase: Phase,
    full_name: String,
    /// The repository the ids and the wishes below belong to.
    repo_id: u64,
    is_private: bool,
    /// The rules the owner wants on.
    on: Chosen,
    made: BTreeMap<Rule, u64>,
    /// When the first request to make a ruleset went out whose answer is not recorded.
    sent_ms: u64,
    /// Whether that was before the job now due.
    lost: bool,
    /// The one change the job makes, if it makes one.
    change: Option<(Rule, bool)>,
    read_ms: Option<u64>,
    states: Vec<RuleState>,
    problem: String,
}

fn key(project: &str) -> String {
    format!("rules/{project}")
}

fn checks_key(project: &str) -> String {
    format!("rules.checks/{project}")
}

pub(crate) fn words(on: &Chosen) -> Json {
    Json::list(on.iter().map(|rule| Json::text(rule.word())))
}

fn ids(made: &BTreeMap<Rule, u64>) -> Json {
    Json::object(made.iter().map(|(rule, id)| (rule.word(), number(*id))))
}

fn ids_of(value: &Json) -> BTreeMap<Rule, u64> {
    let made = value.field("made");
    let one = |(rule, word): (Rule, &str)| Some((rule, made?.field(word)?.as_unsigned()?));
    Rule::ALL.into_iter().filter_map(one).collect()
}

fn state_json(state: &RuleState) -> Json {
    let word = STANDINGS
        .iter()
        .find(|(known, _)| *known == state.state)
        .map_or("", |(_, word)| word);
    Json::object([
        ("rule", Json::text(&state.rule)),
        ("on", state.on.map_or_else(Json::null, Json::bool)),
        ("state", Json::text(word)),
        (
            "message",
            Json::text(state.message.as_deref().unwrap_or_default()),
        ),
    ])
}

fn states_of(value: &Json) -> Vec<RuleState> {
    let states = value.field("states").and_then(Json::items);
    let one = |state: &Json| {
        let word = text_of(state, "state");
        RuleState {
            rule: text_of(state, "rule"),
            on: state.field("on").and_then(Json::as_bool),
            state: STANDINGS
                .iter()
                .find(|(_, known)| *known == word)
                .map_or(RuleStanding::Unknown, |(standing, _)| *standing),
            message: some(text_of(state, "message")),
        }
    };
    states.into_iter().flatten().map(one).collect()
}

impl Row {
    fn load(kernel: &dyn Kernel, project: &str) -> Result<Option<Row>, Refusal> {
        Ok(stored(kernel, &key(project))?.map(|value| Row {
            attempt: number_of(&value, "attempt"),
            phase: Phase::of(&value),
            full_name: text_of(&value, "full_name"),
            repo_id: number_of(&value, "repo_id"),
            is_private: flag(&value, "private"),
            on: chosen(&texts(&value, "on")),
            made: ids_of(&value),
            sent_ms: number_of(&value, "sent_ms"),
            lost: flag(&value, "lost"),
            change: Rule::of(&text_of(&value, "change")).map(|rule| (rule, flag(&value, "to"))),
            read_ms: value.field("read_ms").and_then(Json::as_unsigned),
            states: states_of(&value),
            problem: text_of(&value, "problem"),
        }))
    }

    fn save(&self, kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
        let change = self.change.map_or("", |(rule, _)| rule.word());
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("phase", Json::text(self.phase.word())),
            ("full_name", Json::text(&self.full_name)),
            ("repo_id", number(self.repo_id)),
            ("private", Json::bool(self.is_private)),
            ("on", words(&self.on)),
            ("made", ids(&self.made)),
            ("sent_ms", number(self.sent_ms)),
            ("lost", Json::bool(self.lost)),
            ("change", Json::text(change)),
            ("to", Json::bool(self.change.is_some_and(|(_, on)| on))),
            ("read_ms", self.read_ms.map_or_else(Json::null, number)),
            ("states", Json::list(self.states.iter().map(state_json))),
            ("problem", Json::text(&self.problem)),
        ]);
        kernel.put(&key(project), value.write())
    }

    /// The row of a repository. What was kept of another repository does not carry over.
    fn of(
        kernel: &dyn Kernel,
        project: &str,
        repository: &Published,
        on: &Chosen,
    ) -> Result<Row, Refusal> {
        let last = Row::load(kernel, project)?;
        let attempt = last.as_ref().map_or(0, |last| last.attempt);
        Ok(last
            .filter(|last| last.repo_id == repository.id)
            .unwrap_or(Row {
                attempt,
                phase: Phase::Over,
                full_name: repository.full_name.clone(),
                repo_id: repository.id,
                is_private: repository.is_private,
                on: on.clone(),
                made: BTreeMap::new(),
                sent_ms: 0,
                lost: false,
                change: None,
                read_ms: None,
                states: Vec::new(),
                problem: String::new(),
            }))
    }

    /// Notes, as a pass starts, whether an earlier request to make a ruleset has no answer,
    /// and when one of this pass may go out first. Inputs: whether this pass changes a rule
    /// and the clock.
    fn begin(&mut self, changes: bool, now_ms: u64) {
        self.lost = self.sent_ms != 0;
        if changes && !self.lost {
            self.sent_ms = now_ms.max(1);
        }
    }

    fn lost_ms(&self) -> Option<u64> {
        self.lost.then_some(self.sent_ms)
    }

    /// Keeps what a pass learned. Inputs: the kernel, the project, the pass's output, its code
    /// and when it ended. A pass that failed keeps the rules as they were read before.
    fn learn(
        &mut self,
        kernel: &mut dyn Kernel,
        project: &str,
        output: &Json,
        code: &str,
        ended_ms: u64,
    ) -> Result<(), Refusal> {
        self.phase = Phase::Over;
        self.change = None;
        self.problem = code.into();
        if output.field("made").is_some() {
            self.made = ids_of(output);
        }
        let told = output.field("checks").is_some() || !self.lost;
        if told && !flag(output, "unsure") {
            self.sent_ms = 0;
        }
        if let Some(checks) = output.field("checks") {
            let value = Json::object([("checks", checks.clone())]);
            kernel.put(&checks_key(project), value.write())?;
            self.is_private = flag(output, "private");
            self.on = chosen(&texts(output, "on"));
            self.states = states_of(output);
            self.read_ms = Some(ended_ms);
        }
        self.save(kernel, project)
    }
}

/// The rules of a project's repository as last read. Inputs: the kernel and the project.
/// Output: the repository, none while the project has none, its rules, the checks its CI named,
/// when they were read, whether a job on them is due and why the last one failed.
///
/// # Errors
///
/// `github_publish_project_invalid` or the kernel's refusal.
pub(crate) fn rules(kernel: &dyn Kernel, project: &str) -> Result<RuleReport, Refusal> {
    known(project)?;
    let mut report = RuleReport {
        full_name: None,
        is_private: false,
        rules: Vec::new(),
        checks: Vec::new(),
        read_ms: None,
        loading: false,
        problem: None,
    };
    let Some(repository) = published(kernel, project)? else {
        return Ok(report);
    };
    report.loading = repository.busy;
    report.is_private = repository.is_private;
    let row = Row::load(kernel, project)?.filter(|row| row.repo_id == repository.id);
    report.full_name = Some(repository.full_name);
    if let Some(row) = row {
        report.is_private = row.is_private;
        report.loading |= row.phase != Phase::Over;
        report.rules = row.states;
        report.read_ms = row.read_ms;
        report.problem = some(row.problem);
        let checks = stored(kernel, &checks_key(project))?.unwrap_or_else(Json::null);
        report.checks = texts(&checks, "checks");
    }
    Ok(report)
}

/// The repository whose rules may be read or changed now: the one this project's publish made.
fn target(kernel: &dyn Kernel, project: &str) -> Result<Published, Refusal> {
    known(project)?;
    let repository =
        published(kernel, project)?.ok_or_else(|| rejected("github_rules_not_published"))?;
    crate::publish::signed_in(kernel)?;
    match repository.busy {
        true => Err(rejected("github_publish_running")),
        false => Ok(repository),
    }
}

fn due(kernel: &mut dyn Kernel, project: &str, mut row: Row) -> Result<(), Refusal> {
    queued(kernel, QUEUE_KEY, project)?;
    row.attempt = row.attempt.saturating_add(1);
    row.phase = Phase::Queued;
    row.problem.clear();
    row.save(kernel, project)?;
    kernel.changed()
}

/// Queues the read of the rules. Inputs: the kernel and the project. Output: nothing; a job
/// already under way is left as it is.
///
/// # Errors
///
/// `github_rules_not_published`, `github_not_signed_in`, `github_publish_running`, or the
/// kernel's refusal.
pub(crate) fn load(kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
    let repository = target(kernel, project)?;
    let row = Row::of(kernel, project, &repository, &repository.rules)?;
    match row.phase {
        Phase::Over => due(kernel, project, row),
        _ => Ok(()),
    }
}

/// Queues the change of one rule. Inputs: the kernel, the project, the rule and whether it is
/// to be on. Output: nothing.
///
/// # Errors
///
/// As [`load`], `github_rule_unknown`, `github_rule_is_a_file` for the two rules a publish
/// writes as files, and `github_rules_busy` while another job on the rules is due.
pub(crate) fn set(
    kernel: &mut dyn Kernel,
    project: &str,
    rule: &str,
    on: bool,
) -> Result<(), Refusal> {
    let rule = Rule::of(rule).ok_or_else(|| rejected("github_rule_unknown"))?;
    if !rule.on_github() {
        return Err(rejected("github_rule_is_a_file"));
    }
    let repository = target(kernel, project)?;
    let mut row = Row::of(kernel, project, &repository, &repository.rules)?;
    if row.phase != Phase::Over {
        return Err(rejected("github_rules_busy"));
    }
    row.change = Some((rule, on));
    due(kernel, project, row)
}

/// Whether a job id is one of this file's. Input: the id.
pub(crate) fn owns(id: &str) -> bool {
    id.starts_with("rules.")
}

/// Starts the next waiting job. One left running by a host that stopped is run again: it sets
/// the same rule to the same place. Inputs: the kernel and the clock. Output: the job, none
/// while nothing waits.
pub(crate) fn take(kernel: &mut dyn Kernel, now_ms: u64) -> Result<Option<Work>, Refusal> {
    for project in queue(kernel, QUEUE_KEY)? {
        let row = Row::load(kernel, &project)?.filter(|row| row.phase != Phase::Over);
        let Some(mut row) = row else {
            unqueued(kernel, QUEUE_KEY, &project)?;
            continue;
        };
        row.phase = Phase::Running;
        row.begin(row.change.is_some(), now_ms);
        row.save(kernel, &project)?;
        return Ok(Some(Work {
            job: format!("rules.{}", row.attempt),
            project: Some(project),
        }));
    }
    Ok(None)
}

/// Goes over the rules of one repository: sets the ones asked for, then reads all of them back.
/// Output: the fields [`Row::learn`] keeps, and the code of a pass that did not end.
fn pass(
    kernel: &mut dyn Kernel,
    row: &Row,
    rules: &[Rule],
    on: Chosen,
    is_change: bool,
) -> (Option<String>, Json) {
    let mut pass = Pass::new(kernel, &row.full_name, row.made.clone(), row.lost_ms());
    let mut went = || {
        let mut facts = pass.look(row.repo_id)?;
        let mut set = BTreeMap::new();
        if !rules.is_empty() {
            set = pass.set(rules, on.clone())?;
            facts = pass.look(row.repo_id)?;
        }
        let seen = read(&mut pass, &facts)?;
        Ok::<_, String>((facts, set, seen))
    };
    let went = went();
    let (made, unsure) = pass.made();
    let kept = Json::object([("made", ids(&made)), ("unsure", Json::bool(unsure))]);
    let (facts, set, seen) = match went {
        Ok(went) => went,
        Err(code) => return (Some(code), kept),
    };
    let taken = set.values().all(super::State::is_applied);
    let keeps = if is_change && !taken { &row.on } else { &on };
    let states = seen.into_iter().map(|(rule, seen)| {
        let state = set.get(&rule);
        state_json(&shown(rule, after(seen, on.contains(&rule), state)))
    });
    let checks = facts.checks.iter().take(CHECKS_MAX);
    let kept = kept
        .with("private", Json::bool(facts.is_private))
        .with(
            "checks",
            Json::list(checks.map(|name| Json::text(&plain(name)))),
        )
        .with("on", words(keeps))
        .with("states", Json::list(states));
    (None, kept)
}

fn running(kernel: &dyn Kernel, job: &str, project: &str) -> Result<Option<Row>, Refusal> {
    let attempt = attempt_of(job, "rules");
    Ok(Row::load(kernel, project)?
        .filter(|row| Some(row.attempt) == attempt && row.phase == Phase::Running))
}

/// Runs a taken job. It writes nothing to the plugin's storage. Inputs: the kernel and the job.
/// Output: what it learned.
pub(crate) fn run(kernel: &mut dyn Kernel, work: Work) -> Result<Ended, Refusal> {
    let project = work.project.clone().unwrap_or_default();
    known(&project)?;
    let row = running(kernel, &work.job, &project)?;
    let of_publish = published(kernel, &project)?;
    let (code, output) = match (row, of_publish) {
        (Some(row), Some(repository)) if repository.id == row.repo_id => {
            match crate::publish::signed_in(kernel) {
                Err(refusal) => (Some(code_of(refusal)), Json::null()),
                Ok(account) if account.user_id != repository.user_id => {
                    (Some("github_publish_other_account".into()), Json::null())
                }
                Ok(_) => {
                    let mut on = row.on.clone();
                    let rules: Vec<Rule> = row.change.map(|(rule, _)| rule).into_iter().collect();
                    match row.change {
                        Some((rule, true)) => {
                            on.insert(rule);
                        }
                        Some((rule, false)) => {
                            on.remove(&rule);
                        }
                        None => {}
                    }
                    pass(kernel, &row, &rules, on, true)
                }
            }
        }
        _ => (Some(STALE.into()), Json::null()),
    };
    Ok(Ended {
        job: work.job,
        project: work.project,
        code,
        output: written(&output),
        ended_ms: 0,
    })
}

fn written(output: &Json) -> Vec<u8> {
    match output.is_null() {
        true => Vec::new(),
        false => output.write(),
    }
}

/// Records how a job ended. Inputs: the kernel and the ended job. Output: nothing, or the
/// refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    let project = ended.project.unwrap_or_default();
    known(&project)?;
    let Some(mut row) = running(kernel, &ended.job, &project)? else {
        return Ok(());
    };
    let output = match ended.output.is_empty() {
        true => Json::null(),
        false => json::read(&ended.output)?,
    };
    let code = ended.code.unwrap_or_default();
    row.learn(kernel, &project, &output, &code, ended.ended_ms)?;
    unqueued(kernel, QUEUE_KEY, &project)?;
    kernel.changed()
}

/// Notes that a publish goes over all the rules of its repository now. Inputs: the kernel, the
/// project, the repository and the clock.
pub(crate) fn starting(
    kernel: &mut dyn Kernel,
    project: &str,
    repository: &Published,
    now_ms: u64,
) -> Result<(), Refusal> {
    let mut row = Row::of(kernel, project, repository, &repository.rules)?;
    row.begin(true, now_ms);
    row.save(kernel, project)
}

/// Sets all the rules a publish was approved with, as the owner changed them since for this
/// repository, and reads them back. Inputs: the kernel, the project and the repository. Output: the code of a pass that did not end, and what
/// [`applied`] keeps.
pub(crate) fn apply(
    kernel: &mut dyn Kernel,
    project: &str,
    repository: &Published,
) -> Result<(Option<String>, Json), Refusal> {
    let row = Row::of(kernel, project, repository, &repository.rules)?;
    let every: Vec<Rule> = Rule::ALL.into_iter().map(|(rule, _)| rule).collect();
    Ok(pass(kernel, &row, &every, row.on.clone(), false))
}

/// Records what [`apply`] learned. Inputs: the kernel, the project, the repository, its output,
/// its code and when it ended.
pub(crate) fn applied(
    kernel: &mut dyn Kernel,
    project: &str,
    repository: &Published,
    (output, code): (&Json, &str),
    ended_ms: u64,
) -> Result<(), Refusal> {
    let mut row = Row::of(kernel, project, repository, &repository.rules)?;
    row.learn(kernel, project, output, code, ended_ms)
}
