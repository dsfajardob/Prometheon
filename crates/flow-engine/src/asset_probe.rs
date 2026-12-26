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

const PNG: ProbedFile = typed("image/png", AssetKind::Image, &["png"]);
const JPEG: ProbedFile = typed("image/jpeg", AssetKind::Image, &["jpg", "jpeg"]);
const GIF: ProbedFile = typed("image/gif", AssetKind::Image, &["gif"]);
const WEBP: ProbedFile = typed("image/webp", AssetKind::Image, &["webp"]);
const SVG: ProbedFile = typed("image/svg+xml", AssetKind::Image, &["svg"]);
const WAV: ProbedFile = typed("audio/wav", AssetKind::Audio, &["wav"]);
const OGG: ProbedFile = typed("audio/ogg", AssetKind::Audio, &["ogg", "oga", "opus"]);
const MP3: ProbedFile = typed("audio/mpeg", AssetKind::Audio, &["mp3"]);
const FLAC: ProbedFile = typed("audio/flac", AssetKind::Audio, &["flac"]);
const M4A: ProbedFile = typed("audio/mp4", AssetKind::Audio, &["m4a"]);
const MP4: ProbedFile = typed("video/mp4", AssetKind::Video, &["mp4", "m4v"]);
const QUICKTIME: ProbedFile = typed("video/quicktime", AssetKind::Video, &["mov", "qt"]);
const WEBM: ProbedFile = typed("video/webm", AssetKind::Video, &["webm"]);
const GLB: ProbedFile = typed("model/gltf-binary", AssetKind::Model3d, &["glb"]);
const WOFF: ProbedFile = typed("font/woff", AssetKind::Font, &["woff"]);
const WOFF2: ProbedFile = typed("font/woff2", AssetKind::Font, &["woff2"]);
const OTF: ProbedFile = typed("font/otf", AssetKind::Font, &["otf"]);
/// A TrueType font may also be named `.otf`.
const TTF: ProbedFile = typed("font/ttf", AssetKind::Font, &["ttf", "otf"]);

/// Every type [`probe_file_type`] can name.
const PROBED_TYPES: [ProbedFile; 18] = [
    PNG, JPEG, GIF, WEBP, SVG, WAV, OGG, MP3, FLAC, M4A, MP4, QUICKTIME, WEBM, GLB, WOFF, WOFF2,
    OTF, TTF,
];

/// The brands of pictures kept in the MP4 box format (AVIF, HEIF); the probe does not name them.
const PICTURE_BRANDS: [&[u8]; 6] = [b"avif", b"avis", b"heic", b"heix", b"mif1", b"msf1"];

const fn typed(
    mime: &'static str,
    kind: AssetKind,
    extensions: &'static [&'static str],
) -> ProbedFile {
    ProbedFile {
        mime,
        kind,
        extensions,
    }
}

/// The type of a file by its first bytes: pictures (PNG, JPEG, GIF, WebP), sound (WAV, OGG,
/// MP3, FLAC, MP4 audio), video (MP4, QuickTime, WebM), GLB and fonts (WOFF, WOFF2, TrueType,
/// OpenType) by their signatures, and `image/svg+xml` for text that starts with an `<svg` tag
/// (after an optional byte order mark, white space and one `<?xml …?>` declaration). A
/// signature a text could start with also needs the binary byte after it. Anything else is
/// `None`.
#[must_use]
pub fn probe_file_type(head: &[u8]) -> Option<ProbedFile> {
    let at = |range: std::ops::Range<usize>| head.get(range).unwrap_or_default();
    let binary_after_tag = head.get(4) == Some(&0);
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(PNG)
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(JPEG)
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some(GIF)
    } else if head.starts_with(b"RIFF") && at(8..12) == b"WEBP" {
        Some(WEBP)
    } else if head.starts_with(b"RIFF") && at(8..12) == b"WAVE" {
        Some(WAV)
    } else if head.starts_with(b"OggS") && binary_after_tag {
        Some(OGG)
    } else if head.starts_with(b"fLaC") {
        Some(FLAC)
    } else if (head.starts_with(b"ID3") && head.get(3).is_some_and(|v| (2..=4).contains(v)))
        || is_mp3_frame(at(0..3))
    {
        Some(MP3)
    } else if at(4..8) == b"ftyp" {
        mp4_by_brand(at(8..12))
    } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some(WEBM)
    } else if head.starts_with(b"glTF") && at(4..8) == [2, 0, 0, 0] {
        Some(GLB)
    } else if head.starts_with(b"wOFF") {
        Some(WOFF)
    } else if head.starts_with(b"wOF2") {
        Some(WOFF2)
    } else if head.starts_with(b"OTTO") && binary_after_tag {
        Some(OTF)
    } else if head.starts_with(&[0, 1, 0, 0]) || (head.starts_with(b"true") && binary_after_tag) {
        Some(TTF)
    } else {
        starts_with_svg_tag(head).then_some(SVG)
    }
}

/// An MPEG layer III frame header: the sync bits, a bit rate and a sample rate that exist.
fn is_mp3_frame(header: &[u8]) -> bool {
    match header {
        [0xFF, second, third] => {
            (second & 0xE6) == 0xE2 && (third & 0xF0) != 0xF0 && (third & 0x0C) != 0x0C
        }
        _ => false,
    }
}

fn mp4_by_brand(brand: &[u8]) -> Option<ProbedFile> {
    if brand == b"M4A " {
        Some(M4A)
    } else if brand == b"qt  " {
        Some(QUICKTIME)
    } else if PICTURE_BRANDS.contains(&brand) {
        None
    } else {
        Some(MP4)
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

/// The type a file's ending names, when it is a type the probe knows. `extension` is lower case,
/// without the dot.
#[must_use]
pub fn type_named_by(extension: &str) -> Option<ProbedFile> {
    PROBED_TYPES
        .iter()
        .copied()
        .find(|probed| probed.extensions.contains(&extension))
}

/// The usual ending of a file of a type the probe knows, without the dot.
#[must_use]
pub fn usual_extension(mime: &str) -> Option<&'static str> {
    PROBED_TYPES
        .iter()
        .find(|probed| probed.mime == mime)
        .and_then(|probed| probed.extensions.first().copied())
}

/// One built header of every type the probe names, for the tests of this crate.
#[cfg(test)]
pub(crate) const KNOWN_HEADERS: [(&[u8], &str); 20] = [
    (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "image/png"),
    (&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10], "image/jpeg"),
    (b"GIF89a\x01\0", "image/gif"),
    (b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
    (
        b"<svg xmlns=\"http://www.w3.org/2000/svg\">",
        "image/svg+xml",
    ),
    (b"RIFF\x24\0\0\0WAVEfmt ", "audio/wav"),
    (b"OggS\0\x02\0\0\0\0", "audio/ogg"),
    (b"ID3\x04\0\0\0\0\x10", "audio/mpeg"),
    (&[0xFF, 0xFB, 0x90, 0x64], "audio/mpeg"),
    (b"fLaC\0\0\0\x22", "audio/flac"),
    (b"\0\0\0\x20ftypM4A \0\0\0\0", "audio/mp4"),
    (b"\0\0\0\x20ftypisom\0\0\x02\0", "video/mp4"),
    (b"\0\0\0\x14ftypqt  \0\0\0\0", "video/quicktime"),
    (&[0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42], "video/webm"),
    (b"glTF\x02\0\0\0\x10\0\0\0", "model/gltf-binary"),
    (b"wOFF\0\x01\0\0", "font/woff"),
    (b"wOF2\0\x01\0\0", "font/woff2"),
    (&[0, 1, 0, 0, 0, 0x0E], "font/ttf"),
    (b"true\0\x0E\0\x80", "font/ttf"),
    (b"OTTO\0\x0B\0\x80", "font/otf"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_video_fonts_and_glb_are_read_from_their_first_bytes() {
        for (head, mime) in KNOWN_HEADERS {
            let probed = probe_file_type(head).map(|p| p.mime);
            assert_eq!(probed, Some(mime), "{head:?}");
        }
        let kinds = [
            ("audio/flac", AssetKind::Audio),
            ("video/webm", AssetKind::Video),
            ("model/gltf-binary", AssetKind::Model3d),
            ("font/woff2", AssetKind::Font),
        ];
        for (mime, kind) in kinds {
            let head = KNOWN_HEADERS
                .iter()
                .find(|(_, m)| *m == mime)
                .map(|(h, _)| *h);
            assert_eq!(head.and_then(probe_file_type).map(|p| p.kind), Some(kind));
        }
        // Text that starts like a signature, an AAC frame and a picture in the MP4 box format.
        let near_misses: [&[u8]; 6] = [
            b"true story",
            b"OTTO,Hamburg",
            b"ID3 tags",
            b"OggS is a word",
            &[0xFF, 0xF1, 0x50, 0x80],
            b"\0\0\0\x1cftypavif",
        ];
        for head in near_misses {
            assert_eq!(probe_file_type(head), None, "{head:?}");
        }
        assert_eq!(type_named_by("otf").map(|p| p.mime), Some("font/otf"));
        assert_eq!(type_named_by("json"), None);
    }

    #[test]
    fn the_type_is_read_from_the_first_bytes_only() {
        let rows: [(&[u8], Option<&str>); 14] = [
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
            (b"<svgx>", None),
            (b"<html><svg>", None),
            (b"<?xml-stylesheet href=\"a\"?><svg>", None),
            (b"<?xml version=\"1.0\"<svg>", None),
            (b"glTF\x01\0\0\0", None),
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
        assert_eq!(usual_extension("model/gltf-binary"), Some("glb"));
        assert_eq!(usual_extension("application/zip"), None);
    }
}
