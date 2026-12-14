//! End-to-end lifecycle test for `sunrise-chunky` as a `sunrise-plugin-sdk` plugin.

use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_chunky::sdk_plugin::{ChunkyPlugin, ChunkySdkService, PLUGIN_NAME, SNAPSHOT_FILE};
use sunrise_chunky::task::TaskState;
use sunrise_plugin_sdk::actor::{CommandActor, VecMessageSink};
use sunrise_plugin_sdk::error::SdkResult;
use sunrise_plugin_sdk::identity::{PlayerId, PlayerRef, WorldId};
use sunrise_plugin_sdk::live_host::LiveServerHost;
use sunrise_plugin_sdk::manager::{PluginManager, PluginState};
use sunrise_plugin_sdk::player::MockPlayer;
use sunrise_plugin_sdk::plugin::CommandResult;
use sunrise_plugin_sdk::spatial::Location;
use sunrise_plugin_sdk::world::MockWorld;

fn dispatch(
    host: &mut LiveServerHost,
    actor: &CommandActor,
    line: &str,
) -> (SdkResult<CommandResult>, Vec<String>) {
    let dispatcher = std::mem::take(host.commands_mut());
    let mut sink = VecMessageSink::new();
    let result = dispatcher.dispatch(actor, host, line, &mut sink);
    *host.commands_mut() = dispatcher;
    (result, sink.messages().to_vec())
}

fn temp_data_dir(label: &str) -> std::path::PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    std::env::temp_dir().join(format!(
        "sunrise-chunky-{label}-{}-{stamp}",
        std::process::id()
    ))
}

#[test]
fn chunky_plugin_boots_serves_commands_and_tears_down() -> SdkResult<()> {
    let data_dir = temp_data_dir("boot");
    let _ = std::fs::remove_dir_all(&data_dir);
    let world = WorldId::new("minecraft:overworld")?;
    let player = PlayerId::new(0x1234_5678_9abc_def0_1234_5678_9abc_def0);
    let spawn = Location::at(world.clone(), 32.0, 64.0, -48.0);

    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(data_dir.clone());
    host.server_mut().add_world(MockWorld::new(world));
    host.server_mut()
        .add_player(MockPlayer::new(player, "Steve", spawn.clone()));

    let mut manager = PluginManager::new();
    manager.register(Box::new(ChunkyPlugin::new()))?;
    assert_eq!(
        manager.enable_all(&mut host)?,
        vec![sunrise_chunky::sdk_plugin::PLUGIN_NAME]
    );
    assert_eq!(
        manager.state(sunrise_chunky::sdk_plugin::PLUGIN_NAME),
        Some(&PluginState::Enabled)
    );
    assert_eq!(host.commands().command_count(), 1);

    let service = host.services().require::<ChunkySdkService>()?;
    let console = CommandActor::console();

    let (result, messages) = dispatch(&mut host, &console, "/chunky world minecraft:the_nether");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("the_nether"), "messages: {messages:?}");
    assert_eq!(service.selection().world, "minecraft:the_nether");

    let (result, messages) = dispatch(&mut host, &console, "/chunky shape circle");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("circle"), "messages: {messages:?}");
    assert_eq!(service.selection().shape, sunrise_chunky::ShapeKind::Circle);

    let (result, messages) = dispatch(&mut host, &console, "/chunky radius 64");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("64"), "messages: {messages:?}");
    assert_eq!(service.selection().radius_x, 64.0);
    assert_eq!(service.selection().radius_z, 64.0);

    let (result, messages) = dispatch(&mut host, &console, "/chunky start");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("Started"), "messages: {messages:?}");
    assert_eq!(service.task_state(), Some(TaskState::Running));

    let (result, messages) = dispatch(&mut host, &console, "/chunky status");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(
        messages.iter().any(|line| line.contains("0.00%")),
        "messages: {messages:?}"
    );

    let (result, messages) = dispatch(&mut host, &console, "/chunky pause");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("Paused"), "messages: {messages:?}");
    assert_eq!(service.task_state(), Some(TaskState::Paused));

    let (result, messages) = dispatch(&mut host, &console, "/chunky continue");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("Resumed"), "messages: {messages:?}");
    assert_eq!(service.task_state(), Some(TaskState::Running));

    let actor = CommandActor::player(PlayerRef::new(player, "Steve"), Some(spawn.clone()));
    let (result, messages) = dispatch(&mut host, &actor, "/chunky center");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("32"), "messages: {messages:?}");
    assert_eq!(
        (service.selection().center_x, service.selection().center_z),
        (32.0, -48.0)
    );

    let (result, messages) = dispatch(&mut host, &console, "/chunky cancel");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("Cancelled"), "messages: {messages:?}");
    assert_eq!(service.task_state(), Some(TaskState::Cancelled));

    let (result, _) = dispatch(&mut host, &console, "/chunky shape square");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    let (result, _) = dispatch(&mut host, &console, "/chunky radius 2");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    let (result, _) = dispatch(&mut host, &console, "/chunky start");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert_eq!(service.task_state(), Some(TaskState::Running));

    let before = service.progress().expect("progress after start");
    assert_eq!(before.completed, 0);
    host.advance_folia(1);
    let advanced = service.progress().expect("progress after one tick");
    assert_eq!(service.task_state(), Some(TaskState::Running));
    assert!(
        advanced.completed > before.completed,
        "progress: {advanced:?}"
    );
    assert!(
        advanced.completed < advanced.total,
        "progress: {advanced:?}"
    );

    host.advance_folia(1);
    let completed = service.progress().expect("progress after two ticks");
    assert_eq!(service.task_state(), Some(TaskState::Completed));
    assert_eq!(completed.completed, completed.total);

    let (result, _) = dispatch(&mut host, &console, "/chunky start");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert_eq!(service.task_state(), Some(TaskState::Running));

    manager.disable_all(&mut host)?;
    assert_eq!(
        manager.state(sunrise_chunky::sdk_plugin::PLUGIN_NAME),
        Some(&PluginState::Disabled)
    );
    assert_eq!(service.task_state(), Some(TaskState::Paused));
    assert_eq!(host.commands().command_count(), 0);
    assert_eq!(host.event_bus().listener_count(), 0);
    assert!(host.services().get::<ChunkySdkService>().is_none());
    assert!(host.services().is_empty());
    assert!(host.folia().folia_handle().is_empty());
    assert_eq!(
        host.folia_mut()
            .cancel_all_for_plugin(sunrise_chunky::sdk_plugin::PLUGIN_NAME),
        0
    );
    assert_eq!(service.selection().world, "minecraft:the_nether");
    let _ = std::fs::remove_dir_all(&data_dir);
    Ok(())
}

#[test]
fn task_snapshot_survives_disable_and_reenable() -> SdkResult<()> {
    let data_dir = temp_data_dir("lifecycle");
    let _ = std::fs::remove_dir_all(&data_dir);
    let snapshot_path = data_dir.join(PLUGIN_NAME).join(SNAPSHOT_FILE);

    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(data_dir.clone());
    let mut manager = PluginManager::new();
    manager.register(Box::new(ChunkyPlugin::new()))?;
    manager.enable_all(&mut host)?;
    let service = host.services().require::<ChunkySdkService>()?;
    let console = CommandActor::console();

    let (result, _) = dispatch(&mut host, &console, "/chunky shape square");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    let (result, _) = dispatch(&mut host, &console, "/chunky radius 2");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    let (result, messages) = dispatch(&mut host, &console, "/chunky start");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("Started"), "messages: {messages:?}");
    assert!(snapshot_path.is_file(), "start writes the snapshot");

    host.advance_folia(1);
    let before = service.progress().expect("progress after one tick");
    assert!(before.completed > 0 && before.completed < before.total);

    manager.disable_all(&mut host)?;
    assert_eq!(service.task_state(), Some(TaskState::Paused));
    assert!(snapshot_path.is_file(), "disable keeps the paused snapshot");

    let mut restarted = LiveServerHost::new();
    restarted.server_mut().set_data_dir(data_dir.clone());
    let mut manager = PluginManager::new();
    manager.register(Box::new(ChunkyPlugin::new()))?;
    manager.enable_all(&mut restarted)?;
    let service = restarted.services().require::<ChunkySdkService>()?;
    assert_eq!(service.task_state(), Some(TaskState::Paused));
    assert_eq!(
        service.progress().expect("restored progress").completed,
        before.completed
    );

    let (result, messages) = dispatch(&mut restarted, &console, "/chunky continue");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    assert!(messages[0].contains("Resumed"), "messages: {messages:?}");
    for _ in 0..8 {
        if service.task_state() == Some(TaskState::Completed) {
            break;
        }
        restarted.advance_folia(1);
    }
    assert_eq!(service.task_state(), Some(TaskState::Completed));
    let done = service.progress().expect("final progress");
    assert_eq!(done.completed, done.total);

    manager.disable_all(&mut restarted)?;
    assert!(!snapshot_path.exists(), "completed task leaves no snapshot");
    let _ = std::fs::remove_dir_all(&data_dir);
    Ok(())
}
