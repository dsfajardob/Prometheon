//! What the bytes of a picture say: the boxes of an AVIF file, and whether it is still.
//!
//! A picture is still only when its bytes prove it: a walk that gives up, or a file whose
//! parts do not add up, answers "not still", never "still".

pub(super) fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_be_bytes)
}

pub(super) fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
}

/// One box of an ISO base media file: its kind and its body.
type IsoBox<'d> = (&'d [u8], &'d [u8]);

/// The first box of an ISO base media file and the bytes after it.
fn next_box(data: &[u8]) -> Option<(IsoBox<'_>, &[u8])> {
    let (header, size) = match be32(data, 0)? {
        0 => (8, data.len() as u64),
        1 => (16, u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)),
        n => (8, u64::from(n)),
    };
    let size = usize::try_from(size).ok()?;
    let kind = data.get(4..8)?;
    let body = data.get(header..size)?;
    Some(((kind, body), data.get(size..)?))
}

/// The boxes of an ISO base media file, at most 64, as far as they read.
pub(super) fn boxes(mut data: &[u8]) -> Vec<IsoBox<'_>> {
    let mut found = Vec::new();
    while found.len() < 64
        && let Some((one, rest)) = next_box(data)
    {
        found.push(one);
        data = rest;
    }
    found
}

/// Every box at the top of a file, or `None` when they do not cover it exactly. Each box is
/// at least 8 bytes, so the walk ends.
fn all_boxes(mut data: &[u8]) -> Option<Vec<IsoBox<'_>>> {
    let mut found = Vec::new();
    while !data.is_empty() {
        let (one, rest) = next_box(data)?;
        found.push(one);
        data = rest;
    }
    Some(found)
}

/// The brands of an AVIF file, when its first box says it is one.
pub(super) fn avif_brands(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    // An ICO (`00 00 01 00`) or CUR (`00 00 02 00`) signature also reads as a 256- or 512-byte
    // ISO box size; browsers sniff ICO first, so refuse it as AVIF.
    if bytes.starts_with(&[0, 0, 1, 0]) || bytes.starts_with(&[0, 0, 2, 0]) {
        return None;
    }
    let first = boxes(bytes.get(..bytes.len().min(4096))?)
        .into_iter()
        .next()?;
    if first.0 != b"ftyp" {
        return None;
    }
    let body = first.1;
    if body.len() < 8 || body.len() % 4 != 0 {
        return None;
    }
    let mut brands: Vec<&[u8]> = vec![body.get(0..4)?];
    let (compatible, _) = body.get(8..).unwrap_or_default().as_chunks::<4>();
    brands.extend(compatible.iter().map(<[u8; 4]>::as_slice));
    brands
        .iter()
        .any(|b| *b == b"avif" || *b == b"avis")
        .then_some(brands)
}

/// The longer side of an AVIF picture: the largest `ispe` of `meta/iprp/ipco`.
pub(super) fn avif_side(bytes: &[u8]) -> Option<u32> {
    let child = |body: &[u8], kind: &[u8]| {
        boxes(body)
            .into_iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, b)| b.to_vec())
    };
    let meta = child(bytes, b"meta")?;
    let iprp = child(meta.get(4..)?, b"iprp")?;
    let ipco = child(&iprp, b"ipco")?;
    boxes(&ipco)
        .into_iter()
        .filter(|(kind, _)| *kind == b"ispe")
        .filter_map(|(_, body)| Some(be32(body, 4)?.max(be32(body, 8)?)))
        .max()
        .filter(|side| *side > 0)
}

/// What the bytes of a picture prove about whether it moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Motion {
    /// Still, proven.
    Still,
    /// It moves, or holds what makes a reader play it.
    Moving,
    /// Its parts do not read through: nothing is proven, so it is refused all the same.
    Unread,
}

/// A PNG is still when its chunks reach the first image data with no animation control
/// before it (an `acTL` after the image data is read by no decoder). A walk that runs out of
/// bytes, or ends before any image data, proves nothing.
fn png_motion(bytes: &[u8]) -> Motion {
    let mut at = 8usize;
    loop {
        let (Some(length), Some(kind)) = (
            be32(bytes, at),
            bytes.get(at.saturating_add(4)..at.saturating_add(8)),
        ) else {
            return Motion::Unread;
        };
        match kind {
            b"IDAT" => return Motion::Still,
            b"acTL" => return Motion::Moving,
            b"IEND" => return Motion::Unread,
            _ => {}
        }
        // Each chunk is at least 12 bytes, so the walk ends.
        let Some(next) = at
            .checked_add(12)
            .and_then(|n| n.checked_add(length as usize))
            .filter(|n| *n <= bytes.len())
        else {
            return Motion::Unread;
        };
        at = next;
    }
}

/// A WebP is still when no flag or chunk says it moves, it holds image data, and its chunks
/// cover its RIFF body (the pad byte of the last one may be left out). Bytes after the RIFF
/// body are read by no decoder.
fn webp_motion(bytes: &[u8]) -> Motion {
    if bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_none_or(|f| f & 0x02 != 0) {
        return Motion::Moving;
    }
    let Some(riff_end) = le32(bytes, 4).and_then(|size| (size as usize).checked_add(8)) else {
        return Motion::Unread;
    };
    let last = riff_end.min(bytes.len());
    let mut at = 12usize;
    let mut image = false;
    while at < last {
        let (Some(kind), Some(size)) = (
            bytes.get(at..at.saturating_add(4)),
            le32(bytes, at.saturating_add(4)),
        ) else {
            return Motion::Unread;
        };
        match kind {
            b"ANIM" | b"ANMF" => return Motion::Moving,
            b"VP8 " | b"VP8L" => image = true,
            _ => {}
        }
        // Each chunk is at least 8 bytes, so the walk ends.
        let Some(end) = at
            .checked_add(8)
            .and_then(|n| n.checked_add(size as usize))
            .filter(|end| *end <= last)
        else {
            return Motion::Unread;
        };
        at = end.saturating_add(size as usize % 2).min(last);
    }
    if image { Motion::Still } else { Motion::Unread }
}

/// An AVIF is still when it has neither the brand of an image sequence nor a movie box (a
/// reader plays the tracks of a `moov` when the major brand is not `avif`), and its boxes
/// cover the file.
fn avif_motion(bytes: &[u8]) -> Motion {
    if avif_brands(bytes).is_none_or(|brands| brands.iter().any(|b| *b == b"avis")) {
        return Motion::Moving;
    }
    match all_boxes(bytes) {
        None => Motion::Unread,
        Some(boxes) if boxes.iter().any(|(kind, _)| *kind == b"moov") => Motion::Moving,
        Some(_) => Motion::Still,
    }
}

/// What the bytes of a picture prove about whether it moves. A format this module does not
/// walk (JPEG, which has no animation) is still.
pub(super) fn motion(format: &str, bytes: &[u8]) -> Motion {
    match format {
        "png" => png_motion(bytes),
        "webp" => webp_motion(bytes),
        "avif" => avif_motion(bytes),
        _ => Motion::Still,
    }
}
