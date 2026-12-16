//! `WorldUuid` tracking, mismatch pausing and disable cleanup for the SDK binding.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use sunrise_chunky::command::parse;
use sunrise_chunky::sdk_plugin::{ChunkyPlugin, ChunkySdkService, PLUGIN_NAME};
use sunrise_chunky::task::TaskState;
use sunrise_plugin_sdk::actor::{CommandActor, VecMessageSink};
use sunrise_plugin_sdk::error::SdkResult;
use sunrise_plugin_sdk::identity::WorldId;
use sunrise_plugin_sdk::live_host::LiveServerHost;
use sunrise_plugin_sdk::manager::{PluginManager, PluginState};
use sunrise_plugin_sdk::plugin::CommandResult;
use sunrise_plugin_sdk::world::{MockWorld, WorldUuid};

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

fn temp_data_dir(label: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    std::env::temp_dir().join(format!(
        "sunrise-chunky-{label}-{}-{stamp}",
        std::process::id()
    ))
}

#[test]
fn tracks_world_uuid_pauses_on_mismatch_and_clears_on_disable() -> SdkResult<()> {
    let data_dir = temp_data_dir("uuid");
    let _ = std::fs::remove_dir_all(&data_dir);
    let world = WorldId::new("minecraft:overworld")?;
    let original_uuid = WorldUuid::new(0x1111_2222_3333_4444);
    let replacement_uuid = WorldUuid::new(0x9999_aaaa_bbbb_cccc);

    let mut host = LiveServerHost::new();
    host.server_mut().set_data_dir(data_dir.clone());
    host.server_mut()
        .add_world(MockWorld::new(world.clone()).with_uuid(original_uuid));
    let mut manager = PluginManager::new();
    manager.register(Box::new(ChunkyPlugin::new()))?;
    manager.enable_all(&mut host)?;
    let service = host.services().require::<ChunkySdkService>()?;
    let console = CommandActor::console();

    let (result, _) = dispatch(&mut host, &console, "/chunky radius 32");
    assert!(matches!(result, Ok(CommandResult::Ok(None))));
    let (result, messages) = dispatch(&mut host, &console, "/chunky start");
    assert!(
        matches!(result, Ok(CommandResult::Ok(None))),
        "{messages:?}"
    );
    assert!(messages[0].contains("Started"), "{messages:?}");
    assert_eq!(
        service.world_uuid("minecraft:overworld"),
        Some(original_uuid)
    );
    assert_eq!(service.tracked_world_uuids().len(), 1);

    host.advance_folia(1);
    let before = service.progress().expect("progress after one tick");
    assert_eq!(service.task_state(), Some(TaskState::Running));
    assert!(before.completed > 0 && before.completed < before.total);

    host.server_mut()
        .add_world(MockWorld::new(world.clone()).with_uuid(replacement_uuid));
    host.advance_folia(1);
    assert_eq!(service.task_state(), Some(TaskState::Paused));
    let after = service.progress().expect("progress after mismatch");
    assert_eq!(after.completed, before.completed);

    let (result, messages) = dispatch(&mut host, &console, "/chunky continue");
    assert!(
        matches!(result, Ok(CommandResult::Ok(None))),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|line| line.contains("UUID")),
        "continue must reject a mismatched world UUID: {messages:?}"
    );
    assert_eq!(service.task_state(), Some(TaskState::Paused));

    manager.disable_all(&mut host)?;
    assert_eq!(manager.state(PLUGIN_NAME), Some(&PluginState::Disabled));
    assert!(service.tracked_world_uuids().is_empty());
    assert_eq!(service.world_uuid("minecraft:overworld"), None);
    let _ = std::fs::remove_dir_all(&data_dir);
    Ok(())
}

#[test]
fn start_tracks_deterministic_uuid_without_a_chunk_host() {
    let world = WorldId::new("minecraft:overworld").expect("valid world id");
    let service = ChunkySdkService::new();
    let request = parse(&[
        "chunky".to_owned(),
        "start".to_owned(),
        "minecraft:overworld".to_owned(),
    ])
    .expect("command parses");
    let reply = service.dispatch(&request, 0);
    assert!(reply.lines[0].contains("Started"), "{reply:?}");
    assert_eq!(
        service.world_uuid("minecraft:overworld"),
        Some(WorldUuid::for_world_id(&world))
    );
}
