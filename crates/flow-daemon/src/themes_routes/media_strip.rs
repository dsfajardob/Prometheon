#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Bounded RFC 4648 base64 decoding and container-level picture metadata / trailing-byte
//! stripping (PNG, JPEG, WebP, AVIF) for installable theme packs (PACK-01).

use std::collections::BTreeSet;

/// Decodes standard RFC 4648 base64 (`+`, `/`, `=`) without whitespace, refusing malformed input,
/// non-canonical padding bits, or output exceeding `max_bytes`.
pub(super) fn decode_base64_bounded(raw: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let pad = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let expected = (bytes.len() / 4).checked_mul(3)?.checked_sub(pad)?;
    if expected > max_bytes {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(expected);
    let last_chunk = bytes.len() / 4 - 1;
    let (chunks, _) = bytes.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        if idx == last_chunk && pad == 2 {
            if chunk[2] != b'=' || chunk[3] != b'=' || (b & 0x0F) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
        } else if idx == last_chunk && pad == 1 {
            let c = val(chunk[2])?;
            if chunk[3] != b'=' || (c & 0x03) != 0 {
                return None;
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = val(chunk[2])?;
            let d = val(chunk[3])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Some(out)
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at.checked_add(2)?)
        .and_then(|s| s.try_into().ok())
        .map(u16::from_be_bytes)
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_be_bytes)
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
}

/// Strips metadata and trailing bytes from a verified picture before it is hashed, previewed or
/// installed. Returns `None` if the container is truncated or structurally invalid.
pub(super) fn strip_picture(media_type: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    match media_type {
        "image/png" => strip_png(bytes),
        "image/jpeg" => strip_jpeg(bytes),
        "image/webp" => strip_webp(bytes),
        "image/avif" => strip_avif(bytes),
        _ => None,
    }
}

/// Keeps only rendering PNG chunks (`IHDR`, `PLTE`, `IDAT`, `IEND`, transparency and color
/// space chunks), drops all text/EXIF/time/private metadata chunks, and cuts everything after
/// the `IEND` chunk.
fn strip_png(bytes: &[u8]) -> Option<Vec<u8>> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if !bytes.starts_with(&SIG) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&SIG);
    let mut at = 8usize;
    let mut seen_idat = false;
    while at < bytes.len() {
        let len = usize::try_from(be32(bytes, at)?).ok()?;
        let kind = bytes.get(at + 4..at + 8)?;
        let end = at.checked_add(12)?.checked_add(len)?;
        let chunk = bytes.get(at..end)?;
        if at == 8 && (kind != b"IHDR" || len != 13) {
            return None;
        }
        if kind == b"IDAT" {
            seen_idat = true;
        }
        if kind == b"IEND" {
            if len != 0 || !seen_idat {
                return None;
            }
            out.extend_from_slice(chunk);
            return Some(out);
        }
        if matches!(
            kind,
            b"IHDR"
                | b"PLTE"
                | b"IDAT"
                | b"tRNS"
                | b"gAMA"
                | b"cHRM"
                | b"sRGB"
                | b"iCCP"
                | b"sBIT"
                | b"cICP"
                | b"pHYs"
        ) {
            out.extend_from_slice(chunk);
        }
        at = end;
    }
    None
}

/// Strips EXIF/XMP (`APP1`), IPTC/Photoshop (`APP3..APP13`), `APP15`, comments (`COM`), JFIF
/// thumbnails and all trailing bytes after `EOI`, preserving frame/quantization/Huffman/ICC/Adobe
/// color transform data.
fn strip_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    let mut at = 2usize;
    let mut seen_sof = false;
    loop {
        if bytes.get(at).copied()? != 0xFF {
            return None;
        }
        while bytes.get(at).copied() == Some(0xFF) {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        if marker == 0xD9 {
            if !seen_sof {
                return None;
            }
            out.extend_from_slice(&[0xFF, 0xD9]);
            return Some(out);
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            out.extend_from_slice(&[0xFF, marker]);
            continue;
        }
        if marker == 0x00 || marker == 0xD8 {
            return None;
        }
        let seg_len = usize::from(be16(bytes, at)?);
        if seg_len < 2 {
            return None;
        }
        let seg_end = at.checked_add(seg_len)?;
        let seg_body = bytes.get(at..seg_end)?;
        at = seg_end;
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            seen_sof = true;
        }
        if marker == 0xDA {
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(seg_body);
            let scan_start = at;
            loop {
                let rel_ff = bytes.get(at..)?.iter().position(|&b| b == 0xFF)?;
                let ff = at + rel_ff;
                let next = *bytes.get(ff + 1)?;
                if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                    at = ff + 2;
                } else if next == 0xFF {
                    at = ff + 1;
                } else {
                    out.extend_from_slice(bytes.get(scan_start..ff)?);
                    at = ff;
                    break;
                }
            }
            continue;
        }
        let payload = seg_body.get(2..).unwrap_or_default();
        match marker {
            0xE0 => {
                // Keep minimal 14-byte JFIF header with any embedded thumbnail stripped.
                if payload.starts_with(b"JFIF\0") && payload.len() >= 14 {
                    out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
                    out.extend_from_slice(payload.get(..12)?);
                    out.extend_from_slice(&[0, 0]);
                }
            }
            0xE2 if payload.starts_with(b"ICC_PROFILE\0") => {
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_body);
            }
            0xEE if payload.starts_with(b"Adobe") && seg_len == 14 => {
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_body);
            }
            0xE1..=0xEF | 0xFE => {
                // Strip APP1 (EXIF/XMP), non-ICC APP2, IPTC/other APPs, and COM comments.
            }
            _ => {
                out.extend_from_slice(&[0xFF, marker]);
                out.extend_from_slice(seg_body);
            }
        }
    }
}

/// Strips `EXIF`, `XMP ` and unknown chunks from a WebP container, clears `EXIF`/`XMP` flags in
/// `VP8X`, and drops trailing bytes past the RIFF container.
fn strip_webp(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 12 || bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
        return None;
    }
    let riff_size = usize::try_from(le32(bytes, 4)?).ok()?;
    let riff_end = riff_size.checked_add(8)?.min(bytes.len());
    let mut chunks = Vec::with_capacity(riff_end.saturating_sub(12));
    let mut at = 12usize;
    let mut seen_image = false;
    while at < riff_end {
        let kind = bytes.get(at..at + 4)?;
        let size = usize::try_from(le32(bytes, at + 4)?).ok()?;
        let body_start = at.checked_add(8)?;
        let body_end = body_start.checked_add(size)?;
        if body_end > riff_end {
            return None;
        }
        let payload = bytes.get(body_start..body_end)?;
        at = body_end.checked_add(size % 2)?.min(riff_end);
        match kind {
            b"VP8X" => {
                if payload.len() != 10 {
                    return None;
                }
                let mut vp8x = [0u8; 10];
                vp8x.copy_from_slice(payload);
                // Clear EXIF (bit 3) and XMP (bit 2) flags.
                vp8x[0] &= !0x0C;
                chunks.extend_from_slice(b"VP8X");
                chunks.extend_from_slice(&10u32.to_le_bytes());
                chunks.extend_from_slice(&vp8x);
            }
            b"VP8 " | b"VP8L" => {
                seen_image = true;
                chunks.extend_from_slice(kind);
                chunks.extend_from_slice(&u32::try_from(payload.len()).ok()?.to_le_bytes());
                chunks.extend_from_slice(payload);
                if payload.len() % 2 == 1 {
                    chunks.push(0);
                }
            }
            b"ICCP" | b"ALPH" => {
                chunks.extend_from_slice(kind);
                chunks.extend_from_slice(&u32::try_from(payload.len()).ok()?.to_le_bytes());
                chunks.extend_from_slice(payload);
                if payload.len() % 2 == 1 {
                    chunks.push(0);
                }
            }
            _ => {
                // Drop EXIF, XMP and unknown metadata chunks.
            }
        }
    }
    if !seen_image {
        return None;
    }
    let total_riff = u32::try_from(chunks.len().checked_add(4)?).ok()?;
    let mut out = Vec::with_capacity(chunks.len() + 12);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&total_riff.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&chunks);
    Some(out)
}

#[derive(Clone, Copy)]
struct BoxSpan {
    kind: [u8; 4],
    start: usize,
    body_start: usize,
    end: usize,
}

fn scan_iso_boxes(data: &[u8], base: usize) -> Option<Vec<BoxSpan>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let raw_size = be32(data, at)?;
        let kind: [u8; 4] = data.get(at + 4..at + 8)?.try_into().ok()?;
        let (header, size) = match raw_size {
            0 => (8usize, data.len() - at),
            1 => {
                let wide = u64::from_be_bytes(data.get(at + 8..at + 16)?.try_into().ok()?);
                (16usize, usize::try_from(wide).ok()?)
            }
            n => (8usize, usize::try_from(n).ok()?),
        };
        if size < header {
            return None;
        }
        let end = at.checked_add(size)?;
        if end > data.len() {
            return None;
        }
        out.push(BoxSpan {
            kind,
            start: base + at,
            body_start: base + at + header,
            end: base + end,
        });
        at = end;
    }
    Some(out)
}

fn read_be_sized(data: &[u8], at: &mut usize, size: u8) -> Option<u64> {
    let n = usize::from(size);
    let slice = data.get(*at..at.checked_add(n)?)?;
    *at += n;
    let mut acc = 0u64;
    for &b in slice {
        acc = (acc << 8) | u64::from(b);
    }
    Some(acc)
}

/// Strips AVIF metadata while keeping ISO BMFF `iloc` file offsets intact: drops trailing
/// `udta`/`free`/`skip` boxes, blanks any earlier `udta` box as `free`, wipes `Exif`/`mime`
/// item payloads in `mdat`/`idat` (never overlapping image extents) and hides/blanks their `infe`
/// metadata entries.
fn strip_avif(bytes: &[u8]) -> Option<Vec<u8>> {
    let top = scan_iso_boxes(bytes, 0)?;
    if top.first().map(|b| &b.kind) != Some(b"ftyp") {
        return None;
    }
    // Truncate trailing metadata/padding boxes after the last essential box.
    let mut keep_end = bytes.len();
    for b in top.iter().rev() {
        if matches!(&b.kind, b"udta" | b"free" | b"skip") {
            keep_end = b.start;
        } else {
            break;
        }
    }
    let mut out = bytes.get(..keep_end)?.to_vec();
    // Blank any non-trailing `udta` box in place as `free` so `iloc` offsets never shift.
    for b in &top {
        if b.end <= keep_end && &b.kind == b"udta" {
            if let Some(tag) = out.get_mut(b.start + 4..b.start + 8) {
                tag.copy_from_slice(b"free");
            }
            if let Some(body) = out.get_mut(b.body_start..b.end) {
                body.fill(0);
            }
        }
    }
    let Some(meta) = top.iter().find(|b| b.end <= keep_end && &b.kind == b"meta") else {
        return Some(out);
    };
    let meta_children_start = meta.body_start.checked_add(4)?;
    let children = scan_iso_boxes(out.get(meta_children_start..meta.end)?, meta_children_start)?;
    let mut meta_item_ids: BTreeSet<u32> = BTreeSet::new();
    let mut infe_to_scrub: Vec<(usize, usize, usize)> = Vec::new();
    if let Some(iinf) = children.iter().find(|b| &b.kind == b"iinf") {
        let ver = *out.get(iinf.body_start)?;
        let list_start = iinf.body_start.checked_add(if ver == 0 { 6 } else { 8 })?;
        if let Some(infes) = out
            .get(list_start..iinf.end)
            .and_then(|s| scan_iso_boxes(s, list_start))
        {
            for infe in infes {
                if &infe.kind != b"infe" {
                    continue;
                }
                let iv = *out.get(infe.body_start)?;
                let (id, type_at) = if iv == 2 {
                    (
                        u32::from(be16(&out, infe.body_start + 4)?),
                        infe.body_start + 8,
                    )
                } else if iv >= 3 {
                    (be32(&out, infe.body_start + 4)?, infe.body_start + 10)
                } else {
                    continue;
                };
                let item_type = out.get(type_at..type_at + 4)?;
                if item_type == b"Exif" || item_type == b"mime" {
                    meta_item_ids.insert(id);
                    infe_to_scrub.push((infe.body_start, type_at, infe.end));
                }
            }
        }
    }
    if meta_item_ids.is_empty() {
        return Some(out);
    }
    // Parse `iloc` to find byte ranges of metadata vs non-metadata items.
    let idat_body = children
        .iter()
        .find(|b| &b.kind == b"idat")
        .map(|b| (b.body_start, b.end));
    let mdat_ranges: Vec<(usize, usize)> = top
        .iter()
        .filter(|b| b.end <= keep_end && &b.kind == b"mdat")
        .map(|b| (b.body_start, b.end))
        .collect();
    let mut keep_ranges: Vec<(usize, usize)> = Vec::new();
    let mut scrub_ranges: Vec<(usize, usize)> = Vec::new();
    if let Some(iloc) = children.iter().find(|b| &b.kind == b"iloc")
        && let Some(body) = out.get(iloc.body_start..iloc.end)
        && body.len() >= 8
    {
        let ver = body[0];
        let offset_size = body[4] >> 4;
        let length_size = body[4] & 0x0F;
        let base_offset_size = body[5] >> 4;
        let index_size = if ver == 1 || ver == 2 {
            body[5] & 0x0F
        } else {
            0
        };
        let mut cursor = 6usize;
        let count_bytes = if ver < 2 { 2 } else { 4 };
        if let Some(item_count) = read_be_sized(body, &mut cursor, count_bytes) {
            for _ in 0..item_count.min(4096) {
                let Some(item_id) = read_be_sized(body, &mut cursor, if ver < 2 { 2 } else { 4 })
                else {
                    break;
                };
                let item_id = u32::try_from(item_id).unwrap_or(u32::MAX);
                let cm = if ver == 1 || ver == 2 {
                    let Some(v) = read_be_sized(body, &mut cursor, 2) else {
                        break;
                    };
                    (v & 0x0F) as u8
                } else {
                    0
                };
                let Some(data_ref) = read_be_sized(body, &mut cursor, 2) else {
                    break;
                };
                let Some(base_offset) = read_be_sized(body, &mut cursor, base_offset_size) else {
                    break;
                };
                let Some(ext_count) = read_be_sized(body, &mut cursor, 2) else {
                    break;
                };
                for _ in 0..ext_count.min(1024) {
                    if index_size > 0 && read_be_sized(body, &mut cursor, index_size).is_none() {
                        break;
                    }
                    let (Some(ext_off), Some(ext_len)) = (
                        read_be_sized(body, &mut cursor, offset_size),
                        read_be_sized(body, &mut cursor, length_size),
                    ) else {
                        break;
                    };
                    if data_ref != 0 || ext_len == 0 {
                        continue;
                    }
                    let span = match cm {
                        0 => base_offset.checked_add(ext_off).and_then(|s| {
                            Some((
                                usize::try_from(s).ok()?,
                                usize::try_from(s.checked_add(ext_len)?).ok()?,
                            ))
                        }),
                        1 => idat_body.and_then(|(idat_start, _)| {
                            let s = u64::try_from(idat_start)
                                .ok()?
                                .checked_add(base_offset)?
                                .checked_add(ext_off)?;
                            Some((
                                usize::try_from(s).ok()?,
                                usize::try_from(s.checked_add(ext_len)?).ok()?,
                            ))
                        }),
                        _ => None,
                    };
                    if let Some(span) = span {
                        if meta_item_ids.contains(&item_id) {
                            scrub_ranges.push(span);
                        } else {
                            keep_ranges.push(span);
                        }
                    }
                }
            }
        }
    }
    for (s, e) in scrub_ranges {
        let in_payload = mdat_ranges.iter().any(|&(ms, me)| s >= ms && e <= me)
            || idat_body.is_some_and(|(is, ie)| s >= is && e <= ie);
        let overlaps_image = keep_ranges.iter().any(|&(ks, ke)| s < ke && ks < e);
        if in_payload
            && !overlaps_image
            && let Some(slice) = out.get_mut(s..e)
        {
            slice.fill(0);
        }
    }
    for (body_start, type_at, end) in infe_to_scrub {
        // Mark item hidden (`flags |= 1`), rewrite type to `free`, and wipe name/mime text.
        if let Some(flags_lo) = out.get_mut(body_start + 3) {
            *flags_lo |= 0x01;
        }
        if let Some(tag) = out.get_mut(type_at..type_at + 4) {
            tag.copy_from_slice(b"free");
        }
        if let Some(tail) = out.get_mut(type_at + 4..end) {
            tail.fill(0);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len())
            .unwrap_or(0)
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
        out
    }

    #[test]
    fn strip_png_drops_metadata_chunks_and_trailing_bytes_after_iend() {
        let sig = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let ihdr = png_chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        let srgb = png_chunk(b"sRGB", &[0]);
        let text = png_chunk(b"tEXt", b"Comment\0secret-note");
        let exif = png_chunk(b"eXIf", b"Exif\0\0GPS");
        let time = png_chunk(b"tIME", &[7, 234, 1, 1, 0, 0, 0]);
        let idat = png_chunk(b"IDAT", &[1, 2, 3]);
        let iend = png_chunk(b"IEND", &[]);
        let mut raw = Vec::new();
        raw.extend_from_slice(&sig);
        raw.extend_from_slice(&ihdr);
        raw.extend_from_slice(&srgb);
        raw.extend_from_slice(&text);
        raw.extend_from_slice(&exif);
        raw.extend_from_slice(&time);
        raw.extend_from_slice(&idat);
        raw.extend_from_slice(&iend);
        raw.extend_from_slice(b"TRAILING_PAYLOAD_AFTER_IEND");

        let stripped = strip_picture("image/png", &raw);
        let mut expected = Vec::new();
        expected.extend_from_slice(&sig);
        expected.extend_from_slice(&ihdr);
        expected.extend_from_slice(&srgb);
        expected.extend_from_slice(&idat);
        expected.extend_from_slice(&iend);
        assert_eq!(stripped, Some(expected));
        // Truncated PNG without IEND is refused.
        assert_eq!(
            strip_picture("image/png", &raw[..sig.len() + ihdr.len()]),
            None
        );
    }

    #[test]
    fn strip_jpeg_drops_exif_com_and_trailing_bytes_after_eoi() {
        let mut raw = vec![0xFF, 0xD8];
        // JFIF APP0 with 1x1 RGB thumbnail (3 extra bytes)
        raw.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x13]);
        raw.extend_from_slice(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x01\x01");
        raw.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        // EXIF APP1
        raw.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x0A]);
        raw.extend_from_slice(b"Exif\0\0XX");
        // COM comment
        raw.extend_from_slice(&[0xFF, 0xFE, 0x00, 0x07]);
        raw.extend_from_slice(b"hello");
        // Minimal SOF0 (1x1)
        raw.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01, 0x00, 0x01, 0x01, 0x01, 0x11, 0x00,
        ]);
        // SOS + entropy bytes (including byte-stuffed 0xFF 0x00) + EOI + trailing garbage
        raw.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        raw.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD9]);
        raw.extend_from_slice(b"TRAILING_AFTER_EOI");

        let stripped = strip_picture("image/jpeg", &raw).unwrap_or_default();
        assert!(stripped.starts_with(&[0xFF, 0xD8]));
        assert!(stripped.ends_with(&[0xFF, 0xD9]));
        assert!(!stripped.windows(4).any(|w| w == b"Exif"));
        assert!(!stripped.windows(5).any(|w| w == b"hello"));
        assert!(!stripped.windows(8).any(|w| w == b"TRAILING"));
        assert!(!stripped.windows(3).any(|w| w == [0xAA, 0xBB, 0xCC]));
    }

    #[test]
    fn strip_webp_drops_exif_xmp_and_trailing_bytes_and_clears_vp8x_flags() {
        let mut body = Vec::new();
        // VP8X with EXIF (0x08) + XMP (0x04) + ALPH (0x10) flags
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0x1C, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // VP8L minimal 1x1
        body.extend_from_slice(b"VP8L");
        body.extend_from_slice(&5u32.to_le_bytes());
        body.extend_from_slice(&[0x2F, 0, 0, 0, 0, 0]);
        // EXIF chunk
        body.extend_from_slice(b"EXIF");
        body.extend_from_slice(&4u32.to_le_bytes());
        body.extend_from_slice(b"GPS!");
        // XMP chunk
        body.extend_from_slice(b"XMP ");
        body.extend_from_slice(&4u32.to_le_bytes());
        body.extend_from_slice(b"xml!");

        let mut raw = b"RIFF".to_vec();
        raw.extend_from_slice(&u32::try_from(body.len() + 4).unwrap_or(0).to_le_bytes());
        raw.extend_from_slice(b"WEBP");
        raw.extend_from_slice(&body);
        raw.extend_from_slice(b"TRAILING");

        let stripped = strip_picture("image/webp", &raw).unwrap_or_default();
        assert!(
            !stripped
                .windows(4)
                .any(|w| w == b"EXIF" || w == b"XMP " || w == b"GPS!")
        );
        assert!(!stripped.windows(8).any(|w| w == b"TRAILING"));
        // ALPH (0x10) kept, EXIF/XMP (0x0C) cleared
        assert_eq!(stripped.get(20).copied(), Some(0x10));
        assert_eq!(le32(&stripped, 4), u32::try_from(stripped.len() - 8).ok());
    }

    fn iso_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap_or(0)
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn strip_avif_wipes_exif_and_drops_trailing_udta() {
        let mut ftyp = b"avif".to_vec();
        ftyp.extend_from_slice(&[0, 0, 0, 0]);
        ftyp.extend_from_slice(b"mif1avif");
        let ftyp_box = iso_box(b"ftyp", &ftyp);

        // infe v2 item 1 = av01, item 2 = Exif
        let mut infe1 = vec![2, 0, 0, 0, 0, 1, 0, 0];
        infe1.extend_from_slice(b"av01\0");
        let mut infe2 = vec![2, 0, 0, 0, 0, 2, 0, 0];
        infe2.extend_from_slice(b"ExifSecretName\0");
        let mut iinf = vec![0, 0, 0, 0, 0, 2];
        iinf.extend_from_slice(&iso_box(b"infe", &infe1));
        iinf.extend_from_slice(&iso_box(b"infe", &infe2));
        let iinf_box = iso_box(b"iinf", &iinf);

        // Build iloc pointing into mdat: compute mdat start after ftyp + meta.
        let build_meta = |mdat_body_start: u32| {
            let mut iloc = vec![0, 0, 0, 0, 0x44, 0x00, 0, 2];
            // item 1: offset = mdat_body_start, len = 4
            iloc.extend_from_slice(&[0, 1, 0, 0, 0, 1]);
            iloc.extend_from_slice(&mdat_body_start.to_be_bytes());
            iloc.extend_from_slice(&4u32.to_be_bytes());
            // item 2 (Exif): offset = mdat_body_start + 4, len = 8
            iloc.extend_from_slice(&[0, 2, 0, 0, 0, 1]);
            iloc.extend_from_slice(&(mdat_body_start + 4).to_be_bytes());
            iloc.extend_from_slice(&8u32.to_be_bytes());
            let mut meta_body = vec![0, 0, 0, 0];
            meta_body.extend_from_slice(&iinf_box);
            meta_body.extend_from_slice(&iso_box(b"iloc", &iloc));
            iso_box(b"meta", &meta_body)
        };
        let probe_meta = build_meta(0);
        let mdat_body_start = u32::try_from(ftyp_box.len() + probe_meta.len() + 8).unwrap_or(0);
        let meta_box = build_meta(mdat_body_start);
        let mdat_box = iso_box(b"mdat", b"IMG1EXIFDATA");
        let udta_box = iso_box(b"udta", b"SECRET_UDTA");

        let mut raw = Vec::new();
        raw.extend_from_slice(&ftyp_box);
        raw.extend_from_slice(&meta_box);
        raw.extend_from_slice(&mdat_box);
        raw.extend_from_slice(&udta_box);

        let stripped = strip_picture("image/avif", &raw).unwrap_or_default();
        assert!(stripped.windows(4).any(|w| w == b"IMG1"));
        assert!(!stripped.windows(8).any(|w| w == b"EXIFDATA"));
        assert!(!stripped.windows(10).any(|w| w == b"SecretName"));
        assert!(!stripped.windows(11).any(|w| w == b"SECRET_UDTA"));
    }

    #[test]
    fn base64_decoder_accepts_valid_and_refuses_bad_or_oversized() {
        assert_eq!(decode_base64_bounded("TWFu", 10), Some(b"Man".to_vec()));
        assert_eq!(decode_base64_bounded("TWE=", 10), Some(b"Ma".to_vec()));
        assert_eq!(decode_base64_bounded("TQ==", 10), Some(b"M".to_vec()));
        assert_eq!(decode_base64_bounded("", 10), Some(Vec::new()));
        assert_eq!(decode_base64_bounded("TWFu", 2), None);
        assert_eq!(decode_base64_bounded("not!b64!", 10), None);
        assert_eq!(decode_base64_bounded("TR==", 10), None);
    }
}
