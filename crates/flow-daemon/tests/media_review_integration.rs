#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! MEDIA-03B integration tests:
//! 1. `POST /api/sessions/{id}/cards/{card_id}/select-candidate` validation (`retake_candidate`),
//!    `Open` `CandidateChoice` comment + `pending_candidate_swaps` row, `SendBack` gate decision.
//! 2. `session_driver::start_run` zero-regeneration branch swap (`decide_asset_write`, commit,
//!    next `asset_catalog` version via `keep_collected_assets`, swap applied + comment `Resolved`,
//!    unit completed with zero CLI invocations).
//! 3. Pre-CLI worktree materialization when other open review comments exist.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AssetCatalogRecord, AssetMadeBy, Blake3Hash, CliProviderDetector, EdgeKind, FlowEdge,
    FlowGraph, FlowId, FlowNode, GateKind, HarnessDetection, HarnessId, LoginState,
    MediaCommentAnchor, NodeId, NodeKind, NodePosition, OpenGate, OutputKind, PortId,
    ReviewComment, ReviewCommentState, SelectCandidateResponse, Session, SessionAssetsResponse,
    SessionCard, SessionId, card_branch_name, default_ports_for_kind, ports,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
const HELPER: &str = r#"#!/usr/bin/env node
const [command, args = '{}'] = process.argv.slice(2);
const params = { name: command.replaceAll('-', '_'), arguments: JSON.parse(args) };
const body = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params });
const headers = { authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET}`, 'content-type': 'application/json' };
(async () => {
  const res = await fetch(process.env.PROMETHEON_TOOL_URL, { method: 'POST', headers, body });
  const reply = await res.json();
  console.log(JSON.stringify(res.status !== 200 ? reply.code : reply.error ?? reply.result.structuredContent));
})();
"#;

struct FakeCodex(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeCodex {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Codex"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.join("codex")),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

fn write_exe(path: &Path, text: &str) -> TestResult {
    std::fs::write(path, text)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn git_out(dir: &Path, args: &[&str]) -> TestResult<Vec<u8>> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(out.stdout)
}

async fn send_raw(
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
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = tokio::time::timeout(WAIT, d.router().oneshot(req)).await??;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (st, val) = send_raw(d, m.clone(), uri, body).await?;
    if !st.is_success() {
        return Err(format!("{m} {uri}: {st} {val}").into());
    }
    Ok(val)
}

fn build_flow(planner: &str, maker: &str) -> TestResult<FlowGraph> {
    let mk_node = |id: &str, kind: NodeKind, turn: Option<&str>| -> TestResult<FlowNode> {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let ui_meta = turn
            .map(|t| serde_json::from_value(json!({ "turn_id": t })))
            .transpose()?;
        Ok(FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta,
        })
    };
    let plan_kind = NodeKind::Agent {
        agent_id: Some(planner.into()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(OutputKind::Cards),
    };
    let make_kind = NodeKind::Agent {
        agent_id: Some(maker.into()),
        overrides: None,
        output_globs: vec!["art/hero.png".to_owned()],
        required_output: Some(OutputKind::Asset),
    };
    let ui_meta = serde_json::from_value(json!({
        "is_template": false,
        "turns": [
            {
                "id": "pln", "order_index": 0, "title": "Plan", "description": "",
                "output_kind": "Cards", "skippable_when": "user_authored_cards",
                "gate": { "kind": "select_items" }
            },
            {
                "id": "stp", "order_index": 1, "title": "Make", "description": "",
                "output_name": "hero", "output_kind": "Asset",
                "step_mode": "per_card_loop", "gate": { "kind": "approve_card" }
            }
        ]
    }))?;
    let edge = |id: &str, src: &str, sp: &str, dst: &str| FlowEdge {
        id: id.to_owned(),
        source_node: NodeId::from(src),
        source_port: PortId::from(sp),
        target_node: NodeId::from(dst),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    };
    Ok(FlowGraph {
        id: FlowId::from("flw_media_swap"),
        name: "Media Swap".to_owned(),
        description: String::new(),
        nodes: vec![
            mk_node("start", NodeKind::Start {}, None)?,
            mk_node("plan", plan_kind, Some("pln"))?,
            mk_node("make", make_kind, Some("stp"))?,
            mk_node("end", NodeKind::End {}, None)?,
        ],
        edges: vec![
            edge("e_plan", "start", ports::START_OUT, "plan"),
            edge("e_make", "start", ports::START_OUT, "make"),
        ],
        ui_meta: Some(ui_meta),
    })
}

async fn wait_gate(
    d: &RunningDaemon,
    ws: &Path,
    sid: &str,
    ready: impl Fn(&Session, &[OpenGate]) -> bool,
) -> TestResult<(Session, Vec<OpenGate>)> {
    let deadline = Instant::now() + WAIT;
    let mut selected = false;
    while Instant::now() < deadline {
        let s: Session = serde_json::from_value(
            send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
            return Err("workspace store not open".into());
        };
        let gates: Vec<OpenGate> = store
            .db()
            .list_gates(Some(&s.id))
            .await?
            .into_iter()
            .filter_map(|(g, o)| o.then_some(g))
            .collect();
        if !selected && let Some(sel) = gates.iter().find(|g| g.kind == GateKind::SelectItems) {
            let ids: Vec<_> = s.cards.iter().map(|c| c.id.clone()).collect();
            let uri = format!("/api/sessions/{sid}/gates/{}/select-cards", sel.gate_id);
            send(
                d,
                Method::POST,
                &uri,
                json!({ "expected_version": sel.version, "card_ids": ids }),
            )
            .await?;
            selected = true;
        }
        if ready(&s, &gates) {
            return Ok((s, gates));
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    Err("timed out waiting for session gate".into())
}

fn gate_of<'a>(gates: &'a [OpenGate], c: &SessionCard) -> Option<&'a OpenGate> {
    gates
        .iter()
        .find(|g| g.card_id.as_ref() == Some(&c.id) && g.kind == GateKind::ApproveCard)
}

fn hash_of(bytes: &[u8]) -> Blake3Hash {
    Blake3Hash::new(blake3::hash(bytes).to_hex().to_string())
}

#[tokio::test]
async fn select_candidate_route_zero_regen_swap_and_pre_cli_materialization() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, prompts, ws, data] =
        ["bin", "helper", "rec", "prompts", "ws", "data"].map(|p| root.join(p));
    for dir in [&bin, &helper, &rec, &prompts, &ws, &data] {
        std::fs::create_dir_all(dir)?;
    }
    write_exe(&helper.join("prometheon-tool"), HELPER)?;
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let shim = format!(
        "#!/bin/sh\n\
         case \" $* \" in *\" --version \"*|*\" -V \"*) exec node '{}' --provider codex \"$@\" ;; esac\n\
         printf '1\\n' >> '{}/cli_runs.log'\n\
         if [ -f art/hero.png ]; then cp art/hero.png '{}/seen_before_cli.png'; fi\n\
         input=$(cat)\n\
         pf=$(mktemp '{}/p.XXXXXX')\n\
         printf '%s\\n%s' \"$*\" \"$input\" > \"$pf\"\n\
         export FAKE_CLI_NO_DELIVERABLE=1\n\
         export FAKE_CLI_HELPER_CALLS_FILE='{}/make.calls'\n\
         printf '%s' \"$input\" | PATH='{}:'\"$PATH\" exec node '{}' --provider codex \"$@\"\n",
        fake.display(),
        rec.display(),
        rec.display(),
        prompts.display(),
        rec.display(),
        helper.display(),
        fake.display()
    );
    write_exe(&bin.join("codex"), &shim)?;

    git_out(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Art\n")?;
    git_out(&ws, &["add", "-A"])?;
    git_out(&ws, &["commit", "-q", "--no-verify", "-m", "init"])?;

    let config = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeCodex(bin))).await?;

    let outcome: TestResult = async {
        let proj = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({ "name": "Art", "description": "", "root_path": ws }),
        )
        .await?;
        let mk_agent = |name: &str, worker: bool| {
            let mut rt = json!({
                "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
                "system_prompt": "", "main_prompt": "Make art.",
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
            });
            let contract = if worker {
                rt["asset_worker"] = json!({ "ways": ["code"], "output_path": "art", "candidate_count": 4 });
                json!({ "kind": "asset", "accepted_mimes": [] })
            } else {
                json!({ "kind": "cards" })
            };
            json!({
                "project_id": null, "name": name, "role": name, "avatar_cas_hash": null,
                "runtime": rt, "output_contract": contract,
                "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null }
            })
        };
        let planner = send(&d, Method::POST, "/api/agents", mk_agent("Planner", false)).await?["id"]
            .as_str()
            .ok_or("no planner id")?
            .to_owned();
        let maker = send(&d, Method::POST, "/api/agents", mk_agent("Maker", true)).await?["id"]
            .as_str()
            .ok_or("no maker id")?
            .to_owned();
        send(&d, Method::POST, "/api/flows", serde_json::to_value(build_flow(&planner, &maker)?)?).await?;

        std::fs::write(
            rec.join("make.calls"),
            json!([
                ["write-png", { "path": "art/c0.png", "mark": "cand0" }],
                ["write-png", { "path": "art/c1.png", "mark": "cand1" }],
                ["save-asset", { "name": "hero", "files": ["art/c0.png", "art/c1.png"], "way": "code", "take": 0 }]
            ])
            .to_string(),
        )?;

        let sid = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": proj["id"], "flow_id": "flw_media_swap", "title": "Art",
                "brief": "Hero art.", "yolo_enabled": false, "turns": [], "cards_by": "user",
                "delivery_policy": "Manual"
            }),
        )
        .await?["id"]
            .as_str()
            .ok_or("no sid")?
            .to_owned();
        send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards"),
            json!({
                "code": "A", "title": "Card A", "brief": "Hero badge.",
                "acceptance_criteria": "Saved.", "column": "Backlog", "tags": [], "depends_on_codes": []
            }),
        )
        .await?;

        let (s1, gates1) = wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some())
        })
        .await?;
        let card_a = s1.cards.first().ok_or("no card A")?.clone();
        let gate_1 = gate_of(&gates1, &card_a).ok_or("no gate 1")?.clone();
        let cli_runs = || {
            std::fs::read_to_string(rec.join("cli_runs.log"))
                .map_or(0, |t| t.lines().count())
        };
        assert_eq!(cli_runs(), 1);

        let assets_uri = format!("/api/sessions/{sid}/assets");
        let list_hero = || async {
            let page: SessionAssetsResponse =
                serde_json::from_value(send(&d, Method::GET, &assets_uri, Value::Null).await?)?;
            Ok::<Vec<AssetCatalogRecord>, Box<dyn std::error::Error>>(
                page.assets
                    .into_iter()
                    .filter(|a| a.relative_path == "art/hero.png")
                    .collect(),
            )
        };
        let heroes_v1 = list_hero().await?;
        assert_eq!(heroes_v1.len(), 1);
        let hero_v1 = &heroes_v1[0];
        assert_eq!(hero_v1.version, 1);
        let AssetMadeBy::Try { ref try_id } = hero_v1.made_by else {
            return Err(format!("expected Try, got {:?}", hero_v1.made_by).into());
        };
        let store = d.state().workspaces.open(&ws).await?;
        let taken_1 = store.db().get_asset_try(try_id).await?.and_then(|t| t.taken).ok_or("no taken")?;
        let (hash_0, hash_1) = (taken_1.candidates[0].hash.clone(), taken_1.candidates[1].hash.clone());
        assert_ne!(hash_0, hash_1);
        assert_eq!(hero_v1.file.hash, hash_0);

        // AC 1: table-driven validation + Open CandidateChoice comment + pending swap + SendBack.
        let sel_uri = format!("/api/sessions/{sid}/cards/{}/select-candidate", card_a.id);
        for (uri, payload, want) in [
            (
                format!("/api/sessions/ses_missing/cards/{}/select-candidate", card_a.id),
                json!({ "asset_id": hero_v1.id, "candidate_index": 1 }),
                StatusCode::NOT_FOUND,
            ),
            (
                format!("/api/sessions/{sid}/cards/crd_missing/select-candidate"),
                json!({ "asset_id": hero_v1.id, "candidate_index": 1 }),
                StatusCode::NOT_FOUND,
            ),
            (
                sel_uri.clone(),
                json!({ "asset_id": "asc_missing", "candidate_index": 1 }),
                StatusCode::NOT_FOUND,
            ),
            (
                sel_uri.clone(),
                json!({ "asset_id": hero_v1.id, "candidate_index": 5 }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                sel_uri.clone(),
                json!({
                    "asset_id": hero_v1.id, "candidate_index": 1,
                    "note": "leak ghp_123456789012345678901234567890123456"
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            let (st, body) = send_raw(&d, Method::POST, &uri, payload).await?;
            assert_eq!(st, want, "{uri}: {body}");
        }

        let (st, sel_val) = send_raw(
            &d,
            Method::POST,
            &sel_uri,
            json!({ "asset_id": hero_v1.id, "candidate_index": 1, "note": null }),
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{sel_val}");
        let sel_resp: SelectCandidateResponse = serde_json::from_value(sel_val)?;
        assert_eq!(sel_resp.comment.state, ReviewCommentState::Open);
        assert_eq!(sel_resp.comment.asset_id.as_ref(), Some(&hero_v1.id));
        assert_eq!(
            sel_resp.comment.media_anchor,
            Some(MediaCommentAnchor::CandidateChoice {
                try_id: try_id.clone(),
                candidate_index: 1,
            })
        );
        assert_eq!((sel_resp.swap.candidate_index, sel_resp.swap.applied_at_ms), (1, None));

        // AC 2: zero-regeneration swap onto card branch, asset_catalog v2, Resolved comment, 0 CLI runs.
        let (_, gates2) = wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some_and(|og| og.gate_id != gate_1.gate_id))
        })
        .await?;
        let gate_2 = gate_of(&gates2, &card_a).ok_or("no gate 2")?.clone();
        assert_eq!(cli_runs(), 1, "candidate swap alone must not invoke CLI");

        let cb = card_branch_name(&SessionId::new(&sid), &card_a.code).ok_or("no card branch")?;
        let branch_bytes = git_out(&ws, &["show", &format!("{cb}:art/hero.png")])?;
        assert_eq!(hash_of(&branch_bytes), hash_1);

        let heroes_v2 = list_hero().await?;
        assert_eq!(heroes_v2.len(), 2);
        assert_eq!((heroes_v2[0].version, &heroes_v2[0].file.hash), (2, &hash_1));
        assert!(store.db().list_pending_candidate_swaps(&SessionId::new(&sid), &card_a.id).await?.is_empty());
        let comments_uri = format!("/api/sessions/{sid}/cards/{}/comments", card_a.id);
        let comments_after: Vec<ReviewComment> =
            serde_json::from_value(send(&d, Method::GET, &comments_uri, Value::Null).await?)?;
        assert_eq!(comments_after.len(), 1);
        assert_eq!(comments_after[0].state, ReviewCommentState::Resolved);

        // AC 3: when another open comment exists, materializes candidate #0 into worktree BEFORE CLI runs.
        let head_sha = String::from_utf8_lossy(&git_out(&ws, &["rev-parse", &cb])?).trim().to_owned();
        send(
            &d,
            Method::POST,
            &comments_uri,
            json!({
                "commit_sha": head_sha, "path": "art/hero.png", "side": "New",
                "start_line": 0, "end_line": 0, "line_text": "",
                "body": "MEDIA-03B-PIN: brighten emblem",
                "asset_id": heroes_v2[0].id,
                "media_anchor": { "kind": "image_point", "x_norm": 0.25, "y_norm": 0.75 }
            }),
        )
        .await?;
        std::fs::write(
            rec.join("make.calls"),
            json!([
                ["write-png", { "path": "art/c2.png", "mark": "cand0_edited" }],
                ["save-asset", { "name": "hero", "files": ["art/c2.png"], "way": "code", "take": 0 }]
            ])
            .to_string(),
        )?;
        let _ = std::fs::remove_file(rec.join("seen_before_cli.png"));

        send(
            &d,
            Method::POST,
            &sel_uri,
            json!({ "asset_id": heroes_v2[0].id, "candidate_index": 0, "note": null }),
        )
        .await?;
        wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some_and(|og| og.gate_id != gate_2.gate_id))
        })
        .await?;
        assert_eq!(cli_runs(), 2, "CLI should run once for the open ImagePoint comment");
        let seen_before = std::fs::read(rec.join("seen_before_cli.png"))?;
        assert_eq!(hash_of(&seen_before), hash_0, "candidate #0 must be in worktree before CLI starts");
        let prompt_hit = std::fs::read_dir(&prompts)?
            .filter_map(Result::ok)
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .any(|p| p.contains("MEDIA-03B-PIN: brighten emblem"));
        assert!(prompt_hit, "expected open ImagePoint comment in rerun CLI prompt");
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}
