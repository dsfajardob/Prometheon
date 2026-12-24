//! Width and height of a picture, and the length of a sound, read from the
//! first bytes of the file itself (PNG, GIF, WebP, JPEG, WAV, FLAC).
//!
//! Pure: no reader touches the disk, and none indexes a slice without a check.
//! A number the format does not allow, a zero, or a header cut short gives no
//! measure instead of a wrong one. SVG is text and is never parsed here.

use flow_contracts::AssetMeasures;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// The largest width or height a PNG may declare (2^31 - 1).
const PNG_MAX_SIDE: u32 = 0x7FFF_FFFF;
/// Segments looked at before a JPEG's frame header; real files need a few dozen.
const JPEG_SEGMENT_LIMIT: usize = 1024;
/// Chunks looked at before a WAV file's `data` chunk.
const RIFF_CHUNK_LIMIT: usize = 64;

/// Width and height, or a length, read from the bytes given. None for anything
/// it cannot read safely.
///
/// `head` is the start of the file, `size_bytes` the size of the whole file.
/// `tail` (the end of a larger file) is read by none of these six types.
#[must_use]
pub fn read_measures(
    mime: &str,
    head: &[u8],
    _tail: &[u8],
    size_bytes: u64,
) -> Option<AssetMeasures> {
    if u64::try_from(head.len()).ok()? > size_bytes {
        return None;
    }
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "image/png" => png(head),
        "image/gif" => gif(head),
        "image/webp" => webp(head),
        "image/jpeg" => jpeg(head),
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => wav(head, size_bytes),
        "audio/flac" | "audio/x-flac" => flac(head),
        // SVG, and every type whose numbers this file does not read.
        _ => None,
    }
}

fn picture(width: u32, height: u32) -> Option<AssetMeasures> {
    (width > 0 && height > 0).then_some(AssetMeasures {
        width_px: Some(width),
        height_px: Some(height),
        ..AssetMeasures::default()
    })
}

fn length(duration_ms: u64) -> Option<AssetMeasures> {
    (duration_ms > 0).then_some(AssetMeasures {
        duration_ms: Some(duration_ms),
        ..AssetMeasures::default()
    })
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    let end = at.checked_add(N)?;
    <[u8; N]>::try_from(data.get(at..end)?).ok()
}

fn byte(data: &[u8], at: usize) -> Option<u8> {
    data.get(at).copied()
}

fn u16_le(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_le_bytes)
}

fn u16_be(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_be_bytes)
}

fn u32_le(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(u32::from_le_bytes)
}

fn u32_be(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(u32::from_be_bytes)
}

fn u24_le(data: &[u8], at: usize) -> Option<u32> {
    bytes::<3>(data, at).map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
}

fn u24_be(data: &[u8], at: usize) -> Option<u32> {
    bytes::<3>(data, at).map(|[a, b, c]| u32::from_be_bytes([0, a, b, c]))
}

/// Whether `want` lies at `at`.
fn tag(data: &[u8], at: usize, want: &[u8]) -> bool {
    let Some(end) = at.checked_add(want.len()) else {
        return false;
    };
    data.get(at..end) == Some(want)
}

/// The signature, then the `IHDR` chunk first with its width and height.
fn png(head: &[u8]) -> Option<AssetMeasures> {
    if !head.starts_with(&PNG_SIGNATURE) || u32_be(head, 8)? != 13 || !tag(head, 12, b"IHDR") {
        return None;
    }
    let (width, height) = (u32_be(head, 16)?, u32_be(head, 20)?);
    if width > PNG_MAX_SIDE || height > PNG_MAX_SIDE {
        return None;
    }
    picture(width, height)
}

/// The logical screen: bytes 6 to 10.
fn gif(head: &[u8]) -> Option<AssetMeasures> {
    if !head.starts_with(b"GIF87a") && !head.starts_with(b"GIF89a") {
        return None;
    }
    picture(u32::from(u16_le(head, 6)?), u32::from(u16_le(head, 8)?))
}

/// The first chunk after `WEBP`: lossy `VP8 `, lossless `VP8L` or extended `VP8X`.
fn webp(head: &[u8]) -> Option<AssetMeasures> {
    if !tag(head, 0, b"RIFF") || !tag(head, 8, b"WEBP") {
        return None;
    }
    match head.get(12..16)? {
        b"VP8 " => {
            // A key frame (bit 0 clear) and its start code; the sides are 14 bits each.
            if byte(head, 20)? & 1 != 0 || !tag(head, 23, &[0x9D, 0x01, 0x2A]) {
                return None;
            }
            picture(
                u32::from(u16_le(head, 26)? & 0x3FFF),
                u32::from(u16_le(head, 28)? & 0x3FFF),
            )
        }
        b"VP8L" => {
            let bits = u32_le(head, 21)?;
            // The signature byte, and version 0 in the top three bits.
            if byte(head, 20)? != 0x2F || bits >> 29 != 0 {
                return None;
            }
            picture((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1)
        }
        b"VP8X" => {
            let (width, height) = (u24_le(head, 24)? + 1, u24_le(head, 27)? + 1);
            // The format allows a canvas of at most 2^32 - 1 pixels.
            if u64::from(width) * u64::from(height) > u64::from(u32::MAX) {
                return None;
            }
            picture(width, height)
        }
        _ => None,
    }
}

/// A frame header (SOF) marker; DHT (C4), JPG (C8) and DAC (CC) are not.
fn is_frame_header(marker: u8) -> bool {
    matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
}

/// The first frame header, walking the segments before it (an EXIF block among them).
fn jpeg(head: &[u8]) -> Option<AssetMeasures> {
    if !head.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2usize;
    for _ in 0..JPEG_SEGMENT_LIMIT {
        if byte(head, at)? != 0xFF {
            return None;
        }
        // Fill bytes: any number of 0xFF before the marker. Bounded by the slice.
        while byte(head, at)? == 0xFF {
            at += 1;
        }
        let marker = byte(head, at)?;
        at += 1;
        match marker {
            // Markers without a length.
            0x01 | 0xD0..=0xD7 => continue,
            // A second start, the end, or the image data before any frame header.
            0xD8..=0xDA => return None,
            0xC0..=0xFE => {}
            _ => return None,
        }
        let segment = usize::from(u16_be(head, at)?);
        let end = at.checked_add(segment)?;
        if is_frame_header(marker) {
            // Length, precision, height, width, components: the whole segment must be here.
            if segment < 8 || end > head.len() {
                return None;
            }
            return picture(
                u32::from(u16_be(head, at + 5)?),
                u32::from(u16_be(head, at + 3)?),
            );
        }
        if segment < 2 {
            return None;
        }
        at = end;
    }
    None
}

/// The byte rate of `fmt ` and the size of `data`, which must fit in the file.
fn wav(head: &[u8], size_bytes: u64) -> Option<AssetMeasures> {
    if !tag(head, 0, b"RIFF") || !tag(head, 8, b"WAVE") {
        return None;
    }
    let mut byte_rate = None;
    let mut at = 12usize;
    for _ in 0..RIFF_CHUNK_LIMIT {
        if at > head.len() {
            return None;
        }
        let size = u32_le(head, at + 4)?;
        let body = at + 8;
        if tag(head, at, b"fmt ") {
            if size < 16 {
                return None;
            }
            byte_rate = Some(u32_le(head, body + 8)?);
        } else if tag(head, at, b"data") {
            let end = u64::try_from(body).ok()?.checked_add(u64::from(size))?;
            if end > size_bytes {
                return None;
            }
            let rate = u64::from(byte_rate.filter(|rate| *rate > 0)?);
            return length(u64::from(size).checked_mul(1000)? / rate);
        }
        // A chunk of odd size is followed by one pad byte.
        let padded = u64::from(size) + u64::from(size % 2);
        at = body.checked_add(usize::try_from(padded).ok()?)?;
    }
    None
}

/// `STREAMINFO`, the first metadata block: sample rate and total samples.
fn flac(head: &[u8]) -> Option<AssetMeasures> {
    if !tag(head, 0, b"fLaC") || byte(head, 4)? & 0x7F != 0 || u24_be(head, 5)? != 34 {
        return None;
    }
    if head.len() < 8 + 34 {
        return None;
    }
    let rate = u64::from(u32_be(head, 18)? >> 12);
    let samples = (u64::from(byte(head, 21)? & 0x0F) << 32) | u64::from(u32_be(head, 22)?);
    if rate == 0 {
        return None;
    }
    length(samples.checked_mul(1000)? / rate)
}

#[cfg(test)]
mod tests {
    use super::{PNG_SIGNATURE, read_measures};
    use flow_contracts::AssetMeasures;

    const MIMES: [&str; 7] = [
        "image/png",
        "image/gif",
        "image/webp",
        "image/jpeg",
        "audio/wav",
        "audio/flac",
        "image/svg+xml",
    ];

    fn png_file(width: u32, height: u32) -> Vec<u8> {
        let mut file = PNG_SIGNATURE.to_vec();
        file.extend(13u32.to_be_bytes());
        file.extend(b"IHDR");
        file.extend(width.to_be_bytes());
        file.extend(height.to_be_bytes());
        file
    }

    fn gif_file(width: u16, height: u16) -> Vec<u8> {
        [
            b"GIF89a".as_slice(),
            &width.to_le_bytes(),
            &height.to_le_bytes(),
        ]
        .concat()
    }

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(body.len()).unwrap_or(u32::MAX);
        [id.as_slice(), &size.to_le_bytes(), body].concat()
    }

    fn riff(form: &[u8; 4], chunks: &[u8]) -> Vec<u8> {
        let size = u32::try_from(chunks.len() + 4).unwrap_or(u32::MAX);
        [b"RIFF".as_slice(), &size.to_le_bytes(), form, chunks].concat()
    }

    fn vp8(width: u16, height: u16) -> Vec<u8> {
        let frame = [
            &[0x10, 0x02, 0x00, 0x9D, 0x01, 0x2A][..],
            &width.to_le_bytes(),
            &height.to_le_bytes(),
        ]
        .concat();
        riff(b"WEBP", &chunk(b"VP8 ", &frame))
    }

    fn vp8l(width: u32, height: u32) -> Vec<u8> {
        let bits = (width - 1) | ((height - 1) << 14);
        riff(
            b"WEBP",
            &chunk(b"VP8L", &[&[0x2F][..], &bits.to_le_bytes()].concat()),
        )
    }

    fn vp8x(width: u32, height: u32) -> Vec<u8> {
        let side = |value: u32| (value - 1).to_le_bytes()[..3].to_vec();
        let body = [vec![0x08, 0, 0, 0], side(width), side(height)].concat();
        riff(b"WEBP", &chunk(b"VP8X", &body))
    }

    /// A start, an EXIF block as long as a segment can be, then the frame header.
    fn jpeg_file(width: u16, height: u16) -> Vec<u8> {
        let mut file = vec![0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF];
        file.extend(b"Exif\0\0");
        file.resize(4 + 0xFFFF, 0);
        file.extend([0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        file.extend(height.to_be_bytes());
        file.extend(width.to_be_bytes());
        file.extend([0x01, 0x01, 0x11, 0x00]);
        file
    }

    /// The header only: `fmt `, a `LIST` of odd size with its pad byte, the `data` header.
    fn wav_head(byte_rate: u32, data_size: u32) -> Vec<u8> {
        let fmt = [
            &[1, 0, 1, 0][..],
            &8000u32.to_le_bytes(),
            &byte_rate.to_le_bytes(),
            &[2, 0, 16, 0],
        ]
        .concat();
        let chunks = [
            chunk(b"fmt ", &fmt),
            chunk(b"LIST", b"odd"),
            vec![0],
            b"data".to_vec(),
            data_size.to_le_bytes().to_vec(),
        ]
        .concat();
        riff(b"WAVE", &chunks)
    }

    fn flac_file(rate: u64, samples: u64) -> Vec<u8> {
        let packed = (rate << 44) | (1 << 41) | (15 << 36) | samples;
        let info = [
            &[0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0][..],
            &packed.to_be_bytes(),
            &[0; 16],
        ]
        .concat();
        [b"fLaC".as_slice(), &[0x80, 0, 0, 34], &info].concat()
    }

    fn size_of(file: &[u8]) -> u64 {
        u64::try_from(file.len()).unwrap_or(u64::MAX)
    }

    fn sized(width: u32, height: u32) -> Option<AssetMeasures> {
        Some(AssetMeasures {
            width_px: Some(width),
            height_px: Some(height),
            ..AssetMeasures::default()
        })
    }

    fn lasting(duration_ms: u64) -> Option<AssetMeasures> {
        Some(AssetMeasures {
            duration_ms: Some(duration_ms),
            ..AssetMeasures::default()
        })
    }

    /// (type, head, size of the whole file, measure).
    fn readable() -> Vec<(&'static str, Vec<u8>, u64, Option<AssetMeasures>)> {
        let wav = wav_head(16_000, 24_000);
        let wav_size = size_of(&wav) + 24_000;
        [
            ("image/png", png_file(640, 480), sized(640, 480)),
            ("image/gif", gif_file(320, 200), sized(320, 200)),
            ("image/webp", vp8(100 | 0x4000, 50), sized(100, 50)),
            ("image/webp", vp8l(4000, 3000), sized(4000, 3000)),
            ("image/webp", vp8x(5000, 4000), sized(5000, 4000)),
            ("image/jpeg", jpeg_file(1920, 1080), sized(1920, 1080)),
            ("audio/flac", flac_file(44_100, 441_000), lasting(10_000)),
        ]
        .into_iter()
        .map(|(mime, file, measure)| {
            let size = size_of(&file);
            (mime, file, size, measure)
        })
        .chain([("audio/x-wav", wav, wav_size, lasting(1500))])
        .collect()
    }

    #[test]
    fn reads_sides_of_pictures_and_lengths_of_sounds() {
        for (mime, head, size, expected) in readable() {
            assert_eq!(read_measures(mime, &head, &[], size), expected, "{mime}");
        }
    }

    #[test]
    fn cut_short_zero_and_overflowing_numbers_give_no_measure() {
        for (mime, head, _, _) in readable() {
            for cut in 0..head.len() {
                let part = &head[..cut];
                assert_eq!(
                    read_measures(mime, part, &[], size_of(part)),
                    None,
                    "{mime} {cut}"
                );
            }
        }
        let wav = wav_head(16_000, u32::MAX);
        let cases = [
            ("image/png", png_file(0, 10)),
            ("image/png", png_file(0x8000_0000, 1)),
            ("image/gif", gif_file(10, 0)),
            ("image/webp", vp8(0, 5)),
            ("image/webp", vp8x(0x1_0000, 0x1_0000)),
            ("image/jpeg", jpeg_file(10, 0)),
            ("audio/wav", wav_head(16_000, 0)),
            ("audio/wav", wav_head(0, 24_000)),
            ("audio/flac", flac_file(44_100, 0)),
            ("audio/flac", flac_file(0, 441_000)),
        ];
        for (mime, head) in cases {
            assert_eq!(
                read_measures(mime, &head, &[], size_of(&head) + 24_000),
                None,
                "{mime}"
            );
        }
        // The sound said to be longer than the file holds.
        assert_eq!(
            read_measures("audio/wav", &wav, &[], size_of(&wav) + 24_000),
            None
        );
        // A head longer than the file it came from.
        assert_eq!(read_measures("image/png", &png_file(1, 1), &[], 3), None);
    }

    #[test]
    fn svg_gets_no_measure() {
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>".to_vec();
        for head in [svg, png_file(10, 10)] {
            assert_eq!(
                read_measures("image/svg+xml", &head, &[], size_of(&head)),
                None
            );
        }
    }

    #[test]
    fn no_head_makes_a_reader_panic() {
        let check = |head: &[u8], size: u64| {
            for mime in MIMES {
                if let Some(found) = read_measures(mime, head, head, size) {
                    assert!(found.width_px != Some(0) && found.height_px != Some(0));
                    assert!(found.duration_ms != Some(0));
                }
            }
        };
        let samples: Vec<Vec<u8>> = readable().into_iter().map(|(_, head, _, _)| head).collect();
        for sample in &samples {
            for cut in 0..=sample.len() {
                check(&sample[..cut], size_of(sample));
            }
        }
        let mut seed: u64 = 0x5EED_A55E_7003_C0DE;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..1000 {
            let start = &samples[round % samples.len()];
            let keep = usize::try_from(next() % 40).unwrap_or(0).min(start.len());
            let mut head = start[..keep].to_vec();
            let extra = next() % 600;
            head.extend((0..extra).map(|_| next().to_le_bytes()[0]));
            check(&head, size_of(&head) + next() % 100_000);
        }
    }
}
