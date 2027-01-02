//! Reviewing media: where a comment is pinned on a picture, a sound or a video, the candidate a
//! reviewer chose in place of the one the agent took, the before and after of a changed asset,
//! where a kept asset is used, and the assets a shared session report carries.
//!
//! Types and constants only; the rules live in `flow-engine`. Every record lives in the
//! workspace's store. A comment or a compare points at [`AssetCatalogId`] values; a candidate
//! stays `(AssetTryId, index)`.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AssetCatalogId, AssetKind, AssetMeasures, AssetTryId, CardId, ProjectId, ReviewComment,
    ReviewCommentId, SessionId, TurnId,
};

/// The largest picture a shared report puts inline.
pub const REPORT_INLINE_ASSET_MAX_BYTES: u64 = 200 * 1024;
/// All pictures one shared report puts inline, together.
pub const REPORT_INLINE_TOTAL_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Assets one report manifest lists.
pub const REPORT_ASSETS_MAX: u32 = 500;
/// The text of one side of an SVG compare, shown as plain lines and never as markup.
pub const SVG_DIFF_TEXT_MAX_BYTES: u64 = 64 * 1024;

/// Where a comment on a kept asset is pinned. A place on a picture is a fraction of its width
/// and height from the top-left corner, `0.0` to `1.0`, so it holds at any display size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MediaCommentAnchor {
    ImagePoint {
        #[specta(type = specta_typescript::Number)]
        x_norm: f64,
        #[specta(type = specta_typescript::Number)]
        y_norm: f64,
    },
    ImageBox {
        #[specta(type = specta_typescript::Number)]
        x_norm: f64,
        #[specta(type = specta_typescript::Number)]
        y_norm: f64,
        #[specta(type = specta_typescript::Number)]
        width_norm: f64,
        #[specta(type = specta_typescript::Number)]
        height_norm: f64,
    },
    /// A moment of a sound or a video, or a stretch of it when `end_ms` is set.
    MediaTimestamp {
        #[specta(type = specta_typescript::Number)]
        start_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        end_ms: Option<u64>,
    },
    /// The reviewer takes another candidate of the try that made the asset, from 0.
    CandidateChoice {
        try_id: AssetTryId,
        candidate_index: u32,
    },
}

/// One side of an asset compare.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetDiffSide {
    /// The kept row this side shows, served by `…/assets/{asset_id}/content`. None: the file of
    /// `commit_sha`, which was never kept, served by the card's `diff/raw`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<AssetCatalogId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    /// The linked folder of the file. None: the workspace folder itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    pub relative_path: String,
    pub kind: AssetKind,
    pub mime: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measures: Option<AssetMeasures>,
    /// An SVG only: its text, at most [`SVG_DIFF_TEXT_MAX_BYTES`], compared as plain lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_text: Option<String>,
}

/// `GET /api/sessions/{id}/assets/{asset_id}/diff-pair`: the asset before and after, against
/// its previous kept version or the commit the card started from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "change", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "one answer per request; boxing buys nothing and preserves Specta wire shape"
)]
pub enum AssetDiffPair {
    Added {
        after: AssetDiffSide,
    },
    Modified {
        before: AssetDiffSide,
        after: AssetDiffSide,
    },
    Removed {
        before: AssetDiffSide,
    },
}

/// `POST /api/sessions/{id}/cards/{card_id}/select-candidate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SelectCandidateRequest {
    pub asset_id: AssetCatalogId,
    /// Which candidate of the asset's try, from 0.
    pub candidate_index: u32,
    /// The reviewer's words with the choice. Left out: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A candidate the reviewer chose in place of the one the agent took. Kept in the workspace
/// store until the card's next run writes it onto the card's branch; when nothing else was asked,
/// that run starts no CLI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CandidateSwap {
    /// The `CandidateChoice` comment that records the choice: one swap per comment.
    pub comment_id: ReviewCommentId,
    pub session_id: SessionId,
    pub card_id: CardId,
    pub asset_id: AssetCatalogId,
    pub try_id: AssetTryId,
    pub candidate_index: u32,
    #[specta(type = specta_typescript::Number)]
    pub created_at_ms: i64,
    /// When the run wrote the candidate. None: still waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub applied_at_ms: Option<i64>,
}

/// What `select-candidate` recorded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SelectCandidateResponse {
    pub comment: ReviewComment,
    pub swap: CandidateSwap,
}

/// Where a kept asset is used, for the links of its detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum AssetUsedBy {
    /// A card that was given the asset or holds a comment on it.
    Card { card_id: CardId },
    /// A turn whose output holds the asset.
    Turn { turn_id: TurnId },
    /// The project's art direction holds the asset's bytes as a reference picture.
    ArtDirectionReference { project_id: ProjectId },
}

/// One asset of a shared session report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReportAssetEntry {
    pub asset_id: AssetCatalogId,
    pub relative_path: String,
    pub kind: AssetKind,
    pub mime: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measures: Option<AssetMeasures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The bytes in RFC 4648 base64: only a PNG, JPEG, GIF or WebP picture of at most
    /// [`REPORT_INLINE_ASSET_MAX_BYTES`] while the report stays within
    /// [`REPORT_INLINE_TOTAL_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_base64: Option<String>,
    /// Listed only: too large, over the report's total, or not a picture.
    pub omitted_large_binary: bool,
}

/// `GET /api/sessions/{id}/assets/report-manifest`: the session's newest assets, at most
/// [`REPORT_ASSETS_MAX`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionReportAssetManifest {
    pub entries: Vec<ReportAssetEntry>,
    /// The bytes put inline, before base64.
    #[specta(type = specta_typescript::Number)]
    pub inlined_bytes: u64,
    /// The session holds more assets than the manifest lists.
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AssetCatalogRecord, AssetDetailResponse, AssetTaken, HarnessModelDef, NewReviewComment,
        SaveAssetToolArgs,
    };
    use serde_json::{Value, json};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `old` read as a `T` and written again.
    fn again<T: serde::de::DeserializeOwned + Serialize>(old: &Value) -> serde_json::Result<Value> {
        serde_json::to_value(serde_json::from_value::<T>(old.clone())?)
    }

    #[test]
    fn new_types_have_their_wire_shapes() -> TestResult {
        let side = json!({"asset_id": "asc_1", "relative_path": "assets/hero.png",
            "kind": "Image", "mime": "image/png", "size_bytes": 4, "version": 2,
            "measures": {"width_px": 64, "height_px": 32}});
        let base = json!({"commit_sha": "abc1234", "relative_path": "assets/hero.svg",
            "kind": "Image", "mime": "image/svg+xml", "size_bytes": 9, "svg_text": "<svg/>"});
        type Again = fn(&Value) -> serde_json::Result<Value>;
        let cases: [(Again, Value); 13] = [
            (
                again::<MediaCommentAnchor>,
                json!({"kind": "image_point", "x_norm": 0.25, "y_norm": 0.5}),
            ),
            (
                again::<MediaCommentAnchor>,
                json!({"kind": "image_box", "x_norm": 0.1, "y_norm": 0.2, "width_norm": 0.3, "height_norm": 0.4}),
            ),
            (
                again::<MediaCommentAnchor>,
                json!({"kind": "media_timestamp", "start_ms": 1500}),
            ),
            (
                again::<MediaCommentAnchor>,
                json!({"kind": "media_timestamp", "start_ms": 1500, "end_ms": 2750}),
            ),
            (
                again::<MediaCommentAnchor>,
                json!({"kind": "candidate_choice", "try_id": "ast_1", "candidate_index": 2}),
            ),
            (
                again::<AssetDiffPair>,
                json!({"change": "added", "after": side}),
            ),
            (
                again::<AssetDiffPair>,
                json!({"change": "modified", "before": base, "after": side}),
            ),
            (
                again::<AssetDiffPair>,
                json!({"change": "removed", "before": side}),
            ),
            (
                again::<SelectCandidateRequest>,
                json!({"asset_id": "asc_1", "candidate_index": 1}),
            ),
            (
                again::<AssetUsedBy>,
                json!({"by": "art_direction_reference", "project_id": "prj_1"}),
            ),
            (
                again::<CandidateSwap>,
                json!({"comment_id": "cmt_1", "session_id": "ses_1", "card_id": "crd_1",
                    "asset_id": "asc_1", "try_id": "ast_1", "candidate_index": 1,
                    "created_at_ms": 5}),
            ),
            (
                again::<SessionReportAssetManifest>,
                json!({"entries": [
                    {"asset_id": "asc_1", "relative_path": "assets/hero.png", "kind": "Image",
                     "mime": "image/png", "size_bytes": 4, "inline_base64": "iVBO",
                     "omitted_large_binary": false},
                    {"asset_id": "asc_2", "relative_path": "assets/theme.ogg", "kind": "Audio",
                     "mime": "audio/ogg", "size_bytes": 900000, "omitted_large_binary": true}
                ], "inlined_bytes": 4, "truncated": false}),
            ),
            (
                again::<HarnessModelDef>,
                json!({"id": "m", "label": "M", "efforts": [], "supports_vision": false}),
            ),
        ];
        for (write_again, wire) in cases {
            assert_eq!(write_again(&wire)?, wire);
        }
        let point = MediaCommentAnchor::ImagePoint {
            x_norm: 0.25,
            y_norm: 0.5,
        };
        assert_eq!(
            serde_json::to_value(point)?,
            json!({"kind": "image_point", "x_norm": 0.25, "y_norm": 0.5})
        );
        Ok(())
    }

    #[test]
    fn media_fields_are_optional_and_old_json_reads_back_unchanged() -> TestResult {
        let line_comment = json!({
            "id": "cmt_1", "session_id": "ses_1", "card_id": "crd_1", "folder_id": "fld_1",
            "commit_sha": "abc1234", "path": "src/lib.rs", "side": "New", "start_line": 3,
            "end_line": 4, "line_text": "a\nb", "body": "Why?", "state": "Draft",
            "anchor_status": "Anchored", "created_at_ms": 1, "updated_at_ms": 2
        });
        let new_line_comment = json!({
            "commit_sha": "abc1234", "path": "src/lib.rs", "side": "Old", "start_line": 1,
            "end_line": 1, "line_text": "a", "body": "Why?"
        });
        let pin = json!({"kind": "image_box", "x_norm": 0.1, "y_norm": 0.2,
            "width_norm": 0.3, "height_norm": 0.4});
        let mut pinned = line_comment.clone();
        pinned["asset_id"] = json!("asc_1");
        pinned["media_anchor"] = pin.clone();
        let mut new_pinned = new_line_comment.clone();
        new_pinned["asset_id"] = json!("asc_1");
        new_pinned["media_anchor"] = pin;
        let handle = json!({"hash": "h", "kind": "Image", "mime": "image/png", "size_bytes": 4,
            "filename": "hero.png", "producer_node": "artist"});
        let record = json!({
            "id": "asc_1", "run_id": "run_1", "node_id": "artist", "iteration": 0,
            "relative_path": "assets/hero.glb", "file": handle, "made_by": {"by": "not_reported"},
            "version": 1, "collected_at_utc_ms": 5,
            "source_path": "work/hero.blend", "preview_file": handle
        });
        let detail = json!({"asset": record, "versions": [], "in_project": "same",
            "used_by": [{"by": "card", "card_id": "crd_1"}, {"by": "turn", "turn_id": "trn_1"}]});
        type Again = fn(&Value) -> serde_json::Result<Value>;
        let cases: [(Again, Value); 8] = [
            (again::<ReviewComment>, line_comment),
            (again::<ReviewComment>, pinned),
            (again::<NewReviewComment>, new_line_comment),
            (again::<NewReviewComment>, new_pinned),
            (again::<AssetCatalogRecord>, record),
            (again::<AssetDetailResponse>, detail),
            (
                again::<AssetTaken>,
                json!({"relative_path": "assets/hero.glb", "candidates": [], "taken_index": 0,
                    "at_utc_ms": 1, "source_path": "work/hero.blend", "preview_file": handle}),
            ),
            (
                again::<SaveAssetToolArgs>,
                json!({"name": "hero", "files": ["hero.glb"], "source_path": "work/hero.blend",
                    "preview_file": "work/hero.png"}),
            ),
        ];
        for (write_again, wire) in cases {
            assert_eq!(write_again(&wire)?, wire);
        }
        Ok(())
    }
}
