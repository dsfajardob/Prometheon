#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! HANDOVER-03B: a child session hands its flow step four channels (values, branches, assets
//! beside the code, the app's note). A chain of three flows passes a value the top session was
//! given, an asset's path and planned cards on; a child that changes a folder it may only read
//! is refused before its work is folded; a loop of two flow steps keeps the children of both
//! passes; a flow step's text names a node of an earlier step, and one of a later step or of no
//! step stops the launch. Real git with a sandboxed global config; only a fake CLI runs.

mod support;

use std::{path::Path, process::Stdio, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, FlowEngineBackend as _, HandoverRecord, HarnessDetection, HarnessId,
    LoginState, SessionId,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, start_daemon_with_detector, workspace_stores::WorkspaceLookup,
};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait::async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

fn git_ok(dir: &Path, args: &[&str]) -> TestResult<(bool, String)> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    let text = String::from_utf8(out.stdout)?.trim().to_owned();
    Ok((out.status.success(), text))
}

fn repo(dir: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "init"],
    ] {
        assert!(git_ok(dir, args)?.0, "git {args:?}");
    }
    Ok(())
}

async fn send(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// `(from, port, to, port, kind)`, as a flow file's connection.
type Link<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str);

/// Saves the flow `id` of `steps`, `agents`, flow steps, loops, links and `interface`.
async fn save(d: &RunningDaemon, id: &str, parts: [Value; 5], links: &[Link<'_>]) -> TestResult {
    let [turns, agents, subflow_nodes, loops, interface] = parts;
    let links: Vec<Value> = (links.iter().enumerate())
        .map(|(i, (from, out, to, port, kind))| {
            json!({"id": format!("c{i}"), "from_node": from, "from_port": out, "to_node": to,
            "to_port": port, "kind": kind, "interaction": "OutputHandoff"})
        })
        .collect();
    let config = json!({"schema_version": 1, "flow_id": id, "name": id, "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": loops, "agents": agents,
        "subflow_nodes": subflow_nodes, "connections": links, "interface": interface});
    let config: flow_contracts::FlowConfigFile = serde_json::from_value(config)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let (status, body) = send(d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{id}: {body}");
    Ok(())
}

fn step(id: &str, order: u32, kind: &str) -> Value {
    json!({"id": id, "order_index": order, "title": id, "description": "", "output_kind": kind})
}

/// A flow with one step whose one agent `node` (prompt `marker`, the asset contract for `ART`)
/// takes the session's input.
async fn one_agent_flow(
    d: &RunningDaemon,
    id: &str,
    node: &str,
    marker: &str,
    extra: [Value; 2],
) -> TestResult {
    let art = marker == "ART_WORK";
    let contract = if art {
        json!({"kind": "asset", "accepted_mimes": []})
    } else {
        json!({"kind": "any"})
    };
    let agent = agent(d, marker, contract).await?;
    let [kind, interface] = extra;
    let globs = if art {
        json!(["banner.png"])
    } else {
        json!([])
    };
    let start = [("start", "out", node, "prompt", "Forward")];
    let node = json!([{"node_id": node, "label": node, "agent_id": agent, "turn_id": "only",
        "output_globs": globs, "position": {"x": 1, "y": 0}}]);
    let only = json!([{"id": "only", "order_index": 1, "title": "only", "description": "", "output_kind": kind}]);
    save(d, id, [only, node, json!([]), json!([]), interface], &start).await
}

async fn agent(d: &RunningDaemon, prompt: &str, contract: Value) -> TestResult<Value> {
    let tools =
        json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
    let profile = json!({"project_id": null, "name": prompt, "role": "Worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default",
            "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
        "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "ui_meta": null, "loop_guard": null});
    let (status, body) = send(d, Method::POST, "/api/agents", profile).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(body["id"].clone())
}

/// The daemon on the fake CLI, the project on `ws` (and `ro`, read-only) and the child flows:
/// `flw_art` (takes `style`, makes `banner.png`), `flw_dev` (writes `dev.txt`), `flw_plan`
/// (returns `cards`) and `flw_ro` (writes into `ro`).
async fn setup(root: &Path) -> TestResult<(RunningDaemon, Value)> {
    use std::os::unix::fs::PermissionsExt;
    let (r, ws, ro) = (root.display(), root.join("ws"), root.join("ro"));
    repo(&ws)?;
    repo(&ro)?;
    let cards = r#"{"cards":[{"code":"K-1","title":"Planned","brief":"x","size":"S"}]}"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         *PLAN_WORK*) printf '%s\\n' '{cards}';;\n\
         *DEV_WORK*) printf '%s' \"$*\" >> '{r}/dev-prompt'; echo dev > dev.txt; echo dev done;;\n\
         *ART_WORK*) printf '%s' \"$*\" >> '{r}/art-prompt'; printf PNG1 > banner.png; echo art done;;\n\
         *RO_WORK*) echo x > '{ro}/oops.txt'; echo kid > kid.txt; echo ro done;;\n\
         *ROUTER*) echo no;;\n*NOTE_WORK*) echo note-42;;\n*) echo top;;\nesac\n",
        ro = ro.display()
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(root.join("hermes")));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let takes = json!({"takes": [{"name": "style", "field_type": "text", "required": true}]});
    one_agent_flow(&d, "flw_art", "artist", "ART_WORK", [json!("Any"), takes]).await?;
    one_agent_flow(
        &d,
        "flw_dev",
        "coder",
        "DEV_WORK",
        [json!("Any"), Value::Null],
    )
    .await?;
    let returns =
        json!({"returns": [{"name": "cards", "source": "planner.cards", "field_type": "list"}]});
    one_agent_flow(
        &d,
        "flw_plan",
        "planner",
        "PLAN_WORK",
        [json!("Data"), returns],
    )
    .await?;
    one_agent_flow(
        &d,
        "flw_ro",
        "toucher",
        "RO_WORK",
        [json!("Any"), Value::Null],
    )
    .await?;
    let (_, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    let folders = format!(
        "/api/projects/{}/folders",
        project["id"].as_str().ok_or("project")?
    );
    let ro = json!({"path": ro, "label": "Ro", "is_primary_output": false, "access": "ReadOnly", "description": ""});
    let (status, body) = send(&d, Method::POST, &folders, ro).await?;
    assert!(status.is_success(), "{body}");
    let (_, project) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{}", project["id"].as_str().ok_or("project")?),
        Value::Null,
    )
    .await?;
    Ok((d, project))
}

/// A flow step running `flow` in step `turn`, as `kind`, in `parent_loop` when given.
fn runs(node: &str, flow: &str, kind: &str, turn: &str, more: Value) -> Value {
    let mut step = json!({"node_id": node, "label": node, "flow_id": flow, "output_kind": kind,
        "turn_id": turn, "position": {"x": 1, "y": 0}});
    if let (Some(step), Some(more)) = (step.as_object_mut(), more.as_object()) {
        step.extend(more.clone());
    }
    step
}

/// Starts `flow` on the folders of `project` named by `folders` (index, target) and waits for
/// it to end; the session.
async fn run(
    d: &RunningDaemon,
    project: &Value,
    flow: &str,
    folders: &[(usize, Option<&str>)],
    given: Value,
) -> TestResult<Value> {
    let bindings: Vec<Value> = (folders.iter()).map(|(i, target)| json!({"folder_id": project["linked_folders"][*i]["id"], "target_branch": target})).collect();
    let req = json!({"project_id": project["id"], "flow_id": flow, "title": "s", "brief": "Goal",
        "yolo_enabled": true, "turns": [], "delivery_policy": "Manual", "folder_bindings": bindings, "given_values": given});
    let (status, top) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    for _ in 0..900 {
        let (_, now) = send(
            d,
            Method::GET,
            &format!("/api/sessions/{}", top["id"].as_str().ok_or("id")?),
            Value::Null,
        )
        .await?;
        if ["Completed", "Failed", "Stopped", "Cancelled"]
            .iter()
            .any(|s| now["status"] == *s)
        {
            return Ok(now);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("{flow} did not end").into())
}

async fn handovers(
    d: &RunningDaemon,
    ws: &Path,
    parent: &Value,
) -> TestResult<Vec<HandoverRecord>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let parent = SessionId::new(parent["id"].as_str().ok_or("id")?);
    Ok(store.db().list_handovers(&parent).await?)
}

#[tokio::test]
async fn a_chain_of_three_flows_hands_a_given_value_an_asset_path_and_planned_cards_on()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = setup(&root).await?;
    let ws = root.join("ws");
    let way = json!({"given_bindings": [{"name": "style", "value": {"from": "context", "source": "given.way"}}]});
    let steps = json!([
        step("s_art", 1, "Any"),
        step("s_dev", 2, "Any"),
        step("s_plan", 3, "Cards")
    ]);
    let nodes = json!([
        runs("art", "flw_art", "Data", "s_art", way),
        runs("dev", "flw_dev", "Data", "s_dev", json!({})),
        runs(
            "plan",
            "flw_plan",
            "Cards",
            "s_plan",
            json!({"input_template": "Plan in the way {given.way}"})
        )
    ]);
    let takes = json!({"takes": [{"name": "way", "field_type": "text", "required": true}]});
    let links = [
        ("start", "out", "art", "prompt", "Forward"),
        ("art", "text", "dev", "prompt", "Forward"),
        ("dev", "text", "plan", "prompt", "Forward"),
    ];
    save(
        &d,
        "flw_chain",
        [steps, json!([]), nodes, json!([]), takes],
        &links,
    )
    .await?;

    // A top session that is not given what its flow needs, or given a key, is refused.
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789";
    for (given, code) in [
        (Value::Null, "subflow_missing_required_given"),
        (json!({"way": key}), "forbidden_secret"),
    ] {
        let req = json!({"project_id": project["id"], "flow_id": "flw_chain", "title": "s", "brief": "Goal",
            "yolo_enabled": true, "turns": [], "given_values": given});
        let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(
            body.to_string().contains("given_values.way") && body.to_string().contains(code),
            "{body}"
        );
    }

    let top = run(
        &d,
        &project,
        "flw_chain",
        &[(0, Some("main"))],
        json!({"way": "WAY-77"}),
    )
    .await?;
    assert_eq!(top["status"], "Completed", "{top}");
    let art_prompt = std::fs::read_to_string(root.join("art-prompt"))?;
    assert!(
        art_prompt.contains("Given values") && art_prompt.contains("WAY-77"),
        "{art_prompt}"
    );
    let all = handovers(&d, &ws, &top).await?;
    let nodes: Vec<&str> = all.iter().map(|h| h.parent_node_id.as_str()).collect();
    assert_eq!(nodes, ["art", "dev", "plan"]);
    // The asset is beside the code, under the workspace's handover folder, and its path reaches
    // the next flow's brief.
    let [asset] = all[0].assets.as_slice() else {
        return Err(format!("one asset expected: {:?}", all[0].assets).into());
    };
    let top_id = top["id"].as_str().ok_or("id")?;
    let child = all[0].child_session_id.as_str();
    assert_eq!(
        asset.path,
        format!(".prometheon/sessions/{top_id}/handover/{child}/banner.png")
    );
    let file = ws.join(&asset.path);
    assert!(!std::fs::symlink_metadata(&file)?.file_type().is_symlink());
    assert_eq!(std::fs::read(&file)?, b"PNG1");
    assert!(std::fs::read_to_string(root.join("dev-prompt"))?.contains(&asset.path));
    // The second flow's commits reach the parent's branch; the third planned the parent's cards.
    let [delivered] = all[1].deliveries.as_slice() else {
        return Err(format!("one delivery expected: {:?}", all[1].deliveries).into());
    };
    assert_ne!(delivered.start_commit, delivered.head_commit);
    let branch = flow_contracts::session_branch_name(&SessionId::new(top_id));
    assert_eq!(
        git_ok(&ws, &["show", &format!("{branch}:dev.txt")])?,
        (true, "dev".to_owned())
    );
    assert_eq!(all[2].values["cards"][0]["code"], "K-1");
    let uri = format!("/api/sessions/{}", all[2].child_session_id);
    let brief = send(&d, Method::GET, &uri, Value::Null).await?.1["brief"].clone();
    let brief = brief.as_str().ok_or("brief")?;
    assert!(
        brief.starts_with("Plan in the way \n```") && brief.contains("WAY-77"),
        "{brief}"
    );
    let cards: Vec<(&Value, &Value)> = (top["cards"].as_array().ok_or("cards")?.iter())
        .map(|c| (&c["title"], &c["column"]))
        .collect();
    assert_eq!(cards, [(&json!("Planned"), &json!("Backlog"))]);

    // A child that writes in a folder it may only read is refused before its work is folded.
    let steps = json!([step("outer", 1, "Any")]);
    let nodes = json!([runs("sub", "flw_ro", "Any", "outer", json!({}))]);
    save(
        &d,
        "flw_ro_top",
        [steps, json!([]), nodes, json!([]), Value::Null],
        &[("start", "out", "sub", "prompt", "Forward")],
    )
    .await?;
    let top = run(
        &d,
        &project,
        "flw_ro_top",
        &[(0, Some("main")), (1, None)],
        Value::Null,
    )
    .await?;
    assert_eq!(top["status"], "Failed", "{top}");
    assert!(
        top.to_string().contains("subflow_readonly_folder_modified"),
        "{top}"
    );
    assert!(handovers(&d, &ws, &top).await?.is_empty());
    let branch =
        flow_contracts::session_branch_name(&SessionId::new(top["id"].as_str().ok_or("id")?));
    assert!(!git_ok(&ws, &["cat-file", "-e", &format!("{branch}:kid.txt")])?.0);
    d.shutdown().await;
    Ok(())
}

/// A read-only folder that holds changes from before a child started does not refuse the
/// child's work; a change the child makes there still does.
#[tokio::test]
async fn changes_in_a_read_only_folder_from_before_the_child_started_are_not_the_childs()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = setup(&root).await?;
    std::fs::write(
        root.join("ro").join("before.txt"),
        "the person's own work\n",
    )?;
    let folders = [(0, Some("main")), (1, None)];
    for (flow, child, ends) in [
        ("flw_dev_top", "flw_dev", "Completed"),
        ("flw_ro_top", "flw_ro", "Failed"),
    ] {
        let steps = json!([step("outer", 1, "Any")]);
        let nodes = json!([runs("sub", child, "Any", "outer", json!({}))]);
        let links = [("start", "out", "sub", "prompt", "Forward")];
        save(
            &d,
            flow,
            [steps, json!([]), nodes, json!([]), Value::Null],
            &links,
        )
        .await?;
        let top = run(&d, &project, flow, &folders, Value::Null).await?;
        assert_eq!(top["status"], ends, "{flow}: {top}");
        let refused = top.to_string().contains("subflow_readonly_folder_modified");
        assert_eq!(refused, ends == "Failed", "{flow}: {top}");
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_loop_of_two_flow_steps_keeps_the_children_of_both_passes() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = setup(&root).await?;
    let router = agent(&d, "ROUTER", json!({"kind": "any"})).await?;
    let style = json!({"parent_loop_id": "rounds", "given_bindings": [{"name": "style", "value": {"from": "text", "text": "plain"}}]});
    let nodes = json!([
        runs("art", "flw_art", "Any", "work", style),
        runs(
            "dev",
            "flw_dev",
            "Any",
            "work",
            json!({"parent_loop_id": "rounds"})
        )
    ]);
    let agents = json!([{"node_id": "router", "label": "router", "agent_id": router, "turn_id": "work", "parent_loop_id": "rounds", "position": {"x": 2, "y": 0}}]);
    let policy = json!({"max_iterations": 2, "max_duration_ms": null, "max_loop_tokens": null, "max_run_tokens": null,
        "break_on_quota_warning": false, "until_data": [], "exit_when": "approved == true"});
    let loops = json!([{"node_id": "rounds", "label": "rounds", "turn_id": "work", "member_node_ids": ["art", "dev", "router"], "policy": policy, "position": {"x": 3, "y": 1}}]);
    let links = [
        ("start", "out", "rounds", "in", "Forward"),
        ("rounds", "continue", "art", "feedback", "Forward"),
        ("art", "text", "dev", "prompt", "Forward"),
        ("dev", "text", "router", "prompt", "Forward"),
        ("router", "text", "rounds", "feedback", "LoopBack"),
    ];
    save(
        &d,
        "flw_loop",
        [
            json!([step("work", 1, "Any")]),
            agents,
            nodes,
            loops,
            Value::Null,
        ],
        &links,
    )
    .await?;

    let top = run(&d, &project, "flw_loop", &[(0, Some("main"))], Value::Null).await?;
    assert_eq!(top["status"], "Completed", "{top}");
    let all = handovers(&d, &root.join("ws"), &top).await?;
    for node in ["art", "dev"] {
        let passes: Vec<&HandoverRecord> = all
            .iter()
            .filter(|h| h.parent_node_id.as_str() == node)
            .collect();
        let [one, two] = passes.as_slice() else {
            return Err(format!("{node}: two passes expected: {passes:?}").into());
        };
        assert_ne!(one.parent_iteration, two.parent_iteration);
        assert_ne!(one.child_session_id, two.child_session_id);
        for kid in [one, two] {
            let (_, child) = send(
                &d,
                Method::GET,
                &format!("/api/sessions/{}", kid.child_session_id),
                Value::Null,
            )
            .await?;
            assert_eq!(child["status"], "Completed", "{child}");
            let handed = child["brief"]
                .as_str()
                .is_some_and(|b| b.contains("art done"));
            assert_eq!(handed, node == "dev", "{child}");
        }
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_flow_step_names_an_earlier_step_and_a_later_or_unknown_name_stops_the_launch()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = setup(&root).await?;
    let (writer, checker) = (
        agent(&d, "NOTE_WORK", json!({"kind": "any"})).await?,
        agent(&d, "CHECK", json!({"kind": "any"})).await?,
    );
    let steps = json!([
        step("s_write", 1, "Any"),
        step("s_hand", 2, "Any"),
        step("s_check", 3, "Any")
    ]);
    let agents = json!([
        {"node_id": "writer", "label": "writer", "agent_id": writer, "turn_id": "s_write", "position": {"x": 1, "y": 0}},
        {"node_id": "checker", "label": "checker", "agent_id": checker, "turn_id": "s_check", "position": {"x": 3, "y": 0}}
    ]);
    let links = [
        ("start", "out", "writer", "prompt", "Forward"),
        ("writer", "text", "hand", "prompt", "Forward"),
        ("hand", "text", "checker", "prompt", "Forward"),
    ];
    for (id, name) in [
        ("flw_reads", "writer"),
        ("flw_reads_later", "checker"),
        ("flw_reads_ghost", "ghost"),
    ] {
        let template = json!({"input_template": format!("Hand on {{{name}.text}}")});
        let nodes = json!([runs("hand", "flw_dev", "Any", "s_hand", template)]);
        let parts = [steps.clone(), agents.clone(), nodes, json!([]), Value::Null];
        save(&d, id, parts, &links).await?;
    }

    // A name of a later step's node, or of no node, is refused before any step starts.
    for (flow, said) in [
        (
            "flw_reads_later",
            "'hand' hands its flow '{checker.text}': 'checker' runs in a later step, 's_check', so it has returned nothing yet.",
        ),
        (
            "flw_reads_ghost",
            "'hand' hands its flow '{ghost.text}': No agent or code node 'ghost' is in this flow, or it is switched off.",
        ),
    ] {
        let binding =
            json!([{"folder_id": project["linked_folders"][0]["id"], "target_branch": "main"}]);
        let req = json!({"project_id": project["id"], "flow_id": flow, "title": "s", "brief": "Goal",
            "yolo_enabled": true, "turns": [], "delivery_policy": "Manual", "folder_bindings": binding});
        let (status, body) = send(&d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let text = body.to_string();
        assert!(text.contains("nodes.hand") && text.contains(said), "{body}");
    }
    let (_, sessions) = send(&d, Method::GET, "/api/sessions", Value::Null).await?;
    assert_eq!(sessions.as_array().map(Vec::len), Some(0), "{sessions}");

    // A name of an earlier step's node is read at run time from that step's output.
    let top = run(&d, &project, "flw_reads", &[(0, Some("main"))], Value::Null).await?;
    assert_eq!(top["status"], "Completed", "{top}");
    let [handed] = handovers(&d, &root.join("ws"), &top)
        .await?
        .try_into()
        .map_err(|all| format!("one handover expected: {all:?}"))?;
    let uri = format!("/api/sessions/{}", handed.child_session_id);
    let brief = send(&d, Method::GET, &uri, Value::Null).await?.1["brief"].clone();
    let brief = brief.as_str().ok_or("brief")?;
    assert!(
        brief.starts_with("Hand on \n```") && brief.contains("note-42"),
        "{brief}"
    );
    d.shutdown().await;
    Ok(())
}
