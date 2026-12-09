//! `/chunky` grammar: root, subcommand, positionals and length values.
//!
//! Chunky's command has no long flags; every argument is positional, and radius
//! values accept the same `c` (16), `r` (512) and `k` (1000) suffixes as
//! `Input.tryDoubleSuffixed`. A leading `+` or `-` marks a relative radius.

use std::collections::BTreeSet;

use crate::{Error, Result};

/// Who ran the command. Players carry a position for a bare `/chunky center`.
#[derive(Debug, Clone, PartialEq)]
pub struct Sender {
    pub name: String,
    pub position: Option<(f64, f64)>,
    pub admin: bool,
    pub permissions: BTreeSet<String>,
}

impl Sender {
    pub fn console() -> Self {
        Self {
            name: "console".to_owned(),
            position: None,
            admin: true,
            permissions: BTreeSet::new(),
        }
    }

    pub fn player(name: impl Into<String>, x: f64, z: f64) -> Self {
        Self {
            name: name.into(),
            position: Some((x, z)),
            admin: false,
            permissions: BTreeSet::new(),
        }
    }

    pub fn grant(mut self, node: impl Into<String>) -> Self {
        self.permissions.insert(node.into());
        self
    }

    /// Whether this sender may run a permission node. Console and admins bypass
    /// the check; `*` and `chunky.admin` grant every command.
    pub fn allowed(&self, node: &str) -> bool {
        self.admin
            || self.permissions.contains("*")
            || self.permissions.contains("chunky.admin")
            || self.permissions.contains(node)
    }
}

impl Default for Sender {
    fn default() -> Self {
        Self::console()
    }
}

/// One parsed `/chunky` invocation.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRequest {
    pub command: String,
    pub sub: Option<String>,
    pub args: Vec<String>,
    pub sender: Sender,
}

impl CommandRequest {
    pub fn arg(&self, index: usize) -> Option<&str> {
        self.args.get(index).map(String::as_str)
    }

    /// The permission node guarding this subcommand.
    pub fn permission_node(&self) -> &'static str {
        match self.sub.as_deref() {
            Some("world") => "chunky.command.world",
            Some("shape") => "chunky.command.shape",
            Some("pattern") => "chunky.command.pattern",
            Some("center" | "centre") => "chunky.command.center",
            Some("radius") => "chunky.command.radius",
            Some("start") => "chunky.command.start",
            Some("pause") => "chunky.command.pause",
            Some("continue" | "resume") => "chunky.command.continue",
            Some("cancel") => "chunky.command.cancel",
            Some("progress" | "status") => "chunky.command.progress",
            Some("trim") => "chunky.command.trim",
            Some("quiet") => "chunky.command.quiet",
            Some("silent") => "chunky.command.silent",
            _ => "chunky.command.help",
        }
    }
}

/// A radius value, possibly relative to the current selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Length {
    /// `Some(1)` for `+10`, `Some(-1)` for `-10`, `None` for an absolute value.
    pub relative: Option<i8>,
    /// The magnitude, suffixes already applied.
    pub value: f64,
}

/// Parses a raw request with a console sender.
pub fn parse(input: &[String]) -> Result<CommandRequest> {
    parse_with_sender(input, Sender::console())
}

/// Parses a raw request. `input` starts with the root command, with or without
/// a leading `/`; the next token is the subcommand and the rest are arguments.
pub fn parse_with_sender(input: &[String], sender: Sender) -> Result<CommandRequest> {
    let Some(root) = input.first() else {
        return Err(Error::InvalidArgument("expected a command".to_owned()));
    };
    let command = root.trim_start_matches('/').to_ascii_lowercase();
    if command.is_empty() {
        return Err(Error::InvalidArgument("expected a command name".to_owned()));
    }

    let mut rest = input[1..].iter();
    let sub = match rest.next() {
        Some(token) if !token.is_empty() => Some(token.to_ascii_lowercase()),
        _ => None,
    };
    let args = rest.cloned().collect();

    Ok(CommandRequest {
        command,
        sub,
        args,
        sender,
    })
}

/// Parses `500`, `1.5k`, `-2c`, `+1r` into a [`Length`].
pub fn parse_length(raw: &str) -> Option<Length> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (relative, magnitude) = match trimmed.as_bytes()[0] {
        b'+' => (Some(1), &trimmed[1..]),
        b'-' => (Some(-1), &trimmed[1..]),
        _ => (None, trimmed),
    };
    if magnitude.is_empty() {
        return None;
    }

    let (number, factor) = match magnitude.chars().next_back() {
        Some(suffix) if suffix.is_ascii_alphabetic() => {
            let factor = match suffix.to_ascii_lowercase() {
                'c' => 16.0,
                'r' => 512.0,
                'k' => 1000.0,
                _ => return None,
            };
            (&magnitude[..magnitude.len() - suffix.len_utf8()], factor)
        }
        _ => (magnitude, 1.0),
    };
    let value: f64 = number.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = value * factor;
    if !scaled.is_finite() {
        return None;
    }
    Some(Length {
        relative,
        value: scaled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_root_and_subcommand() {
        let request = parse(&args(&["chunky", "shape", "circle"])).unwrap();
        assert_eq!(request.command, "chunky");
        assert_eq!(request.sub.as_deref(), Some("shape"));
        assert_eq!(request.args, vec!["circle".to_owned()]);
        assert_eq!(request.sender, Sender::console());
    }

    #[test]
    fn strips_leading_slash_and_lowercases_subcommand() {
        let request = parse(&args(&["/Chunky", "RADIUS", "1000"])).unwrap();
        assert_eq!(request.command, "chunky");
        assert_eq!(request.sub.as_deref(), Some("radius"));
    }

    #[test]
    fn bare_root_has_no_subcommand() {
        let request = parse(&args(&["chunky"])).unwrap();
        assert_eq!(request.sub, None);
        assert!(request.args.is_empty());
    }

    #[test]
    fn empty_input_errors() {
        assert!(parse(&[]).is_err());
        assert!(parse(&args(&["/"])).is_err());
    }

    #[test]
    fn keeps_argument_case_and_order() {
        let request = parse(&args(&["chunky", "world", "Minecraft:Overworld"])).unwrap();
        assert_eq!(request.args, vec!["Minecraft:Overworld".to_owned()]);
        assert_eq!(request.arg(1), None);
    }

    #[test]
    fn length_suffixes_scale() {
        assert_eq!(parse_length("500").unwrap().value, 500.0);
        assert_eq!(parse_length("1k").unwrap().value, 1000.0);
        assert_eq!(parse_length("2c").unwrap().value, 32.0);
        assert_eq!(parse_length("1.5r").unwrap().value, 768.0);
        assert_eq!(parse_length("1.5K").unwrap().value, 1500.0);
    }

    #[test]
    fn length_relative_signs() {
        assert_eq!(parse_length("+10").unwrap().relative, Some(1));
        assert_eq!(parse_length("-10").unwrap().relative, Some(-1));
        assert_eq!(parse_length("10").unwrap().relative, None);
        assert_eq!(parse_length("-1k").unwrap().value, 1000.0);
    }

    #[test]
    fn length_rejects_garbage_and_negatives() {
        assert!(parse_length("").is_none());
        assert!(parse_length("+").is_none());
        assert!(parse_length("soon").is_none());
        assert!(parse_length("10m").is_none());
        assert!(parse_length("10-").is_none());
    }

    #[test]
    fn length_rejects_suffix_overflow() {
        assert!(parse_length("1e308k").is_none());
        assert!(parse_length("1e308r").is_none());
        assert!(parse_length("1e308").is_some());
    }

    #[test]
    fn permission_nodes_follow_the_canonical_subcommand() {
        let request = parse(&args(&["chunky", "centre", "1", "2"])).unwrap();
        assert_eq!(request.permission_node(), "chunky.command.center");
        let request = parse(&args(&["chunky", "status"])).unwrap();
        assert_eq!(request.permission_node(), "chunky.command.progress");
        let request = parse(&args(&["chunky"])).unwrap();
        assert_eq!(request.permission_node(), "chunky.command.help");
    }

    #[test]
    fn senders_check_admin_and_wildcard_grants() {
        let player = Sender::player("Bob", 0.0, 0.0);
        assert!(!player.allowed("chunky.command.world"));
        assert!(
            player
                .clone()
                .grant("chunky.command.world")
                .allowed("chunky.command.world")
        );
        assert!(
            player
                .clone()
                .grant("chunky.admin")
                .allowed("chunky.command.trim")
        );
        assert!(player.grant("*").allowed("chunky.command.start"));
        assert!(Sender::console().allowed("chunky.command.start"));
    }
}
