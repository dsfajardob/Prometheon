//! Pure inline diff review comment re-anchoring and developer brief rendering
//! (EPC-008 FTR-COMMENT).

use std::{collections::BTreeMap, fmt::Write};

use flow_contracts::{
    CardId, MediaCommentAnchor, ReviewComment, ReviewCommentAnchorStatus, ReviewCommentSide,
    ReviewCommentState, TurnId,
};

use crate::media_review::{MediaBriefContext, format_media_anchor};

fn matches_at(file_lines: &[String], start_idx: usize, quoted: &[&str]) -> bool {
    let Some(end_idx) = start_idx.checked_add(quoted.len()) else {
        return false;
    };
    file_lines
        .get(start_idx..end_idx)
        .is_some_and(|window| window.iter().map(String::as_str).eq(quoted.iter().copied()))
}

fn reanchor_one(comment: &ReviewComment, files: &BTreeMap<String, Vec<String>>) -> ReviewComment {
    let mut out = comment.clone();
    if comment.media_anchor.is_some() {
        return out;
    }
    match comment.side {
        ReviewCommentSide::Old => return out,
        ReviewCommentSide::New => {}
    }

    let Some(file_lines) = files.get(&comment.path) else {
        out.anchor_status = ReviewCommentAnchorStatus::LineChanged;
        return out;
    };

    let quoted: Vec<&str> = comment.line_text.split('\n').collect();
    let original_idx = comment
        .start_line
        .checked_sub(1)
        .and_then(|idx| usize::try_from(idx).ok());
    let span_matches = comment
        .end_line
        .checked_sub(comment.start_line)
        .and_then(|diff| usize::try_from(diff).ok())
        .and_then(|diff| diff.checked_add(1))
        == Some(quoted.len());

    if span_matches && original_idx.is_some_and(|idx| matches_at(file_lines, idx, &quoted)) {
        out.anchor_status = ReviewCommentAnchorStatus::Anchored;
        return out;
    }

    if file_lines.len() >= quoted.len() {
        let max_start = file_lines.len() - quoted.len();
        let mut found = (0..=max_start).filter(|&idx| matches_at(file_lines, idx, &quoted));
        if let (Some(idx), None) = (found.next(), found.next())
            && let (Ok(new_start), Ok(new_end)) = (
                u32::try_from(idx.saturating_add(1)),
                u32::try_from(idx.saturating_add(quoted.len())),
            )
        {
            out.start_line = new_start;
            out.end_line = new_end;
            out.anchor_status = ReviewCommentAnchorStatus::Anchored;
            return out;
        }
    }

    out.anchor_status = ReviewCommentAnchorStatus::LineChanged;
    out
}

/// Re-anchors inline diff review comments strictly by exact quoted text against the new side's
/// lines of each file.
///
/// - A `New`-side comment whose quoted lines still stand at its original `start_line..=end_line`
///   stays anchored there.
/// - Otherwise, if its quoted lines appear at exactly one place in the file, it moves there and
///   is marked [`ReviewCommentAnchorStatus::Anchored`].
/// - If the file is missing, the quoted lines disappeared, or they appear at more than one place,
///   the comment is marked [`ReviewCommentAnchorStatus::LineChanged`] and keeps its original
///   `line_text`, `start_line`, and `end_line` (never guessing).
/// - `Old`-side comments and media-anchored comments are returned unchanged without scanning text.
#[must_use]
pub fn reanchor_comments(
    comments: &[ReviewComment],
    files: &BTreeMap<String, Vec<String>>,
) -> Vec<ReviewComment> {
    comments
        .iter()
        .map(|comment| reanchor_one(comment, files))
        .collect()
}

/// The field to name when a review comment does not have exactly one subject, or `None` when it
/// has one: a card (`card_id`, not empty), or a step in a round (`turn_id`, not empty, and `round`).
#[must_use]
pub fn comment_subject_error(comment: &ReviewComment) -> Option<&'static str> {
    let card = comment.card_id.as_ref().map(CardId::as_str);
    let turn = comment.turn_id.as_ref().map(TurnId::as_str);
    match (card, turn, comment.round) {
        (Some(card), None, None) => card.is_empty().then_some("card_id"),
        (None, Some(turn), Some(_)) => turn.is_empty().then_some("turn_id"),
        (Some(_), Some(_), _) | (None, None, Some(_)) => Some("turn_id"),
        (Some(_), None, Some(_)) | (None, Some(_), None) => Some("round"),
        (None, None, None) => Some("card_id"),
    }
}

const IN_PLACE_EDIT_HINT: &str = "Hint: Your CLI supports image generation/editing — prefer editing the existing image in place around the pinned coordinates (passing the current file as a reference) instead of regenerating from scratch.";

fn sanitize_inline(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Formats a card's [`ReviewCommentState::Open`] comments into the text a developer's next run
/// reads, ordered by file path and line number. Returns an empty string when no comments are open.
#[must_use]
pub fn open_comments_brief(comments: &[ReviewComment]) -> String {
    open_comments_brief_with_media(comments, &MediaBriefContext::default())
}

/// Formats a card's [`ReviewCommentState::Open`] comments with optional media context: resolves
/// pixel dimensions and durations from [`flow_contracts::AssetMeasures`], forwards `source_path`
/// when revising exported assets, and appends an in-place edit hint only when
/// `context.asset_generation` is `true` and an open image pin is present.
#[must_use]
pub fn open_comments_brief_with_media(
    comments: &[ReviewComment],
    context: &MediaBriefContext,
) -> String {
    let mut open: Vec<&ReviewComment> = comments
        .iter()
        .filter(|comment| comment.state == ReviewCommentState::Open)
        .collect();
    if open.is_empty() {
        return String::new();
    }

    open.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.start_line.cmp(&b.start_line))
            .then_with(|| a.end_line.cmp(&b.end_line))
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut out = String::new();
    let mut has_image_pin = false;
    for (idx, comment) in open.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n");
        }
        let asset_info = context.info_for(comment.asset_id.as_ref(), &comment.path);
        match &comment.media_anchor {
            Some(anchor) => {
                if matches!(
                    anchor,
                    MediaCommentAnchor::ImagePoint { .. } | MediaCommentAnchor::ImageBox { .. }
                ) {
                    has_image_pin = true;
                }
                let anchor_desc =
                    format_media_anchor(anchor, asset_info.and_then(|i| i.measures.as_ref()));
                let _ = write!(out, "### {} — {anchor_desc}", comment.path);
                match comment.side {
                    ReviewCommentSide::Old => out.push_str(" (old)"),
                    ReviewCommentSide::New => {}
                }
                match comment.anchor_status {
                    ReviewCommentAnchorStatus::LineChanged => out.push_str(" (file changed)"),
                    ReviewCommentAnchorStatus::Anchored => {}
                }
            }
            None => {
                let _ = write!(out, "### {}:", comment.path);
                if comment.start_line == comment.end_line {
                    let _ = write!(out, "{}", comment.start_line);
                } else {
                    let _ = write!(out, "{}-{}", comment.start_line, comment.end_line);
                }
                match comment.side {
                    ReviewCommentSide::Old => out.push_str(" (old)"),
                    ReviewCommentSide::New => {}
                }
                match comment.anchor_status {
                    ReviewCommentAnchorStatus::LineChanged => out.push_str(" (line changed)"),
                    ReviewCommentAnchorStatus::Anchored => {}
                }
                for line in comment.line_text.split('\n') {
                    out.push_str("\n> ");
                    out.push_str(line);
                }
            }
        }
        if let Some(src) = asset_info
            .and_then(|i| i.source_path.as_deref())
            .map(sanitize_inline)
            .filter(|s| !s.is_empty())
        {
            let _ = write!(
                out,
                "\nSource file: {src} (edit the source file and re-export {}).",
                sanitize_inline(&comment.path)
            );
        }
        out.push_str("\n\n");
        out.push_str(&comment.body);
    }

    if context.asset_generation && has_image_pin {
        out.push_str("\n\n");
        out.push_str(IN_PLACE_EDIT_HINT);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use flow_contracts::{
        AssetCatalogId, AssetMeasures, AssetTryId, CardId, MediaCommentAnchor, ReviewComment,
        ReviewCommentAnchorStatus, ReviewCommentId, ReviewCommentSide, ReviewCommentState,
        SessionId, TurnId,
    };

    use super::{
        IN_PLACE_EDIT_HINT, comment_subject_error, open_comments_brief,
        open_comments_brief_with_media, reanchor_comments,
    };
    use crate::media_review::{MediaBriefContext, MediaCommentAssetInfo};

    fn make_comment(
        id: &str,
        path: &str,
        side: ReviewCommentSide,
        lines: std::ops::RangeInclusive<u32>,
        line_text: &str,
        body: &str,
        state: ReviewCommentState,
    ) -> ReviewComment {
        ReviewComment {
            id: ReviewCommentId::new(id),
            session_id: SessionId::new("ses_1"),
            card_id: Some(CardId::new("crd_1")),
            turn_id: None,
            round: None,
            folder_id: "fld_1".to_owned(),
            commit_sha: "deadbeef".to_owned(),
            path: path.to_owned(),
            side,
            start_line: *lines.start(),
            end_line: *lines.end(),
            line_text: line_text.to_owned(),
            body: body.to_owned(),
            state,
            developer_answer: None,
            anchor_status: ReviewCommentAnchorStatus::Anchored,
            created_at_ms: 100,
            updated_at_ms: 100,
            asset_id: None,
            media_anchor: None,
        }
    }

    #[test]
    fn a_comment_has_exactly_one_subject_a_card_or_a_step_in_a_round() {
        let card = make_comment(
            "c",
            "a.rs",
            ReviewCommentSide::New,
            1..=1,
            "x",
            "b",
            ReviewCommentState::Draft,
        );
        let (crd, trn) = (
            |v: &str| Some(CardId::new(v)),
            |v: &str| Some(TurnId::new(v)),
        );
        let cases = [
            (crd("crd_1"), None, None, None),
            (None, trn("trn_1"), Some(1), None),
            (None, None, None, Some("card_id")),
            (crd(""), None, None, Some("card_id")),
            (None, trn(""), Some(1), Some("turn_id")),
            (None, trn("trn_1"), None, Some("round")),
            (None, None, Some(1), Some("turn_id")),
            (crd("crd_1"), trn("trn_1"), Some(1), Some("turn_id")),
            (crd("crd_1"), None, Some(1), Some("round")),
        ];
        for (card_id, turn_id, round, expected) in cases {
            let comment = ReviewComment {
                card_id,
                turn_id,
                round,
                ..card.clone()
            };
            assert_eq!(comment_subject_error(&comment), expected, "{comment:?}");
        }
    }

    #[test]
    fn reanchor_handles_stay_one_line_multi_line_missing_and_duplicate() {
        use ReviewCommentAnchorStatus::{Anchored, LineChanged};
        use ReviewCommentSide::{New, Old};

        let file_lines = [
            "// header",
            "let dup = 0;",
            "fn alpha() {",
            "    let one = 1;",
            "    let two = 2;",
            "}",
            "let single = 42;",
            "let dup = 0;",
        ]
        .map(str::to_owned)
        .to_vec();
        let files = BTreeMap::from([("src/lib.rs".to_owned(), file_lines)]);

        let cases = [
            (
                "stay_even_if_dup",
                "src/lib.rs",
                New,
                2..=2,
                "let dup = 0;",
                2,
                2,
                Anchored,
            ),
            (
                "one_line_move",
                "src/lib.rs",
                New,
                3..=3,
                "let single = 42;",
                7,
                7,
                Anchored,
            ),
            (
                "multi_line_move",
                "src/lib.rs",
                New,
                1..=3,
                "fn alpha() {\n    let one = 1;\n    let two = 2;",
                3,
                5,
                Anchored,
            ),
            (
                "disappeared",
                "src/lib.rs",
                New,
                4..=5,
                "gone1\ngone2",
                4,
                5,
                LineChanged,
            ),
            (
                "appears_twice",
                "src/lib.rs",
                New,
                5..=5,
                "let dup = 0;",
                5,
                5,
                LineChanged,
            ),
            (
                "file_missing",
                "src/gone.rs",
                New,
                1..=1,
                "fn gone() {}",
                1,
                1,
                LineChanged,
            ),
            (
                "old_untouched",
                "src/lib.rs",
                Old,
                9..=9,
                "removed();",
                9,
                9,
                Anchored,
            ),
        ];

        let input: Vec<ReviewComment> = cases
            .iter()
            .map(|(id, path, side, range, text, ..)| {
                make_comment(
                    id,
                    path,
                    *side,
                    range.clone(),
                    text,
                    "note",
                    ReviewCommentState::Open,
                )
            })
            .collect();
        let output = reanchor_comments(&input, &files);
        assert_eq!(output.len(), cases.len());
        for ((label, _, _, _, quoted, exp_s, exp_e, exp_st), got) in cases.iter().zip(output.iter())
        {
            assert_eq!(
                (
                    got.start_line,
                    got.end_line,
                    got.anchor_status,
                    got.line_text.as_str()
                ),
                (*exp_s, *exp_e, *exp_st, *quoted),
                "{label}"
            );
        }
    }

    #[test]
    fn open_comments_brief_orders_by_file_and_line_and_skips_non_open() {
        use ReviewCommentSide::New;
        use ReviewCommentState::{Draft, Open, Resolved};

        let mut moved = make_comment(
            "c_b",
            "src/b.rs",
            New,
            10..=12,
            "fn f() {\n    todo!()\n}",
            "Handle the error path.",
            Open,
        );
        moved.anchor_status = ReviewCommentAnchorStatus::LineChanged;
        let comments = vec![
            moved,
            make_comment("c_d", "src/a.rs", New, 1..=1, "draft", "Skip draft", Draft),
            make_comment(
                "c_r",
                "src/a.rs",
                New,
                2..=2,
                "done",
                "Skip resolved",
                Resolved,
            ),
            make_comment(
                "c_a2",
                "src/a.rs",
                New,
                8..=8,
                "let y = 2;",
                "Rename y.",
                Open,
            ),
            make_comment(
                "c_a1",
                "src/a.rs",
                New,
                4..=4,
                "let x = 1;",
                "Use constant.",
                Open,
            ),
        ];

        let expected = "### src/a.rs:4\n> let x = 1;\n\nUse constant.\n\n\
            ### src/a.rs:8\n> let y = 2;\n\nRename y.\n\n\
            ### src/b.rs:10-12 (line changed)\n> fn f() {\n>     todo!()\n> }\n\n\
            Handle the error path.";
        assert_eq!(open_comments_brief(&comments), expected);
        assert_eq!(open_comments_brief(&comments[1..3]), "");
    }

    #[test]
    fn reanchor_preserves_media_comments_without_scanning_file_text() {
        let mut media = make_comment(
            "c_m",
            "assets/hero.png",
            ReviewCommentSide::New,
            0..=0,
            "",
            "Brighten eyes.",
            ReviewCommentState::Open,
        );
        media.asset_id = Some(AssetCatalogId::new("asc_1"));
        media.media_anchor = Some(MediaCommentAnchor::ImagePoint {
            x_norm: 0.25,
            y_norm: 0.5,
        });
        assert_eq!(
            reanchor_comments(std::slice::from_ref(&media), &BTreeMap::new()),
            vec![media]
        );
    }

    #[test]
    fn open_comments_brief_formats_media_anchors_source_path_and_edit_hint() {
        let media = |id, path, asset: Option<&str>, ts, anchor, body| {
            let mut c = make_comment(
                id,
                path,
                ReviewCommentSide::New,
                0..=0,
                "",
                body,
                ReviewCommentState::Open,
            );
            c.created_at_ms = ts;
            c.asset_id = asset.map(AssetCatalogId::new);
            c.media_anchor = Some(anchor);
            c
        };
        let comments = vec![
            media(
                "c_1",
                "assets/hero.png",
                Some("asc_hero"),
                100,
                MediaCommentAnchor::ImagePoint {
                    x_norm: 0.25,
                    y_norm: 0.5,
                },
                "Soften the shadow.",
            ),
            media(
                "c_2",
                "assets/hero.png",
                Some("asc_hero"),
                101,
                MediaCommentAnchor::ImageBox {
                    x_norm: 0.1,
                    y_norm: 0.2,
                    width_norm: 0.3,
                    height_norm: 0.4,
                },
                "Sharpen the emblem.",
            ),
            media(
                "c_3",
                "assets/theme.ogg",
                None,
                102,
                MediaCommentAnchor::MediaTimestamp {
                    start_ms: 1500,
                    end_ms: Some(2750),
                },
                "Remove the pop.",
            ),
            media(
                "c_4",
                "assets/prop.glb",
                Some("asc_prop"),
                103,
                MediaCommentAnchor::CandidateChoice {
                    try_id: AssetTryId::new("ast_9"),
                    candidate_index: 1,
                },
                "Take candidate 2.",
            ),
        ];
        let mut ctx = MediaBriefContext::default();
        ctx.assets_by_id.insert(
            AssetCatalogId::new("asc_hero"),
            MediaCommentAssetInfo {
                measures: Some(AssetMeasures {
                    width_px: Some(1000),
                    height_px: Some(500),
                    ..AssetMeasures::default()
                }),
                source_path: Some("work/hero.aseprite".to_owned()),
            },
        );
        ctx.assets_by_id.insert(
            AssetCatalogId::new("asc_prop"),
            MediaCommentAssetInfo {
                measures: None,
                source_path: Some("work/prop.blend".to_owned()),
            },
        );

        let without_gen = open_comments_brief_with_media(&comments, &ctx);
        for snippet in [
            "### assets/hero.png — point (0.25, 0.5; 250, 250 px of 1000x500 px)",
            "### assets/hero.png — box (0.1, 0.2, 0.3x0.4; 100, 100, 300x200 px of 1000x500 px)",
            "Source file: work/hero.aseprite",
            "### assets/prop.glb — candidate #2 (index 1, try ast_9)",
            "Source file: work/prop.blend",
            "### assets/theme.ogg — timestamp 00:01.500-00:02.750",
        ] {
            assert!(without_gen.contains(snippet), "missing: {snippet}");
        }
        assert!(!without_gen.contains(IN_PLACE_EDIT_HINT));

        ctx.asset_generation = true;
        assert!(open_comments_brief_with_media(&comments, &ctx).ends_with(IN_PLACE_EDIT_HINT));
        assert!(
            !open_comments_brief_with_media(&comments[2..3], &ctx).contains(IN_PLACE_EDIT_HINT)
        );
    }
}
