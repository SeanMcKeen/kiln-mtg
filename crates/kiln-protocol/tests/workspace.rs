//! Workbench compatibility and exact-value regressions. No engine/provider.

use kiln_protocol::workspace::{self, ErrorCode, Id, Request, Response, U64, WorkspaceSummary};
use serde_json::json;

const ID: &str = "d86d389f-5e1a-4c62-986a-c57dd413c4dc";

#[test]
fn wide_integers_remain_exact_and_noncanonical_values_are_refused() {
    let schema = schemars::schema_for!(U64);
    let pattern = regex::Regex::new(
        schema.as_value()["pattern"]
            .as_str()
            .expect("decimal pattern"),
    )
    .expect("valid regex");
    for n in [0, 1, (1 << 53) + 1, u64::MAX] {
        let text = serde_json::to_string(&U64(n)).expect("serialize");
        assert_eq!(text, format!("\"{n}\""));
        assert_eq!(serde_json::from_str::<U64>(&text).expect("decode"), U64(n));
        assert!(pattern.is_match(&n.to_string()));
    }
    for value in [
        json!(1),
        json!("01"),
        json!("+1"),
        json!("-1"),
        json!("18446744073709551616"),
        json!("1.0"),
        json!(" 1"),
    ] {
        if let Some(text) = value.as_str() {
            assert!(!pattern.is_match(text), "{text}");
        }
        assert!(serde_json::from_value::<U64>(value).is_err());
    }
}

#[test]
fn requests_are_strict_at_both_envelope_and_parameter_boundary() {
    let base = json!({"protocol":workspace::VERSION,"request_id":"req-1","method":"jobs.get","params":{"run_id":ID}});
    assert!(matches!(
        workspace::decode_request(&serde_json::to_vec(&base).expect("encode")),
        Ok(Request::JobsGet { .. })
    ));
    let mut unknown = base.clone();
    unknown["unexpected"] = json!(true);
    assert!(workspace::decode_request(&serde_json::to_vec(&unknown).expect("encode")).is_err());
    unknown = base;
    unknown["params"]["cancel"] = json!(true);
    assert!(workspace::decode_request(&serde_json::to_vec(&unknown).expect("encode")).is_err());
}

#[test]
fn protocol_negotiation_and_frame_limit_fail_before_command_interpretation() {
    let wrong = br#"{"protocol":"kiln-workspace/2","method":"not-an-existing-command"}"#;
    assert_eq!(
        workspace::decode_request(wrong)
            .expect_err("major mismatch")
            .code,
        ErrorCode::IncompatibleProtocol
    );
    let hello = json!({"protocol":workspace::VERSION,"request_id":"1","method":"hello","params":{
        "workspace_id":ID,"client_name":"test","client_build":"test","supported_protocols":["kiln-workspace/2"]
    }});
    assert_eq!(
        workspace::decode_request(&serde_json::to_vec(&hello).expect("encode"))
            .expect_err("no common protocol")
            .code,
        ErrorCode::IncompatibleProtocol
    );
    assert_eq!(
        workspace::decode_request(&vec![b' '; workspace::MAX_FRAME_BYTES + 1])
            .expect_err("oversize")
            .code,
        ErrorCode::ResourceLimit
    );
}

#[test]
fn responses_allow_future_fields_but_never_ambiguous_outcomes() {
    let summary = json!({"workspace_id":ID,"canonical_path":"/workspace","worker_budget":2,"capabilities":[],"future":true});
    let base =
        json!({"protocol":workspace::VERSION,"request_id":"1","result":summary,"future":true});
    let decoded = serde_json::from_value::<Response<WorkspaceSummary>>(base.clone())
        .expect("forward compatible response");
    assert!(matches!(decoded, Response::Success { result, .. } if result.worker_budget == 2));
    for extra in [
        serde_json::Value::Null,
        json!({"code":"INTERNAL","message":"error","retryable":false,"field_path":null,"current_revision":null}),
    ] {
        let mut invalid = base.clone();
        invalid["error"] = extra;
        assert!(serde_json::from_value::<Response<WorkspaceSummary>>(invalid).is_err());
    }
    assert!(
        serde_json::from_value::<Response<WorkspaceSummary>>(
            json!({"protocol":workspace::VERSION,"request_id":"1"})
        )
        .is_err()
    );
}

#[test]
fn nested_response_profiles_are_extensible_but_mutation_profiles_are_strict() {
    let profile = json!({"worker_slots":2,"retention":"detailed","billing_route":"local_or_external","future_memory_limit":"1024"});
    assert!(serde_json::from_value::<workspace::ExecutionProfileView>(profile.clone()).is_ok());
    assert!(serde_json::from_value::<workspace::ExecutionProfile>(profile).is_err());
}

#[test]
fn workspace_ids_are_canonical_non_nil_uuids() {
    assert_eq!(ID.parse::<Id>().expect("UUID").to_string(), ID);
    for id in [
        "00000000-0000-0000-0000-000000000000",
        "run-42",
        "D86D389F-5E1A-4C62-986A-C57DD413C4DC",
    ] {
        assert!(id.parse::<Id>().is_err());
    }
}

#[test]
fn committed_workspace_artifacts_match_generated_types() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for (name, schema) in workspace::schemas() {
        let generated = serde_json::to_string_pretty(&schema).expect("schema") + "\n";
        assert_eq!(
            std::fs::read_to_string(root.join("schemas/workspace").join(name))
                .expect("committed schema; run export_workspace"),
            generated
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.join("../../ui/src/lib/protocol/workspace.ts"))
            .expect("committed declarations"),
        workspace::typescript().expect("type export")
    );
}

#[test]
fn optional_log_step_filter_preserves_unfiltered_request_encoding() {
    let legacy =
        json!({"game":{"run_id":ID,"config_id":ID,"game_index":"0"},"viewer":"workspace_owner"});
    let mut params: workspace::LogsPageParams = serde_json::from_value(legacy).expect("old client");
    assert!(params.step.is_none());
    assert!(
        serde_json::to_value(&params)
            .expect("encode")
            .get("step")
            .is_none()
    );
    params.step = Some("PrecombatMain".into());
    let encoded = serde_json::to_value(&params).expect("encode filtered");
    assert_eq!(encoded["step"], "PrecombatMain");
    assert_eq!(
        serde_json::from_value::<workspace::LogsPageParams>(encoded).expect("round trip"),
        params
    );
}

#[test]
fn exact_game_request_is_strict_and_preserves_wide_keys() {
    let value = json!({"protocol":workspace::VERSION,"request_id":"game-link","method":"games.get","params":{
        "game":{"run_id":ID,"config_id":ID,"game_index":"18446744073709551615"},"viewer":"workspace_owner"
    }});
    let request = workspace::decode_request(&serde_json::to_vec(&value).expect("encode"))
        .expect("game request");
    assert_eq!(serde_json::to_value(request).expect("serialize"), value);
    for field in ["seat", "cursor", "policy"] {
        let mut extra = value.clone();
        extra["params"][field] = json!("unexpected");
        assert!(workspace::decode_request(&serde_json::to_vec(&extra).expect("encode")).is_err());
    }
    let mut numeric = value;
    numeric["params"]["game"]["game_index"] = json!(9007199254740993u64);
    assert!(workspace::decode_request(&serde_json::to_vec(&numeric).expect("encode")).is_err());
}

#[test]
fn artifact_exports_require_owner_scope_exact_revision_and_typed_selection() {
    let body = json!({"protocol":workspace::VERSION,"request_id":"export","method":"artifacts.export","params":{"selection":{"kind":"run","run_id":ID},"viewer":"workspace_owner","expected_revision":"9007199254740993","include_inputs":true,"include_reports":false,"destination":"/new/export","idempotency_key":"owner-export"}});
    let request =
        workspace::decode_request(&serde_json::to_vec(&body).expect("encode")).expect("request");
    assert_eq!(serde_json::to_value(request).expect("value"), body);
    for (field, value) in [
        ("source_path", json!("/secrets")),
        ("viewer", json!("spectator")),
        ("expected_revision", json!(9007199254740993u64)),
    ] {
        let mut bad = body.clone();
        bad["params"][field] = value;
        assert!(workspace::decode_request(&serde_json::to_vec(&bad).expect("encode")).is_err());
    }
    let mut bad = body;
    bad["params"]["selection"]["files"] = json!(["/arbitrary/source"]);
    assert!(workspace::decode_request(&serde_json::to_vec(&bad).expect("encode")).is_err());
}

#[test]
fn option_presentation_filters_are_strict_and_legacy_requests_omit_them() {
    let params = json!({"search":null,"number":null,"session_id":ID,"seat":0,"assignment_revision":"1","expected_revision":"1","decision_id":"1","offset":"0","page_size":50});
    let decoded: workspace::SessionOptionsParams =
        serde_json::from_value(params.clone()).expect("legacy request");
    assert!(decoded.group.is_none());
    assert!(decoded.reference.is_none());
    assert_eq!(serde_json::to_value(decoded).expect("serialize"), params);
    let option: workspace::LegalOption =
        serde_json::from_value(json!({"index":"7","label":"Future engine option","future":true}))
            .expect("legacy label");
    assert!(option.presentation.is_none());
    for (field, value) in [
        ("group", json!("invented_action")),
        (
            "reference",
            json!({"kind":"object","object_ref":"#1g0","authorize_seat":2}),
        ),
    ] {
        let mut request = params.clone();
        request[field] = value;
        assert!(serde_json::from_value::<workspace::SessionOptionsParams>(request).is_err());
    }
    let mut request = params;
    request["group"] = json!("cast");
    request["reference"] = json!({"kind":"stack","stack_ref":"stack-9007199254740993-0"});
    let request: workspace::SessionOptionsParams =
        serde_json::from_value(request).expect("typed filters");
    assert_eq!(request.group, Some(workspace::PlayOptionGroup::Cast));
}

#[test]
fn friend_inputs_cannot_supply_seat_assignment_or_owner_actions() {
    let body = json!({"session_id":ID,"expected_revision":"9007199254740993","idempotency_key":"choice","input":{"action":"choose","decision_id":"18446744073709551615","option":"4294967295"}});
    let parsed: workspace::FriendMutationParams =
        serde_json::from_value(body.clone()).expect("friend input");
    assert_eq!(serde_json::to_value(parsed).expect("encode"), body);
    for (field, value) in [
        ("seat", json!(0)),
        ("assignment_revision", json!("1")),
        ("controller", json!("human")),
        ("role", json!("owner")),
    ] {
        let mut bad = body.clone();
        bad[field] = value.clone();
        assert!(serde_json::from_value::<workspace::FriendMutationParams>(bad).is_err());
        let mut bad = body.clone();
        bad["input"][field] = value;
        assert!(serde_json::from_value::<workspace::FriendMutationParams>(bad).is_err());
    }
    for action in [
        "automate", "handoff", "pause", "resume", "end", "trace", "branch",
    ] {
        let mut bad = body.clone();
        bad["input"] = json!({"action":action});
        assert!(serde_json::from_value::<workspace::FriendMutationParams>(bad).is_err());
    }
    let mut concede = body.clone();
    concede["input"] = json!({"action":"concede"});
    assert!(serde_json::from_value::<workspace::FriendMutationParams>(concede).is_ok());
    let mut bad = body.clone();
    bad["expected_revision"] = json!(9007199254740993u64);
    assert!(serde_json::from_value::<workspace::FriendMutationParams>(bad).is_err());
    let mut bad_concede = body.clone();
    bad_concede["input"] = json!({"action":"concede", "seat":1});
    assert!(serde_json::from_value::<workspace::FriendMutationParams>(bad_concede).is_err());
    // Defining the strict payload never enables a workspace or friend listener.
    let request = json!({"protocol":workspace::VERSION,"request_id":"x","method":"friends.mutate","params":body});
    assert!(workspace::decode_request(&serde_json::to_vec(&request).expect("request")).is_err());
}

#[test]
fn friend_views_and_options_cannot_choose_a_viewer_or_override_membership() {
    let view = json!({"session_id":ID});
    assert!(serde_json::from_value::<workspace::FriendViewParams>(view.clone()).is_ok());
    let options = json!({"session_id":ID,"expected_revision":"9007199254740993","decision_id":"18446744073709551615","offset":"0","page_size":50,"search":null,"number":null,"group":"cast","reference":{"kind":"object","object_ref":"obj-opaque"}});
    let decoded: workspace::FriendOptionsParams =
        serde_json::from_value(options.clone()).expect("options");
    assert_eq!(serde_json::to_value(decoded).expect("encode"), options);
    for field in [
        "seat",
        "viewer",
        "role",
        "assignment_revision",
        "source_run",
        "token",
    ] {
        let mut bad = view.clone();
        bad[field] = json!("hostile");
        assert!(serde_json::from_value::<workspace::FriendViewParams>(bad).is_err());
        let mut bad = options.clone();
        bad[field] = json!("hostile");
        assert!(serde_json::from_value::<workspace::FriendOptionsParams>(bad).is_err());
    }
    for method in ["friends.view", "friends.options"] {
        let request =
            json!({"protocol":workspace::VERSION,"request_id":"x","method":method,"params":view});
        assert!(
            workspace::decode_request(&serde_json::to_vec(&request).expect("request")).is_err()
        );
    }
}

#[test]
fn friend_history_requests_reject_owner_scope_and_preserve_opaque_cursor() {
    let body =
        json!({"session_id":ID,"cursor":"opaque.signed","page_size":100,"search":"literal %_é"});
    let parsed: workspace::FriendLogsParams = serde_json::from_value(body.clone()).expect("logs");
    assert_eq!(serde_json::to_value(parsed).expect("wire"), body);
    for field in [
        "seat",
        "viewer",
        "audience",
        "assignment_revision",
        "after",
        "epoch",
        "source_run",
    ] {
        let mut bad = body.clone();
        bad[field] = json!("untrusted");
        assert!(serde_json::from_value::<workspace::FriendLogsParams>(bad).is_err());
    }
    let request = json!({"protocol":workspace::VERSION,"request_id":"logs","method":"friends.logs","params":body});
    assert!(workspace::decode_request(&serde_json::to_vec(&request).expect("request")).is_err());
}

#[test]
fn lobby_ready_cannot_select_a_seat_and_host_commands_are_not_network_methods() {
    let ready = json!({"session_id":ID,"expected_lobby_revision":"9007199254740993","ready":true});
    let parsed: workspace::FriendReadyParams =
        serde_json::from_value(ready.clone()).expect("lobby protocol fixture");
    assert_eq!(
        serde_json::to_value(parsed).expect("lobby protocol fixture"),
        ready
    );
    for field in [
        "seat",
        "role",
        "assignment_revision",
        "participant_id",
        "connection_id",
    ] {
        let mut bad = ready.clone();
        bad[field] = json!(0);
        assert!(serde_json::from_value::<workspace::FriendReadyParams>(bad).is_err());
    }
    let host = json!({"session_id":ID,"expected_session_revision":"1","expected_lobby_revision":"2","idempotency_key":"start","input":{"action":"start"}});
    assert!(serde_json::from_value::<workspace::FriendHostParams>(host.clone()).is_ok());
    let mut bad = host.clone();
    bad["input"]["seat"] = json!(0);
    assert!(serde_json::from_value::<workspace::FriendHostParams>(bad).is_err());
    for (method, params) in [("friends.ready", ready), ("friends.host", host)] {
        let request = json!({"protocol":workspace::VERSION,"request_id":"lobby","method":method,"params":params});
        assert!(
            workspace::decode_request(
                &serde_json::to_vec(&request).expect("lobby protocol fixture")
            )
            .is_err()
        );
    }
}

#[test]
fn owner_lobby_requests_decode_separately_from_friend_endpoint() {
    let body = json!({"protocol":workspace::VERSION,"request_id":"host","method":"sessions.lobby.host","params":{"session_id":ID,"expected_session_revision":"1","expected_lobby_revision":null,"idempotency_key":"open","input":{"action":"open","remote_seats":[0]}}});
    assert!(matches!(
        workspace::decode_request(&serde_json::to_vec(&body).expect("request"))
            .expect("owner method"),
        workspace::Request::SessionsLobbyHost { .. }
    ));
    let mut bad = body.clone();
    bad["params"]["viewer"] = json!(0);
    assert!(workspace::decode_request(&serde_json::to_vec(&bad).expect("bad request")).is_err());
    let view = json!({"protocol":workspace::VERSION,"request_id":"view","method":"sessions.lobby.view","params":{"session_id":ID}});
    assert!(matches!(
        workspace::decode_request(&serde_json::to_vec(&view).expect("view")).expect("owner view"),
        workspace::Request::SessionsLobbyView { .. }
    ));
    let mut friend = body;
    friend["method"] = json!("friends.host");
    assert!(
        workspace::decode_request(&serde_json::to_vec(&friend).expect("friend envelope")).is_err()
    );
}

#[test]
fn friend_wire_is_separate_strict_bounded_and_secret_debug_is_redacted() {
    let hello = json!({"protocol":"kiln-friends/1","request_id":"hello","seq":"1","method":"hello","params":{}});
    let bytes = serde_json::to_vec(&hello).expect("frame");
    assert!(workspace::decode_friend_request(&bytes).is_ok());
    assert!(workspace::decode_request(&bytes).is_err());
    let mut owner = hello.clone();
    owner["protocol"] = json!(workspace::VERSION);
    assert!(workspace::decode_friend_request(&serde_json::to_vec(&owner).expect("frame")).is_err());
    for (field, value) in [("seq", json!(1)), ("seq", json!("0")), ("viewer", json!(0))] {
        let mut bad = hello.clone();
        bad[field] = value;
        assert!(
            workspace::decode_friend_request(&serde_json::to_vec(&bad).expect("frame")).is_err()
        );
    }
    let mut bad = hello;
    bad["params"] = json!({"seat":0});
    assert!(workspace::decode_friend_request(&serde_json::to_vec(&bad).expect("frame")).is_err());
    assert!(
        workspace::decode_friend_request(&vec![b'x'; workspace::FRIEND_REQUEST_BYTES + 1]).is_err()
    );
    let secret = workspace::FriendSecret::new("private-test-invitation".into()).expect("secret");
    assert_eq!(format!("{secret:?}"), "FriendSecret([REDACTED])");
    assert_eq!(
        serde_json::to_value(&secret).expect("explicit wire value"),
        json!("private-test-invitation")
    );
    assert!(workspace::FriendSecret::new("x".repeat(129)).is_err());
    assert!(serde_json::from_value::<workspace::FriendSecret>(json!("bad\ncredential")).is_err());
}

#[test]
fn owner_hosting_and_invitation_are_not_friend_wire_commands() {
    let owner = json!({"protocol":workspace::VERSION,"request_id":"host","method":"sessions.host.start","params":{"session_id":ID,"bind_address":"127.0.0.1:0","expected_session_revision":"1","idempotency_key":"start"}});
    assert!(workspace::decode_request(&serde_json::to_vec(&owner).expect("owner")).is_ok());
    let mut wire = owner;
    wire["protocol"] = json!("kiln-friends/1");
    wire["seq"] = json!("1");
    assert!(workspace::decode_friend_request(&serde_json::to_vec(&wire).expect("wire")).is_err());
}

#[test]
fn invitation_roles_reject_ignored_fields_and_host_status_roundtrips_distinctly() {
    let bad = json!({"session_id":ID,"viewer":{"role":"spectator","seat":0}});
    assert!(serde_json::from_value::<workspace::FriendInviteParams>(bad).is_err());
    let value = workspace::ResultPayload::FriendHostStatus(workspace::FriendHostStatus {
        kind: workspace::FriendHostStatusKind::FriendHostStatus,
        session_id: ID.parse().expect("id"),
        hosting: None,
    });
    let parsed: workspace::ResultPayload =
        serde_json::from_value(serde_json::to_value(&value).expect("encode")).expect("decode");
    assert_eq!(parsed, value);
}
