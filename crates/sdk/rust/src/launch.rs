//! What a launch gives an agent beyond its words and instructions, gathered from plugins.
//! These types never cross the wire.

use alloc::string::String;
use alloc::vec::Vec;

/// Who an agent is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Agent,
    Workflow,
}

/// The launch a contribution is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked<'a> {
    pub project: &'a str,
    pub harness: &'a str,
    pub role: Role,
}

/// How a server is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    Command { program: String, args: Vec<String> },
    Url(String),
}

/// A key of a server: the variable a command is given it in or the header an address is
/// sent it in, and the name its value is stored under, none when the owner has not saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub kept: Option<String>,
}

/// An MCP server. `secrets` holds names only, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub runs: Runs,
    pub secrets: Vec<Key>,
}

/// A tool switched off on one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOff {
    pub server: String,
    pub tool: String,
}

/// A folder in the host's own store, never a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderId(pub String);

/// A skill, by its name, its one line and its stored folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub line: String,
    pub folder: FolderId,
}

/// A command the harness runs on an event, from its stored folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub event: String,
    pub matcher: Option<String>,
    pub command: String,
    pub timeout: Option<u32>,
    pub folder: FolderId,
}

/// A part added to the end of an agent's instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub text: String,
}

/// Everything plugins give one launch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bundle {
    pub servers: Vec<Server>,
    pub off: Vec<ToolOff>,
    pub skills: Vec<Skill>,
    pub hooks: Vec<Hook>,
    pub sections: Vec<Section>,
}
