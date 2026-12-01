#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::message_rows::{self, Message, NewMessage, Party, Receipt};

/// Sends one message through the host. Inputs: the bound host, the message and the time
/// in ms. Output: its id, or the bus refusal.
pub fn send(host: &dyn sdk::Host, message: NewMessage, now: u64) -> Result<u64, Refusal> {
    message_rows::send(host, message, now)
}

/// Answers one message through the host. Inputs: the bound host, who answers, the message,
/// the text and the time in ms. Output: the answer's id, or the bus refusal.
pub fn reply(
    host: &dyn sdk::Host,
    by: Party,
    message: u64,
    body: String,
    now: u64,
) -> Result<u64, Refusal> {
    message_rows::reply(host, by, message, body, now)
}

/// Ends one open message through the host. Inputs: the bound host, the message and the
/// time in ms. Output: whether it ended, or the bus refusal.
pub fn withdraw(host: &dyn sdk::Host, message: u64, now: u64) -> Result<bool, Refusal> {
    message_rows::withdraw(host, message, now)
}

/// Lists the messages waiting for one agent. Inputs: the bound host, the agent and the
/// most to list. Output: the messages, or the bus refusal.
pub fn pending(host: &dyn sdk::Host, agent: u64, limit: u16) -> Result<Vec<Message>, Refusal> {
    message_rows::pending(host, agent, limit)
}

/// Lists the messages one agent has not read. Inputs: the bound host, the agent and the
/// most to list. Output: the messages, or the bus refusal.
pub fn unread(host: &dyn sdk::Host, agent: u64, limit: u16) -> Result<Vec<Message>, Refusal> {
    message_rows::unread(host, agent, limit)
}

/// Lists the messages one agent's current turn has not seen. Inputs: the bound host, the
/// agent, the turn start in ms and the most to list. Output: the messages, or the bus
/// refusal.
pub fn unseen(
    host: &dyn sdk::Host,
    agent: u64,
    started: u64,
    limit: u16,
) -> Result<Vec<Message>, Refusal> {
    message_rows::unseen(host, agent, started, limit)
}

/// Lists the messages one agent sent, newest first. Inputs: the bound host, the agent and
/// the most to list. Output: the messages, or the bus refusal.
pub fn outbox(host: &dyn sdk::Host, agent: u64, limit: u16) -> Result<Vec<Message>, Refusal> {
    message_rows::outbox(host, agent, limit)
}

/// Moves one message's receipt forward. Inputs: the bound host, the message, the receipt
/// and the time in ms. Output: nothing, or the bus refusal.
pub fn mark(host: &dyn sdk::Host, message: u64, receipt: Receipt, now: u64) -> Result<(), Refusal> {
    message_rows::mark(host, message, receipt, now)
}

/// Reads one message. Inputs: the bound host and the id. Output: the message, or the bus
/// refusal.
pub fn message(host: &dyn sdk::Host, id: u64) -> Result<Message, Refusal> {
    message_rows::message(host, id)
}

/// Puts a stopped agent's unread mail back to Sent. Inputs: the bound host, the agent and
/// the time in ms. Output: how many moved, or the bus refusal.
pub fn requeue_dead(host: &dyn sdk::Host, agent: u64, now: u64) -> Result<u32, Refusal> {
    message_rows::requeue_dead(host, agent, now)
}

/// Names the turn a delivery put messages into. Inputs: the bound host, the messages and
/// the turn id. Output: nothing, or the bus refusal.
pub fn delivered_into(
    host: &dyn sdk::Host,
    carried: Vec<u64>,
    turn: String,
) -> Result<(), Refusal> {
    message_rows::delivered_into(host, carried, turn)
}

/// Puts back one message an aborted turn dropped. Inputs: the bound host, the message, the
/// agent, the turn id and the time in ms. Output: nothing, or the bus refusal.
pub fn requeue_aborted(
    host: &dyn sdk::Host,
    id: u64,
    agent: u64,
    turn: String,
    now: u64,
) -> Result<(), Refusal> {
    message_rows::requeue_aborted(host, id, agent, turn, now)
}
