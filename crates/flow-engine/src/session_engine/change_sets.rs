//! Change sets: where the stored diff of a step's change starts, the mask over that diff and the
//! cut that keeps it small, what the deliveries of a folder brought, and which open review holds
//! a delivery back. Pure (HC7): no file is read, no Git and no process is started; the daemon
//! hands in the records, the diff Git gave and the mask.

use std::{borrow::Cow, collections::BTreeMap};

use flow_contracts::{
    CHANGE_SET_MAX_FILES, CHANGE_SET_PATH_MAX_CHARS, CardDiffFile, ChangeSetId, ChangeSetRecord,
    DeliveryId, DeliveryRecord, DiffFileStat, DiffSummary, SpecDiffLine, TurnId,
    session_runtime::OpenGate,
};

use super::gates::sends_back;
use crate::{SECRET_REMOVED_MARK, output_checks};

/// Where the stored diff of a change in `folder_id` starts: from `base_sha` (the branch before
/// this run's work) back over the step's earlier change sets of the same `round` and folder, as
/// long as one of them ended exactly where the base found so far starts. A repair, a retry or a
/// send-back so shows the step's whole change of the round. Another step's change, a card's merge
/// or any commit no change set of this step made breaks the chain, and the base found so far is
/// the answer, so work that is not the step's own is never in its diff.
#[must_use]
pub fn review_base(
    earlier: &[ChangeSetRecord],
    turn_id: &TurnId,
    round: u32,
    folder_id: &str,
    base_sha: &str,
) -> String {
    let own: Vec<&ChangeSetRecord> = (earlier.iter())
        .filter(|c| &c.turn_id == turn_id && c.round == round && c.folder_id == folder_id)
        .collect();
    let mut base = base_sha;
    // One change set per step back, so a chain is never longer than the list.
    for _ in 0..own.len() {
        match own.iter().find(|c| c.head_sha == base) {
            Some(change) => base = &change.base_sha,
            None => break,
        }
    }
    base.to_owned()
}

/// A change's files after the mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskedFiles {
    pub files: Vec<CardDiffFile>,
    /// The marks put: each path, hunk header and hunk line the mask changed counts once, and a
    /// hunk blanked whole counts every one of its lines.
    pub secrets_removed: u32,
}

/// `files` with every path, hunk header and hunk line passed through `mask` before they are
/// stored, each hunk's lines as one text ([`mask_lines`]). Paths are made one line
/// ([`one_line`], at most [`CHANGE_SET_PATH_MAX_CHARS`]). Line kinds, line numbers, hunk ranges,
/// statuses and counts stay as Git gave them.
#[must_use]
pub fn mask_change_files(
    mut files: Vec<CardDiffFile>,
    mask: &dyn Fn(&str) -> Cow<'_, str>,
) -> MaskedFiles {
    let mut marks = 0u32;
    for file in &mut files {
        let path = masked(&file.path, mask, &mut marks);
        file.path = one_line(&path, CHANGE_SET_PATH_MAX_CHARS, mask);
        if let Some(old_path) = file.old_path.as_mut() {
            let old = masked(old_path, mask, &mut marks);
            *old_path = one_line(&old, CHANGE_SET_PATH_MAX_CHARS, mask);
        }
        for hunk in file.hunks.iter_mut().flatten() {
            hunk.header = masked(&hunk.header, mask, &mut marks);
            marks = marks.saturating_add(mask_lines(&mut hunk.lines, mask));
        }
    }
    MaskedFiles {
        files,
        secrets_removed: marks,
    }
}

/// `lines` (a hunk, or a window of a file's lines) passed through `mask` as one text: joined
/// with line breaks, so a value that spans lines (a private key block) is caught, then split
/// again; when the mask gives back another number of lines, every line becomes the mark. The
/// marks put: one per line changed.
pub fn mask_lines(lines: &mut [SpecDiffLine], mask: &dyn Fn(&str) -> Cow<'_, str>) -> u32 {
    let joined = (lines.iter().map(|l| l.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    let out = mask(&joined);
    if out == joined {
        return 0;
    }
    let parts: Vec<&str> = out.split('\n').collect();
    if parts.len() != lines.len() {
        lines
            .iter_mut()
            .for_each(|l| SECRET_REMOVED_MARK.clone_into(&mut l.text));
        return u32::try_from(lines.len()).unwrap_or(u32::MAX);
    }
    let mut marks = 0u32;
    for (line, part) in lines.iter_mut().zip(parts) {
        if line.text != part {
            marks = marks.saturating_add(1);
            part.clone_into(&mut line.text);
        }
    }
    marks
}

fn masked(text: &str, mask: &dyn Fn(&str) -> Cow<'_, str>, marks: &mut u32) -> String {
    let out = mask(text);
    if out != text {
        *marks = marks.saturating_add(1);
    }
    out.into_owned()
}

/// `text` as one line of at most `max_chars` characters for a record (a commit's subject or
/// author, a path): masked, its line breaks, tabs and control characters folded into single
/// spaces, its direction marks removed, then masked again, so a value an invisible character
/// split is caught once it is joined.
#[must_use]
pub fn one_line(text: &str, max_chars: usize, mask: &dyn Fn(&str) -> Cow<'_, str>) -> String {
    let visible: String = (mask(text).chars())
        .filter(|c| !is_direction_mark(*c))
        .collect();
    let flat = output_checks::one_line(&visible, usize::MAX);
    output_checks::one_line(&mask(&flat), max_chars)
}

/// The Unicode bidirectional marks, embeddings, overrides and isolates: each can reorder the
/// text a reader sees.
#[must_use]
pub fn is_direction_mark(c: char) -> bool {
    matches!(
        c,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// A change's files cut to fit its stored diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FittedFiles {
    pub files: Vec<CardDiffFile>,
    /// Files past `max_files`, not listed at all.
    pub files_left_out: u32,
    /// Some file's lines were left out to fit the byte limit.
    pub cut: bool,
}

/// The first `max_files` of `files`, the rest counted, and, while their JSON is longer than
/// `max_json_bytes`, the lines of the last file that still has some left out (it then shows as
/// a file too large to show). Every listed file keeps its path, status and counts.
#[must_use]
pub fn fit_change_files(
    mut files: Vec<CardDiffFile>,
    max_files: usize,
    max_json_bytes: u64,
) -> FittedFiles {
    let files_left_out = u32::try_from(files.len().saturating_sub(max_files)).unwrap_or(u32::MAX);
    files.truncate(max_files);
    // `[`, `]` and a comma between two files.
    let frame = u64::try_from(files.len().saturating_sub(1) + 2).unwrap_or(u64::MAX);
    let mut total = (files.iter().map(json_bytes)).fold(frame, u64::saturating_add);
    let mut cut = false;
    for file in files.iter_mut().rev() {
        if total <= max_json_bytes {
            break;
        }
        if file.hunks.is_none() {
            continue;
        }
        let before = json_bytes(file);
        file.hunks = None;
        file.is_large_or_generated = true;
        total = total.saturating_sub(before.saturating_sub(json_bytes(file)));
        cut = true;
    }
    FittedFiles {
        files,
        files_left_out,
        cut,
    }
}

fn json_bytes(file: &CardDiffFile) -> u64 {
    serde_json::to_vec(file).map_or(u64::MAX, |bytes| {
        u64::try_from(bytes.len()).unwrap_or(u64::MAX)
    })
}

/// A change's summary: the first [`CHANGE_SET_MAX_FILES`] files with their counts, and the
/// totals over every file, listed or not.
#[must_use]
pub fn change_summary(files: &[CardDiffFile]) -> DiffSummary {
    let total =
        |count: fn(&CardDiffFile) -> u32| (files.iter().map(count)).fold(0u32, u32::saturating_add);
    DiffSummary {
        files: (files.iter().take(CHANGE_SET_MAX_FILES))
            .map(|f| DiffFileStat {
                path: f.path.clone(),
                status: f.status,
                insertions: f.insertions,
                deletions: f.deletions,
            })
            .collect(),
        insertions: total(|f| f.insertions),
        deletions: total(|f| f.deletions),
    }
}

/// The change sets the deliveries of `folder_id` brought, each with the delivery that lists it
/// and whether that delivery was taken back. When two deliveries list one change set (taken back,
/// then delivered again), the later one answers.
#[must_use]
pub fn delivered_change_sets(
    records: &[DeliveryRecord],
    folder_id: &str,
) -> BTreeMap<ChangeSetId, (DeliveryId, bool)> {
    let mut ours: Vec<&DeliveryRecord> = (records.iter())
        .filter(|r| r.folder_id.as_deref() == Some(folder_id))
        .collect();
    ours.sort_by_key(|r| r.delivered_at_utc_ms);
    let mut found = BTreeMap::new();
    for record in ours {
        let answer = (record.delivery_id.clone(), record.taken_back.is_some());
        for id in record.change_sets.iter().flatten() {
            found.insert(id.clone(), answer.clone());
        }
    }
    found
}

/// The turn whose open review holds back the delivery of `folder_id`: a gate that can send back,
/// open on a turn (never a card's gate) that has a change set in that folder in `round`. A
/// send-back there would add to the work, so the folder is delivered neither by timing nor by a
/// click while it stands.
#[must_use]
pub fn review_holding_delivery(
    open_gates: &[OpenGate],
    changes: &[ChangeSetRecord],
    folder_id: &str,
    round: u32,
) -> Option<TurnId> {
    (open_gates.iter())
        .filter(|g| g.card_id.is_none() && g.closed_note.is_none())
        .filter(|g| sends_back(g.kind) && g.sends_back != Some(false))
        .filter_map(|g| g.turn_id.as_ref())
        .find(|turn| {
            (changes.iter())
                .any(|c| &c.turn_id == *turn && c.folder_id == folder_id && c.round == round)
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        Blake3Hash, CardId, ChangeSetDiffState, DiffFileStatus, DiffHunk, GateKind, NodeId, RunId,
        SessionId, SpecDiffLine, SpecDiffLineKind, TakenBackMark, session_runtime::GateId,
    };

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn change(turn: &str, round: u32, folder: &str, base: &str, head: &str) -> ChangeSetRecord {
        ChangeSetRecord {
            id: ChangeSetId::new(format!("chs_{head}")),
            session_id: SessionId::new("ses_1"),
            turn_id: TurnId::new(turn),
            round,
            attempt: 1,
            run_scope: None,
            run_id: RunId::new("run_1"),
            folder_id: folder.to_owned(),
            branch: "prometheon/session-0a1b2c3d".to_owned(),
            base_sha: base.to_owned(),
            head_sha: head.to_owned(),
            review_base_sha: base.to_owned(),
            node_ids: vec![NodeId::new("writer")],
            last_node_id: None,
            commits: Vec::new(),
            commit_count: 1,
            summary: DiffSummary::default(),
            files_left_out: None,
            diff: ChangeSetDiffState::Stored,
            diff_note: None,
            secrets_removed: None,
            recorded_at_utc_ms: 1,
        }
    }

    #[test]
    fn review_base_walks_back_over_the_steps_own_unbroken_chain_only() {
        let step = |base, head| change("trn_a", 1, "fld_1", base, head);
        let other = change("trn_b", 1, "fld_1", "B", "C");
        let cases = [
            ("first change", vec![], 1, "fld_1", "A", "A"),
            ("repair", vec![step("A", "B")], 1, "fld_1", "B", "A"),
            (
                "send-backs",
                vec![step("A", "B"), step("B", "C")],
                1,
                "fld_1",
                "C",
                "A",
            ),
            (
                "another step",
                vec![step("A", "B"), other.clone()],
                1,
                "fld_1",
                "C",
                "C",
            ),
            (
                "chain broken earlier",
                vec![step("A", "B"), other, step("C", "D")],
                1,
                "fld_1",
                "D",
                "C",
            ),
            ("unknown commit", vec![step("A", "B")], 1, "fld_1", "X", "X"),
            ("another round", vec![step("A", "B")], 2, "fld_1", "B", "B"),
            ("another folder", vec![step("A", "B")], 1, "fld_2", "B", "B"),
        ];
        for (name, earlier, round, folder, base, want) in cases {
            let got = review_base(&earlier, &TurnId::new("trn_a"), round, folder, base);
            assert_eq!(got, want, "{name}");
        }
    }

    fn line(kind: SpecDiffLineKind, text: &str, n: u32) -> SpecDiffLine {
        SpecDiffLine {
            kind,
            text: text.to_owned(),
            old_line: (kind != SpecDiffLineKind::Added).then_some(n),
            new_line: (kind != SpecDiffLineKind::Removed).then_some(n),
        }
    }

    fn file(path: &str, texts: &[&str]) -> CardDiffFile {
        let lines: Vec<SpecDiffLine> = (1u32..)
            .zip(texts)
            .map(|(n, t)| line(SpecDiffLineKind::Added, t, n))
            .collect();
        let count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
        CardDiffFile {
            path: path.to_owned(),
            old_path: None,
            status: DiffFileStatus::Modified,
            insertions: count,
            deletions: 2,
            is_binary: false,
            is_image: false,
            is_large_or_generated: false,
            patch_hash: Blake3Hash::new("h"),
            viewed: false,
            hunks: Some(vec![DiffHunk {
                old_start: 3,
                old_lines: 0,
                new_start: 4,
                new_lines: count,
                header: "@@ -3,0 +4 @@ fn sk-secret()".to_owned(),
                lines,
            }]),
        }
    }

    /// Replaces `sk-secret` and, one mark per line, a private key block from its BEGIN line to
    /// its END line: the shape of the daemon's mask.
    fn fake_mask(text: &str) -> Cow<'_, str> {
        let mut in_block = false;
        let lines: Vec<String> = (text.split('\n'))
            .map(|l| {
                in_block |= l.contains("-----BEGIN");
                let out = if in_block {
                    "[x]".to_owned()
                } else {
                    l.replace("sk-secret", "[x]")
                };
                in_block &= !l.contains("-----END");
                out
            })
            .collect();
        let out = lines.join("\n");
        if out == text {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(out)
        }
    }

    const KEY: [&str; 7] = [
        "let a = 1;",
        "-----BEGIN RSA PRIVATE KEY-----",
        "MIIEpAIBAAKCAQEA",
        "q1w2e3r4t5y6",
        "zxcvbnm",
        "-----END RSA PRIVATE KEY-----",
        "let b = 2;",
    ];

    fn same_mask(text: &str) -> Cow<'_, str> {
        Cow::Borrowed(text)
    }

    /// Gives back one line for a text that holds a key block: another number of lines.
    fn squash_mask(text: &str) -> Cow<'_, str> {
        if text.contains("BEGIN") {
            Cow::Borrowed("[x]")
        } else {
            Cow::Borrowed(text)
        }
    }

    fn first_hunk(file: &CardDiffFile) -> Result<&DiffHunk, &'static str> {
        file.hunks.as_ref().and_then(|h| h.first()).ok_or("a hunk")
    }

    #[test]
    fn mask_change_files_masks_paths_headers_and_lines_and_counts_the_marks() -> TestResult {
        let mut renamed = file("src/sk-secret.rs", &KEY);
        renamed.old_path = Some("old/sk-secret.rs".to_owned());
        let before = renamed.clone();
        let out = mask_change_files(vec![renamed], &fake_mask);
        let masked = out.files.first().ok_or("one file")?;
        assert_eq!(
            (masked.path.as_str(), masked.old_path.as_deref()),
            ("src/[x].rs", Some("old/[x].rs"))
        );
        let (hunk, was) = (first_hunk(masked)?, first_hunk(&before)?);
        assert_eq!(hunk.header, "@@ -3,0 +4 @@ fn [x]()");
        let texts: Vec<&str> = hunk.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "let a = 1;",
                "[x]",
                "[x]",
                "[x]",
                "[x]",
                "[x]",
                "let b = 2;"
            ]
        );
        for (got, old) in hunk.lines.iter().zip(&was.lines) {
            assert_eq!(
                (got.kind, got.old_line, got.new_line),
                (old.kind, old.old_line, old.new_line)
            );
        }
        assert_eq!((hunk.old_start, hunk.new_start, hunk.new_lines), (3, 4, 7));
        assert_eq!(
            (masked.insertions, masked.deletions, masked.status),
            (7, 2, before.status)
        );
        // Five lines of the key block, two paths and the header.
        assert_eq!(out.secrets_removed, 8);

        let clean = file("src/lib.rs", &["fn main() {}"]);
        let same = mask_change_files(vec![clean.clone()], &same_mask);
        assert_eq!((same.files, same.secrets_removed), (vec![clean], 0));

        let out = mask_change_files(vec![file("a.rs", &KEY)], &squash_mask);
        let lines = &first_hunk(out.files.first().ok_or("one file")?)?.lines;
        assert!(lines.len() == 7 && lines.iter().all(|l| l.text == SECRET_REMOVED_MARK));
        assert_eq!(lines.last().and_then(|l| l.new_line), Some(7));
        assert_eq!(out.secrets_removed, 7);
        Ok(())
    }

    #[test]
    fn one_line_is_one_short_line_without_controls_or_direction_marks() {
        let text = "Fix\tthe\r\nparser\u{202e}\u{7} now\u{2066} sk-\u{200f}secret ok";
        let got = one_line(text, 200, &fake_mask);
        assert_eq!(got, "Fix the parser now [x] ok");
        let short = one_line(text, 9, &fake_mask);
        assert_eq!(short, "Fix the p");
        for out in [got, short] {
            assert!(
                !out.chars().any(|c| c.is_control() || is_direction_mark(c)),
                "{out}"
            );
        }
    }

    #[test]
    fn fit_change_files_lists_300_files_and_cuts_lines_from_the_last_file_first() -> TestResult {
        let many: Vec<CardDiffFile> = (0..305)
            .map(|i| file(&format!("f{i}.rs"), &["x"]))
            .collect();
        let summary = change_summary(&many);
        assert_eq!(
            (summary.files.len(), summary.insertions, summary.deletions),
            (300, 305, 610)
        );
        let fitted = fit_change_files(many, CHANGE_SET_MAX_FILES, u64::MAX);
        assert_eq!(
            (fitted.files.len(), fitted.files_left_out, fitted.cut),
            (300, 5, false)
        );

        let long = vec!["a line of code"; 200];
        let three = vec![
            file("a.rs", &long),
            file("b.rs", &long),
            file("c.rs", &long),
        ];
        let whole = u64::try_from(serde_json::to_vec(&three)?.len())?;
        let fitted = fit_change_files(three.clone(), CHANGE_SET_MAX_FILES, whole);
        assert_eq!((fitted.files, fitted.cut), (three.clone(), false));

        let fitted = fit_change_files(three.clone(), CHANGE_SET_MAX_FILES, whole - 10);
        assert!(fitted.cut && fitted.files_left_out == 0);
        let kept: Vec<bool> = fitted.files.iter().map(|f| f.hunks.is_some()).collect();
        assert_eq!(kept, [true, true, false]);
        assert!(u64::try_from(serde_json::to_vec(&fitted.files)?.len())? <= whole - 10);
        let last = &fitted.files[2];
        assert!(last.is_large_or_generated);
        assert_eq!(
            (
                last.path.as_str(),
                last.status,
                last.insertions,
                last.deletions
            ),
            ("c.rs", DiffFileStatus::Modified, 200, 2)
        );

        let tiny = fit_change_files(three, CHANGE_SET_MAX_FILES, 10);
        assert!(tiny.cut && tiny.files.len() == 3 && tiny.files.iter().all(|f| f.hunks.is_none()));
        Ok(())
    }

    fn delivery(
        id: &str,
        folder: &str,
        at: i64,
        sets: &[&str],
        taken_back: bool,
    ) -> DeliveryRecord {
        DeliveryRecord {
            delivery_id: DeliveryId::new(id),
            repo: "/repo".into(),
            target_branch: "main".to_owned(),
            previous_head: "a".to_owned(),
            delivered_head: "b".to_owned(),
            delivered_at_utc_ms: at,
            session_id: Some(SessionId::new("ses_1")),
            folder_id: Some(folder.to_owned()),
            cards: None,
            change_sets: Some(sets.iter().map(|s| ChangeSetId::new(*s)).collect()),
            identity_source: None,
            taken_back: taken_back.then(|| TakenBackMark {
                revert_commit: "c".to_owned(),
                taken_back_at_utc_ms: at + 1,
            }),
        }
    }

    #[test]
    fn delivered_change_sets_names_the_latest_delivery_and_its_take_back() {
        let records = [
            delivery("dlv_2", "fld_1", 20, &["chs_2"], false),
            delivery("dlv_1", "fld_1", 10, &["chs_1", "chs_2"], true),
            delivery("dlv_3", "fld_2", 30, &["chs_3"], false),
        ];
        let got = delivered_change_sets(&records, "fld_1");
        let want = BTreeMap::from([
            (ChangeSetId::new("chs_1"), (DeliveryId::new("dlv_1"), true)),
            (ChangeSetId::new("chs_2"), (DeliveryId::new("dlv_2"), false)),
        ]);
        assert_eq!(got, want);
        assert!(delivered_change_sets(&records, "fld_9").is_empty());
    }

    fn gate(
        kind: GateKind,
        turn: &str,
        card: Option<&str>,
        can_send_back: Option<bool>,
    ) -> OpenGate {
        OpenGate {
            gate_id: GateId::new("gat_1"),
            session_id: SessionId::new("ses_1"),
            kind,
            version: NonZeroU32::MIN,
            prompt: "Review".to_owned(),
            turn_id: Some(TurnId::new(turn)),
            card_id: card.map(CardId::new),
            node_id: None,
            opened_at_utc_ms: 1,
            closed_note: None,
            run_id: None,
            sends_back: can_send_back,
        }
    }

    #[test]
    fn review_holding_delivery_names_only_a_turns_open_review_with_a_change_there() {
        let changes = [change("trn_a", 1, "fld_1", "A", "B")];
        let review = gate(GateKind::ApproveOutput, "trn_a", None, None);
        let cases = [
            ("step review", review.clone(), "fld_1", 1, Some("trn_a")),
            (
                "review node",
                gate(GateKind::NodeHumanReview, "trn_a", None, Some(true)),
                "fld_1",
                1,
                Some("trn_a"),
            ),
            (
                "card review",
                gate(GateKind::ApproveCard, "trn_a", Some("crd_1"), None),
                "fld_1",
                1,
                None,
            ),
            (
                "cannot send back",
                gate(GateKind::NodeHumanReview, "trn_a", None, Some(false)),
                "fld_1",
                1,
                None,
            ),
            (
                "no send-back kind",
                gate(GateKind::SelectItems, "trn_a", None, None),
                "fld_1",
                1,
                None,
            ),
            (
                "no change on turn",
                gate(GateKind::ApproveOutput, "trn_b", None, None),
                "fld_1",
                1,
                None,
            ),
            ("another folder", review.clone(), "fld_2", 1, None),
            ("another round", review, "fld_1", 2, None),
        ];
        for (name, open, folder, round, want) in cases {
            let got = review_holding_delivery(&[open], &changes, folder, round);
            assert_eq!(got, want.map(TurnId::new), "{name}");
        }
    }

    #[test]
    fn change_set_rules_read_no_file_and_start_no_process() -> TestResult {
        let source = include_str!("change_sets.rs");
        let code = source.split("#[cfg(test)]").next().ok_or("code")?;
        for io in [
            "std::fs",
            "std::process",
            "std::net",
            "std::env",
            "tokio",
            "Command",
            "File::",
        ] {
            assert!(!code.contains(io), "{io}");
        }
        Ok(())
    }
}
