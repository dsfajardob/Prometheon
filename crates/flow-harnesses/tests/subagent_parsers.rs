#![forbid(unsafe_code)]

//! The sub-agent readers of the harness classes, tested on the real output each CLI printed
//! (`tests/fixtures/subagents/`, see its README). One module per CLI. No test starts a CLI.

mod claude {
    use flow_contracts::{
        CliHarnessBackend, HarnessDefinitionFile, HarnessId, HarnessRegistry, HarnessStreamEvent,
        QuotaStatus, StreamSource, SubAgentEnd, SubAgentStart, SubAgentStreamEvent,
        SubAgentTokenAccounting, SubRunMode, TokenUsage, ToolPermissions, UsageScope,
    };
    use flow_harnesses::{
        ClaudeCodeHarness, DefaultHarnessRegistry, preview_invocation, runner::StreamSummary,
    };

    const FIRST: &str = include_str!("../../../tests/fixtures/subagents/claude-first.stdout.jsonl");
    const RESUMED: &str =
        include_str!("../../../tests/fixtures/subagents/claude-resumed.stdout.jsonl");
    const NOTES: &str = "toolu_01XRLjzyctZPQ6gERnGCriAD";
    const COUNT: &str = "toolu_01QjJKB1bnARuzLZGT2ohzej";
    const SLEEP: &str = "toolu_014zW36aJWhzxW5C6oyNVVL7";

    /// Line `n` (1-based) of a recording.
    fn line(stream: &str, n: usize) -> &str {
        stream.lines().nth(n - 1).unwrap_or_default()
    }

    fn sub_events(line: &str) -> Vec<SubAgentStreamEvent> {
        ClaudeCodeHarness.parse_sub_agent_line(line, StreamSource::Stdout)
    }

    fn run_events(line: &str) -> Vec<HarnessStreamEvent> {
        ClaudeCodeHarness.parse_stream_line(line, StreamSource::Stdout)
    }

    /// (fresh input with cache writes, output, cache writes, cache reads) of `Usage` events.
    fn tokens<'a>(events: impl IntoIterator<Item = &'a HarnessStreamEvent>) -> [u64; 4] {
        events.into_iter().fold([0; 4], |mut sum, event| {
            if let HarnessStreamEvent::Usage {
                usage,
                cache_write_tokens,
                cached_input_tokens,
                ..
            } = event
            {
                sum[0] += usage.input_tokens;
                sum[1] += usage.output_tokens;
                sum[2] += cache_write_tokens.unwrap_or(0);
                sum[3] += cached_input_tokens.unwrap_or(0);
            }
            sum
        })
    }

    /// The activity the reader gives one sub-agent over the whole recording.
    fn activity_of(cli_ref: &str) -> Vec<HarnessStreamEvent> {
        FIRST
            .lines()
            .flat_map(sub_events)
            .filter_map(|ev| match ev {
                SubAgentStreamEvent::Activity { cli_ref: r, event } if r == cli_ref => Some(event),
                SubAgentStreamEvent::Started(_)
                | SubAgentStreamEvent::Activity { .. }
                | SubAgentStreamEvent::Ended(_) => None,
            })
            .collect()
    }

    fn describe(n: usize, event: &SubAgentStreamEvent) -> String {
        let who = |r: &str| match r {
            NOTES => "notes".to_owned(),
            COUNT => "count".to_owned(),
            other => other.to_owned(),
        };
        match event {
            SubAgentStreamEvent::Started(s) => format!(
                "{n} {} started {:?} {:?} {:?}",
                who(&s.cli_ref),
                s.kind,
                s.mode,
                s.task
            ),
            SubAgentStreamEvent::Ended(e) => format!(
                "{n} {} ended {:?} tokens {:?} {:?}",
                who(&e.cli_ref),
                e.ok,
                e.tokens,
                e.result
            ),
            SubAgentStreamEvent::Activity { cli_ref, event } => {
                #[expect(
                    clippy::wildcard_enum_match_arm,
                    reason = "test formatter prints other event variants via Debug"
                )]
                let what = match event {
                    HarnessStreamEvent::ToolCall { name, call_id, .. } => {
                        format!("call {name} {call_id:?}")
                    }
                    HarnessStreamEvent::ToolResult { ok, call_id, .. } => {
                        format!("result {ok} {call_id:?}")
                    }
                    HarnessStreamEvent::Text { text } => format!("text {text}"),
                    HarnessStreamEvent::Usage { scope, model, .. } => {
                        format!("usage {scope:?} {:?} {model:?}", tokens([event]))
                    }
                    other => format!("{other:?}"),
                };
                format!("{n} {} {what}", who(cli_ref))
            }
        }
    }

    #[test]
    fn the_first_run_gives_two_background_sub_agents_and_the_command_is_none() {
        let got: Vec<String> = FIRST
            .lines()
            .enumerate()
            .flat_map(|(i, l)| {
                sub_events(l)
                    .into_iter()
                    .map(move |ev| describe(i + 1, &ev))
            })
            .collect();
        let general = "Some(\"general-purpose\") Some(Background)";
        let want = [
            // The call itself starts each one; `task_started` then fills in its kind.
            "2 notes started None Some(Background) Some(\"Read first line of notes\")".to_owned(),
            format!("4 notes started {general} Some(\"Read first line of notes\")"),
            "6 count started None Some(Background) Some(\"Count files in folder\")".to_owned(),
            format!("8 count started {general} Some(\"Count files in folder\")"),
            "12 notes call Read Some(\"toolu_01N4F9inJGbD3FniMvhEKJPE\")".to_owned(),
            "14 notes result true Some(\"toolu_01N4F9inJGbD3FniMvhEKJPE\")".to_owned(),
            "15 count call Bash Some(\"toolu_01FzMfK4xt1jtZeJB5LgvuPe\")".to_owned(),
            "17 count result true Some(\"toolu_01FzMfK4xt1jtZeJB5LgvuPe\")".to_owned(),
            "18 notes text The first line of notes.txt is: \"first line of the notes\"".to_owned(),
            "20 notes ended Some(true) tokens None \
             Some(\"The first line of notes.txt is: \\\"first line of the notes\\\"\")"
                .to_owned(),
            "22 count text 3".to_owned(),
            "24 count ended Some(true) tokens None Some(\"3\")".to_owned(),
        ];
        assert_eq!(got, want);
        // The whole start, with the prompt the sub-agent was given.
        assert_eq!(
            sub_events(line(FIRST, 4)),
            [SubAgentStreamEvent::Started(SubAgentStart {
                cli_ref: NOTES.to_owned(),
                kind: Some("general-purpose".to_owned()),
                task: Some("Read first line of notes".to_owned()),
                prompt: Some("Read the file notes.txt and reply with its first line.".to_owned()),
                mode: Some(SubRunMode::Background),
                ..SubAgentStart::default()
            })]
        );
        // The ten-second command prints `task_started` and `task_notification` (26, 27).
        assert!(sub_events(line(FIRST, 26)).is_empty() && sub_events(line(FIRST, 27)).is_empty());
        assert!(line(FIRST, 26).contains(SLEEP) && line(FIRST, 27).contains(SLEEP));
        assert!(RESUMED.lines().flat_map(sub_events).next().is_none());
    }

    #[test]
    fn lines_the_recording_does_not_hold_are_ignored_or_start_the_sub_agent() {
        let started = line(FIRST, 4);
        let ended = line(FIRST, 20);
        let cut = ended.get(..ended.len() / 2).unwrap_or_default();
        assert!(sub_events(cut).is_empty());
        let _ = run_events(cut);
        for odd in [
            started.replacen("\"task_started\"", "\"task_paused\"", 1),
            started.replacen(&format!("\"{NOTES}\""), "7", 1),
            ended.replacen("\"usage\":{", "\"usage\":7,\"was\":{", 1),
        ] {
            assert!(sub_events(&odd).is_empty(), "{odd}");
        }
        // A field of another type is left out, the rest is read.
        let mode = started.replacen("\"is_backgrounded\":true", "\"is_backgrounded\":\"yes\"", 1);
        assert!(
            matches!(&sub_events(&mode)[..], [SubAgentStreamEvent::Started(s)] if s.mode.is_none())
        );
        // A status other than `completed` is a failure; a parent id never started is reported
        // as it stands (the fold starts it).
        let failed = ended.replacen("\"status\":\"completed\"", "\"status\":\"failed\"", 1);
        assert!(matches!(
            &sub_events(&failed)[..],
            [SubAgentStreamEvent::Ended(SubAgentEnd {
                ok: Some(false),
                ..
            })]
        ));
        let stray = sub_events(&line(FIRST, 22).replacen(COUNT, "toolu_never_started", 1));
        assert_eq!(stray.len(), 1);
        assert!(stray.iter().all(|ev| matches!(
            ev,
            SubAgentStreamEvent::Activity { cli_ref, .. } if cli_ref == "toolu_never_started"
        )));
    }

    #[test]
    fn a_sub_agents_lines_are_not_the_runs_own_and_its_total_counts_every_token_once() {
        let mut summary = StreamSummary::default();
        let mut calls = Vec::new();
        for (i, l) in FIRST.lines().enumerate() {
            let events = run_events(l);
            // A sub-agent's line gives the run nothing, not even its session id.
            if l.contains("\"parent_tool_use_id\":\"toolu_") {
                assert!(events.is_empty(), "line {}: {events:?}", i + 1);
            }
            calls.extend(events.iter().filter_map(|e| {
                if let HarnessStreamEvent::ToolCall { name, .. } = e {
                    Some(name.clone())
                } else {
                    None
                }
            }));
            summary.fold_events(StreamSource::Stdout, events);
        }
        assert_eq!(calls, ["Agent", "Agent", "Bash"]);
        // Line 30: `usage` holds the run's own messages (2 or 6 or 10, and 29), `modelUsage` and
        // `model_usage_since_last_result` those and the sub-agents' messages (12, 15, 18, 22).
        let result: serde_json::Value = serde_json::from_str(line(FIRST, 30)).unwrap_or_default();
        let n = |key: &str| result["usage"][key].as_u64().unwrap_or(0);
        let (write, read) = (
            n("cache_creation_input_tokens"),
            n("cache_read_input_tokens"),
        );
        let own = [n("input_tokens") + write, n("output_tokens"), write, read];
        let msgs = tokens(&[run_events(line(FIRST, 2)), run_events(line(FIRST, 29))].concat());
        assert_eq!([msgs[0], msgs[2], msgs[3]], [own[0], own[2], own[3]]);
        // The sub-agents' share is the total less the run's own (output: the lines show 56).
        let total = run_events(line(FIRST, 30));
        let all = tokens(&total);
        let subs: Vec<u64> = all.iter().zip(own).map(|(a, o)| a - o).collect();
        assert_eq!(subs, [8 + 11044, 237, 11044, 21277]);
        assert!(total.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 17917,
                output_tokens: 541,
            },
            scope: UsageScope::Total,
            model: Some("claude-sonnet-5-5".to_owned()),
            cache_write_tokens: Some(17905),
            cached_input_tokens: Some(61865),
            reasoning_tokens: Some(0),
            cost_usd: Some(0.0666745),
            not_reported: None,
        }));
        assert_eq!(
            summary.token_usage,
            TokenUsage {
                input_tokens: 17917,
                output_tokens: 541,
            }
        );
        // A sub-agent's activity carries no tokens: they stand once, inside the total.
        assert_eq!(tokens(&activity_of(NOTES)), [0; 4]);
        assert_eq!(tokens(&activity_of(COUNT)), [0; 4]);
        assert!(FIRST.contains("\"max_depth\":1,\"spawned_by_subagents\":0"));
    }

    #[test]
    fn a_resumed_run_counts_its_own_tokens_and_cost_not_the_sessions() {
        let total = run_events(line(RESUMED, 4));
        assert!(total.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 28,
                output_tokens: 3,
            },
            scope: UsageScope::Total,
            model: Some("claude-sonnet-5-5".to_owned()),
            cache_write_tokens: Some(24),
            cached_input_tokens: Some(24822),
            reasoning_tokens: Some(0),
            cost_usd: Some(0.0026162000000000004),
            not_reported: None,
        }));
        // `modelUsage` and `total_cost_usd` there are the session's: both runs.
        assert!(line(RESUMED, 4).contains("\"total_cost_usd\":0.0692907"));
    }

    /// LIVE backlog: one message of the run printed once per content block repeats its usage on
    /// every line (message `…3aNB3X`, lines 2, 6, 10), and a stateless line reader adds it each
    /// time. Only the run's live sum is high: the `result` total replaces it. A sub-agent's lines
    /// pass on no usage at all.
    #[test]
    fn a_message_printed_per_content_block_is_counted_once_per_line_until_the_total() {
        let lines: Vec<_> = [2, 6, 10]
            .iter()
            .flat_map(|&n| run_events(line(FIRST, n)))
            .collect();
        let one = tokens(&run_events(line(FIRST, 2)));
        assert_eq!(one, [4668, 16, 4666, 17961]);
        assert_eq!(tokens(&lines), one.map(|n| n * 3));
    }

    /// Claude prints `rate_limit_event` whenever its plan's limits change. Line 11 is a healthy
    /// one (`status: allowed`, though its `overageStatus` reads `rejected`), printed after both
    /// sub-agents started (lines 4, 8) and before their work (12 to 24): no limit hit, no quota
    /// change (only its plan window, FTR-METER), and the sub-agent events around it are the
    /// same as without it.
    #[test]
    fn a_healthy_rate_limit_event_gives_no_limit_hit() {
        let healthy = line(FIRST, 11);
        assert!(healthy.contains("\"type\":\"rate_limit_event\""));
        assert!(healthy.contains("\"status\":\"allowed\"") && healthy.contains("\"rejected\""));
        let events = run_events(healthy);
        assert!(
            (events.iter()).all(|e| matches!(e, HarnessStreamEvent::PlanWindow { .. })),
            "{events:?}"
        );
        assert_eq!(events.len(), 1);
        assert!(sub_events(healthy).is_empty());
        let sub_agents_of = |lines: &[(usize, &str)]| -> Vec<String> {
            (lines.iter())
                .flat_map(|&(n, l)| sub_events(l).into_iter().map(move |ev| describe(n, &ev)))
                .collect()
        };
        let all: Vec<(usize, &str)> = FIRST.lines().enumerate().map(|(i, l)| (i + 1, l)).collect();
        let without: Vec<(usize, &str)> = all.iter().copied().filter(|&(n, _)| n != 11).collect();
        let events = sub_agents_of(&all);
        assert_eq!(events, sub_agents_of(&without));
        let before = sub_agents_of(&all[..10]);
        assert_eq!(before.len(), 4);
        assert!(before.iter().all(|e| e.contains(" started ")));
        assert_eq!(events.len(), 12);
        // The run as a whole stays healthy: the line names no limit to its summary.
        let mut summary = StreamSummary::default();
        for (_, l) in &all {
            summary.fold_events(StreamSource::Stdout, run_events(l));
        }
        assert_eq!(summary.quota_status, QuotaStatus::Healthy);
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "test helper for 4-bool ToolPermissions wire struct"
    )]
    fn perms(read: bool, edit: bool, shell: bool, web: bool) -> ToolPermissions {
        ToolPermissions {
            read,
            edit,
            shell,
            web,
            library_item_ids: Vec::new(),
        }
    }

    /// The `--tools` value of a run with these permissions and this switch.
    fn tools_arg(permissions: ToolPermissions, setting: Option<bool>) -> String {
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.permissions = permissions;
        inv.sub_agents = setting;
        let args = ClaudeCodeHarness.build_invocation(&inv).args;
        let at = args.iter().position(|a| a == "--tools");
        at.and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn the_sub_agent_tool_is_listed_beside_any_other_tool_unless_the_agent_turns_it_off() {
        let full = "Read,Glob,Grep,Edit,Write,Bash,WebFetch,WebSearch";
        for (permissions, listed) in [
            (perms(false, false, false, false), ""),
            (perms(true, false, false, false), "Read,Glob,Grep"),
            (
                perms(true, false, false, true),
                "Read,Glob,Grep,WebFetch,WebSearch",
            ),
            (perms(true, true, true, true), full),
        ] {
            let with = if listed.is_empty() {
                String::new()
            } else {
                format!("{listed},Task")
            };
            for setting in [None, Some(true)] {
                assert_eq!(tools_arg(permissions.clone(), setting), with, "{setting:?}");
            }
            assert_eq!(tools_arg(permissions, Some(false)), listed);
        }
        // A read-only folder the rules cannot hold takes the edit tools away, and with them the
        // last tool the sub-agent could use.
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.permissions = perms(false, true, false, false);
        inv.read_only_dirs = Some(vec![std::path::PathBuf::from("/a*b")]);
        assert!(ClaudeCodeHarness.tool_names(&inv).is_empty());
        assert!(ClaudeCodeHarness.reports_sub_agents());
        assert!(ClaudeCodeHarness.harness_capabilities().sub_agents);
    }

    /// The deny rules of a run that are not its read-only folders' rules.
    fn deny_rules(permissions: ToolPermissions, setting: Option<bool>) -> Vec<String> {
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.permissions = permissions;
        inv.sub_agents = setting;
        let args = ClaudeCodeHarness.build_invocation(&inv).args;
        args.into_iter()
            .filter(|a| a.starts_with("--disallowedTools=") && !a.contains('('))
            .collect()
    }

    /// The orchestrator's ruling (D1): a typed sub-agent declares its own tools, so a run that
    /// can start one denies by name every tool family it does not list.
    #[test]
    fn a_run_that_can_start_a_sub_agent_denies_every_tool_family_it_does_not_list() {
        let deny = |tools: &[&str]| -> Vec<String> {
            tools
                .iter()
                .map(|t| format!("--disallowedTools={t}"))
                .collect()
        };
        let web = ["WebFetch", "WebSearch"];
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.permissions = perms(true, false, false, false);
        let want = [
            "--print",
            "--output-format",
            "stream-json",
            "--verbose",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--permission-mode",
            "bypassPermissions",
            "--tools",
            "Read,Glob,Grep,Task",
            "--disallowedTools=Bash",
            "--disallowedTools=Monitor",
            "--disallowedTools=Edit",
            "--disallowedTools=Write",
            "--disallowedTools=NotebookEdit",
            "--disallowedTools=WebFetch",
            "--disallowedTools=WebSearch",
        ];
        assert_eq!(ClaudeCodeHarness.build_invocation(&inv).args, want);
        assert_eq!(
            deny_rules(perms(false, true, true, false), None),
            deny(&web)
        );
        assert_eq!(deny_rules(perms(true, true, true, false), None), deny(&web));
        assert!(deny_rules(perms(true, true, true, true), None).is_empty());
        // Without `Task` nothing can start a sub-agent: no rule is added.
        assert!(deny_rules(perms(true, false, false, false), Some(false)).is_empty());
        assert!(deny_rules(perms(false, false, false, false), None).is_empty());
        // A read-only folder the rules cannot hold takes the edit tools away: they are denied.
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.permissions = perms(true, true, false, false);
        inv.read_only_dirs = Some(vec![std::path::PathBuf::from("/a*b")]);
        let args = ClaudeCodeHarness.build_invocation(&inv).args;
        assert!(
            args.iter().any(|a| a == "--disallowedTools=Edit"),
            "{args:?}"
        );
    }

    const LIMITS: &str =
        include_str!("../../../tests/fixtures/subagents/claude-limits.stdout.jsonl");

    /// The recording that the sub-agent tool rests on: a run with read and edit, no shell, and a
    /// read-only folder; its sub-agent was asked to run a command and to write in both folders.
    #[test]
    fn a_sub_agent_keeps_its_runs_tools_and_read_only_folders() {
        let init: serde_json::Value = serde_json::from_str(line(LIMITS, 1)).unwrap_or_default();
        let mut listed: Vec<&str> = (init["tools"].as_array().into_iter().flatten())
            .filter_map(serde_json::Value::as_str)
            .collect();
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.permissions = perms(true, true, false, false);
        let mut asked = ClaudeCodeHarness.tool_names(&inv);
        listed.sort_unstable();
        asked.sort_unstable();
        assert_eq!(listed, asked);
        assert!(asked.contains(&"Task") && !asked.contains(&"Bash"));
        // Lines 8 and 11: the write into the read-only folder is refused, the other one is not.
        let result_of = |n: usize| match &sub_events(line(LIMITS, n))[..] {
            [
                SubAgentStreamEvent::Activity {
                    event: HarnessStreamEvent::ToolResult { ok, call_id, .. },
                    ..
                },
            ] => Some((*ok, call_id.clone())),
            _ => None,
        };
        let protected = Some("toolu_01GFMuNDiQxXvFrG6hBsL2DQ".to_owned());
        let open = Some("toolu_01A9sfm2tb9uRmTuZPZ1WbBU".to_owned());
        assert_eq!(result_of(8), Some((false, protected)));
        assert_eq!(result_of(11), Some((true, open)));
        assert!(line(LIMITS, 7).contains("/protected/sub-wrote.txt"));
        assert!(line(LIMITS, 10).contains("/open/sub-wrote.txt"));
        // No line of the recording is a shell call, the run's own or the sub-agent's.
        let calls: Vec<String> = LIMITS
            .lines()
            .flat_map(|l| {
                let own = run_events(l);
                let sub = sub_events(l).into_iter().filter_map(|ev| match ev {
                    SubAgentStreamEvent::Activity { event, .. } => Some(event),
                    SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Ended(_) => None,
                });
                own.into_iter().chain(sub).collect::<Vec<_>>()
            })
            .filter_map(|e| {
                if let HarnessStreamEvent::ToolCall { name, .. } = e {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(calls, ["Agent", "Write", "Write"]);
    }

    /// The sub-agent's lines 7 and 10 print one message twice, each with a partial output
    /// count: summed they say 13,026 in and 10 out. The truth, 7,575 in and 609 out, is the
    /// run's total (line 16) less its own `usage`; it is the only place the sub-agent's tokens
    /// are stored. Its end (line 13, no `summary_is_report` key) keeps its report.
    #[test]
    fn a_sub_agents_tokens_are_stored_once_inside_the_runs_total() {
        let sub: Vec<SubAgentStreamEvent> = LIMITS.lines().flat_map(sub_events).collect();
        let usage = |ev: &SubAgentStreamEvent| {
            matches!(ev, SubAgentStreamEvent::Activity { event, .. }
                if matches!(event, HarnessStreamEvent::Usage { .. }))
        };
        assert!(!sub.iter().any(usage), "{sub:?}");
        let printed = [7, 10].map(|n| {
            let v: serde_json::Value = serde_json::from_str(line(LIMITS, n)).unwrap_or_default();
            let u = |key: &str| v["message"]["usage"][key].as_u64().unwrap_or(0);
            [
                u("input_tokens") + u("cache_creation_input_tokens"),
                u("output_tokens"),
            ]
        });
        assert_eq!(
            [printed[0][0] + printed[1][0], printed[0][1] + printed[1][1]],
            [13026, 10]
        );
        let result: serde_json::Value = serde_json::from_str(line(LIMITS, 16)).unwrap_or_default();
        let n = |key: &str| result["usage"][key].as_u64().unwrap_or(0);
        let own = [
            n("input_tokens") + n("cache_creation_input_tokens"),
            n("output_tokens"),
        ];
        let total = run_events(line(LIMITS, 16));
        let all = tokens(&total);
        assert_eq!([all[0] - own[0], all[1] - own[1]], [7575, 609]);
        // `thinkingTokens` (104) are inside the output count: read, not added.
        assert!(total.iter().any(|e| matches!(
            e,
            HarnessStreamEvent::Usage { usage, reasoning_tokens: Some(104), .. }
                if usage.output_tokens == 1243
        )));
        let ended = sub.iter().find_map(|ev| match ev {
            SubAgentStreamEvent::Ended(end) => Some(end),
            SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Activity { .. } => None,
        });
        assert!(
            ended.is_some_and(|e| e.tokens.is_none()
                && e.result
                    .as_deref()
                    .is_some_and(|r| r.contains("**Tools I have:**"))),
            "{ended:?}"
        );
        assert!(!line(LIMITS, 13).contains("summary_is_report"));
    }

    /// UIFIX-SUBAGENTS: the call and its result are witnesses of their own. A build that prints
    /// no `task_*` line still starts each sub-agent from its call (with its task, prompt and
    /// mode), keeps its work under it, and ends the one its starter waited for from the call's
    /// result; a background call's result (`async_launched`) ends nothing.
    #[test]
    fn the_call_and_its_result_start_and_end_a_sub_agent_without_task_lines() {
        let no_task_lines = |stream: &'static str| {
            stream
                .lines()
                .filter(|l| !l.starts_with("{\"type\":\"system\""))
                .flat_map(sub_events)
                .collect::<Vec<_>>()
        };
        // claude-limits: one sub-agent its starter waited for (call 2, result 14).
        let limits = no_task_lines(LIMITS);
        let agent = "toolu_01QnM2A2bHCyqwyUXdfwPC4Y";
        assert!(
            matches!(
                limits.first(),
                Some(SubAgentStreamEvent::Started(SubAgentStart { cli_ref, kind: Some(kind), task: Some(task), prompt: Some(_), mode: Some(SubRunMode::Sync), .. }))
                    if cli_ref == agent && kind == "general-purpose" && task == "Test tool limits"
            ),
            "{limits:?}"
        );
        let ends: Vec<&SubAgentEnd> = (limits.iter())
            .filter_map(|ev| match ev {
                SubAgentStreamEvent::Ended(end) => Some(end),
                SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Activity { .. } => None,
            })
            .collect();
        let [end] = ends.as_slice() else {
            panic!("one end expected: {limits:?}")
        };
        assert_eq!((end.cli_ref.as_str(), end.ok), (agent, Some(true)));
        assert_eq!(end.model.as_deref(), Some("claude-sonnet-5-5"));
        assert!(
            end.result
                .as_deref()
                .is_some_and(|r| r.starts_with("**Tools I have:**")),
            "{end:?}"
        );
        // Its work stays its own: two writes, the refused one failed.
        let calls = (limits.iter())
            .filter(|ev| matches!(ev, SubAgentStreamEvent::Activity { cli_ref, event: HarnessStreamEvent::ToolCall { .. } } if cli_ref == agent))
            .count();
        assert_eq!(calls, 2);
        // claude-first: two background sub-agents; their results only say they were launched.
        let first = no_task_lines(FIRST);
        assert!(
            !first
                .iter()
                .any(|ev| matches!(ev, SubAgentStreamEvent::Ended(_))),
            "{first:?}"
        );
        assert!(sub_events(line(FIRST, 5)).is_empty() && sub_events(line(FIRST, 9)).is_empty());
        let started: Vec<&str> = (first.iter())
            .filter_map(|ev| match ev {
                SubAgentStreamEvent::Started(s) if s.mode == Some(SubRunMode::Background) => {
                    Some(s.cli_ref.as_str())
                }
                SubAgentStreamEvent::Started(_)
                | SubAgentStreamEvent::Activity { .. }
                | SubAgentStreamEvent::Ended(_) => None,
            })
            .collect();
        assert_eq!(started, [NOTES, COUNT]);
        // Another tool's call or result is no sub-agent: the ten-second command (10, 28).
        assert!(sub_events(line(FIRST, 10)).is_empty() && sub_events(line(FIRST, 28)).is_empty());
        // A failed wait ends it as failed.
        let failed =
            line(LIMITS, 14).replacen("\"status\":\"completed\"", "\"status\":\"failed\"", 1);
        assert!(matches!(
            &sub_events(&failed)[..],
            [SubAgentStreamEvent::Ended(SubAgentEnd {
                ok: Some(false),
                ..
            })]
        ));
        // A call a sub-agent makes starts one below it.
        let nested = line(FIRST, 2).replacen(
            "\"parent_tool_use_id\":null",
            &format!("\"parent_tool_use_id\":\"{COUNT}\""),
            1,
        );
        assert!(nested.contains(COUNT), "{nested}");
        assert!(sub_events(&nested).iter().any(|ev| matches!(
            ev,
            SubAgentStreamEvent::Started(SubAgentStart { cli_ref, parent_cli_ref: Some(parent), .. }) if cli_ref == NOTES && parent == COUNT
        )));
    }

    /// The fake run the fake CLIs and the screen captures play
    /// (`tests/fixtures/streams/claude-sub-agents.script.jsonl`, shaped as the recordings): held
    /// at its marker, one sub-agent is done, one failed and one is still at work.
    #[test]
    fn the_fake_run_held_at_its_marker_has_one_done_one_failed_and_one_at_work() {
        use flow_contracts::{SubRunId, SubRunState};
        use flow_engine::SubRunFold;
        const SCRIPT: &str =
            include_str!("../../../tests/fixtures/streams/claude-sub-agents.script.jsonl");
        let held: Vec<&str> = SCRIPT
            .lines()
            .take_while(|l| !l.contains("\"hold_here\""))
            .collect();
        assert!(held.len() < SCRIPT.lines().count());
        let mut fold = SubRunFold::new("inv_fake");
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            SubRunId::new(format!("sub_{n}"))
        };
        for event in held.iter().flat_map(|l| sub_events(l)) {
            let _ = fold.observe(event, 0, &mut new_id);
        }
        let states: Vec<(Option<&str>, SubRunState, Option<u32>)> = (fold.records().iter())
            .map(|r| (r.task.as_deref(), r.state, r.tool_calls))
            .collect();
        assert_eq!(
            states,
            [
                (Some("Map the level files"), SubRunState::Done, Some(3)),
                (Some("Check the sprite sizes"), SubRunState::Failed, Some(3)),
                (Some("List the sound cues"), SubRunState::Working, Some(4)),
            ]
        );
        let live = fold.live();
        assert_eq!(
            (
                live.active_subagents,
                live.total_subagents,
                live.failed_subagents
            ),
            (1, Some(3), Some(1))
        );
        assert!(
            live.working.first().is_some_and(|w| w
                .last_action
                .as_deref()
                .is_some_and(|a| a.contains("level.rs"))),
            "{live:?}"
        );
    }

    #[test]
    fn the_descriptor_declares_that_the_runs_total_holds_its_sub_agents() {
        let file: HarnessDefinitionFile = serde_json::from_str(include_str!(
            "../../../definitions/harnesses/ClaudeCode.json"
        ))
        .unwrap_or_else(|e| panic!("ClaudeCode.json: {e}"));
        let registry = DefaultHarnessRegistry::new(vec![file]);
        assert_eq!(
            registry.sub_agent_token_accounting(&HarnessId::new("ClaudeCode")),
            SubAgentTokenAccounting::IncludedInParent
        );
    }
}

/// INSIDE-04: Antigravity (agy 1.6.1) reads its sub-agents from `--output-format stream-json`.
mod antigravity {
    use flow_contracts::{
        CliHarnessBackend, HarnessDefinitionFile, HarnessId, HarnessRegistry, HarnessStreamEvent,
        StreamSource, SubAgentStart, SubAgentStreamEvent, SubAgentTokenAccounting, SubRunId,
        SubRunState, TokenUsage, UsageScope,
    };
    use flow_engine::{SubRunChange, SubRunFold, invocation_sub_agents, reconcile_sub_agent_usage};
    use flow_harnesses::{
        AntigravityHarness, DefaultHarnessRegistry, preview_invocation, runner::StreamSummary,
    };
    use serde_json::Value;

    const STREAM: &str = include_str!("../../../tests/fixtures/subagents/agy-first.stdout.jsonl");
    const OBJECT: &str =
        include_str!("../../../tests/fixtures/subagents/agy-first-json.stdout.json");
    const README: &str = include_str!("../../../tests/fixtures/subagents/README.md");
    /// A 1.6.7 run with two sub-agents and three progress messages before its answer.
    const MESSAGES: &str =
        include_str!("../../../tests/fixtures/subagents/agy-messages.stdout.jsonl");
    const RUN: &str = "89907309-ead8-4c26-8627-cf8620ac0917";
    const ANSWER: &str = "done, first line of the notes, 3\n";

    /// Line `n` (1-based) of the stream.
    fn line(n: usize) -> &'static str {
        STREAM.lines().nth(n - 1).unwrap_or_default()
    }

    fn json(text: &str) -> Value {
        serde_json::from_str(text).unwrap_or_default()
    }

    fn sub_events(line: &str) -> Vec<SubAgentStreamEvent> {
        AntigravityHarness.parse_sub_agent_line(line, StreamSource::Stdout)
    }

    fn run_events(line: &str) -> Vec<HarnessStreamEvent> {
        AntigravityHarness.parse_stream_line(line, StreamSource::Stdout)
    }

    fn start(step: u32, role: &str, prompt: &str) -> SubAgentStreamEvent {
        SubAgentStreamEvent::Started(SubAgentStart {
            cli_ref: format!("{RUN}#{step}"),
            kind: Some("self".to_owned()),
            name: Some(role.to_owned()),
            prompt: Some(prompt.to_owned()),
            ..SubAgentStart::default()
        })
    }

    /// The fold of `sub_runs.rs` over what the reader gives for `lines`, finished as the run
    /// ended, and how many sub-agents it started.
    fn fold(lines: &[&str], run_was_cut: bool) -> (SubRunFold, usize) {
        let mut fold = SubRunFold::new("inv_agy");
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            SubRunId::new(format!("sub_{n}"))
        };
        let mut starts = 0;
        for event in lines.iter().flat_map(|l| sub_events(l)) {
            let changes = fold.observe(event, 0, &mut new_id);
            starts += (changes.iter())
                .filter(|c| matches!(c, SubRunChange::Started(_)))
                .count();
        }
        fold.finish(run_was_cut, 1);
        (fold, starts)
    }

    fn registry() -> DefaultHarnessRegistry {
        let file: HarnessDefinitionFile = serde_json::from_str(include_str!(
            "../../../definitions/harnesses/Antigravity.json"
        ))
        .unwrap_or_else(|e| panic!("Antigravity.json: {e}"));
        DefaultHarnessRegistry::new(vec![file])
    }

    #[test]
    fn the_stream_gives_two_sub_agents_each_started_once_and_no_end() {
        let got: Vec<(usize, SubAgentStreamEvent)> = (STREAM.lines().enumerate())
            .flat_map(|(i, l)| sub_events(l).into_iter().map(move |ev| (i + 1, ev)))
            .collect();
        let notes = "Read the file notes.txt and reply with its first line.";
        let count =
            "Count the files in this folder, hidden ones left out, and reply with the number.";
        assert_eq!(
            got,
            [
                (4, start(2, "Notes Reader", notes)),
                (6, start(3, "File Counter", count)),
            ]
        );
        // The ten-second command is a tool step (lines 8, 9), not a sub-agent; the one object
        // shows no step at all.
        assert!(line(8).contains("\"step_type\":\"tool\"") && line(9).contains("sleep 10"));
        assert!(sub_events(OBJECT).is_empty());
        // Each step is seen twice and starts one sub-agent. `DONE` (lines 5, 7) is the return of
        // the call that started it: no end is reported, so the fold closes both when the run
        // ends, with no tokens, no result and no activity.
        let (fold, starts) = fold(&STREAM.lines().collect::<Vec<_>>(), false);
        assert_eq!(starts, 2);
        let records: Vec<_> = (fold.records().iter())
            .map(|r| {
                (
                    r.name.as_deref(),
                    r.state,
                    r.tokens,
                    r.result.as_deref(),
                    r.tool_calls,
                )
            })
            .collect();
        assert_eq!(
            records,
            [
                (
                    Some("Notes Reader"),
                    SubRunState::EndNotReported,
                    None,
                    None,
                    None
                ),
                (
                    Some("File Counter"),
                    SubRunState::EndNotReported,
                    None,
                    None,
                    None
                ),
            ]
        );
    }

    #[test]
    fn the_result_is_read_the_same_from_the_stream_and_from_the_one_object() {
        let streamed = json(line(18));
        let object = json(OBJECT);
        let keys = |v: &Value| {
            let mut keys: Vec<String> = v
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.clone())
                .collect();
            keys.sort();
            keys
        };
        // The same keys, at the top and in `usage`; the values are those of two runs.
        assert_eq!(keys(&streamed["result"]), keys(&object));
        assert_eq!(keys(&streamed["result"]["usage"]), keys(&object["usage"]));
        assert_eq!(
            keys(&object),
            [
                "conversation_id",
                "duration_seconds",
                "num_turns",
                "response",
                "status",
                "usage"
            ]
        );
        let usage = |input, output, cached, reasoning| HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: input,
                output_tokens: output,
            },
            scope: UsageScope::Total,
            model: None,
            cache_write_tokens: None,
            cached_input_tokens: Some(cached),
            reasoning_tokens: Some(reasoning),
            cost_usd: None,
            not_reported: None,
        };
        for (events, conversation, tokens, result) in [
            (
                run_events(line(18)),
                RUN,
                usage(20513, 4089, 38365, 3898),
                &streamed["result"],
            ),
            (
                run_events(OBJECT),
                "0b68dde2-95e7-41ea-867a-5fa529568ea3",
                usage(18024, 4092, 24013, 3909),
                &object,
            ),
        ] {
            let json = Some(result.clone());
            assert_eq!(
                events,
                [
                    HarnessStreamEvent::Conversation {
                        conversation_id: conversation.to_owned(),
                    },
                    tokens,
                    HarnessStreamEvent::Result {
                        text: ANSWER.to_owned(),
                        json: json.clone(),
                    },
                    HarnessStreamEvent::Final {
                        text: ANSWER.to_owned(),
                        json,
                    },
                ]
            );
        }
        // Whatever the one object says, the stream's line holding it says the same: a failure
        // and a limit too (not recorded: the class's reading of an object's `error`).
        let failed = OBJECT.trim().replacen(
            "\"SUCCESS\"",
            "\"FAILED\",\"error\":\"usage limit reached\"",
            1,
        );
        for object in [OBJECT.trim(), failed.as_str()] {
            let wrapped = format!("{{\"event\":\"result\",\"result\":{object}}}");
            assert_eq!(run_events(&wrapped), run_events(object), "{object}");
        }
        let failed = run_events(&failed);
        assert!(
            failed
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
        assert!(
            failed
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Quota { .. }))
        );
        assert!(!failed.iter().any(|e| matches!(
            e,
            HarnessStreamEvent::Result { .. } | HarnessStreamEvent::Final { .. }
        )));
    }

    #[test]
    fn the_runs_total_is_counted_once_and_no_step_counts_a_token() {
        let mut summary = StreamSummary::default();
        for (i, l) in STREAM.lines().enumerate() {
            let events = run_events(l);
            let usage = events
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Usage { .. }));
            assert_eq!(usage, i + 1 == 18, "line {}: {events:?}", i + 1);
            summary.fold_events(StreamSource::Stdout, events);
        }
        assert_eq!(
            summary.token_usage,
            TokenUsage {
                input_tokens: 20513,
                output_tokens: 4089,
            }
        );
        // The `text_delta` pieces (lines 15 to 17) are the answer, which the result states.
        assert_eq!(summary.text, ANSWER);
        // The total is the sum of the run's own `agent_response` steps (lines 3, 10, 13, 17),
        // every count of it: whether a step holds any of a sub-agent's work is not shown.
        let total = &json(line(18))["result"]["usage"];
        let step_sum = |key: &str| -> u64 {
            (STREAM.lines().map(json))
                .filter(|v| v["step_update"]["step_type"] == "agent_response")
                .filter_map(|v| v["step_update"]["usage"][key].as_u64())
                .sum()
        };
        for key in [
            "input_tokens",
            "output_tokens",
            "thinking_tokens",
            "cache_read_tokens",
            "total_tokens",
        ] {
            assert_eq!(Some(step_sum(key)), total[key].as_u64(), "{key}");
        }
        // No sub-agent event carries a token, so the fold adds none under any accounting mode;
        // the definition declares none.
        let declared = registry().sub_agent_token_accounting(&HarnessId::new("Antigravity"));
        assert_eq!(declared, SubAgentTokenAccounting::NotReported);
        let (fold, _) = fold(&STREAM.lines().collect::<Vec<_>>(), false);
        for mode in [
            declared,
            SubAgentTokenAccounting::AddedSeparately,
            SubAgentTokenAccounting::IncludedInParent,
        ] {
            let reconciled = reconcile_sub_agent_usage(mode, fold.records(), fold.omitted(), "");
            assert!(reconciled.add.is_empty(), "{mode:?}");
            let u = reconciled.usage;
            assert_eq!(
                (u.sub_agents, u.reported, u.tokens),
                (2, 0, None),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn a_stream_cut_after_line_6_has_no_answer_and_its_sub_agents_stop_with_it() {
        let cut: Vec<&str> = STREAM.lines().take(6).collect();
        let mut summary = StreamSummary::default();
        for l in &cut {
            summary.fold_events(StreamSource::Stdout, run_events(l));
        }
        assert_eq!(summary.token_usage, TokenUsage::default());
        assert!(summary.result_json.is_none() && summary.text.is_empty());
        assert!(summary.stream_error.is_none());
        let (fold, starts) = fold(&cut, true);
        assert_eq!(starts, 2);
        let states: Vec<_> = (fold.records().iter())
            .map(|r| (r.name.as_deref(), r.state, r.tokens_incomplete))
            .collect();
        assert_eq!(
            states,
            [
                (Some("Notes Reader"), SubRunState::StoppedWithRun, true),
                (Some("File Counter"), SubRunState::StoppedWithRun, true),
            ]
        );
    }

    #[test]
    fn lines_the_recording_does_not_hold_give_no_event_and_no_panic() {
        let (started, ended) = (line(4), line(5));
        let workflow = started.replacen(
            "\"step_type\":\"subagent\"",
            "\"step_type\":\"workflow\"",
            1,
        );
        let progress = started.replacen(
            "\"event\":\"step_update\"",
            "\"event\":\"step_progress\"",
            1,
        );
        for odd in [
            "not json".to_owned(),
            String::new(),
            started
                .get(..started.len() / 2)
                .unwrap_or_default()
                .to_owned(),
            workflow.clone(),
            progress.clone(),
            // Only `ACTIVE` starts a sub-agent; no state ends one.
            started.replacen("\"state\":\"ACTIVE\"", "\"state\":\"PAUSED\"", 1),
            ended.replacen("\"state\":\"DONE\"", "\"state\":\"CANCELLED\"", 1),
            started.replacen("\"step_index\":2", "\"step_index\":\"2\"", 1),
            started.replacen(
                &format!("\"conversation_id\":\"{RUN}\""),
                "\"conversation_id\":\"\"",
                1,
            ),
        ] {
            assert!(sub_events(&odd).is_empty(), "{odd}");
            let _ = run_events(&odd);
        }
        assert!(run_events(&workflow).is_empty());
        assert!(matches!(
            &run_events(&progress)[..],
            [HarnessStreamEvent::UnknownEvent { kind, .. }] if kind == "step_progress"
        ));
        // Two sub-agents in one step were never recorded: the step starts one, unnamed.
        let entry = r#"{"type_name":"self","role":"Notes Reader""#;
        let two = started.replacen(entry, &format!("{entry}}},{entry}"), 1);
        assert_eq!(
            sub_events(&two),
            [SubAgentStreamEvent::Started(SubAgentStart {
                cli_ref: format!("{RUN}#2"),
                ..SubAgentStart::default()
            })]
        );
    }

    /// Bug 45 (night-20261230): `result.response` joins every message of the run, progress notes
    /// too. The class marks where each `agent_response` step ends, so the run hands in the last
    /// message only; the earlier ones stay as the run's live text and in its log.
    #[test]
    fn a_run_of_several_messages_hands_in_only_its_last_one() {
        let lines: Vec<&str> = MESSAGES.lines().collect();
        let events: Vec<Vec<HarnessStreamEvent>> = lines.iter().map(|l| run_events(l)).collect();
        let all: Vec<&HarnessStreamEvent> = events.iter().flatten().collect();
        assert!(!all.iter().any(|e| matches!(
            e,
            HarnessStreamEvent::Unknown { .. } | HarnessStreamEvent::UnknownEvent { .. }
        )));
        // Steps 1, 4, 6, 8 and 11 are `agent_response`: five ends, two of them with no words.
        let ends = (all.iter())
            .filter(|e| matches!(e, HarnessStreamEvent::MessageEnded))
            .count();
        assert_eq!(ends, 5);
        // The pieces joined are agy's own answer byte for byte: no progress note is lost.
        let result = json(lines.last().copied().unwrap_or_default());
        let response = result["result"]["response"].as_str().unwrap_or_default();
        let pieces: String = (all.iter())
            .filter_map(|e| {
                if let HarnessStreamEvent::TextDelta { text } = e {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(pieces, response);
        assert!(pieces.starts_with("Dispatched both independent subtasks"));
        assert!(pieces.contains("Waiting for both to finish") && pieces.contains("Still waiting"));

        let mut summary = StreamSummary::default();
        for line_events in events {
            summary.fold_events(StreamSource::Stdout, line_events);
        }
        let last = response
            .find("Both files have been created")
            .and_then(|at| response.get(at..))
            .unwrap_or_default();
        assert!(last.ends_with("[colors.json](file:///scratch/agy-messages/colors.json)\n"));
        assert_eq!(summary.text, last);
        // The CLI's own object stays whole, and the two sub-agents are read as before.
        let kept = (summary.result_json.as_ref()).and_then(|v| v["response"].as_str());
        assert_eq!(kept, Some(response));
        assert_eq!(fold(&lines, false).1, 2);

        // A run of one message with words (`agy-first`, ends marked too) hands in agy's answer.
        let mut single = StreamSummary::default();
        let mut marked = 0;
        for l in STREAM.lines() {
            let line_events = run_events(l);
            marked += (line_events.iter())
                .filter(|e| matches!(e, HarnessStreamEvent::MessageEnded))
                .count();
            single.fold_events(StreamSource::Stdout, line_events);
        }
        assert_eq!((marked, single.text.as_str()), (4, ANSWER));
    }

    /// The reader is trusted at the recorded version only, and the class offers no switch.
    #[test]
    fn the_reader_is_pinned_to_1_6_1_and_the_class_offers_no_sub_agent_switch() {
        let file: HarnessDefinitionFile = serde_json::from_str(include_str!(
            "../../../definitions/harnesses/Antigravity.json"
        ))
        .unwrap_or_else(|e| panic!("Antigravity.json: {e}"));
        assert_eq!(file.checked_versions.as_deref(), Some("1.6.6"));
        assert!(file.sub_agent_token_accounting.is_none());
        assert!(README.contains("| `agy-first.stdout.jsonl` | agy 1.6.1 |"));
        assert!(AntigravityHarness.reports_sub_agents());
        // agy lists `invoke_subagent` (line 1) and the class passes no tool list, so it cannot
        // keep agy from starting sub-agents: it offers no switch, a run's request asks nothing
        // whatever the layers say, and its command line is the same either way.
        assert!(line(1).contains("\"invoke_subagent\""));
        let offers = AntigravityHarness.harness_capabilities().sub_agents;
        for setting in [Some(false), Some(true), None] {
            assert_eq!(invocation_sub_agents(setting, offers), None, "{setting:?}");
        }
        let mut off = preview_invocation(None, None, String::new(), "Go".to_owned());
        let unset = AntigravityHarness.build_invocation(&off).args;
        off.sub_agents = Some(false);
        assert_eq!(AntigravityHarness.build_invocation(&off).args, unset);
    }
}

/// INSIDE-04: Pi (pi 1.8.0) has no sub-agents to read.
mod pi {
    use flow_contracts::{CliHarnessBackend, StreamSource};
    use flow_harnesses::PiHarness;
    use serde_json::Value;

    const FIRST: &str = include_str!("../../../tests/fixtures/subagents/pi-first.stdout.jsonl");

    #[test]
    fn pis_recording_holds_only_its_own_tool_calls_and_no_sub_agent() {
        assert!(!PiHarness.reports_sub_agents());
        assert!(FIRST.lines().all(|l| {
            PiHarness
                .parse_sub_agent_line(l, StreamSource::Stdout)
                .is_empty()
        }));
        // Every tool line is `tool_execution_*` of its own `bash` (three commands), and it says
        // it has no sub-agent tool.
        let lines: Vec<Value> = (FIRST.lines())
            .map(|l| serde_json::from_str(l).unwrap_or_default())
            .collect();
        let tools: Vec<&Value> = (lines.iter())
            .filter(|v| v["type"].as_str().is_some_and(|t| t.starts_with("tool")))
            .collect();
        assert!(tools.iter().all(|v| {
            v["type"]
                .as_str()
                .is_some_and(|t| t.starts_with("tool_execution_"))
                && v["toolName"] == "bash"
        }));
        let starts = tools
            .iter()
            .filter(|v| v["type"] == "tool_execution_start")
            .count();
        assert_eq!(starts, 3);
        assert!(FIRST.contains("I have no sub-agent tool"));
    }
}

/// INSIDE-03C: Codex (codex-cli 0.179.0) reads collaboration tool calls and agent states from
/// the stream, and each sub-agent's activity, answer and separate token counts from its child
/// session record.
mod codex {
    use flow_contracts::{
        CliHarnessBackend, HarnessDefinitionFile, HarnessId, HarnessRegistry, HarnessStreamEvent,
        StreamSource, SubAgentEnd, SubAgentStart, SubAgentStreamEvent, SubAgentTokenAccounting,
        SubRunId, SubRunState, SubRunTokens, TokenUsage, UsageScope,
    };
    use flow_engine::{SubRunChange, SubRunFold, invocation_sub_agents, reconcile_sub_agent_usage};
    use flow_harnesses::{
        CodexHarness, DefaultHarnessRegistry,
        classes::codex::{
            codex_sub_run_tokens, parse_codex_child_session_events,
            parse_codex_child_session_tokens, parse_codex_parent_session_sub_agent_line,
            parse_codex_session_turn_usages,
        },
        preview_invocation,
        runner::StreamSummary,
    };
    use serde_json::Value;

    const FIRST: &str = include_str!("../../../tests/fixtures/subagents/codex-first.stdout.jsonl");
    const RESUMED: &str =
        include_str!("../../../tests/fixtures/subagents/codex-resumed.stdout.jsonl");
    const PARENT_RECORD: &str =
        include_str!("../../../tests/fixtures/subagents/codex-session-record-parent.jsonl");
    const CHILD_BC26: &str =
        include_str!("../../../tests/fixtures/subagents/codex-session-record-child-bc26.jsonl");
    const CHILD_E2D5: &str =
        include_str!("../../../tests/fixtures/subagents/codex-session-record-child-e2d5.jsonl");

    const RUN_THREAD: &str = "01a29b17-ff99-7eb3-a542-5ee6631e16b2";
    const FIRST_LINE_THREAD: &str = "01a29b18-1909-76e2-a539-ffc0b9b9bc26";
    const FILE_COUNT_THREAD: &str = "01a29b18-22ab-7a40-8e0b-93be586ee2d5";

    fn line(stream: &str, n: usize) -> &str {
        stream.lines().nth(n - 1).unwrap_or_default()
    }

    fn sub_events(line: &str) -> Vec<SubAgentStreamEvent> {
        CodexHarness.parse_sub_agent_line(line, StreamSource::Stdout)
    }

    fn run_events(line: &str) -> Vec<HarnessStreamEvent> {
        CodexHarness.parse_stream_line(line, StreamSource::Stdout)
    }

    fn fold_events(
        events: impl IntoIterator<Item = SubAgentStreamEvent>,
        run_was_cut: bool,
    ) -> (SubRunFold, usize) {
        let mut fold = SubRunFold::new("inv_codex");
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            SubRunId::new(format!("sub_{n}"))
        };
        let mut starts = 0;
        for event in events {
            let changes = fold.observe(event, 0, &mut new_id);
            starts += (changes.iter())
                .filter(|c| matches!(c, SubRunChange::Started(_)))
                .count();
        }
        fold.finish(run_was_cut, 1);
        (fold, starts)
    }

    fn registry() -> DefaultHarnessRegistry {
        let file: HarnessDefinitionFile =
            serde_json::from_str(include_str!("../../../definitions/harnesses/Codex.json"))
                .unwrap_or_else(|e| panic!("Codex.json: {e}"));
        DefaultHarnessRegistry::new(vec![file])
    }

    #[test]
    fn the_recorded_stream_starts_both_sub_agents_once_and_without_session_records_ends_neither() {
        let got: Vec<(usize, SubAgentStreamEvent)> = (FIRST.lines().enumerate())
            .flat_map(|(i, l)| sub_events(l).into_iter().map(move |ev| (i + 1, ev)))
            .collect();
        assert_eq!(
            got,
            [
                (
                    4,
                    SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: FIRST_LINE_THREAD.to_owned(),
                        ..SubAgentStart::default()
                    })
                ),
                (
                    6,
                    SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: FILE_COUNT_THREAD.to_owned(),
                        ..SubAgentStart::default()
                    })
                ),
            ]
        );
        // Lines 5 and 7 are the immediate returns of `spawn_agent` (`agents_states: {}`);
        // lines 10-13 are `sub_agent_activity` without a thread id; lines 8, 9, 14, 15 are
        // the run's own `sleep 10 && echo slept` command; the resumed run starts none.
        for n in [5, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
            assert!(sub_events(line(FIRST, n)).is_empty(), "line {n}");
        }
        assert!(RESUMED.lines().flat_map(sub_events).next().is_none());

        // The run's own stream folds with zero unknown events and its three tool calls.
        let mut summary = StreamSummary::default();
        let mut calls = Vec::new();
        for l in FIRST.lines() {
            let events = run_events(l);
            calls.extend(events.iter().filter_map(|e| {
                if let HarnessStreamEvent::ToolCall { name, .. } = e {
                    Some(name.clone())
                } else {
                    None
                }
            }));
            summary.fold_events(StreamSource::Stdout, events);
        }
        assert_eq!(summary.unknown_event_count, 0);
        assert_eq!(calls, ["spawn_agent", "spawn_agent", "command_execution"]);
        assert_eq!(
            summary.token_usage,
            TokenUsage {
                input_tokens: 10222,
                output_tokens: 148,
            }
        );

        // Without child session records or a `wait` on the stream, both sub-agents close as
        // `EndNotReported` with `tokens: None` (never 0), lowering `AddedSeparately` to
        // `NotReported`.
        let (fold, starts) = fold_events(got.into_iter().map(|(_, ev)| ev), false);
        assert_eq!(starts, 2);
        let states: Vec<_> = (fold.records().iter())
            .map(|r| (r.cli_ref.as_deref(), r.state, r.tokens, r.tool_calls))
            .collect();
        assert_eq!(
            states,
            [
                (
                    Some(FIRST_LINE_THREAD),
                    SubRunState::EndNotReported,
                    None,
                    None
                ),
                (
                    Some(FILE_COUNT_THREAD),
                    SubRunState::EndNotReported,
                    None,
                    None
                ),
            ]
        );
        let declared = registry().sub_agent_token_accounting(&HarnessId::new("Codex"));
        assert_eq!(declared, SubAgentTokenAccounting::AddedSeparately);
        let reconciled = reconcile_sub_agent_usage(declared, fold.records(), fold.omitted(), "");
        assert!(reconciled.add.is_empty());
        assert_eq!(
            (
                reconciled.usage.accounting,
                reconciled.usage.sub_agents,
                reconciled.usage.reported,
                reconciled.usage.tokens,
            ),
            (SubAgentTokenAccounting::NotReported, 2, 0, None)
        );
    }

    #[test]
    fn the_recorded_child_session_records_fill_names_activity_answers_and_tokens_and_count_every_token_once()
     {
        let bc26_events = parse_codex_child_session_events(CHILD_BC26);
        let e2d5_events = parse_codex_child_session_events(CHILD_E2D5);
        // `Activity` carries no partial `Usage`: `Ended.tokens` is the single truth.
        for events in [&bc26_events, &e2d5_events] {
            assert!(!events.iter().any(|ev| matches!(
                ev,
                SubAgentStreamEvent::Activity {
                    event: HarnessStreamEvent::Usage { .. },
                    ..
                }
            )));
        }
        // Passing the parent's own session record as a child record yields nothing.
        assert!(parse_codex_child_session_events(PARENT_RECORD).is_empty());
        assert_eq!(parse_codex_child_session_tokens(PARENT_RECORD), None);

        // Parent session record's `SubAgentActivity` lines carry both `agent_thread_id`s,
        // paths, models and completions, and no child tokens.
        let parent_sub_events: Vec<SubAgentStreamEvent> = PARENT_RECORD
            .lines()
            .flat_map(parse_codex_parent_session_sub_agent_line)
            .collect();
        assert_eq!(
            parent_sub_events,
            [
                SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: FIRST_LINE_THREAD.to_owned(),
                    task: Some("/root/first_line".to_owned()),
                    model: Some("gpt-6.3-astra".to_owned()),
                    ..SubAgentStart::default()
                }),
                SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: FILE_COUNT_THREAD.to_owned(),
                    task: Some("/root/file_count".to_owned()),
                    model: Some("gpt-6.3-astra".to_owned()),
                    ..SubAgentStart::default()
                }),
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: FIRST_LINE_THREAD.to_owned(),
                    ok: Some(true),
                    ..SubAgentEnd::default()
                }),
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: FILE_COUNT_THREAD.to_owned(),
                    ok: Some(true),
                    ..SubAgentEnd::default()
                }),
            ]
        );

        let all_events = FIRST
            .lines()
            .flat_map(sub_events)
            .chain(bc26_events)
            .chain(e2d5_events);
        let (fold, starts) = fold_events(all_events, false);
        assert_eq!(starts, 2);

        let volta_tokens = SubRunTokens {
            input_tokens: Some(12634),
            output_tokens: Some(54),
            cached_input_tokens: Some(31464),
            cache_write_tokens: Some(0),
            reasoning_tokens: Some(0),
            total_tokens: None,
            cost_usd: None,
        };
        let jason_tokens = SubRunTokens {
            input_tokens: Some(12558),
            output_tokens: Some(56),
            cached_input_tokens: Some(31654),
            cache_write_tokens: Some(0),
            reasoning_tokens: Some(0),
            total_tokens: None,
            cost_usd: None,
        };
        assert_eq!(
            parse_codex_child_session_tokens(CHILD_BC26),
            Some(volta_tokens)
        );
        assert_eq!(
            parse_codex_child_session_tokens(CHILD_E2D5),
            Some(jason_tokens)
        );

        let [volta, jason] = fold.records() else {
            panic!("expected 2 records, got {:?}", fold.records());
        };
        assert_eq!(
            (
                volta.cli_ref.as_deref(),
                volta.depth,
                &volta.parent_sub_run_id,
                volta.name.as_deref(),
                volta.task.as_deref(),
                volta.model.as_deref(),
                volta.state,
                volta.tool_calls,
                volta.result.as_deref(),
                volta.tokens,
            ),
            (
                Some(FIRST_LINE_THREAD),
                1,
                &None,
                Some("Volta"),
                Some("/root/first_line"),
                Some("gpt-6.3-astra"),
                SubRunState::Done,
                Some(1),
                Some("first line of the notes"),
                Some(volta_tokens),
            )
        );
        assert_eq!(
            (
                jason.cli_ref.as_deref(),
                jason.depth,
                &jason.parent_sub_run_id,
                jason.name.as_deref(),
                jason.task.as_deref(),
                jason.model.as_deref(),
                jason.state,
                jason.tool_calls,
                jason.result.as_deref(),
                jason.tokens,
            ),
            (
                Some(FILE_COUNT_THREAD),
                1,
                &None,
                Some("Jason"),
                Some("/root/file_count"),
                Some("gpt-6.3-astra"),
                SubRunState::Done,
                Some(1),
                Some("3"),
                Some(jason_tokens),
            )
        );

        // Parent's `turn.completed.usage` (63,466 raw in = 10,222 uncached + 53,244 cached;
        // 148 out) equals the sum of the parent thread's own 4 model calls in Turn 1 and
        // excludes both child threads (44,098 + 44,212 = 88,310 raw in; 54 + 56 = 110 out).
        let turn1_calls: Vec<Value> = PARENT_RECORD
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| {
                v["type"] == "token_usage_record"
                    && v["payload"]["turn_id"] == "01a29b18-080c-78e1-989e-886c0bb2d781"
            })
            .collect();
        assert_eq!(turn1_calls.len(), 4);
        let sum_turn1 = |key: &str| -> u64 {
            turn1_calls
                .iter()
                .filter_map(|v| v["payload"]["usage"][key].as_u64())
                .sum()
        };
        let end_line: Value = serde_json::from_str(line(FIRST, 17)).unwrap_or_default();
        assert_eq!(
            (
                sum_turn1("input_tokens"),
                sum_turn1("cached_input_tokens"),
                sum_turn1("output_tokens"),
            ),
            (63466, 53244, 148)
        );
        assert_eq!(
            (
                end_line["usage"]["input_tokens"].as_u64(),
                end_line["usage"]["cached_input_tokens"].as_u64(),
                end_line["usage"]["output_tokens"].as_u64(),
            ),
            (Some(63466), Some(53244), Some(148))
        );

        // Under `AddedSeparately`, reconciling adds each sub-agent once so parent + add
        // counts every token across all three threads exactly once.
        let declared = registry().sub_agent_token_accounting(&HarnessId::new("Codex"));
        assert_eq!(declared, SubAgentTokenAccounting::AddedSeparately);
        let reconciled = reconcile_sub_agent_usage(declared, fold.records(), fold.omitted(), "");
        assert_eq!(
            reconciled.usage.accounting,
            SubAgentTokenAccounting::AddedSeparately
        );
        assert_eq!(
            (reconciled.usage.sub_agents, reconciled.usage.reported),
            (2, 2)
        );
        assert_eq!(
            reconciled.usage.tokens,
            Some(SubRunTokens {
                input_tokens: Some(25192),
                output_tokens: Some(110),
                cached_input_tokens: Some(63118),
                cache_write_tokens: Some(0),
                reasoning_tokens: Some(0),
                total_tokens: None,
                cost_usd: None,
            })
        );
        assert_eq!(reconciled.add.len(), 2);
        assert!(reconciled.add.iter().all(|m| m.model == "gpt-6.3-astra"));
        let added_in: u64 = reconciled.add.iter().map(|m| m.usage.input_tokens).sum();
        let added_cached: u64 = reconciled.add.iter().map(|m| m.cached_input_tokens).sum();
        let added_out: u64 = reconciled.add.iter().map(|m| m.usage.output_tokens).sum();
        assert_eq!(
            (10222 + added_in + 53244 + added_cached, 148 + added_out),
            (63466 + 44098 + 44212, 148 + 54 + 56)
        );
    }

    #[test]
    fn sub_agent_tokens_are_read_when_present_and_stay_none_never_zero_when_absent() {
        // Strip token lines from a recorded child session record: it still starts, records
        // activity and completes with its answer, while its tokens stay `None` (never `0`).
        let without_tokens: String = CHILD_BC26
            .lines()
            .filter(|l| !l.contains("\"token_count\"") && !l.contains("\"token_usage_record\""))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse_codex_child_session_tokens(&without_tokens), None);
        assert_eq!(parse_codex_child_session_tokens(""), None);
        let events = parse_codex_child_session_events(&without_tokens);
        let ended = events.iter().find_map(|ev| match ev {
            SubAgentStreamEvent::Ended(end) => Some(end),
            SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Activity { .. } => None,
        });
        assert_eq!(
            ended.map(|e| (e.ok, e.result.as_deref(), e.tokens)),
            Some((Some(true), Some("first line of the notes"), None))
        );
        let (fold, _) = fold_events(events, false);
        assert_eq!(
            fold.records().first().map(|r| (r.state, r.tokens)),
            Some((SubRunState::Done, None))
        );

        // Partial usage objects keep missing counts as `None` (never `0`), and empty objects
        // give `None`.
        let empty = serde_json::Map::new();
        assert_eq!(codex_sub_run_tokens(&empty), None);
        let output_only: serde_json::Map<String, Value> =
            serde_json::from_str(r#"{"output_tokens":30}"#).unwrap_or_default();
        assert_eq!(
            codex_sub_run_tokens(&output_only),
            Some(SubRunTokens {
                output_tokens: Some(30),
                ..SubRunTokens::default()
            })
        );
    }

    #[test]
    fn collab_tool_calls_agents_states_and_nested_records_emit_started_activity_and_ended() {
        // Build `send_input`, `wait` (with `agents_states`), `close_agent` and a failed
        // `spawn_agent` directly from the recorded `collab_tool_call` shape of lines 4-5.
        let send_input = r#"{"type":"item.started","item":{"id":"item_s","type":"collab_tool_call","tool":"send_input","sender_thread_id":"01a29b17-ff99-7eb3-a542-5ee6631e16b2","receiver_thread_ids":["01a29b18-1909-76e2-a539-ffc0b9b9bc26"],"prompt":"Also check line 2.","agents_states":{},"status":"in_progress"}}"#;
        assert_eq!(
            sub_events(send_input),
            [SubAgentStreamEvent::Activity {
                cli_ref: FIRST_LINE_THREAD.to_owned(),
                event: HarnessStreamEvent::Reasoning {
                    text: "Also check line 2.".to_owned(),
                },
            }]
        );

        let wait_running = r#"{"type":"item.completed","item":{"id":"item_w1","type":"collab_tool_call","tool":"wait","sender_thread_id":"01a29b17-ff99-7eb3-a542-5ee6631e16b2","receiver_thread_ids":["01a29b18-1909-76e2-a539-ffc0b9b9bc26","01a29b18-22ab-7a40-8e0b-93be586ee2d5"],"prompt":null,"agents_states":{"01a29b18-1909-76e2-a539-ffc0b9b9bc26":{"status":"completed","message":"first line of the notes","usage":{"input_tokens":500,"cached_input_tokens":200,"output_tokens":30}},"01a29b18-22ab-7a40-8e0b-93be586ee2d5":{"status":"running","message":"counting files"}},"status":"completed"}}"#;
        assert_eq!(
            sub_events(wait_running),
            [
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: FIRST_LINE_THREAD.to_owned(),
                    ok: Some(true),
                    result: Some("first line of the notes".to_owned()),
                    tokens: Some(SubRunTokens {
                        input_tokens: Some(300),
                        output_tokens: Some(30),
                        cached_input_tokens: Some(200),
                        ..SubRunTokens::default()
                    }),
                    ..SubAgentEnd::default()
                }),
                SubAgentStreamEvent::Activity {
                    cli_ref: FILE_COUNT_THREAD.to_owned(),
                    event: HarnessStreamEvent::Text {
                        text: "counting files".to_owned(),
                    },
                },
            ]
        );

        let wait_errored = r#"{"type":"item.completed","item":{"id":"item_w2","type":"collab_tool_call","tool":"wait","sender_thread_id":"01a29b17-ff99-7eb3-a542-5ee6631e16b2","receiver_thread_ids":["01a29b18-22ab-7a40-8e0b-93be586ee2d5"],"prompt":null,"agents_states":{"01a29b18-22ab-7a40-8e0b-93be586ee2d5":{"status":"errored","message":"permission denied"}},"status":"completed"}}"#;
        assert_eq!(
            sub_events(wait_errored),
            [SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref: FILE_COUNT_THREAD.to_owned(),
                ok: Some(false),
                result: Some("permission denied".to_owned()),
                ..SubAgentEnd::default()
            })]
        );

        let close_agent = r#"{"type":"item.completed","item":{"id":"item_c","type":"collab_tool_call","tool":"close_agent","sender_thread_id":"01a29b17-ff99-7eb3-a542-5ee6631e16b2","receiver_thread_ids":["01a29b18-22ab-7a40-8e0b-93be586ee2d5"],"prompt":null,"agents_states":{},"status":"completed"}}"#;
        assert_eq!(
            sub_events(close_agent),
            [SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref: FILE_COUNT_THREAD.to_owned(),
                ok: None,
                ..SubAgentEnd::default()
            })]
        );

        let failed_spawn =
            line(FIRST, 5).replacen("\"status\":\"completed\"", "\"status\":\"failed\"", 1);
        assert_eq!(
            sub_events(&failed_spawn),
            [SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref: FIRST_LINE_THREAD.to_owned(),
                ok: Some(false),
                ..SubAgentEnd::default()
            })]
        );

        for odd in [
            "not json",
            "",
            line(FIRST, 4).get(..40).unwrap_or_default(),
            r#"{"type":"item.completed","item":{"id":"x","type":"collab_tool_call","tool":"wait","agents_states":{"t1":{"status":"mystery"}}}}"#,
        ] {
            assert!(sub_events(odd).is_empty(), "{odd}");
        }

        // A depth-2 child session record names its depth-1 parent sub-agent (`parent_cli_ref`),
        // and each thread's session record holds only its own tokens, so reconciling under
        // `AddedSeparately` adds both depths once without double counting.
        let nested_child = CHILD_E2D5
            .replace(
                &format!("\"parent_thread_id\":\"{RUN_THREAD}\""),
                &format!("\"parent_thread_id\":\"{FIRST_LINE_THREAD}\""),
            )
            .replacen("\"depth\":1", "\"depth\":2", 1)
            .replace("\"/root/file_count\"", "\"/root/first_line/file_count\"");
        let (nested_fold, _) = fold_events(
            parse_codex_child_session_events(CHILD_BC26)
                .into_iter()
                .chain(parse_codex_child_session_events(&nested_child)),
            false,
        );
        let [parent_sub, child_sub] = nested_fold.records() else {
            panic!("expected 2 records");
        };
        assert_eq!(
            (parent_sub.depth, &parent_sub.parent_sub_run_id),
            (1, &None)
        );
        assert_eq!(
            (child_sub.depth, child_sub.parent_sub_run_id.as_ref()),
            (2, Some(&parent_sub.id))
        );
        let reconciled = reconcile_sub_agent_usage(
            SubAgentTokenAccounting::AddedSeparately,
            nested_fold.records(),
            nested_fold.omitted(),
            "",
        );
        assert_eq!(
            reconciled.usage.tokens.and_then(|t| t.input_tokens),
            Some(12634 + 12558)
        );
        assert_eq!(
            reconciled.usage.tokens.and_then(|t| t.output_tokens),
            Some(54 + 56)
        );
    }

    #[test]
    fn a_resumed_run_prints_the_sessions_parent_total_while_the_session_record_splits_turns() {
        // `codex-resumed.stdout.jsonl` prints `turn.completed.usage` with the parent thread's
        // cumulative total across both turns (63,466 + 16,727 = 80,193 raw input; 53,244 +
        // 15,974 = 69,218 cached -> 10,975 uncached; 148 + 5 = 153 output), still excluding the
        // first run's sub-agents.
        let mut summary = StreamSummary::default();
        for l in RESUMED.lines() {
            summary.fold_events(StreamSource::Stdout, run_events(l));
        }
        assert_eq!(summary.text, "again");
        assert_eq!(
            summary.token_usage,
            TokenUsage {
                input_tokens: 10975,
                output_tokens: 153,
            }
        );

        // In `codex-session-record-parent.jsonl`, `turn_token_usage` holds each turn alone:
        // Turn 1 used 10,222 uncached (63,466 raw, 53,244 cached) + 148 out, and Turn 2 (the
        // resumed run) used 753 uncached (16,727 raw, 15,974 cached) + 5 out.
        let turns = parse_codex_session_turn_usages(PARENT_RECORD);
        assert_eq!(
            turns,
            [
                (
                    "01a29b18-080c-78e1-989e-886c0bb2d781".to_owned(),
                    HarnessStreamEvent::Usage {
                        usage: TokenUsage {
                            input_tokens: 10222,
                            output_tokens: 148,
                        },
                        scope: UsageScope::Total,
                        model: Some("gpt-6.3-astra".to_owned()),
                        cache_write_tokens: Some(0),
                        cached_input_tokens: Some(53244),
                        reasoning_tokens: Some(0),
                        cost_usd: None,
                        not_reported: None,
                    }
                ),
                (
                    "01a29b18-90a5-7f71-b092-86126f1eb48b".to_owned(),
                    HarnessStreamEvent::Usage {
                        usage: TokenUsage {
                            input_tokens: 753,
                            output_tokens: 5,
                        },
                        scope: UsageScope::Total,
                        model: Some("gpt-6.3-astra".to_owned()),
                        cache_write_tokens: Some(0),
                        cached_input_tokens: Some(15974),
                        reasoning_tokens: Some(0),
                        cost_usd: None,
                        not_reported: None,
                    }
                ),
            ]
        );
    }

    #[test]
    fn the_class_reports_sub_agents_and_offers_no_sub_agent_switch() {
        assert!(CodexHarness.reports_sub_agents());
        let offers = CodexHarness.harness_capabilities().sub_agents;
        assert!(!offers);
        for setting in [Some(false), Some(true), None] {
            assert_eq!(invocation_sub_agents(setting, offers), None, "{setting:?}");
        }
        let mut off = preview_invocation(None, None, String::new(), "Go".to_owned());
        let unset = CodexHarness.build_invocation(&off).args;
        off.sub_agents = Some(false);
        assert_eq!(CodexHarness.build_invocation(&off).args, unset);
    }
}

/// INSIDE-03B: OpenCode (opencode 2.6.5) reads child `subagent` launches from the parent stream
/// and each child session's activity, answer and separate tokens from `opencode session export`.
mod opencode {
    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, HarnessCommandOutput, HarnessDefinitionFile, HarnessId,
        HarnessRegistry, HarnessStreamEvent, StreamSource, SubAgentEnd, SubAgentStart,
        SubAgentStreamEvent, SubAgentTokenAccounting, SubRunId, SubRunMode, SubRunState,
        SubRunTokens, TokenUsage, ToolPermissions,
    };
    use flow_engine::{SubRunChange, SubRunFold, invocation_sub_agents, reconcile_sub_agent_usage};
    use flow_harnesses::{
        DefaultHarnessRegistry, OpenCodeHarness,
        classes::opencode::{
            opencode_sub_run_tokens, parse_opencode_child_session_export,
            parse_opencode_child_session_tokens, validate_opencode_session_id,
        },
        preview_invocation,
        runner::StreamSummary,
    };
    use serde_json::Value;

    const FIRST: &str =
        include_str!("../../../tests/fixtures/subagents/opencode-first.stdout.jsonl");
    const PARENT_EXPORT: &str =
        include_str!("../../../tests/fixtures/subagents/opencode-session-export-parent.json");
    const CHILD_1: &str =
        include_str!("../../../tests/fixtures/subagents/opencode-session-export-child-1.json");
    const CHILD_2: &str =
        include_str!("../../../tests/fixtures/subagents/opencode-session-export-child-2.json");

    const RUN_SESSION: &str = "ses_d64e723dbffeZFAcaHq3AGlizF";
    const NOTES_SESSION: &str = "ses_d64e6f4bbffe11XAXOtcimcFM2";
    const COUNT_SESSION: &str = "ses_d64e6f4bbffdqcaA2x4TzAkJdB";

    fn line(stream: &str, n: usize) -> &str {
        stream.lines().nth(n - 1).unwrap_or_default()
    }

    fn sub_events(line: &str) -> Vec<SubAgentStreamEvent> {
        OpenCodeHarness.parse_sub_agent_line(line, StreamSource::Stdout)
    }

    fn run_events(line: &str) -> Vec<HarnessStreamEvent> {
        OpenCodeHarness.parse_stream_line(line, StreamSource::Stdout)
    }

    fn fold_events(
        events: impl IntoIterator<Item = SubAgentStreamEvent>,
        run_was_cut: bool,
    ) -> (SubRunFold, usize) {
        let mut fold = SubRunFold::new("inv_opencode");
        let mut n = 0;
        let mut new_id = || {
            n += 1;
            SubRunId::new(format!("sub_{n}"))
        };
        let mut starts = 0;
        for event in events {
            let changes = fold.observe(event, 0, &mut new_id);
            starts += (changes.iter())
                .filter(|c| matches!(c, SubRunChange::Started(_)))
                .count();
        }
        fold.finish(run_was_cut, 1);
        (fold, starts)
    }

    fn registry() -> DefaultHarnessRegistry {
        let file: HarnessDefinitionFile =
            serde_json::from_str(include_str!("../../../definitions/harnesses/OpenCode.json"))
                .unwrap_or_else(|e| panic!("OpenCode.json: {e}"));
        DefaultHarnessRegistry::new(vec![file])
    }

    fn ok_output(stdout: &str) -> HarnessCommandOutput {
        HarnessCommandOutput {
            exit_code: Some(0),
            stdout: stdout.to_owned(),
            stderr: String::new(),
            timed_out: false,
        }
    }

    fn describe_event(event: &SubAgentStreamEvent) -> String {
        fn who(r: &str) -> &str {
            match r {
                NOTES_SESSION => "notes",
                COUNT_SESSION => "count",
                other => other,
            }
        }
        match event {
            SubAgentStreamEvent::Started(s) => format!(
                "{} started parent={:?} kind={:?} task={:?} mode={:?} model={:?}",
                who(&s.cli_ref),
                s.parent_cli_ref,
                s.kind,
                s.task,
                s.mode,
                s.model
            ),
            SubAgentStreamEvent::Activity { cli_ref, event } => {
                #[expect(
                    clippy::wildcard_enum_match_arm,
                    reason = "test formatter prints other event variants via Debug"
                )]
                let what = match event {
                    HarnessStreamEvent::Reasoning { text } => {
                        format!("reasoning {}", text.lines().next().unwrap_or_default())
                    }
                    HarnessStreamEvent::ToolCall { name, call_id, .. } => {
                        format!("call {name} {call_id:?}")
                    }
                    HarnessStreamEvent::ToolResult {
                        name, ok, call_id, ..
                    } => {
                        format!("result {name} {ok} {call_id:?}")
                    }
                    HarnessStreamEvent::Text { text } => format!("text {:?}", text.trim()),
                    other => format!("other {other:?}"),
                };
                format!("{} {what}", who(cli_ref))
            }
            SubAgentStreamEvent::Ended(e) => format!(
                "{} ended ok={:?} in={:?} out={:?} cached={:?} reasoning={:?} result={:?}",
                who(&e.cli_ref),
                e.ok,
                e.tokens.and_then(|t| t.input_tokens),
                e.tokens.and_then(|t| t.output_tokens),
                e.tokens.and_then(|t| t.cached_input_tokens),
                e.tokens.and_then(|t| t.reasoning_tokens),
                e.result
            ),
        }
    }

    #[test]
    fn the_recorded_stream_starts_both_background_sub_agents_and_without_exports_leaves_tokens_unreported()
     {
        let got: Vec<(usize, SubAgentStreamEvent)> = (FIRST.lines().enumerate())
            .flat_map(|(i, l)| sub_events(l).into_iter().map(move |ev| (i + 1, ev)))
            .collect();
        assert_eq!(
            got,
            [
                (
                    2,
                    SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: NOTES_SESSION.to_owned(),
                        kind: Some("explore".to_owned()),
                        task: Some("Read notes.txt".to_owned()),
                        prompt: Some(
                            "Read the file notes.txt in the current working directory and reply with only its first line. Nothing else.".to_owned()
                        ),
                        mode: Some(SubRunMode::Background),
                        ..SubAgentStart::default()
                    })
                ),
                (
                    3,
                    SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: COUNT_SESSION.to_owned(),
                        kind: Some("explore".to_owned()),
                        task: Some("Count files".to_owned()),
                        prompt: Some(
                            "Count the files in the current working directory (/scratch/opencode), hidden ones left out. Reply with only the number. Nothing else.".to_owned()
                        ),
                        mode: Some(SubRunMode::Background),
                        ..SubAgentStart::default()
                    })
                ),
            ]
        );
        // Line 4 is the run's own `sleep 10 && echo slept` shell tool call.
        assert!(line(FIRST, 4).contains("sleep 10 && echo slept"));
        for n in [1, 4, 5, 6, 7, 8, 9, 10, 11] {
            assert!(sub_events(line(FIRST, n)).is_empty(), "line {n}");
        }

        // The parent stream folds with zero unknown events, its three tool calls, and its three
        // `step_finish` token deltas (3653 + 535 + 117 = 4305 in; 136 + 41 + 21 = 198 out).
        let mut summary = StreamSummary::default();
        let mut calls = Vec::new();
        for l in FIRST.lines() {
            let events = run_events(l);
            calls.extend(events.iter().filter_map(|e| {
                if let HarnessStreamEvent::ToolCall { name, .. } = e {
                    Some(name.clone())
                } else {
                    None
                }
            }));
            summary.fold_events(StreamSource::Stdout, events);
        }
        assert_eq!(summary.unknown_event_count, 0);
        assert_eq!(summary.stream_error, None);
        assert_eq!(calls, ["subagent", "subagent", "shell"]);
        assert_eq!(
            summary.token_usage,
            TokenUsage {
                input_tokens: 4305,
                output_tokens: 198,
            }
        );

        // Without session exports, both sub-agents close as `EndNotReported` with `tokens: None`
        // (never `0`), lowering `AddedSeparately` to `NotReported`.
        let (fold, starts) = fold_events(got.into_iter().map(|(_, ev)| ev), false);
        assert_eq!(starts, 2);
        let states: Vec<_> = (fold.records().iter())
            .map(|r| {
                (
                    r.cli_ref.as_deref(),
                    r.mode,
                    r.state,
                    r.tokens,
                    r.tool_calls,
                )
            })
            .collect();
        assert_eq!(
            states,
            [
                (
                    Some(NOTES_SESSION),
                    SubRunMode::Background,
                    SubRunState::EndNotReported,
                    None,
                    None,
                ),
                (
                    Some(COUNT_SESSION),
                    SubRunMode::Background,
                    SubRunState::EndNotReported,
                    None,
                    None,
                ),
            ]
        );
        let declared = registry().sub_agent_token_accounting(&HarnessId::new("OpenCode"));
        assert_eq!(declared, SubAgentTokenAccounting::AddedSeparately);
        let reconciled = reconcile_sub_agent_usage(declared, fold.records(), fold.omitted(), "");
        assert!(reconciled.add.is_empty());
        assert_eq!(
            (
                reconciled.usage.accounting,
                reconciled.usage.sub_agents,
                reconciled.usage.reported,
                reconciled.usage.tokens,
            ),
            (SubAgentTokenAccounting::NotReported, 2, 0, None)
        );
    }

    #[test]
    fn the_recorded_exports_link_child_sessions_fill_activity_and_tokens_and_reconcile_every_token_once()
     {
        let cmd_notes = OpenCodeHarness.sub_agent_export_command(NOTES_SESSION);
        assert_eq!(
            cmd_notes
                .as_ref()
                .map(|c| (c.program.as_str(), c.args.as_slice())),
            Some((
                "opencode",
                &[
                    "session".to_owned(),
                    "export".to_owned(),
                    NOTES_SESSION.to_owned(),
                ][..]
            ))
        );

        // Parent export has no `parentID`, so child export parsers reject it; mismatched session
        // ids, timeouts and non-zero exits also yield nothing.
        assert!(parse_opencode_child_session_export(PARENT_EXPORT, Some(RUN_SESSION)).is_empty());
        assert_eq!(parse_opencode_child_session_tokens(PARENT_EXPORT), None);
        assert!(
            OpenCodeHarness
                .parse_sub_agent_export(COUNT_SESSION, Some(RUN_SESSION), &ok_output(CHILD_2))
                .is_empty()
        );
        assert!(
            OpenCodeHarness
                .parse_sub_agent_export(
                    NOTES_SESSION,
                    Some(RUN_SESSION),
                    &HarnessCommandOutput {
                        exit_code: Some(1),
                        ..ok_output(CHILD_2)
                    }
                )
                .is_empty()
        );
        assert!(
            OpenCodeHarness
                .parse_sub_agent_export(
                    NOTES_SESSION,
                    Some(RUN_SESSION),
                    &HarnessCommandOutput {
                        timed_out: true,
                        ..ok_output(CHILD_2)
                    }
                )
                .is_empty()
        );

        let notes_events = OpenCodeHarness.parse_sub_agent_export(
            NOTES_SESSION,
            Some(RUN_SESSION),
            &ok_output(CHILD_2),
        );
        let count_events = OpenCodeHarness.parse_sub_agent_export(
            COUNT_SESSION,
            Some(RUN_SESSION),
            &ok_output(CHILD_1),
        );

        // `Activity` carries no partial `Usage`: `Ended.tokens` is the single truth.
        for events in [&notes_events, &count_events] {
            assert!(!events.iter().any(|ev| matches!(
                ev,
                SubAgentStreamEvent::Activity {
                    event: HarnessStreamEvent::Usage { .. },
                    ..
                }
            )));
        }

        let notes_described: Vec<String> = notes_events.iter().map(describe_event).collect();
        assert_eq!(
            notes_described,
            [
                "notes started parent=None kind=Some(\"explore\") task=Some(\"Read notes.txt\") mode=None model=Some(\"big-pickle\")",
                "notes reasoning **Following instructions**",
                "notes call read Some(\"78ac00b1-1b89-49be-ac48-cb6ee176f8fa\")",
                "notes result read true Some(\"78ac00b1-1b89-49be-ac48-cb6ee176f8fa\")",
                "notes call shell Some(\"881a7c9f-9c73-4307-9553-00cfa47bef60\")",
                "notes result shell true Some(\"881a7c9f-9c73-4307-9553-00cfa47bef60\")",
                "notes reasoning **Reading the file**",
                "notes text \"first line of the notes\"",
                "notes ended ok=Some(true) in=Some(891) out=Some(45) cached=Some(2048) reasoning=Some(109) result=Some(\"first line of the notes\")",
            ]
        );

        let count_described: Vec<String> = count_events.iter().map(describe_event).collect();
        assert_eq!(
            count_described,
            [
                "count started parent=None kind=Some(\"explore\") task=Some(\"Count files\") mode=None model=Some(\"big-pickle\")",
                "count reasoning **Counting files in directory**",
                "count call shell Some(\"3d1ae536-5ed6-4cad-8a0c-dc8f1a9d93d9\")",
                "count result shell true Some(\"3d1ae536-5ed6-4cad-8a0c-dc8f1a9d93d9\")",
                "count reasoning **Clarifying the command output**",
                "count text \"3\"",
                "count ended ok=Some(true) in=Some(888) out=Some(41) cached=Some(2048) reasoning=Some(399) result=Some(\"3\")",
            ]
        );

        let notes_tokens = SubRunTokens {
            input_tokens: Some(891),
            output_tokens: Some(45),
            cached_input_tokens: Some(2048),
            cache_write_tokens: Some(0),
            reasoning_tokens: Some(109),
            total_tokens: None,
            cost_usd: Some(0.0),
        };
        let count_tokens = SubRunTokens {
            input_tokens: Some(888),
            output_tokens: Some(41),
            cached_input_tokens: Some(2048),
            cache_write_tokens: Some(0),
            reasoning_tokens: Some(399),
            total_tokens: None,
            cost_usd: Some(0.0),
        };
        assert_eq!(
            parse_opencode_child_session_tokens(CHILD_2),
            Some(notes_tokens)
        );
        assert_eq!(
            parse_opencode_child_session_tokens(CHILD_1),
            Some(count_tokens)
        );

        let all_events = FIRST
            .lines()
            .flat_map(sub_events)
            .chain(notes_events)
            .chain(count_events);
        let (fold, starts) = fold_events(all_events, false);
        assert_eq!(starts, 2);

        let [notes, count] = fold.records() else {
            panic!("expected 2 records, got {:?}", fold.records());
        };
        assert_eq!(
            (
                notes.cli_ref.as_deref(),
                notes.depth,
                &notes.parent_sub_run_id,
                notes.kind.as_deref(),
                notes.task.as_deref(),
                notes.model.as_deref(),
                notes.mode,
                notes.state,
                notes.tool_calls,
                notes.result.as_deref(),
                notes.tokens,
            ),
            (
                Some(NOTES_SESSION),
                1,
                &None,
                Some("explore"),
                Some("Read notes.txt"),
                Some("big-pickle"),
                SubRunMode::Background,
                SubRunState::Done,
                Some(2),
                Some("first line of the notes"),
                Some(notes_tokens),
            )
        );
        assert_eq!(
            (
                count.cli_ref.as_deref(),
                count.depth,
                &count.parent_sub_run_id,
                count.kind.as_deref(),
                count.task.as_deref(),
                count.model.as_deref(),
                count.mode,
                count.state,
                count.tool_calls,
                count.result.as_deref(),
                count.tokens,
            ),
            (
                Some(COUNT_SESSION),
                1,
                &None,
                Some("explore"),
                Some("Count files"),
                Some("big-pickle"),
                SubRunMode::Background,
                SubRunState::Done,
                Some(1),
                Some("3"),
                Some(count_tokens),
            )
        );

        // Compare `opencode-first.stdout.jsonl` and `opencode-session-export-parent.json` against
        // both child exports: parent assistant messages sum to (4305, 198, 21504), `parent.info`
        // has `cache.read == 21504` (and `4937` in / `213` out including its title call), while
        // the two children used `891 + 888 = 1779` in, `45 + 41 = 86` out, and `2048 + 2048 =
        // 4096` cache read — proving the parent leaves out child tokens.
        let parent_json: Value = serde_json::from_str(PARENT_EXPORT).unwrap_or_default();
        let parent_msgs: Vec<&Value> = parent_json["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["type"] == "assistant")
            .collect();
        assert_eq!(parent_msgs.len(), 3);
        let sum_msgs = |field: &str| -> u64 {
            parent_msgs
                .iter()
                .filter_map(|m| m["tokens"][field].as_u64())
                .sum()
        };
        let sum_cache_read: u64 = parent_msgs
            .iter()
            .filter_map(|m| m["tokens"]["cache"]["read"].as_u64())
            .sum();
        assert_eq!(
            (sum_msgs("input"), sum_msgs("output"), sum_cache_read),
            (4305, 198, 21504)
        );
        assert_eq!(
            parent_json["info"]["tokens"]["cache"]["read"].as_u64(),
            Some(21504)
        );

        // Reconciling under `AddedSeparately` adds each child once so every token across the
        // parent stream and both child sessions is counted once.
        let declared = registry().sub_agent_token_accounting(&HarnessId::new("OpenCode"));
        assert_eq!(declared, SubAgentTokenAccounting::AddedSeparately);
        let reconciled = reconcile_sub_agent_usage(declared, fold.records(), fold.omitted(), "");
        assert_eq!(
            reconciled.usage.accounting,
            SubAgentTokenAccounting::AddedSeparately
        );
        assert_eq!(
            (reconciled.usage.sub_agents, reconciled.usage.reported),
            (2, 2)
        );
        assert_eq!(
            reconciled.usage.tokens,
            Some(SubRunTokens {
                input_tokens: Some(1779),
                output_tokens: Some(86),
                cached_input_tokens: Some(4096),
                cache_write_tokens: Some(0),
                reasoning_tokens: Some(508),
                total_tokens: None,
                cost_usd: Some(0.0),
            })
        );
        assert_eq!(reconciled.add.len(), 2);
        assert!(reconciled.add.iter().all(|m| m.model == "big-pickle"));
        let added_in: u64 = reconciled.add.iter().map(|m| m.usage.input_tokens).sum();
        let added_out: u64 = reconciled.add.iter().map(|m| m.usage.output_tokens).sum();
        let added_cached: u64 = reconciled.add.iter().map(|m| m.cached_input_tokens).sum();
        assert_eq!(
            (4305 + added_in, 198 + added_out, 21504 + added_cached),
            (4305 + 891 + 888, 198 + 45 + 41, 21504 + 2048 + 2048)
        );
    }

    #[test]
    fn d058_refuses_unsafe_session_ids_and_missing_tokens_stay_none_never_zero_and_nested_children_link_depths()
     {
        assert_eq!(
            validate_opencode_session_id(NOTES_SESSION),
            Some(NOTES_SESSION)
        );
        for unsafe_id in [
            "",
            "-s",
            "--help",
            "--format=json",
            " ses_1",
            "ses_1 ",
            "ses 1",
            "ses\t1",
            "ses\n1",
            "ses\0",
            "ses_\u{03c0}",
        ] {
            assert_eq!(
                validate_opencode_session_id(unsafe_id),
                None,
                "{unsafe_id:?}"
            );
            assert_eq!(
                OpenCodeHarness.sub_agent_export_command(unsafe_id),
                None,
                "{unsafe_id:?}"
            );
        }

        // Malformed or flag-like sessionIDs on the stream emit nothing.
        let started = line(FIRST, 2);
        for odd in [
            "not json".to_owned(),
            String::new(),
            started.get(..60).unwrap_or_default().to_owned(),
            started.replace(NOTES_SESSION, "--help"),
            started.replace(&format!("\"{NOTES_SESSION}\""), "7"),
        ] {
            assert!(sub_events(&odd).is_empty(), "{odd}");
        }

        // A follow-up `subagent` call carrying `input.sessionID` emits `Activity`, and a
        // synchronously completed or failed `subagent` call emits `Ended`.
        let followup = started.replacen(
            "\"input\":{",
            &format!("\"input\":{{\"sessionID\":\"{NOTES_SESSION}\","),
            1,
        );
        assert!(matches!(
            &sub_events(&followup)[..],
            [SubAgentStreamEvent::Activity { cli_ref, .. }] if cli_ref == NOTES_SESSION
        ));
        let sync_done = started.replacen("\"status\":\"running\"", "\"status\":\"completed\"", 1);
        assert!(matches!(
            &sub_events(&sync_done)[..],
            [
                SubAgentStreamEvent::Started(SubAgentStart {
                    mode: Some(SubRunMode::Sync),
                    ..
                }),
                SubAgentStreamEvent::Ended(SubAgentEnd { ok: Some(true), .. }),
            ]
        ));
        let failed = started.replacen("\"status\":\"running\"", "\"status\":\"failed\"", 1);
        assert!(matches!(
            &sub_events(&failed)[..],
            [
                SubAgentStreamEvent::Started(_),
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    ok: Some(false),
                    ..
                }),
            ]
        ));

        // Unreported counts stay `None`, never `0`.
        let mut without_tokens: Value = serde_json::from_str(CHILD_2).unwrap_or_default();
        if let Some(info) = without_tokens["info"].as_object_mut() {
            info.remove("tokens");
        }
        let stripped = without_tokens.to_string();
        assert_eq!(parse_opencode_child_session_tokens(&stripped), None);
        let stripped_events = parse_opencode_child_session_export(&stripped, Some(RUN_SESSION));
        let ended = stripped_events.iter().find_map(|ev| match ev {
            SubAgentStreamEvent::Ended(e) => Some(e),
            SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Activity { .. } => None,
        });
        assert_eq!(
            ended.map(|e| (e.ok, e.result.as_deref(), e.tokens)),
            Some((Some(true), Some("first line of the notes"), None))
        );
        assert_eq!(
            opencode_sub_run_tokens(&serde_json::Map::new(), Some(0.0)),
            None
        );
        let partial: serde_json::Map<String, Value> =
            serde_json::from_str(r#"{"output":16}"#).unwrap_or_default();
        assert_eq!(
            opencode_sub_run_tokens(&partial, None),
            Some(SubRunTokens {
                output_tokens: Some(16),
                ..SubRunTokens::default()
            })
        );

        // A depth-2 child export (`info.parentID == NOTES_SESSION`) links under its depth-1
        // parent sub-agent and reconciles without double counting.
        let nested_child = CHILD_1.replacen(
            &format!("\"parentID\": \"{RUN_SESSION}\""),
            &format!("\"parentID\": \"{NOTES_SESSION}\""),
            1,
        );
        let (nested_fold, _) = fold_events(
            parse_opencode_child_session_export(CHILD_2, Some(RUN_SESSION))
                .into_iter()
                .chain(parse_opencode_child_session_export(
                    &nested_child,
                    Some(RUN_SESSION),
                )),
            false,
        );
        let [depth1, depth2] = nested_fold.records() else {
            panic!("expected 2 records");
        };
        assert_eq!((depth1.depth, &depth1.parent_sub_run_id), (1, &None));
        assert_eq!(
            (depth2.depth, depth2.parent_sub_run_id.as_ref()),
            (2, Some(&depth1.id))
        );
        let reconciled = reconcile_sub_agent_usage(
            SubAgentTokenAccounting::AddedSeparately,
            nested_fold.records(),
            nested_fold.omitted(),
            "",
        );
        assert_eq!(
            reconciled.usage.tokens.and_then(|t| t.input_tokens),
            Some(891 + 888)
        );

        // Descriptor pins `2.6.7` and offers no `sub_agents` switch (`invocation.sub_agents`
        // changes nothing on `build_invocation`).
        let file: HarnessDefinitionFile =
            serde_json::from_str(include_str!("../../../definitions/harnesses/OpenCode.json"))
                .unwrap_or_else(|e| panic!("OpenCode.json: {e}"));
        assert_eq!(file.checked_versions.as_deref(), Some("2.6.7"));
        assert!(OpenCodeHarness.reports_sub_agents());
        let offers = OpenCodeHarness.harness_capabilities().sub_agents;
        assert!(!offers);
        for setting in [Some(false), Some(true), None] {
            assert_eq!(invocation_sub_agents(setting, offers), None, "{setting:?}");
        }
        let mut inv = AgentInvocation {
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            },
            ..preview_invocation(None, None, String::new(), "Go".to_owned())
        };
        let unset = OpenCodeHarness.build_invocation(&inv).args;
        inv.sub_agents = Some(false);
        assert_eq!(OpenCodeHarness.build_invocation(&inv).args, unset);
    }
}

/// INSIDE-04: a class reads sub-agents only from a recording of its CLI that a test here reads,
/// and every class without a reader says its CLI reports none.
mod every_class {
    use std::path::Path;

    use flow_contracts::{
        HarnessDefinitionFile, HarnessRegistry, StreamSource, SubAgentTokenAccounting,
    };
    use flow_harnesses::DefaultHarnessRegistry;

    const THIS_FILE: &str = include_str!("subagent_parsers.rs");

    /// Every file of a folder of the repository: (name, text).
    fn files(dir: &str) -> Vec<(String, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(dir);
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let mut files: Vec<(String, String)> = (entries.flatten())
            .filter_map(|entry| {
                let path = entry.path();
                let text = std::fs::read_to_string(&path).ok()?;
                Some((path.file_name()?.to_str()?.to_owned(), text))
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn a_class_reports_sub_agents_only_with_a_recording_and_otherwise_none() {
        let definitions: Vec<HarnessDefinitionFile> = (files("definitions/harnesses").iter())
            .map(|(name, text)| {
                serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"))
            })
            .collect();
        let registry = DefaultHarnessRegistry::new(definitions);
        let recordings = files("tests/fixtures/subagents");
        assert!(registry.all().len() >= 6 && recordings.len() >= 10);
        for harness in registry.all() {
            let id = harness.harness_id();
            let own = format!("{}-", harness.binary_name());
            let reads = |name: &String, text: &String, mine: bool| {
                name.starts_with(&own) == mine
                    && (text.lines()).any(|l| {
                        !harness
                            .parse_sub_agent_line(l, StreamSource::Stdout)
                            .is_empty()
                    })
            };
            let reads_own = recordings
                .iter()
                .any(|(name, text)| reads(name, text, true));
            assert_eq!(harness.reports_sub_agents(), reads_own, "{id}");
            if harness.reports_sub_agents() {
                assert!(
                    THIS_FILE.contains(&format!("fixtures/subagents/{own}")),
                    "{id}"
                );
            } else {
                assert!(
                    !recordings
                        .iter()
                        .any(|(name, text)| reads(name, text, false)),
                    "{id}"
                );
                assert_eq!(
                    registry.sub_agent_token_accounting(&id),
                    SubAgentTokenAccounting::NotReported,
                    "{id}"
                );
            }
        }
    }

    /// UIFIX-MULTI: a CLI with sub-agents of its own is asked for them in one English sentence or
    /// two, in its own words, ending the same way; Pi and Hermes have no way. The registry serves
    /// the class's way as the CLI's `multi_agent`.
    #[test]
    fn a_class_with_sub_agents_of_its_own_says_how_to_split_a_task_between_them() {
        let definitions: Vec<HarnessDefinitionFile> = (files("definitions/harnesses").iter())
            .map(|(name, text)| {
                serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"))
            })
            .collect();
        let registry = DefaultHarnessRegistry::new(definitions);
        let own_words = [
            ("ClaudeCode", "in parallel using separate subagents"),
            ("Codex", "Spawn one agent per point, wait for all of them"),
            ("Antigravity", "with your invoke_subagent tool"),
            ("OpenCode", "general subagent with the subagent tool"),
        ];
        assert!(registry.all().len() >= 6);
        for harness in registry.all() {
            let id = harness.harness_id();
            let way = harness.multi_agent_way();
            let served = registry.descriptor(&id).map(|d| d.multi_agent);
            assert_eq!(served, Some(way.clone()), "{id}");
            let words = own_words.iter().find(|(cli, _)| *cli == id.as_str());
            let Some((_, words)) = words else {
                assert_eq!(way, None, "{id}");
                continue;
            };
            let line = way.map_or_default(|w| w.prompt_line);
            assert!(line.contains(words), "{id}: {line}");
            assert!(
                line.ends_with("wait for all of them and combine their results."),
                "{id}: {line}"
            );
            assert!(
                line.is_ascii() && !line.contains('\n') && !line.contains('/'),
                "{id}: {line}"
            );
            assert!(line.matches(". ").count() <= 1, "{id}: {line}");
        }
    }
}

/// Bug 45: only Antigravity marks where its messages end. Every other class's recorded answer is
/// handed in as it was, byte for byte, progress notes included where its CLI joins them.
mod answers {
    use flow_contracts::{CliHarnessBackend, HarnessStreamEvent, StreamSource};
    use flow_harnesses::{
        ClaudeCodeHarness, CodexHarness, HermesHarness, OpenCodeHarness, PiHarness,
        runner::StreamSummary,
    };

    #[test]
    fn no_other_class_marks_messages_and_their_recorded_answers_are_unchanged() {
        let cases: [(&dyn CliHarnessBackend, &str, Option<&str>); 9] = [
            (
                &ClaudeCodeHarness,
                include_str!("../../../tests/fixtures/subagents/claude-first.stdout.jsonl"),
                Some("done, first line of the notes, 3"),
            ),
            (
                &CodexHarness,
                include_str!("../../../tests/fixtures/subagents/codex-first.stdout.jsonl"),
                Some(
                    "I\u{2019}ll start both agents, run the command, and wait for all three \
                     results.\ndone, first line of the notes, 3",
                ),
            ),
            (
                &OpenCodeHarness,
                include_str!("../../../tests/fixtures/subagents/opencode-first.stdout.jsonl"),
                Some(
                    "Started two background sub-agents (one to read `notes.txt`, one to count \
                     visible files). Waiting for the second sub-agent result to finish.\ndone, \
                     first line of the notes, 3",
                ),
            ),
            (
                &PiHarness,
                include_str!("../../../tests/fixtures/subagents/pi-first.stdout.jsonl"),
                Some("done, first line of the notes, 3"),
            ),
            (
                &ClaudeCodeHarness,
                include_str!("../../../tests/fixtures/streams/claude.jsonl"),
                None,
            ),
            (
                &CodexHarness,
                include_str!("../../../tests/fixtures/streams/codex.jsonl"),
                None,
            ),
            (
                &OpenCodeHarness,
                include_str!("../../../tests/fixtures/streams/opencode.jsonl"),
                None,
            ),
            (
                &PiHarness,
                include_str!("../../../tests/fixtures/streams/pi.jsonl"),
                None,
            ),
            (
                &HermesHarness,
                include_str!("../../../tests/fixtures/streams/hermes.txt"),
                None,
            ),
        ];
        for (class, stream, answer) in cases {
            let name = class.class_name();
            let mut summary = StreamSummary::default();
            for line in stream.lines() {
                let events = class.parse_stream_line(line, StreamSource::Stdout);
                assert!(
                    !events.contains(&HarnessStreamEvent::MessageEnded),
                    "{name}"
                );
                summary.fold_events(StreamSource::Stdout, events);
            }
            if let Some(answer) = answer {
                assert_eq!(summary.text, answer, "{name}");
            }
        }
    }
}
