//! The assets, by their bytes.

use flow_contracts::{ThemeBadAssetCause, ThemePackAsset, ThemePackRefusal, ThemeSizeUnit};

use crate::asset_measures::read_measures;
use crate::asset_probe::probe_file_type;
use crate::theme_contract::ThemeContract;

use super::images::{Motion, avif_brands, avif_side, le32, motion};
use super::{AssetFacts, CheckedThemeAsset, R, ThemePackEntry, bytes_u32, kind_name, too_large};

/// The format a file is in, read from its first bytes, and its media type.
pub(super) fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if avif_brands(bytes).is_some() {
        return Some(("avif", "image/avif"));
    }
    match probe_file_type(bytes)?.mime {
        "image/png" => Some(("png", "image/png")),
        "image/jpeg" => Some(("jpeg", "image/jpeg")),
        "image/webp" => Some(("webp", "image/webp")),
        "font/woff2" => Some(("woff2", "font/woff2")),
        "audio/ogg" => Some(("ogg", "audio/ogg")),
        "audio/wav" => Some(("wav", "audio/wav")),
        _ => None,
    }
}

pub(super) fn extensions(format: &str) -> &'static [&'static str] {
    match format {
        "png" => &["png"],
        "jpeg" => &["jpg", "jpeg"],
        "webp" => &["webp"],
        "avif" => &["avif"],
        "woff2" => &["woff2"],
        "ogg" => &["ogg", "oga", "opus"],
        "wav" => &["wav"],
        _ => &[],
    }
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at.checked_add(2)?)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
}

/// Whether a WAV's length can be read from its header: its samples are of a fixed size (PCM,
/// float or G.711, plain or extensible), there is exactly one `fmt ` chunk, and the byte rate
/// it declares is the one its sample rate and frame size make. A length is the data size over
/// the byte rate, so a byte rate that lies would make a long sound read short.
fn wav_rates_agree(bytes: &[u8]) -> bool {
    let mut at = 12usize;
    let mut fmt_ok = false;
    while at < bytes.len() {
        let (Some(kind), Some(size)) = (
            bytes.get(at..at.saturating_add(4)),
            le32(bytes, at.saturating_add(4)),
        ) else {
            return false;
        };
        let Some(body) = at.checked_add(8) else {
            return false;
        };
        let Some(end) = body.checked_add(size as usize) else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        if kind == b"fmt " {
            if fmt_ok || size < 16 {
                return false;
            }
            let read = || {
                let format = le16(bytes, body)?;
                let channels = u64::from(le16(bytes, body.checked_add(2)?)?);
                let sample_rate = u64::from(le32(bytes, body.checked_add(4)?)?);
                let byte_rate = u64::from(le32(bytes, body.checked_add(8)?)?);
                let block_align = u64::from(le16(bytes, body.checked_add(12)?)?);
                let bits = u64::from(le16(bytes, body.checked_add(14)?)?);
                Some(
                    matches!(format, 1 | 3 | 6 | 7 | 0xFFFE)
                        && channels > 0
                        && bits > 0
                        && block_align == channels * bits.div_ceil(8)
                        && byte_rate == sample_rate * block_align,
                )
            };
            if !read().unwrap_or(false) {
                return false;
            }
            fmt_ok = true;
        }
        let Some(padded) = (size as usize).checked_add(size as usize % 2) else {
            return false;
        };
        let Some(next) = body.checked_add(padded) else {
            return false;
        };
        if next > bytes.len() {
            if size as usize % 2 == 1 && end == bytes.len() {
                break;
            }
            return false;
        }
        at = next;
    }
    fmt_ok
}

pub(super) fn bad_asset(asset: &str, cause: ThemeBadAssetCause) -> ThemePackRefusal {
    ThemePackRefusal::BadAsset {
        asset: asset.to_owned(),
        cause,
    }
}

/// Checks one listed asset by its bytes: there, a file, of a format its kind allows by its
/// first bytes and its name, still where its kind is still, and inside its caps.
pub(super) fn check_asset(
    c: &ThemeContract,
    asset: &ThemePackAsset,
    entry: Option<&ThemePackEntry<'_>>,
) -> R<(AssetFacts, CheckedThemeAsset)> {
    let id = asset.id.as_str();
    let entry = entry.ok_or_else(|| bad_asset(id, ThemeBadAssetCause::Missing))?;
    if entry.link {
        return Err(bad_asset(id, ThemeBadAssetCause::Link));
    }
    let wrong = || bad_asset(id, ThemeBadAssetCause::WrongFormat);
    let kind = c
        .assets
        .kinds
        .get(kind_name(asset.kind))
        .ok_or_else(wrong)?;
    let size = entry.bytes.len() as u64;
    if size > kind.max_bytes {
        return Err(too_large(
            id.to_owned(),
            size,
            kind.max_bytes,
            ThemeSizeUnit::Bytes,
        ));
    }
    let (format, media_type) = sniff(entry.bytes).ok_or_else(wrong)?;
    let extension = asset
        .file
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !kind.formats.iter().any(|f| f == format)
        || !extensions(format).contains(&extension.as_str())
    {
        return Err(wrong());
    }
    if kind.still {
        match motion(format, entry.bytes) {
            Motion::Still => {}
            Motion::Moving => return Err(bad_asset(id, ThemeBadAssetCause::Animated)),
            Motion::Unread => return Err(wrong()),
        }
    }
    if let Some(max) = kind.max_side_px {
        let side = if format == "avif" {
            avif_side(entry.bytes)
        } else {
            read_measures(media_type, entry.bytes, &[], size)
                .and_then(|m| Some(m.width_px?.max(m.height_px?)))
        }
        .ok_or_else(wrong)?;
        if u64::from(side) > max {
            return Err(too_large(
                id.to_owned(),
                side.into(),
                max,
                ThemeSizeUnit::Pixels,
            ));
        }
    }
    if let Some(max) = kind.max_seconds {
        if format == "wav" && !wav_rates_agree(entry.bytes) {
            return Err(wrong());
        }
        let ms = read_measures(media_type, entry.bytes, &[], size)
            .and_then(|m| m.duration_ms)
            .ok_or_else(wrong)?;
        let seconds = ms.div_ceil(1000);
        if seconds > max {
            return Err(too_large(
                id.to_owned(),
                seconds,
                max,
                ThemeSizeUnit::Seconds,
            ));
        }
    }
    Ok((
        AssetFacts {
            kind: asset.kind,
            format,
            axes: asset.axes.clone(),
        },
        CheckedThemeAsset {
            id: id.to_owned(),
            kind: asset.kind,
            file: asset.file.clone(),
            media_type,
            bytes: bytes_u32(size),
        },
    ))
}
