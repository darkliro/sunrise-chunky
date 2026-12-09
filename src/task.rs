//! The tick-budgeted pre-generation task.
//!
//! Chunky runs a generation task on its own thread. Here the host owns the
//! thread (or the tick loop) and calls [`GenerationTask::poll`] with a chunk
//! budget once per tick, then generates the returned coordinates itself. The
//! task still owns the selection, progress accounting, rate sampling, pause and
//! persistence semantics.

use serde::{Deserialize, Serialize};

use crate::{Area, ChunkIter, ChunkPos, Error, Result, Selection};

/// Lifecycle of a generation task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Running,
    Paused,
    Completed,
    Cancelled,
}

impl TaskState {
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

/// A progress snapshot for `/chunky progress`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub completed: u64,
    pub total: u64,
    pub percent: f64,
    pub chunks_per_second: f64,
    pub elapsed_seconds: u64,
    pub eta_seconds: Option<u64>,
}

impl Progress {
    pub const fn remaining(&self) -> u64 {
        self.total.saturating_sub(self.completed)
    }
}

/// The chunk coordinates a poll scheduled, plus whether the area is exhausted.
#[derive(Debug, Clone, PartialEq)]
pub struct PollOutcome {
    pub chunks: Vec<ChunkPos>,
    pub finished: bool,
}

/// Serialisable task state for an autosave or a shutdown snapshot.
///
/// Restoring always starts paused: the host decides when work resumes, and a
/// server restart must not silently restart generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskSnapshot {
    pub selection: Selection,
    pub completed: u64,
    pub elapsed_ms: u64,
    pub state: TaskState,
    pub quiet_seconds: u64,
    pub silent: bool,
}

/// A polling rate meter with the one-second window Chunky samples over.
#[derive(Debug, Clone, Copy)]
struct RateMeter {
    window_start_ms: u64,
    window_chunks: u64,
    rate: f64,
}

impl RateMeter {
    const fn new(now_ms: u64) -> Self {
        Self {
            window_start_ms: now_ms,
            window_chunks: 0,
            rate: 0.0,
        }
    }

    fn record(&mut self, now_ms: u64, chunks: u64) {
        if now_ms < self.window_start_ms {
            self.window_start_ms = now_ms;
        }
        self.window_chunks += chunks;
        let elapsed_ms = now_ms - self.window_start_ms;
        if elapsed_ms >= 1_000 {
            self.rate = self.window_chunks as f64 / (elapsed_ms as f64 / 1_000.0);
            self.window_start_ms = now_ms;
            self.window_chunks = 0;
        }
    }

    const fn rate(self) -> f64 {
        self.rate
    }
}

/// One pre-generation job. Construct with [`GenerationTask::start`].
#[derive(Debug, Clone)]
pub struct GenerationTask {
    selection: Selection,
    area: Area,
    iter: ChunkIter,
    state: TaskState,
    completed: u64,
    total: u64,
    elapsed_ms: u64,
    last_poll_ms: Option<u64>,
    rate: RateMeter,
    quiet_seconds: u64,
    silent: bool,
}

impl GenerationTask {
    /// Starts a fresh task over a validated selection.
    pub fn start(selection: Selection, now_ms: u64) -> Result<Self> {
        let area = selection.area()?;
        let total = area.count();
        Ok(Self {
            selection,
            area,
            iter: area.iter(),
            state: if total == 0 {
                TaskState::Completed
            } else {
                TaskState::Running
            },
            completed: 0,
            total,
            elapsed_ms: 0,
            last_poll_ms: Some(now_ms),
            rate: RateMeter::new(now_ms),
            quiet_seconds: 0,
            silent: false,
        })
    }

    pub const fn selection(&self) -> &Selection {
        &self.selection
    }

    pub const fn area(&self) -> &Area {
        &self.area
    }

    pub const fn state(&self) -> TaskState {
        self.state
    }

    pub const fn completed(&self) -> u64 {
        self.completed
    }

    pub const fn total(&self) -> u64 {
        self.total
    }

    /// Whether the task may schedule chunks right now.
    pub const fn is_running(&self) -> bool {
        self.state.is_running()
    }

    /// The number of seconds between progress broadcasts (0 = every poll).
    pub const fn quiet_seconds(&self) -> u64 {
        self.quiet_seconds
    }

    pub fn set_quiet(&mut self, seconds: u64) {
        self.quiet_seconds = seconds;
    }

    pub const fn silent(&self) -> bool {
        self.silent
    }

    pub fn set_silent(&mut self, silent: bool) {
        self.silent = silent;
    }

    /// Schedules at most `budget` chunks that have not been emitted yet.
    ///
    /// Returns an empty batch for a paused, cancelled or completed task. The
    /// host generates the chunks and calls again on the next tick.
    pub fn poll(&mut self, now_ms: u64, budget: u32) -> PollOutcome {
        if !self.state.is_running() {
            return PollOutcome {
                chunks: Vec::new(),
                finished: self.state == TaskState::Completed,
            };
        }
        self.advance_clock(now_ms);

        let limit = u64::from(budget).min(self.total.saturating_sub(self.completed));
        let mut chunks = Vec::with_capacity(limit.min(4_096) as usize);
        while (chunks.len() as u64) < limit {
            let Some(position) = self.iter.next() else {
                self.state = TaskState::Completed;
                break;
            };
            chunks.push(position);
        }
        let emitted = chunks.len() as u64;
        self.completed += emitted;
        self.rate.record(now_ms, emitted);
        if self.completed >= self.total {
            self.state = TaskState::Completed;
        }
        PollOutcome {
            chunks,
            finished: self.state == TaskState::Completed,
        }
    }

    /// Stops scheduling new chunks and freezes elapsed time.
    pub fn pause(&mut self, now_ms: u64) {
        if self.state.is_running() {
            self.advance_clock(now_ms);
            self.state = TaskState::Paused;
        }
    }

    /// Resumes a paused task without resetting its progress.
    pub fn resume(&mut self, now_ms: u64) {
        if self.state == TaskState::Paused {
            self.last_poll_ms = Some(now_ms);
            self.state = TaskState::Running;
        }
    }

    /// Cancels the task; completed chunks stay reported and already saved.
    pub fn cancel(&mut self, now_ms: u64) {
        if self.state.is_running() {
            self.advance_clock(now_ms);
        }
        self.state = TaskState::Cancelled;
    }

    /// Progress as of `now_ms`, including the running interval since the last poll.
    pub fn progress_at(&self, now_ms: u64) -> Progress {
        let elapsed_ms = self.elapsed_ms
            + if self.state.is_running() {
                self.last_poll_ms
                    .map_or(0, |last| now_ms.saturating_sub(last))
            } else {
                0
            };
        let percent = if self.total == 0 {
            100.0
        } else {
            100.0 * self.completed as f64 / self.total as f64
        };
        let rate = self.rate.rate();
        let remaining = self.total.saturating_sub(self.completed);
        let eta_seconds = if self.state == TaskState::Completed {
            Some(0)
        } else if !self.state.is_running() || rate <= 0.0 || remaining == 0 {
            None
        } else {
            Some((remaining as f64 / rate).ceil() as u64)
        };
        Progress {
            completed: self.completed,
            total: self.total,
            percent,
            chunks_per_second: rate,
            elapsed_seconds: elapsed_ms / 1_000,
            eta_seconds,
        }
    }

    /// Progress at the time of the last poll.
    pub fn progress(&self) -> Progress {
        self.progress_at(self.last_poll_ms.unwrap_or(0))
    }

    /// Captures the task for persistence.
    pub fn snapshot(&self, now_ms: u64) -> TaskSnapshot {
        let elapsed_ms = self.elapsed_ms
            + if self.state.is_running() {
                self.last_poll_ms
                    .map_or(0, |last| now_ms.saturating_sub(last))
            } else {
                0
            };
        TaskSnapshot {
            selection: self.selection.clone(),
            completed: self.completed,
            elapsed_ms,
            state: self.state,
            quiet_seconds: self.quiet_seconds,
            silent: self.silent,
        }
    }

    /// Rebuilds a saved task, resuming at the saved chunk index.
    ///
    /// A running snapshot restores paused so a server restart never resumes
    /// work on its own.
    pub fn restore(snapshot: TaskSnapshot) -> Result<Self> {
        let area = snapshot.selection.area()?;
        let total = area.count();
        if snapshot.completed > total {
            return Err(Error::InvalidArgument(format!(
                "snapshot completed {} chunks but the selection has {total}",
                snapshot.completed
            )));
        }
        let state = match snapshot.state {
            TaskState::Cancelled => TaskState::Cancelled,
            TaskState::Completed => {
                if snapshot.completed < total {
                    return Err(Error::InvalidArgument(format!(
                        "snapshot is completed after {} of {total} chunks",
                        snapshot.completed
                    )));
                }
                TaskState::Completed
            }
            TaskState::Running | TaskState::Paused => {
                if snapshot.completed >= total {
                    TaskState::Completed
                } else {
                    TaskState::Paused
                }
            }
        };
        Ok(Self {
            selection: snapshot.selection,
            area,
            iter: area.iter_from(snapshot.completed),
            state,
            completed: snapshot.completed,
            total,
            elapsed_ms: snapshot.elapsed_ms,
            last_poll_ms: None,
            rate: RateMeter::new(0),
            quiet_seconds: snapshot.quiet_seconds,
            silent: snapshot.silent,
        })
    }

    fn advance_clock(&mut self, now_ms: u64) {
        if let Some(last) = self.last_poll_ms {
            if now_ms >= last {
                self.elapsed_ms += now_ms - last;
                self.last_poll_ms = Some(now_ms);
            }
        } else {
            self.last_poll_ms = Some(now_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShapeKind;

    fn selection(radius: f64) -> Selection {
        Selection {
            shape: ShapeKind::Square,
            radius_x: radius,
            radius_z: radius,
            ..Selection::default()
        }
    }

    fn task(radius: f64) -> GenerationTask {
        GenerationTask::start(selection(radius), 0).unwrap()
    }

    #[test]
    fn start_reports_running_and_totals() {
        let task = task(1.0);
        assert_eq!(task.state(), TaskState::Running);
        assert_eq!(task.total(), 9);
        assert_eq!(task.completed(), 0);
        assert_eq!(task.progress().percent, 0.0);
    }

    #[test]
    fn tick_budget_limits_each_batch() {
        let mut task = task(1.0);
        let first = task.poll(0, 4);
        assert_eq!(first.chunks.len(), 4);
        assert_eq!(task.completed(), 4);
        assert!(!first.finished);
        let second = task.poll(0, 4);
        assert_eq!(second.chunks.len(), 4);
        let third = task.poll(0, 4);
        assert_eq!(third.chunks.len(), 1);
        assert!(third.finished);
        assert_eq!(task.state(), TaskState::Completed);
    }

    #[test]
    fn paused_task_schedules_nothing() {
        let mut task = task(2.0);
        task.poll(0, 5);
        task.pause(0);
        let outcome = task.poll(1_000, 10);
        assert!(outcome.chunks.is_empty());
        assert_eq!(task.completed(), 5);
        assert_eq!(task.state(), TaskState::Paused);
    }

    #[test]
    fn resume_continues_the_same_sequence() {
        let area = selection(2.0).area().unwrap();
        let expected: Vec<_> = area.iter().collect();
        let mut task = GenerationTask::start(selection(2.0), 0).unwrap();
        let mut got = task.poll(0, 6).chunks;
        task.pause(0);
        task.resume(10);
        got.extend(task.poll(10, u32::MAX).chunks);
        assert_eq!(got, expected);
        assert_eq!(task.state(), TaskState::Completed);
    }

    #[test]
    fn cancel_keeps_completed_chunks() {
        let mut task = task(2.0);
        task.poll(0, 7);
        task.cancel(500);
        assert_eq!(task.state(), TaskState::Cancelled);
        assert_eq!(task.completed(), 7);
        assert!(task.poll(1_000, 10).chunks.is_empty());
    }

    #[test]
    fn progress_reports_percent_rate_and_eta() {
        let mut task = task(1.0);
        task.poll(0, 0);
        task.poll(1_000, 4);
        let progress = task.progress_at(1_000);
        assert_eq!(progress.completed, 4);
        assert_eq!(progress.total, 9);
        assert!((progress.percent - 44.444).abs() < 0.01);
        assert!((progress.chunks_per_second - 4.0).abs() < f64::EPSILON);
        assert_eq!(progress.eta_seconds, Some(2));
        assert_eq!(progress.elapsed_seconds, 1);
        assert_eq!(progress.remaining(), 5);
    }

    #[test]
    fn rate_needs_a_full_sample_window() {
        let mut task = task(2.0);
        task.poll(500, 5);
        assert_eq!(task.progress_at(500).chunks_per_second, 0.0);
        assert_eq!(task.progress_at(500).eta_seconds, None);
        task.poll(1_000, 5);
        assert!(task.progress_at(1_000).chunks_per_second > 0.0);
    }

    #[test]
    fn elapsed_time_freezes_while_paused() {
        let mut task = task(2.0);
        task.poll(1_000, 1);
        task.pause(2_000);
        let paused = task.progress_at(50_000).elapsed_seconds;
        task.resume(50_000);
        task.poll(51_000, 1);
        assert_eq!(task.progress_at(51_000).elapsed_seconds, paused + 1);
    }

    #[test]
    fn quiet_and_silent_settings_persist() {
        let mut task = task(1.0);
        task.set_quiet(30);
        task.set_silent(true);
        assert_eq!(task.quiet_seconds(), 30);
        assert!(task.silent());
        let snapshot = task.snapshot(0);
        assert_eq!(snapshot.quiet_seconds, 30);
        assert!(snapshot.silent);
    }

    #[test]
    fn snapshot_roundtrips_through_json() {
        let mut task = task(2.0);
        task.poll(2_000, 5);
        task.pause(3_000);
        let snapshot = task.snapshot(3_000);
        let json = serde_json::to_string(&snapshot).unwrap();
        let decoded: TaskSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn restore_resumes_at_the_saved_index() {
        let mut task = task(32.0);
        let expected: Vec<_> = task.area().iter().collect();
        let first = task.poll(1_000, 9).chunks;
        let snapshot = task.snapshot(1_000);
        let mut restored = GenerationTask::restore(snapshot).unwrap();
        assert_eq!(restored.state(), TaskState::Paused);
        assert_eq!(restored.completed(), 9);
        restored.resume(2_000);
        let rest = restored.poll(2_000, u32::MAX).chunks;
        let mut got = first;
        got.extend(rest);
        assert_eq!(got, expected);
    }

    #[test]
    fn restore_rejects_an_impossible_index() {
        let mut task = task(1.0);
        task.poll(0, 0);
        let mut snapshot = task.snapshot(0);
        snapshot.completed = 100;
        assert!(matches!(
            GenerationTask::restore(snapshot),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn restore_rejects_completed_before_the_end() {
        let mut task = task(32.0);
        task.poll(0, 0);
        let mut snapshot = task.snapshot(0);
        snapshot.state = TaskState::Completed;
        assert!(matches!(
            GenerationTask::restore(snapshot),
            Err(Error::InvalidArgument(_))
        ));
    }
}
