//! `sunrise-plugin-sdk` v3.5.0 host binding for the Chunky engine.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_plugin_sdk::folia::FoliaTaskId;
use sunrise_plugin_sdk::prelude::{
    ApiVersion, ArgSpec, ArgumentType, CommandActor, CommandResult, CommandSpec,
    PermissionProvider, Plugin, PluginContext, PluginMeta, SdkResult,
};

use crate::Selection;
use crate::command::CommandReply;
use crate::command::parse::{CommandRequest, Sender};
use crate::command::parse_with_sender;
use crate::engine::ChunkyEngine;
use crate::task::{PollOutcome, Progress, TaskState};

/// The plugin manifest name used by the SDK manager.
pub const PLUGIN_NAME: &str = "sunrise-chunky";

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
}

impl ChunkySdkService {
    pub fn new() -> Self {
        Self {
            engine: Mutex::new(ChunkyEngine::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ChunkyEngine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Advances a running task by at most one tick's chunk budget.
    pub fn tick(&self, now_ms: u64) -> Option<PollOutcome> {
        self.lock().poll(now_ms, TICK_CHUNK_BUDGET).ok()
    }

    /// The current task's progress, if one has been started.
    pub fn progress(&self) -> Option<Progress> {
        self.lock().task().map(|task| task.progress_at(now_ms()))
    }

    /// Routes one parsed request against the engine.
    pub fn dispatch(&self, request: &CommandRequest, now_ms: u64) -> CommandReply {
        self.lock().dispatch(request, now_ms)
    }

    /// Cancels a running or paused task; completed tasks are already terminal.
    pub fn shutdown(&self) {
        let mut engine = self.lock();
        let active = engine
            .task()
            .is_some_and(|task| !task.state().is_terminal());
        if active {
            let _ = engine.cancel_task(now_ms());
        }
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
                .with_api_version(ApiVersion::new(3, 5)),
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
        self.service.shutdown();
        Ok(())
    }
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
