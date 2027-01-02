#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Review advisers in a card-gating step (ADVICE-02), on the Standard team's earlier shape with a
//! separate Review step (`tests/fixtures/flows/standard-team-v8.json`): two advisers run once per
//! card before its gate opens. A rejection by an adviser whose `stops_yolo` switch is on stops YOLO (sent back
//! once with its finding, then held open and flagged); a rejection by one whose switch is off
//! lets YOLO approve on the card's own checks; `GET /api/sessions/{id}/cards/{card_id}/advice`
//! reports both advisers apart from QA; and a person can approve whatever the advisers said.

mod support;

use std::{
    num::NonZeroU32,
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
    BoardColumn, CardMoveReason, CliProviderDetector, EventFilter, EventPayload, EventStore,
    FlowConfigFile, FlowEngineBackend as _, GateDecision, HarnessDetection, HarnessId, LoginState,
    NodeId, Session, SessionCard, SessionEvent, StepId,
    session_runtime::{CardAdvice, OpenGate},
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);
const STEP_ID: &str = "turn_3b_advisers";
const HARD_FINDING: &str = "Hard adviser found a blocking issue.";
const HARD_OK: &str = "Hard adviser found no issues.";
const SOFT_FINDING: &str = "Soft adviser suggests a minor polish.";
const SOFT_OK: &str = "Soft adviser looks good.";

struct FakeTeam(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [("ClaudeCode", "claude"), ("Codex", "codex")]
            .into_iter()
            .map(|(id, binary)| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.0.join(binary)),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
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
    let (status, body) = send_raw(d, m, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
}

fn git(dir: &Path, args: &[&str]) -> TestResult<()> {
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
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(())
}

fn card<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
    s.cards
        .iter()
        .find(|c| c.code == code)
        .ok_or_else(|| format!("no card {code}").into())
}

fn gate_of<'a>(gates: &'a [OpenGate], c: &SessionCard) -> Option<&'a OpenGate> {
    gates.iter().find(|g| g.card_id.as_ref() == Some(&c.id))
}

async fn wait_until(
    d: &RunningDaemon,
    ws: &Path,
    sid: &str,
    done: impl Fn(&Session, &[OpenGate]) -> bool,
) -> TestResult<(Session, Vec<OpenGate>)> {
    let start = Instant::now();
    loop {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(d, Method::GET, &uri, Value::Null).await?)?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
            return Err("the workspace's store is not open".into());
        };
        let open: Vec<OpenGate> = store
            .db()
            .list_gates(Some(&s.id))
            .await?
            .into_iter()
            .filter_map(|(g, is_open)| is_open.then_some(g))
            .collect();
        if done(&s, &open) {
            return Ok((s, open));
        }
        assert!(start.elapsed() < WAIT, "never reached: {:?}", s.cards);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn advisers_enforce_stops_yolo_serve_advice_route_and_allow_human_approval() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
    let wrapper = format!(
        "#!/bin/sh\ninput=$(cat)\nfull=\"$* $input\"\nextra=\"\"\n\
         case \"$full\" in\n\
           *'HARD_ADVISER'*)\n\
             case \"$full\" in\n\
               *'HARD_REJECT'*) extra=$(printf '\\nADVISER_VERDICT:rejected|{HARD_FINDING}') ;;\n\
               *) extra=$(printf '\\nADVISER_VERDICT:approved|{HARD_OK}') ;;\n\
             esac ;;\n\
           *'SOFT_ADVISER'*)\n\
             case \"$full\" in\n\
               *'SOFT_REJECT'*) extra=$(printf '\\nADVISER_VERDICT:rejected|{SOFT_FINDING}') ;;\n\
               *) extra=$(printf '\\nADVISER_VERDICT:approved|{SOFT_OK}') ;;\n\
             esac ;;\n\
         esac\n\
         if [ -n \"$extra\" ]; then\n\
           printf '%s%s' \"$input\" \"$extra\" | exec node '{}' \"$@\" \"$extra\"\n\
         else\n\
           printf '%s' \"$input\" | exec node '{}' \"$@\"\n\
         fi\n",
        fake.display(),
        fake.display()
    );
    for binary in ["claude", "codex"] {
        let p = bin.join(binary);
        std::fs::write(&p, &wrapper)?;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
    }
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Notes\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-q", "-m", "init"])?;

    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        flow_daemon::start_daemon_with_detector(support::accepted(config), Arc::new(FakeTeam(bin)))
            .await?;

    let outcome = async {
        let tpl = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/flows/standard-team-v8.json");
        let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(tpl)?)?;
        flow["flow_id"] = json!("flw_advisers");
        flow["is_template"] = json!(false);
        if let Some(build) = flow["turns"][2].as_object_mut() {
            build.remove("gate");
        }
        if let Some(review) = flow["turns"][3].as_object_mut() {
            review.insert("output_kind".to_owned(), json!("Any"));
            review.remove("step_mode");
            review.remove("gate");
        }
        for (i, turn) in (flow["turns"].as_array_mut().into_iter().flatten())
            .enumerate()
            .skip(3)
        {
            turn["order_index"] = json!(i + 2);
        }
        let gated = json!({
            "id": STEP_ID, "order_index": 4, "title": "3b Advisers",
            "description": "Two advisers check each card before its gate",
            "output_name": "card_advice", "output_kind": "Verdict",
            "step_mode": "per_card_loop", "gate": {"kind": "approve_card"}
        });
        let hard = json!({
            "node_id": "adviser-hard", "label": "Hard adviser", "agent_id": "agt_starter_reviewer",
            "output_kind": "Verdict",
            "overrides": {"main_prompt": "HARD_ADVISER Check the card."},
            "turn_id": STEP_ID, "round_id": null, "parent_loop_id": null, "gate_role": null,
            "output_globs": [], "position": {"x": 1540, "y": 460}
        });
        let soft = json!({
            "node_id": "adviser-soft", "label": "Soft adviser", "agent_id": "agt_starter_qa",
            "output_kind": "Verdict", "stops_yolo": false,
            "overrides": {"main_prompt": "SOFT_ADVISER Check the card."},
            "turn_id": STEP_ID, "round_id": null, "parent_loop_id": null, "gate_role": null,
            "output_globs": [], "position": {"x": 1540, "y": 580}
        });
        if let Some(turns) = flow["turns"].as_array_mut() {
            turns.insert(3, gated);
        }
        if let Some(agents) = flow["agents"].as_array_mut() {
            agents.push(hard);
            agents.push(soft);
        }
        let cfg: FlowConfigFile = serde_json::from_value(flow)?;
        let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&cfg)?;
        send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;

        let project = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "Notes", "description": "", "root_path": ws}),
        )
        .await?;
        let sid = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": project["id"], "flow_id": "flw_advisers", "title": "Advisers",
                "brief": "A notes app.", "yolo_enabled": true,
                "yolo": {"auto_resolve_gates": ["approve_card"]},
                "turns": [], "cards_by": "user", "delivery_policy": "AfterEachCard"
            }),
        )
        .await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();

        for (code, criteria, deps) in [
            ("H", "It works. HARD_REJECT", vec![]),
            ("S", "It works. SOFT_REJECT", vec![]),
            ("W", "Waits for H.", vec!["H"]),
        ] {
            send(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/cards"),
                json!({
                    "code": code, "title": format!("Card {code}"),
                    "brief": "Written by the person.", "acceptance_criteria": criteria,
                    "column": "Backlog", "tags": ["backend"], "depends_on_codes": deps
                }),
            )
            .await?;
        }
        let (s, gates) = wait_until(&d, &ws, &sid, |s, g| {
            card(s, "S").is_ok_and(|c| c.column == BoardColumn::Done)
                && card(s, "H").is_ok_and(|c| {
                    c.qa_not_passed_flag == Some(true)
                        && c.sent_back_count == 1
                        && gate_of(g, c).is_some()
                })
        })
        .await?;

        // Soft rejection did not stop YOLO; hard rejection sent back once then held + flagged.
        let s_card = card(&s, "S")?;
        assert_eq!(
            (
                s_card.column,
                s_card.auto_approved,
                s_card.sent_back_count,
                s_card.qa_passed
            ),
            (BoardColumn::Done, Some(true), 0, Some(true))
        );
        let h_card = card(&s, "H")?;
        assert_eq!(
            (
                h_card.column,
                h_card.auto_approved,
                h_card.qa_not_passed_flag,
                h_card.sent_back_count,
                h_card.qa_passed
            ),
            (BoardColumn::HumanReview, None, Some(true), 1, Some(true))
        );
        let w_card = card(&s, "W")?;

        // The one send-back of H carried the stopping adviser's finding.
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
            return Err("workspace store not open".into());
        };
        let events = store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(s.id.clone()),
                    run_id: None,
                },
                0,
                u32::MAX,
            )
            .await?;
        let sent_notes: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let EventPayload::Session(SessionEvent::CardMoved {
                    card_id,
                    reason: Some(CardMoveReason::SentBack),
                    comment,
                    ..
                }) = &e.payload
                    && card_id == &h_card.id
                {
                    Some(comment.as_deref())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(sent_notes, vec![Some(HARD_FINDING)]);

        // Advice route lists both advisers for H and S, empty for W, 404 for unknown session/card.
        let advice_of = |cid: &str| {
            let uri = format!("/api/sessions/{sid}/cards/{cid}/advice");
            let d = &d;
            async move {
                let raw = send(d, Method::GET, &uri, Value::Null).await?;
                Ok::<Vec<CardAdvice>, Box<dyn std::error::Error>>(serde_json::from_value(raw)?)
            }
        };
        let two = NonZeroU32::MIN.saturating_add(1);
        assert_eq!(
            advice_of(h_card.id.as_str()).await?,
            vec![
                CardAdvice {
                    step_id: StepId::from(STEP_ID),
                    node_id: NodeId::from("adviser-hard"),
                    agent_label: "Hard adviser".to_owned(),
                    approved: false,
                    finding: Some(HARD_FINDING.to_owned()),
                    stops_yolo: true,
                    attempt: two,
                },
                CardAdvice {
                    step_id: StepId::from(STEP_ID),
                    node_id: NodeId::from("adviser-soft"),
                    agent_label: "Soft adviser".to_owned(),
                    approved: true,
                    finding: Some(SOFT_OK.to_owned()),
                    stops_yolo: false,
                    attempt: two,
                },
            ]
        );
        assert_eq!(
            advice_of(s_card.id.as_str()).await?,
            vec![
                CardAdvice {
                    step_id: StepId::from(STEP_ID),
                    node_id: NodeId::from("adviser-hard"),
                    agent_label: "Hard adviser".to_owned(),
                    approved: true,
                    finding: Some(HARD_OK.to_owned()),
                    stops_yolo: true,
                    attempt: NonZeroU32::MIN,
                },
                CardAdvice {
                    step_id: StepId::from(STEP_ID),
                    node_id: NodeId::from("adviser-soft"),
                    agent_label: "Soft adviser".to_owned(),
                    approved: false,
                    finding: Some(SOFT_FINDING.to_owned()),
                    stops_yolo: false,
                    attempt: NonZeroU32::MIN,
                },
            ]
        );
        assert!(advice_of(w_card.id.as_str()).await?.is_empty());
        let (st, _) = send_raw(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/cards/crd_none/advice"),
            Value::Null,
        )
        .await?;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = send_raw(
            &d,
            Method::GET,
            &format!("/api/sessions/ses_none/cards/{}/advice", h_card.id),
            Value::Null,
        )
        .await?;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // A person approves H despite the hard adviser's rejection.
        let gate = gate_of(&gates, h_card).ok_or("missing H gate")?;
        send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id),
            json!({"expected_version": gate.version, "decision": GateDecision::Approve}),
        )
        .await?;
        let (s, _) = wait_until(&d, &ws, &sid, |s, _| {
            card(s, "H").is_ok_and(|c| c.column == BoardColumn::Done)
        })
        .await?;
        assert_eq!(card(&s, "H")?.column, BoardColumn::Done);
        Ok(())
    }
    .await;

    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn code_adviser_stops_yolo_and_unreadable_last_adviser_or_failed_read_spends_no_repair()
-> TestResult {
    const CODE_REJ: &str = "Code check found a blocking issue.";
    const CODE_OK: &str = "Code check passed.";
    const LAST_OK: &str = "Last adviser looks good.";
    const UNREADABLE: &str = "The verdict could not be read. Answer with the verdict word first, e.g. `Approved` or `Rejected: <reason>`.";

    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-standard-team.mjs"),
    )?;
    let wrapper = format!(
        "#!/bin/sh\ninput=$(cat)\nfull=\"$* $input\"\nextra=\"\"\n\
         case \"$full\" in *'LAST_ADVISER'*)\n\
           case \"$full\" in *'LAST_UNREADABLE'*) extra=$(printf '\\nADVISER_VERDICT:Unclear|Needs a closer look.') ;;\n\
           *) extra=$(printf '\\nADVISER_VERDICT:approved|{LAST_OK}') ;; esac ;; esac\n\
         if [ -n \"$extra\" ]; then printf '%s%s' \"$input\" \"$extra\" | exec node '{}' \"$@\" \"$extra\"\n\
         else printf '%s' \"$input\" | exec node '{}' \"$@\"; fi\n",
        fake.display(),
        fake.display()
    );
    for b in ["claude", "codex"] {
        std::fs::write(bin.join(b), &wrapper)?;
        std::fs::set_permissions(bin.join(b), std::fs::Permissions::from_mode(0o755))?;
    }
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "init"])?;
    let cfg = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        flow_daemon::start_daemon_with_detector(support::accepted(cfg), Arc::new(FakeTeam(bin)))
            .await?;

    let outcome = async {
        let tpl = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/flows/standard-team-v8.json");
        let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(tpl)?)?;
        flow["flow_id"] = json!("flw_code_adv");
        flow["is_template"] = json!(false);
        for a in flow["agents"].as_array_mut().into_iter().flatten() {
            if a["node_id"] == "agent-review-gate" {
                a["label"] = json!("Last adviser");
                a["stops_yolo"] = json!(false);
                a["output_globs"] = json!([]);
                a["overrides"] = json!({"main_prompt": "LAST_ADVISER Check the card."});
            }
        }
        let script = format!(
            "cat >/dev/null\nif grep -q 'CODE_REJECT' shared.txt 2>/dev/null; then\n  \
             printf '{{\"verdict\":\"rejected\",\"finding\":\"{CODE_REJ}\"}}\\n'\nelse\n  \
             printf '{{\"verdict\":\"approved\",\"finding\":\"{CODE_OK}\"}}\\n'\nfi\n"
        );
        flow["code_nodes"] = json!([{"node_id": "adviser-1-code", "label": "Code check",
            "language": "Shell", "script": script, "output_kind": "Verdict",
            "turn_id": "turn_4_assets", "position": {"x": 300, "y": 640}}]);
        if let Some(conns) = flow["connections"].as_array_mut() {
            conns.retain(|c| c["id"] != "edge-sf-impl-to-review");
            conns.push(
                json!({"id": "edge-code-to-last", "from_node": "adviser-1-code",
                "from_port": "text", "to_node": "agent-review-gate", "to_port": "feedback",
                "kind": "Forward", "interaction": "OutputHandoff"}),
            );
        }
        let graph = flow_engine::TurnRoundFlowEngine
            .compile_config_to_graph(&serde_json::from_value::<FlowConfigFile>(flow)?)?;
        send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
        let pid = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "N", "description": "", "root_path": ws}),
        )
        .await?["id"]
            .clone();
        let sid = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({"project_id": pid,
            "flow_id": "flw_code_adv", "title": "Code", "brief": "Notes.", "yolo_enabled": false,
            "turns": [], "cards_by": "user", "delivery_policy": "AfterEachCard"}),
        )
        .await?["id"]
            .as_str()
            .ok_or("no sid")?
            .to_owned();
        for (k, crit) in [
            ("U", "It works. LAST_UNREADABLE"),
            ("C", "Write shared.txt with: CODE_REJECT."),
        ] {
            send(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/cards"),
                json!({"code": k,
                "title": k, "brief": "B.", "acceptance_criteria": crit, "column": "Backlog",
                "tags": ["backend"], "depends_on_codes": []}),
            )
            .await?;
        }

        let (s, _) = wait_until(&d, &ws, &sid, |s, g| {
            ["U", "C"]
                .iter()
                .all(|k| card(s, k).is_ok_and(|c| gate_of(g, c).is_some()))
        })
        .await?;
        let u_id = card(&s, "U")?.id.clone();
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
            return Err("store closed".into());
        };
        let rev_tid = &s
            .turns
            .iter()
            .find(|t| t.title == "4 Review")
            .ok_or("no turn")?
            .id;
        let cps = store.db().list_checkpoints(&s.id).await?;
        let u_cps: Vec<_> = cps
            .iter()
            .filter(|c| &c.turn_id == rev_tid && c.card_id.as_ref() == Some(&u_id))
            .collect();
        assert_eq!(
            (
                u_cps.len(),
                u_cps[0].output_validation.len(),
                u_cps[0].output_validation[0].passed
            ),
            (1, 1, true)
        );

        let rows = |list: &[CardAdvice]| -> Vec<(String, bool, bool, Option<String>, u32)> {
            list.iter()
                .map(|a| {
                    (
                        a.node_id.0.clone(),
                        a.approved,
                        a.stops_yolo,
                        a.finding.clone(),
                        a.attempt.get(),
                    )
                })
                .collect()
        };
        let u_adv: Vec<CardAdvice> = serde_json::from_value(
            send(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}/cards/{u_id}/advice"),
                Value::Null,
            )
            .await?,
        )?;
        assert_eq!(
            rows(&u_adv),
            vec![
                (
                    "agent-review-gate".into(),
                    false,
                    false,
                    Some(UNREADABLE.into()),
                    1
                ),
                ("adviser-1-code".into(), true, true, Some(CODE_OK.into()), 1),
            ]
        );

        let pool = store.db().pool();
        // Each node has a row per iteration (0 is the pending one, `{}`). The rows are put back
        // by iteration: put back by node, the latest row holds `{}` for a moment, and the YOLO
        // pass the first PATCH woke can read that as an adviser with no verdict (a rejection).
        let saved: Vec<(String, String, i64, String)> =
            sqlx::query_as("SELECT run_id, node_id, iteration, outputs_json FROM node_runs")
                .fetch_all(pool)
                .await?;
        sqlx::query("UPDATE node_runs SET outputs_json = '{bad'")
            .execute(pool)
            .await?;
        let yolo_on = json!({"yolo": {"auto_resolve_gates": ["approve_card"]}});
        send(
            &d,
            Method::PATCH,
            &format!("/api/sessions/{sid}/yolo"),
            yolo_on.clone(),
        )
        .await?;
        let held: Session = serde_json::from_value(
            send(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
            )
            .await?,
        )?;
        assert!(["U", "C"].iter().all(|k| {
            card(&held, k)
                .is_ok_and(|c| c.sent_back_count == 0 && c.column == BoardColumn::HumanReview)
        }));
        for (rid, nid, iteration, out) in saved {
            sqlx::query(
                "UPDATE node_runs SET outputs_json = ?1
                 WHERE run_id = ?2 AND node_id = ?3 AND iteration = ?4",
            )
            .bind(out)
            .bind(rid)
            .bind(nid)
            .bind(iteration)
            .execute(pool)
            .await?;
        }
        send(
            &d,
            Method::PATCH,
            &format!("/api/sessions/{sid}/yolo"),
            yolo_on,
        )
        .await?;

        let (s, _) = wait_until(&d, &ws, &sid, |s, g| {
            card(s, "U").is_ok_and(|c| c.column == BoardColumn::Done)
                && card(s, "C").is_ok_and(|c| {
                    c.qa_not_passed_flag == Some(true)
                        && c.sent_back_count == 1
                        && gate_of(g, c).is_some()
                })
        })
        .await?;
        let (u_card, c_card) = (card(&s, "U")?, card(&s, "C")?);
        assert_eq!(
            (
                u_card.auto_approved,
                u_card.sent_back_count,
                c_card.auto_approved
            ),
            (Some(true), 0, None)
        );
        let events = store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(s.id.clone()),
                    run_id: None,
                },
                0,
                u32::MAX,
            )
            .await?;
        let sent: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let EventPayload::Session(SessionEvent::CardMoved {
                    card_id,
                    reason: Some(CardMoveReason::SentBack),
                    comment,
                    ..
                }) = &e.payload
                    && card_id == &c_card.id
                {
                    Some(comment.as_deref())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(sent, vec![Some(CODE_REJ)]);
        let c_adv: Vec<CardAdvice> = serde_json::from_value(
            send(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}/cards/{}/advice", c_card.id),
                Value::Null,
            )
            .await?,
        )?;
        assert_eq!(
            rows(&c_adv),
            vec![
                (
                    "agent-review-gate".into(),
                    true,
                    false,
                    Some(LAST_OK.into()),
                    2
                ),
                (
                    "adviser-1-code".into(),
                    false,
                    true,
                    Some(CODE_REJ.into()),
                    2
                ),
            ]
        );
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}
