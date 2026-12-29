//! Refusal wording, HTTP envelope builders, and text-safety guards for `/api/themes` (PACK-01).

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use flow_contracts::{ThemeBadAssetCause, ThemePackRefusal, ThemeRawCssCause, ThemeSizeUnit};
use flow_engine::collect_secret_pattern_hits;

use crate::error::Spec002ApiError;

pub(super) type Answer<T> = Result<T, Response>;

pub(super) fn cap_usize(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub(super) fn cap_u64(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub(super) fn clip(text: &str) -> String {
    text.chars().take(64).collect()
}

pub(super) fn unreadable(detail: impl Into<String>) -> ThemePackRefusal {
    ThemePackRefusal::Unreadable {
        detail: detail.into(),
    }
}

/// The HTTP status and a safe one-line summary for a refusal. Never quotes a secret or raw file.
pub(crate) fn worded(refusal: &ThemePackRefusal) -> (StatusCode, String) {
    use ThemePackRefusal as R;
    let sentence = match refusal {
        R::Unreadable { detail } => detail.clone(),
        R::UnsafeId { id } => format!("'{id}' is not a valid theme pack id."),
        R::BuiltinTheme { id } => format!("'{id}' is reserved for the built-in look."),
        R::UnsupportedSchemaVersion { schema_version } => {
            format!("This core does not read theme pack format {schema_version}.")
        }
        R::InvalidManifest { field, reason } => format!("The manifest's {field}: {reason}"),
        R::NeedsNewerCore { core, min } => format!("It needs Prometheon {min}; this is {core}."),
        R::TooLarge {
            path,
            size,
            max,
            unit,
        } => {
            let what = if path.is_empty() {
                "The theme pack"
            } else {
                path.as_str()
            };
            let u = match unit {
                ThemeSizeUnit::Bytes => "bytes",
                ThemeSizeUnit::Entries => "entries",
                ThemeSizeUnit::Pixels => "pixels",
                ThemeSizeUnit::Seconds => "seconds",
            };
            format!("{what} is {size} {u}, over the limit of {max}.")
        }
        R::InvalidValue { path, reason } => format!("{path}: {reason}"),
        R::OutOfBounds {
            path,
            min,
            max,
            items,
        } => {
            if *items {
                format!("{path} must hold between {min} and {max} items.")
            } else {
                format!("{path} must be between {min} and {max}.")
            }
        }
        R::BadAsset { asset, cause } => {
            let why = match cause {
                ThemeBadAssetCause::WrongFormat => "is not in an allowed format",
                ThemeBadAssetCause::Animated => "is animated; pictures must be still",
                ThemeBadAssetCause::Link => "is a link",
                ThemeBadAssetCause::OutsidePack => "points outside the pack",
                ThemeBadAssetCause::Unlisted => "is not listed in the manifest",
                ThemeBadAssetCause::Missing => "is missing from the pack",
            };
            format!("Asset '{asset}' {why}.")
        }
        R::LowContrast { pair } => format!(
            "{} on {} has contrast {}:1, under {}:1.",
            pair.color, pair.surface, pair.ratio, pair.floor
        ),
        R::TouchesMismatch { .. } => {
            "The manifest's touches list does not match what the theme changes.".to_owned()
        }
        R::SecretFound { location, .. } => format!("{location} looks like a credential."),
        R::RawCssInvalid { line, cause } => {
            let why = match cause {
                ThemeRawCssCause::TakesAddress => "uses a construct that takes an address",
                ThemeRawCssCause::Malformed => "is not well-formed CSS",
            };
            format!("raw.css line {line} {why}.")
        }
        R::RawCssOff => "Raw theme CSS is off in Settings.".to_owned(),
        R::NothingToUse => "Nothing in the pack is something this core can apply.".to_owned(),
        R::NoticeNotConfirmed => "The notice was not confirmed, or the pack changed.".to_owned(),
        R::AlreadyInstalled { id } => format!("'{id}' is already installed: send replace."),
        R::NotInstalled { id } => format!("No theme pack '{id}' is installed."),
        R::TooManyPacks { max } => format!("{max} theme packs are installed, the most allowed."),
    };
    let status = if matches!(refusal, R::NotInstalled { .. }) {
        StatusCode::NOT_FOUND
    } else if matches!(
        refusal,
        R::NoticeNotConfirmed | R::AlreadyInstalled { .. } | R::TooManyPacks { .. }
    ) {
        StatusCode::CONFLICT
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (status, sentence)
}

pub(super) fn envelope(status: StatusCode, detail: String, refusal: ThemePackRefusal) -> Response {
    let mut err = Spec002ApiError::new(status, detail, Vec::new());
    err.0.theme_refusal = Some(Box::new(refusal));
    err.into_response()
}

pub(super) fn refused(refusal: ThemePackRefusal) -> Response {
    let (status, detail) = worded(&refusal);
    envelope(status, detail, refusal)
}

pub(super) fn internal(err: impl std::fmt::Display) -> Response {
    Spec002ApiError::internal(err.to_string()).into_response()
}

pub(super) fn secret_in(location: &str, text: &str) -> Result<(), ThemePackRefusal> {
    match collect_secret_pattern_hits(text).into_iter().next() {
        Some(pattern_id) => Err(ThemePackRefusal::SecretFound {
            location: location.to_owned(),
            pattern_id,
        }),
        None => Ok(()),
    }
}

/// Belt-and-suspenders guard on every user-visible text field carried in the consent notice.
pub(super) fn contains_bidi_or_format(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            u32::from(c),
            0xAD | 0x600..=0x605
                | 0x61C
                | 0x6DD
                | 0x70F
                | 0x890..=0x891
                | 0x8E2
                | 0x180E
                | 0x200B..=0x200F
                | 0x2028..=0x202E
                | 0x2060..=0x2064
                | 0x2066..=0x206F
                | 0xFEFF
                | 0xFFF9..=0xFFFB
                | 0x110BD
                | 0x110CD
                | 0x13430..=0x1343F
                | 0x1BCA0..=0x1BCA3
                | 0x1D173..=0x1D17A
                | 0xE0001
                | 0xE0020..=0xE007F
        )
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use flow_contracts::{ThemePackId, ThemePackRefusal};

    use super::{contains_bidi_or_format, worded};

    #[test]
    fn refusal_wording_maps_expected_http_statuses() {
        let (not_found, _) = worded(&ThemePackRefusal::NotInstalled {
            id: ThemePackId::new("kiln"),
        });
        assert_eq!(not_found, StatusCode::NOT_FOUND);

        let (conflict, _) = worded(&ThemePackRefusal::NoticeNotConfirmed);
        assert_eq!(conflict, StatusCode::CONFLICT);

        let (unprocessable, _) = worded(&ThemePackRefusal::RawCssOff);
        assert_eq!(unprocessable, StatusCode::UNPROCESSABLE_ENTITY);

        assert!(contains_bidi_or_format("Kiln\u{202E}Theme"));
        assert!(!contains_bidi_or_format("Kiln Theme 1.0"));
    }
}
