//! Pure rules for artifacts: which MIME types may render inline, how much text
//! a database row keeps, and what an artifact listing must be filtered by.

use flow_contracts::{ArtifactFilter, FieldValidationError};

/// Text above this many bytes is offloaded to the CAS instead of the row.
pub const ARTIFACT_DB_MAX_BYTES: usize = 64 * 1024;

const SAFE_INLINE_MIMES: [&str; 6] = [
    "text/plain",
    "text/markdown",
    "application/json",
    "image/png",
    "image/jpeg",
    "image/webp",
];

/// Passive file types: they never run script when opened from the daemon's origin.
const PASSIVE_MIMES: [&str; 17] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "audio/wav",
    "audio/ogg",
    "audio/mpeg",
    "audio/flac",
    "audio/mp4",
    "video/mp4",
    "video/quicktime",
    "video/webm",
    "application/pdf",
    "text/plain",
    "text/markdown",
    "text/csv",
    "application/json",
];

/// The allow-listed passive MIME type `mime` names (parameters and case ignored), if any.
/// Anything else, HTML and SVG included, is stored and served as a download.
#[must_use]
pub fn passive_mime(mime: &str) -> Option<&'static str> {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    PASSIVE_MIMES
        .into_iter()
        .find(|passive| passive.eq_ignore_ascii_case(essence))
}

/// True only for MIME types the UI may render inline (never HTML or SVG).
/// Parameters such as `; charset=utf-8` and letter case are ignored.
#[must_use]
pub fn is_safe_inline_mime(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    SAFE_INLINE_MIMES
        .iter()
        .any(|safe| safe.eq_ignore_ascii_case(essence))
}

/// Longest prefix of `text` within [`ARTIFACT_DB_MAX_BYTES`] that ends on a
/// UTF-8 character boundary.
#[must_use]
pub fn truncate_for_db_utf8(text: &str) -> &str {
    if text.len() <= ARTIFACT_DB_MAX_BYTES {
        return text;
    }
    let mut end = ARTIFACT_DB_MAX_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// An artifact listing must name at least one filter, so no query reads every row.
pub fn validate_artifact_filter(filter: &ArtifactFilter) -> Result<(), FieldValidationError> {
    let ArtifactFilter {
        session_id,
        turn_id,
        card_id,
        chat_id,
        invocation_id,
        artifact_type,
    } = filter;
    let any_set = session_id.is_some()
        || turn_id.is_some()
        || card_id.is_some()
        || chat_id.as_deref().is_some_and(|v| !v.trim().is_empty())
        || invocation_id
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
        || artifact_type.is_some();
    if any_set {
        return Ok(());
    }
    Err(FieldValidationError {
        field: "filter".to_owned(),
        code: "filter_required".to_owned(),
        message: "Filter artifacts by session, turn, card, chat, invocation or type".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{ArtifactType, SessionId};

    #[test]
    fn inline_mime_allowlist_rejects_html_and_svg() {
        let cases = [
            ("text/plain", true),
            ("text/markdown; charset=utf-8", true),
            ("application/json", true),
            ("image/png", true),
            ("IMAGE/JPEG", true),
            ("image/webp", true),
            ("text/html", false),
            ("text/html; charset=utf-8", false),
            ("image/svg+xml", false),
            ("application/javascript", false),
            ("application/octet-stream", false),
            ("", false),
        ];
        for (mime, expected) in cases {
            assert_eq!(is_safe_inline_mime(mime), expected, "{mime}");
        }
        let passive = [
            ("IMAGE/GIF", Some("image/gif")),
            ("audio/wav", Some("audio/wav")),
            ("AUDIO/OGG; codecs=opus", Some("audio/ogg")),
            ("audio/mpeg", Some("audio/mpeg")),
            ("audio/flac", Some("audio/flac")),
            ("audio/mp4", Some("audio/mp4")),
            ("video/mp4", Some("video/mp4")),
            ("video/quicktime", Some("video/quicktime")),
            ("VIDEO/WEBM", Some("video/webm")),
            ("application/pdf", Some("application/pdf")),
            ("text/csv; charset=utf-8", Some("text/csv")),
            ("text/html", None),
            ("image/svg+xml", None),
            ("application/xhtml+xml", None),
            ("x/unknown", None),
        ];
        for (mime, expected) in passive {
            assert_eq!(passive_mime(mime), expected, "{mime}");
        }
    }

    #[test]
    fn truncation_keeps_whole_utf8_characters_within_64_kb() {
        let short = "héllo";
        assert_eq!(truncate_for_db_utf8(short), short);
        let exact = "a".repeat(ARTIFACT_DB_MAX_BYTES);
        assert_eq!(truncate_for_db_utf8(&exact).len(), ARTIFACT_DB_MAX_BYTES);
        // 'é' is 2 bytes and '€' 3 bytes; an odd prefix pushes a char across the limit.
        for (prefix, ch) in [("a", "é"), ("a", "€"), ("ab", "€"), ("", "😀x")] {
            let text = format!("{prefix}{}", ch.repeat(ARTIFACT_DB_MAX_BYTES));
            let cut = truncate_for_db_utf8(&text);
            assert!(cut.len() <= ARTIFACT_DB_MAX_BYTES);
            assert!(cut.len() > ARTIFACT_DB_MAX_BYTES - 4);
            assert!(text.starts_with(cut));
        }
    }

    #[test]
    fn empty_filter_is_rejected() {
        let blank_chat = ArtifactFilter {
            chat_id: Some("  ".to_owned()),
            ..ArtifactFilter::default()
        };
        assert!(validate_artifact_filter(&ArtifactFilter::default()).is_err());
        assert!(validate_artifact_filter(&blank_chat).is_err());
        let by_session = ArtifactFilter {
            session_id: Some(SessionId::new("ses_1")),
            ..ArtifactFilter::default()
        };
        let by_type = ArtifactFilter {
            artifact_type: Some(ArtifactType::Review),
            ..ArtifactFilter::default()
        };
        assert!(validate_artifact_filter(&by_session).is_ok());
        assert!(validate_artifact_filter(&by_type).is_ok());
    }
}
