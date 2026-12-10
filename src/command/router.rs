//! `/chunky` routing. One function per subcommand, no world access.

use crate::command::parse::{CommandRequest, Length, parse_length};
use crate::command::{CommandReply, USAGE};
use crate::engine::ChunkyEngine;
use crate::format;
use crate::shape::{PatternKind, ShapeKind};
use crate::task::TaskState;

/// Routes one request. Unknown subcommands answer with the usage block.
pub fn dispatch(engine: &mut ChunkyEngine, request: &CommandRequest, now_ms: u64) -> CommandReply {
    let mut reply = CommandReply::new();
    let sub = request
        .sub
        .as_deref()
        .unwrap_or("help")
        .to_ascii_lowercase();
    let node = request.permission_node();
    if node != "chunky.command.help" && !request.sender.allowed(node) {
        reply.line(format!("Permission denied: {node}."));
        return reply;
    }
    match sub.as_str() {
        "" | "help" => help(&mut reply),
        "world" => world(engine, request, &mut reply),
        "shape" => shape(engine, request, &mut reply),
        "pattern" => pattern(engine, request, &mut reply),
        "center" | "centre" => center(engine, request, &mut reply),
        "radius" => radius(engine, request, &mut reply),
        "start" => start(engine, request, now_ms, &mut reply),
        "pause" => pause(engine, now_ms, &mut reply),
        "continue" | "resume" => resume(engine, now_ms, &mut reply),
        "cancel" => cancel(engine, now_ms, &mut reply),
        "progress" | "status" => progress(engine, now_ms, &mut reply),
        "trim" => trim(engine, &mut reply),
        "quiet" => quiet(engine, request, &mut reply),
        "silent" => silent(engine, request, &mut reply),
        _ => {
            reply.line(format!("Unknown subcommand '{sub}'."));
            help(&mut reply);
        }
    }
    reply
}

fn help(reply: &mut CommandReply) {
    reply.line(USAGE);
    reply.line("  world [name]             show or set the target world");
    reply.line(
        "  shape [name]             square, circle, ellipse, rectangle, diamond, star, triangle, pentagon, hexagon",
    );
    reply.line("  center [x z]             set the centre in blocks (default: the sender)");
    reply.line("  radius [r] | [rx rz]     radii in blocks; +/- is relative, c/r/k suffixes");
    reply.line("  pattern [name]           loop, concentric, spiral, ring, strip");
    reply.line("  start [world] [shape]    start pre-generating the selection");
    reply.line("  pause | continue | cancel");
    reply.line("  progress                 chunks done, rate and ETA");
    reply.line("  trim                     delete chunks outside the shape");
    reply.line("  quiet [seconds]          progress broadcast interval");
    reply.line("  silent [on|off]          suppress progress messages");
}

fn world(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    let name = request.args.join(" ");
    if name.trim().is_empty() {
        reply.line(format!("World: {}", engine.selection().world));
        return;
    }
    match engine.set_world(name) {
        Ok(()) => {
            reply.line(format!("World set to '{}'.", engine.selection().world));
        }
        Err(error) => error_line(reply, error),
    }
}

fn shape(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    let Some(name) = request.arg(0) else {
        let names: Vec<_> = ShapeKind::ALL.iter().map(|shape| shape.as_str()).collect();
        reply.line(format!(
            "Shape: {} ({})",
            engine.selection().shape,
            names.join(", ")
        ));
        return;
    };
    match name.parse::<ShapeKind>() {
        Ok(shape) => {
            engine.set_shape(shape);
            reply.line(format!("Shape set to '{shape}'."));
        }
        Err(error) => error_line(reply, error),
    }
}

fn pattern(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    let Some(name) = request.arg(0) else {
        let names: Vec<_> = PatternKind::ALL
            .iter()
            .map(|pattern| pattern.as_str())
            .collect();
        reply.line(format!(
            "Pattern: {} ({})",
            engine.selection().pattern,
            names.join(", ")
        ));
        return;
    };
    match name.parse::<PatternKind>() {
        Ok(pattern) => {
            engine.set_pattern(pattern);
            reply.line(format!("Pattern set to '{pattern}'."));
        }
        Err(error) => error_line(reply, error),
    }
}

fn center(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    let selection = engine.selection();
    let (x, z) = (selection.center_x, selection.center_z);
    if request.args.is_empty() {
        if let Some((px, pz)) = request.sender.position {
            match engine.set_center(px, pz) {
                Ok(()) => {
                    reply.line(format!(
                        "Centre set to {}, {}.",
                        format::number(px),
                        format::number(pz)
                    ));
                }
                Err(error) => error_line(reply, error),
            }
        } else {
            reply.line(format!(
                "Centre: {}, {} (give <x> <z> or run as a player)",
                format::number(x),
                format::number(z)
            ));
        }
        return;
    }
    if request.args.len() != 2 {
        reply.line("Usage: /chunky center <x> <z>");
        return;
    }
    let Some(x) = request.arg(0).and_then(parse_length) else {
        reply.line("Usage: /chunky center <x> <z>");
        return;
    };
    let Some(z) = request.arg(1).and_then(parse_length) else {
        reply.line("Usage: /chunky center <x> <z>");
        return;
    };
    match engine.set_center(signed(x), signed(z)) {
        Ok(()) => {
            reply.line(format!(
                "Centre set to {}, {}.",
                format::number(signed(x)),
                format::number(signed(z))
            ));
        }
        Err(error) => error_line(reply, error),
    }
}

/// Centre coordinates use a leading sign as part of the number, not as a delta.
fn signed(length: Length) -> f64 {
    match length.relative {
        Some(sign) => f64::from(sign) * length.value,
        None => length.value,
    }
}

fn radius(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    if request.args.is_empty() {
        let selection = engine.selection();
        let (cx, cz) = selection.radius_chunks();
        if selection.radius_x == selection.radius_z {
            reply.line(format!(
                "Radius: {} blocks ({} chunks)",
                format::number(selection.radius_x),
                cx
            ));
        } else {
            reply.line(format!(
                "Radii: {} x {} blocks ({} x {} chunks)",
                format::number(selection.radius_x),
                format::number(selection.radius_z),
                cx,
                cz
            ));
        }
        return;
    }
    if request.args.len() > 2 {
        reply.line("Usage: /chunky radius <radius> | <radiusX> <radiusZ>");
        return;
    }
    let current = engine.selection().clone();
    let Some(radius_x) = request
        .arg(0)
        .and_then(parse_length)
        .and_then(|length| resolve(length, current.radius_x))
    else {
        reply.line("Usage: /chunky radius <radius> | <radiusX> <radiusZ>");
        return;
    };
    let radius_z = match request.arg(1) {
        Some(raw) => match parse_length(raw).and_then(|length| resolve(length, current.radius_z)) {
            Some(value) => value,
            None => {
                reply.line("Usage: /chunky radius <radius> | <radiusX> <radiusZ>");
                return;
            }
        },
        None => radius_x,
    };
    match engine.set_radius(radius_x, radius_z) {
        Ok(()) => {
            let (cx, cz) = engine.selection().radius_chunks();
            if radius_x == radius_z {
                reply.line(format!(
                    "Radius set to {} blocks ({} chunks).",
                    format::number(radius_x),
                    cx
                ));
            } else {
                reply.line(format!(
                    "Radii set to {} x {} blocks ({} x {} chunks).",
                    format::number(radius_x),
                    format::number(radius_z),
                    cx,
                    cz
                ));
            }
        }
        Err(error) => error_line(reply, error),
    }
}

fn resolve(length: Length, current: f64) -> Option<f64> {
    let value = match length.relative {
        Some(sign) => current + f64::from(sign) * length.value,
        None => length.value,
    };
    value.is_finite().then_some(value)
}

fn start(
    engine: &mut ChunkyEngine,
    request: &CommandRequest,
    now_ms: u64,
    reply: &mut CommandReply,
) {
    if request.args.len() > 2 {
        reply.line("Usage: /chunky start [world] [shape]");
        return;
    }
    if let Some(world) = request.arg(0)
        && let Err(error) = engine.set_world(world)
    {
        error_line(reply, error);
        return;
    }
    if let Some(name) = request.arg(1) {
        match name.parse::<ShapeKind>() {
            Ok(shape) => engine.set_shape(shape),
            Err(error) => {
                error_line(reply, error);
                return;
            }
        }
    }
    match engine.start_task(now_ms) {
        Ok(()) => {
            let selection = engine.selection();
            let total = engine.task().map_or(0, |task| task.total());
            reply.line(format!(
                "Started generating '{}' ({} / {}) centred at {}, {} with radius {} blocks: {} chunks.",
                selection.world,
                selection.shape,
                selection.pattern,
                format::number(selection.center_x),
                format::number(selection.center_z),
                format::number(selection.radius_x),
                total
            ));
        }
        Err(error) => error_line(reply, error),
    }
}

fn pause(engine: &mut ChunkyEngine, now_ms: u64, reply: &mut CommandReply) {
    match engine.pause_task(now_ms) {
        Ok(()) => match engine.task() {
            Some(task) => {
                let progress = task.progress_at(now_ms);
                reply.line(format!(
                    "Paused '{}' at {}.",
                    task.selection().world,
                    format::percent(progress.percent)
                ));
            }
            None => {
                reply.line("Paused.");
            }
        },
        Err(error) => error_line(reply, error),
    }
}

fn resume(engine: &mut ChunkyEngine, now_ms: u64, reply: &mut CommandReply) {
    match engine.resume_task(now_ms) {
        Ok(()) => match engine.task() {
            Some(task) => {
                let progress = task.progress_at(now_ms);
                reply.line(format!(
                    "Resumed '{}' from {}.",
                    task.selection().world,
                    format::percent(progress.percent)
                ));
            }
            None => {
                reply.line("Resumed.");
            }
        },
        Err(error) => error_line(reply, error),
    }
}

fn cancel(engine: &mut ChunkyEngine, now_ms: u64, reply: &mut CommandReply) {
    if let Err(error) = engine.cancel_task(now_ms) {
        error_line(reply, error);
        return;
    }
    if let Some(task) = engine.task() {
        let progress = task.progress_at(now_ms);
        reply.line(format!(
            "Cancelled '{}' at {}.",
            task.selection().world,
            format::percent(progress.percent)
        ));
    }
}

fn progress(engine: &ChunkyEngine, now_ms: u64, reply: &mut CommandReply) {
    let Some(task) = engine.task() else {
        reply.line("No generation task is running.");
        return;
    };
    let progress = task.progress_at(now_ms);
    reply.line(format!("World: {}", task.selection().world));
    reply.line(format!(
        "Progress: {} ({} / {} chunks)",
        format::percent(progress.percent),
        progress.completed,
        progress.total
    ));
    let eta = progress
        .eta_seconds
        .map(|seconds| format!(", ETA: {}", format::duration(seconds)))
        .unwrap_or_default();
    reply.line(format!(
        "Rate: {}{eta}",
        format::rate(progress.chunks_per_second)
    ));
    reply.line(format!(
        "Elapsed: {}",
        format::duration(progress.elapsed_seconds)
    ));
    if task.state() == TaskState::Paused {
        reply.line("State: paused");
    } else if task.state() == TaskState::Cancelled {
        reply.line("State: cancelled");
    }
}

fn trim(engine: &ChunkyEngine, reply: &mut CommandReply) {
    match engine.trim_plan() {
        Ok(plan) => {
            reply.line(format!(
                "Would trim {} chunks outside {} in '{}' ({} kept).",
                plan.outside, plan.shape, plan.world, plan.inside
            ));
        }
        Err(error) => error_line(reply, error),
    }
}

fn quiet(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    let Some(raw) = request.arg(0) else {
        reply.line(format!("Quiet interval: {}s.", engine.quiet_seconds()));
        return;
    };
    if request.args.len() != 1 {
        reply.line("Usage: /chunky quiet <seconds>");
        return;
    }
    match raw.parse::<u64>() {
        Ok(seconds) => {
            engine.set_quiet(seconds);
            reply.line(format!("Quiet interval set to {seconds}s."));
        }
        Err(_) => {
            reply.line("Usage: /chunky quiet <seconds>");
        }
    }
}

fn silent(engine: &mut ChunkyEngine, request: &CommandRequest, reply: &mut CommandReply) {
    if request.args.len() > 1 {
        reply.line("Usage: /chunky silent [on|off]");
        return;
    }
    let silent = match request.arg(0) {
        None => !engine.silent(),
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "on" | "true" | "enable" | "enabled" | "1" => true,
            "off" | "false" | "disable" | "disabled" | "0" => false,
            _ => {
                reply.line("Usage: /chunky silent [on|off]");
                return;
            }
        },
    };
    engine.set_silent(silent);
    reply.line(format!(
        "Silent mode {}.",
        if silent { "enabled" } else { "disabled" }
    ));
}

fn error_line(reply: &mut CommandReply, error: crate::Error) {
    reply.line(format!("Error: {error}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::parse::{self, Sender};

    fn engine() -> ChunkyEngine {
        ChunkyEngine::new()
    }

    fn run(engine: &mut ChunkyEngine, args: &[&str]) -> Vec<String> {
        let mut input = vec!["chunky".to_owned()];
        input.extend(args.iter().map(|arg| (*arg).to_owned()));
        let request = parse::parse(&input).unwrap();
        dispatch(engine, &request, 1_000).lines
    }

    fn run_as(engine: &mut ChunkyEngine, sender: Sender, args: &[&str]) -> Vec<String> {
        let mut input = vec!["chunky".to_owned()];
        input.extend(args.iter().map(|arg| (*arg).to_owned()));
        let request = parse::parse_with_sender(&input, sender).unwrap();
        dispatch(engine, &request, 1_000).lines
    }

    #[test]
    fn permission_nodes_gate_mutations() {
        let mut engine = engine();
        let player = Sender::player("Bob", 0.0, 0.0);
        let reply = run_as(&mut engine, player.clone(), &["world", "secret"]);
        assert!(reply[0].contains("Permission denied"), "{reply:?}");
        assert_eq!(engine.selection().world, "minecraft:overworld");

        let allowed = player.clone().grant("chunky.command.world");
        let reply = run_as(&mut engine, allowed, &["world", "secret"]);
        assert!(reply[0].contains("World set"), "{reply:?}");
        assert_eq!(engine.selection().world, "secret");

        let reply = run_as(
            &mut engine,
            player.clone().grant("chunky.admin"),
            &["radius", "64"],
        );
        assert!(reply[0].contains("Radius set"), "{reply:?}");
        let reply = run_as(&mut engine, player.grant("*"), &["start"]);
        assert!(reply[0].contains("Started"), "{reply:?}");
        assert!(run_as(&mut engine, Sender::console(), &["cancel"])[0].contains("Cancelled"));
    }

    #[test]
    fn help_lists_usage() {
        let mut engine = engine();
        let reply = run(&mut engine, &[]);
        assert!(reply[0].contains("Usage: /chunky"));
    }

    #[test]
    fn aliases_route_to_their_commands() {
        let mut engine = engine();
        assert!(run(&mut engine, &["centre", "1", "2"])[0].contains("Centre set"));
        assert!(run(&mut engine, &["status"])[0].contains("No generation task"));
        run(&mut engine, &["start"]);
        assert!(run(&mut engine, &["pause"])[0].contains("Paused"));
        assert!(run(&mut engine, &["resume"])[0].contains("Resumed"));
    }

    #[test]
    fn invalid_shape_lists_every_shape() {
        let mut engine = engine();
        let reply = run(&mut engine, &["shape", "octagon"]);
        assert!(reply[0].contains("unknown shape"), "{reply:?}");
        assert!(reply[0].contains("triangle"));
        assert!(reply[0].contains("hexagon"));
        assert!(reply[0].contains("pentagon"));
    }

    #[test]
    fn radius_relative_below_zero_is_rejected() {
        let mut engine = engine();
        run(&mut engine, &["radius", "10"]);
        let reply = run(&mut engine, &["radius", "-20"]);
        assert!(reply[0].contains("Error:"), "{reply:?}");
        assert_eq!(engine.selection().radius_x, 10.0);
    }

    #[test]
    fn progress_line_keeps_two_decimal_percent() {
        let mut engine = engine();
        run(&mut engine, &["radius", "32"]);
        run(&mut engine, &["start"]);
        let reply = run(&mut engine, &["progress"]);
        assert!(reply.iter().any(|line| line.contains("0.00%")));
        assert!(reply.iter().any(|line| line.contains("chunks/s")));
    }
}
