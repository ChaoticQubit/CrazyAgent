use crate::gateway::host_refusals;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::{HostLog, StorageCaps};
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_workflow::{Answer, Caller, encode_answer, serve};
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::questions::{self as store, How};
use kernel_storage::state_log::{Appender, Draft};
use sdk::Refusal;
use sdk::generated::workflow::{self, Outcome};
use sdk::generated::{questions, workflow_graphs};
use sdk_host::{Bound, Providers};

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;

/// The one plugin that may ask and withdraw.
const WORKFLOW: &str = "workflow";

/// The plugin id questions events are logged under.
const EVENTS: &str = "questions";

/// The most bytes of the workflow name in an asker's name.
const WORKFLOW_NAME_BYTES_MAX: usize = 43;

/// The most bytes of the asker's task a question carries.
const ASKER_TASK_BYTES_MAX: usize = 256;

/// The host's record of one agent's task, by the project's id and the agent's.
pub type Tasks<'r> = &'r dyn Fn(&str, &str) -> Option<String>;

/// The most bytes of the owner's comment beside a picked option.
const COMMENT_BYTES_MAX: usize = 2048;

/// What parts the picked option from the owner's comment in the stored answer.
const COMMENT_PREFIX: &str = "\nComment: ";

const _: () = assert!(
    store::OPTION_BYTES_MAX + COMMENT_PREFIX.len() + COMMENT_BYTES_MAX <= store::ANSWER_BYTES_MAX
);

/// The store refusals a caller sees as its own input's, by code.
const REJECTED: [&str; 8] = [
    "questions_ask_invalid",
    "questions_text_invalid",
    "questions_asker_full",
    "questions_full",
    "questions_answer_invalid",
    "questions_not_found",
    "questions_bulk_invalid",
    "questions_page_invalid",
];

/// The switches of the host's own writes for an agent: no plugin is behind them, so none is
/// off.
#[cfg(unix)]
struct HostsOwn;

#[cfg(unix)]
impl Switches for HostsOwn {
    fn is_on(&self, _: &str) -> bool {
        true
    }
}

/// What settling a workflow run's question needs to finish the block the run waits on.
#[derive(Clone, Copy)]
pub struct Runs<'r> {
    pub grants: &'r Grants,
    pub switches: &'r dyn Switches,
    pub graphs: &'r dyn workflow_graphs::Provide,
}

/// The host's provider of `questions.*` inside one request. Every write goes through the
/// request's log, so a question's row, its event and the run's step are kept or lost
/// together: the caller commits the request only when the call succeeded.
pub struct QuestionsCaps<'l, 'a, 'c, 'r> {
    log: &'l HostLog<'a, 'c>,
    at_ms: u64,
    runs: Runs<'r>,
    tasks: Option<Tasks<'r>>,
}

impl<'l, 'a, 'c, 'r> QuestionsCaps<'l, 'a, 'c, 'r> {
    /// A provider over a request's log. Inputs: the log, the time its writes carry and
    /// what finishing a run's block needs. Output: the provider.
    pub fn new(log: &'l HostLog<'a, 'c>, at_ms: u64, runs: Runs<'r>) -> Self {
        Self {
            log,
            at_ms,
            runs,
            tasks: None,
        }
    }

    /// The provider with the agent records its listed questions are named from. Input: the
    /// lookup. Output: the provider.
    #[must_use]
    pub fn naming(mut self, tasks: Tasks<'r>) -> Self {
        self.tasks = Some(tasks);
        self
    }

    /// The first line of the recorded task of a question's agent, cut to what a question
    /// carries. Input: the question. Output: it, empty for another asker or no record.
    fn asker_task(&self, question: &store::Question) -> String {
        let recorded = question
            .asker
            .strip_prefix(store::AGENT_ASKER_PREFIX)
            .zip(self.tasks)
            .and_then(|(agent, tasks)| tasks(&question.project, agent))
            .unwrap_or_default();
        let line = recorded.trim_start().lines().next().unwrap_or_default();
        line[..line.floor_char_boundary(ASKER_TASK_BYTES_MAX)]
            .trim_end()
            .to_owned()
    }

    /// Runs one write on the request's log, or refuses `questions_read_only`. Input: the
    /// write. Output: its result, or the refusal.
    fn write<T>(
        &self,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, StorageError>,
    ) -> Result<T, Refusal> {
        if !self.log.writes() {
            return Err(rejected("questions_read_only"));
        }
        self.log.with(write).map_err(refusal)
    }

    /// Appends one questions event. Inputs: the appender, the kind and the body. Output:
    /// Ok, or the log's refusal.
    fn emit(
        &self,
        appender: &mut Appender<'a, 'c>,
        kind: &str,
        body: serde_json::Value,
    ) -> Result<(), StorageError> {
        let body = serde_json::to_vec(&body).expect("an id and names encode");
        appender.append_plugin(
            EVENTS,
            &Draft {
                aggregate: PLUGINS,
                kind,
                schema: 1,
                at_ms: self.at_ms,
                body: &body,
            },
        )?;
        Ok(())
    }

    /// The question with an id and its key, or `questions_not_found`. Input: the id.
    /// Output: them.
    fn found(&self, id: u64) -> Result<(store::Question, String), Refusal> {
        let found = store::find(self.log.tx(), id).map_err(refusal)?;
        found.ok_or_else(|| rejected("questions_not_found"))
    }

    /// Records how a pending question settled and emits `QuestionSettled`. Inputs: the
    /// question, read pending in this transaction, and how it settles. Output: Ok, or the
    /// refusal.
    fn record(&self, question: &store::Question, how: How) -> Result<(), Refusal> {
        let status = match how {
            How::Answer(_) => "answered",
            How::Dismiss | How::Close(_) => "dismissed",
        };
        self.write(|appender| {
            let tx = self.log.tx();
            let settled = store::settle(tx, question.id, question.version, how, self.at_ms)?;
            assert_eq!(
                settled,
                store::Settlement::Settled,
                "a pending question read in this transaction settles"
            );
            let body = serde_json::json!({
                "id": question.id, "project": question.project, "status": status,
            });
            self.emit(appender, "QuestionSettled", body)
        })
    }

    /// Settles a question read at `version` and finishes the block its run waits on, as the
    /// engine: done with the owner's answer, or refused with no output. A run that is gone
    /// or has moved on only gets the question settled. Inputs: the question, its key, the
    /// version the caller read, how it settles, the outcome and the block's output.
    /// Output: Settled, Stale when it was settled or changed since, or
    /// `questions_delivery_paused` while the run is paused, or the run's refusal; after a
    /// refusal the request must not commit.
    fn settle(
        &self,
        (question, key): &(store::Question, String),
        version: u64,
        how: How,
        outcome: Outcome,
        output: Vec<u8>,
    ) -> Result<questions::Settlement, Refusal> {
        if question.status != store::Status::Pending || question.version != version {
            return Ok(questions::Settlement::Stale);
        }
        if question.asker.starts_with(store::AGENT_ASKER_PREFIX) {
            self.record(question, how)?;
            return Ok(questions::Settlement::Settled);
        }
        let (run, step) = origin(&question.asker, key);
        let sink = HostEmits::bundled(self.log, self.at_ms);
        let gateway =
            Gateway::new(self.runs.grants, host_refusals(), self.runs.switches).with_emits(&sink);
        let storage = StorageCaps::new(self.log, self.at_ms);
        let providers = Providers {
            storage: &storage,
            workflow_graphs: self.runs.graphs,
            questions: self,
            ..Providers::NONE
        };
        gateway.bind_for(WORKFLOW, &workflow::BLOCK_DONE, |caller| {
            let host = Bound::new(caller, &providers);
            let block = waiting_block(&host, run, step)?;
            self.record(question, how)?;
            if let Some(block) = block {
                serve::block_done(
                    &host,
                    run,
                    step,
                    block,
                    None,
                    outcome,
                    output,
                    Caller::Engine,
                )
                .map_err(undelivered)?;
            }
            Ok(questions::Settlement::Settled)
        })
    }

    /// Dismisses one question, finishing its run's block as refused. Inputs: the id and the
    /// version the caller read. Output: as [`Self::settle`].
    fn dropped(&self, id: u64, version: u64, how: How) -> Result<questions::Settlement, Refusal> {
        let found = self.found(id)?;
        self.settle(&found, version, how, Outcome::Refused, Vec::new())
    }
}

/// The run and step a workflow question was asked for. Inputs: the asker the host stamped
/// and the key the ask was checked against. Output: the run and the step.
fn origin(asker: &str, key: &str) -> (u64, u32) {
    let asked = asker
        .strip_prefix(store::WORKFLOW_ASKER_PREFIX)
        .and_then(|rest| rest.split_once('.'))
        .and_then(|(run, _)| run.parse::<u64>().ok());
    let step = key
        .split_once('.')
        .and_then(|(_, step)| step.parse::<u32>().ok());
    asked
        .zip(step)
        .expect("only a checked workflow ask is stored")
}

/// The block a run waits on at `step`, or none when the run is gone or has moved on. Inputs:
/// the workflow plugin's host, the run and the step. Output: the block's name,
/// `questions_delivery_paused` while the run is paused, or the run's refusal.
fn waiting_block(host: &dyn sdk::Host, run: u64, step: u32) -> Result<Option<String>, Refusal> {
    match serve::status(host, run) {
        Ok(view) if view.paused.is_some() => Err(rejected("questions_delivery_paused")),
        Ok(view) => Ok(view.block.filter(|_| view.step == step)),
        Err(Refusal::Rejected { code }) if code == "workflow_run_unknown" => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// A refusal of the run after its question was recorded, as a `Failed` one, so a bulk
/// dismiss never tells it as one question's refusal and keeps the rest. Input: the refusal.
/// Output: it, as `Failed`.
fn undelivered(refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Rejected { code } => Refusal::Failed { code },
        other => other,
    }
}

/// A `Rejected` refusal of a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// Maps a store or log refusal to the caller's: an input's keeps its code, and any other is
/// `questions_store`, so no store text reaches a plugin. Input: the refusal. Output: the
/// SDK refusal.
fn refusal(error: StorageError) -> Refusal {
    match REJECTED.contains(&error.0.as_str()) {
        true => Refusal::Rejected { code: error.0 },
        false => Refusal::Failed {
            code: "questions_store".to_owned(),
        },
    }
}

/// The owner's answer: the words stored, the picked option then the comment, and what the
/// run's block takes. Inputs: the question, the picked option numbers and the comment.
/// Output: both, or
/// `questions_pick_required` for no pick, `questions_option_invalid` for more than one or
/// an unknown one, `questions_text_invalid` or `questions_answer_invalid` for the comment.
fn answer_words(
    question: &store::Question,
    picks: &[u16],
    comment: Option<&str>,
) -> Result<(String, Answer), Refusal> {
    let [pick] = picks else {
        return Err(rejected(match picks.is_empty() {
            true => "questions_pick_required",
            false => "questions_option_invalid",
        }));
    };
    let Some(option) = question.options.get(usize::from(*pick)) else {
        return Err(rejected("questions_option_invalid"));
    };
    let Some(comment) = comment else {
        let answer = Answer {
            pick: *pick,
            comment: None,
        };
        return Ok((option.clone(), answer));
    };
    let comment = plain_comment(comment, COMMENT_BYTES_MAX)?;
    let answer = Answer {
        pick: *pick,
        comment: Some(comment.to_owned()),
    };
    Ok((format!("{option}{COMMENT_PREFIX}{comment}"), answer))
}

/// The owner's typed words, trimmed. Inputs: the text and the most bytes it may be. Output:
/// it, or `questions_text_invalid` for hidden text and `questions_answer_invalid` for a
/// blank, long or control-bearing one.
fn plain_comment(comment: &str, max: usize) -> Result<&str, Refusal> {
    if ui::hidden_text(comment) {
        return Err(rejected("questions_text_invalid"));
    }
    let comment = comment.trim();
    let control = |c: char| c.is_control() && c != '\n' && c != '\t';
    if comment.is_empty() || comment.len() > max || comment.chars().any(control) {
        return Err(rejected("questions_answer_invalid"));
    }
    Ok(comment)
}

/// The words stored for an answer to an agent's question, of any kind: the picked options
/// one to a line, then the comment, or the owner's own words with no pick. Inputs: the
/// question, the picked option numbers and the comment. Output: the words, or
/// `questions_pick_required` for neither, `questions_option_invalid` for an unknown pick or
/// two on a single choice, or the comment's refusal.
fn agent_words(
    question: &store::Question,
    picks: &[u16],
    comment: Option<&str>,
) -> Result<String, Refusal> {
    if question.kind != store::Kind::Multi && picks.len() > 1 {
        return Err(rejected("questions_option_invalid"));
    }
    let mut picked: Vec<&str> = Vec::with_capacity(picks.len());
    for pick in picks {
        let option = question.options.get(usize::from(*pick));
        let option = option.ok_or_else(|| rejected("questions_option_invalid"))?;
        if picked.contains(&option.as_str()) {
            return Err(rejected("questions_option_invalid"));
        }
        picked.push(option);
    }
    match (picked.is_empty(), comment) {
        (true, None) => Err(rejected("questions_pick_required")),
        (true, Some(comment)) => plain_comment(comment, store::ANSWER_BYTES_MAX).map(str::to_owned),
        (false, None) => Ok(picked.join("\n")),
        (false, Some(comment)) => {
            let comment = plain_comment(comment, COMMENT_BYTES_MAX)?;
            Ok(format!("{}{COMMENT_PREFIX}{comment}", picked.join("\n")))
        }
    }
}

/// Logs the question an agent asked through its own tool, with its event. Inputs: the
/// request's log, the time, the asker the host stamped and the question. Output: its number,
/// or the store's refusal.
///
/// # Errors
///
/// `questions_read_only`, or the store's refusal of the question.
#[cfg(unix)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn agent_ask<'a, 'c>(
    log: &HostLog<'a, 'c>,
    at_ms: u64,
    asker: &str,
    ask: &store::NewQuestion,
) -> Result<u64, Refusal> {
    assert!(asker.starts_with(store::AGENT_ASKER_PREFIX));
    let none = Runs {
        grants: crate::gateway::bundled_grants(),
        switches: &HostsOwn,
        graphs: &crate::workflow_graphs::Graphs,
    };
    let caps = QuestionsCaps::new(log, at_ms, none);
    caps.write(|appender| {
        let id = store::ask(caps.log.tx(), asker, ask, at_ms)?;
        let body = serde_json::json!({ "id": id, "project": ask.project });
        caps.emit(appender, "QuestionAsked", body)?;
        Ok(id)
    })
}

/// Closes an agent's question that nobody will wait on again. Inputs: the request's log,
/// the time, the number and the version read pending, and why. Output: Ok, or the refusal.
///
/// # Errors
///
/// The store's refusal; a question already settled is left as it is.
#[cfg(unix)]
pub(crate) fn agent_close<'a, 'c>(
    log: &HostLog<'a, 'c>,
    at_ms: u64,
    id: u64,
    by: store::ClosedBy,
) -> Result<(), Refusal> {
    let none = Runs {
        grants: crate::gateway::bundled_grants(),
        switches: &HostsOwn,
        graphs: &crate::workflow_graphs::Graphs,
    };
    let caps = QuestionsCaps::new(log, at_ms, none);
    let (question, _) = caps.found(id)?;
    assert!(question.asker.starts_with(store::AGENT_ASKER_PREFIX));
    if question.status != store::Status::Pending {
        return Ok(());
    }
    caps.record(&question, How::Close(by))
}

/// The store's question as the capability's. Input: the store's. Output: the SDK's.
fn shown(question: store::Question, asker_task: String) -> questions::Question {
    questions::Question {
        id: question.id,
        project: question.project,
        asker: question.asker,
        asker_task,
        question: question.question,
        kind: match question.kind {
            store::Kind::Single => questions::QuestionKind::Single,
            store::Kind::Multi => questions::QuestionKind::Multi,
            store::Kind::Text => questions::QuestionKind::Text,
        },
        options: question.options,
        recommended: question.recommended,
        context: question.context,
        status: match question.status {
            store::Status::Pending => questions::QuestionStatus::Pending,
            store::Status::Answered => questions::QuestionStatus::Answered,
            store::Status::Dismissed => questions::QuestionStatus::Dismissed,
            store::Status::AnsweredInTerminal => questions::QuestionStatus::AnsweredInTerminal,
        },
        version: question.version,
        answer: question.answer,
        created: question.created,
        settled: question.settled,
        closed_by: question.closed_by.map(|by| match by {
            store::ClosedBy::Asker => questions::ClosedBy::Asker,
            store::ClosedBy::Replaced => questions::ClosedBy::Replaced,
            store::ClosedBy::RunEnded => questions::ClosedBy::RunEnded,
        }),
    }
}

impl questions::Provide for QuestionsCaps<'_, '_, '_, '_> {
    fn ask(&self, caller: &'static str, new: questions::NewQuestion) -> Result<u64, Refusal> {
        if caller != WORKFLOW {
            return Err(rejected("questions_ask_caller"));
        }
        let name = &new.workflow;
        let named = !name.is_empty()
            && name.len() <= WORKFLOW_NAME_BYTES_MAX
            && !name.chars().any(char::is_control);
        if !named {
            return Err(rejected("questions_ask_name"));
        }
        if new.kind != questions::QuestionKind::Single {
            return Err(rejected("questions_ask_invalid"));
        }
        let step = new
            .key
            .split_once('.')
            .and_then(|(_, step)| step.parse::<u32>().ok());
        if step.is_none_or(|step| new.key != format!("{}.{step}", new.run)) {
            return Err(rejected("questions_ask_invalid"));
        }
        let asker = format!("{}{}.{name}", store::WORKFLOW_ASKER_PREFIX, new.run);
        let ask = store::NewQuestion {
            project: new.project,
            key: new.key,
            question: new.question,
            kind: store::Kind::Single,
            options: new.options,
            recommended: new.recommended,
            context: new.context,
        };
        self.write(|appender| {
            let tx = self.log.tx();
            let before = store::pending_count(tx, &ask.project)?;
            let id = store::ask(tx, &asker, &ask, self.at_ms)?;
            if store::pending_count(tx, &ask.project)? > before {
                let body = serde_json::json!({ "id": id, "project": ask.project });
                self.emit(appender, "QuestionAsked", body)?;
            }
            Ok(id)
        })
    }

    fn withdraw(
        &self,
        caller: &'static str,
        id: u64,
        version: u64,
    ) -> Result<questions::Settlement, Refusal> {
        if caller != WORKFLOW {
            return Err(rejected("questions_ask_caller"));
        }
        self.dropped(id, version, How::Close(store::ClosedBy::Asker))
    }

    fn list(
        &self,
        _: &'static str,
        project: String,
        after: Option<u64>,
    ) -> Result<questions::QuestionPage, Refusal> {
        let page = store::page(self.log.tx(), &project, after).map_err(refusal)?;
        Ok(questions::QuestionPage {
            items: page
                .items
                .into_iter()
                .map(|question| {
                    let task = self.asker_task(&question);
                    shown(question, task)
                })
                .collect(),
            next: page.next,
        })
    }

    fn counts(
        &self,
        _: &'static str,
        after: Option<String>,
    ) -> Result<questions::CountPage, Refusal> {
        let page = store::counts(self.log.tx(), after.as_deref()).map_err(refusal)?;
        let counts = page
            .counts
            .into_iter()
            .map(|count| questions::PendingCount {
                project: count.project,
                pending: count.pending,
            });
        Ok(questions::CountPage {
            counts: counts.collect(),
            next: page.next,
        })
    }

    fn answer(
        &self,
        _: &'static str,
        id: u64,
        version: u64,
        picks: Vec<u16>,
        comment: Option<String>,
    ) -> Result<questions::Settlement, Refusal> {
        let found = self.found(id)?;
        if found.0.asker.starts_with(store::AGENT_ASKER_PREFIX) {
            let words = agent_words(&found.0, &picks, comment.as_deref())?;
            return self.settle(
                &found,
                version,
                How::Answer(words),
                Outcome::Done,
                Vec::new(),
            );
        }
        let (words, answer) = answer_words(&found.0, &picks, comment.as_deref())?;
        let output = encode_answer(&answer);
        self.settle(&found, version, How::Answer(words), Outcome::Done, output)
    }

    fn dismiss(
        &self,
        _: &'static str,
        id: u64,
        version: u64,
    ) -> Result<questions::Settlement, Refusal> {
        self.dropped(id, version, How::Dismiss)
    }

    fn dismiss_many(
        &self,
        caller: &'static str,
        items: Vec<questions::Read>,
    ) -> Result<questions::Dismissed, Refusal> {
        if items.is_empty() || items.len() > store::LISTED_MAX {
            return Err(rejected("questions_bulk_invalid"));
        }
        let mut told = questions::Dismissed {
            settled: Vec::new(),
            stale: Vec::new(),
            refused: Vec::new(),
        };
        for item in &items {
            match self.dismiss(caller, item.id, item.version) {
                Ok(questions::Settlement::Settled) => told.settled.push(item.id),
                Ok(questions::Settlement::Stale) => told.stale.push(item.id),
                Err(Refusal::Rejected { code }) => {
                    told.refused.push(questions::Refused { id: item.id, code });
                }
                Err(failed) => return Err(failed),
            }
        }
        let all = told.settled.len() + told.stale.len() + told.refused.len();
        assert_eq!(all, items.len(), "every id is told once");
        Ok(told)
    }
}
