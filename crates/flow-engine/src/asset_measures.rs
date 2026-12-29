//! Width and height of a picture, and the length of a sound or a video, read
//! from the bytes of the file itself: PNG, GIF, WebP, JPEG, WAV and FLAC from
//! their first bytes; OGG, MP3, MP4 (and QuickTime) and WebM from the first
//! bytes and, where the format keeps its numbers there, the last.
//!
//! Pure: no reader touches the disk, and none indexes a slice without a check.
//! A number the format does not allow, a zero, a header cut short, or a number
//! that lies outside the bytes given gives no measure instead of a wrong one.
//! SVG is text and is never parsed here.

use std::collections::BTreeMap;

use flow_contracts::AssetMeasures;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// The largest width or height a PNG may declare (2^31 - 1).
const PNG_MAX_SIDE: u32 = 0x7FFF_FFFF;
/// Segments looked at before a JPEG's frame header; real files need a few dozen.
const JPEG_SEGMENT_LIMIT: usize = 1024;
/// Chunks looked at before a WAV file's `data` chunk.
const RIFF_CHUNK_LIMIT: usize = 64;
/// The fixed part of an Ogg page header, before its table of segments.
const OGG_PAGE_HEADER: usize = 27;
/// Boxes (MP4) or elements (WebM) looked at in one parent; real files need a few.
const CHILD_LIMIT: usize = 64;
/// MP4 box types, as numbers.
const MOOV: u64 = 0x6D6F_6F76;
const MVHD: u64 = 0x6D76_6864;
/// WebM (EBML) element ids, with their length marker.
const EBML_HEADER: u64 = 0x1A45_DFA3;
const SEGMENT: u64 = 0x1853_8067;
const SEGMENT_INFO: u64 = 0x1549_A966;
const TIMECODE_SCALE: u64 = 0x2A_D7B1;
const DURATION: u64 = 0x4489;
/// A WebM tick when the file names none: one millisecond, in nanoseconds.
const DEFAULT_TIMECODE_SCALE: u64 = 1_000_000;
/// Above 2^53 milliseconds a float no longer holds every whole number.
const MAX_FLOAT_MS: f64 = 9_007_199_254_740_992.0;

/// Width and height, or a length, read from the bytes given. None for anything
/// it cannot read safely.
///
/// `head` is the start of the file, `tail` its end (empty when the head is the
/// whole file), `size_bytes` the size of the whole file.
#[must_use]
pub fn read_measures(
    mime: &str,
    head: &[u8],
    tail: &[u8],
    size_bytes: u64,
) -> Option<AssetMeasures> {
    if u64::try_from(head.len()).ok()? > size_bytes || u64::try_from(tail.len()).ok()? > size_bytes
    {
        return None;
    }
    let given = Given {
        head,
        tail,
        size: size_bytes,
    };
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
        "audio/ogg" | "audio/opus" | "video/ogg" | "application/ogg" => ogg(given),
        "audio/mpeg" | "audio/mp3" => mp3(head),
        "video/mp4" | "audio/mp4" | "audio/x-m4a" | "video/quicktime" => mp4(given),
        "video/webm" | "audio/webm" => webm(given),
        // SVG, and every type whose numbers this file does not read.
        _ => None,
    }
}

/// The bytes given, in their places in the file: the head from its start, the
/// tail at its end.
#[derive(Clone, Copy)]
struct Given<'a> {
    head: &'a [u8],
    tail: &'a [u8],
    size: u64,
}

impl<'a> Given<'a> {
    /// `len` bytes at `at` in the file, when they lie whole in the head or in the tail.
    fn get(self, at: u64, len: usize) -> Option<&'a [u8]> {
        let end = at.checked_add(u64::try_from(len).ok()?)?;
        let tail_start = self
            .size
            .checked_sub(u64::try_from(self.tail.len()).ok()?)?;
        let (part, from) = if end <= u64::try_from(self.head.len()).ok()? {
            (self.head, at)
        } else if !self.tail.is_empty() && at >= tail_start && end <= self.size {
            (self.tail, at.checked_sub(tail_start)?)
        } else {
            return None;
        };
        let from = usize::try_from(from).ok()?;
        part.get(from..from.checked_add(len)?)
    }

    /// A number of `len` bytes (at most eight) at `at`, the first byte highest.
    fn be(self, at: u64, len: u64) -> Option<u64> {
        if len > 8 {
            return None;
        }
        let bytes = self.get(at, usize::try_from(len).ok()?)?;
        Some(
            bytes
                .iter()
                .fold(0u64, |value, byte| (value << 8) | u64::from(*byte)),
        )
    }

    /// The last bytes of the file: the tail, or the head when it is the whole file.
    fn end(self) -> Option<&'a [u8]> {
        if self.tail.is_empty() {
            (u64::try_from(self.head.len()).ok()? == self.size).then_some(self.head)
        } else {
            Some(self.tail)
        }
    }
}

/// Reads one child at `at` of a parent that ends at `parent_end`: its type or
/// id, where its body starts, and where it ends.
type ChildHeader = fn(Given<'_>, u64, u64) -> Option<(u64, u64, u64)>;

/// The first child `want` between `start` and `end`: its body and its end.
fn find_child(
    given: Given<'_>,
    header: ChildHeader,
    (start, end): (u64, u64),
    want: u64,
) -> Option<(u64, u64)> {
    let mut at = start;
    for _ in 0..CHILD_LIMIT {
        if at >= end {
            return None;
        }
        let (id, body, child_end) = header(given, at, end)?;
        // Each child ends inside its parent and after its own start: the walk moves on.
        if body > child_end || child_end > end || child_end <= at {
            return None;
        }
        if id == want {
            return Some((body, child_end));
        }
        at = child_end;
    }
    None
}

/// `count` units at `rate` units a second, as a length.
fn per_rate(count: u64, rate: u64) -> Option<AssetMeasures> {
    let ms = (u128::from(count) * 1000).checked_div(u128::from(rate))?;
    length(u64::try_from(ms).ok()?)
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

/// The byte rate of `fmt ` and the combined size of every `data` chunk, which must fit in the
/// file. Refuses duplicate `fmt ` chunks and sums multiple `data` chunks so a second `data`
/// chunk cannot make a long WAV read short.
fn wav(head: &[u8], size_bytes: u64) -> Option<AssetMeasures> {
    if !tag(head, 0, b"RIFF") || !tag(head, 8, b"WAVE") {
        return None;
    }
    let head_len = u64::try_from(head.len()).ok()?;
    let mut byte_rate = None;
    let mut data_bytes: u64 = 0;
    let mut found_data = false;
    let mut at = 12usize;
    let mut chunks = 0usize;
    while at < head.len() {
        // When `head` is only a prefix of a larger file, cap pre-data chunk scanning; when
        // `head` is the whole file, walk every chunk (each is >= 8 bytes so the loop ends).
        if head_len < size_bytes && chunks >= RIFF_CHUNK_LIMIT {
            return None;
        }
        chunks += 1;
        let size = u32_le(head, at + 4)?;
        let body = at.checked_add(8)?;
        let body_u64 = u64::try_from(body).ok()?;
        let end = body_u64.checked_add(u64::from(size))?;
        if end > size_bytes {
            return None;
        }
        if tag(head, at, b"fmt ") {
            if byte_rate.is_some() || size < 16 || body.checked_add(16)? > head.len() {
                return None;
            }
            byte_rate = Some(u32_le(head, body + 8)?);
        } else if tag(head, at, b"data") {
            data_bytes = data_bytes.checked_add(u64::from(size))?;
            found_data = true;
        }
        // A chunk of odd size is followed by one pad byte (may be omitted at EOF).
        let padded = u64::from(size) + u64::from(size % 2);
        let next = body_u64.checked_add(padded)?;
        if next > size_bytes {
            if size % 2 == 1 && end == size_bytes {
                break;
            }
            return None;
        }
        if next > head_len {
            // Chunk body extends past the partial `head` buffer into the rest of the file.
            break;
        }
        at = usize::try_from(next).ok()?;
    }
    if !found_data {
        return None;
    }
    let rate = u64::from(byte_rate.filter(|rate| *rate > 0)?);
    length(data_bytes.checked_mul(1000)? / rate)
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

/// The rate from the identification header (Vorbis or Opus) and the duration across every
/// logical bitstream. When the whole file is in memory, walks every Ogg page from byte 0 so
/// chained streams sum, embedded `OggS` bytes inside payloads cannot fool the scanner, and
/// non-monotonic granules or trailing garbage are refused.
fn ogg(given: Given<'_>) -> Option<AssetMeasures> {
    if given.tail.is_empty() && u64::try_from(given.head.len()).ok() == Some(given.size) {
        return ogg_whole(given.head);
    }
    let head = given.head;
    // Version 0 and the flag that a stream begins on this page.
    if !tag(head, 0, b"OggS") || byte(head, 4)? != 0 || byte(head, 5)? & 0x02 == 0 {
        return None;
    }
    let serial = u32_le(head, 14)?;
    let segments = usize::from(byte(head, 26)?);
    let table_start = OGG_PAGE_HEADER;
    let table_end = table_start.checked_add(segments)?;
    let body_len: usize = head
        .get(table_start..table_end)?
        .iter()
        .map(|s| usize::from(*s))
        .sum();
    let body = head.get(table_end..table_end.checked_add(body_len)?)?;
    let (rate, pre_skip) = ogg_codec_header(body)?;
    let granule = last_granule(given.end()?, serial)?;
    per_rate(granule.checked_sub(pre_skip)?, rate)
}

fn ogg_codec_header(body: &[u8]) -> Option<(u64, u64)> {
    if tag(body, 0, b"\x01vorbis") && body.len() >= 30 {
        let rate = u64::from(u32_le(body, 12)?);
        (rate > 0).then_some((rate, 0))
    } else if tag(body, 0, b"OpusHead") && body.len() >= 19 {
        // Opus counts at 48 kHz whatever the input rate, and drops its first samples.
        Some((48_000, u64::from(u16_le(body, 10)?)))
    } else {
        None
    }
}

struct OggStream {
    rate: u64,
    pre_skip: u64,
    max_granule: u64,
    has_granule: bool,
    ended: bool,
}

fn ogg_chain_duration_ms(streams: &BTreeMap<u32, OggStream>) -> Option<u64> {
    if streams.is_empty() {
        return None;
    }
    let mut longest = 0u64;
    for stream in streams.values() {
        if !stream.has_granule {
            return None;
        }
        let samples = stream.max_granule.checked_sub(stream.pre_skip)?;
        let ms = u64::try_from((u128::from(samples) * 1000).checked_div(u128::from(stream.rate))?)
            .ok()?;
        longest = longest.max(ms);
    }
    Some(longest)
}

fn ogg_whole(data: &[u8]) -> Option<AssetMeasures> {
    if data.is_empty() {
        return None;
    }
    let mut at = 0usize;
    let mut total_ms = 0u64;
    let mut streams: BTreeMap<u32, OggStream> = BTreeMap::new();
    let mut seen_non_bos = false;

    while at < data.len() {
        if !tag(data, at, b"OggS") || byte(data, at + 4)? != 0 {
            return None;
        }
        let flags = byte(data, at + 5)?;
        let granule_raw = i64::from_le_bytes(bytes(data, at + 6)?);
        let serial = u32_le(data, at + 14)?;
        let segments = usize::from(byte(data, at + 26)?);
        let table_start = at.checked_add(OGG_PAGE_HEADER)?;
        let table_end = table_start.checked_add(segments)?;
        let table = data.get(table_start..table_end)?;
        let body_len: usize = table.iter().map(|s| usize::from(*s)).sum();
        let page_end = table_end.checked_add(body_len)?;
        let body = data.get(table_end..page_end)?;

        if flags & 0x02 != 0 {
            if seen_non_bos {
                // Chained bitstream: every stream in the previous link must have ended.
                if !streams.values().all(|s| s.ended) {
                    return None;
                }
                total_ms = total_ms.checked_add(ogg_chain_duration_ms(&streams)?)?;
                streams.clear();
                seen_non_bos = false;
            }
            if streams.contains_key(&serial) {
                return None;
            }
            let (rate, pre_skip) = ogg_codec_header(body)?;
            streams.insert(
                serial,
                OggStream {
                    rate,
                    pre_skip,
                    max_granule: 0,
                    has_granule: false,
                    ended: false,
                },
            );
        } else {
            seen_non_bos = true;
        }

        let stream = streams.get_mut(&serial)?;
        if granule_raw == -1 {
            // Valid: no packet ends on this page.
        } else if granule_raw < -1 {
            return None;
        } else {
            let g = u64::try_from(granule_raw).ok()?;
            if stream.has_granule && g < stream.max_granule {
                return None;
            }
            stream.max_granule = g;
            stream.has_granule = true;
        }
        if flags & 0x04 != 0 {
            stream.ended = true;
        }
        at = page_end;
    }

    total_ms = total_ms.checked_add(ogg_chain_duration_ms(&streams)?)?;
    length(total_ms)
}

/// The granule position of the last whole page of stream `serial` in `end`,
/// walking back from the end; a page of another stream is passed over.
fn last_granule(end: &[u8], serial: u32) -> Option<u64> {
    let last = end.len().checked_sub(OGG_PAGE_HEADER)?;
    for at in (0..=last).rev() {
        if !tag(end, at, b"OggS")
            || byte(end, at + 4) != Some(0)
            || u32_le(end, at + 14) != Some(serial)
        {
            continue;
        }
        let segments = usize::from(byte(end, at + 26)?);
        let table_at = at + OGG_PAGE_HEADER;
        let Some(table) = end.get(table_at..).and_then(|rest| rest.get(..segments)) else {
            continue;
        };
        let body: usize = table.iter().map(|size| usize::from(*size)).sum();
        if table_at + segments + body > end.len() {
            continue;
        }
        // A negative position (no packet ends on the page) gives no length.
        return u64::try_from(i64::from_le_bytes(bytes(end, at + 6)?)).ok();
    }
    None
}

/// The first frame after any ID3v2 tag and, in it, the `Xing` (variable rate)
/// or `Info` (constant rate) header with its count of frames.
fn mp3(head: &[u8]) -> Option<AssetMeasures> {
    let at = if tag(head, 0, b"ID3") {
        let size = bytes::<4>(head, 6)?;
        if size.iter().any(|part| part & 0x80 != 0) {
            return None;
        }
        // Seven bits a byte, after the ten bytes of the tag's header; a footer adds ten.
        let size = size
            .iter()
            .fold(0usize, |total, part| (total << 7) | usize::from(*part));
        let footer = if byte(head, 5)? & 0x10 != 0 { 10 } else { 0 };
        10 + size + footer
    } else {
        0
    };
    let frame = u32_be(head, at)?;
    let (version, layer) = ((frame >> 19) & 3, (frame >> 17) & 3);
    let (bitrate, rate_index, mono) = (
        (frame >> 12) & 0xF,
        (frame >> 10) & 3,
        (frame >> 6) & 3 == 3,
    );
    // The frame sync, Layer III, and no reserved version or bit rate.
    if frame >> 21 != 0x7FF || layer != 1 || version == 1 || bitrate == 0xF {
        return None;
    }
    let base = *[44_100u64, 48_000, 32_000].get(usize::try_from(rate_index).ok()?)?;
    let mpeg1 = version == 3;
    // MPEG-2 halves the rates of MPEG-1, MPEG-2.5 (version 0) quarters them.
    let rate = base
        / if mpeg1 {
            1
        } else if version == 2 {
            2
        } else {
            4
        };
    let side = match (mpeg1, mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    let xing = at + 4 + side;
    if !tag(head, xing, b"Xing") && !tag(head, xing, b"Info") {
        return None;
    }
    // The flag that the count of frames follows.
    if u32_be(head, xing + 4)? & 1 == 0 {
        return None;
    }
    let frames = u64::from(u32_be(head, xing + 8)?);
    per_rate(frames * if mpeg1 { 1152 } else { 576 }, rate)
}

/// One MP4 box: its size (`1`: a 64-bit size follows, `0`: to the parent's end) and type.
fn mp4_box(given: Given<'_>, at: u64, parent_end: u64) -> Option<(u64, u64, u64)> {
    let size = given.be(at, 4)?;
    let kind = given.be(at.checked_add(4)?, 4)?;
    let (header, size) = match size {
        0 => (8, parent_end.checked_sub(at)?),
        1 => (16, given.be(at.checked_add(8)?, 8)?),
        _ => (8, size),
    };
    if size < header {
        return None;
    }
    Some((kind, at.checked_add(header)?, at.checked_add(size)?))
}

/// The movie header (`mvhd` in `moov`), wherever its box lies in the bytes given:
/// its time scale and its duration.
fn mp4(given: Given<'_>) -> Option<AssetMeasures> {
    if !tag(given.head, 4, b"ftyp") {
        return None;
    }
    let movie = find_child(given, mp4_box, (0, given.size), MOOV)?;
    let (body, end) = find_child(given, mp4_box, movie, MVHD)?;
    // Version and flags, the two times of making and changing, then scale and duration.
    let (at, wide) = match given.be(body, 1)? {
        0 => (body.checked_add(12)?, 4),
        1 => (body.checked_add(20)?, 8),
        _ => return None,
    };
    if at.checked_add(4 + wide)? > end {
        return None;
    }
    let duration = given.be(at.checked_add(4)?, wide)?;
    // All ones: the duration is not known.
    if duration == u64::MAX >> (64 - 8 * wide) {
        return None;
    }
    per_rate(duration, given.be(at, 4)?)
}

/// An EBML number at `at`, its length told by the first byte's leading zeros,
/// at most `max` bytes: the number with its length marker, the length, and the
/// mask of its value bits.
fn vint(given: Given<'_>, at: u64, max: u32) -> Option<(u64, u64, u64)> {
    let len = given.get(at, 1)?.first()?.leading_zeros() + 1;
    if len > max {
        return None;
    }
    let raw = given.be(at, u64::from(len))?;
    Some((raw, u64::from(len), u64::MAX >> (64 - 7 * len)))
}

/// One EBML element: its id, its size (all value bits set: to the parent's end), its body.
fn ebml_element(given: Given<'_>, at: u64, parent_end: u64) -> Option<(u64, u64, u64)> {
    let (id, id_len, _) = vint(given, at, 4)?;
    let size_at = at.checked_add(id_len)?;
    let (raw, size_len, mask) = vint(given, size_at, 8)?;
    let body = size_at.checked_add(size_len)?;
    let size = raw & mask;
    let end = if size == mask {
        parent_end
    } else {
        body.checked_add(size)?
    };
    Some((id, body, end))
}

/// The `Duration` of the segment's `Info`, in ticks of its `TimecodeScale`.
fn webm(given: Given<'_>) -> Option<AssetMeasures> {
    let (id, _, header_end) = ebml_element(given, 0, given.size)?;
    if id != EBML_HEADER {
        return None;
    }
    let segment = find_child(given, ebml_element, (header_end, given.size), SEGMENT)?;
    let info = find_child(given, ebml_element, segment, SEGMENT_INFO)?;
    let scale = match find_child(given, ebml_element, info, TIMECODE_SCALE) {
        Some((body, end)) => given.be(body, end.checked_sub(body)?)?,
        None => DEFAULT_TIMECODE_SCALE,
    };
    let (body, end) = find_child(given, ebml_element, info, DURATION)?;
    let ticks = match end.checked_sub(body)? {
        4 => f64::from(f32::from_bits(u32::try_from(given.be(body, 4)?).ok()?)),
        8 => f64::from_bits(given.be(body, 8)?),
        _ => return None,
    };
    let ms = ticks * f64::from(u32::try_from(scale).ok()?) / 1_000_000.0;
    // Not a number, below zero or too large: no length.
    if !(0.0..MAX_FLOAT_MS).contains(&ms) {
        return None;
    }
    length(ms.round() as u64)
}

#[cfg(test)]
mod tests {
    use super::{PNG_SIGNATURE, read_measures};
    use flow_contracts::AssetMeasures;

    const MIMES: [&str; 11] = [
        "image/png",
        "image/gif",
        "image/webp",
        "image/jpeg",
        "audio/wav",
        "audio/flac",
        "image/svg+xml",
        "audio/ogg",
        "audio/mpeg",
        "video/mp4",
        "video/webm",
    ];
    const OGG_STREAM: u32 = 0x0A55_E7AB;
    /// MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, stereo.
    const MPEG1_STEREO: [u8; 4] = [0xFF, 0xFB, 0x90, 0x00];
    /// MPEG-2 Layer III, 64 kbit/s, 22.05 kHz, mono.
    const MPEG2_MONO: [u8; 4] = [0xFF, 0xF3, 0x80, 0xC0];
    const WEBM_SEGMENT: [u8; 4] = [0x18, 0x53, 0x80, 0x67];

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

    /// One Ogg page holding one packet shorter than 255 bytes.
    fn ogg_page(serial: u32, flags: u8, granule: i64, packet: &[u8]) -> Vec<u8> {
        let segment = u8::try_from(packet.len()).unwrap_or(u8::MAX);
        [
            b"OggS".as_slice(),
            &[0, flags],
            &granule.to_le_bytes(),
            &serial.to_le_bytes(),
            &[0; 8],
            &[1, segment],
            packet,
        ]
        .concat()
    }

    /// A whole Vorbis file: the first page with its rate, then the last page.
    fn vorbis_ogg(rate: u32, granule: i64) -> Vec<u8> {
        let id = [
            &[1][..],
            b"vorbis",
            &[0; 4],
            &[2],
            &rate.to_le_bytes(),
            &[0; 12],
            &[0xB8, 1],
        ]
        .concat();
        [
            ogg_page(OGG_STREAM, 2, 0, &id),
            ogg_page(OGG_STREAM, 4, granule, b"audio"),
        ]
        .concat()
    }

    /// The first page of an Opus stream that drops its first 312 samples.
    fn opus_head() -> Vec<u8> {
        let id = [
            b"OpusHead".as_slice(),
            &[1, 2],
            &312u16.to_le_bytes(),
            &44_100u32.to_le_bytes(),
            &[0; 3],
        ]
        .concat();
        ogg_page(OGG_STREAM, 2, 0, &id)
    }

    /// The stream's last page, then the last page of another stream in the file.
    fn opus_tail(granule: i64) -> Vec<u8> {
        [
            ogg_page(OGG_STREAM, 4, granule, b"audio"),
            ogg_page(OGG_STREAM ^ 1, 4, 7, b"other"),
        ]
        .concat()
    }

    /// An ID3v2 tag of `tag` bytes after its header (none for 0), then a Layer III frame:
    /// its header, `side` bytes of side information and a `name` header counting `frames`.
    fn mp3_file(tag: u32, frame: [u8; 4], side: usize, name: &[u8; 4], frames: u32) -> Vec<u8> {
        let mut file = Vec::new();
        if tag > 0 {
            file.extend(b"ID3\x04\0\0");
            file.extend(
                [21, 14, 7, 0].map(|shift| u8::try_from((tag >> shift) & 0x7F).unwrap_or(0)),
            );
            file.resize(file.len() + usize::try_from(tag).unwrap_or(0), 0);
        }
        file.extend(frame);
        file.resize(file.len() + side, 0);
        file.extend(name);
        file.extend(1u32.to_be_bytes());
        file.extend(frames.to_be_bytes());
        file
    }

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(body.len() + 8).unwrap_or(u32::MAX);
        [&size.to_be_bytes()[..], kind, body].concat()
    }

    /// A `moov` holding a `udta`, then an `mvhd` of `version` 0 or 1.
    fn moov(version: u8, timescale: u32, duration: u64) -> Vec<u8> {
        let times = if version == 0 {
            let duration = u32::try_from(duration).unwrap_or(u32::MAX);
            [
                &[0; 8][..],
                &timescale.to_be_bytes(),
                &duration.to_be_bytes(),
            ]
            .concat()
        } else {
            [
                &[0; 16][..],
                &timescale.to_be_bytes(),
                &duration.to_be_bytes(),
            ]
            .concat()
        };
        let header = mp4_box(
            b"mvhd",
            &[&[version, 0, 0, 0][..], &times, &[0; 80]].concat(),
        );
        mp4_box(b"moov", &[mp4_box(b"udta", &[]), header].concat())
    }

    fn mp4_file(movie: &[u8]) -> Vec<u8> {
        [
            mp4_box(b"ftyp", b"isom\0\0\x02\0isommp41"),
            mp4_box(b"free", &[0; 16]),
            movie.to_vec(),
        ]
        .concat()
    }

    /// A QuickTime file whose `moov` follows a large `mdat` with a 64-bit size: the
    /// head ends inside the `mdat`, the tail is the `moov`. (head, tail, size).
    fn quicktime(mdat_size: u64) -> (Vec<u8>, Vec<u8>, u64) {
        let ftyp = mp4_box(b"ftyp", b"qt  \0\0\x02\0qt  ");
        let mdat = [&1u32.to_be_bytes()[..], b"mdat", &mdat_size.to_be_bytes()].concat();
        let tail = moov(1, 600, 54_000);
        let size = size_of(&ftyp) + mdat_size + size_of(&tail);
        ([ftyp, mdat, vec![0; 64]].concat(), tail, size)
    }

    /// An EBML element: its id, its size (one byte when short, else eight), its body.
    fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
        let size = match u8::try_from(body.len()) {
            Ok(len) if len < 0x7F => vec![0x80 | len],
            _ => [&[0x01][..], &size_of(body).to_be_bytes()[1..]].concat(),
        };
        [id, &size, body].concat()
    }

    /// A WebM file: its header, then a segment (of unknown size when `open`) holding a
    /// seek head, a void and the segment's `Info` with `info` in it.
    fn webm_file(open: bool, info: &[u8]) -> Vec<u8> {
        let header = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"webm"));
        let children = [
            element(&[0x11, 0x4D, 0x9B, 0x74], &[0; 200]),
            element(&[0xEC], &[0; 3]),
            element(&[0x15, 0x49, 0xA9, 0x66], info),
        ]
        .concat();
        let segment = if open {
            [
                &WEBM_SEGMENT[..],
                &[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
                &children,
            ]
            .concat()
        } else {
            element(&WEBM_SEGMENT, &children)
        };
        [header, segment].concat()
    }

    fn duration(body: &[u8]) -> Vec<u8> {
        element(&[0x44, 0x89], body)
    }

    fn timecode_scale(scale: u32) -> Vec<u8> {
        element(&[0x2A, 0xD7, 0xB1], &scale.to_be_bytes()[1..])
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

    /// (type, head, tail, size of the whole file, measure).
    type Readable = (&'static str, Vec<u8>, Vec<u8>, u64, Option<AssetMeasures>);

    fn readable() -> Vec<Readable> {
        let wav = wav_head(16_000, 24_000);
        let wav_size = size_of(&wav) + 24_000;
        let (qt_head, qt_tail, qt_size) = quicktime(1_000_000);
        let open_info = [duration(&2500f32.to_be_bytes()), timecode_scale(2_000_000)].concat();
        [
            ("image/png", png_file(640, 480), sized(640, 480)),
            ("image/gif", gif_file(320, 200), sized(320, 200)),
            ("image/webp", vp8(100 | 0x4000, 50), sized(100, 50)),
            ("image/webp", vp8l(4000, 3000), sized(4000, 3000)),
            ("image/webp", vp8x(5000, 4000), sized(5000, 4000)),
            ("image/jpeg", jpeg_file(1920, 1080), sized(1920, 1080)),
            ("audio/flac", flac_file(44_100, 441_000), lasting(10_000)),
            ("audio/ogg", vorbis_ogg(44_100, 441_000), lasting(10_000)),
            // 1000 frames of 1152 samples at 44.1 kHz; 2205 of 576 at 22.05 kHz.
            (
                "audio/mpeg",
                mp3_file(20, MPEG1_STEREO, 32, b"Xing", 1000),
                lasting(26_122),
            ),
            (
                "audio/mpeg",
                mp3_file(0, MPEG2_MONO, 9, b"Info", 2205),
                lasting(57_600),
            ),
            (
                "video/mp4",
                mp4_file(&moov(0, 1000, 12_345)),
                lasting(12_345),
            ),
            (
                "video/webm",
                webm_file(false, &duration(&12_345f64.to_be_bytes())),
                lasting(12_345),
            ),
            ("audio/webm", webm_file(true, &open_info), lasting(5000)),
        ]
        .into_iter()
        .map(|(mime, file, measure)| {
            let size = size_of(&file);
            (mime, file, Vec::new(), size, measure)
        })
        .chain([
            ("audio/x-wav", wav, Vec::new(), wav_size, lasting(1500)),
            // (240 312 - 312) samples at 48 kHz; 54 000 ticks of 1/600 s.
            (
                "audio/ogg",
                opus_head(),
                opus_tail(240_312),
                2_000_000,
                lasting(5000),
            ),
            (
                "video/quicktime",
                qt_head,
                qt_tail,
                qt_size,
                lasting(90_000),
            ),
        ])
        .collect()
    }

    #[test]
    fn reads_sides_of_pictures_and_lengths_of_sounds_and_videos() {
        for (mime, head, tail, size, expected) in readable() {
            assert_eq!(read_measures(mime, &head, &tail, size), expected, "{mime}");
        }
    }

    #[test]
    fn cut_short_zero_and_overflowing_numbers_give_no_measure() {
        for (mime, head, tail, size, _) in readable() {
            for cut in 0..head.len() {
                let part = &head[..cut];
                assert_eq!(
                    read_measures(mime, part, &[], size_of(part)),
                    None,
                    "{mime} {cut}"
                );
            }
            // A tail that no longer reaches back to the numbers.
            for cut in 1..=tail.len() {
                assert_eq!(
                    read_measures(mime, &head, &tail[cut..], size),
                    None,
                    "{mime} tail {cut}"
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
            // A frame with neither a Xing nor an Info header.
            ("audio/mpeg", mp3_file(0, MPEG1_STEREO, 32, &[0; 4], 1000)),
            // A movie whose duration is not known.
            ("video/mp4", mp4_file(&moov(0, 1000, u64::from(u32::MAX)))),
            // A recording that never wrote its duration, and one that is not a number.
            ("video/webm", webm_file(false, &timecode_scale(1_000_000))),
            (
                "video/webm",
                webm_file(false, &duration(&f64::NAN.to_be_bytes())),
            ),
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
        // A head or a tail longer than the file it came from.
        assert_eq!(read_measures("image/png", &png_file(1, 1), &[], 3), None);
        let (qt_head, qt_tail, _) = quicktime(1_000_000);
        assert_eq!(
            read_measures("video/quicktime", &qt_head, &qt_tail, 100),
            None
        );
    }

    #[test]
    fn numbers_outside_the_bytes_given_give_no_length() {
        let opus = opus_head();
        let tagged = mp3_file(300_000, MPEG1_STEREO, 32, b"Xing", 1000);
        let (qt_head, _, qt_size) = quicktime(1_000_000);
        let webm = webm_file(false, &duration(&12_345f64.to_be_bytes()));
        let cases: [(&str, &[u8], u64); 4] = [
            // The end of a larger file is not given, so neither is its last page.
            ("audio/ogg", &opus, 2_000_000),
            // The first frame lies past the head, behind a large tag.
            ("audio/mpeg", &tagged[..1024], size_of(&tagged)),
            // The movie header lies after the head, and no tail is given.
            ("video/quicktime", &qt_head, qt_size),
            // The duration's last byte is not given.
            ("video/webm", &webm[..webm.len() - 1], size_of(&webm)),
        ];
        for (mime, head, size) in cases {
            assert_eq!(read_measures(mime, head, &[], size), None, "{mime}");
        }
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
    fn wav_second_data_chunk_and_ogg_length_lies_do_not_read_short() {
        // WAV with two `data` chunks (1 s + 4 s at 8000 B/s) sums both -> 5000 ms, not 1000 ms.
        let fmt = [
            &[1, 0, 1, 0][..],
            &8000u32.to_le_bytes(),
            &8000u32.to_le_bytes(),
            &[1, 0, 8, 0],
        ]
        .concat();
        let two_data = riff(
            b"WAVE",
            &[
                chunk(b"fmt ", &fmt),
                chunk(b"data", &vec![0u8; 8000]),
                chunk(b"data", &vec![0u8; 32_000]),
            ]
            .concat(),
        );
        assert_eq!(
            read_measures("audio/wav", &two_data, &[], size_of(&two_data)),
            lasting(5000)
        );
        // Duplicate `fmt ` chunk is refused.
        let dup_fmt = riff(
            b"WAVE",
            &[
                chunk(b"fmt ", &fmt),
                chunk(b"fmt ", &fmt),
                chunk(b"data", &vec![0u8; 8000]),
            ]
            .concat(),
        );
        assert_eq!(
            read_measures("audio/wav", &dup_fmt, &[], size_of(&dup_fmt)),
            None
        );

        // Chained Ogg streams (1 s + 4 s) sum to 5000 ms instead of reading only the first stream.
        let vorbis_id = |rate: u32| {
            [
                &[1][..],
                b"vorbis",
                &[0; 4],
                &[2],
                &rate.to_le_bytes(),
                &[0; 12],
                &[0xB8, 1],
            ]
            .concat()
        };
        let chained = [
            ogg_page(1, 2, 0, &vorbis_id(44_100)),
            ogg_page(1, 4, 44_100, b"audio1"),
            ogg_page(2, 2, 0, &vorbis_id(44_100)),
            ogg_page(2, 4, 176_400, b"audio2"),
        ]
        .concat();
        assert_eq!(
            read_measures("audio/ogg", &chained, &[], size_of(&chained)),
            lasting(5000)
        );

        // Fake `OggS` page embedded inside a page payload with a small granule is ignored.
        let fake_inner = ogg_page(OGG_STREAM, 4, 4410, b"");
        let with_fake_inner = [
            ogg_page(OGG_STREAM, 2, 0, &vorbis_id(44_100)),
            ogg_page(OGG_STREAM, 4, 220_500, &fake_inner),
        ]
        .concat();
        assert_eq!(
            read_measures(
                "audio/ogg",
                &with_fake_inner,
                &[],
                size_of(&with_fake_inner)
            ),
            lasting(5000)
        );

        // Non-monotonic granule (5 s then 0.5 s) is refused instead of reading short.
        let decreasing = [
            ogg_page(OGG_STREAM, 2, 0, &vorbis_id(44_100)),
            ogg_page(OGG_STREAM, 0, 220_500, b"long"),
            ogg_page(OGG_STREAM, 4, 22_050, b"lie"),
        ]
        .concat();
        assert_eq!(
            read_measures("audio/ogg", &decreasing, &[], size_of(&decreasing)),
            None
        );

        // Trailing non-Ogg bytes after a valid stream are refused.
        let mut trailing = vorbis_ogg(44_100, 44_100);
        trailing.extend(b"junk");
        assert_eq!(
            read_measures("audio/ogg", &trailing, &[], size_of(&trailing)),
            None
        );
    }

    #[test]
    fn no_head_or_tail_makes_a_reader_panic() {
        let check = |head: &[u8], tail: &[u8], size: u64| {
            for mime in MIMES {
                if let Some(found) = read_measures(mime, head, tail, size) {
                    assert!(found.width_px != Some(0) && found.height_px != Some(0));
                    assert_ne!(found.duration_ms, Some(0));
                }
            }
        };
        let samples = readable();
        for (_, head, tail, size, _) in &samples {
            for cut in 0..=head.len() {
                check(&head[..cut], &head[..cut], size_of(head));
                check(&head[..cut], tail, *size);
            }
            for cut in 0..=tail.len() {
                check(head, &tail[cut..], *size);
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
            let (_, start, end, size, _) = &samples[round % samples.len()];
            let keep = usize::try_from(next() % 40).unwrap_or(0).min(start.len());
            let mut head = start[..keep].to_vec();
            let extra = next() % 600;
            head.extend((0..extra).map(|_| next().to_le_bytes()[0]));
            // Random bytes, then the sample's own end.
            let junk = next() % 200;
            let mut tail: Vec<u8> = (0..junk).map(|_| next().to_le_bytes()[0]).collect();
            tail.extend(end);
            check(
                &head,
                &tail,
                size_of(&head) + size_of(&tail) + next() % 100_000,
            );
            // The whole sample with one byte changed, in its head or in its tail.
            let (mut head, mut tail) = (start.clone(), end.clone());
            let target = if next() % 2 == 0 || tail.is_empty() {
                &mut head
            } else {
                &mut tail
            };
            let at = usize::try_from(next()).unwrap_or(0) % target.len();
            target[at] ^= next().to_le_bytes()[0] | 1;
            check(&head, &tail, *size);
        }
    }
}
