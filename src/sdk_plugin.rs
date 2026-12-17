//! `sunrise-plugin-sdk` host binding for the Chunky engine.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_plugin_sdk::chunk_world::{ChunkTicketId, ChunkTicketOwner, ChunkWorldHost};
use sunrise_plugin_sdk::folia::FoliaTaskId;
use sunrise_plugin_sdk::identity::WorldId;
use sunrise_plugin_sdk::prelude::{
    ApiVersion, ArgSpec, ArgumentType, CommandActor, CommandResult, CommandSpec,
    PermissionProvider, Plugin, PluginContext, PluginMeta, SdkError, SdkResult,
};
use sunrise_plugin_sdk::world::WorldUuid;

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

struct HostBinding {
    owner: Option<ChunkTicketOwner>,
    tickets: Vec<ChunkTicketId>,
    world_uuids: BTreeMap<String, WorldUuid>,
}

/// Thread-safe facade over [`ChunkyEngine`], shared with the command handler.
pub struct ChunkySdkService {
    engine: Mutex<ChunkyEngine>,
    data_dir: Mutex<Option<PathBuf>>,
    host: Mutex<HostBinding>,
}

impl ChunkySdkService {
    pub fn new() -> Self {
        Self {
            engine: Mutex::new(ChunkyEngine::new()),
            data_dir: Mutex::new(None),
            host: Mutex::new(HostBinding {
                owner: None,
                tickets: Vec::new(),
                world_uuids: BTreeMap::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ChunkyEngine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_host(&self) -> MutexGuard<'_, HostBinding> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn adopt_chunk_host(&self, owner: ChunkTicketOwner) {
        let mut host = self.lock_host();
        host.owner = Some(owner);
        host.tickets.clear();
        host.world_uuids.clear();
    }

    fn clear_chunk_host(&self) {
        let mut host = self.lock_host();
        host.owner = None;
        host.tickets.clear();
        host.world_uuids.clear();
    }

    fn check_world_uuid(
        &self,
        host: Option<&dyn ChunkWorldHost>,
        world: &str,
    ) -> Result<WorldUuid, String> {
        let world_id = WorldId::new(world).map_err(|error| error.to_string())?;
        let host_uuid = host.and_then(|host| host.world_uuid(&world_id));
        let current = host_uuid.unwrap_or_else(|| WorldUuid::for_world_id(&world_id));
        let mut binding = self.lock_host();
        if let Some(recorded) = binding.world_uuids.get(world_id.key()) {
            if *recorded != current {
                return Err(format!(
                    "world '{}' UUID changed from {recorded} to {current}; refusing pre-generation into a mismatched world",
                    world_id.key()
                ));
            }
            return Ok(*recorded);
        }
        binding
            .world_uuids
            .insert(world_id.key().to_owned(), current);
        Ok(current)
    }

    pub fn clear_world_uuids(&self) {
        self.lock_host().world_uuids.clear();
    }

    /// The tracked UUID for `world`, once resolved from the host or its deterministic fallback.
    pub fn world_uuid(&self, world: &str) -> Option<WorldUuid> {
        let world_id = WorldId::new(world).ok()?;
        self.lock_host().world_uuids.get(world_id.key()).copied()
    }

    pub fn tracked_world_uuids(&self) -> BTreeMap<String, WorldUuid> {
        self.lock_host().world_uuids.clone()
    }

    fn release_chunk_host(&self, server: &mut dyn sunrise_plugin_sdk::server::ServerContext) {
        let (owner, tickets) = {
            let mut host = self.lock_host();
            (host.owner.take(), std::mem::take(&mut host.tickets))
        };
        if let Some(owner) = owner
            && let Some(host) = server.chunk_world_host()
        {
            for ticket in tickets {
                let _ = host.remove_chunk_ticket(&owner, ticket);
            }
        }
    }

    fn hold_chunk_tickets(
        &self,
        host: &mut dyn sunrise_plugin_sdk::chunk_world::ChunkWorldHost,
        world: &sunrise_plugin_sdk::identity::WorldId,
        chunks: &[crate::ChunkPos],
    ) {
        let mut binding = self.lock_host();
        let Some(owner) = binding.owner.clone() else {
            return;
        };
        for chunk in chunks {
            let pos = sunrise_plugin_sdk::spatial::ChunkPos::new(chunk.x, chunk.z);
            if host.is_chunk_generated(world, pos) {
                continue;
            }
            loop {
                match host.add_chunk_ticket(&owner, world, pos) {
                    Ok(id) => {
                        binding.tickets.push(id);
                        break;
                    }
                    Err(_) if !binding.tickets.is_empty() => {
                        let oldest = binding.tickets.remove(0);
                        let _ = host.remove_chunk_ticket(&owner, oldest);
                    }
                    Err(_) => break,
                }
            }
            while binding.tickets.len()
                > sunrise_plugin_sdk::chunk_world::DEFAULT_MAX_TICKETS_PER_PLUGIN
            {
                let oldest = binding.tickets.remove(0);
                let _ = host.remove_chunk_ticket(&owner, oldest);
            }
        }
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
        self.tick_with_chunk_host(None, now_ms)
    }

    fn tick_with_host(
        &self,
        server: &mut dyn sunrise_plugin_sdk::server::ServerContext,
        now_ms: u64,
    ) -> Option<PollOutcome> {
        self.tick_with_chunk_host(server.chunk_world_host(), now_ms)
    }

    fn tick_with_chunk_host(
        &self,
        host: Option<&mut dyn ChunkWorldHost>,
        now_ms: u64,
    ) -> Option<PollOutcome> {
        let (state, task_world) = {
            let engine = self.lock();
            (
                engine.task().map(|task| task.state()),
                engine.task().map(|task| task.selection().world.clone()),
            )
        };
        if state == Some(TaskState::Running)
            && let Some(world) = task_world.as_deref()
            && self.check_world_uuid(host.as_deref(), world).is_err()
        {
            let _ = self.lock().pause_task(now_ms);
            let _ = self.persist(now_ms);
            return None;
        }
        let (outcome, world) = {
            let mut engine = self.lock();
            let outcome = engine.poll(now_ms, TICK_CHUNK_BUDGET).ok();
            let world = engine.task().map(|task| task.selection().world.clone());
            (outcome, world)
        };
        if let Some(outcome) = &outcome {
            if let Some(host) = host
                && !outcome.chunks.is_empty()
                && let Some(world) = world.and_then(|name| WorldId::new(name).ok())
            {
                self.hold_chunk_tickets(host, &world, &outcome.chunks);
            }
            if outcome.finished {
                let _ = self.persist(now_ms);
            }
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
        self.dispatch_with_chunk_host(request, None, now_ms)
    }

    fn dispatch_with_chunk_host(
        &self,
        request: &CommandRequest,
        host: Option<&mut dyn ChunkWorldHost>,
        now_ms: u64,
    ) -> CommandReply {
        if matches!(
            request.sub.as_deref(),
            Some("start" | "continue" | "resume")
        ) && request.sender.allowed(request.permission_node())
        {
            let world = {
                let engine = self.lock();
                match request.sub.as_deref() {
                    Some("start") => Some(
                        request
                            .arg(0)
                            .map_or_else(|| engine.selection().world.clone(), str::to_owned),
                    ),
                    Some("continue" | "resume") => engine
                        .task()
                        .map(|task| task.selection().world.clone())
                        .or_else(|| Some(engine.selection().world.clone())),
                    _ => None,
                }
            };
            if let Some(world) = world
                && let Err(error) = self.check_world_uuid(host.as_deref(), &world)
            {
                let mut reply = CommandReply::new();
                reply.line(format!("Error: {error}"));
                return reply;
            }
        }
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

/// `sunrise-plugin-sdk` descriptor for `sunrise-chunky`.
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
                .with_api_version(ApiVersion::new(8, 0)),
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
        if ctx.server().chunk_world_host().is_some() {
            self.service.adopt_chunk_host(ctx.chunk_ticket_owner());
        } else {
            self.service.clear_chunk_host();
        }
        let service = Arc::clone(&self.service);
        let owner = ctx.folia_owner();
        let id = ctx.server().global_scheduler_mut().run_at_fixed_rate(
            &owner,
            1,
            1,
            Box::new(move |server, _handle| {
                service.tick_with_host(server, now_ms());
            }),
        )?;
        self.tick_task = Some(id);
        register_commands(ctx, Arc::clone(&self.service))
    }

    fn on_disable(&mut self, ctx: &mut PluginContext<'_>) -> SdkResult<()> {
        if let Some(id) = self.tick_task.take() {
            let owner = ctx.folia_owner();
            let _ = ctx.server().global_scheduler_mut().cancel(&owner, id);
        }
        self.service.release_chunk_host(ctx.server());
        self.service.clear_world_uuids();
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
                    let reply = service.dispatch_with_chunk_host(
                        &request,
                        server.chunk_world_host(),
                        now_ms(),
                    );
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
    use sunrise_plugin_sdk::actor::VecMessageSink;
    use sunrise_plugin_sdk::live_host::LiveServerHost;
    use sunrise_plugin_sdk::manager::{PluginManager, PluginState};
    use sunrise_plugin_sdk::server::ServerContext;
    use sunrise_plugin_sdk::world::MockWorld;

    mod foreign_support {
        //! A minimal `ServerContext + CommandHost + FoliaHost` host written from scratch.
        //!
        //! This is deliberately not `LiveServerHost` or `MockServer`: it exists to prove a downstream
        //! host can implement the public integration seams itself, register host-owned commands and
        //! services through `CommandHost`, dispatch a command, and tear both registries down again.
        //! Worlds, players and plugin messaging are intentionally absent; commands and services are the
        //! surface under test.

        use std::path::{Path, PathBuf};
        use std::time::Duration;

        use sunrise_plugin_sdk::actor::{CommandActor, MessageSink, VecMessageSink};
        use sunrise_plugin_sdk::admin::{BanList, BanType, OperatorList, Whitelist};
        use sunrise_plugin_sdk::capabilities::BatchHost;
        use sunrise_plugin_sdk::command::{
            CommandDispatcher, CommandHandler, CommandOwner, CommandSpec, TabCompleter,
        };
        use sunrise_plugin_sdk::component::Component;
        use sunrise_plugin_sdk::config::{ConfigStore, MemoryConfigStore};
        use sunrise_plugin_sdk::entity::EntityId;
        use sunrise_plugin_sdk::error::{SdkError, SdkResult};
        use sunrise_plugin_sdk::event::EventBus;
        use sunrise_plugin_sdk::feedback::{FeedbackSink, RecordingFeedbackSink};
        use sunrise_plugin_sdk::folia::{
            AsyncOnceTask, AsyncRepeatingTask, AsyncScheduler, EntityScheduler, FoliaHost,
            FoliaOwner, FoliaSchedulerHandle, FoliaTaskId, GlobalRegionScheduler, OnceTask,
            RegionScheduler, RepeatingTask, TestFoliaScheduler,
        };
        use sunrise_plugin_sdk::identity::{PlayerId, PlayerRef, WorldId};
        use sunrise_plugin_sdk::lifecycle::{PluginLogger, RecordingLogger};
        use sunrise_plugin_sdk::permission::{AllowAll, PermissionProvider};
        use sunrise_plugin_sdk::player::{OfflinePlayer, Player};
        use sunrise_plugin_sdk::plugin::{ApiVersion, CommandResult, ServiceRegistry};
        use sunrise_plugin_sdk::recipe::RecipeRegistry;
        use sunrise_plugin_sdk::scheduler::TestScheduler;
        use sunrise_plugin_sdk::scoreboard::Scoreboard;
        use sunrise_plugin_sdk::server::{
            CommandHost, DynScheduler, MAX_DISPATCH_DEPTH, PluginHost, ServerContext,
        };
        use sunrise_plugin_sdk::spatial::ChunkPos;
        use sunrise_plugin_sdk::world::World;

        /// Bare host implementing every required seam with plain in-crate primitives.
        pub struct ForeignHost {
            commands: CommandDispatcher,
            services: ServiceRegistry,
            event_bus: EventBus,
            scheduler: TestScheduler,
            folia: TestFoliaScheduler,
            feedback: RecordingFeedbackSink,
            permissions: AllowAll,
            config: MemoryConfigStore,
            logger: RecordingLogger,
            data_dir: PathBuf,
            scoreboard: Scoreboard,
            ban_list: BanList,
            whitelist: Whitelist,
            operators: OperatorList,
            recipes: RecipeRegistry,
            broadcasts: Vec<Component>,
            dispatch_depth: usize,
        }

        impl Default for ForeignHost {
            fn default() -> Self {
                Self::new()
            }
        }

        impl ForeignHost {
            #[must_use]
            pub fn new() -> Self {
                Self {
                    commands: CommandDispatcher::new(),
                    services: ServiceRegistry::new(),
                    event_bus: EventBus::new(),
                    scheduler: TestScheduler::new(),
                    folia: TestFoliaScheduler::new(),
                    feedback: RecordingFeedbackSink::new(),
                    permissions: AllowAll,
                    config: MemoryConfigStore::new(),
                    logger: RecordingLogger::new(),
                    data_dir: PathBuf::from("foreign-host-data"),
                    scoreboard: Scoreboard::new(),
                    ban_list: BanList::new(BanType::Name),
                    whitelist: Whitelist::new(false),
                    operators: OperatorList::new(),
                    recipes: RecipeRegistry::new(),
                    broadcasts: Vec::new(),
                    dispatch_depth: 0,
                }
            }

            #[must_use]
            pub fn commands(&self) -> &CommandDispatcher {
                &self.commands
            }

            #[must_use]
            pub fn broadcasts(&self) -> &[Component] {
                &self.broadcasts
            }

            /// Dispatches `line` as the console, temporarily lifting the dispatcher out so the command
            /// handler can borrow this host mutably.
            pub fn dispatch_command(
                &mut self,
                line: &str,
                sink: &mut dyn MessageSink,
            ) -> SdkResult<CommandResult> {
                let dispatcher = std::mem::take(&mut self.commands);
                let result = dispatcher.dispatch(&CommandActor::console(), self, line, sink);
                self.commands = dispatcher;
                result
            }
        }

        impl ServerContext for ForeignHost {
            fn with_world(&mut self, _id: &WorldId, _f: &mut dyn FnMut(&mut dyn World)) -> bool {
                false
            }

            /// This double has no batch engine, and saying so explicitly is what every host must do:
            /// the accessor has no default, so omitting it would not compile (see the `compile_fail`
            /// doctest on `ServerContext::batch_host`).
            fn batch_host(&mut self) -> Option<&mut dyn BatchHost> {
                None
            }

            fn chunk_world_host(
                &mut self,
            ) -> Option<&mut dyn sunrise_plugin_sdk::chunk_world::ChunkWorldHost> {
                None
            }

            fn display_host(
                &mut self,
            ) -> Option<&mut dyn sunrise_plugin_sdk::display::DisplayHost> {
                None
            }

            fn inventory_tx_host(
                &mut self,
            ) -> Option<&mut dyn sunrise_plugin_sdk::inventory_tx::InventoryTxHost> {
                None
            }

            fn network_host(
                &mut self,
            ) -> Option<&mut dyn sunrise_plugin_sdk::network::NetworkHost> {
                None
            }

            fn custom_entity_host(
                &mut self,
            ) -> Option<&mut dyn sunrise_plugin_sdk::custom_entity::CustomEntityHost> {
                None
            }

            fn effect_host(&mut self) -> Option<&mut dyn sunrise_plugin_sdk::effect::EffectHost> {
                None
            }

            fn hologram_host(
                &mut self,
            ) -> Option<&mut dyn sunrise_plugin_sdk::hologram::HologramHost> {
                None
            }

            fn player_by_entity(&self, _id: EntityId) -> Option<PlayerId> {
                None
            }

            fn is_primary_thread(&self) -> bool {
                true
            }

            fn tick_phase(&self) -> sunrise_plugin_sdk::server::TickPhase {
                sunrise_plugin_sdk::server::TickPhase::Idle
            }

            fn world_ids(&self) -> Vec<WorldId> {
                Vec::new()
            }

            fn online_players(&self) -> Vec<PlayerRef> {
                Vec::new()
            }

            fn with_player(&mut self, _id: PlayerId, _f: &mut dyn FnMut(&mut dyn Player)) -> bool {
                false
            }

            fn player_by_name(&self, _name: &str) -> Option<PlayerId> {
                None
            }

            fn online_player_ids(&self) -> Vec<PlayerId> {
                Vec::new()
            }

            fn offline_player(&self, _id: PlayerId) -> Option<&dyn OfflinePlayer> {
                None
            }

            fn offline_player_by_name(&self, _name: &str) -> Option<&dyn OfflinePlayer> {
                None
            }

            fn broadcast(&mut self, msg: &Component) {
                self.broadcasts.push(msg.clone());
            }

            fn feedback_mut(&mut self) -> &mut dyn FeedbackSink {
                &mut self.feedback
            }

            fn permissions(&self) -> &dyn PermissionProvider {
                &self.permissions
            }

            fn permissions_mut(&mut self) -> &mut dyn PermissionProvider {
                &mut self.permissions
            }

            fn config(&self) -> &dyn ConfigStore {
                &self.config
            }

            fn logger(&self) -> &dyn PluginLogger {
                &self.logger
            }

            fn data_dir(&self) -> &Path {
                &self.data_dir
            }

            fn folia_handle(&self) -> FoliaSchedulerHandle {
                self.folia.folia_handle()
            }

            fn scheduler_mut(&mut self) -> &mut dyn DynScheduler {
                &mut self.scheduler
            }

            fn services(&self) -> &ServiceRegistry {
                &self.services
            }

            fn services_mut(&mut self) -> &mut ServiceRegistry {
                &mut self.services
            }

            fn scoreboard(&self) -> &Scoreboard {
                &self.scoreboard
            }

            fn scoreboard_mut(&mut self) -> &mut Scoreboard {
                &mut self.scoreboard
            }

            fn ban_list_mut(&mut self) -> &mut BanList {
                &mut self.ban_list
            }

            fn whitelist_mut(&mut self) -> &mut Whitelist {
                &mut self.whitelist
            }

            fn operators_mut(&mut self) -> &mut OperatorList {
                &mut self.operators
            }

            fn register_command(
                &mut self,
                owner: CommandOwner<'_>,
                spec: CommandSpec,
                handler: CommandHandler,
            ) -> SdkResult<()> {
                self.commands.register(owner, spec, handler)
            }

            fn register_command_with_completer(
                &mut self,
                owner: CommandOwner<'_>,
                spec: CommandSpec,
                handler: CommandHandler,
                completer: TabCompleter,
            ) -> SdkResult<()> {
                self.commands
                    .register_with_completer(owner, spec, handler, completer)
            }

            fn recipes_mut(&mut self) -> &mut RecipeRegistry {
                &mut self.recipes
            }

            fn event_bus(&self) -> &EventBus {
                &self.event_bus
            }

            fn event_bus_mut(&mut self) -> &mut EventBus {
                &mut self.event_bus
            }

            fn global_scheduler_mut(&mut self) -> &mut dyn GlobalRegionScheduler {
                &mut self.folia
            }

            fn region_scheduler_mut(&mut self) -> &mut dyn RegionScheduler {
                &mut self.folia
            }

            fn entity_scheduler_mut(&mut self) -> &mut dyn EntityScheduler {
                &mut self.folia
            }

            fn async_scheduler_mut(&mut self) -> &mut dyn AsyncScheduler {
                &mut self.folia
            }

            fn dispatch_depth(&self) -> usize {
                self.dispatch_depth
            }

            fn enter_dispatch(&mut self) -> SdkResult<()> {
                if self.dispatch_depth >= MAX_DISPATCH_DEPTH {
                    return Err(SdkError::PluginError(format!(
                        "max event dispatch depth ({MAX_DISPATCH_DEPTH}) exceeded"
                    )));
                }
                self.dispatch_depth += 1;
                Ok(())
            }

            fn exit_dispatch(&mut self) {
                self.dispatch_depth = self.dispatch_depth.saturating_sub(1);
            }
        }

        impl CommandHost for ForeignHost {
            fn commands_mut(&mut self) -> &mut CommandDispatcher {
                &mut self.commands
            }
        }

        impl FoliaHost for ForeignHost {
            fn cancel_plugin(&mut self, plugin: &str) -> usize {
                self.folia.cancel_all_for_plugin(plugin)
            }
        }

        impl PluginHost for ForeignHost {
            fn cancel_plugin_tasks(&mut self, name: &str) -> usize {
                self.scheduler.cancel_plugin_tasks(name)
            }

            fn revoke_plugin_generations(&mut self, name: &str) {
                let _ = self.scheduler.cancel_plugin_tasks(name);
                let _ = self.folia.cancel_all_for_plugin(name);
            }
        }

        impl GlobalRegionScheduler for ForeignHost {
            fn run(&mut self, owner: &FoliaOwner, task: OnceTask) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as GlobalRegionScheduler>::run(&mut self.folia, owner, task)
            }

            fn run_delayed(
                &mut self,
                owner: &FoliaOwner,
                delay: u64,
                task: OnceTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as GlobalRegionScheduler>::run_delayed(
                    &mut self.folia,
                    owner,
                    delay,
                    task,
                )
            }

            fn run_at_fixed_rate(
                &mut self,
                owner: &FoliaOwner,
                delay: u64,
                period: u64,
                task: RepeatingTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as GlobalRegionScheduler>::run_at_fixed_rate(
                    &mut self.folia,
                    owner,
                    delay,
                    period,
                    task,
                )
            }

            fn cancel(&mut self, owner: &FoliaOwner, id: FoliaTaskId) -> SdkResult<()> {
                <TestFoliaScheduler as GlobalRegionScheduler>::cancel(&mut self.folia, owner, id)
            }
        }

        impl RegionScheduler for ForeignHost {
            fn run(
                &mut self,
                owner: &FoliaOwner,
                world: WorldId,
                chunk: ChunkPos,
                task: OnceTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as RegionScheduler>::run(
                    &mut self.folia,
                    owner,
                    world,
                    chunk,
                    task,
                )
            }

            fn run_delayed(
                &mut self,
                owner: &FoliaOwner,
                world: WorldId,
                chunk: ChunkPos,
                delay: u64,
                task: OnceTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as RegionScheduler>::run_delayed(
                    &mut self.folia,
                    owner,
                    world,
                    chunk,
                    delay,
                    task,
                )
            }

            fn run_at_fixed_rate(
                &mut self,
                owner: &FoliaOwner,
                world: WorldId,
                chunk: ChunkPos,
                delay: u64,
                period: u64,
                task: RepeatingTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as RegionScheduler>::run_at_fixed_rate(
                    &mut self.folia,
                    owner,
                    world,
                    chunk,
                    delay,
                    period,
                    task,
                )
            }

            fn cancel(&mut self, owner: &FoliaOwner, id: FoliaTaskId) -> SdkResult<()> {
                <TestFoliaScheduler as RegionScheduler>::cancel(&mut self.folia, owner, id)
            }
        }

        impl EntityScheduler for ForeignHost {
            fn run(
                &mut self,
                owner: &FoliaOwner,
                entity: EntityId,
                task: OnceTask,
                retired: Option<OnceTask>,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as EntityScheduler>::run(
                    &mut self.folia,
                    owner,
                    entity,
                    task,
                    retired,
                )
            }

            fn run_delayed(
                &mut self,
                owner: &FoliaOwner,
                entity: EntityId,
                delay: u64,
                task: OnceTask,
                retired: Option<OnceTask>,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as EntityScheduler>::run_delayed(
                    &mut self.folia,
                    owner,
                    entity,
                    delay,
                    task,
                    retired,
                )
            }

            fn run_at_fixed_rate(
                &mut self,
                owner: &FoliaOwner,
                entity: EntityId,
                delay: u64,
                period: u64,
                task: RepeatingTask,
                retired: Option<OnceTask>,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as EntityScheduler>::run_at_fixed_rate(
                    &mut self.folia,
                    owner,
                    entity,
                    delay,
                    period,
                    task,
                    retired,
                )
            }

            fn cancel(&mut self, owner: &FoliaOwner, id: FoliaTaskId) -> SdkResult<()> {
                <TestFoliaScheduler as EntityScheduler>::cancel(&mut self.folia, owner, id)
            }
        }

        impl AsyncScheduler for ForeignHost {
            fn run_now(
                &mut self,
                owner: &FoliaOwner,
                task: AsyncOnceTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as AsyncScheduler>::run_now(&mut self.folia, owner, task)
            }

            fn run_delayed(
                &mut self,
                owner: &FoliaOwner,
                delay: Duration,
                task: AsyncOnceTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as AsyncScheduler>::run_delayed(
                    &mut self.folia,
                    owner,
                    delay,
                    task,
                )
            }

            fn run_at_fixed_rate(
                &mut self,
                owner: &FoliaOwner,
                delay: Duration,
                period: Duration,
                task: AsyncRepeatingTask,
            ) -> SdkResult<FoliaTaskId> {
                <TestFoliaScheduler as AsyncScheduler>::run_at_fixed_rate(
                    &mut self.folia,
                    owner,
                    delay,
                    period,
                    task,
                )
            }

            fn cancel(&mut self, owner: &FoliaOwner, id: FoliaTaskId) -> SdkResult<()> {
                <TestFoliaScheduler as AsyncScheduler>::cancel(&mut self.folia, owner, id)
            }
        }

        #[cfg(test)]
        mod tests {
            use std::sync::Arc;
            use std::sync::atomic::{AtomicUsize, Ordering};

            use sunrise_plugin_sdk::manager::{Plugin, PluginContext, PluginManager, PluginState};
            use sunrise_plugin_sdk::plugin::PluginMeta;

            use super::*;

            #[derive(Debug, PartialEq, Eq)]
            struct HostMarker {
                label: &'static str,
            }

            fn counted_handler(calls: Arc<AtomicUsize>) -> CommandHandler {
                Box::new(move |_ctx, server, sink| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    server.broadcast(&Component::text("host"));
                    sink.send_message("host");
                    CommandResult::Ok(Some("host".to_owned()))
                })
            }

            struct CommandThief {
                meta: PluginMeta,
            }

            impl Plugin for CommandThief {
                fn meta(&self) -> &PluginMeta {
                    &self.meta
                }

                fn on_enable(&mut self, ctx: &mut PluginContext<'_>) -> SdkResult<()> {
                    ctx.register_command(
                        CommandSpec::new("sunrise"),
                        Box::new(|_ctx, _server, _sink| CommandResult::Ok(None)),
                    )
                }
            }

            struct ServiceThief {
                meta: PluginMeta,
            }

            impl Plugin for ServiceThief {
                fn meta(&self) -> &PluginMeta {
                    &self.meta
                }

                fn on_enable(&mut self, ctx: &mut PluginContext<'_>) -> SdkResult<()> {
                    ctx.register_service(Arc::new(HostMarker { label: "rogue" }))
                }
            }

            fn rogue_meta() -> PluginMeta {
                PluginMeta::new("rogue", "1.0.0").with_api_version(ApiVersion::new(8, 0))
            }

            #[test]
            fn command_dispatch_and_teardown_through_public_surface() -> SdkResult<()> {
                let mut host = ForeignHost::new();
                let calls = Arc::new(AtomicUsize::new(0));

                host.register_host_command(
                    CommandSpec::new("sunrise").alias("sr"),
                    counted_handler(Arc::clone(&calls)),
                )?;
                assert_eq!(host.commands().command_count(), 1);

                let mut sink = VecMessageSink::new();
                assert_eq!(
                    host.dispatch_command("/sr", &mut sink)?,
                    CommandResult::Ok(Some("host".to_owned()))
                );
                assert_eq!(calls.load(Ordering::SeqCst), 1);
                assert_eq!(host.broadcasts().len(), 1);
                assert!(sink.messages().iter().any(|message| message == "host"));

                assert_eq!(host.unregister_host_commands(), 1);
                assert_eq!(host.commands().command_count(), 0);

                let mut sink = VecMessageSink::new();
                assert!(matches!(
                    host.dispatch_command("/sr", &mut sink),
                    Err(SdkError::CommandNotFound(_))
                ));
                assert_eq!(calls.load(Ordering::SeqCst), 1);
                Ok(())
            }

            #[test]
            fn service_get_after_register_and_plugin_cannot_replace_it() -> SdkResult<()> {
                let mut host = ForeignHost::new();
                host.register_host_service(Arc::new(HostMarker { label: "host" }))?;

                let seen = host.services().get::<HostMarker>();
                assert_eq!(seen.as_deref(), Some(&HostMarker { label: "host" }));

                let mut manager = PluginManager::new();
                manager.register(Box::new(ServiceThief { meta: rogue_meta() }))?;
                let enabled = manager.enable_all(&mut host)?;
                assert!(enabled.is_empty());
                assert!(matches!(
                    manager.state("rogue"),
                    Some(PluginState::Failed(_))
                ));

                let seen = host.services().get::<HostMarker>();
                assert_eq!(seen.as_deref(), Some(&HostMarker { label: "host" }));

                assert_eq!(host.unregister_host_services(), 1);
                assert!(!host.services().contains::<HostMarker>());
                Ok(())
            }

            #[test]
            fn plugin_cannot_take_over_host_command() -> SdkResult<()> {
                let mut host = ForeignHost::new();
                let calls = Arc::new(AtomicUsize::new(0));
                host.register_host_command(
                    CommandSpec::new("sunrise"),
                    counted_handler(Arc::clone(&calls)),
                )?;

                let mut manager = PluginManager::new();
                manager.register(Box::new(CommandThief { meta: rogue_meta() }))?;
                let enabled = manager.enable_all(&mut host)?;
                assert!(enabled.is_empty());
                assert!(matches!(
                    manager.state("rogue"),
                    Some(PluginState::Failed(_))
                ));

                assert_eq!(host.commands().command_count(), 1);
                let mut sink = VecMessageSink::new();
                assert_eq!(
                    host.dispatch_command("/sunrise", &mut sink)?,
                    CommandResult::Ok(Some("host".to_owned()))
                );
                assert_eq!(calls.load(Ordering::SeqCst), 1);
                Ok(())
            }

            /// `with_container_world` is defaulted, so a host written before 4.0.0 keeps compiling and
            /// reports "no container support" instead of gaining a required method.
            #[test]
            fn foreign_host_reports_no_container_capability() -> SdkResult<()> {
                let mut host = ForeignHost::new();
                let world = WorldId::new("overworld")?;
                let mut called = false;
                assert!(!host.with_container_world(&world, &mut |_view| called = true));
                assert!(!called);
                Ok(())
            }
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sunrise-chunky-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn dispatch_live(host: &mut LiveServerHost, line: &str) -> SdkResult<()> {
        let mut target = LiveServerHost::new();
        let mut sink = VecMessageSink::new();
        host.commands()
            .dispatch(&CommandActor::console(), &mut target, line, &mut sink)?;
        Ok(())
    }

    #[test]
    fn the_plugin_declares_the_v50_api() {
        let plugin = ChunkyPlugin::new();
        let meta = plugin.meta();
        assert_eq!(meta.name, PLUGIN_NAME);
        assert_eq!(meta.api_version, Some(ApiVersion::new(8, 0)));
    }

    #[test]
    fn adopts_chunk_world_host_and_cleans_tickets_on_disable_and_reload() -> SdkResult<()> {
        let plugin = ChunkyPlugin::new();
        let service = plugin.service();
        let mut manager = PluginManager::new();
        manager.register(Box::new(plugin))?;
        let mut host = LiveServerHost::new();
        let world_id = sunrise_plugin_sdk::identity::WorldId::new("minecraft:overworld")?;
        host.server_mut()
            .add_world(MockWorld::new(world_id.clone()));
        manager.enable_all(&mut host)?;
        assert_eq!(manager.state(PLUGIN_NAME), Some(&PluginState::Enabled));
        let old_owner = service.lock_host().owner.clone().expect("owner adopted");
        assert_eq!(old_owner.plugin_name(), PLUGIN_NAME);

        let dir = temp_dir("adopt");
        service.set_data_dir(dir.clone())?;
        dispatch_live(&mut host, "/chunky radius 16")?;
        dispatch_live(&mut host, "/chunky start")?;
        assert!(service.has_task());
        host.advance_folia(1);
        assert!(!service.lock_host().tickets.is_empty());
        let chunk_host = host
            .chunk_world_host()
            .ok_or_else(|| SdkError::Unsupported("chunk world host".to_owned()))?;
        assert!(chunk_host.ticket_count(&old_owner) > 0);
        assert!(
            chunk_host
                .is_chunk_generated(&world_id, sunrise_plugin_sdk::spatial::ChunkPos::new(0, 0))
        );

        manager.disable_plugin(PLUGIN_NAME, &mut host)?;
        assert_eq!(manager.state(PLUGIN_NAME), Some(&PluginState::Disabled));
        assert!(host.folia().folia_handle().is_empty());
        assert!(service.lock_host().owner.is_none());
        assert!(service.lock_host().tickets.is_empty());
        assert_eq!(
            host.chunk_world_host()
                .map(|chunk_host| chunk_host.ticket_count(&old_owner)),
            Some(0)
        );

        manager.enable_plugin(PLUGIN_NAME, &mut host)?;
        let new_owner = service.lock_host().owner.clone().expect("new owner");
        assert_eq!(new_owner.plugin_name(), PLUGIN_NAME);
        assert_ne!(new_owner.generation(), old_owner.generation());
        let stale = host
            .chunk_world_host()
            .expect("chunk host")
            .add_chunk_ticket(
                &old_owner,
                &world_id,
                sunrise_plugin_sdk::spatial::ChunkPos::new(1, 1),
            );
        assert!(stale.is_err());

        manager.disable_all(&mut host)?;
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn falls_back_without_chunk_world_host_and_reloads_cleanly() -> SdkResult<()> {
        let plugin = ChunkyPlugin::new();
        let service = plugin.service();
        let mut manager = PluginManager::new();
        manager.register(Box::new(plugin))?;
        let mut host = foreign_support::ForeignHost::new();
        manager.enable_all(&mut host)?;
        assert!(host.chunk_world_host().is_none());
        assert!(service.lock_host().owner.is_none());

        let dir = temp_dir("fallback");
        service.set_data_dir(dir.clone())?;
        let mut sink = VecMessageSink::new();
        host.dispatch_command("/chunky radius 16", &mut sink)?;
        host.dispatch_command("/chunky start", &mut sink)?;
        assert!(service.has_task());
        let outcome = service.tick_with_host(&mut host, now_ms());
        assert!(outcome.is_some());
        assert!(service.lock_host().owner.is_none());
        assert!(service.lock_host().tickets.is_empty());

        manager.disable_plugin(PLUGIN_NAME, &mut host)?;
        assert_eq!(manager.state(PLUGIN_NAME), Some(&PluginState::Disabled));
        manager.enable_plugin(PLUGIN_NAME, &mut host)?;
        assert!(service.lock_host().owner.is_none());
        assert!(service.lock_host().tickets.is_empty());
        manager.disable_all(&mut host)?;
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
