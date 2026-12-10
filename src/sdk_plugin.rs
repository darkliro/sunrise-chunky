//! `sunrise-plugin-sdk` v3.3.0 host binding for the Chunky engine.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_plugin_sdk::prelude::{
    ArgSpec, ArgumentType, CommandActor, CommandResult, CommandSpec, PermissionProvider, Plugin,
    PluginContext, PluginMeta, SdkResult,
};

use crate::Selection;
use crate::command::CommandReply;
use crate::command::parse::{CommandRequest, Sender};
use crate::command::parse_with_sender;
use crate::engine::ChunkyEngine;
use crate::task::TaskState;

/// The plugin manifest name used by the SDK manager.
pub const PLUGIN_NAME: &str = "sunrise-chunky";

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

/// `sunrise-plugin-sdk` v3.3.0 descriptor for `sunrise-chunky`.
pub struct ChunkyPlugin {
    meta: PluginMeta,
    service: Arc<ChunkySdkService>,
}

impl ChunkyPlugin {
    pub fn new() -> Self {
        Self::with_service(Arc::new(ChunkySdkService::new()))
    }

    pub fn with_service(service: Arc<ChunkySdkService>) -> Self {
        Self {
            meta: PluginMeta::new(PLUGIN_NAME, env!("CARGO_PKG_VERSION")),
            service,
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
        register_commands(ctx, Arc::clone(&self.service))
    }

    fn on_disable(&mut self, _ctx: &mut PluginContext<'_>) -> SdkResult<()> {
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
