//! What a file is, read from its first bytes and never from its name. The asset tools and a
//! picture the person hands in are typed here; more kinds of file are added to this file.

use flow_contracts::AssetKind;

/// A type of file known by its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbedFile {
    pub mime: &'static str,
    pub kind: AssetKind,
    /// The endings a file of this type may have, lower case, the usual one first.
    pub extensions: &'static [&'static str],
}

const PNG: ProbedFile = picture("image/png", &["png"]);
const JPEG: ProbedFile = picture("image/jpeg", &["jpg", "jpeg"]);
const GIF: ProbedFile = picture("image/gif", &["gif"]);
const WEBP: ProbedFile = picture("image/webp", &["webp"]);
const SVG: ProbedFile = picture("image/svg+xml", &["svg"]);

/// Every type [`probe_file_type`] can name.
const PROBED_TYPES: [ProbedFile; 5] = [PNG, JPEG, GIF, WEBP, SVG];

const fn picture(mime: &'static str, extensions: &'static [&'static str]) -> ProbedFile {
    ProbedFile {
        mime,
        kind: AssetKind::Image,
        extensions,
    }
}

/// The type of a file by its first bytes: PNG, JPEG, GIF and WebP by their signatures, and
/// `image/svg+xml` for text that starts with an `<svg` tag (after an optional byte order mark,
/// white space and one `<?xml …?>` declaration). Anything else is `None`.
#[must_use]
pub fn probe_file_type(head: &[u8]) -> Option<ProbedFile> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(PNG)
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(JPEG)
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some(GIF)
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP".as_slice()) {
        Some(WEBP)
    } else {
        starts_with_svg_tag(head).then_some(SVG)
    }
}

fn starts_with_svg_tag(head: &[u8]) -> bool {
    let text = head
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(head)
        .trim_ascii_start();
    let text = match text.strip_prefix(b"<?xml") {
        Some(rest) if rest.first().is_some_and(u8::is_ascii_whitespace) => {
            match rest.windows(2).position(|pair| pair == b"?>") {
                Some(end) => rest.get(end + 2..).unwrap_or_default().trim_ascii_start(),
                None => return false,
            }
        }
        Some(_) => return false,
        None => text,
    };
    text.strip_prefix(b"<svg")
        .and_then(<[u8]>::first)
        .is_some_and(|next| *next == b'>' || next.is_ascii_whitespace())
}

/// Whether the person may hand this file in as a picture: PNG, JPEG, GIF or WebP, never SVG
/// (an SVG file can carry a script).
#[must_use]
pub fn is_hand_in_picture(probed: &ProbedFile) -> bool {
    [PNG, JPEG, GIF, WEBP].contains(probed)
}

/// The usual ending of a file of a type the probe knows, without the dot.
#[must_use]
pub fn usual_extension(mime: &str) -> Option<&'static str> {
    PROBED_TYPES
        .iter()
        .find(|probed| probed.mime == mime)
        .and_then(|probed| probed.extensions.first().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_is_read_from_the_first_bytes_only() {
        let rows: [(&[u8], Option<&str>); 15] = [
            (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", Some("image/png")),
            (&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10], Some("image/jpeg")),
            (b"GIF89a\x01\0", Some("image/gif")),
            (b"GIF87a\x01\0", Some("image/gif")),
            (b"RIFF\x24\0\0\0WEBPVP8 ", Some("image/webp")),
            (
                b"<svg xmlns=\"http://www.w3.org/2000/svg\">",
                Some("image/svg+xml"),
            ),
            (
                b"\xEF\xBB\xBF<?xml version=\"1.0\"?>\n  <svg>",
                Some("image/svg+xml"),
            ),
            (b"RIFF\x24\0\0\0WAVEfmt ", None),
            (b"<svgx>", None),
            (b"<html><svg>", None),
            (b"<?xml-stylesheet href=\"a\"?><svg>", None),
            (b"<?xml version=\"1.0\"<svg>", None),
            (b"glTF\x02\0\0\0", None),
            (b"\x89PN", None),
            (b"", None),
        ];
        for (head, mime) in rows {
            assert_eq!(probe_file_type(head).map(|p| p.mime), mime, "{head:?}");
        }
        let svg = probe_file_type(b"<svg>");
        let png = probe_file_type(b"\x89PNG\r\n\x1a\n");
        assert_eq!(svg.map(|p| is_hand_in_picture(&p)), Some(false));
        assert_eq!(
            png.map(|p| (p.kind, is_hand_in_picture(&p))),
            Some((AssetKind::Image, true))
        );
        assert_eq!(usual_extension("image/jpeg"), Some("jpg"));
        assert_eq!(usual_extension("model/gltf-binary"), None);
    }
}
