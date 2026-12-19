//! The execution disclaimer rules (FTR-CONSENT): reading the versioned text and deciding
//! whether the user's acceptance covers it.
//!
//! Pure: the caller reads `definitions/disclaimer.json` and the stored acceptance.

use std::num::NonZeroU32;

use flow_contracts::{
    DISCLAIMER_SCHEMA_VERSION, DisclaimerAcceptance, DisclaimerDefinitionFile, DisclaimerStatus,
    DisclaimerTopic,
};

/// Parses `definitions/disclaimer.json` and checks its schema version, that every topic appears
/// exactly once and that no text is empty.
pub fn parse_disclaimer_definition(raw: &str) -> Result<DisclaimerDefinitionFile, String> {
    let file: DisclaimerDefinitionFile =
        serde_json::from_str(raw).map_err(|err| format!("invalid disclaimer.json: {err}"))?;
    if file.schema_version != DISCLAIMER_SCHEMA_VERSION {
        return Err(format!(
            "unsupported disclaimer schema_version {}",
            file.schema_version
        ));
    }
    let texts = [&file.title, &file.summary, &file.accept_label];
    let section_texts = file.sections.iter().flat_map(|s| [&s.heading, &s.body]);
    if texts
        .into_iter()
        .chain(section_texts)
        .any(|t| t.trim().is_empty())
    {
        return Err("disclaimer.json: every text must be non-empty".to_owned());
    }
    for topic in DisclaimerTopic::ALL {
        let count = file.sections.iter().filter(|s| s.topic == topic).count();
        if count != 1 {
            return Err(format!(
                "disclaimer.json: topic {topic:?} must appear exactly once, found {count}"
            ));
        }
    }
    Ok(file)
}

/// Whether the stored acceptance covers the current text version.
#[must_use]
pub fn disclaimer_status(
    acceptance: Option<&DisclaimerAcceptance>,
    current_version: NonZeroU32,
) -> DisclaimerStatus {
    match acceptance {
        None => DisclaimerStatus::NotAccepted,
        Some(a) if a.text_version == current_version => DisclaimerStatus::Accepted,
        Some(a) => DisclaimerStatus::OutdatedVersion {
            accepted_version: a.text_version,
            current_version,
        },
    }
}

/// True only when the current text version is the accepted one.
#[must_use]
pub fn is_disclaimer_accepted(
    acceptance: Option<&DisclaimerAcceptance>,
    current_version: NonZeroU32,
) -> bool {
    matches!(
        disclaimer_status(acceptance, current_version),
        DisclaimerStatus::Accepted
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = include_str!("../../../definitions/disclaimer.json");

    fn v(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN)
    }

    #[test]
    fn shipped_disclaimer_is_versioned_and_covers_every_topic() {
        let file = parse_disclaimer_definition(SHIPPED);
        assert!(file.is_ok(), "{file:?}");
        let mut bad = SHIPPED.replacen("\"topic\": \"network\"", "\"topic\": \"plan_costs\"", 1);
        assert!(parse_disclaimer_definition(&bad).is_err());
        bad = SHIPPED.replacen("\"schema_version\": 1", "\"schema_version\": 2", 1);
        assert!(parse_disclaimer_definition(&bad).is_err());
    }

    #[test]
    fn acceptance_must_match_the_current_version() {
        let accepted = |n| DisclaimerAcceptance {
            text_version: v(n),
            accepted_at_utc_ms: 1_700_000_000_000,
        };
        let cases = [
            (None, 1, DisclaimerStatus::NotAccepted),
            (Some(accepted(1)), 1, DisclaimerStatus::Accepted),
            (
                Some(accepted(1)),
                2,
                DisclaimerStatus::OutdatedVersion {
                    accepted_version: v(1),
                    current_version: v(2),
                },
            ),
            (
                Some(accepted(3)),
                2,
                DisclaimerStatus::OutdatedVersion {
                    accepted_version: v(3),
                    current_version: v(2),
                },
            ),
        ];
        for (acceptance, current, expected) in cases {
            assert_eq!(disclaimer_status(acceptance.as_ref(), v(current)), expected);
            assert_eq!(
                is_disclaimer_accepted(acceptance.as_ref(), v(current)),
                expected == DisclaimerStatus::Accepted
            );
        }
    }
}
