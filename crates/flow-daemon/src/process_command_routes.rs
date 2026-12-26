#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `POST /api/invocations/{id}/processes/command`: the full command line of ONE kept process of
//! a run, read from the system at the moment it is asked for (INSIDE-05C), masked here, answered
//! and forgotten. It is a POST because a read reaches into another process; no GET reads one.
//!
//! - The process is named by its stored row of that invocation (`pid` with `first_seen_utc_ms`);
//!   the start token is the row's, never the request's. A row that ended (`ended_by` set), a row
//!   of another invocation, a row without a start token and a pid that names another process now
//!   answer 404 with one sentence, and nothing is read. Pid 0, pid 1 and the daemon's own pid
//!   answer 403; Linux, Windows and a read that met the environment answer 422.
//! - Nothing is kept: no store write, no event, no log field (every error is a fixed sentence),
//!   `Cache-Control: no-store`. The unmasked line is consumed by its mask and zeroed at once.
//! - One read at a time per invocation and per pid (429 otherwise), given up after 2 s.
//!
//! The mask is this module's (the read itself hides only the values of trailing `NAME=value`
//! arguments). Per argument: the values of the daemon's own key variables (read for that
//! argument, compared, dropped) and live run tickets; everything after the `=` of a key-named
//! `NAME=value` anywhere inside it; URL passwords; every word the secret scan of
//! `definitions/secret-patterns.json` flags; then the whole argument when the scan still flags
//! it. Across arguments: the one after a key-named option (`--token`, `--password`, `--api-key`,
//! ...) is hidden whole, and on a cut line the last word of the last argument is hidden (a key
//! cut at the bound has lost its shape).

use std::{
    collections::BTreeSet,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::{ProcessCommandLineRequest, ProcessCommandLineResponse, RunProcessRecord};
use flow_engine::collect_secret_pattern_hits;
use flow_harnesses::platform::{
    COMMAND_LINE_HIDDEN_VALUE as HIDDEN, CommandLineUnavailable, read_process_command_line,
};

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    tool_service::AgentToolService,
    workspace_stores::WorkspaceLookup,
};

const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// A shorter value of a key variable is not searched for (it would hide common text).
const NEEDLE_MIN_BYTES: usize = 8;
/// The endings of a name that are tried as key names (a name glued after other text).
const KEY_NAME_TAIL_MAX: usize = 64;
/// A value the scan's value rule flags (16 key bytes or more, a digit) that has no key shape.
const PROBE: &str = "Zq9xV2mK7pL4wR8tY6uB";

const UNKNOWN: &str = "This run has no such process.";
const ENDED: &str = "This process has ended.";
const NO_TOKEN: &str = "This process cannot be told from a later one, so its command is not read.";
const BUSY: &str = "The command of this process is being read already.";
const REFUSED: &str = "The command of this process is never shown.";
const NOT_AVAILABLE: &str = "The command of this process cannot be shown here.";
const TIMED_OUT: &str = "The command of this process could not be read in time.";

pub fn process_command_router() -> Router<AppState> {
    Router::new().route(
        "/invocations/{id}/processes/command",
        post(post_process_command),
    )
}

async fn post_process_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<ProcessCommandLineRequest>,
) -> Response {
    let answer = read_masked(&state, &id, request).await;
    ([(header::CACHE_CONTROL, "no-store")], answer).into_response()
}

fn refusal(status: StatusCode, sentence: &str) -> Response {
    Spec002ApiError::new(status, sentence, Vec::new()).into_response()
}

async fn read_masked(
    state: &AppState,
    id: &str,
    request: ProcessCommandLineRequest,
) -> Result<Json<ProcessCommandLineResponse>, Response> {
    let row = kept_row(state, id, request).await?;
    if row.ended_by.is_some() {
        return Err(refusal(StatusCode::NOT_FOUND, ENDED));
    }
    let Some(token) = row.start_token.filter(|token| !token.is_empty()) else {
        return Err(refusal(StatusCode::NOT_FOUND, NO_TOKEN));
    };
    let _slot =
        ReadSlot::take(id, row.pid).ok_or_else(|| refusal(StatusCode::TOO_MANY_REQUESTS, BUSY))?;
    let line = read_process_command_line(row.pid, &token, READ_TIMEOUT)
        .await
        .map_err(unavailable)?;
    let mut masked = line.into_masked(live_mask(&state.tool_service));
    if masked.cut {
        hide_cut_tail(&mut masked.arguments);
    }
    Ok(Json(ProcessCommandLineResponse {
        arguments: masked.arguments,
        cut: masked.cut,
        more: masked.more,
    }))
}

/// The stored row of `id` named by the request, in the first known store that holds rows of
/// `id`. Stores are opened as `lookup` opens them (read-only); nothing is written.
async fn kept_row(
    state: &AppState,
    id: &str,
    request: ProcessCommandLineRequest,
) -> Result<RunProcessRecord, Response> {
    let failed = |err: DaemonError| err.into_response();
    let workspaces = (state.db.list_workspaces().await)
        .map_err(|err| failed(DaemonError::Database(err.to_string())))?;
    for entry in workspaces {
        let lookup = state.workspaces.lookup(&entry.root_path).await;
        let WorkspaceLookup::Open(store) = lookup.map_err(failed)? else {
            continue;
        };
        let rows = store.db().list_run_processes(id).await.map_err(failed)?;
        if !rows.is_empty() {
            let pid = request.pid;
            return rows
                .into_iter()
                .find(|row| row.pid == pid && row.first_seen_utc_ms == request.first_seen_utc_ms)
                .ok_or_else(|| refusal(StatusCode::NOT_FOUND, UNKNOWN));
        }
    }
    Err(refusal(StatusCode::NOT_FOUND, UNKNOWN))
}

fn unavailable(why: CommandLineUnavailable) -> Response {
    let (status, sentence) = match why {
        CommandLineUnavailable::Ended => (StatusCode::NOT_FOUND, ENDED),
        CommandLineUnavailable::NotAvailable => (StatusCode::UNPROCESSABLE_ENTITY, NOT_AVAILABLE),
        CommandLineUnavailable::TimedOut => (StatusCode::SERVICE_UNAVAILABLE, TIMED_OUT),
        CommandLineUnavailable::Refused => (StatusCode::FORBIDDEN, REFUSED),
    };
    refusal(status, sentence)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ReadKey {
    Invocation(String),
    Process(u32),
}

/// The reads under way, by invocation and by pid. A timed-out read frees its slot although its
/// blocking thread may still finish the read (it returns within a millisecond on macOS).
static READS: Mutex<BTreeSet<ReadKey>> = Mutex::new(BTreeSet::new());

/// One read under way; dropping it frees its invocation and its pid.
struct ReadSlot([ReadKey; 2]);

impl ReadSlot {
    fn take(invocation: &str, pid: u32) -> Option<Self> {
        let keys = [
            ReadKey::Invocation(invocation.to_owned()),
            ReadKey::Process(pid),
        ];
        let mut reads = READS.lock().unwrap_or_else(PoisonError::into_inner);
        if keys.iter().any(|key| reads.contains(key)) {
            return None;
        }
        reads.extend(keys.iter().cloned());
        Some(Self(keys))
    }
}

impl Drop for ReadSlot {
    fn drop(&mut self) {
        let mut reads = READS.lock().unwrap_or_else(PoisonError::into_inner);
        self.0.iter().for_each(|key| {
            reads.remove(key);
        });
    }
}

const fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// Pure over the shared scan. Whether `name` (letters, digits, `_`, `-`; any case) names a key:
/// the scan flags `NAME=<value>` for it or for one of its endings, so a name glued after other
/// text (`jsOPENAI_API_KEY`) and an option (`--api-key`) count too. A scan that cannot load its
/// patterns flags everything, so every name counts.
fn is_key_name(name: &str) -> bool {
    let name: String = name
        .chars()
        .map(|c| {
            if c == '-' {
                '_'
            } else {
                c.to_ascii_uppercase()
            }
        })
        .collect();
    let from = name.len().saturating_sub(KEY_NAME_TAIL_MAX);
    (from..name.len()).any(|at| {
        name.get(at..)
            .is_some_and(|tail| !collect_secret_pattern_hits(&format!("{tail}={PROBE}")).is_empty())
    })
}

/// Pure. `-name` or `--name` alone (no `=`) with a key's name: its value is the next argument.
fn is_key_option(argument: &str) -> bool {
    let name = argument.trim_start_matches('-');
    name.len() < argument.len()
        && !name.is_empty()
        && name.bytes().all(is_name_byte)
        && is_key_name(name)
}

/// Pure. `argument` up to and with the `=` of its first key-named `NAME=value` (anywhere in it),
/// then [`HIDDEN`]: the value and everything after it never show.
fn hide_key_values(argument: &str) -> String {
    let bytes = argument.as_bytes();
    let hit = (0..bytes.len())
        .filter(|&at| bytes.get(at) == Some(&b'='))
        .find(|&at| {
            let before = bytes.get(..at).unwrap_or_default();
            let start = before
                .iter()
                .rposition(|&b| !is_name_byte(b))
                .map_or(0, |p| p + 1);
            start < at && argument.get(start..at).is_some_and(is_key_name)
        });
    match hit.and_then(|at| argument.get(..=at)) {
        Some(head) => format!("{head}{HIDDEN}"),
        None => argument.to_owned(),
    }
}

/// Pure. The password of every `scheme://user:password@host` in `text` becomes [`HIDDEN`].
fn hide_url_passwords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let (authority, after) =
            tail.split_at(tail.find(['/', '?', '#', ' ']).unwrap_or(tail.len()));
        let user = authority.rfind('@').and_then(|amp| {
            let colon = authority.get(..amp)?.find(':')?;
            Some((authority.get(..=colon)?, authority.get(amp..)?))
        });
        match user {
            Some((name, host)) => out.extend([name, HIDDEN, host]),
            None => out.push_str(authority),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Pure over `is_ticket`. Every word (a run of letters, digits, `_` and `-`) that the secret scan
/// flags (a key shape) or that `is_ticket` knows becomes [`HIDDEN`].
fn hide_key_words(text: &str, is_ticket: &impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        let (word, tail) = rest.split_at(end.unwrap_or(rest.len()));
        let secret =
            !word.is_empty() && (!collect_secret_pattern_hits(word).is_empty() || is_ticket(word));
        out.push_str(if secret { HIDDEN } else { word });
        let mut chars = tail.chars();
        out.extend(chars.next());
        rest = chars.as_str();
    }
    out
}

/// The rules of one argument, in order (see the module doc). `key_values` are the values of the
/// daemon's key variables at this moment; the caller drops them right after.
fn mask_argument(
    argument: &str,
    key_values: &[String],
    is_ticket: &impl Fn(&str) -> bool,
) -> String {
    let mut text = argument.to_owned();
    for value in key_values.iter().filter(|v| v.len() >= NEEDLE_MIN_BYTES) {
        text = text.replace(value.as_str(), HIDDEN);
    }
    let text = hide_key_words(&hide_url_passwords(&hide_key_values(&text)), is_ticket);
    if collect_secret_pattern_hits(&text).is_empty() {
        text
    } else {
        HIDDEN.to_owned()
    }
}

/// The mask of one command line, called once per argument in order (INSIDE-05C's promise): the
/// argument after a key-named option is hidden whole; any other goes through [`mask_argument`]
/// with the values of the variables `key_names` names, read by `value_of` for it alone.
fn command_mask<'a>(
    key_names: Vec<String>,
    value_of: impl Fn(&str) -> Option<String> + 'a,
    is_ticket: impl Fn(&str) -> bool + 'a,
) -> impl FnMut(&str) -> String + 'a {
    let mut after_key_option = false;
    move |argument| {
        if std::mem::replace(&mut after_key_option, is_key_option(argument)) {
            return HIDDEN.to_owned();
        }
        let values: Vec<String> = key_names
            .iter()
            .filter_map(|name| value_of(name.as_str()))
            .collect();
        mask_argument(argument, &values, &is_ticket)
    }
}

/// The mask of a command line read now: the daemon's key variables at this moment, and every
/// live run ticket, a worker's or a coordinator's (a chat reply's).
fn live_mask(tickets: &AgentToolService) -> impl FnMut(&str) -> String + '_ {
    command_mask(
        daemon_key_names(),
        |name| std::env::var(name).ok(),
        |word| tickets.is_live_ticket(word),
    )
}

/// The names (never the values) of the daemon's environment variables that name keys.
fn daemon_key_names() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|name| is_key_name(name))
        .collect()
}

/// Pure. The last word of the last argument (after its last white space) becomes [`HIDDEN`]: the
/// line was cut there.
fn hide_cut_tail(arguments: &mut [String]) {
    if let Some(last) = arguments.last_mut() {
        let body = last.trim_end();
        let kept = body
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(at, c)| at + c.len_utf8());
        last.truncate(kept);
        last.push_str(HIDDEN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(line: &[&str]) -> Vec<String> {
        let value_of =
            |name: &str| (name == "OWN_SERVICE_TOKEN").then(|| "own-value-77d1x".to_owned());
        let is_ticket = |word: &str| word == "ptk_0123456789abcdef";
        let mut mask = command_mask(vec!["OWN_SERVICE_TOKEN".into()], value_of, is_ticket);
        line.iter().map(|&argument| mask(argument)).collect()
    }

    #[test]
    fn every_masked_shape_is_masked_and_plain_arguments_pass() {
        let rows = [
            ("node", "node"),
            ("--port=8080", "--port=8080"),
            ("https://example.com/a?b=c", "https://example.com/a?b=c"),
            ("sk-ant-api03-AbCdEfGhIj0123456789", HIDDEN),
            ("-H x ghp_AbCdEfGhIj0123456789xy y", "-H x … y"),
            ("ctx:jsOPENAI_API_KEY=plain,more", "ctx:jsOPENAI_API_KEY=…"),
            ("GITHUB_TOKEN=short", "GITHUB_TOKEN=…"),
            ("--client-secret=hunter2", "--client-secret=…"),
            (
                "https://deploy:pa55@example.com/r.git",
                "https://deploy:…@example.com/r.git",
            ),
            ("pre own-value-77d1x post", "pre … post"),
            ("ticket:ptk_0123456789abcdef", "ticket:…"),
            ("--token", "--token"),
            ("hunter2", HIDDEN),
            ("--password", "--password"),
            ("hunter3", HIDDEN),
            ("--api-key", "--api-key"),
            ("hunter4", HIDDEN),
            ("Authorization: Bearer abcdefghijklmnop1234", HIDDEN),
            ("-----BEGIN RSA PRIVATE KEY-----MIIEow", HIDDEN),
            ("MONKEY=banana", "MONKEY=banana"),
            ("last", "last"),
        ];
        let line: Vec<&str> = rows.iter().map(|(argument, _)| *argument).collect();
        let want: Vec<&str> = rows.iter().map(|(_, shown)| *shown).collect();
        assert_eq!(masked(&line), want);
    }

    #[test]
    fn a_cut_line_hides_its_last_word_and_key_names_come_from_the_scan() {
        let mut arguments = vec!["a".to_owned(), "say hello sk-ant-api0".to_owned()];
        hide_cut_tail(&mut arguments);
        assert_eq!(arguments, ["a", "say hello …"]);
        let mut one = vec!["sk-ant-api0".to_owned()];
        hide_cut_tail(&mut one);
        assert_eq!(one, [HIDDEN]);
        for (name, key) in [
            ("token", true),
            ("x_api_key", true),
            ("--api-key", true),
            ("jsANTHROPIC_API_KEY", true),
            ("PATH", false),
            ("HOME", false),
            ("--port", false),
        ] {
            assert_eq!(is_key_name(name), key, "{name}");
        }
    }

    #[test]
    fn a_live_worker_or_coordinator_ticket_is_masked_and_a_spent_one_is_not() {
        use flow_contracts::{
            NodeId, OutputContract, RunId, SessionId, ToolGrantSet, session_runtime::InvocationKind,
        };
        let ctx = || crate::tool_service::ToolContext {
            invocation_id: "inv_mask".to_owned(),
            run_id: RunId::new("run_mask"),
            node_id: NodeId::from("n"),
            kind: InvocationKind::Consult,
            session_id: Some(SessionId::new("ses_mask")),
            turn_id: None,
            card_id: None,
            workspace_root: std::path::PathBuf::from("/w"),
            working_dir: std::path::PathBuf::from("/w"),
            asset_worker: None,
            grants: ToolGrantSet::default(),
            output_contract: OutputContract::Any,
        };
        let service = AgentToolService::default();
        let ttl = std::time::Duration::from_secs(60);
        let scope = crate::coordinator_tools::CoordinatorScope::new(
            SessionId::new("ses_mask"),
            None,
            Vec::new(),
            0,
        );
        let reply = service.issue_coordinator(ctx(), scope, ttl);
        let reply = reply.map(|t| t.expose().to_owned()).unwrap_or_default();
        let worker = service.issue(ctx(), ttl);
        let spent = service.issue(ctx(), ttl);
        let spent_raw = spent.expose().to_owned();
        service.revoke(&spent);
        let mut mask = live_mask(&service);
        let line = [
            format!("curl https://h/a?ticket={reply}"),
            format!("--ticket={}", worker.expose()),
            spent_raw.clone(),
        ];
        let shown: Vec<String> = line.iter().map(|a| mask(a)).collect();
        assert_eq!(
            shown,
            [
                "curl https://h/a?ticket=…".to_owned(),
                "--ticket=…".to_owned(),
                spent_raw
            ]
        );
    }

    #[test]
    fn one_read_at_a_time_per_invocation_and_per_pid() {
        let first = ReadSlot::take("inv_slot_a", 4242);
        assert!(first.is_some());
        assert!(
            ReadSlot::take("inv_slot_a", 4243).is_none(),
            "same invocation"
        );
        assert!(ReadSlot::take("inv_slot_b", 4242).is_none(), "same pid");
        drop(first);
        assert!(ReadSlot::take("inv_slot_a", 4242).is_some());
    }
}
