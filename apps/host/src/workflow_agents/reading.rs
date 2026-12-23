use sdk::generated::agents::AgentOutput;

use super::bindings::End;

/// The most bytes of one line of a harness's output.
pub(super) const LINE_BYTES_MAX: usize = 1024 * 1024;

/// The most bytes of a reply that is kept.
pub(super) const REPLY_BYTES_MAX: usize = 64 * 1024;

/// How far a harness's output has been read, and its unfinished line.
#[derive(Default)]
pub(super) struct Reading {
    pub(super) from: u64,
    line: Vec<u8>,
}

impl Reading {
    /// Takes the next piece of output. Output: how the run ended, once its result line or
    /// its exit shows it. Lost output and an oversized line end it as failed.
    pub(super) fn take(&mut self, output: &AgentOutput) -> Option<End> {
        if output.dropped > 0 {
            return Some(failed("workflow_agent_output_lost"));
        }
        self.from = output.next;
        for byte in &output.data {
            if *byte != b'\n' {
                if self.line.len() == LINE_BYTES_MAX {
                    return Some(failed("workflow_agent_output_too_long"));
                }
                self.line.push(*byte);
                continue;
            }
            let end = result(&self.line);
            self.line.clear();
            if end.is_some() {
                return end;
            }
        }
        output
            .ended
            .then(|| failed("workflow_agent_ended_without_a_result"))
    }
}

pub(super) fn failed(code: &str) -> End {
    End::Failed(code.to_owned())
}

/// What a line says when it is the harness's result message.
fn result(line: &[u8]) -> Option<End> {
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    if value.get("type")?.as_str()? != "result" {
        return None;
    }
    let ok = value.get("subtype").and_then(|one| one.as_str()) == Some("success")
        && value.get("is_error").and_then(|one| one.as_bool()) != Some(true);
    if !ok {
        return Some(failed("workflow_agent_reported_an_error"));
    }
    let reply = value
        .get("result")
        .and_then(|one| one.as_str())
        .unwrap_or("");
    let mut cut = reply.len().min(REPLY_BYTES_MAX);
    while !reply.is_char_boundary(cut) {
        cut -= 1;
    }
    Some(End::Replied(reply[..cut].to_owned()))
}
