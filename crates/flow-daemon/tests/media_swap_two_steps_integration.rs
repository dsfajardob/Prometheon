#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A candidate pick on a card that passes two per-card steps, the card's own gate on the later
//! one (the review fix check's proofs A and B): the pick runs again only the card's unit of the
//! step that made the file, which puts the picked file in place; no CLI starts and no
//! invocation is recorded, whether the maker is the first step or the second.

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
    AssetMadeBy, Blake3Hash, CliProviderDetector, EdgeKind, FlowEdge, FlowGraph, FlowGraphUiMeta,
    FlowId, FlowNode, GateKind, HarnessDetection, HarnessId, LoginState, NodeId, NodeKind,
    NodePosition, OpenGate, OutputKind, PortId, ReviewComment, ReviewCommentState, Session,
    SessionAssetsResponse, SessionCard, SessionId, card_branch_name, default_ports_for_kind, ports,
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

fn build_flow(
    planner: &str,
    maker: &str,
    checker: &str,
    maker_first: bool,
) -> TestResult<FlowGraph> {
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
    let check_kind = NodeKind::Agent {
        agent_id: Some(checker.into()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: None,
    };
    let (make_at, check_at) = if maker_first { (1, 2) } else { (2, 1) };
    let mut ui_meta = json!({
        "is_template": false,
        "turns": [
            {
                "id": "pln", "order_index": 0, "title": "Plan", "description": "",
                "output_kind": "Cards", "skippable_when": "user_authored_cards",
                "gate": { "kind": "select_items" }
            },
            {
                "id": "stp", "order_index": make_at, "title": "Make",
                "description": "", "output_name": "hero", "output_kind": "Asset",
                "step_mode": "per_card_loop"
            },
            {
                "id": "chk", "order_index": check_at, "title": "Check",
                "description": "", "output_name": "checked", "output_kind": "Any",
                "step_mode": "per_card_loop"
            }
        ]
    });
    // The card's own gate is on the later step.
    let turns = ui_meta
        .get_mut("turns")
        .and_then(Value::as_array_mut)
        .ok_or("no turns")?;
    let later = (turns.iter_mut())
        .find(|t| t["order_index"] == 2)
        .ok_or("no later step")?;
    later["gate"] = json!({ "kind": "approve_card" });
    let ui_meta: FlowGraphUiMeta = serde_json::from_value(ui_meta)?;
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
            mk_node("check", check_kind, Some("chk"))?,
            mk_node("end", NodeKind::End {}, None)?,
        ],
        edges: vec![
            edge("e_plan", "start", ports::START_OUT, "plan"),
            edge("e_make", "start", ports::START_OUT, "make"),
            edge("e_check", "start", ports::START_OUT, "check"),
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

/// Proof A: make, then check with the card's gate (the shape of `tpl_software_factory`'s steps
/// 3 and 4). The check step keeps the attempt that passed.
#[tokio::test]
async fn a_pick_on_a_card_with_two_per_card_steps_starts_no_cli() -> TestResult {
    swap_on_two_per_card_steps(true).await
}

/// Proof B: the maker is the second step and holds the card's gate. The first step does not run
/// again, and the maker takes the pick without running, so nothing saves over it.
#[tokio::test]
async fn a_pick_when_the_maker_is_the_second_per_card_step_starts_no_cli() -> TestResult {
    swap_on_two_per_card_steps(false).await
}

async fn swap_on_two_per_card_steps(maker_first: bool) -> TestResult {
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
    // Logs which agent ran ("make" or "check", by its main prompt); only the maker calls tools.
    let shim = format!(
        "#!/bin/sh\n\
         case \" $* \" in *\" --version \"*|*\" -V \"*) exec node '{fake}' --provider codex \"$@\" ;; esac\n\
         input=$(cat)\n\
         pf=$(mktemp '{prompts}/p.XXXXXX')\n\
         printf '%s\\n%s' \"$*\" \"$input\" > \"$pf\"\n\
         export FAKE_CLI_NO_DELIVERABLE=1\n\
         if grep -q 'CHECK-THE-ART' \"$pf\"; then printf 'check\\n' >> '{rec}/cli_runs.log'\n\
         else printf 'make\\n' >> '{rec}/cli_runs.log'; export FAKE_CLI_HELPER_CALLS_FILE='{rec}/make.calls'; fi\n\
         printf '%s' \"$input\" | PATH='{helper}:'\"$PATH\" exec node '{fake}' --provider codex \"$@\"\n",
        fake = fake.display(),
        rec = rec.display(),
        prompts = prompts.display(),
        helper = helper.display(),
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
        let mk_agent = |name: &str, role: u8| {
            let main = if role == 2 { "CHECK-THE-ART now." } else { "Make art." };
            let mut rt = json!({
                "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
                "system_prompt": "", "main_prompt": main,
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
            });
            let contract = match role {
                1 => {
                    rt["asset_worker"] = json!({ "ways": ["code"], "output_path": "art", "candidate_count": 4 });
                    json!({ "kind": "asset", "accepted_mimes": [] })
                }
                2 => json!({ "kind": "any" }),
                _ => json!({ "kind": "cards" }),
            };
            json!({
                "project_id": null, "name": name, "role": name, "avatar_cas_hash": null,
                "runtime": rt, "output_contract": contract,
                "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null }
            })
        };
        let id_of = |v: Value| v["id"].as_str().map(str::to_owned).ok_or("no agent id");
        let planner = id_of(send(&d, Method::POST, "/api/agents", mk_agent("Planner", 0)).await?)?;
        let maker = id_of(send(&d, Method::POST, "/api/agents", mk_agent("Maker", 1)).await?)?;
        let checker = id_of(send(&d, Method::POST, "/api/agents", mk_agent("Checker", 2)).await?)?;
        send(&d, Method::POST, "/api/flows", serde_json::to_value(build_flow(&planner, &maker, &checker, maker_first)?)?).await?;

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
        let runs = || std::fs::read_to_string(rec.join("cli_runs.log")).unwrap_or_default();
        let before = runs();

        let page: SessionAssetsResponse = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets"), Value::Null).await?,
        )?;
        let hero = (page.assets.iter())
            .find(|a| a.relative_path == "art/hero.png")
            .ok_or("no hero")?
            .clone();
        let store = d.state().workspaces.open(&ws).await?;
        let invocations = || async {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invocations")
                .fetch_one(store.db().pool())
                .await?;
            Ok::<i64, Box<dyn std::error::Error>>(n)
        };
        let started_before = invocations().await?;

        let sel_uri = format!("/api/sessions/{sid}/cards/{}/select-candidate", card_a.id);
        let sel = send(&d, Method::POST, &sel_uri, json!({ "asset_id": hero.id, "candidate_index": 1 })).await?;
        assert_eq!(sel["comment"]["body"], "Picked candidate 2");
        wait_gate(&d, &ws, &sid, |s, g| {
            s.cards.first().is_some_and(|c| gate_of(g, c).is_some_and(|og| og.gate_id != gate_1.gate_id))
        })
        .await?;
        let after = runs();
        let started_after = invocations().await?;
        assert_eq!(after, before, "a candidate pick started a CLI");
        assert_eq!(started_after, started_before, "a candidate pick started an invocation");
        // The pick stands: it is the newest version, on the card's branch, its comment resolved.
        let AssetMadeBy::Try { try_id } = &hero.made_by else {
            return Err("no try".into());
        };
        let taken = store.db().get_asset_try(try_id).await?.and_then(|t| t.taken);
        let picked = (taken.as_ref())
            .and_then(|t| t.candidates.get(1))
            .ok_or("no candidate 2")?
            .hash
            .clone();
        let page: SessionAssetsResponse = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/assets"), Value::Null).await?,
        )?;
        let newest = (page.assets.iter())
            .filter(|a| a.relative_path == "art/hero.png")
            .max_by_key(|a| a.version)
            .ok_or("no hero")?;
        assert_eq!((newest.version, &newest.file.hash), (2, &picked));
        let cb = card_branch_name(&SessionId::new(&sid), &card_a.code).ok_or("no card branch")?;
        let on_branch = hash_of(&git_out(&ws, &["show", &format!("{cb}:art/hero.png")])?);
        assert_eq!(on_branch, picked);
        let comments: Vec<ReviewComment> = serde_json::from_value(
            send(&d, Method::GET, &format!("/api/sessions/{sid}/cards/{}/comments", card_a.id), Value::Null)
                .await?,
        )?;
        let states: Vec<_> = comments.iter().map(|c| (c.body.as_str(), c.state)).collect();
        assert_eq!(states, [("Picked candidate 2", ReviewCommentState::Resolved)]);
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}
