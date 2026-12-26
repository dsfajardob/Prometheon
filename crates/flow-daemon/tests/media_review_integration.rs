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
//! 3. Another open comment still leaves a swap without a CLI run (the comment stays open); a
//!    pick sent with a note is a send back in words: the CLI runs once, the picked file in place.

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
    AssetCatalogRecord, AssetDetailResponse, AssetDiffPair, AssetKind, AssetMadeBy, AssetStore,
    AssetUsedBy, Blake3Hash, CardId, CliProviderDetector, EdgeKind, EventStore, FlowEdge,
    FlowGraph, FlowId, FlowNode, GateKind, HarnessDetection, HarnessId, LoginState,
    MediaCommentAnchor, NewEvent, NodeId, NodeKind, NodePosition, OpenGate, OutputKind, PortId,
    ProjectId, REPORT_INLINE_ASSET_MAX_BYTES, ReviewComment, ReviewCommentState, RunId,
    SVG_DIFF_TEXT_MAX_BYTES, SelectCandidateResponse, Session, SessionAssetsResponse, SessionCard,
    SessionEvent, SessionId, SessionReportAssetManifest, TurnId, card_branch_name,
    default_ports_for_kind, ports, session_branch_name,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
    start_daemon_with_detector,
};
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
        assert_eq!(sel_resp.comment.body, "Picked candidate 2");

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

        // AC 3: another open comment does not make a swap run the CLI: the pin stays open, the
        // picked file is on the card's branch and no invocation started.
        let invocations = || async {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invocations")
                .fetch_one(store.db().pool())
                .await?;
            Ok::<i64, Box<dyn std::error::Error>>(n)
        };
        let started_before = invocations().await?;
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
        send(
            &d,
            Method::POST,
            &sel_uri,
            json!({ "asset_id": heroes_v2[0].id, "candidate_index": 0, "note": null }),
        )
        .await?;
        let (_, gates3) = wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some_and(|og| og.gate_id != gate_2.gate_id))
        })
        .await?;
        let gate_3 = gate_of(&gates3, &card_a).ok_or("no gate 3")?.clone();
        assert_eq!(cli_runs(), 1, "a swap starts no CLI, even with another comment open");
        assert_eq!(invocations().await?, started_before, "a swap starts no invocation");
        let branch_bytes = git_out(&ws, &["show", &format!("{cb}:art/hero.png")])?;
        assert_eq!(hash_of(&branch_bytes), hash_0);
        let comments_3: Vec<ReviewComment> =
            serde_json::from_value(send(&d, Method::GET, &comments_uri, Value::Null).await?)?;
        let pin = (comments_3.iter())
            .find(|c| c.body == "MEDIA-03B-PIN: brighten emblem")
            .ok_or("no pin")?;
        assert_eq!(pin.state, ReviewCommentState::Open, "the pin waits for a send back");
        let picks: Vec<_> = (comments_3.iter())
            .filter(|c| matches!(c.media_anchor, Some(MediaCommentAnchor::CandidateChoice { .. })))
            .map(|c| (c.body.as_str(), c.state))
            .collect();
        assert_eq!(
            picks,
            [
                ("Picked candidate 2", ReviewCommentState::Resolved),
                ("Picked candidate 1", ReviewCommentState::Resolved)
            ]
        );

        // AC 4: a pick sent with a note is a send back in words: candidate #1 is in the worktree
        // before the CLI starts, and the CLI runs once with the open pin in its prompt.
        std::fs::write(
            rec.join("make.calls"),
            json!([
                ["write-png", { "path": "art/c2.png", "mark": "cand1_edited" }],
                ["save-asset", { "name": "hero", "files": ["art/c2.png"], "way": "code", "take": 0 }]
            ])
            .to_string(),
        )?;
        let _ = std::fs::remove_file(rec.join("seen_before_cli.png"));
        let heroes_v3 = list_hero().await?;
        assert_eq!((heroes_v3[0].version, &heroes_v3[0].file.hash), (3, &hash_0));
        send(
            &d,
            Method::POST,
            &sel_uri,
            json!({ "asset_id": heroes_v3[0].id, "candidate_index": 1, "note": "Warmer, please." }),
        )
        .await?;
        wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some_and(|og| og.gate_id != gate_3.gate_id))
        })
        .await?;
        assert_eq!(cli_runs(), 2, "the note runs the CLI once");
        let seen_before = std::fs::read(rec.join("seen_before_cli.png"))?;
        assert_eq!(hash_of(&seen_before), hash_1, "candidate #1 must be in worktree before CLI starts");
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

#[tokio::test]
async fn readonly_diff_pair_report_manifest_used_by_tree_and_range_content() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, data) = (root.join("ws"), root.join("data"));
    std::fs::create_dir_all(ws.join("art"))?;
    let png_v0: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRv000";
    let png_v1: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRv111";
    let png_v2: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRv222";
    let svg_v0 = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";
    let svg_big = format!("<svg>{}</svg>", "a".repeat(70 * 1024));
    let mut big_png = b"\x89PNG\r\n\x1a\n".to_vec();
    big_png.resize(usize::try_from(REPORT_INLINE_ASSET_MAX_BYTES)? + 1, 0x5A);
    let ogg: Vec<u8> = (0_u8..32)
        .map(|i| if i < 4 { b"OggS"[usize::from(i)] } else { i })
        .collect();
    let mp4: Vec<u8> = (0_u8..32)
        .map(|i| {
            if (4..8).contains(&i) {
                b"ftyp"[usize::from(i - 4)]
            } else {
                i
            }
        })
        .collect();

    git_out(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("art/base.png"), png_v0)?;
    std::fs::write(ws.join("art/base.svg"), svg_v0)?;
    git_out(&ws, &["add", "-A"])?;
    git_out(&ws, &["commit", "-q", "--no-verify", "-m", "base"])?;
    let base_sha = String::from_utf8_lossy(&git_out(&ws, &["rev-parse", "HEAD"])?)
        .trim()
        .to_owned();

    let d = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;

    let outcome: TestResult = async {
        let proj = send(&d, Method::POST, "/api/projects", json!({ "name": "M", "description": "", "root_path": ws })).await?;
        let pid = proj["id"].as_str().ok_or("no pid")?.to_owned();
        let fid = proj["linked_folders"][0]["id"].as_str().ok_or("no fid")?.to_owned();
        let mk_ses = |title: &str| {
            let (pid, title, d) = (pid.clone(), title.to_owned(), &d);
            async move {
                let s = send(
                    d,
                    Method::POST,
                    "/api/sessions",
                    json!({ "project_id": pid, "title": title, "brief": "b", "yolo_enabled": false, "turns": [] }),
                )
                .await?;
                Ok::<SessionId, Box<dyn std::error::Error>>(SessionId::new(
                    s["id"].as_str().ok_or("no sid")?,
                ))
            }
        };
        let (sid, child_sid, sibling_sid) = (mk_ses("Root").await?, mk_ses("Child").await?, mk_ses("Sib").await?);
        let with_card: Session = serde_json::from_value(send(
            &d, Method::POST, &format!("/api/sessions/{sid}/cards"),
            json!({ "code": "A", "title": "Card A", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [] }),
        ).await?)?;
        let card_a = with_card.cards.first().ok_or("no card")?.clone();

        let sb = session_branch_name(&sid);
        let cb = card_branch_name(&sid, &card_a.code).ok_or("no card branch")?;
        git_out(&ws, &["branch", &sb, &base_sha])?;
        git_out(&ws, &["checkout", "-q", "-b", &cb, &sb])?;
        std::fs::write(ws.join("art/base.png"), png_v1)?;
        std::fs::write(ws.join("art/base.svg"), &svg_big)?;
        std::fs::write(ws.join("art/added.png"), png_v2)?;
        std::fs::write(ws.join("art/gone.png"), png_v0)?;
        git_out(&ws, &["add", "-A"])?;
        git_out(&ws, &["commit", "-q", "--no-verify", "-m", "card work"])?;
        git_out(&ws, &["rm", "-q", "art/gone.png"])?;
        git_out(&ws, &["commit", "-q", "--no-verify", "-m", "remove gone"])?;
        git_out(&ws, &["checkout", "-q", "main"])?;

        let store = d.state().workspaces.open(&ws).await?;
        let put = |bytes: &[u8], name: &str, kind: AssetKind, mime: &str| {
            let store = store.clone();
            let (bytes, name, mime) = (bytes.to_vec(), name.to_owned(), mime.to_owned());
            async move { store.asset_store().put_bytes(&bytes, &name, kind, &mime, &NodeId::new("w")).await }
        };
        let keep_one = |s: &SessionId, card: Option<&CardId>, turn: Option<&str>, path: &str, h: flow_contracts::AssetHandle| {
            let store = store.clone();
            let run = CollectedNodeRun {
                session_id: Some(s.clone()), turn_id: turn.map(TurnId::new), card_id: card.cloned(),
                run_id: RunId::new("run_1"), node_id: NodeId::new("w"), iteration: 1,
                invocation_id: None, agent_id: None, folder_id: Some(fid.clone()),
            };
            let f = CollectedFile { relative_path: path.to_owned(), file: h, measures: None, scene: None, description: None, made_by: AssetMadeBy::NotReported, in_lfs: false };
            async move { Ok::<AssetCatalogRecord, Box<dyn std::error::Error>>(store.db().keep_collected_assets(&run, vec![f]).await?.remove(0)) }
        };

        let added_v1 = keep_one(&sid, Some(&card_a.id), Some("trn_1"), "art/added.png", put(png_v1, "added.png", AssetKind::Image, "image/png").await?).await?;
        let added_v2 = keep_one(&sid, Some(&card_a.id), Some("trn_1"), "art/added.png", put(png_v2, "added.png", AssetKind::Image, "image/png").await?).await?;
        let mod_base = keep_one(&sid, Some(&card_a.id), None, "art/base.png", put(png_v1, "base.png", AssetKind::Image, "image/png").await?).await?;
        let mod_svg = keep_one(&sid, Some(&card_a.id), None, "art/base.svg", put(svg_big.as_bytes(), "base.svg", AssetKind::Image, "image/svg+xml").await?).await?;
        let gone = keep_one(&sid, Some(&card_a.id), None, "art/gone.png", put(png_v0, "gone.png", AssetKind::Image, "image/png").await?).await?;
        let big_rec = keep_one(&sid, None, None, "art/big.png", put(&big_png, "big.png", AssetKind::Image, "image/png").await?).await?;
        let ogg_rec = keep_one(&sid, None, None, "art/sfx.ogg", put(&ogg, "sfx.ogg", AssetKind::Audio, "audio/ogg").await?).await?;
        let mp4_rec = keep_one(&sid, None, None, "art/clip.mp4", put(&mp4, "clip.mp4", AssetKind::Video, "video/mp4").await?).await?;
        let html_rec = keep_one(&sid, None, None, "art/page.html", put(b"<script>x</script>", "page.html", AssetKind::Text, "text/html").await?).await?;
        let child_rec = keep_one(&child_sid, None, None, "art/child.png", put(png_v0, "child.png", AssetKind::Image, "image/png").await?).await?;
        let sibling_rec = keep_one(&sibling_sid, None, None, "art/sib.png", put(png_v0, "sib.png", AssetKind::Image, "image/png").await?).await?;

        // Link child_sid under sid via durable event tree + pin comment + art-direction reference.
        store.db().event_store().append(
            NewEvent::session(child_sid.clone(), None, SessionEvent::RoundStarted { round: 1 })
                .with_top_session(sid.clone())
                .with_session_path(vec![sid.clone(), child_sid.clone()]),
        ).await?;
        send(&d, Method::POST, &format!("/api/sessions/{sid}/cards/{}/comments", card_a.id), json!({
            "folder_id": fid, "commit_sha": base_sha, "path": "art/added.png", "side": "New",
            "start_line": 0, "end_line": 0, "line_text": "", "body": "Pin",
            "asset_id": added_v2.id, "media_anchor": { "kind": "image_point", "x_norm": 0.5, "y_norm": 0.5 }
        })).await?;
        let reference = flow_contracts::ArtReference {
            id: flow_contracts::ArtReferenceId::new("arf_media"),
            file: added_v2.file.clone(),
            note: None,
            added_at_utc_ms: 1,
        };
        let art = flow_contracts::ArtDirection { references: vec![reference], ..Default::default() };
        store.db().save_art_direction(&art, Some(0)).await?;

        // AC 1: diff-pair resolves Added, Modified (catalog & base commit), bounded SVG, Removed.
        let diff_of = |aid: &str| {
            let (d, uri) = (&d, format!("/api/sessions/{sid}/assets/{aid}/diff-pair"));
            async move {
                let v = send(d, Method::GET, &uri, Value::Null).await?;
                Ok::<AssetDiffPair, Box<dyn std::error::Error>>(serde_json::from_value(v)?)
            }
        };
        assert!(matches!(diff_of(added_v1.id.as_str()).await?, AssetDiffPair::Added { after } if after.asset_id == Some(added_v1.id.clone()) && after.svg_text.is_none()));
        assert!(matches!(diff_of(added_v2.id.as_str()).await?, AssetDiffPair::Modified { before, after } if before.asset_id == Some(added_v1.id.clone()) && after.asset_id == Some(added_v2.id.clone()) && before.svg_text.is_none()));
        assert!(matches!(diff_of(mod_base.id.as_str()).await?, AssetDiffPair::Modified { before, after } if before.asset_id.is_none() && before.commit_sha.as_deref() == Some(base_sha.as_str()) && before.mime == "image/png" && after.asset_id == Some(mod_base.id.clone())));
        match diff_of(mod_svg.id.as_str()).await? {
            AssetDiffPair::Modified { before, after } => {
                assert_eq!((before.commit_sha.as_deref(), before.svg_text.as_deref()), (Some(base_sha.as_str()), Some(svg_v0)));
                let after_svg = after.svg_text.as_deref().ok_or("missing after svg_text")?;
                assert!(after_svg.starts_with("<svg>") && after_svg.len() == usize::try_from(SVG_DIFF_TEXT_MAX_BYTES)?);
            }
            other @ (AssetDiffPair::Added { .. } | AssetDiffPair::Removed { .. }) => {
                return Err(format!("expected Modified SVG, got {other:?}").into());
            }
        }
        assert!(matches!(diff_of(gone.id.as_str()).await?, AssetDiffPair::Removed { before } if before.asset_id == Some(gone.id.clone())));
        assert_eq!(send_raw(&d, Method::GET, &format!("/api/sessions/{sid}/assets/{}/diff-pair", sibling_rec.id), Value::Null).await?.0, StatusCode::NOT_FOUND);

        // AC 2: report-manifest embeds only <=200 KiB passive rasters.
        let manifest: SessionReportAssetManifest = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets/report-manifest"), Value::Null).await?,
        )?;
        assert!(!manifest.truncated);
        for (aid, want_inlined) in [
            (&added_v2.id, true), (&big_rec.id, false), (&mod_svg.id, false),
            (&ogg_rec.id, false), (&mp4_rec.id, false), (&html_rec.id, false),
        ] {
            let e = manifest.entries.iter().find(|e| &e.asset_id == aid).ok_or("missing manifest entry")?;
            assert_eq!((e.inline_base64.is_some(), e.omitted_large_binary), (want_inlined, !want_inlined), "{aid}");
        }

        // AC 3: used_by (Card, Turn, ArtDirectionReference) + Range 206 for audio/video + attachment for SVG/HTML.
        let detail: AssetDetailResponse = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets/{}", added_v2.id), Value::Null).await?,
        )?;
        let used = detail.used_by.unwrap_or_default();
        assert!(used.contains(&AssetUsedBy::Card { card_id: card_a.id.clone() }));
        assert!(used.contains(&AssetUsedBy::Turn { turn_id: TurnId::new("trn_1") }));
        assert!(used.contains(&AssetUsedBy::ArtDirectionReference { project_id: ProjectId::new(&pid) }));

        for (aid, range, mime, expected) in [
            (&ogg_rec.id, "bytes=4-11", "audio/ogg", &ogg[4..=11]),
            (&mp4_rec.id, "bytes=0-7", "video/mp4", &mp4[0..=7]),
        ] {
            let req = Request::builder().method(Method::GET)
                .uri(format!("/api/sessions/{sid}/assets/{aid}/content"))
                .header(header::HOST, d.addr().to_string()).header(header::ORIGIN, d.origin())
                .header(header::RANGE, range).body(Body::empty())?;
            let resp = d.router().oneshot(req).await?;
            assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT, "{mime}");
            assert_eq!(resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()), Some(mime));
            assert_eq!(resp.headers().get(header::ACCEPT_RANGES).and_then(|v| v.to_str().ok()), Some("bytes"));
            assert!(resp.headers().get(header::CONTENT_RANGE).is_some());
            assert!(resp.headers().get(header::CONTENT_DISPOSITION).is_none());
            assert_eq!(&to_bytes(resp.into_body(), 1 << 20).await?[..], expected);
        }
        for aid in [&mod_svg.id, &html_rec.id] {
            let req = Request::builder().method(Method::GET)
                .uri(format!("/api/sessions/{sid}/assets/{aid}/content"))
                .header(header::HOST, d.addr().to_string()).header(header::ORIGIN, d.origin())
                .body(Body::empty())?;
            let resp = d.router().oneshot(req).await?;
            assert_eq!(resp.status(), StatusCode::OK);
            let disp = resp.headers().get(header::CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()).unwrap_or("");
            assert!(disp.starts_with("attachment;"), "{aid}: {disp}");
        }

        // AC 4: ?tree=true includes child-session assets while omitting unrelated sibling sessions.
        let own: SessionAssetsResponse = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets"), Value::Null).await?,
        )?;
        let tree: SessionAssetsResponse = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets?tree=true"), Value::Null).await?,
        )?;
        assert!(!own.assets.iter().any(|a| a.id == child_rec.id || a.id == sibling_rec.id));
        assert!(tree.assets.iter().any(|a| a.id == child_rec.id));
        assert!(!tree.assets.iter().any(|a| a.id == sibling_rec.id));
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// MEDIA-03D integration tests:
/// 1. `save_asset` validates & persists `source_path` / `preview_file`, `asset_collector` /
///    `asset_catalog` persist them, and `model_supports_vision == Some(false)` forces candidate 0
///    with notice.
/// 2. `agent_executor` passes `model_supports_vision` into `art_direction_part` (omitting ref
///    paths when `Some(false)`) and forwards `source_path` into rework briefs.
/// 3. Vision-capable (`!= Some(false)`) downstream/reviewer runs materialize read-only files
///    under `.prometheon/runs/<run_id>/media/`, name them in `assets_brief_part`, clean up on
///    run end, and `OrphanReaper` sweeps leftover `media/` dirs; non-vision runs skip it.
#[tokio::test]
async fn vision_source_path_preview_file_and_run_media_lifecycle() -> TestResult {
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
         input=$(cat)\n\
         pf=$(mktemp '{}/p.XXXXXX')\n\
         printf '%s\\n%s' \"$*\" \"$input\" > \"$pf\"\n\
         ls '{}/.prometheon/runs/'*/media/* 2>/dev/null >> '{}/seen_media.log' || true\n\
         export FAKE_CLI_NO_DELIVERABLE=1\n\
         export FAKE_CLI_HELPER_CALLS_FILE='{}/make.calls'\n\
         printf '%s' \"$input\" | PATH='{}:'\"$PATH\" exec node '{}' --provider codex \"$@\"\n",
        fake.display(),
        prompts.display(),
        ws.display(),
        rec.display(),
        rec.display(),
        helper.display(),
        fake.display()
    );
    write_exe(&bin.join("codex"), &shim)?;

    std::fs::create_dir_all(ws.join("work"))?;
    std::fs::write(ws.join("README.md"), "# Vision\n")?;
    std::fs::write(ws.join("work/hero.blend"), b"BLENDER-v300")?;
    std::fs::write(ws.join("work/not_img.txt"), b"plain text")?;
    git_out(&ws, &["init", "-q", "-b", "main"])?;
    git_out(&ws, &["add", "-A"])?;
    git_out(&ws, &["commit", "-q", "--no-verify", "-m", "init"])?;

    let d = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data,
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(FakeCodex(bin)),
    )
    .await?;

    let outcome: TestResult = async {
        // Register blind (supports_vision: false) and vision (supports_vision: true) models.
        send(
            &d,
            Method::PUT,
            "/api/catalog",
            json!({
                "schema_version": 1,
                "harnesses": {
                    "Codex": {
                        "harness_id": "Codex",
                        "cli_models": [],
                        "user_overrides": [
                            { "id": "gpt-blind", "label": "Blind", "efforts": [], "supports_vision": false },
                            { "id": "gpt-vision", "label": "Vision", "efforts": [], "supports_vision": true }
                        ],
                        "removed_model_ids": []
                    }
                }
            }),
        )
        .await?;

        let proj = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({ "name": "Vision", "description": "", "root_path": ws }),
        )
        .await?;

        // Save project art direction with a raster reference picture + text note.
        let store = d.state().workspaces.open(&ws).await?;
        let ref_handle = store
            .asset_store()
            .put_bytes(
                b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRref0",
                "ref.png",
                AssetKind::Image,
                "image/png",
                &NodeId::new("art_ref"),
            )
            .await?;
        let art = flow_contracts::ArtDirection {
            style: "Bold cel shading".to_owned(),
            references: vec![flow_contracts::ArtReference {
                id: flow_contracts::ArtReferenceId::new("arf_v1"),
                file: ref_handle,
                note: Some("Keep thick outlines".to_owned()),
                added_at_utc_ms: 1,
            }],
            ..Default::default()
        };
        store.db().save_art_direction(&art, Some(0)).await?;

        let mk_agent = |name: &str, model: &str, worker: bool| {
            let mut rt = json!({
                "runtime_kind": "cli_harness", "provider": "Codex", "model": model,
                "system_prompt": "", "main_prompt": "Do work.",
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
        let planner = send(&d, Method::POST, "/api/agents", mk_agent("P", "gpt-vision", false)).await?["id"]
            .as_str()
            .ok_or("no planner")?
            .to_owned();
        let blind_maker = send(&d, Method::POST, "/api/agents", mk_agent("BlindMaker", "gpt-blind", true)).await?["id"]
            .as_str()
            .ok_or("no maker")?
            .to_owned();
        send(&d, Method::POST, "/api/flows", serde_json::to_value(build_flow(&planner, &blind_maker)?)?).await?;

        // AC 1: invalid source_path / preview_file refused, valid ones persisted, take=1 forced to 0 on blind model.
        std::fs::write(
            rec.join("make.calls"),
            json!([
                ["write-png", { "path": "art/c0.png", "mark": "cand0" }],
                ["write-png", { "path": "art/c1.png", "mark": "cand1" }],
                ["write-png", { "path": "art/prev.png", "mark": "prev" }],
                ["save-asset", { "name": "bad1", "files": ["art/c0.png"], "way": "code", "source_path": "../escape.blend" }],
                ["save-asset", { "name": "bad2", "files": ["art/c0.png"], "way": "code", "preview_file": "work/not_img.txt" }],
                ["save-asset", {
                    "name": "hero", "files": ["art/c0.png", "art/c1.png"], "way": "code", "take": 1,
                    "source_path": "work/hero.blend", "preview_file": "art/prev.png"
                }]
            ])
            .to_string(),
        )?;

        let sid = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": proj["id"], "flow_id": "flw_media_swap", "title": "Vision",
                "brief": "Hero.", "yolo_enabled": false, "turns": [], "cards_by": "user",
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
                "code": "A", "title": "Card A", "brief": "Hero.",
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

        let page: SessionAssetsResponse = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets"), Value::Null).await?,
        )?;
        let hero = page
            .assets
            .iter()
            .find(|a| a.relative_path == "art/hero.png")
            .ok_or("missing hero")?;
        assert_eq!(hero.source_path.as_deref(), Some("work/hero.blend"));
        assert_eq!(hero.preview_file.as_ref().map(|p| p.mime.as_str()), Some("image/png"));
        let AssetMadeBy::Try { ref try_id } = hero.made_by else {
            return Err("expected Try".into());
        };
        let taken = store.db().get_asset_try(try_id).await?.and_then(|t| t.taken).ok_or("no taken")?;
        assert_eq!(taken.taken_index, 0, "non-vision model must force candidate 0");
        assert!(
            taken.notice.as_deref().is_some_and(|n| n.contains("does not read pictures")),
            "{:?}",
            taken.notice
        );
        assert_eq!(taken.source_path.as_deref(), Some("work/hero.blend"));
        assert!(taken.preview_file.is_some());

        // AC 2a: blind model's art_direction_part includes note but omits reference file paths.
        let read_prompts = || -> Vec<String> {
            std::fs::read_dir(&prompts)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .collect()
        };
        let p1 = read_prompts().join("\n");
        assert!(p1.contains("Keep thick outlines"), "missing art note");
        assert!(!p1.contains("reference-1.png"), "blind model must not receive reference file path");

        // AC 2b: send back with open media comment -> rework brief forwards source_path.
        let cb = card_branch_name(&SessionId::new(&sid), &card_a.code).ok_or("no card branch")?;
        let head_sha = String::from_utf8_lossy(&git_out(&ws, &["rev-parse", &cb])?).trim().to_owned();
        send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards/{}/comments", card_a.id),
            json!({
                "commit_sha": head_sha, "path": "art/hero.png", "side": "New",
                "start_line": 0, "end_line": 0, "line_text": "", "body": "Sharpen outline",
                "asset_id": hero.id, "media_anchor": { "kind": "image_point", "x_norm": 0.5, "y_norm": 0.5 }
            }),
        )
        .await?;
        for entry in std::fs::read_dir(&prompts)?.filter_map(Result::ok) {
            let _ = std::fs::remove_file(entry.path());
        }
        std::fs::write(
            rec.join("make.calls"),
            json!([
                ["write-png", { "path": "art/c2.png", "mark": "rework" }],
                ["save-asset", { "name": "hero", "files": ["art/c2.png"], "way": "code", "source_path": "work/hero.blend" }]
            ])
            .to_string(),
        )?;
        send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", gate_1.gate_id),
            serde_json::to_value(flow_contracts::GateDecisionRequest {
                expected_version: gate_1.version,
                decision: flow_contracts::GateDecision::SendBack {
                    note: "Revise hero.".to_owned(),
                },
                confirm_open_comments: None,
            })?,
        )
        .await?;
        wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some_and(|og| og.gate_id != gate_1.gate_id))
        })
        .await?;
        let p2 = read_prompts().join("\n");
        assert!(
            p2.contains("Source file: work/hero.blend (edit the source file and re-export art/hero.png)."),
            "expected source_path in rework brief: {p2}"
        );

        // AC 3: downstream vision-capable vs non-vision reviewer runs + run-end cleanup + orphan reap.
        let catalog_img = store
            .asset_store()
            .put_bytes(
                b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRrev0",
                "off_tree.png",
                AssetKind::Image,
                "image/png",
                &NodeId::new("prev"),
            )
            .await?;
        let off_rec = store
            .db()
            .keep_collected_assets(
                &CollectedNodeRun {
                    session_id: Some(SessionId::new(&sid)),
                    turn_id: None,
                    card_id: None,
                    run_id: RunId::new("run_earlier"),
                    node_id: NodeId::new("prev"),
                    iteration: 0,
                    invocation_id: None,
                    agent_id: None,
                    folder_id: None,
                },
                vec![CollectedFile {
                    relative_path: "art/not_in_worktree.png".to_owned(),
                    file: catalog_img,
                    measures: None,
                    scene: None,
                    description: Some("Off-tree render".to_owned()),
                    made_by: AssetMadeBy::NotReported,
                    in_lfs: false,
                }],
            )
            .await?
            .remove(0);

        let vis_rev = send(&d, Method::POST, "/api/agents", mk_agent("VisRev", "gpt-vision", false)).await?["id"]
            .as_str()
            .ok_or("no vis_rev")?
            .to_owned();
        let blind_rev = send(&d, Method::POST, "/api/agents", mk_agent("BlindRev", "gpt-blind", false)).await?["id"]
            .as_str()
            .ok_or("no blind_rev")?
            .to_owned();
        std::fs::write(rec.join("make.calls"), "[]")?;

        for (label, agent_id, expect_media) in [("vision", vis_rev, true), ("blind", blind_rev, false)] {
            for entry in std::fs::read_dir(&prompts)?.filter_map(Result::ok) {
                let _ = std::fs::remove_file(entry.path());
            }
            let _ = std::fs::remove_file(rec.join("seen_media.log"));
            let (in_p, out_p) = default_ports_for_kind(&NodeKind::Agent {
                agent_id: Some(agent_id.clone().into()),
                overrides: None,
                output_globs: Vec::new(),
                required_output: Some(OutputKind::Text),
            });
            let (s_in, s_out) = default_ports_for_kind(&NodeKind::Start {});
            let (e_in, e_out) = default_ports_for_kind(&NodeKind::End {});
            let rev_flow = FlowGraph {
                id: FlowId::from(format!("flw_rev_{label}")),
                name: format!("Rev {label}"),
                description: String::new(),
                nodes: vec![
                    FlowNode { id: NodeId::from("start"), label: "Start".into(), position: NodePosition::default(), kind: NodeKind::Start {}, inputs: s_in, outputs: s_out, ui_meta: None },
                    FlowNode {
                        id: NodeId::from("rev"), label: "Rev".into(), position: NodePosition::default(),
                        kind: NodeKind::Agent { agent_id: Some(agent_id.into()), overrides: None, output_globs: Vec::new(), required_output: Some(OutputKind::Text) },
                        inputs: in_p, outputs: out_p, ui_meta: None,
                    },
                    FlowNode { id: NodeId::from("end"), label: "End".into(), position: NodePosition::default(), kind: NodeKind::End {}, inputs: e_in, outputs: e_out, ui_meta: None },
                ],
                edges: vec![FlowEdge {
                    id: "e1".into(), source_node: NodeId::from("start"), source_port: PortId::from(ports::START_OUT),
                    target_node: NodeId::from("rev"), target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                    kind: EdgeKind::Forward, interaction: None, when: None, is_default: None, fan_out: None, handoff_mode: None,
                }],
                ui_meta: None,
            };
            let ctx = flow_daemon::agent_executor::SessionRunContext {
                session_id: SessionId::new(&sid),
                turn_id: TurnId::new("trn_rev"),
                brief: "Review assets.".to_owned(),
                card: None,
                repair: None,
                feedback: None,
                no_send_back: Default::default(),
                resume: None,
                breakpoints: None,
                node_overrides: Default::default(),
                owner_routes: Vec::new(),
                appetite: None,
                no_appetite: Default::default(),
                given: None,
                node_kinds: Default::default(),
                key_scope: None,
                handed_in: Default::default(),
                session_flow: None,
                round_report: None,
                folder_bases: Default::default(),
                art_direction: None,
            };
            let started = d
                .state()
                .run_manager
                .start_run(flow_daemon::run_manager::RunLaunch::Graph {
                    flow: rev_flow,
                    workspace_root: Some(ws.clone()),
                    session: Some(ctx),
                })
                .await
                .map_err(|e| format!("start_run {label}: {e:?}"))?;
            let deadline = Instant::now() + WAIT;
            while Instant::now() < deadline {
                let active = d.state().run_manager.active_run_ids().await;
                let st = store.db().get_run_status(&started.run_id).await?;
                if !active.contains(&started.run_id)
                    && st.is_some_and(flow_daemon::run_manager::is_terminal_run_status)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let seen_media = std::fs::read_to_string(rec.join("seen_media.log")).unwrap_or_default();
            let rev_prompt = read_prompts().join("\n");
            let media_dir = store.paths().run_media_dir(&started.run_id).ok_or("media dir")?;
            assert!(!media_dir.exists(), "{label}: run_media dir must be cleaned up on run end");
            if expect_media {
                assert!(seen_media.contains(off_rec.id.as_str()), "vision reviewer must see materialized media: {seen_media}");
                assert!(rev_prompt.contains("/media/") && rev_prompt.contains(off_rec.id.as_str()), "vision reviewer prompt must name materialized media path: {rev_prompt}");
            } else {
                assert!(seen_media.trim().is_empty(), "blind reviewer must not materialize media: {seen_media}");
                assert!(!rev_prompt.contains("/media/"), "blind reviewer prompt must not name /media/: {rev_prompt}");
            }
        }

        // Orphan reap sweeps leftover runs/<run_id>/media/ directory.
        let orphan_run = RunId::new("run_orphan_media");
        let made = flow_daemon::materialize_run_media(
            store.paths(),
            store.asset_store().as_ref(),
            &orphan_run,
            &ws,
            std::slice::from_ref(&off_rec),
        )
        .await?
        .ok_or("expected orphan media")?;
        assert!(made.dir.exists());
        let reaper = flow_daemon::OrphanReaper::new(
            d.state().db.clone(),
            Arc::clone(&d.state().workspaces),
            Arc::clone(&d.state().run_manager),
        );
        let _ = reaper.sweep_all().await;
        assert!(!made.dir.exists(), "orphan reaper must remove leftover runs/<run_id>/media");
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}
