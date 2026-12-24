//! Structured failure diagnostics for the managed CLI's JSON mode. Successful
//! stdout payloads and legacy/direct command error behavior remain independent.
use kiln_protocol::workspace::{ErrorCode, WorkspaceError};

pub(crate) fn requested(matches: &clap::ArgMatches) -> bool {
    let Some((name, command)) = matches.subcommand() else {
        return false;
    };
    let managed = matches!(name, "workspace" | "jobs" | "service")
        || (name == "sim" && command.subcommand_name() == Some("submit"));
    if !managed {
        return false;
    }
    let mut leaf = command;
    while let Some((_, child)) = leaf.subcommand() {
        leaf = child;
    }
    leaf.try_get_one::<bool>("json")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false)
}

fn typed(error: &anyhow::Error) -> WorkspaceError {
    // thiserror wrappers retain WorkspaceError in their source chain. Preserve
    // all remote fields; never infer a revision conflict from message text.
    if let Some(error) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<WorkspaceError>())
    {
        return error.clone();
    }
    let code = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>())
        .map_or(ErrorCode::Internal, |error| match error.kind() {
            std::io::ErrorKind::NotFound => ErrorCode::NotFound,
            std::io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
            _ => ErrorCode::Internal,
        });
    WorkspaceError::new(code, format!("{error:#}"))
}

pub(crate) fn encode(error: &anyhow::Error) -> String {
    let mut error = typed(error);
    const LIMIT: usize = 8192;
    const SUFFIX: &str = "… [message truncated]";
    if error.message.len() > LIMIT {
        let mut end = LIMIT - SUFFIX.len();
        while !error.message.is_char_boundary(end) {
            end -= 1;
        }
        error.message.truncate(end);
        error.message.push_str(SUFFIX);
    }
    serde_json::json!({"protocol": kiln_protocol::workspace::VERSION, "error": error}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn json_diagnostics_apply_only_to_explicit_managed_json_commands() {
        let id = "00000000-0000-4000-8000-000000000001";
        for (arguments, expected) in [
            (
                vec![
                    "kiln",
                    "jobs",
                    "status",
                    id,
                    "--workspace",
                    "/tmp/work",
                    "--json",
                ],
                true,
            ),
            (
                vec![
                    "kiln",
                    "workspace",
                    "init",
                    "--workspace",
                    "/tmp/work",
                    "--json",
                ],
                true,
            ),
            (
                vec![
                    "kiln",
                    "service",
                    "status",
                    "--workspace",
                    "/tmp/work",
                    "--json",
                ],
                true,
            ),
            (
                vec![
                    "kiln",
                    "sim",
                    "submit",
                    "spec.json",
                    "--workspace",
                    "/tmp/work",
                    "--request-id",
                    "key",
                    "--json",
                ],
                true,
            ),
            (
                vec!["kiln", "jobs", "status", id, "--workspace", "/tmp/work"],
                false,
            ),
            (vec!["kiln", "data", "info", "--json"], false),
        ] {
            let matches = crate::Cli::command()
                .try_get_matches_from(arguments)
                .expect("arguments");
            assert_eq!(requested(&matches), expected);
        }
    }

    #[test]
    fn typed_remote_and_runtime_fields_survive_context_and_unicode_is_bounded() {
        let mut original = WorkspaceError::new(ErrorCode::RevisionConflict, "newer revision");
        original.current_revision = Some(kiln_protocol::workspace::U64(u64::MAX));
        original.retryable = true;
        original.field_path = Some("expected_revision".into());
        for wrapped in [
            anyhow::Error::new(kiln_client::Error::Remote(original.clone())).context("client"),
            anyhow::Error::new(kiln_runtime::Error::Command(original.clone())).context("runtime"),
        ] {
            let value: serde_json::Value = serde_json::from_str(&encode(&wrapped)).expect("JSON");
            assert_eq!(
                value["error"],
                serde_json::to_value(&original).expect("typed error")
            );
        }
        let error = anyhow::Error::new(WorkspaceError::new(
            ErrorCode::ValidationFailed,
            "策略".repeat(10000),
        ));
        let value: serde_json::Value = serde_json::from_str(&encode(&error)).expect("bounded UTF8");
        let message = value["error"]["message"].as_str().expect("message");
        assert!(message.len() <= 8192);
        assert!(message.ends_with("[message truncated]"));
        let missing =
            anyhow::Error::new(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        assert_eq!(typed(&missing).code, ErrorCode::NotFound);
        assert_eq!(
            typed(&anyhow::anyhow!("unclassified local failure")).code,
            ErrorCode::Internal
        );
    }
}
