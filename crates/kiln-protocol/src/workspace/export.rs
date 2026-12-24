//! Generate both schema artifacts and presentation declarations from the
//! Rust schemas. Unsupported schema shapes fail loudly instead of becoming
//! `any` in a handwritten second protocol definition.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{HelloResult, Job, Request, Response, ResultPayload, WorkspaceSummary};

pub fn schemas() -> Vec<(&'static str, Value)> {
    vec![
        (
            "native-guest-start.schema.json",
            json!(schemars::schema_for!(super::GuestStart)),
        ),
        (
            "native-guest-command.schema.json",
            json!(schemars::schema_for!(super::GuestCommand)),
        ),
        (
            "native-guest-status.schema.json",
            json!(schemars::schema_for!(super::GuestStatus)),
        ),
        ("request.schema.json", json!(schemars::schema_for!(Request))),
        (
            "response.schema.json",
            json!(schemars::schema_for!(Response<ResultPayload>)),
        ),
        ("job.schema.json", json!(schemars::schema_for!(Job))),
        (
            "hello.schema.json",
            json!(schemars::schema_for!(HelloResult)),
        ),
        (
            "workspace.schema.json",
            json!(schemars::schema_for!(WorkspaceSummary)),
        ),
        (
            "game-bundle.schema.json",
            json!(schemars::schema_for!(super::artifacts::BundleManifest)),
        ),
        (
            "event-index.schema.json",
            json!(schemars::schema_for!(super::artifacts::EventIndex)),
        ),
        (
            "notification.schema.json",
            json!(schemars::schema_for!(super::JobNotification)),
        ),
        (
            "service.schema.json",
            json!(schemars::schema_for!(super::ServiceDescriptor)),
        ),
        (
            "live-log-notification.schema.json",
            json!(schemars::schema_for!(super::LiveLogNotification)),
        ),
        (
            "artifact-export.schema.json",
            json!(schemars::schema_for!(super::ArtifactExportManifest)),
        ),
        (
            "friend-mutation.schema.json",
            json!(schemars::schema_for!(super::FriendMutationParams)),
        ),
        (
            "friend-receipt.schema.json",
            json!(schemars::schema_for!(super::FriendMutationReceipt)),
        ),
        (
            "friend-view.schema.json",
            json!(schemars::schema_for!(super::FriendView)),
        ),
        (
            "friend-view-request.schema.json",
            json!(schemars::schema_for!(super::FriendViewParams)),
        ),
        (
            "friend-options.schema.json",
            json!(schemars::schema_for!(super::FriendOptions)),
        ),
        (
            "friend-options-request.schema.json",
            json!(schemars::schema_for!(super::FriendOptionsParams)),
        ),
        (
            "friend-logs-request.schema.json",
            json!(schemars::schema_for!(super::FriendLogsParams)),
        ),
        (
            "friend-logs.schema.json",
            json!(schemars::schema_for!(super::FriendLogsPage)),
        ),
        (
            "friend-host-request.schema.json",
            json!(schemars::schema_for!(super::FriendHostParams)),
        ),
        (
            "friend-ready-request.schema.json",
            json!(schemars::schema_for!(super::FriendReadyParams)),
        ),
        (
            "friend-lobby.schema.json",
            json!(schemars::schema_for!(super::FriendLobbyView)),
        ),
        (
            "friend-wire-request.schema.json",
            json!(schemars::schema_for!(super::FriendWireRequest)),
        ),
        (
            "friend-wire-response.schema.json",
            json!(schemars::schema_for!(super::FriendWireResponse)),
        ),
        (
            "friend-hosting.schema.json",
            json!(schemars::schema_for!(super::FriendHostingInfo)),
        ),
        (
            "friend-host-status.schema.json",
            json!(schemars::schema_for!(super::FriendHostStatus)),
        ),
        (
            "friend-invitation.schema.json",
            json!(schemars::schema_for!(super::FriendInvitationInfo)),
        ),
    ]
}

/// Produce standalone TypeScript; no Node/runtime package is needed to
/// generate it. Exact scalar constraints remain runtime/schema validation.
pub fn typescript() -> Result<String, String> {
    let roots = schemas();
    let mut definitions = BTreeMap::<String, Value>::new();
    for (_, schema) in &roots {
        if let Some(defs) = schema.get("$defs").and_then(Value::as_object) {
            for (name, definition) in defs {
                if let Some(old) = definitions.insert(name.clone(), definition.clone())
                    && old != *definition
                {
                    return Err(format!("conflicting schema definition: {name}"));
                }
            }
        }
    }
    let mut out = String::from(
        "// Generated by: cargo run -p kiln-protocol --example export_workspace\n\
         // Do not edit. u64 values are decimal strings, never JavaScript Numbers.\n\n",
    );
    for (name, definition) in &definitions {
        out.push_str(&format!(
            "export type {name} = {};\n\n",
            ts_type(definition)?
        ));
    }
    for ((_, schema), name) in roots.iter().zip([
        "GuestStart",
        "GuestCommand",
        "GuestStatus",
        "WorkspaceRequest",
        "WorkspaceResponse",
        "WorkspaceJob",
        "WorkspaceHello",
        "WorkspaceSummary",
        "WorkspaceGameBundle",
        "WorkspaceEventIndex",
        "WorkspaceNotification",
        "WorkspaceService",
        "WorkspaceLiveLogNotification",
        "WorkspaceArtifactExport",
        "FriendMutationParams",
        "FriendMutationReceipt",
        "FriendView",
        "FriendViewParams",
        "FriendOptions",
        "FriendOptionsParams",
        "FriendLogsParams",
        "FriendLogsPage",
        "FriendHostParams",
        "FriendReadyParams",
        "FriendLobbyView",
        "FriendWireRequest",
        "FriendWireResponse",
        "FriendHostingInfo",
        "FriendHostStatus",
        "FriendInvitationInfo",
    ]) {
        if definitions.contains_key(name) {
            // Root may also appear as a referenced definition.
            if ts_type(schema)? != ts_type(&definitions[name])? {
                return Err(format!("conflicting root definition: {name}"));
            }
            continue;
        }
        out.push_str(&format!("export type {name} = {};\n\n", ts_type(schema)?));
    }
    Ok(out)
}

fn ts_type(schema: &Value) -> Result<String, String> {
    if schema == &Value::Bool(true) {
        return Ok("unknown".into());
    }
    if schema == &Value::Bool(false) {
        return Ok("never".into());
    }
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        return reference
            .strip_prefix("#/$defs/")
            .map(str::to_owned)
            .ok_or_else(|| format!("unsupported schema reference: {reference}"));
    }
    if let Some(value) = schema.get("const") {
        return Ok(value.to_string());
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        return Ok(values
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" | "));
    }
    for (key, join) in [("oneOf", " | "), ("anyOf", " | "), ("allOf", " & ")] {
        if let Some(values) = schema.get(key).and_then(Value::as_array) {
            let types = values.iter().map(ts_type).collect::<Result<Vec<_>, _>>()?;
            return Ok(format!("({})", types.join(join)));
        }
    }
    if let Some(types) = schema.get("type").and_then(Value::as_array) {
        return types
            .iter()
            .map(|kind| {
                let mut variant = schema.clone();
                variant["type"] = kind.clone();
                ts_type(&variant)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|v| v.join(" | "));
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("string") => Ok("string".into()),
        Some("integer" | "number") => Ok("number".into()),
        Some("boolean") => Ok("boolean".into()),
        Some("null") => Ok("null".into()),
        Some("array") => Ok(format!(
            "Array<{}>",
            ts_type(schema.get("items").ok_or("array without items")?)?
        )),
        Some("object") => {
            let required: BTreeSet<&str> = schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut fields = Vec::new();
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (name, value) in properties {
                    let optional = if required.contains(name.as_str()) {
                        ""
                    } else {
                        "?"
                    };
                    fields.push(format!("{}{}: {}", json!(name), optional, ts_type(value)?));
                }
            }
            if let Some(extra) = schema.get("additionalProperties").filter(|v| v.is_object()) {
                fields.push(format!("[key: string]: {}", ts_type(extra)?));
            }
            if let Some(forbidden) = schema
                .get("not")
                .and_then(|n| n.get("required"))
                .and_then(Value::as_array)
            {
                for name in forbidden {
                    fields.push(format!("{}?: never", name));
                }
            }
            Ok(format!("{{ {} }}", fields.join("; ")))
        }
        _ => Err(format!("unsupported TypeScript schema shape: {schema}")),
    }
}
