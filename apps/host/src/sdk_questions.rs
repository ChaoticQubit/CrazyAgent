use crate::sdk_storage::HostLog;
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::questions::{self as store, How};
use kernel_storage::state_log::{Appender, Draft};
use sdk::Refusal;
use sdk::generated::questions;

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

/// The host's provider of `questions.*` inside one request. Every write goes through the
/// request's log, so a question's row and its event are kept or lost together.
pub struct QuestionsCaps<'l, 'a, 'c> {
    log: &'l HostLog<'a, 'c>,
    at_ms: u64,
}

impl<'l, 'a, 'c> QuestionsCaps<'l, 'a, 'c> {
    /// A provider over a request's log. Inputs: the log and the time its writes carry.
    /// Output: the provider.
    pub fn new(log: &'l HostLog<'a, 'c>, at_ms: u64) -> Self {
        Self { log, at_ms }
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

    /// The question with an id, or `questions_not_found`. Input: the id. Output: it.
    fn found(&self, id: u64) -> Result<store::Question, Refusal> {
        let found = store::find(self.log.tx(), id).map_err(refusal)?;
        let Some((question, _)) = found else {
            return Err(rejected("questions_not_found"));
        };
        Ok(question)
    }

    /// Settles a pending question read at `version` and emits `QuestionSettled`. Inputs: the
    /// question, the version the caller read and how it settles. Output: Settled, or Stale
    /// when it was settled or changed since, or the refusal.
    fn settle(
        &self,
        question: &store::Question,
        version: u64,
        how: How,
    ) -> Result<questions::Settlement, Refusal> {
        if question.status != store::Status::Pending || question.version != version {
            return Ok(questions::Settlement::Stale);
        }
        let status = match how {
            How::Answer(_) => "answered",
            How::Dismiss | How::Close(_) => "dismissed",
        };
        let settled = self.write(|appender| {
            let tx = self.log.tx();
            let settled = store::settle(tx, question.id, version, how, self.at_ms)?;
            assert_eq!(
                settled,
                store::Settlement::Settled,
                "a pending question read in this transaction settles"
            );
            let body = serde_json::json!({
                "id": question.id, "project": question.project, "status": status,
            });
            self.emit(appender, "QuestionSettled", body)
        });
        settled.map(|()| questions::Settlement::Settled)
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

/// The words stored as the owner's answer: the picked option, then the comment. Inputs:
/// the question, the picked option numbers and the comment. Output: the words, or
/// `questions_pick_required` for no pick, `questions_option_invalid` for more than one or
/// an unknown one, `questions_text_invalid` or `questions_answer_invalid` for the comment.
fn answer_words(
    question: &store::Question,
    picks: &[u16],
    comment: Option<&str>,
) -> Result<String, Refusal> {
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
        return Ok(option.clone());
    };
    if ui::hidden_text(comment) {
        return Err(rejected("questions_text_invalid"));
    }
    let comment = comment.trim();
    let control = |c: char| c.is_control() && c != '\n' && c != '\t';
    if comment.is_empty() || comment.len() > COMMENT_BYTES_MAX || comment.chars().any(control) {
        return Err(rejected("questions_answer_invalid"));
    }
    Ok(format!("{option}{COMMENT_PREFIX}{comment}"))
}

/// The store's question as the capability's. Input: the store's. Output: the SDK's.
fn shown(question: store::Question) -> questions::Question {
    questions::Question {
        id: question.id,
        project: question.project,
        asker: question.asker,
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

impl questions::Provide for QuestionsCaps<'_, '_, '_> {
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
        let question = self.found(id)?;
        if !question.asker.starts_with(store::WORKFLOW_ASKER_PREFIX) {
            return Err(rejected("questions_not_found"));
        }
        self.settle(&question, version, How::Close(store::ClosedBy::Asker))
    }

    fn list(
        &self,
        _: &'static str,
        project: String,
        after: Option<u64>,
    ) -> Result<questions::QuestionPage, Refusal> {
        let page = store::page(self.log.tx(), &project, after).map_err(refusal)?;
        Ok(questions::QuestionPage {
            items: page.items.into_iter().map(shown).collect(),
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
        let question = self.found(id)?;
        let words = answer_words(&question, &picks, comment.as_deref())?;
        self.settle(&question, version, How::Answer(words))
    }

    fn dismiss(
        &self,
        _: &'static str,
        id: u64,
        version: u64,
    ) -> Result<questions::Settlement, Refusal> {
        let question = self.found(id)?;
        self.settle(&question, version, How::Dismiss)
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
