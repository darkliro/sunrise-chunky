//! Engine: owns the current selection and the one active generation task.
//!
//! Chunky keeps a task per world. Sunrise's standalone pre-generator manages
//! one job at a time, exactly the shape `/pregen` exposes; the host can persist
//! a [`TaskSnapshot`] and restore it after a restart.

use crate::command::CommandReply;
use crate::command::parse::CommandRequest;
use crate::shape::{Area, OutsideIter, ShapeKind};
use crate::task::{GenerationTask, PollOutcome, TaskSnapshot, TaskState};
use crate::{Error, Result, Selection};

/// The work `/chunky trim` would hand to the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimPlan {
    pub world: String,
    pub shape: ShapeKind,
    pub inside: u64,
    pub outside: u64,
    area: Area,
}

impl TrimPlan {
    /// Chunks to delete, in loop order.
    pub fn outside_iter(&self) -> OutsideIter {
        // The plan is built from a validated selection, so this cannot fail;
        // callers that need the fallible path use `ChunkyEngine::trim_area`.
        self.area.outside_iter()
    }
}

/// The engine handle. Construct with [`ChunkyEngine::new`].
#[derive(Debug, Clone)]
pub struct ChunkyEngine {
    selection: Selection,
    task: Option<GenerationTask>,
    quiet_seconds: u64,
    silent: bool,
}

impl Default for ChunkyEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ChunkyEngine {
    /// Creates an engine with Chunky's default selection and no task.
    pub fn new() -> Self {
        Self {
            selection: Selection::default(),
            task: None,
            quiet_seconds: 0,
            silent: false,
        }
    }

    /// Replaces the starting selection.
    pub fn with_selection(selection: Selection) -> Self {
        Self {
            selection,
            ..Self::new()
        }
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn task(&self) -> Option<&GenerationTask> {
        self.task.as_ref()
    }

    pub fn quiet_seconds(&self) -> u64 {
        self.quiet_seconds
    }

    pub fn set_quiet(&mut self, seconds: u64) {
        self.quiet_seconds = seconds;
        if let Some(task) = self.task.as_mut() {
            task.set_quiet(seconds);
        }
    }

    pub fn silent(&self) -> bool {
        self.silent
    }

    pub fn set_silent(&mut self, silent: bool) {
        self.silent = silent;
        if let Some(task) = self.task.as_mut() {
            task.set_silent(silent);
        }
    }

    /// Sets the target world. Empty names are rejected.
    pub fn set_world(&mut self, world: impl Into<String>) -> Result<()> {
        let world = world.into();
        if world.trim().is_empty() {
            return Err(Error::InvalidArgument(
                "world name cannot be empty".to_owned(),
            ));
        }
        self.selection.world = world;
        Ok(())
    }

    pub fn set_shape(&mut self, shape: ShapeKind) {
        self.selection.shape = shape;
    }

    pub fn set_pattern(&mut self, pattern: crate::PatternKind) {
        self.selection.pattern = pattern;
    }

    /// Sets the selection centre, validating it against the world limit.
    pub fn set_center(&mut self, x: f64, z: f64) -> Result<()> {
        for value in [x, z] {
            if !value.is_finite() || value.abs() > crate::WORLD_LIMIT {
                return Err(Error::PastWorldLimit(value));
            }
        }
        self.selection.center_x = x;
        self.selection.center_z = z;
        Ok(())
    }

    /// Sets both radii in blocks, adjusting square/circle families like Chunky.
    pub fn set_radius(&mut self, radius_x: f64, radius_z: f64) -> Result<()> {
        for value in [radius_x, radius_z] {
            if !value.is_finite() || !(0.0..=crate::WORLD_LIMIT).contains(&value) {
                return Err(Error::PastWorldLimit(value));
            }
        }
        self.selection.radius_x = radius_x;
        self.selection.radius_z = radius_z;
        self.selection.shape = match self.selection.shape {
            ShapeKind::Square | ShapeKind::Rectangle => {
                if radius_x == radius_z {
                    ShapeKind::Square
                } else {
                    ShapeKind::Rectangle
                }
            }
            ShapeKind::Circle | ShapeKind::Ellipse => {
                if radius_x == radius_z {
                    ShapeKind::Circle
                } else {
                    ShapeKind::Ellipse
                }
            }
            other => other,
        };
        Ok(())
    }

    /// Starts the task for the current selection.
    pub fn start_task(&mut self, now_ms: u64) -> Result<()> {
        if let Some(task) = &self.task
            && !task.state().is_terminal()
        {
            return Err(Error::TaskAlreadyRunning(self.selection.world.clone()));
        }
        let mut task = GenerationTask::start(self.selection.clone(), now_ms)?;
        task.set_quiet(self.quiet_seconds);
        task.set_silent(self.silent);
        self.task = Some(task);
        Ok(())
    }

    pub fn pause_task(&mut self, now_ms: u64) -> Result<()> {
        let task = self.task.as_mut().ok_or(Error::NoTask)?;
        task.pause(now_ms);
        Ok(())
    }

    pub fn resume_task(&mut self, now_ms: u64) -> Result<()> {
        let task = self.task.as_mut().ok_or(Error::NoPausedTask)?;
        if task.state() != TaskState::Paused {
            return Err(Error::NoPausedTask);
        }
        task.resume(now_ms);
        Ok(())
    }

    /// Schedules up to `budget` chunks from the active task for this tick.
    pub fn poll(&mut self, now_ms: u64, budget: u32) -> Result<PollOutcome> {
        let task = self.task.as_mut().ok_or(Error::NoTask)?;
        Ok(task.poll(now_ms, budget))
    }

    /// Cancels the task and returns its snapshot. Completed chunks stay saved.
    pub fn cancel_task(&mut self, now_ms: u64) -> Result<TaskSnapshot> {
        let task = self.task.as_mut().ok_or(Error::NoTask)?;
        task.cancel(now_ms);
        Ok(task.snapshot(now_ms))
    }

    /// The saved snapshot of the current task, if any.
    pub fn snapshot(&self, now_ms: u64) -> Option<TaskSnapshot> {
        self.task.as_ref().map(|task| task.snapshot(now_ms))
    }

    /// Replaces the current task with a restored snapshot.
    pub fn restore_task(&mut self, snapshot: TaskSnapshot) -> Result<()> {
        self.task = Some(GenerationTask::restore(snapshot)?);
        Ok(())
    }

    /// The trim plan for the current selection.
    pub fn trim_plan(&self) -> Result<TrimPlan> {
        let area = self.selection.area()?;
        Ok(TrimPlan {
            world: self.selection.world.clone(),
            shape: area.shape(),
            inside: area.count(),
            outside: area.outside_count(),
            area,
        })
    }

    /// Routes a parsed `/chunky` request.
    pub fn dispatch(&mut self, request: &CommandRequest, now_ms: u64) -> CommandReply {
        crate::command::dispatch(self, request, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChunkPos;
    use crate::command::parse::{self, Sender};
    use crate::shape::PatternKind;

    fn new_engine() -> ChunkyEngine {
        ChunkyEngine::new()
    }

    fn dispatcher(engine: &mut ChunkyEngine, args: &[&str]) -> Vec<String> {
        let mut input = vec!["chunky".to_owned()];
        input.extend(args.iter().map(|arg| (*arg).to_owned()));
        let request = parse::parse(&input).unwrap();
        engine.dispatch(&request, 0).lines
    }

    #[test]
    fn default_engine_matches_chunky() {
        let engine = new_engine();
        assert_eq!(engine.selection().world, "minecraft:overworld");
        assert_eq!(engine.selection().shape, ShapeKind::Square);
        assert_eq!(engine.selection().pattern, PatternKind::Loop);
        assert_eq!(engine.selection().radius_x, 500.0);
        assert!(engine.task().is_none());
    }

    #[test]
    fn world_command_sets_and_reports() {
        let mut engine = new_engine();
        assert!(
            dispatcher(&mut engine, &["world", "minecraft:the_nether"])[0].contains("the_nether")
        );
        assert_eq!(engine.selection().world, "minecraft:the_nether");
        assert!(dispatcher(&mut engine, &["world"])[0].contains("the_nether"));
    }

    #[test]
    fn shape_command_sets_and_reports() {
        let mut engine = new_engine();
        assert!(dispatcher(&mut engine, &["shape", "circle"])[0].contains("circle"));
        assert_eq!(engine.selection().shape, ShapeKind::Circle);
        assert!(dispatcher(&mut engine, &["shape"])[0].contains("square"));
    }

    #[test]
    fn pattern_command_sets_and_reports() {
        let mut engine = new_engine();
        assert!(dispatcher(&mut engine, &["pattern", "spiral"])[0].contains("spiral"));
        assert_eq!(engine.selection().pattern, PatternKind::Spiral);
        assert!(dispatcher(&mut engine, &["pattern"])[0].contains("concentric"));
    }

    #[test]
    fn center_command_sets_and_reports() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["center", "100", "-200"]);
        assert_eq!(
            (engine.selection().center_x, engine.selection().center_z),
            (100.0, -200.0)
        );
        assert!(dispatcher(&mut engine, &["center"])[0].contains("100"));
    }

    #[test]
    fn center_command_uses_sender_position() {
        let mut engine = new_engine();
        let request = parse::parse_with_sender(
            &["chunky".to_owned(), "center".to_owned()],
            Sender {
                name: "player".to_owned(),
                position: Some((32.0, -48.0)),
            },
        )
        .unwrap();
        engine.dispatch(&request, 0);
        assert_eq!(
            (engine.selection().center_x, engine.selection().center_z),
            (32.0, -48.0)
        );
    }

    #[test]
    fn radius_command_sets_and_reports() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["radius", "1000"]);
        assert_eq!(
            (engine.selection().radius_x, engine.selection().radius_z),
            (1000.0, 1000.0)
        );
        assert!(dispatcher(&mut engine, &["radius"])[0].contains("1000"));
    }

    #[test]
    fn radius_command_is_relative_and_suffixed() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["radius", "500"]);
        dispatcher(&mut engine, &["radius", "+1k"]);
        assert_eq!(engine.selection().radius_x, 1500.0);
        dispatcher(&mut engine, &["radius", "-1c"]);
        assert_eq!(engine.selection().radius_x, 1484.0);
    }

    #[test]
    fn radius_command_switches_shape_family() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["shape", "circle"]);
        dispatcher(&mut engine, &["radius", "1000", "500"]);
        assert_eq!(engine.selection().shape, ShapeKind::Ellipse);
        dispatcher(&mut engine, &["radius", "800", "800"]);
        assert_eq!(engine.selection().shape, ShapeKind::Circle);
    }

    #[test]
    fn start_command_starts_the_task() {
        let mut engine = new_engine();
        let reply = dispatcher(&mut engine, &["start"]);
        assert!(reply[0].contains("Started"));
        let task = engine.task().unwrap();
        assert_eq!(task.state(), TaskState::Running);
        assert_eq!(task.total(), engine.selection().area().unwrap().count());
    }

    #[test]
    fn start_twice_is_rejected() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["start"]);
        let reply = dispatcher(&mut engine, &["start"]);
        assert!(reply[0].contains("already running"), "{reply:?}");
    }

    #[test]
    fn progress_command_reports_and_handles_no_task() {
        let mut engine = new_engine();
        assert!(dispatcher(&mut engine, &["progress"])[0].contains("No generation task"));
        dispatcher(&mut engine, &["start"]);
        let reply = dispatcher(&mut engine, &["progress"]);
        assert!(reply.iter().any(|line| line.contains("0.00%")), "{reply:?}");
    }

    #[test]
    fn pause_continue_and_cancel_commands() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["start"]);
        assert!(dispatcher(&mut engine, &["pause"])[0].contains("Paused"));
        assert_eq!(engine.task().unwrap().state(), TaskState::Paused);
        assert!(dispatcher(&mut engine, &["continue"])[0].contains("Resumed"));
        assert_eq!(engine.task().unwrap().state(), TaskState::Running);
        assert!(dispatcher(&mut engine, &["cancel"])[0].contains("Cancelled"));
    }

    #[test]
    fn trim_command_counts_the_complement() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["shape", "circle"]);
        dispatcher(&mut engine, &["radius", "32"]);
        let reply = dispatcher(&mut engine, &["trim"]);
        let plan = engine.trim_plan().unwrap();
        assert_eq!(plan.inside + plan.outside, plan.area.bounding_count());
        assert!(reply[0].contains(&plan.outside.to_string()), "{reply:?}");
    }

    #[test]
    fn quiet_and_silent_commands_toggle() {
        let mut engine = new_engine();
        assert!(dispatcher(&mut engine, &["quiet", "30"])[0].contains("30"));
        assert_eq!(engine.quiet_seconds(), 30);
        assert!(dispatcher(&mut engine, &["silent"])[0].contains("enabled"));
        assert!(engine.silent());
        assert!(dispatcher(&mut engine, &["silent", "off"])[0].contains("disabled"));
        assert!(!engine.silent());
    }

    #[test]
    fn unknown_subcommand_lists_help() {
        let mut engine = new_engine();
        let reply = dispatcher(&mut engine, &["nonsense"]);
        assert!(reply[0].contains("Unknown subcommand"), "{reply:?}");
        assert!(reply.iter().any(|line| line.contains("Usage")));
    }

    #[test]
    fn snapshot_restores_a_paused_task() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["radius", "32"]);
        dispatcher(&mut engine, &["start"]);
        let snapshot = engine.snapshot(1_000).unwrap();
        let mut other = new_engine();
        other.restore_task(snapshot).unwrap();
        assert_eq!(other.task().unwrap().state(), TaskState::Paused);
    }

    #[test]
    fn positions_and_counts_agree() {
        let mut engine = new_engine();
        dispatcher(&mut engine, &["shape", "diamond"]);
        dispatcher(&mut engine, &["radius", "32"]);
        let area = engine.selection().area().unwrap();
        assert!(area.contains(ChunkPos::ORIGIN));
        assert_eq!(area.count(), area.iter().count() as u64);
    }
}
