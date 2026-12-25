//! Pure media review rules (EPC-015 FTR-MEDIA): anchor validation, coordinate and timestamp
//! formatting, passive raster image checks, internal RFC 4648 base64 encoding, and `<= 200 KiB`
//! shared report asset manifests.

use std::collections::BTreeMap;

use flow_contracts::{
    ASSET_CANDIDATES_MAX, AssetCatalogId, AssetCatalogRecord, AssetMeasures, FieldValidationError,
    MediaCommentAnchor, REPORT_ASSETS_MAX, REPORT_INLINE_ASSET_MAX_BYTES,
    REPORT_INLINE_TOTAL_MAX_BYTES, ReportAssetEntry, SessionReportAssetManifest,
};

const PASSIVE_RASTER_IMAGE_MIMES: [&str; 4] =
    ["image/png", "image/jpeg", "image/gif", "image/webp"];
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Per-asset metadata used when formatting media review comments into a send-back brief.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaCommentAssetInfo {
    pub measures: Option<AssetMeasures>,
    pub source_path: Option<String>,
}

/// Optional media context passed to [`crate::review_comments::open_comments_brief_with_media`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaBriefContext {
    /// Kept asset metadata keyed by [`AssetCatalogId`].
    pub assets_by_id: BTreeMap<AssetCatalogId, MediaCommentAssetInfo>,
    /// Fallback metadata keyed by workspace-relative path when a comment has no `asset_id`.
    pub assets_by_path: BTreeMap<String, MediaCommentAssetInfo>,
    /// True when the receiving agent's CLI supports native image generation/editing.
    pub asset_generation: bool,
}

impl MediaBriefContext {
    /// Builds context from kept asset catalog records (highest version per path as fallback).
    #[must_use]
    pub fn from_records(records: &[AssetCatalogRecord], asset_generation: bool) -> Self {
        let mut assets_by_id = BTreeMap::new();
        let mut best_by_path: BTreeMap<String, (u32, i64, MediaCommentAssetInfo)> = BTreeMap::new();
        for record in records {
            let info = MediaCommentAssetInfo {
                measures: record.measures,
                source_path: record.source_path.clone(),
            };
            assets_by_id.insert(record.id.clone(), info.clone());
            let rank = (record.version, record.collected_at_utc_ms);
            if best_by_path
                .get(&record.relative_path)
                .is_none_or(|(ver, ts, _)| rank >= (*ver, *ts))
            {
                best_by_path.insert(record.relative_path.clone(), (rank.0, rank.1, info));
            }
        }
        let assets_by_path = best_by_path
            .into_iter()
            .map(|(path, (_, _, info))| (path, info))
            .collect();
        Self {
            assets_by_id,
            assets_by_path,
            asset_generation,
        }
    }

    pub(crate) fn info_for(
        &self,
        asset_id: Option<&AssetCatalogId>,
        path: &str,
    ) -> Option<&MediaCommentAssetInfo> {
        asset_id
            .and_then(|id| self.assets_by_id.get(id))
            .or_else(|| self.assets_by_path.get(path))
    }
}

fn anchor_err(field: &str, code: &str, message: impl Into<String>) -> FieldValidationError {
    FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.into(),
    }
}

fn check_unit(field: &str, value: f64) -> Result<(), FieldValidationError> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        return Ok(());
    }
    Err(anchor_err(
        field,
        "out_of_range",
        format!("{field} must be finite and between 0.0 and 1.0."),
    ))
}

fn check_positive_unit(field: &str, value: f64) -> Result<(), FieldValidationError> {
    if value.is_finite() && value > 0.0 && value <= 1.0 {
        return Ok(());
    }
    Err(anchor_err(
        field,
        "out_of_range",
        format!("{field} must be finite, greater than 0.0, and at most 1.0."),
    ))
}

/// Validates a [`MediaCommentAnchor`] before saving it to the workspace store.
///
/// # Errors
/// Returns a [`FieldValidationError`] naming the first invalid field.
pub fn validate_media_anchor(anchor: &MediaCommentAnchor) -> Result<(), FieldValidationError> {
    match anchor {
        MediaCommentAnchor::ImagePoint { x_norm, y_norm } => {
            check_unit("media_anchor.x_norm", *x_norm)?;
            check_unit("media_anchor.y_norm", *y_norm)
        }
        MediaCommentAnchor::ImageBox {
            x_norm,
            y_norm,
            width_norm,
            height_norm,
        } => {
            check_unit("media_anchor.x_norm", *x_norm)?;
            check_unit("media_anchor.y_norm", *y_norm)?;
            check_positive_unit("media_anchor.width_norm", *width_norm)?;
            check_positive_unit("media_anchor.height_norm", *height_norm)?;
            if *x_norm + *width_norm > 1.0 {
                return Err(anchor_err(
                    "media_anchor.width_norm",
                    "out_of_bounds",
                    "Box x_norm + width_norm must be at most 1.0.",
                ));
            }
            if *y_norm + *height_norm > 1.0 {
                return Err(anchor_err(
                    "media_anchor.height_norm",
                    "out_of_bounds",
                    "Box y_norm + height_norm must be at most 1.0.",
                ));
            }
            Ok(())
        }
        MediaCommentAnchor::MediaTimestamp { start_ms, end_ms } => match end_ms {
            Some(end) if *end < *start_ms => Err(anchor_err(
                "media_anchor.end_ms",
                "inverted_range",
                "Timestamp end_ms must be greater than or equal to start_ms.",
            )),
            Some(_) | None => Ok(()),
        },
        MediaCommentAnchor::CandidateChoice {
            try_id,
            candidate_index,
        } => {
            if try_id.as_str().trim().is_empty() {
                return Err(anchor_err(
                    "media_anchor.try_id",
                    "required",
                    "Candidate choice requires a try_id.",
                ));
            }
            if *candidate_index >= u32::from(ASSET_CANDIDATES_MAX) {
                return Err(anchor_err(
                    "media_anchor.candidate_index",
                    "out_of_range",
                    format!("Candidate index must be less than {ASSET_CANDIDATES_MAX}."),
                ));
            }
            Ok(())
        }
    }
}

/// Formats milliseconds as `mm:ss.mmm`.
#[must_use]
pub fn format_timestamp_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    format!(
        "{:02}:{:02}.{:03}",
        total_secs / 60,
        total_secs % 60,
        ms % 1000
    )
}

fn format_norm(value: f64) -> String {
    let value = if value == 0.0 { 0.0 } else { value };
    let raw = format!("{value:.4}");
    let trimmed = raw.trim_end_matches('0');
    if trimmed.ends_with('.') {
        format!("{trimmed}0")
    } else {
        trimmed.to_owned()
    }
}

fn norm_to_px(norm: f64, extent_px: u32) -> u32 {
    let scaled = (norm.clamp(0.0, 1.0) * f64::from(extent_px)).round();
    if !scaled.is_finite() || scaled <= 0.0 {
        0
    } else if scaled >= f64::from(extent_px) {
        extent_px
    } else {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            scaled as u32
        }
    }
}

/// Formats a [`MediaCommentAnchor`] for send-back briefs, adding pixel dimensions when
/// [`AssetMeasures`] provide image dimensions (or total duration for timestamps).
#[must_use]
pub fn format_media_anchor(
    anchor: &MediaCommentAnchor,
    measures: Option<&AssetMeasures>,
) -> String {
    let dims = measures.and_then(|m| match (m.width_px, m.height_px) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        _ => None,
    });
    match anchor {
        MediaCommentAnchor::ImagePoint { x_norm, y_norm } => {
            let (xs, ys) = (format_norm(*x_norm), format_norm(*y_norm));
            match dims {
                Some((w, h)) => format!(
                    "point ({xs}, {ys}; {}, {} px of {w}x{h} px)",
                    norm_to_px(*x_norm, w),
                    norm_to_px(*y_norm, h)
                ),
                None => format!("point ({xs}, {ys})"),
            }
        }
        MediaCommentAnchor::ImageBox {
            x_norm,
            y_norm,
            width_norm,
            height_norm,
        } => {
            let (xs, ys) = (format_norm(*x_norm), format_norm(*y_norm));
            let (ws, hs) = (format_norm(*width_norm), format_norm(*height_norm));
            match dims {
                Some((w, h)) => format!(
                    "box ({xs}, {ys}, {ws}x{hs}; {}, {}, {}x{} px of {w}x{h} px)",
                    norm_to_px(*x_norm, w),
                    norm_to_px(*y_norm, h),
                    norm_to_px(*width_norm, w),
                    norm_to_px(*height_norm, h)
                ),
                None => format!("box ({xs}, {ys}, {ws}x{hs})"),
            }
        }
        MediaCommentAnchor::MediaTimestamp { start_ms, end_ms } => {
            let start = format_timestamp_ms(*start_ms);
            let range = end_ms.map_or(start.clone(), |end| {
                format!("{start}-{}", format_timestamp_ms(end))
            });
            match measures.and_then(|m| m.duration_ms).filter(|d| *d > 0) {
                Some(dur) => format!("timestamp {range} of {}", format_timestamp_ms(dur)),
                None => format!("timestamp {range}"),
            }
        }
        MediaCommentAnchor::CandidateChoice {
            try_id,
            candidate_index,
        } => format!(
            "candidate #{} (index {candidate_index}, try {try_id})",
            candidate_index.saturating_add(1)
        ),
    }
}

/// True only for passive raster image MIMEs eligible for inline report embedding
/// (`image/png`, `image/jpeg`, `image/gif`, `image/webp`).
#[must_use]
pub fn is_passive_raster_image_mime(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    PASSIVE_RASTER_IMAGE_MIMES
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(essence))
}

/// Encodes `bytes` using standard RFC 4648 Base64 with `=` padding (zero external crates).
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk.first().copied().unwrap_or(0));
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        for (slot, shift) in [(0, 18_u32), (1, 12), (2, 6), (3, 0)] {
            if slot > chunk.len() {
                out.push('=');
            } else if let Some(&byte) = usize::try_from((n >> shift) & 0x3F)
                .ok()
                .and_then(|i| BASE64_TABLE.get(i))
            {
                out.push(char::from(byte));
            }
        }
    }
    out
}

/// One asset considered for a shared session report manifest.
#[derive(Clone, Copy, Debug)]
pub struct ReportAssetInput<'a> {
    pub record: &'a AssetCatalogRecord,
    pub bytes: Option<&'a [u8]>,
}

/// Builds a [`SessionReportAssetManifest`] capping listed entries at [`REPORT_ASSETS_MAX`],
/// base64-inlining only passive raster images (`png`/`jpeg`/`gif`/`webp`) up to
/// [`REPORT_INLINE_ASSET_MAX_BYTES`] each and [`REPORT_INLINE_TOTAL_MAX_BYTES`] total, and
/// marking larger, non-raster, or over-budget assets with `omitted_large_binary: true`.
#[must_use]
pub fn build_report_asset_manifest(
    items: &[ReportAssetInput<'_>],
    has_more: bool,
) -> SessionReportAssetManifest {
    let max_entries = REPORT_ASSETS_MAX as usize;
    let truncated = has_more || items.len() > max_entries;
    let mut inlined_bytes: u64 = 0;
    let mut entries = Vec::with_capacity(items.len().min(max_entries));

    for item in items.iter().take(max_entries) {
        let record = item.record;
        let inline_candidate = item
            .bytes
            .filter(|_| {
                is_passive_raster_image_mime(&record.file.mime)
                    && record.file.size_bytes <= REPORT_INLINE_ASSET_MAX_BYTES
            })
            .filter(|raw| {
                let raw_len = u64::try_from(raw.len()).unwrap_or(u64::MAX);
                raw_len <= REPORT_INLINE_ASSET_MAX_BYTES
                    && inlined_bytes
                        .checked_add(raw_len)
                        .is_some_and(|next| next <= REPORT_INLINE_TOTAL_MAX_BYTES)
            });

        let (inline_base64, omitted_large_binary) = match inline_candidate {
            Some(raw) => {
                inlined_bytes =
                    inlined_bytes.saturating_add(u64::try_from(raw.len()).unwrap_or(u64::MAX));
                (Some(encode_base64(raw)), false)
            }
            None => (None, true),
        };

        entries.push(ReportAssetEntry {
            asset_id: record.id.clone(),
            relative_path: record.relative_path.clone(),
            kind: record.file.kind,
            mime: record.file.mime.clone(),
            size_bytes: record.file.size_bytes,
            measures: record.measures,
            description: record.description.clone(),
            inline_base64,
            omitted_large_binary,
        });
    }

    SessionReportAssetManifest {
        entries,
        inlined_bytes,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AssetCatalogId, AssetCatalogRecord, AssetHandle, AssetKind, AssetMadeBy, AssetMeasures,
        AssetTryId, Blake3Hash, MediaCommentAnchor, NodeId, REPORT_ASSETS_MAX,
        REPORT_INLINE_ASSET_MAX_BYTES, REPORT_INLINE_TOTAL_MAX_BYTES, RunId,
    };

    use super::{
        MediaBriefContext, ReportAssetInput, build_report_asset_manifest, encode_base64,
        format_media_anchor, format_timestamp_ms, validate_media_anchor,
    };

    fn rec(
        id: &str,
        path: &str,
        kind: AssetKind,
        mime: &str,
        size_bytes: u64,
    ) -> AssetCatalogRecord {
        AssetCatalogRecord {
            id: AssetCatalogId::new(id),
            session_id: None,
            turn_id: None,
            card_id: None,
            run_id: RunId::new("run_1"),
            node_id: NodeId::new("artist"),
            iteration: 0,
            invocation_id: None,
            agent_id: None,
            folder_id: None,
            relative_path: path.to_owned(),
            file: AssetHandle {
                hash: Blake3Hash::new("h"),
                kind,
                mime: mime.to_owned(),
                size_bytes,
                filename: path.rsplit('/').next().unwrap_or(path).to_owned(),
                producer_node: NodeId::new("artist"),
            },
            measures: None,
            description: None,
            made_by: AssetMadeBy::NotReported,
            version: 1,
            in_lfs: None,
            collected_at_utc_ms: 100,
            source_path: None,
            preview_file: None,
        }
    }

    #[test]
    fn validate_media_anchor_checks_bounds_ranges_and_candidates() {
        let pt = |x_norm, y_norm| MediaCommentAnchor::ImagePoint { x_norm, y_norm };
        let bx = |x_norm, y_norm, width_norm, height_norm| MediaCommentAnchor::ImageBox {
            x_norm,
            y_norm,
            width_norm,
            height_norm,
        };
        let ts = |start_ms, end_ms| MediaCommentAnchor::MediaTimestamp { start_ms, end_ms };
        let cand = |try_id: &str, candidate_index| MediaCommentAnchor::CandidateChoice {
            try_id: AssetTryId::new(try_id),
            candidate_index,
        };
        type Case<'a> = (&'a str, MediaCommentAnchor, Option<(&'a str, &'a str)>);
        let cases: [Case<'_>; 18] = [
            ("point_edges", pt(0.0, 1.0), None),
            (
                "point_x_neg",
                pt(-0.01, 0.5),
                Some(("media_anchor.x_norm", "out_of_range")),
            ),
            (
                "point_y_gt1",
                pt(0.5, 1.01),
                Some(("media_anchor.y_norm", "out_of_range")),
            ),
            (
                "point_nan",
                pt(f64::NAN, 0.5),
                Some(("media_anchor.x_norm", "out_of_range")),
            ),
            (
                "point_inf",
                pt(0.5, f64::INFINITY),
                Some(("media_anchor.y_norm", "out_of_range")),
            ),
            ("box_valid", bx(0.25, 0.5, 0.75, 0.5), None),
            (
                "box_w_zero",
                bx(0.1, 0.1, 0.0, 0.2),
                Some(("media_anchor.width_norm", "out_of_range")),
            ),
            (
                "box_h_zero",
                bx(0.1, 0.1, 0.2, 0.0),
                Some(("media_anchor.height_norm", "out_of_range")),
            ),
            (
                "box_xw_over",
                bx(0.6, 0.1, 0.5, 0.2),
                Some(("media_anchor.width_norm", "out_of_bounds")),
            ),
            (
                "box_yh_over",
                bx(0.1, 0.8, 0.2, 0.3),
                Some(("media_anchor.height_norm", "out_of_bounds")),
            ),
            ("ts_point", ts(1500, None), None),
            ("ts_equal", ts(1500, Some(1500)), None),
            ("ts_range", ts(1500, Some(2750)), None),
            (
                "ts_inverted",
                ts(2750, Some(1500)),
                Some(("media_anchor.end_ms", "inverted_range")),
            ),
            ("cand_0", cand("ast_1", 0), None),
            ("cand_3", cand("ast_1", 3), None),
            (
                "cand_max",
                cand("ast_1", 4),
                Some(("media_anchor.candidate_index", "out_of_range")),
            ),
            (
                "cand_empty",
                cand("  ", 0),
                Some(("media_anchor.try_id", "required")),
            ),
        ];
        for (label, anchor, expected_err) in cases {
            let got = validate_media_anchor(&anchor);
            assert_eq!(
                got.err()
                    .as_ref()
                    .map(|e| (e.field.as_str(), e.code.as_str())),
                expected_err,
                "{label}"
            );
        }
    }

    #[test]
    fn encode_base64_and_formatting_match_rfc4648_and_measures() {
        let vectors: [(&[u8], &str); 9] = [
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0xFF, 0xEF, 0xBF], "/++/"),
            (b"\x89PNG\r\n\x1a\n", "iVBORw0KGgo="),
        ];
        for (input, expected) in vectors {
            assert_eq!(encode_base64(input), expected, "{input:?}");
        }
        assert_eq!(format_timestamp_ms(65_432), "01:05.432");
        assert_eq!(
            format_media_anchor(
                &MediaCommentAnchor::ImagePoint {
                    x_norm: 0.25,
                    y_norm: 0.5
                },
                Some(&AssetMeasures {
                    width_px: Some(1024),
                    height_px: Some(512),
                    ..Default::default()
                })
            ),
            "point (0.25, 0.5; 256, 256 px of 1024x512 px)"
        );
        let mut r = rec("asc_1", "a/hero.png", AssetKind::Image, "image/png", 8);
        r.source_path = Some("work/hero.aseprite".to_owned());
        let ctx = MediaBriefContext::from_records(&[r], true);
        assert_eq!(
            ctx.info_for(None, "a/hero.png")
                .and_then(|i| i.source_path.as_deref()),
            Some("work/hero.aseprite")
        );
    }

    #[test]
    fn build_report_asset_manifest_inlines_only_passive_rasters_within_limits() {
        let max_bytes = vec![0xAB; REPORT_INLINE_ASSET_MAX_BYTES as usize];
        let over_bytes = vec![0xCD; (REPORT_INLINE_ASSET_MAX_BYTES + 1) as usize];
        let recs = [
            rec("asc_png", "a/hero.png", AssetKind::Image, "image/png", 8),
            rec(
                "asc_exact",
                "a/e.webp",
                AssetKind::Image,
                "IMAGE/WEBP",
                REPORT_INLINE_ASSET_MAX_BYTES,
            ),
            rec(
                "asc_over",
                "a/big.jpg",
                AssetKind::Image,
                "image/jpeg",
                REPORT_INLINE_ASSET_MAX_BYTES + 1,
            ),
            rec(
                "asc_svg",
                "a/icon.svg",
                AssetKind::Image,
                "image/svg+xml",
                6,
            ),
            rec("asc_ogg", "a/sfx.ogg", AssetKind::Audio, "audio/ogg", 12),
        ];
        let payloads: [Option<&[u8]>; 5] = [
            Some(b"\x89PNG\r\n\x1a\n"),
            Some(&max_bytes),
            Some(&over_bytes),
            Some(b"<svg/>"),
            Some(b"OggS\0\x02\0\0\0\0\0\0"),
        ];
        let inputs: Vec<_> = recs
            .iter()
            .zip(payloads)
            .map(|(record, bytes)| ReportAssetInput { record, bytes })
            .collect();
        let manifest = build_report_asset_manifest(&inputs, false);
        assert!(!manifest.truncated);
        assert_eq!(manifest.inlined_bytes, 8 + REPORT_INLINE_ASSET_MAX_BYTES);
        assert_eq!(
            manifest.entries[0].inline_base64.as_deref(),
            Some("iVBORw0KGgo=")
        );
        assert_eq!(
            manifest
                .entries
                .iter()
                .map(|e| e.omitted_large_binary)
                .collect::<Vec<_>>(),
            [false, false, true, true, true]
        );

        let chunks: Vec<_> = (0..22)
            .map(|i| {
                rec(
                    &format!("asc_{i}"),
                    &format!("a/{i}.png"),
                    AssetKind::Image,
                    "image/png",
                    REPORT_INLINE_ASSET_MAX_BYTES,
                )
            })
            .collect();
        let chunk_inputs: Vec<_> = chunks
            .iter()
            .map(|record| ReportAssetInput {
                record,
                bytes: Some(&max_bytes),
            })
            .collect();
        let total = build_report_asset_manifest(&chunk_inputs, false);
        assert_eq!(total.inlined_bytes, 20 * REPORT_INLINE_ASSET_MAX_BYTES);
        assert!(total.inlined_bytes <= REPORT_INLINE_TOTAL_MAX_BYTES);
        assert!(!total.entries[19].omitted_large_binary && total.entries[20].omitted_large_binary);

        let many: Vec<_> = (0..=(REPORT_ASSETS_MAX as usize))
            .map(|_| ReportAssetInput {
                record: &recs[4],
                bytes: None,
            })
            .collect();
        let capped = build_report_asset_manifest(&many, false);
        assert_eq!(
            (capped.entries.len(), capped.truncated),
            (REPORT_ASSETS_MAX as usize, true)
        );
    }
}
