//! Run keys (replay safety): the name of a piece of a session's work that stays the same
//! however often the work is run.
//!
//! A session runs each unit (a step, or one card of a step) as attempts
//! ([`SessionCheckpoint`]), and each attempt as a flow run (`RunId`) whose nodes are recorded in
//! `node_runs`. A run id and an attempt number name a try. A [`RunKey`] names the work: a retry,
//! a repair, a resume after a pause and a restart of the app all run the same work again and so
//! carry the same key, while work that was delivered and then asked for again (sent back,
//! revised) is new work under a new key.
//!
//! The key has two uses. A node's recorded output (`node_runs.outputs_json`) is taken again
//! instead of running the node when the node is asked for under the same key and was handed
//! the same values (`node_runs.run_key` and `node_runs.handoff_hash`). And the process that
//! does the node's work reads the key from [`RUN_KEY_ENV_VAR`], so a custom program or a code
//! node can make its own outside effects happen once.

use std::{borrow::Cow, fmt, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    CardExecutionState, CardId, HarnessCommandLine, NodeId, SessionCheckpoint, SessionId, TurnId,
};

/// The environment variable that hands a node's [`RunKey`], as its text, to the process that
/// does the node's work (a CLI harness, a custom program, a code node). It names work, never a
/// user's credential, and it is set only for a node of a session's unit.
pub const RUN_KEY_ENV_VAR: &str = "PROMETHEON_RUN_KEY";

/// One asking of one unit's work: what every node of the unit's flow slice shares in its key.
///
/// As text (`Display`): `s=<session>/r=<round>/t=<turn>[/c=<card>]/v=<revision>`, where `/` and
/// `%` inside an id are written `%2F` and `%25`, so two different scopes never give one text.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
pub struct RunKeyScope {
    pub session_id: SessionId,
    /// The session round the work belongs to ([`SessionCheckpoint::round`]; 0 for a checkpoint
    /// that recorded none).
    pub round: u32,
    pub turn_id: TurnId,
    /// The card, when the step runs once per card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// Which asking of this work in this round: 1 at first, one more each time the work was
    /// delivered and then asked for again. Never the number of the try: see
    /// [`RunKeyScope::of_attempt`], the one place that derives it.
    pub revision: NonZeroU32,
}

/// The key of one node's work inside a [`RunKeyScope`].
///
/// As text (`Display`): `<scope>/n=<node>/i=<iteration>`. The text is what
/// `node_runs.run_key` and [`RUN_KEY_ENV_VAR`] hold; it is the same for every try of the work
/// and holds nothing of a run id or an attempt number.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
pub struct RunKey {
    pub scope: RunKeyScope,
    pub node_id: NodeId,
    /// The node's iteration inside its run (`NodeExecutionRequest::iteration`): each round of a
    /// loop inside the step is its own work.
    pub iteration: u32,
}

impl RunKeyScope {
    /// The scope of the attempt `of`. `checkpoints` are checkpoints of its session in any
    /// order; those of other units and other rounds are ignored.
    ///
    /// The revision is 1 plus the number of earlier attempts of the same unit in the same round
    /// that ended `Succeeded` or `Skipped`: an attempt that follows one of those can only have
    /// been asked for again (sent back, revised), which is new work. An attempt that follows a
    /// `Failed` one (a retry, a stop, a pause, a restart of the app) is the same work, so it
    /// keeps the revision; so does a repair, which is the same attempt.
    #[must_use]
    pub fn of_attempt<'a>(
        of: &SessionCheckpoint,
        checkpoints: impl IntoIterator<Item = &'a SessionCheckpoint>,
    ) -> Self {
        let round = of.round.unwrap_or(0);
        let delivered = checkpoints
            .into_iter()
            .filter(|cp| {
                cp.session_id == of.session_id
                    && cp.turn_id == of.turn_id
                    && cp.card_id == of.card_id
                    && cp.round.unwrap_or(0) == round
                    && cp.attempt < of.attempt
                    && matches!(
                        cp.state,
                        CardExecutionState::Succeeded | CardExecutionState::Skipped
                    )
            })
            .count();
        Self {
            session_id: of.session_id.clone(),
            round,
            turn_id: of.turn_id.clone(),
            card_id: of.card_id.clone(),
            revision: NonZeroU32::MIN.saturating_add(u32::try_from(delivered).unwrap_or(u32::MAX)),
        }
    }

    /// The round a key's text names (`RunKey::to_string()`, which starts
    /// `s=<session>/r=<round>/`); `None` for a text of another shape.
    #[must_use]
    pub fn round_in_key_text(text: &str) -> Option<u32> {
        let mut parts = text.split('/');
        parts.next().filter(|s| s.starts_with("s="))?;
        parts.next()?.strip_prefix("r=")?.parse().ok()
    }

    /// The key of the node `node_id` at `iteration` in this scope.
    #[must_use]
    pub fn node_key(&self, node_id: &NodeId, iteration: u32) -> RunKey {
        RunKey {
            scope: self.clone(),
            node_id: node_id.clone(),
            iteration,
        }
    }

    /// The bounds `(from, before)` of this scope's keys as text: a key `k` belongs to this
    /// scope exactly when `from <= k && k < before`, compared byte by byte (Rust's `str` order
    /// and SQLite's default order of `TEXT`). For reading a unit's recorded nodes with the index
    /// on `node_runs.run_key`.
    #[must_use]
    pub fn key_range(&self) -> (String, String) {
        (format!("{self}/n="), format!("{self}/n>"))
    }
}

/// An id as one part of a key's text: its separator and the escape sign are escaped.
fn part(id: &str) -> Cow<'_, str> {
    if id.contains(['/', '%']) {
        Cow::Owned(id.replace('%', "%25").replace('/', "%2F"))
    } else {
        Cow::Borrowed(id)
    }
}

impl fmt::Display for RunKeyScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s={}/r={}", part(self.session_id.as_str()), self.round)?;
        write!(f, "/t={}", part(self.turn_id.as_str()))?;
        if let Some(card_id) = &self.card_id {
            write!(f, "/c={}", part(card_id.as_str()))?;
        }
        write!(f, "/v={}", self.revision)
    }
}

impl fmt::Display for RunKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let node = part(self.node_id.as_str());
        write!(f, "{}/n={node}/i={}", self.scope, self.iteration)
    }
}

impl HarnessCommandLine {
    /// Hands the process its run key in [`RUN_KEY_ENV_VAR`].
    pub fn set_run_key(&mut self, key: &RunKey) {
        self.env
            .set
            .insert(RUN_KEY_ENV_VAR.to_owned(), key.to_string());
    }

    /// The run key this command line hands its process, as its text.
    #[must_use]
    pub fn run_key(&self) -> Option<&str> {
        self.env.set.get(RUN_KEY_ENV_VAR).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(n: u32, round: u32, state: CardExecutionState) -> Result<SessionCheckpoint, String> {
        Ok(SessionCheckpoint {
            session_id: SessionId::new("ses_1"),
            turn_id: TurnId::new("trn_build"),
            card_id: Some(CardId::new("crd_7")),
            attempt: NonZeroU32::new(n).ok_or("attempt 0")?,
            state,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            failure: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(round),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: 0,
        })
    }

    #[test]
    fn a_retried_attempt_has_the_key_of_its_first_try() -> Result<(), String> {
        use CardExecutionState::{Failed, Pending, Running};
        let log = [
            attempt(1, 2, Failed)?,
            attempt(2, 2, Failed)?,
            attempt(3, 2, Pending)?,
        ];
        let node = NodeId::from("writer");
        let keys: Vec<String> = (log.iter())
            .map(|cp| {
                RunKeyScope::of_attempt(cp, &log)
                    .node_key(&node, 1)
                    .to_string()
            })
            .collect();
        assert_eq!(keys[0], "s=ses_1/r=2/t=trn_build/c=crd_7/v=1/n=writer/i=1");
        assert_eq!((&keys[0], &keys[0]), (&keys[1], &keys[2]));
        // A repair runs inside the attempt, so nothing about it reaches the key either.
        let repairing = attempt(1, 2, Running)?;
        let scope = RunKeyScope::of_attempt(&repairing, &log);
        assert_eq!(scope.node_key(&node, 1).to_string(), keys[0]);
        // Another round of a loop inside the step is other work.
        assert_ne!(scope.node_key(&node, 2).to_string(), keys[0]);
        Ok(())
    }

    #[test]
    fn work_delivered_and_asked_for_again_is_new_work() -> Result<(), String> {
        use CardExecutionState::{Failed, Pending, Succeeded};
        let log = [
            attempt(1, 2, Succeeded)?,
            attempt(2, 2, Failed)?,
            attempt(3, 2, Pending)?,
            attempt(4, 3, Pending)?,
        ];
        let revision = |cp: &SessionCheckpoint| RunKeyScope::of_attempt(cp, &log).revision.get();
        // Sent back after attempt 1: attempts 2 and 3 (its retry) are the second asking.
        assert_eq!(log.each_ref().map(revision), [1, 2, 2, 1]);
        // The next round counts from 1 again and is other work all the same.
        let (second, next_round) = (
            RunKeyScope::of_attempt(&log[2], &log),
            RunKeyScope::of_attempt(&log[3], &log),
        );
        assert_ne!(second.to_string(), next_round.to_string());
        // Another card of the step is not this unit.
        let mut other = attempt(1, 2, Succeeded)?;
        other.card_id = None;
        assert_eq!(RunKeyScope::of_attempt(&log[0], [&other]).revision.get(), 1);
        Ok(())
    }

    #[test]
    fn two_scopes_never_share_a_key() -> Result<(), String> {
        let scope = |turn: &str, card: Option<&str>, revision: u32| -> Result<_, String> {
            Ok(RunKeyScope {
                session_id: SessionId::new("ses_1"),
                round: 1,
                turn_id: TurnId::new(turn),
                card_id: card.map(CardId::new),
                revision: NonZeroU32::new(revision).ok_or("revision 0")?,
            })
        };
        let node = NodeId::from("a/b%");
        let mine = scope("t", None, 1)?;
        let key = mine.node_key(&node, 1).to_string();
        assert_eq!(key, "s=ses_1/r=1/t=t/v=1/n=a%2Fb%25/i=1");
        assert_eq!(RunKeyScope::round_in_key_text(&key), Some(1));
        let odd = RunKeyScope {
            session_id: SessionId::new("ses/r=9"),
            round: 4,
            ..mine.clone()
        };
        let text = odd.node_key(&node, 1).to_string();
        assert_eq!(RunKeyScope::round_in_key_text(&text), Some(4));
        assert_eq!(RunKeyScope::round_in_key_text("key-ses_kid"), None);
        let inside = |s: &RunKeyScope, key: &str| {
            let (from, before) = s.key_range();
            from.as_str() <= key && key < before.as_str()
        };
        assert!(inside(&mine, &key));
        // A longer revision, a card, and a step id that spells another scope's text.
        for other in [
            scope("t", None, 10)?,
            scope("t", Some("x"), 1)?,
            scope("t/v=1", None, 1)?,
        ] {
            assert!(!inside(&mine, &other.node_key(&node, 1).to_string()));
            assert!(!inside(&other, &key));
        }
        Ok(())
    }

    #[test]
    fn a_command_line_hands_the_key_on_as_text() -> Result<(), String> {
        let key = RunKeyScope::of_attempt(&attempt(1, 1, CardExecutionState::Running)?, [])
            .node_key(&NodeId::from("writer"), 1);
        let mut command_line = HarnessCommandLine::default();
        assert_eq!(command_line.run_key(), None);
        command_line.set_run_key(&key);
        assert_eq!(command_line.run_key(), Some(key.to_string().as_str()));
        Ok(())
    }
}
