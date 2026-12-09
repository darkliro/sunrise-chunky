//! The `/chunky` command surface: parsing, replies and routing.

use crate::engine::ChunkyEngine;

pub mod parse;
pub mod router;

pub use parse::{CommandRequest, Length, Sender, parse, parse_length, parse_with_sender};

/// The result of one command. The host renders the lines in chat or the console.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandReply {
    pub lines: Vec<String>,
}

impl CommandReply {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn line(&mut self, text: impl Into<String>) -> &mut Self {
        self.lines.push(text.into());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// The subcommand list shown by `/chunky` and `/chunky help`.
pub const USAGE: &str = "Usage: /chunky <world|shape|center|radius|pattern|start|pause|continue|cancel|progress|trim|quiet|silent>";

/// Routes one parsed request against the engine.
pub fn dispatch(engine: &mut ChunkyEngine, request: &CommandRequest, now_ms: u64) -> CommandReply {
    router::dispatch(engine, request, now_ms)
}
