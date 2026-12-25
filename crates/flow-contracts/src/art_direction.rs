//! A project's art direction: the style in words, an ordered palette, what to avoid, the usual
//! sizes and a few reference pictures.
//!
//! It is one optional record of a project, kept in the workspace's store. A session takes a
//! copy when it is launched (`SessionLaunchSnapshot::art_direction`), and asset agents are told
//! it as data in their main prompt. The reference pictures are blobs in the workspace's store
//! of files: the record holds their handles, never their bytes. This module holds types,
//! constants and constructors that refuse; the rules live in `flow-engine`.

use std::fmt;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AssetHandle, Blake3Hash, PictureSize, impl_branded_id};

pub const ART_STYLE_MAX_CHARS: u32 = 2_000;
pub const ART_PALETTE_MAX: u32 = 16;
pub const ART_COLOR_NAME_MAX_CHARS: u32 = 40;
pub const ART_AVOID_MAX: u32 = 12;
pub const ART_AVOID_LINE_MAX_CHARS: u32 = 160;
pub const ART_SIZES_MAX: u32 = 8;
pub const ART_SIZE_LABEL_MAX_CHARS: u32 = 40;
pub const ART_REFERENCES_MAX: u32 = 6;
pub const ART_REFERENCE_MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const ART_REFERENCE_NAME_MAX_CHARS: u32 = 120;
pub const ART_REFERENCE_NOTE_MAX_CHARS: u32 = 200;
/// The whole prompt part; a longer one is cut with a line that says so.
pub const ART_BRIEF_MAX_CHARS: u32 = 6_000;
pub const ART_REFERENCE_ID_PREFIX: &str = "arf";
/// The producer of a reference picture's blob in the store of files.
pub const ART_REFERENCE_PRODUCER: &str = "art_direction";

const HEX_COLOR_REFUSAL: &str = "A colour looks like #1A2B3C.";

/// `#RGB`, `#RRGGBB` or `#RRGGBBAA`, kept in upper case. Refused when it is read, so a palette
/// value can carry nothing but a colour into a template or a prompt.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Type)]
#[serde(transparent)]
pub struct HexColor(String);

impl HexColor {
    /// # Errors
    /// When `raw` is not `#` followed by 3, 6 or 8 hex digits.
    pub fn new(raw: &str) -> Result<Self, String> {
        match raw.strip_prefix('#') {
            Some(digits)
                if matches!(digits.len(), 3 | 6 | 8)
                    && digits.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Ok(Self(format!("#{}", digits.to_ascii_uppercase())))
            }
            Some(_) | None => Err(HEX_COLOR_REFUSAL.to_owned()),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for HexColor {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// One colour of the palette. The order of the palette is the order templates take it in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PaletteColor {
    pub hex: HexColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A size the project often asks for, with its name ("Icon", "Banner").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UsualSize {
    pub label: String,
    pub size: PictureSize,
}

/// `arf_<ulid>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ArtReferenceId(pub String);
impl_branded_id!(ArtReferenceId);

/// One reference picture: a blob of the workspace's store of files, with the person's line
/// about it for a model that cannot read pictures. Its file name is a label only and never
/// enters a prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArtReference {
    pub id: ArtReferenceId,
    pub file: AssetHandle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub added_at_utc_ms: i64,
}

/// A project's art direction. Every part may be empty; an empty one is told to nobody.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArtDirection {
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub palette: Vec<PaletteColor>,
    #[serde(default)]
    pub avoid: Vec<String>,
    #[serde(default)]
    pub sizes: Vec<UsualSize>,
    #[serde(default)]
    pub references: Vec<ArtReference>,
}

impl ArtDirection {
    /// Nothing to tell: no style or line of what to avoid beyond blanks, and no colour, size or
    /// reference.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.style.trim().is_empty()
            && self.avoid.iter().all(|line| line.trim().is_empty())
            && self.palette.is_empty()
            && self.sizes.is_empty()
            && self.references.is_empty()
    }
}

/// `GET /api/projects/{id}/art-direction`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArtDirectionResponse {
    pub art_direction: ArtDirection,
    /// 0: never saved.
    pub revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub updated_at_utc_ms: Option<i64>,
    /// Collected assets made before the art direction's last change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets_made_before: Option<u32>,
}

/// `PUT /api/projects/{id}/art-direction`. References are added and removed by their own
/// routes; here only the order and the notes of those that are kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SaveArtDirectionRequest {
    pub style: String,
    pub palette: Vec<PaletteColor>,
    pub avoid: Vec<String>,
    pub sizes: Vec<UsualSize>,
    pub references: Vec<ArtReferenceEdit>,
    /// Set: refused when another save came first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArtReferenceEdit {
    pub id: ArtReferenceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `POST /api/projects/{id}/art-direction/references/from-asset`: a blob already in the
/// workspace's store of files becomes a reference; no bytes are copied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UseAsReferenceRequest {
    pub hash: Blake3Hash,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetKind, NodeId};
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_colour_is_three_six_or_eight_hex_digits_in_upper_case() -> TestResult {
        for (raw, kept) in [
            ("#abc", "#ABC"),
            ("#1a2B3c", "#1A2B3C"),
            ("#1A2B3C4d", "#1A2B3C4D"),
            ("#000", "#000"),
        ] {
            assert_eq!(HexColor::new(raw)?.as_str(), kept, "{raw:?}");
            let read: HexColor = serde_json::from_value(json!(raw))?;
            assert_eq!(serde_json::to_value(&read)?, json!(kept), "{raw:?}");
        }
        for bad in [
            "",
            "#",
            "abc",
            "#ab",
            "#abcd",
            "#abcde",
            "#abcdefa",
            "#abcdefabc",
            "#abg",
            " #abc",
            "#abc ",
            "##abc",
            "#ａｂｃ",
            "red",
        ] {
            assert_eq!(
                HexColor::new(bad),
                Err(HEX_COLOR_REFUSAL.to_owned()),
                "{bad:?}"
            );
            let read = serde_json::from_value::<HexColor>(json!(bad)).map_err(|e| e.to_string());
            assert_eq!(read, Err(HEX_COLOR_REFUSAL.to_owned()), "{bad:?}");
        }
        Ok(())
    }

    #[test]
    fn only_blanks_in_the_words_leave_an_art_direction_empty() -> TestResult {
        assert!(ArtDirection::default().is_empty());
        let blanks = ArtDirection {
            style: " \n\t".to_owned(),
            avoid: vec![String::new(), "   ".to_owned()],
            ..ArtDirection::default()
        };
        assert!(blanks.is_empty());
        let size = PictureSize {
            width: 64,
            height: 64,
        };
        let filled = [
            json!({ "style": "Flat shading" }),
            json!({ "avoid": ["", "gradients"] }),
            json!({ "palette": [{ "hex": "#112233" }] }),
            json!({ "sizes": [{ "label": "Icon", "size": size }] }),
        ];
        for body in filled {
            let art: ArtDirection = serde_json::from_value(body.clone())?;
            assert!(!art.is_empty(), "{body}");
        }
        assert_eq!(
            serde_json::from_value::<ArtDirection>(json!({}))?,
            ArtDirection::default()
        );
        Ok(())
    }

    #[test]
    fn every_option_is_left_out_when_unset() -> TestResult {
        let file = AssetHandle {
            hash: Blake3Hash::new("h1"),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 10,
            filename: "hero.png".to_owned(),
            producer_node: NodeId::new(ART_REFERENCE_PRODUCER),
        };
        let reference = ArtReference {
            id: ArtReferenceId::new("arf_1"),
            file,
            note: None,
            added_at_utc_ms: 7,
        };
        let art = ArtDirection {
            palette: vec![PaletteColor {
                hex: HexColor::new("#abc")?,
                name: None,
            }],
            references: vec![reference],
            ..ArtDirection::default()
        };
        let response = ArtDirectionResponse {
            art_direction: art.clone(),
            revision: 0,
            updated_at_utc_ms: None,
            assets_made_before: None,
        };
        let written = serde_json::to_value(&response)?;
        assert_eq!(
            written["art_direction"]["palette"],
            json!([{ "hex": "#ABC" }])
        );
        assert_eq!(written["art_direction"]["references"][0].get("note"), None);
        for key in ["updated_at_utc_ms", "assets_made_before"] {
            assert_eq!(written.get(key), None, "{key}");
        }
        assert_eq!(
            serde_json::from_value::<ArtDirectionResponse>(written)?,
            response
        );
        let save = SaveArtDirectionRequest {
            style: String::new(),
            palette: art.palette,
            avoid: Vec::new(),
            sizes: Vec::new(),
            references: vec![ArtReferenceEdit {
                id: ArtReferenceId::new("arf_1"),
                note: None,
            }],
            base_revision: None,
        };
        assert_eq!(
            serde_json::to_value(&save)?,
            json!({ "style": "", "palette": [{ "hex": "#ABC" }], "avoid": [], "sizes": [],
                "references": [{ "id": "arf_1" }] })
        );
        let use_as: UseAsReferenceRequest = serde_json::from_value(json!({ "hash": "h1" }))?;
        assert_eq!(serde_json::to_value(&use_as)?, json!({ "hash": "h1" }));
        Ok(())
    }
}
