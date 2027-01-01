//! Re-testing merged code (W7-RETEST), the pure half: whether a card's re-test is owed after a
//! restart (folded from the session log), which cards landed while it was built (read from the
//! session branch's history), what to do for one (card, folder), and the words said.
//!
//! The driver asks Git whether the session branch gained work the card's branch lacks, merges
//! that work into the card's branch and runs the folder's check command there; this module
//! decides nothing that needs Git or a process.

use std::collections::BTreeMap;

use flow_contracts::{CardId, CheckCommandEvidence, RetestNotRun, RetestOutcome, SessionEvent};

use crate::mask_secrets;

/// How long a folder's check command may run before it counts as timed out, in seconds.
pub const CHECK_TIMEOUT_SECS: u64 = 120;

/// Where a card's re-test in one folder stands, as the session log says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetestEntry {
    /// Started and never finished (the daemon stopped meanwhile): it runs whatever Git says
    /// now, so the landed work is never landed untested.
    Pending {
        session_head: String,
        card_head: String,
        /// The cards it was started for: its brief names them when it runs again on a branch
        /// that already holds their work.
        with_cards: Vec<String>,
    },
    /// Failed on `commit` (the card's branch with the landed work in; `None`: nothing needed
    /// merging, it ran on `card_head`), the session branch at `session_head`.
    Failed {
        session_head: String,
        card_head: String,
        commit: Option<String>,
        evidence: CheckCommandEvidence,
        with_cards: Vec<String>,
    },
    /// Not run, said for these cards: not said again for the same cards.
    NotRun {
        reason: RetestNotRun,
        with_cards: Vec<String>,
    },
}

/// The re-test state of each (card, folder) the log has re-test events of, each event with the
/// card it was logged for: entered by a `CardRetestStarted`, settled by its
/// `CardRetestFinished` (a pass forgets it), and forgotten as a run of the card starts (a
/// `StepRunStarted` logged for it: its own check then tests what it lands), as the driver
/// forgets it live.
#[must_use]
pub fn retest_owed<'a>(
    log: impl IntoIterator<Item = (&'a SessionEvent, Option<&'a CardId>)>,
) -> BTreeMap<(CardId, String), RetestEntry> {
    let mut owed = BTreeMap::new();
    for (event, scope) in log {
        if let SessionEvent::StepRunStarted { .. } = event
            && let Some(card_id) = scope
        {
            owed.retain(|(card, _): &(CardId, String), _| card != card_id);
        } else if let SessionEvent::CardRetestStarted {
            card_id,
            folder_id,
            session_head,
            card_head,
            with_cards,
        } = event
        {
            let entry = RetestEntry::Pending {
                session_head: session_head.clone(),
                card_head: card_head.clone(),
                with_cards: with_cards.clone(),
            };
            owed.insert((card_id.clone(), folder_id.clone()), entry);
        } else if let SessionEvent::CardRetestFinished {
            card_id,
            folder_id,
            with_cards,
            outcome,
        } = event
        {
            {
                let key = (card_id.clone(), folder_id.clone());
                let started = match owed.remove(&key) {
                    Some(RetestEntry::Pending {
                        session_head,
                        card_head,
                        ..
                    }) => Some((session_head, card_head)),
                    Some(RetestEntry::Failed { .. } | RetestEntry::NotRun { .. }) | None => None,
                };
                let with_cards = with_cards.clone();
                let entry = match outcome {
                    RetestOutcome::Passed => None,
                    RetestOutcome::Failed { evidence, commit } => {
                        let (session_head, card_head) = started.unwrap_or_default();
                        Some(RetestEntry::Failed {
                            session_head,
                            card_head,
                            commit: commit.clone(),
                            evidence: evidence.clone(),
                            with_cards,
                        })
                    }
                    RetestOutcome::NotRun { reason } => Some(RetestEntry::NotRun {
                        reason: *reason,
                        with_cards,
                    }),
                };
                if let Some(entry) = entry {
                    owed.insert(key, entry);
                }
            }
        }
    }
    owed
}

/// What the driver knows of one (card, folder) right before its work may land.
#[derive(Clone, Copy, Debug)]
pub struct RetestFacts<'a> {
    /// The session branch gained work the card's branch lacks, and merging it in changes the
    /// card's files.
    pub moved: bool,
    pub session_head: &'a str,
    pub card_head: &'a str,
    /// The folder has a check command.
    pub has_check: bool,
    /// The card's own checkout is there, with no change to a tracked file.
    pub worktree_ok: bool,
    /// The codes of the cards that landed meanwhile.
    pub with_cards: &'a [String],
    /// What the log says of this (card, folder).
    pub entry: Option<&'a RetestEntry>,
}

/// What to do for one (card, folder) before its work lands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetestPlan {
    /// Nothing landed that the card lacks and nothing is owed (or the same "not run" was
    /// said already): nothing happens, nothing is logged.
    Skip,
    /// The re-test does not run, said once; the card lands as it is.
    NotRun(RetestNotRun),
    /// It failed on these very heads already: the same answer, without running the command.
    SameFailure,
    /// Merge the landed work into the card's branch and run the check command there.
    Run,
}

/// The plan for one (card, folder). A failure on the same heads is answered again; otherwise
/// a re-test runs when the base moved or one is owed (started and never finished, or failed on
/// other heads).
#[must_use]
pub fn retest_plan(facts: &RetestFacts<'_>) -> RetestPlan {
    let owed = match facts.entry {
        Some(RetestEntry::Pending { .. }) => true,
        Some(RetestEntry::Failed {
            session_head,
            card_head,
            commit,
            ..
        }) => {
            let tested = commit.as_deref().unwrap_or(card_head);
            if facts.session_head == session_head && facts.card_head == tested {
                return RetestPlan::SameFailure;
            }
            // More work landed, or the card's branch moved without the card running again (a
            // commit made by hand on a Blocked card): run again. A card that ran again was
            // forgotten as it went back to work.
            true
        }
        Some(RetestEntry::NotRun { .. }) | None => false,
    };
    if !facts.moved && !owed {
        return RetestPlan::Skip;
    }
    if !facts.has_check {
        return retest_plan_without_check(facts);
    }
    if !facts.worktree_ok {
        return said_once(facts, RetestNotRun::WorktreeInUse);
    }
    RetestPlan::Run
}

/// The plan for a folder with no check command (the person's real project has none): for now
/// the card lands without a re-test, said once per set of landed cards as a warning; it never
/// blocks. Kept in one place so another answer can take its place.
#[must_use]
pub fn retest_plan_without_check(facts: &RetestFacts<'_>) -> RetestPlan {
    said_once(facts, RetestNotRun::NoCheckCommand)
}

/// `NotRun(reason)`, unless the log already says it for the same cards.
fn said_once(facts: &RetestFacts<'_>, reason: RetestNotRun) -> RetestPlan {
    let said = matches!(
        facts.entry,
        Some(RetestEntry::NotRun { reason: r, with_cards }) if *r == reason && with_cards == facts.with_cards
    );
    if said {
        RetestPlan::Skip
    } else {
        RetestPlan::NotRun(reason)
    }
}

/// The `git log` format [`landed_cards`] reads: parents, subject and the `Prometheon-Card`
/// trailers of each commit, one record each.
pub const LANDED_LOG_FORMAT: &str =
    "--format=%P%x1d%s%x1d%(trailers:key=Prometheon-Card,valueonly,separator=%x1f)%x1e";

/// The codes of the cards whose landing `log` lists (`git log --first-parent` of the session
/// branch since the card's base, newest first, in [`LANDED_LOG_FORMAT`]), oldest first: a
/// squash names its card branch in its `Prometheon-Card` trailer, a kept merge is a commit
/// with two parents whose subject is `Merge <code>:`. `cards` are the session's cards as
/// `(code, branch)`; `own` (the card re-tested) and commits that name no card (the target
/// brought in, a change set) are left out.
#[must_use]
pub fn landed_cards(log: &str, cards: &[(String, String)], own: &str) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    for record in log.split('\x1e').rev() {
        let mut fields = record.trim().splitn(3, '\x1d');
        let (parents, subject) = (fields.next().unwrap_or_default(), fields.next());
        let trailers = fields.next().unwrap_or_default();
        let squashed = trailers.split('\x1f').map(str::trim).find_map(|branch| {
            (cards.iter()).find_map(|(code, b)| (b == branch).then_some(code.as_str()))
        });
        let merged = || {
            let two = parents.split_whitespace().nth(1).is_some();
            let code = subject?.strip_prefix("Merge ")?.split_once(':')?.0;
            (two && cards.iter().any(|(c, _)| c == code)).then_some(code)
        };
        if let Some(code) = squashed.or_else(merged)
            && code != own
            && !codes.iter().any(|c| c == code)
        {
            codes.push(code.to_owned());
        }
    }
    codes
}

/// The landed cards in words: `K-1, K-3`, or `the latest changes` when none is named.
#[must_use]
pub fn landed_words(with_cards: &[String]) -> String {
    if with_cards.is_empty() {
        "the latest changes".to_owned()
    } else {
        with_cards.join(", ")
    }
}

/// How a failed check command ended, in words: `exited with 1`, `timed out after 120 s`.
#[must_use]
pub fn check_end_words(evidence: &CheckCommandEvidence, timeout_secs: u64) -> String {
    if evidence.timed_out {
        return format!("timed out after {timeout_secs} s");
    }
    match evidence.exit_code {
        Some(code) => format!("exited with {code}"),
        None => "was stopped".to_owned(),
    }
}

/// The card timeline's and the turn's line for a re-test that started.
#[must_use]
pub fn retest_started_line(with_cards: &[String]) -> String {
    format!("Re-testing with {}", landed_words(with_cards))
}

/// The card timeline's line for how a re-test ended.
#[must_use]
pub fn retest_finished_line(
    with_cards: &[String],
    outcome: &RetestOutcome,
    timeout_secs: u64,
) -> String {
    match outcome {
        RetestOutcome::Passed => format!("Passed with {}", landed_words(with_cards)),
        RetestOutcome::Failed { evidence, .. } => format!(
            "Re-test failed: `{}` {}",
            evidence.command,
            check_end_words(evidence, timeout_secs)
        ),
        RetestOutcome::NotRun {
            reason: RetestNotRun::NoCheckCommand,
        } => "Not re-tested: no check command".to_owned(),
        RetestOutcome::NotRun {
            reason: RetestNotRun::WorktreeInUse,
        } => "Not re-tested: its checkout could not take the landed work".to_owned(),
    }
}

/// The turn's note for a card that lands without a re-test: which card, on top of what, why.
#[must_use]
pub fn not_retested_note(
    code: &str,
    with_cards: &[String],
    folder: &str,
    reason: RetestNotRun,
) -> String {
    let why = match reason {
        RetestNotRun::NoCheckCommand => format!("{folder} has no check command"),
        RetestNotRun::WorktreeInUse => format!(
            "its checkout in {folder} is missing, holds changes, or has files where the landed \
             work goes"
        ),
    };
    format!(
        "{code} lands on top of {} without a re-test: {why}",
        landed_words(with_cards)
    )
}

/// The most of a failed check's output the builder is told, in characters (its end).
const BRIEF_TAIL_CHARS: usize = 4_000;

/// What the builder of `code` is told when its check command fails on the combined code:
/// that it passed alone, which cards landed meanwhile (`(code, title)`), that their work is
/// now merged into its branch (`branch` at `commit`) and must be kept, how the command failed
/// with the end of its output (secrets masked), and what to do.
#[must_use]
pub fn retest_brief(
    code: &str,
    landed: &[(String, String)],
    (branch, commit): (&str, &str),
    evidence: &CheckCommandEvidence,
    timeout_secs: u64,
) -> String {
    let (with, merged) = if landed.is_empty() {
        (
            "the latest changes on the session branch".to_owned(),
            "They are now merged into your branch".to_owned(),
        )
    } else {
        let named: Vec<String> = (landed.iter())
            .map(|(code, title)| format!("{code} \"{}\"", title.trim()))
            .collect();
        (
            named.join(", "),
            "Their work is now merged into your branch".to_owned(),
        )
    };
    let short: String = commit.chars().take(9).collect();
    let tail = mask_secrets(evidence.output_tail.trim());
    let count = tail.chars().count();
    let tail: String = tail
        .chars()
        .skip(count.saturating_sub(BRIEF_TAIL_CHARS))
        .collect();
    let output = if tail.is_empty() {
        String::new()
    } else {
        format!("\n{tail}")
    };
    format!(
        "{code} passed its own checks, but not together with the work that landed while it was \
         built: {with}. {merged} ({branch}, {short}); keep it.\n`{}` fails on the combined code \
         ({}):{output}\nFix the combined code so the command passes and commit. Do not undo the \
         merge or revert the other cards' work.",
        evidence.command,
        check_end_words(evidence, timeout_secs)
    )
}

/// One sentence for a card whose re-test failed again, so it waits in Blocked: what failed,
/// with which cards, and what the person can do.
#[must_use]
pub fn retest_blocked_sentence(
    with_cards: &[String],
    evidence: &CheckCommandEvidence,
    timeout_secs: u64,
) -> String {
    format!(
        "`{}` still fails on the combined code with {} ({}): fix the card's branch and try the \
         merge again, or return the card to the Backlog.",
        evidence.command,
        landed_words(with_cards),
        check_end_words(evidence, timeout_secs)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(exit: Option<i32>, timed_out: bool) -> CheckCommandEvidence {
        CheckCommandEvidence {
            command: "npm test".to_owned(),
            exit_code: exit,
            timed_out,
            output_tail: "1 failing".to_owned(),
        }
    }

    fn started(card: &str, s: &str, c: &str) -> SessionEvent {
        SessionEvent::CardRetestStarted {
            card_id: CardId::new(card),
            folder_id: "f".to_owned(),
            with_cards: vec!["K-1".to_owned()],
            session_head: s.to_owned(),
            card_head: c.to_owned(),
        }
    }

    fn run_started() -> SessionEvent {
        SessionEvent::StepRunStarted {
            turn_id: flow_contracts::TurnId::new("t"),
            run_id: flow_contracts::RunId::new("r"),
        }
    }

    fn finished(card: &str, outcome: RetestOutcome) -> SessionEvent {
        SessionEvent::CardRetestFinished {
            card_id: CardId::new(card),
            folder_id: "f".to_owned(),
            with_cards: vec!["K-1".to_owned()],
            outcome,
        }
    }

    /// Started and never finished is owed; a pass forgets it; a failure keeps the heads it
    /// was tested on; a later start takes over from an earlier failure; a card a run of which
    /// starts is forgotten in every folder.
    #[test]
    fn the_log_says_which_retests_are_owed() {
        let key = |c: &str| (CardId::new(c), "f".to_owned());
        let failed = RetestOutcome::Failed {
            evidence: ev(Some(1), false),
            commit: Some("c2".to_owned()),
        };
        let log = [
            started("a", "s1", "c1"),
            started("b", "s1", "b1"),
            finished("b", RetestOutcome::Passed),
            started("c", "s1", "c1"),
            finished("c", failed.clone()),
            started("d", "s1", "d1"),
            finished("d", failed.clone()),
            started("d", "s2", "d3"),
            started("g", "s1", "g1"),
            finished("g", failed.clone()),
            run_started(),
            started("h", "s1", "h1"),
            finished("h", failed),
            run_started(),
            finished(
                "e",
                RetestOutcome::NotRun {
                    reason: RetestNotRun::NoCheckCommand,
                },
            ),
        ];
        // The first run start is logged for g (its builder's run, say); the second for no card.
        let g = CardId::new("g");
        let first_run = log.iter().position(|e| *e == run_started());
        let scoped =
            (log.iter().enumerate()).map(|(i, e)| (e, (Some(i) == first_run).then_some(&g)));
        let owed = retest_owed(scoped);
        let pending = |s: &str, c: &str| RetestEntry::Pending {
            session_head: s.to_owned(),
            card_head: c.to_owned(),
            with_cards: vec!["K-1".to_owned()],
        };
        assert_eq!(owed.get(&key("a")), Some(&pending("s1", "c1")));
        assert_eq!(owed.get(&key("b")), None);
        assert_eq!(
            owed.get(&key("c")),
            Some(&RetestEntry::Failed {
                session_head: "s1".to_owned(),
                card_head: "c1".to_owned(),
                commit: Some("c2".to_owned()),
                evidence: ev(Some(1), false),
                with_cards: vec!["K-1".to_owned()],
            })
        );
        assert_eq!(owed.get(&key("d")), Some(&pending("s2", "d3")));
        assert_eq!(owed.get(&key("g")), None, "a run of it started");
        assert!(
            matches!(owed.get(&key("h")), Some(RetestEntry::Failed { .. })),
            "no run of h started"
        );
        assert!(matches!(
            owed.get(&key("e")),
            Some(RetestEntry::NotRun {
                reason: RetestNotRun::NoCheckCommand,
                ..
            })
        ));
    }

    /// The plan table: nothing moved and nothing owed skips; moved runs, or is not run
    /// without a check command or a usable checkout, said once per set of cards; owed runs
    /// even when Git says nothing moved; the same failure on the same heads is answered
    /// without running; a failure on other heads runs again.
    #[test]
    fn the_plan_follows_the_table() {
        let k1 = vec!["K-1".to_owned()];
        let k13 = vec!["K-1".to_owned(), "K-3".to_owned()];
        let facts = |moved, has_check, worktree_ok, entry| RetestFacts {
            moved,
            session_head: "s2",
            card_head: "c2",
            has_check,
            worktree_ok,
            with_cards: &k1,
            entry,
        };
        assert_eq!(
            retest_plan(&facts(false, true, true, None)),
            RetestPlan::Skip
        );
        assert_eq!(retest_plan(&facts(true, true, true, None)), RetestPlan::Run);
        let no_check = RetestPlan::NotRun(RetestNotRun::NoCheckCommand);
        assert_eq!(retest_plan(&facts(true, false, true, None)), no_check);
        let in_use = RetestPlan::NotRun(RetestNotRun::WorktreeInUse);
        assert_eq!(retest_plan(&facts(true, true, false, None)), in_use);
        let said = RetestEntry::NotRun {
            reason: RetestNotRun::NoCheckCommand,
            with_cards: k1.clone(),
        };
        assert_eq!(
            retest_plan(&facts(true, false, true, Some(&said))),
            RetestPlan::Skip
        );
        let more = RetestFacts {
            with_cards: &k13,
            ..facts(true, false, true, Some(&said))
        };
        assert_eq!(retest_plan(&more), no_check);
        let pending = RetestEntry::Pending {
            session_head: "s1".to_owned(),
            card_head: "c1".to_owned(),
            with_cards: k1.clone(),
        };
        assert_eq!(
            retest_plan(&facts(false, true, true, Some(&pending))),
            RetestPlan::Run
        );
        let failed = |s: &str, commit: &str| RetestEntry::Failed {
            session_head: s.to_owned(),
            card_head: "c1".to_owned(),
            commit: Some(commit.to_owned()),
            evidence: ev(Some(1), false),
            with_cards: k1.clone(),
        };
        let same = failed("s2", "c2");
        assert_eq!(
            retest_plan(&facts(false, true, true, Some(&same))),
            RetestPlan::SameFailure
        );
        // Its branch moved without the card running again (a commit made by hand): owed.
        let by_hand = failed("s2", "c1x");
        assert_eq!(
            retest_plan(&facts(false, true, true, Some(&by_hand))),
            RetestPlan::Run
        );
        let landed_more = failed("s1", "c2");
        assert_eq!(
            retest_plan(&facts(true, true, true, Some(&landed_more))),
            RetestPlan::Run
        );
    }

    /// Squashes name their card by branch, kept merges by subject; the card itself, unknown
    /// codes and commits that name no card are left out; oldest first, each once.
    #[test]
    fn landed_cards_are_read_from_squashes_and_kept_merges() {
        let cards = [
            ("K-1", "prometheon/card-x-K-1"),
            ("K-2", "prometheon/card-x-K-2"),
            ("K-3", "prometheon/card-x-K-3"),
        ]
        .map(|(c, b)| (c.to_owned(), b.to_owned()));
        let record = |parents: &str, subject: &str, trailer: &str| {
            format!("{parents}\x1d{subject}\x1d{trailer}\x1e\n")
        };
        let log = [
            record("s3 k3", "Merge K-3: Three", ""),
            record("s2 t", "Merge branch 'main' into session", ""),
            record("s1", "K-2: Two", "prometheon/card-x-K-2"),
            record("s0 z", "Merge K-9: Nine", ""),
            record("sa", "K-1: One", "prometheon/card-x-K-1"),
            record("sb", "Merge K-3: single parent", ""),
        ]
        .concat();
        assert_eq!(landed_cards(&log, &cards, "K-2"), ["K-1", "K-3"]);
        assert!(landed_cards("", &cards, "K-2").is_empty());
    }

    /// The brief names the cards with their titles, the branch and commit, how the command
    /// failed and its output with secrets masked, and says to keep the merge.
    #[test]
    fn the_brief_tells_the_builder_what_failed_together() {
        let secret = format!("sk-ant-api03-{}", "a1".repeat(20));
        let evidence = CheckCommandEvidence {
            output_tail: format!("token {secret}\n1 failing"),
            ..ev(Some(1), false)
        };
        let landed = [
            ("K-1".to_owned(), "One".to_owned()),
            ("K-3".to_owned(), "Three".to_owned()),
        ];
        let brief = retest_brief(
            "K-2",
            &landed,
            ("prometheon/card-x-K-2", "0123456789abcdef"),
            &evidence,
            120,
        );
        assert!(brief.starts_with("K-2 passed its own checks, but not together with the work that landed while it was built: K-1 \"One\", K-3 \"Three\". Their work is now merged into your branch (prometheon/card-x-K-2, 012345678); keep it.\n`npm test` fails on the combined code (exited with 1):\n"), "{brief}");
        assert!(
            brief.contains("1 failing") && !brief.contains(&secret),
            "{brief}"
        );
        assert!(
            brief.ends_with("Do not undo the merge or revert the other cards' work."),
            "{brief}"
        );
        let timed = retest_brief("K-2", &[], ("b", "c"), &ev(None, true), 120);
        assert!(
            timed.contains("the latest changes on the session branch")
                && timed.contains("(timed out after 120 s)"),
            "{timed}"
        );
        assert_eq!(
            retest_finished_line(
                &landed.map(|(c, _)| c),
                &RetestOutcome::Failed {
                    evidence: ev(Some(1), false),
                    commit: None
                },
                120
            ),
            "Re-test failed: `npm test` exited with 1"
        );
        assert_eq!(
            retest_started_line(&[]),
            "Re-testing with the latest changes"
        );
    }
}
