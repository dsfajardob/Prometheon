//! Pure-Rust PNG-in-ICO encoder for Windows desktop and Start Menu shortcut icons.
//!
//! Windows Vista and later natively support ICO files whose entry payload is raw PNG bytes
//! preceded by a 22-byte header (6-byte `ICONDIR` + 16-byte `ICONDIRENTRY`).

/// Maximum PNG input size accepted for ICO wrapping (4 MiB, matching the theme image cap).
pub(crate) const MAX_ICON_PNG_BYTES: usize = super::MAX_ICON_PNG_BYTES;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const ICO_HEADER_BYTES: usize = 22;

/// Wraps verified PNG bytes into a single-image Windows ICO container.
///
/// # Errors
/// Returns an error message when `png_bytes` is empty, larger than [`MAX_ICON_PNG_BYTES`],
/// lacks a valid PNG signature or leading `IHDR` chunk, or declares a zero width or height.
pub(crate) fn build_png_ico(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if png_bytes.len() > MAX_ICON_PNG_BYTES {
        return Err(format!(
            "icon PNG is {} bytes, exceeding the {MAX_ICON_PNG_BYTES}-byte limit",
            png_bytes.len()
        ));
    }
    if png_bytes.len() < 24 || &png_bytes[..8] != PNG_SIGNATURE {
        return Err("icon payload is not a valid PNG file".to_owned());
    }
    if &png_bytes[12..16] != b"IHDR" {
        return Err("icon PNG is missing a leading IHDR chunk".to_owned());
    }

    let width = u32::from_be_bytes([png_bytes[16], png_bytes[17], png_bytes[18], png_bytes[19]]);
    let height = u32::from_be_bytes([png_bytes[20], png_bytes[21], png_bytes[22], png_bytes[23]]);
    if width == 0 || height == 0 {
        return Err("icon PNG has zero width or height".to_owned());
    }

    let payload_len = u32::try_from(png_bytes.len())
        .map_err(|_| "icon PNG exceeds 32-bit ICO size".to_owned())?;
    // ICO encodes 256 (and larger PNG images) as 0 in the 1-byte dimension field.
    let ico_width = if width >= 256 {
        0_u8
    } else {
        u8::try_from(width).unwrap_or(0)
    };
    let ico_height = if height >= 256 {
        0_u8
    } else {
        u8::try_from(height).unwrap_or(0)
    };

    let mut out = Vec::with_capacity(ICO_HEADER_BYTES + png_bytes.len());
    // ICONDIR (6 bytes): reserved=0, type=1 (icon), count=1.
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    // ICONDIRENTRY (16 bytes).
    out.push(ico_width);
    out.push(ico_height);
    out.push(0); // color count (0 = true color / PNG)
    out.push(0); // reserved
    out.extend_from_slice(&1_u16.to_le_bytes()); // color planes
    out.extend_from_slice(&32_u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&payload_len.to_le_bytes()); // bytes in resource
    out.extend_from_slice(&u32::try_from(ICO_HEADER_BYTES).unwrap_or(22).to_le_bytes()); // image offset
    out.extend_from_slice(png_bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_png(width: u32, height: u32) -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(PNG_SIGNATURE);
        png.extend_from_slice(&13_u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth, RGBA, compression, filter, interlace
        png.extend_from_slice(&[0, 0, 0, 0]); // dummy CRC
        png
    }

    #[test]
    fn wraps_png_bytes_with_valid_22_byte_ico_header() -> Result<(), Box<dyn std::error::Error>> {
        let png_64 = fake_png(64, 48);
        let ico = build_png_ico(&png_64)?;
        assert_eq!(ico.len(), ICO_HEADER_BYTES + png_64.len());
        // ICONDIR: reserved=0, type=1, count=1
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 1, 0]);
        // ICONDIRENTRY: width=64, height=48, colors=0, reserved=0, planes=1, bpp=32
        assert_eq!(&ico[6..14], &[64, 48, 0, 0, 1, 0, 32, 0]);
        let res_len = u32::from_le_bytes([ico[14], ico[15], ico[16], ico[17]]);
        let offset = u32::from_le_bytes([ico[18], ico[19], ico[20], ico[21]]);
        assert_eq!(res_len as usize, png_64.len());
        assert_eq!(offset, 22);
        assert_eq!(&ico[22..], png_64.as_slice());

        // 256px and 512px dimensions encode as 0 per ICO specification.
        let png_512 = fake_png(512, 256);
        let ico_512 = build_png_ico(&png_512)?;
        assert_eq!(ico_512[6], 0);
        assert_eq!(ico_512[7], 0);
        assert_eq!(&ico_512[22..], png_512.as_slice());
        Ok(())
    }

    #[test]
    fn rejects_non_png_or_malformed_inputs() {
        assert!(build_png_ico(b"").is_err());
        assert!(build_png_ico(b"not a png payload at all!!").is_err());
        assert!(build_png_ico(&fake_png(0, 64)).is_err());
        assert!(build_png_ico(&fake_png(64, 0)).is_err());

        let mut wrong_chunk = fake_png(64, 64);
        wrong_chunk[12..16].copy_from_slice(b"IDAT");
        assert!(build_png_ico(&wrong_chunk).is_err());

        let oversized = vec![0_u8; MAX_ICON_PNG_BYTES + 1];
        assert!(build_png_ico(&oversized).is_err());
    }
}
