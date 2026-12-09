//! End-to-end pre-generation through the public surface: commands in, chunk
//! batches out, progress and persistence in between.

use sunrise_chunky::command::{CommandRequest, parse};
use sunrise_chunky::engine::ChunkyEngine;
use sunrise_chunky::shape::ShapeKind;
use sunrise_chunky::task::TaskState;
use sunrise_chunky::{ChunkPos, Error};

fn request(args: &[&str]) -> CommandRequest {
    let mut input = vec!["chunky".to_owned()];
    input.extend(args.iter().map(|arg| (*arg).to_owned()));
    parse(&input).expect("command parses")
}

fn run(engine: &mut ChunkyEngine, args: &[&str], now_ms: u64) -> Vec<String> {
    engine.dispatch(&request(args), now_ms).lines
}

#[test]
fn end_to_end_generation_and_commands() {
    let mut engine = ChunkyEngine::new();
    run(&mut engine, &["shape", "circle"], 0);
    run(&mut engine, &["radius", "64"], 0);
    run(&mut engine, &["pattern", "concentric"], 0);
    let reply = run(&mut engine, &["start"], 0);
    assert!(reply[0].contains("Started"), "{reply:?}");

    let expected: Vec<ChunkPos> = engine.selection().area().unwrap().iter().collect();
    let mut got = Vec::new();
    let mut now = 0;
    loop {
        now += 1_000;
        let outcome = engine.poll(now, 5).unwrap();
        got.extend(outcome.chunks);
        if outcome.finished {
            break;
        }
    }
    assert_eq!(got, expected);
    assert_eq!(engine.task().unwrap().state(), TaskState::Completed);
    let progress = run(&mut engine, &["progress"], now);
    assert!(
        progress.iter().any(|line| line.contains("100.00%")),
        "{progress:?}"
    );
    assert!(progress.iter().any(|line| line.contains("chunks/s")));
}

#[test]
fn snapshot_survives_shutdown_and_restores_position() {
    let mut engine = ChunkyEngine::new();
    run(&mut engine, &["shape", "diamond"], 0);
    run(&mut engine, &["radius", "32"], 0);
    run(&mut engine, &["start"], 0);
    let expected: Vec<ChunkPos> = engine.selection().area().unwrap().iter().collect();

    let first = engine.poll(0, 7).unwrap().chunks;
    let snapshot = engine.snapshot(0).unwrap();
    let json = serde_json::to_string(&snapshot).unwrap();
    let snapshot = serde_json::from_str(&json).unwrap();

    let mut restarted = ChunkyEngine::new();
    restarted.restore_task(snapshot).unwrap();
    assert_eq!(restarted.task().unwrap().state(), TaskState::Paused);
    let reply = run(&mut restarted, &["continue"], 1_000);
    assert!(reply[0].contains("Resumed"), "{reply:?}");

    let mut got = first;
    let mut now = 1_000;
    loop {
        now += 1_000;
        let outcome = restarted.poll(now, 4).unwrap();
        got.extend(outcome.chunks);
        if outcome.finished {
            break;
        }
    }
    assert_eq!(got, expected);
    assert_eq!(restarted.task().unwrap().completed(), expected.len() as u64);
}

#[test]
fn trim_plan_is_the_bounding_complement() {
    let mut engine = ChunkyEngine::new();
    run(&mut engine, &["shape", "ellipse"], 0);
    run(&mut engine, &["radius", "512", "256"], 0);
    let plan = engine.trim_plan().unwrap();
    assert_eq!(plan.shape, ShapeKind::Ellipse);
    assert!(plan.outside > 0);
    assert_eq!(
        plan.inside + plan.outside,
        engine.selection().area().unwrap().bounding_count()
    );
    let reply = run(&mut engine, &["trim"], 0);
    assert!(reply[0].contains(&plan.outside.to_string()), "{reply:?}");
}

#[test]
fn commands_reject_an_invalid_selection() {
    let mut engine = ChunkyEngine::new();
    let reply = run(&mut engine, &["radius", "40000000"], 0);
    assert!(reply[0].contains("Error:"), "{reply:?}");
    assert!(matches!(engine.poll(0, 1), Err(Error::NoTask)));
}
