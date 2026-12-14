//! `sunrise-plugin-sdk` host binding for the Chunky engine.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_plugin_sdk::folia::FoliaTaskId;
use sunrise_plugin_sdk::prelude::{
    ApiVersion, ArgSpec, ArgumentType, CommandActor, CommandResult, CommandSpec,
    PermissionProvider, Plugin, PluginContext, PluginMeta, SdkError, SdkResult,
};

use crate::Selection;
use crate::command::CommandReply;
use crate::command::parse::{CommandRequest, Sender};
use crate::command::parse_with_sender;
use crate::engine::ChunkyEngine;
use crate::task::{PollOutcome, Progress, TaskSnapshot, TaskState};

/// The plugin manifest name used by the SDK manager.
pub const PLUGIN_NAME: &str = "sunrise-chunky";

/// Snapshot file name inside the plugin's data directory.
pub const SNAPSHOT_FILE: &str = "task.json";

/// Chunks handed to the host per Folia tick; the host generates the batch.
const TICK_CHUNK_BUDGET: u32 = 8;

/// Every permission node the engine checks, mirrored so a player sender carries
/// exactly the grants the host reports.
const PERMISSION_NODES: &[&str] = &[
    "chunky.command.world",
    "chunky.command.shape",
    "chunky.command.pattern",
    "chunky.command.center",
    "chunky.command.radius",
    "chunky.command.start",
    "chunky.command.pause",
    "chunky.command.continue",
    "chunky.command.cancel",
    "chunky.command.progress",
    "chunky.command.trim",
    "chunky.command.quiet",
    "chunky.command.silent",
];

/// Thread-safe facade over [`ChunkyEngine`], shared with the command handler.
pub struct ChunkySdkService {
    engine: Mutex<ChunkyEngine>,
    data_dir: Mutex<Option<PathBuf>>,
}

impl ChunkySdkService {
    pub fn new() -> Self {
        Self {
            engine: Mutex::new(ChunkyEngine::new()),
            data_dir: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ChunkyEngine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn data_dir(&self) -> MutexGuard<'_, Option<PathBuf>> {
        self.data_dir.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Points the service at the plugin data directory and restores any saved
    /// task snapshot. A restored task always starts paused.
    pub fn set_data_dir(&self, dir: PathBuf) -> SdkResult<()> {
        let path = dir.join(SNAPSHOT_FILE);
        if path.is_file() {
            let bytes = fs::read(&path).map_err(|error| snapshot_error("read", &path, error))?;
            let snapshot: TaskSnapshot = serde_json::from_slice(&bytes)
                .map_err(|error| snapshot_error("parse", &path, error))?;
            self.lock()
                .restore_task(snapshot)
                .map_err(|error| snapshot_error("restore", &path, error))?;
        }
        *self.data_dir() = Some(dir);
        Ok(())
    }

    /// Writes the current task snapshot, or removes it when no resumable task
    /// exists. The write is atomic: temporary file, then rename.
    fn persist(&self, now_ms: u64) -> SdkResult<()> {
        let Some(dir) = self.data_dir().clone() else {
            return Ok(());
        };
        let path = dir.join(SNAPSHOT_FILE);
        let snapshot = self
            .lock()
            .snapshot(now_ms)
            .filter(|snapshot| !snapshot.state.is_terminal());
        let Some(snapshot) = snapshot else {
            return match fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(snapshot_error("remove", &path, error)),
            };
        };
        fs::create_dir_all(&dir).map_err(|error| snapshot_error("create", &dir, error))?;
        let temp_path = dir.join(format!("{SNAPSHOT_FILE}.tmp"));
        let bytes = serde_json::to_vec_pretty(&snapshot)
            .map_err(|error| snapshot_error("serialize", &path, error))?;
        fs::write(&temp_path, bytes).map_err(|error| snapshot_error("write", &temp_path, error))?;
        fs::rename(&temp_path, &path).map_err(|error| snapshot_error("rename", &path, error))
    }

    /// The current selection.
    pub fn selection(&self) -> Selection {
        self.lock().selection().clone()
    }

    /// The state of the current task, if one has been started.
    pub fn task_state(&self) -> Option<TaskState> {
        self.lock().task().map(|task| task.state())
    }

    /// Whether the engine still holds a task record.
    pub fn has_task(&self) -> bool {
        self.lock().task().is_some()
    }

    /// Advances a running task by at most one tick's chunk budget. The
    /// snapshot is removed once the task completes.
    pub fn tick(&self, now_ms: u64) -> Option<PollOutcome> {
        let outcome = self.lock().poll(now_ms, TICK_CHUNK_BUDGET).ok();
        if outcome.as_ref().is_some_and(|outcome| outcome.finished) {
            let _ = self.persist(now_ms);
        }
        outcome
    }

    /// The current task's progress, if one has been started.
    pub fn progress(&self) -> Option<Progress> {
        self.lock().task().map(|task| task.progress_at(now_ms()))
    }

    /// Routes one parsed request against the engine and saves the task snapshot
    /// when the request changed task lifecycle or settings.
    pub fn dispatch(&self, request: &CommandRequest, now_ms: u64) -> CommandReply {
        let mut reply = self.lock().dispatch(request, now_ms);
        if changes_task(request)
            && let Err(error) = self.persist(now_ms)
        {
            reply.line(format!("Warning: could not save task snapshot: {error}"));
        }
        reply
    }

    /// Pauses a running task and saves it so `/chunky continue` survives a
    /// restart. Completed and cancelled tasks leave no snapshot behind.
    pub fn shutdown(&self, now_ms: u64) -> SdkResult<()> {
        let _ = self.lock().pause_task(now_ms);
        self.persist(now_ms)
    }
}

impl Default for ChunkySdkService {
    fn default() -> Self {
        Self::new()
    }
}

/// `sunrise-plugin-sdk` v3.5.0 descriptor for `sunrise-chunky`.
pub struct ChunkyPlugin {
    meta: PluginMeta,
    service: Arc<ChunkySdkService>,
    tick_task: Option<FoliaTaskId>,
}

impl ChunkyPlugin {
    pub fn new() -> Self {
        Self::with_service(Arc::new(ChunkySdkService::new()))
    }

    pub fn with_service(service: Arc<ChunkySdkService>) -> Self {
        Self {
            meta: PluginMeta::new(PLUGIN_NAME, env!("CARGO_PKG_VERSION"))
                .with_api_version(ApiVersion::new(5, 0)),
            service,
            tick_task: None,
        }
    }

    pub fn service(&self) -> Arc<ChunkySdkService> {
        Arc::clone(&self.service)
    }
}

impl Default for ChunkyPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ChunkyPlugin {
    fn meta(&self) -> &PluginMeta {
        &self.meta
    }

    fn on_enable(&mut self, ctx: &mut PluginContext<'_>) -> SdkResult<()> {
        self.service.set_data_dir(ctx.data_dir())?;
        ctx.register_service(Arc::clone(&self.service))?;
        let service = Arc::clone(&self.service);
        let owner = ctx.folia_owner();
        let id = ctx.server().global_scheduler_mut().run_at_fixed_rate(
            owner,
            1,
            1,
            Box::new(move |_server, _handle| {
                service.tick(now_ms());
            }),
        )?;
        self.tick_task = Some(id);
        register_commands(ctx, Arc::clone(&self.service))
    }

    fn on_disable(&mut self, ctx: &mut PluginContext<'_>) -> SdkResult<()> {
        if let Some(id) = self.tick_task.take() {
            let owner = ctx.folia_owner();
            let _ = ctx.server().global_scheduler_mut().cancel(owner, id);
        }
        self.service.shutdown(now_ms())
    }
}

fn changes_task(request: &CommandRequest) -> bool {
    matches!(
        request.sub.as_deref(),
        Some("start" | "pause" | "continue" | "resume" | "cancel" | "quiet" | "silent")
    )
}

fn snapshot_error(action: &str, path: &std::path::Path, error: impl std::fmt::Display) -> SdkError {
    SdkError::PluginError(format!(
        "failed to {action} chunky snapshot at {}: {error}",
        path.display()
    ))
}

fn register_commands(ctx: &mut PluginContext<'_>, service: Arc<ChunkySdkService>) -> SdkResult<()> {
    ctx.register_command(
        CommandSpec::new("chunky")
            .description("Pre-generate chunks with Chunky-parity selection and task control")
            .usage(
                "/chunky <world|shape|center|radius|pattern|start|pause|continue|cancel|progress|trim|quiet|silent>",
            )
            .arg(ArgSpec::optional("arguments").with_type(ArgumentType::GreedyString)),
        Box::new(move |command, server, sink| {
            let sender = sender_for(command.actor, server.permissions());
            let mut input = Vec::with_capacity(command.args.len() + 1);
            input.push("chunky".to_owned());
            input.extend(command.args.iter().cloned());
            match parse_with_sender(&input, sender) {
                Ok(request) => {
                    let reply = service.dispatch(&request, now_ms());
                    for line in &reply.lines {
                        sink.send_message(line);
                    }
                    CommandResult::Ok(None)
                }
                Err(error) => CommandResult::Error(error.to_string()),
            }
        }),
    )
}

/// Maps an SDK actor onto the engine's sender model, forwarding host permissions.
fn sender_for(actor: &CommandActor, permissions: &dyn PermissionProvider) -> Sender {
    let mut sender = Sender {
        name: actor.name().to_owned(),
        position: actor.location().map(|location| (location.x, location.z)),
        admin: actor.is_console() || actor.has_permission(permissions, "chunky.admin"),
        permissions: BTreeSet::new(),
    };
    if !actor.is_console() {
        for node in PERMISSION_NODES {
            if actor.has_permission(permissions, node) {
                sender.permissions.insert((*node).to_owned());
            }
        }
    }
    sender
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plugin_declares_the_v50_api() {
        let plugin = ChunkyPlugin::new();
        let meta = plugin.meta();
        assert_eq!(meta.name, PLUGIN_NAME);
        assert_eq!(meta.api_version, Some(ApiVersion::new(5, 0)));
    }
}
