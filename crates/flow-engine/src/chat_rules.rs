//! Session chat rules (FTR-CHAT): the id and shape of a session's default thread, the limits a
//! user's message is checked against, and whom a message is for.
//!
//! Pure: no I/O, no clock, no globals. Whom a leading `@` can address comes only from the flow
//! the session was launched with (`Session::launch_snapshot`), never from names in code.

use std::collections::BTreeSet;

use flow_contracts::{
    AgentId, CHAT_ATTACHMENT_MAX_BYTES, CHAT_MESSAGE_MAX_ATTACHMENTS, CHAT_MESSAGE_MAX_CHARS,
    ChatId, ChatLimits, ChatMentionTarget, ChatRoute, ChatThread, DEFAULT_CHAT_ID_PREFIX,
    FlowAgentBindingDef, FlowConfigFile, NodeId, SessionId, SessionLaunchSnapshot,
};
use thiserror::Error;

use crate::session_engine::run_graph::session_run_graph;

/// What the thread switcher shows for a session's default thread.
const DEFAULT_CHAT_TITLE: &str = "Chat";

/// The longest title of a thread, in characters once trimmed.
pub const CHAT_THREAD_TITLE_MAX_CHARS: usize = 80;

/// The id of a session's default thread: [`DEFAULT_CHAT_ID_PREFIX`] and the session's id.
#[must_use]
pub fn default_chat_id(session_id: &SessionId) -> ChatId {
    ChatId(format!("{DEFAULT_CHAT_ID_PREFIX}{session_id}"))
}

/// The session whose default thread `chat_id` is; `None` for any other thread id.
#[must_use]
pub fn session_of_default_chat(chat_id: &ChatId) -> Option<SessionId> {
    chat_id
        .as_str()
        .strip_prefix(DEFAULT_CHAT_ID_PREFIX)
        .filter(|session| !session.is_empty())
        .map(SessionId::from)
}

/// A session's default thread, the same whether it is listed before its first message or stored
/// with it: until then it dates from the session's creation.
#[must_use]
pub fn default_chat_thread(session_id: &SessionId, session_created_at_utc_ms: i64) -> ChatThread {
    ChatThread {
        id: default_chat_id(session_id),
        session_id: session_id.clone(),
        title: DEFAULT_CHAT_TITLE.to_owned(),
        is_default: true,
        created_at_utc_ms: session_created_at_utc_ms,
    }
}

/// The limits of a chat message, as the daemon checks them and the composer shows them.
#[must_use]
pub const fn chat_limits() -> ChatLimits {
    ChatLimits {
        max_chars: CHAT_MESSAGE_MAX_CHARS,
        max_attachments: CHAT_MESSAGE_MAX_ATTACHMENTS,
        max_attachment_bytes: CHAT_ATTACHMENT_MAX_BYTES,
    }
}

/// Why a user's chat message is refused before anything is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ChatInputError {
    #[error("A chat message needs text or a file")]
    Empty,
    #[error(
        "A chat message may have at most {max} characters; this one has {chars}",
        max = CHAT_MESSAGE_MAX_CHARS
    )]
    TooLong { chars: usize },
    #[error(
        "A chat message may carry at most {max} files; this one has {count}",
        max = CHAT_MESSAGE_MAX_ATTACHMENTS
    )]
    TooManyAttachments { count: usize },
    #[error("A chat message must not hold control characters other than line breaks and tabs")]
    ControlCharacters,
    #[error(
        "A thread title may have at most {max} characters; this one has {chars}",
        max = CHAT_THREAD_TITLE_MAX_CHARS
    )]
    TitleTooLong { chars: usize },
    #[error("A thread title must not hold control characters")]
    TitleControlCharacters,
}

impl ChatInputError {
    /// The machine-readable code the API answers with.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Empty => "empty_message",
            Self::TooLong { .. } => "message_too_long",
            Self::TooManyAttachments { .. } => "too_many_attachments",
            Self::ControlCharacters | Self::TitleControlCharacters => "control_characters",
            Self::TitleTooLong { .. } => "title_too_long",
        }
    }

    /// The request field at fault.
    #[must_use]
    pub const fn field(&self) -> &'static str {
        match self {
            Self::Empty | Self::TooLong { .. } | Self::ControlCharacters => "content",
            Self::TooManyAttachments { .. } => "attachments",
            Self::TitleTooLong { .. } | Self::TitleControlCharacters => "title",
        }
    }
}

/// Checks a user's message: text or at least one file (text of only whitespace is no text), at
/// most [`CHAT_MESSAGE_MAX_CHARS`] characters (Unicode scalar values), no control character but
/// line breaks and tabs, and at most [`CHAT_MESSAGE_MAX_ATTACHMENTS`] files. The size of each
/// file is the daemon's check.
///
/// # Errors
/// The first rule the message breaks, in that order.
pub fn validate_chat_message_input(
    content: &str,
    attachment_count: usize,
) -> Result<(), ChatInputError> {
    if attachment_count == 0 && content.trim().is_empty() {
        return Err(ChatInputError::Empty);
    }
    let chars = content.chars().count();
    if exceeds(chars, CHAT_MESSAGE_MAX_CHARS) {
        return Err(ChatInputError::TooLong { chars });
    }
    if has_control_characters(content) {
        return Err(ChatInputError::ControlCharacters);
    }
    if exceeds(attachment_count, CHAT_MESSAGE_MAX_ATTACHMENTS) {
        return Err(ChatInputError::TooManyAttachments {
            count: attachment_count,
        });
    }
    Ok(())
}

/// Whether `text` holds a control character other than a line break or a tab: refused in a
/// message's text and its files' names (a NUL would fail a later CLI argument).
#[must_use]
pub fn has_control_characters(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

const CHAT_SECRET_MARK: &str = "[withheld: it looked like a secret]";
const CHAT_CUT_MARK: &str = "\n\n[Cut here: the rest was too long for the chat.]";
const CHAT_EMPTY_TEXT: &str = "The agent answered with nothing.";
const CHAT_WITHHELD_TEXT: &str = "The answer was withheld: it looked like it held a secret.";

/// An agent's text made fit for the chat: each word in a key's shape (the shapes the event log
/// reads, `definitions/secret-patterns.json`) masked, control, bidi and zero-width characters
/// but line breaks and tabs dropped, cut to [`CHAT_MESSAGE_MAX_CHARS`] with a visible mark,
/// never empty. The whole text is withheld when a line opens a secret block (a private key's
/// lines match no shape) or the shapes cannot be read.
#[must_use]
pub fn scrub_agent_chat_text(text: &str) -> String {
    let hidden = |c: char| {
        matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{feff}')
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}')
            || matches!(c, '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}')
    };
    let kept =
        (text.chars()).filter(|c| (!c.is_control() || matches!(c, '\n' | '\t')) && !hidden(*c));
    let kept: String = kept.collect();
    if crate::has_secret_line_marker(&kept) {
        return CHAT_WITHHELD_TEXT.to_owned();
    }
    let masked = kept.lines().map(mask_line).collect::<Vec<_>>().join("\n");
    if !crate::collect_secret_pattern_hits(&masked).is_empty() {
        return CHAT_WITHHELD_TEXT.to_owned();
    }
    let trimmed = masked.trim();
    let max = usize::try_from(CHAT_MESSAGE_MAX_CHARS).unwrap_or(usize::MAX);
    if trimmed.is_empty() {
        return CHAT_EMPTY_TEXT.to_owned();
    } else if trimmed.chars().count() <= max {
        return trimmed.to_owned();
    }
    let kept = trimmed
        .chars()
        .take(max.saturating_sub(CHAT_CUT_MARK.chars().count()));
    kept.chain(CHAT_CUT_MARK.chars()).collect()
}

/// One line with its secret-shaped words masked; the whole line when a secret spans words.
fn mask_line(line: &str) -> String {
    let secret = |text: &str| !crate::collect_secret_pattern_hits(text).is_empty();
    if !secret(line) {
        return line.to_owned();
    }
    let words = line
        .split(' ')
        .map(|w| if secret(w) { CHAT_SECRET_MARK } else { w });
    let words = words.collect::<Vec<_>>().join(" ");
    if secret(&words) {
        return CHAT_SECRET_MARK.to_owned();
    }
    words
}

/// Checks the title asked for a new thread, trimmed as it is stored: at most
/// [`CHAT_THREAD_TITLE_MAX_CHARS`] characters and no control character at all (one line).
///
/// # Errors
/// [`ChatInputError::TitleTooLong`] or [`ChatInputError::TitleControlCharacters`].
pub fn validate_chat_thread_title(title: &str) -> Result<(), ChatInputError> {
    let title = title.trim();
    let chars = title.chars().count();
    if chars > CHAT_THREAD_TITLE_MAX_CHARS {
        return Err(ChatInputError::TitleTooLong { chars });
    }
    if title.chars().any(char::is_control) {
        return Err(ChatInputError::TitleControlCharacters);
    }
    Ok(())
}

fn exceeds(count: usize, max: u32) -> bool {
    !u32::try_from(count).is_ok_and(|count| count <= max)
}

/// Whom a leading `@` can address in a session of `flow`: every agent node with an agent bound
/// that is not a gate and is not switched off, in file order, named by its label.
#[must_use]
pub fn chat_mention_targets(flow: &FlowConfigFile) -> Vec<ChatMentionTarget> {
    mention_targets(flow, |node| node.enabled != Some(false))
}

/// Whom a leading `@` can address in the session launched as `snap`: the agent nodes with an
/// agent bound that are not gates and that its run starts, in file order. The session decides
/// which nodes are on as its run does ([`session_run_graph`]): the set of switched-off nodes
/// frozen at launch when there is one (a node off in the file may be back on), else the flow's
/// off flags and the session's override switches. A flow that does not compile starts nobody.
#[must_use]
pub fn session_mention_targets(snap: &SessionLaunchSnapshot) -> Vec<ChatMentionTarget> {
    let Ok(graph) = session_run_graph(snap) else {
        return Vec::new();
    };
    let runs: BTreeSet<&NodeId> = graph.nodes.iter().map(|node| &node.id).collect();
    mention_targets(&snap.flow, |node| runs.contains(&node.node_id))
}

fn mention_targets(
    flow: &FlowConfigFile,
    is_on: impl Fn(&FlowAgentBindingDef) -> bool,
) -> Vec<ChatMentionTarget> {
    flow.agents
        .iter()
        .filter(|node| node.gate_role.is_none() && is_on(node))
        .filter_map(|node| {
            node.agent_id.as_ref().map(|agent_id| ChatMentionTarget {
                node_id: node.node_id.clone(),
                name: node.label.clone(),
                agent_id: agent_id.clone(),
            })
        })
        .collect()
}

/// Whom a user's message is for. Only a `@` that comes first (after leading whitespace) is a
/// mention: the text after it must start with a target's name or node id, letter case ignored,
/// and the match must end the text or be followed by a character that is not a letter, digit,
/// `_` or `-`. The longest match wins (a name may hold spaces), then file order. A message that
/// mentions nobody is for `default_responder` (the flow's `default_responder_agent_id`), and so
/// is one whose `@` and first word are followed by `/` or `(` (a package name, a decorator),
/// unless a target's own name goes on past that word.
#[must_use]
pub fn resolve_chat_route(
    content: &str,
    targets: &[ChatMentionTarget],
    default_responder: Option<&AgentId>,
) -> ChatRoute {
    let default = || ChatRoute::DefaultResponder {
        agent_id: default_responder.cloned(),
    };
    let Some(mention) = content.trim_start().strip_prefix('@') else {
        return default();
    };
    let mut best: Option<(&ChatMentionTarget, usize)> = None;
    for target in targets {
        for key in [target.name.trim(), target.node_id.as_str()] {
            if let Some(end) = mention_end(mention, key)
                && best.is_none_or(|(_, best_end)| end > best_end)
            {
                best = Some((target, end));
            }
        }
    }
    // The names are compared first: a target called "UI/UX Designer" is still a mention. The
    // package rule holds only when no name reaches past the first word.
    let word_end = mention.find(|c| !is_word_char(c)).unwrap_or(mention.len());
    let looks_like_code = word_end > 0
        && mention
            .get(word_end..)
            .is_some_and(|rest| rest.starts_with(['/', '(']));
    if looks_like_code && best.is_none_or(|(_, end)| end <= word_end) {
        return default();
    }
    match best {
        Some((target, end)) => {
            // "@Dev: fix it" and "@Dev, fix it" ask "fix it": a `:` or `,` right after the
            // name belongs to the address, not to the question.
            let rest = mention.get(end..).unwrap_or_default();
            let rest = rest.strip_prefix([':', ',']).unwrap_or(rest);
            ChatRoute::DirectConsult {
                node_id: target.node_id.clone(),
                agent_id: target.agent_id.clone(),
                question: rest.trim().to_owned(),
            }
        }
        None => ChatRoute::UnknownMention {
            available_names: targets.iter().map(|target| target.name.clone()).collect(),
        },
    }
}

/// Where `key` ends in `text` when `text` starts with it (letter case ignored) and it ends at a
/// word boundary: a byte offset of the original `text`, taken from `char_indices`, because
/// lower-casing may change how many bytes a character takes.
fn mention_end(text: &str, key: &str) -> Option<usize> {
    let wanted: Vec<char> = key.chars().flat_map(fold_case).collect();
    if wanted.is_empty() {
        return None;
    }
    let mut matched = 0;
    for (offset, ch) in text.char_indices() {
        if matched == wanted.len() {
            return (!is_word_char(ch)).then_some(offset);
        }
        for lower in fold_case(ch) {
            if wanted.get(matched) != Some(&lower) {
                return None;
            }
            matched += 1;
        }
    }
    (matched == wanted.len()).then_some(text.len())
}

/// A character lower-cased; a final sigma counts as a sigma, so `ΟΔΥΣΣΕΥΣ` matches `Οδυσσευς`.
fn fold_case(ch: char) -> impl Iterator<Item = char> {
    ch.to_lowercase()
        .map(|lower| if lower == 'ς' { 'σ' } else { lower })
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '-'
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::NodeId;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn default_thread_id_names_its_session_and_limits_follow_the_constants() {
        let session = SessionId::from("ses_01ABC");
        let thread = default_chat_thread(&session, 42);
        assert_eq!(thread.id.as_str(), "cht_default_ses_01ABC");
        assert_eq!((thread.is_default, thread.created_at_utc_ms), (true, 42));
        assert!(!thread.title.is_empty());
        assert_eq!(session_of_default_chat(&thread.id), Some(session));
        for other in ["cht_01ABC", "cht_default_", ""] {
            assert_eq!(
                session_of_default_chat(&ChatId::from(other)),
                None,
                "{other}"
            );
        }
        let limits = chat_limits();
        assert_eq!(limits.max_chars, CHAT_MESSAGE_MAX_CHARS);
        assert_eq!(limits.max_attachments, CHAT_MESSAGE_MAX_ATTACHMENTS);
        assert_eq!(limits.max_attachment_bytes, CHAT_ATTACHMENT_MAX_BYTES);
    }

    /// An agent's text is stored with its key shapes masked, no control character, at most the
    /// chat's limit with a visible cut, and never empty.
    #[test]
    fn agent_text_is_scrubbed_before_the_chat_stores_it() {
        let key = "ghp_0123456789abcdefghijABCDEFGHIJ";
        let text = format!("Done.\u{1b}[31m Use {key} now\u{7}\n\tnext line\r\n");
        let scrubbed = scrub_agent_chat_text(&text);
        assert_eq!(
            scrubbed,
            format!("Done.[31m Use {CHAT_SECRET_MARK} now\n\tnext line")
        );
        assert!(crate::collect_secret_pattern_hits(&scrubbed).is_empty());
        assert_eq!(scrub_agent_chat_text(" \u{0}\n "), CHAT_EMPTY_TEXT);
        let max = CHAT_MESSAGE_MAX_CHARS as usize;
        let long = scrub_agent_chat_text(&"a".repeat(max + 1));
        assert_eq!(long.chars().count(), max);
        assert!(long.ends_with(CHAT_CUT_MARK));
        let exact = "b".repeat(max);
        assert_eq!(scrub_agent_chat_text(&exact), exact);
        // A private key's lines match no shape: none of the block is kept, nor the text around.
        let pem = "Here:\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n\
                   QyNTUxOQAAACD\n-----END OPENSSH PRIVATE KEY-----\n";
        assert_eq!(scrub_agent_chat_text(pem), CHAT_WITHHELD_TEXT);
        for invisible in ['\u{feff}', '\u{2060}'] {
            let split = pem.replacen("BEGIN", &format!("BEGIN{invisible}"), 1);
            assert_eq!(scrub_agent_chat_text(&split), CHAT_WITHHELD_TEXT);
        }
        // Bidi and zero-width characters go, so none can hide a key or reorder the text.
        let hidden = format!("a\u{202e}b\u{200b}c ghp_\u{feff}{}", &key[4..]);
        assert_eq!(
            scrub_agent_chat_text(&hidden),
            format!("abc {CHAT_SECRET_MARK}")
        );
    }

    /// Acceptance 1 and 4: text or a file, at most 20,000 characters, at most 10 files.
    #[test]
    fn message_input_is_checked_at_its_boundaries() {
        use ChatInputError::{
            ControlCharacters, Empty, TitleControlCharacters, TitleTooLong, TooLong,
            TooManyAttachments,
        };
        let cases: [(String, usize, Option<ChatInputError>); 14] = [
            (String::new(), 0, Some(Empty)),
            (" \n\t".to_owned(), 0, Some(Empty)),
            (String::new(), 1, None),
            ("  ".to_owned(), 10, None),
            ("a".repeat(20_000), 0, None),
            ("a".repeat(20_001), 0, Some(TooLong { chars: 20_001 })),
            // Characters, not bytes: 20,000 two-byte and four-byte characters still fit.
            ("é".repeat(20_000), 0, None),
            ("👋".repeat(20_001), 0, Some(TooLong { chars: 20_001 })),
            ("hi".to_owned(), 10, None),
            ("hi".to_owned(), 11, Some(TooManyAttachments { count: 11 })),
            (String::new(), 11, Some(TooManyAttachments { count: 11 })),
            // Line breaks and tabs are text; any other control character is refused.
            ("one\r\ntwo\tthree\n".to_owned(), 0, None),
            ("a\u{0}b".to_owned(), 0, Some(ControlCharacters)),
            ("bell\u{7}".to_owned(), 1, Some(ControlCharacters)),
        ];
        for (content, files, expected) in cases {
            let label = format!("{} chars, {files} files", content.chars().count());
            assert_eq!(
                validate_chat_message_input(&content, files).err(),
                expected,
                "{label}"
            );
        }
        let codes = [
            Empty,
            TooLong { chars: 1 },
            TooManyAttachments { count: 1 },
            ControlCharacters,
            TitleTooLong { chars: 81 },
            TitleControlCharacters,
        ]
        .map(|err| (err.code(), err.field()));
        assert_eq!(
            codes,
            [
                ("empty_message", "content"),
                ("message_too_long", "content"),
                ("too_many_attachments", "attachments"),
                ("control_characters", "content"),
                ("title_too_long", "title"),
                ("control_characters", "title"),
            ]
        );
        // A thread title: at most 80 characters once trimmed, on one line.
        let titles = [
            (format!("  {}  ", "é".repeat(80)), None),
            ("é".repeat(81), Some(TitleTooLong { chars: 81 })),
            (" Plans \n".to_owned(), None),
            ("Plans\nand more".to_owned(), Some(TitleControlCharacters)),
            ("tab\there".to_owned(), Some(TitleControlCharacters)),
        ];
        for (title, expected) in titles {
            assert_eq!(
                validate_chat_thread_title(&title).err(),
                expected,
                "{title:?}"
            );
        }
    }

    /// Acceptance 2 and 4: a leading mention of a name or node id of the flow as launched, the
    /// longest match first, then file order; anything else goes to the flow's default responder.
    #[test]
    fn mentions_route_by_the_flow_and_the_longest_match() -> TestResult {
        let node = |id: &str, label: &str, extra: serde_json::Value| {
            let mut node = json!({ "node_id": id, "label": label, "agent_id": format!("agt_{id}"),
                "position": { "x": 0.0, "y": 0.0 } });
            for (key, value) in extra.as_object().into_iter().flatten() {
                node[key] = value.clone();
            }
            node
        };
        let mut flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_chat", "name": "Chat", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "end", "label": "End", "position": { "x": 0.0, "y": 0.0 } },
            "turns": [], "inputs": [], "loops": [], "connections": [],
            "default_responder_agent_id": "agt_coordinator",
            "agents": [
                node("qa", "Reviewer", json!({})),
                node("dev", "Dev", json!({})),
                node("lead", "Dev Lead ", json!({})),
                node("twin", "QA", json!({})),
                node("kai", "Kai", json!({})),
                node("iris", "İris", json!({})),
                node("odysseus", "Οδυσσευς", json!({})),
                node("blank", " ", json!({})),
                node("gate", "Gate", json!({ "gate_role": "HumanReview" })),
                node("off", "Off", json!({ "enabled": false })),
                node("bare", "Bare", json!({ "agent_id": null })),
            ],
        }))?;
        let targets = chat_mention_targets(&flow);
        let names = [
            "Reviewer",
            "Dev",
            "Dev Lead ",
            "QA",
            "Kai",
            "İris",
            "Οδυσσευς",
            " ",
        ];
        assert_eq!(
            targets.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            names
        );
        let unknown = || ChatRoute::UnknownMention {
            available_names: names.map(str::to_owned).to_vec(),
        };
        let to = |id: &str, question: &str| ChatRoute::DirectConsult {
            node_id: NodeId::from(id),
            agent_id: AgentId::from(format!("agt_{id}")),
            question: question.to_owned(),
        };
        let default = ChatRoute::DefaultResponder {
            agent_id: Some(AgentId::from("agt_coordinator")),
        };
        let cases = [
            ("@dev lead fix it", to("lead", "fix it")),
            ("@DEV fix it", to("dev", "fix it")),
            ("  @Dev\n", to("dev", "")),
            ("@dev", to("dev", "")),
            ("@Dev: fix it", to("dev", "fix it")),
            ("@dev lead, fix it", to("lead", "fix it")),
            ("@dev :shrug:", to("dev", ":shrug:")),
            ("@developer, hi", unknown()),
            ("@dev-ops hi", unknown()),
            // A node id and another node's name tie: the earlier node wins.
            ("@QA run", to("qa", "run")),
            ("@Kai👋 hi", to("kai", "👋 hi")),
            // Lower-casing changes byte lengths (the Kelvin sign, a dotted capital I).
            ("@\u{212A}AI what?", to("kai", "what?")),
            ("@İRIS status", to("iris", "status")),
            ("@ΟΔΥΣΣΕΥΣ ποτέ", to("odysseus", "ποτέ")),
            ("@", unknown()),
            // A blank label is no name.
            ("@ dev", unknown()),
            ("@Gate approve", unknown()),
            // A package name or a decorator is no mention.
            ("@types/node is broken", default.clone()),
            ("@Component(selector)", default.clone()),
            ("@dev/ops", default.clone()),
            ("@dev (now)", to("dev", "(now)")),
            ("@/x", unknown()),
            ("a@b.c", default.clone()),
            ("hi @dev", default.clone()),
            ("", default.clone()),
        ];
        for (content, expected) in cases {
            let route =
                resolve_chat_route(content, &targets, flow.default_responder_agent_id.as_ref());
            assert_eq!(route, expected, "{content:?}");
        }
        flow.default_responder_agent_id = None;
        let route = resolve_chat_route("hello", &targets, flow.default_responder_agent_id.as_ref());
        assert_eq!(route, ChatRoute::DefaultResponder { agent_id: None });
        Ok(())
    }

    /// A name that itself holds `/` or `(` can be mentioned; a package name or a decorator that
    /// only starts like a target still goes to the default responder.
    #[test]
    fn a_name_with_a_slash_or_a_bracket_can_be_mentioned() {
        let target = |id: &str, name: &str| ChatMentionTarget {
            node_id: NodeId::from(id),
            name: name.to_owned(),
            agent_id: AgentId::from(format!("agt_{id}")),
        };
        let targets = [
            target("ux", "UI/UX Designer"),
            target("be", "Dev(backend)"),
            target("ui", "UI"),
        ];
        let coordinator = AgentId::from("agt_coordinator");
        let to = |id: &str, question: &str| ChatRoute::DirectConsult {
            node_id: NodeId::from(id),
            agent_id: AgentId::from(format!("agt_{id}")),
            question: question.to_owned(),
        };
        let default = ChatRoute::DefaultResponder {
            agent_id: Some(coordinator.clone()),
        };
        let cases = [
            ("@UI/UX Designer look", to("ux", "look")),
            ("@ui/ux designer: look", to("ux", "look")),
            ("@Dev(backend) fix it", to("be", "fix it")),
            ("@UI look", to("ui", "look")),
            // No name reaches past the first word: a package name, a decorator.
            ("@UI/kit is broken", default.clone()),
            ("@Dev(x)", default.clone()),
        ];
        for (content, expected) in cases {
            let route = resolve_chat_route(content, &targets, Some(&coordinator));
            assert_eq!(route, expected, "{content:?}");
        }
    }

    /// Who can be mentioned is decided by the session as its run decides who starts: the set
    /// frozen at launch is exact, else the file's off flags and the session's override switches.
    #[test]
    fn session_mention_targets_follow_the_session_switches() -> TestResult {
        let at = json!({ "x": 0.0, "y": 0.0 });
        let agent = |id: &str, extra: serde_json::Value| {
            let mut node = json!({ "node_id": id, "label": id.to_uppercase(),
                "agent_id": format!("agt_{id}"), "position": at });
            for (key, value) in extra.as_object().into_iter().flatten() {
                node[key] = value.clone();
            }
            node
        };
        let anchor = |id: &str| json!({ "node_id": id, "label": id, "position": at });
        let flow = json!({
            "schema_version": 1, "flow_id": "flw_chat", "name": "Chat", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": anchor("start"), "end_node": anchor("end"),
            "turns": [], "inputs": [], "loops": [], "connections": [],
            "agents": [
                agent("dev", json!({})),
                agent("qa", json!({ "enabled": false })),
                agent("ops", json!({ "overrides": { "enabled": false } })),
                agent("doc", json!({ "override_patch": { "enabled": false } })),
                agent("lead", json!({})),
                agent("gate", json!({ "gate_role": "HumanReview" })),
            ],
        });
        let off = json!([{ "node_id": "lead", "changes": { "enabled": false } }]);
        let cases = [
            // An older session: the file's flags.
            (json!({}), vec!["dev", "lead"]),
            // ...and the session's own override switches on top.
            (json!({ "node_overrides": off }), vec!["dev"]),
            // The launch's set is exact: nodes off in the file may be back on.
            (
                json!({ "disabled_node_ids": ["dev"] }),
                vec!["qa", "ops", "doc", "lead"],
            ),
            (
                json!({ "disabled_node_ids": [] }),
                vec!["dev", "qa", "ops", "doc", "lead"],
            ),
        ];
        for (extra, expected) in cases {
            let mut snap = json!({ "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1 });
            for (key, value) in extra.as_object().into_iter().flatten() {
                snap[key] = value.clone();
            }
            let snap: SessionLaunchSnapshot = serde_json::from_value(snap)?;
            let ids: Vec<String> = (session_mention_targets(&snap).into_iter())
                .map(|t| t.node_id.as_str().to_owned())
                .collect();
            assert_eq!(ids, expected, "{extra}");
        }
        Ok(())
    }
}
