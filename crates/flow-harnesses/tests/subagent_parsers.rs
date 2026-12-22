#![forbid(unsafe_code)]

//! The sub-agent readers of the harness classes, tested on the real output each CLI printed
//! (`tests/fixtures/subagents/`, see its README). One module per CLI. No test starts a CLI.

mod claude {
    use flow_contracts::{
        CliHarnessBackend, HarnessDefinitionFile, HarnessId, HarnessRegistry, HarnessStreamEvent,
        StreamSource, SubAgentEnd, SubAgentStart, SubAgentStreamEvent, SubAgentTokenAccounting,
        SubRunMode, TokenUsage, ToolPermissions, UsageScope,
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
            format!("4 notes started {general} Some(\"Read first line of notes\")"),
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
            calls.extend(events.iter().filter_map(|e| match e {
                HarnessStreamEvent::ToolCall { name, .. } => Some(name.clone()),
                _ => None,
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
            .filter_map(|e| match e {
                HarnessStreamEvent::ToolCall { name, .. } => Some(name),
                _ => None,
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
