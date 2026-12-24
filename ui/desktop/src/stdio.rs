//! Bounded local verification adapter, not a network listener or renderer API.
use crate::bridge::Desktop;
use kiln_protocol::workspace::{GuestCommand, GuestStart, Id, Request, U64};
use serde::Deserialize;
use std::io::{self, Write};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    id: u64,
    call: Call,
}
#[derive(Deserialize)]
#[serde(tag = "command", content = "args", deny_unknown_fields)]
enum Call {
    #[serde(rename = "guest_status")]
    GuestStatus(Empty),
    #[serde(rename = "guest_profiles")]
    GuestProfiles(Empty),
    #[serde(rename = "guest_start")]
    GuestStart(Start),
    #[serde(rename = "guest_leave")]
    GuestLeave(GuestGeneration),
    #[serde(rename = "guest_command")]
    GuestCommand(GuestCall),
    #[serde(rename = "desktop_defaults")]
    Defaults(Empty),
    #[serde(rename = "live_start")]
    LiveStart(LiveStart),
    #[serde(rename = "live_poll")]
    LivePoll(LivePoll),
    #[serde(rename = "live_stop")]
    LiveStop(LivePoll),
    #[serde(rename = "open_workspace")]
    Open(Open),
    #[serde(rename = "workspace_command")]
    Command(Command),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    action: GuestStart,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestGeneration {
    generation: U64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestCall {
    generation: U64,
    command: GuestCommand,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LiveStart {
    generation: U64,
    run_id: Id,
    configuration: String,
    game_index: U64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LivePoll {
    generation: U64,
    stream_id: U64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Open {
    path: String,
    db_path: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    generation: U64,
    request: Request,
}
pub(crate) fn serve(
    bridge: &Desktop,
    guest: &crate::guest::Guest,
) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    while let Some(frame) = kiln_client::local::read_frame(&mut reader)? {
        let input: Input = serde_json::from_slice(&frame)?;
        let result = match input.call {
            Call::GuestStatus(_) => guest
                .status()
                .map(|value| serde_json::to_value(value).expect("guest status")),
            Call::GuestProfiles(_) => guest
                .profiles()
                .map(|value| serde_json::to_value(value).expect("guest profiles")),
            Call::GuestStart(args) => guest
                .start(args.action)
                .map(|value| serde_json::to_value(value).expect("guest start")),
            Call::GuestLeave(args) => guest
                .leave(args.generation)
                .map(|value| serde_json::to_value(value).expect("guest leave")),
            Call::GuestCommand(args) => runtime
                .block_on(guest.command(args.generation, args.command))
                .map(|value| serde_json::to_value(value).expect("guest reply")),
            Call::LiveStart(args) => bridge
                .follow_start(
                    args.generation,
                    args.run_id,
                    args.configuration,
                    args.game_index,
                )
                .and_then(|value| {
                    serde_json::to_value(value).map_err(|e| {
                        crate::bridge::error(
                            kiln_protocol::workspace::ErrorCode::Internal,
                            e.to_string(),
                        )
                    })
                }),
            Call::LivePoll(args) => bridge
                .follow_poll(args.generation, args.stream_id)
                .and_then(|value| {
                    serde_json::to_value(value).map_err(|e| {
                        crate::bridge::error(
                            kiln_protocol::workspace::ErrorCode::Internal,
                            e.to_string(),
                        )
                    })
                }),
            Call::LiveStop(args) => bridge
                .follow_stop(args.generation, args.stream_id)
                .map(|()| serde_json::Value::Null),
            Call::Defaults(_) => Ok(crate::desktop_defaults()),
            Call::Open(args) => {
                if let Ok(status) = guest.status() {
                    let _ = guest.leave(status.generation);
                }
                bridge
                    .open(bridge.next_generation(), args.path, args.db_path)
                    .and_then(|value| {
                        serde_json::to_value(value).map_err(|error| {
                            crate::bridge::error(
                                kiln_protocol::workspace::ErrorCode::Internal,
                                error.to_string(),
                            )
                        })
                    })
            }
            Call::Command(args) => {
                bridge
                    .request(args.generation, args.request)
                    .and_then(|value| {
                        serde_json::to_value(value).map_err(|error| {
                            crate::bridge::error(
                                kiln_protocol::workspace::ErrorCode::Internal,
                                error.to_string(),
                            )
                        })
                    })
            }
        };
        let response = match result {
            Ok(value) => serde_json::json!({"id":input.id,"result":value}),
            Err(error) => serde_json::json!({"id":input.id,"error":error}),
        };
        let encoded = kiln_client::local::encode_frame(&response)?;
        output.write_all(&encoded)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}
