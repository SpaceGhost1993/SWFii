use crate::bitmap::{Bitmap, BitmapFormat};
use crate::error::Error;
use png::DecodingError;
use std::borrow::Cow;
use std::io::{Cursor, Read};
use swf::Color;

/// The format of image data in a DefineBitsJpeg2/3 tag.
/// Generally this will be JPEG, but according to SWF19, these tags can also contain PNG and GIF data.
/// SWF19 pp.138-139
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum JpegTagFormat {
    Jpeg,
    JpegXr,
    Png,
    Gif,
    Unknown,
}

/// Determines the format of the image data in `data` from a DefineBitsJPEG2/3 tag.
pub fn determine_jpeg_tag_format(data: &[u8]) -> JpegTagFormat {
    match data {
        [0xff, 0xd8, ..] => JpegTagFormat::Jpeg,
        [0xff, 0xd9, 0xff, 0xd8, ..] => JpegTagFormat::Jpeg, // erroneous header in SWF
        [0x49, 0x49, 0xbc, 0x01, ..] => JpegTagFormat::JpegXr, // TODO: JPEG-XR was only supported in FP 10+
        [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, ..] => JpegTagFormat::Png,
        [0x47, 0x49, 0x46, 0x38, 0x37, 0x61, ..] => JpegTagFormat::Gif, // GIF87a
        [0x47, 0x49, 0x46, 0x38, 0x39, 0x61, ..] => JpegTagFormat::Gif, // GIF89a
        _ => JpegTagFormat::Unknown,
    }
}

/// Decodes bitmap data from a DefineBitsJPEG2/3 tag.
/// The data is returned with pre-multiplied alpha.
pub fn decode_define_bits_jpeg(
    data: &[u8],
    alpha_data: Option<&[u8]>,
) -> Result<Bitmap<'static>, Error> {
    let format = determine_jpeg_tag_format(data);
    if format != JpegTagFormat::Jpeg && alpha_data.is_some() {
        // Only DefineBitsJPEG3 with true JPEG data should have separate alpha data.
        tracing::warn!("DefineBitsJPEG contains non-JPEG data with alpha; probably incorrect")
    }
    match format {
        JpegTagFormat::Jpeg => decode_jpeg(data, alpha_data),
        JpegTagFormat::JpegXr => decode_jpegxr(data),
        JpegTagFormat::Png => decode_png(data),
        JpegTagFormat::Gif => decode_gif(data),
        JpegTagFormat::Unknown => Err(Error::UnknownType),
    }
}

pub fn decode_define_bits_jpeg_dimensions(data: &[u8]) -> Result<(u32, u32), Error> {
    let format = determine_jpeg_tag_format(data);
    match format {
        JpegTagFormat::Jpeg => decode_jpeg_dimensions(data).map(|(w, h)| (w.into(), h.into())),
        JpegTagFormat::JpegXr => decode_jpegxr_dimensions(data).map(|(w, h)| (w.into(), h.into())),
        JpegTagFormat::Png => decode_png_dimensions(data),
        JpegTagFormat::Gif => decode_gif_dimensions(data).map(|(w, h)| (w.into(), h.into())),
        JpegTagFormat::Unknown => Err(Error::UnknownType),
    }
}

/// Glues the JPEG encoding tables from a JPEGTables SWF tag to the JPEG data
/// in a DefineBits tag, producing complete JPEG data suitable for a decoder.
pub fn glue_tables_to_jpeg<'a>(
    jpeg_data: &'a [u8],
    jpeg_tables: Option<&'a [u8]>,
) -> Cow<'a, [u8]> {
    if let Some(jpeg_tables) = jpeg_tables
        && jpeg_tables.len() >= 2
    {
        let mut full_jpeg = Vec::with_capacity(jpeg_tables.len() + jpeg_data.len());
        full_jpeg.extend_from_slice(&jpeg_tables[..jpeg_tables.len() - 2]);
        if jpeg_data.len() >= 2 {
            full_jpeg.extend_from_slice(&jpeg_data[2..]);
        }

        return full_jpeg.into();
    }

    // No JPEG tables or not enough data; return JPEG data as is
    jpeg_data.into()
}

/// Removes potential invalid JPEG data from SWF DefineBitsJPEG tags.
/// These bytes need to be removed for the JPEG to decode properly.
pub fn remove_invalid_jpeg_data(data: &[u8]) -> Cow<'_, [u8]> {
    // SWF19 errata p.138:
    // "Before version 8 of the SWF file format, SWF files could contain an erroneous header of 0xFF, 0xD9, 0xFF, 0xD8
    // before the JPEG SOI marker."
    // 0xFFD9FFD8 is a JPEG EOI+SOI marker pair. Contrary to the spec, this invalid marker sequence can actually appear
    // at any time before the 0xFFC0 SOF marker, not only at the beginning of the data. I believe this is a relic from
    // the SWF JPEGTables tag, which stores encoding tables separately from the DefineBits image data, encased in its
    // own SOI+EOI pair. When these data are glued together, an interior EOI+SOI sequence is produced. The Flash JPEG
    // decoder expects this pair and ignores it, despite standard JPEG decoders stopping at the EOI.
    // When DefineBitsJPEG2 etc. were introduced, the Flash encoders/decoders weren't properly adjusted, resulting in
    // this sequence persisting. Also, despite what the spec says, this doesn't appear to be version checked (e.g., a
    // v9 SWF can contain one of these malformed JPEGs and display correctly).
    // See https://github.com/ruffle-rs/ruffle/issues/8775 for various examples.

    // JPEG markers
    const SOF0: u8 = 0xC0; // Start of frame
    const RST0: u8 = 0xD0; // Restart (we shouldn't see this before SOS, but just in case)
    const RST7: u8 = 0xD7;
    const SOI: u8 = 0xD8; // Start of image
    const EOI: u8 = 0xD9; // End of image

    let mut data: Cow<[u8]> = if let Some(stripped) = data.strip_prefix(&[0xFF, EOI, 0xFF, SOI]) {
        // Common case: usually the sequence is at the beginning as the spec says, so adjust the slice to avoid a copy.
        stripped.into()
    } else {
        // Parse the JPEG markers searching for the 0xFFD9FFD8 marker sequence to splice out.
        // We only have to search up to the SOF0 marker.
        // This might be another case where eventually we want to write our own full JPEG decoder to match Flash's decoder.
        let mut jpeg_data = data;
        let mut pos = 0;
        loop {
            if jpeg_data.len() < 4 {
                // No invalid sequence found before SOF marker, return data as-is.
                break data.into();
            }
            let payload_len: usize = match &jpeg_data[..4] {
                [0xFF, EOI, 0xFF, SOI] => {
                    // Invalid EOI+SOI sequence found, splice it out.
                    let mut out_data = Vec::with_capacity(data.len() - 4);
                    out_data.extend_from_slice(&data[..pos]);
                    out_data.extend_from_slice(&data[pos + 4..]);
                    break out_data.into();
                }
                // EOI, SOI, RST markers do not include a size.
                [0xFF, EOI | SOI | RST0..=RST7, _, _] => 0,
                [0xFF, SOF0, _, _] => {
                    // No invalid sequence found before SOF marker, return data as-is.
                    break data.into();
                }
                // Other tags include a length.
                [0xFF, _, a, b] => u16::from_be_bytes([*a, *b]).into(),
                _ => {
                    // All JPEG markers should start with 0xFF.
                    // So this is either not a JPEG, or we screwed up parsing the markers. Bail out.
                    break data.into();
                }
            };
            // Advance to next JPEG marker.
            jpeg_data = jpeg_data.get(payload_len + 2..).unwrap_or_default();
            pos += payload_len + 2;
        }
    };

    // Some JPEGs are missing the final EOI marker (JPEG optimizers truncate it?)
    // Flash and most image decoders will still display these images, but jpeg-decoder errors.
    // Glue on an EOI marker if its not already there and hope for the best.
    if !data.ends_with(&[0xFF, EOI]) {
        tracing::warn!("JPEG is missing EOI marker and may not decode properly");
        data.to_mut().extend_from_slice(&[0xFF, EOI]);
    }

    data
}

/// Some SWFs report unreasonable bitmap dimensions (#1191).
/// Fail before decoding such bitmaps to avoid panics.
fn validate_size(width: u16, height: u16) -> Result<(), Error> {
    const INVALID_SIZE: usize = 0x8000000; // 128MB

    let size = (width as usize).saturating_mul(height as usize);
    if size >= INVALID_SIZE {
        return Err(Error::TooLarge);
    }
    Ok(())
}

fn decode_jpeg_dimensions(jpeg_data: &[u8]) -> Result<(u16, u16), Error> {
    let jpeg_data = remove_invalid_jpeg_data(jpeg_data);

    let mut decoder = jpeg_decoder::Decoder::new(&jpeg_data[..]);
    decoder.read_info()?;
    let metadata = decoder
        .info()
        .expect("info() should always return Some if read_info returned Ok");
    validate_size(metadata.width, metadata.height)?;
    Ok((metadata.width, metadata.height))
}

/// Decodes a JPEG with optional alpha data.
/// The decoded bitmap will have pre-multiplied alpha.
fn decode_jpeg(jpeg_data: &[u8], alpha_data: Option<&[u8]>) -> Result<Bitmap<'static>, Error> {
    let jpeg_data = remove_invalid_jpeg_data(jpeg_data);

    let mut decoder = jpeg_decoder::Decoder::new(&jpeg_data[..]);
    decoder.read_info()?;
    let metadata = decoder
        .info()
        .expect("info() should always return Some if read_info returned Ok");
    validate_size(metadata.width, metadata.height)?;

    // WiiFlash Mission 49 (both parts off = exactly the M47 code):
    // 1. A progressive JPEG's coefficient buffers are released before the output image is built (decoder option;
    //    same output), instead of living until this function returns.
    // 2. An RGB JPEG with DefineBitsJPEG3 alpha, from WIIFLASH_M49_IN_PLACE_MIN_PIXELS up, is decoded straight into
    //    an RGBA-layout buffer (R, G, B, 255) and the alpha is merged into it in place. Same pixels and same results
    //    as the code below, but the RGB24 image, the alpha plane and a new RGBA image are no longer alive at the same
    //    time (Raze 3's 3906x2382 bitmap: 72.7 -> 50.1 MB peak on PC). Below the threshold the block padding of the
    //    decoder's planes can make the 4-byte output the larger peak, so small images keep the original path.
    let m49 = WIIFLASH_M49_JPEG_ALPHA_IN_PLACE.load(std::sync::atomic::Ordering::Relaxed);
    if m49 {
        decoder.set_wiiflash_release_coefficients(true);
    }
    let pixels = usize::from(metadata.width) * usize::from(metadata.height);
    if let Some(alpha_data) = alpha_data
        && m49
        && metadata.pixel_format == jpeg_decoder::PixelFormat::RGB24
        && pixels >= WIIFLASH_M49_IN_PLACE_MIN_PIXELS
    {
        decoder.set_wiiflash_rgbx_output(true);
        let decoded = decoder.decode()?;
        if decoded.len() == pixels * 4 {
            return merge_jpeg_alpha_in_place(metadata.width, metadata.height, decoded, alpha_data);
        }
        // The decoder ignored the request (e.g. a lossless JPEG): its output is the ordinary one, so the original
        // path applies unchanged.
        return finish_jpeg(metadata, decoded, Some(alpha_data));
    }

    let decoded_data = decoder.decode()?;
    finish_jpeg(metadata, decoded_data, alpha_data)
}

/// WiiFlash Mission 122 (F, jpegrows): on = `wiiflash_decode_jpeg_rows` is used for BitmapData pixels decoded from a
/// JPEG library image (switch m122-jpegrows-off.txt).
pub static WIIFLASH_M122_JPEG_ROWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// WiiFlash Mission 142 (E3): true when DefineBitsJPEG2/3 data holds a PNG.
pub fn wiiflash_is_png(data: &[u8]) -> bool {
    determine_jpeg_tag_format(data) == JpegTagFormat::Png
}

/// WiiFlash Mission 142 (E3): a PNG from a DefineBitsJPEG2/3 tag decoded ROW BY ROW (`row` gets each row as
/// 0xAARRGGBB, premultiplied: exactly `decode_png(data)?.as_colors()`), so a large image needs one row buffer instead
/// of one whole-image buffer (Escape #7: 3 MiB refused). Ok(None) = not handled here (not a PNG, interlaced, an
/// unexpected colour type or any decoding problem): the caller uses `decode_png`, whose results (including its
/// malformed-PNG empty bitmap) stay exactly as they were.
pub fn wiiflash_decode_png_rows(data: &[u8], row: &mut dyn FnMut(&[u32])) -> Result<Option<(u32, u32)>, Error> {
    use png::{ColorType, Transformations};
    if determine_jpeg_tag_format(data) != JpegTagFormat::Png {
        return Ok(None);
    }
    wiiflash_png_admit(data)?; // WiiFlash Mission 142 (E5): refused = Err, not the whole-image fallback
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(Transformations::normalize_to_color8()); // as decode_png
    let Ok(mut reader) = decoder.read_info() else {
        return Ok(None);
    };
    if reader.info().interlaced {
        return Ok(None);
    }
    let (w, h) = (reader.info().width, reader.info().height);
    let (bpp, ct) = match reader.output_color_type().0 {
        c @ ColorType::Rgb => (3, c),
        c @ ColorType::Rgba => (4, c),
        c @ ColorType::Grayscale => (1, c),
        c @ ColorType::GrayscaleAlpha => (2, c),
        ColorType::Indexed => return Ok(None),
    };
    let mut line: Vec<u32> = Vec::new();
    if line.try_reserve_exact(w as usize).is_err() {
        return Err(Error::TooLarge);
    }
    line.resize(w as usize, 0);
    for _ in 0..h {
        let r = match reader.next_row() {
            Ok(Some(r)) => r,
            _ => return Ok(None),
        };
        let d = r.data();
        if d.len() < w as usize * bpp {
            return Ok(None);
        }
        for (px, c) in line.iter_mut().zip(d.chunks_exact(bpp)) {
            *px = match ct {
                ColorType::Rgb => u32::from_le_bytes([c[2], c[1], c[0], 0xFF]),
                ColorType::Rgba => {
                    // premultiply_alpha_rgba, the same float operations
                    let a = f32::from(c[3]) / 255.0;
                    let m = |v: u8| (f32::from(v) * a) as u8;
                    u32::from_le_bytes([m(c[2]), m(c[1]), m(c[0]), c[3]])
                }
                ColorType::Grayscale => u32::from_le_bytes([c[0], c[0], c[0], 0xFF]),
                _ => {
                    let a = c[1];
                    let v = (u16::from(c[0]) * u16::from(a) / 255) as u8;
                    u32::from_le_bytes([v, v, v, a])
                }
            };
        }
        row(&line);
    }
    Ok(Some((w, h)))
}

/// WiiFlash Mission 122 (F): a DefineBitsJPEG2/3 image with 3 components (RGB24), decoded without the whole RGB24
/// image: each row becomes width colours (`Bitmap::as_colors` layout: 0xAARRGGBB as little-endian B, G, R, A; alpha
/// merged with the same clamp as `finish_jpeg`/`merge_jpeg_alpha_in_place`, 255 without alpha or when the alpha plane
/// has the wrong size, as the original RGB fallback) and is given to `row`. Image-sized memory: the decoder's
/// component planes and the alpha plane; the caller's destination. Returns Ok(None) without decoding anything else
/// when the tag is not JPEG data, and Ok(None) after decoding when the image is not RGB24 (the caller then uses the
/// ordinary path). Same pixels as `decode_define_bits_jpeg(..).as_colors()`.
pub fn wiiflash_decode_jpeg_rows(
    jpeg_data: &[u8],
    alpha_data: Option<&[u8]>,
    row: &mut dyn FnMut(&[u32]),
) -> Result<Option<(u16, u16)>, Error> {
    if determine_jpeg_tag_format(jpeg_data) != JpegTagFormat::Jpeg {
        return Ok(None);
    }
    let jpeg_data = remove_invalid_jpeg_data(jpeg_data);
    let mut decoder = jpeg_decoder::Decoder::new(&jpeg_data[..]);
    decoder.read_info()?;
    let metadata = decoder.info().expect("info() should always return Some if read_info returned Ok");
    validate_size(metadata.width, metadata.height)?;
    if metadata.pixel_format != jpeg_decoder::PixelFormat::RGB24 {
        return Ok(None);
    }
    decoder.set_wiiflash_release_coefficients(true);
    let (w, h) = (usize::from(metadata.width), usize::from(metadata.height));
    let alpha = match alpha_data {
        Some(a) => {
            let a = decompress_zlib_sized(a, w * h)?;
            if a.len() == w * h {
                Some(a)
            } else {
                tracing::error!("Size mismatch in DefineBitsJPEG3 alpha data");
                None
            }
        }
        None => None,
    };
    let mut line = vec![0u32; w];
    let done = decoder.wiiflash_decode_rows(&mut |y, rgb| {
        let a = alpha.as_ref().map(|a| &a[y * w..y * w + w]);
        for (x, (px, c)) in line.iter_mut().zip(rgb.chunks_exact(3)).enumerate() {
            *px = match a {
                Some(a) => {
                    let a = a[x];
                    u32::from_le_bytes([c[2].min(a), c[1].min(a), c[0].min(a), a])
                }
                None => u32::from_le_bytes([c[2], c[1], c[0], 0xFF]),
            };
        }
        row(&line);
    })?;
    match done {
        jpeg_decoder::WiiflashRows::Rows => Ok(Some((metadata.width, metadata.height))),
        jpeg_decoder::WiiflashRows::Image(_) => Ok(None),
    }
}

/// WiiFlash Mission 49: on = DefineBitsJPEG3 alpha merged in place (below); off = exactly the M47 code. On by
/// default; PC harnesses turn it off for A/B comparisons in one binary.
pub static WIIFLASH_M49_JPEG_ALPHA_IN_PLACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 49: smallest image (pixels, 256x256) that takes the in-place alpha path (see `decode_jpeg`).
pub const WIIFLASH_M49_IN_PLACE_MIN_PIXELS: usize = 65536;

/// WiiFlash Mission 49: the DefineBitsJPEG3 alpha merge of `finish_jpeg`, done in the decoder's R, G, B, 255 buffer.
/// Same clamp (colour clamped to alpha), same size check and the same results, including the RGB fallback when the
/// alpha plane has the wrong size (the buffer is then compacted back to the RGB24 bytes).
fn merge_jpeg_alpha_in_place(
    width: u16,
    height: u16,
    mut rgbx: Vec<u8>,
    alpha_data: &[u8],
) -> Result<Bitmap<'static>, Error> {
    let pixels = usize::from(width) * usize::from(height);
    // The size is known: no growth by doubling while inflating (the old buffer reached 2x the plane).
    let alpha_data = decompress_zlib_sized(alpha_data, pixels)?;
    if alpha_data.len() == pixels {
        for (px, &a) in rgbx.chunks_exact_mut(4).zip(alpha_data.iter()) {
            // The JPEG data should be premultiplied alpha, but it isn't in some incorrect
            // SWFs (see #6893). Flash Player clamps color to the alpha value to fix this case.
            px[0] = px[0].min(a);
            px[1] = px[1].min(a);
            px[2] = px[2].min(a);
            px[3] = a;
        }
        drop(alpha_data);
        return Ok(Bitmap::new(width.into(), height.into(), BitmapFormat::Rgba, rgbx));
    }
    drop(alpha_data);
    // Size isn't correct; fallback to RGB (as the original code).
    tracing::error!("Size mismatch in DefineBitsJPEG3 alpha data");
    for i in 0..pixels {
        rgbx.copy_within(i * 4..i * 4 + 3, i * 3);
    }
    rgbx.truncate(pixels * 3);
    Ok(Bitmap::new(width.into(), height.into(), BitmapFormat::Rgb, rgbx))
}

/// The original (M47) tail of `decode_jpeg`, unchanged: pixel-format conversion, then the alpha merge.
fn finish_jpeg(
    metadata: jpeg_decoder::ImageInfo,
    decoded_data: Vec<u8>,
    alpha_data: Option<&[u8]>,
) -> Result<Bitmap<'static>, Error> {
    let decoded_data = match metadata.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => decoded_data,
        jpeg_decoder::PixelFormat::CMYK32 => decoded_data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|cmyk| {
                let c = 255 - u16::from(cmyk[0]);
                let m = 255 - u16::from(cmyk[1]);
                let y = 255 - u16::from(cmyk[2]);
                let k = 255 - u16::from(cmyk[3]);

                let r = c * k / 255;
                let g = m * k / 255;
                let b = y * k / 255;
                [r as u8, g as u8, b as u8]
            })
            .collect(),
        jpeg_decoder::PixelFormat::L8 => decoded_data.iter().flat_map(|&c| [c, c, c]).collect(),
        jpeg_decoder::PixelFormat::L16 => {
            tracing::warn!("Unimplemented L16 JPEG pixel format");
            decoded_data
        }
    };

    // Decompress the alpha data (DEFLATE compression).
    if let Some(alpha_data) = alpha_data {
        let alpha_data = decompress_zlib(alpha_data)?;

        if alpha_data.len() == decoded_data.len() / 3 {
            let rgba: Vec<_> = decoded_data
                .as_chunks::<3>()
                .0
                .iter()
                .zip(alpha_data)
                .flat_map(|(rgb, a)| {
                    // The JPEG data should be premultiplied alpha, but it isn't in some incorrect
                    // SWFs (see #6893).
                    // This means 0% alpha pixels may have color and incorrectly show as visible.
                    // Flash Player clamps color to the alpha value to fix this case.
                    // Only applies to DefineBitsJPEG3; DefineBitsLossless does not seem to clamp.
                    let r = rgb[0].min(a);
                    let g = rgb[1].min(a);
                    let b = rgb[2].min(a);
                    [r, g, b, a]
                })
                .collect();
            return Ok(Bitmap::new(
                metadata.width.into(),
                metadata.height.into(),
                BitmapFormat::Rgba,
                rgba,
            ));
        } else {
            // Size isn't correct; fallback to RGB?
            tracing::error!("Size mismatch in DefineBitsJPEG3 alpha data");
        }
    }

    // No alpha.
    Ok(Bitmap::new(
        metadata.width.into(),
        metadata.height.into(),
        BitmapFormat::Rgb,
        decoded_data,
    ))
}

/// Decodes the bitmap data in DefineBitsLossless tag into RGBA.
/// DefineBitsLossless is Zlib encoded pixel data (similar to PNG), possibly
/// palletized.
/// WiiFlash Mission 92: lossless bitmaps decoded with one buffer (see `m92_decode_lossless`); false = M91 code.
pub static WIIFLASH_M92_LOSSLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 92 counters: decodes done in place, decodes that took the M91 code (short or odd data), bytes.
pub mod m92_lossless_stats {
    use std::sync::atomic::AtomicU32;
    pub static IN_PLACE: AtomicU32 = AtomicU32::new(0);
    pub static FALLBACK: AtomicU32 = AtomicU32::new(0);
    /// KiB (32-bit: the Wii has no 64-bit atomics)
    pub static KIB: AtomicU32 = AtomicU32::new(0);
    pub static LARGEST: AtomicU32 = AtomicU32::new(0);
}

/// WiiFlash Mission 95: lossless bitmaps registered straight from a row decoder (`M95LosslessRows`) when the render
/// backend can (`RenderBackend::wiiflash_register_rows`); false = M94 (whole image first).
pub static WIIFLASH_M95_DIRECT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 95: a refused M92 reservation returns `M95_MEMORY_REFUSED` instead of running the M91 decoder.
pub static WIIFLASH_M95_NO_M91_ON_REFUSAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 95: set (game thread) around a last decode attempt: the reservation must succeed (see above).
pub static M95_MUST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// WiiFlash Mission 95: true when `e` is the refused-reservation error of `m92_decode_lossless`.
pub fn m95_is_refusal(e: &Error) -> bool {
    matches!(e, Error::Unimplemented(s) if s.as_ref() == M95_MEMORY_REFUSED)
}
/// WiiFlash Mission 95: run `f` with must-succeed reservations.
pub fn m95_must<R>(f: impl FnOnce() -> R) -> R {
    use std::sync::atomic::Ordering::Relaxed;
    M95_MUST.store(true, Relaxed);
    let r = f();
    M95_MUST.store(false, Relaxed);
    r
}
/// WiiFlash Mission 137 (A1, switch m137-charback-off.txt): an immutable SWF character bitmap (DefineBits*/Lossless: never
/// a BitmapData draw target, never updated, never read back) larger than the texture limit keeps no full-resolution CPU
/// copy ("logical backing"). Its texture is built from rows (no whole RGBA image), and the backend may release and rebuild
/// it. Before M137 such a bitmap needed a whole-image decode (w*h*4, align 1, newlib heap) plus a second copy of it: the
/// SM63 beta 1.36 FATAL "1760000 B a1" (character 9797, 1100x400) in a heap whose largest free piece was 259 KiB.
pub static WIIFLASH_M137_CHARBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 137 (A2, switch m137-deferdecode-off.txt): when a character bitmap's whole-image decode is still
/// refused after the renderer released what it could, a deferred handle (texture built at a later draw from the same
/// exact source, M102) takes its place instead of the must-succeed decode whose refusal is the FATAL screen.
pub static WIIFLASH_M137_DEFER_DECODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 137 (C1, m137-pretex-off.txt): a rebuilt row-source texture is reserved before its row source (the
/// JPEG decode to planes) is built, so a refused texture costs no decode.
pub static WIIFLASH_M137_PRETEX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 138 (B): the GX renderer reserves its CPU render planes fallibly (BitmapData.draw, filters, cache
/// fallback): refused = the render is skipped like any other refused render (m138-cpubuf-off.txt = infallible, M137).
pub static WIIFLASH_M138_CPU_BUF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub static WIIFLASH_M138_CPU_BUF_REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// WiiFlash Mission 138 (G4): JPEG decode allocation reuse (jpeg-decoder-wii lib.rs); m138-jpegreuse-off.txt = off.
pub use jpeg_decoder::{WIIFLASH_M138_REUSE as WIIFLASH_M138_JPEG_REUSE, WIIFLASH_M138_SAVED as WIIFLASH_M138_JPEG_SAVED};
/// WiiFlash Mission 137 counters: character bitmaps registered from rows that M136 would have decoded whole (+ backing);
/// refused whole decodes turned into deferred handles; refused whole decodes that still took the must-succeed path.
pub mod m137_stats {
    use std::sync::atomic::AtomicU32;
    pub static CHAR_ROWS: AtomicU32 = AtomicU32::new(0);
    pub static DEFERRED: AtomicU32 = AtomicU32::new(0);
    pub static MUST: AtomicU32 = AtomicU32::new(0);
    /// C1: rebuilds refused at the texture reservation, before any decode.
    pub static PRETEX_REFUSED: AtomicU32 = AtomicU32::new(0);
}
/// WiiFlash Mission 95: the text of the `Error::Unimplemented` a refused whole-image reservation returns.
pub const M95_MEMORY_REFUSED: &str = "wiiflash: bitmap decode memory refused";
/// WiiFlash Mission 95 counters (32-bit, wrapping).
pub mod m95_direct_stats {
    use std::sync::atomic::AtomicU32;
    /// Bitmaps registered from rows / row sources the backend declined or that fell back (short or damaged data).
    pub static DIRECT: AtomicU32 = AtomicU32::new(0);
    pub static FALLBACK: AtomicU32 = AtomicU32::new(0);
    /// KiB of whole RGBA images that direct registration did not have to build, and the largest one (bytes).
    pub static SAVED_KIB: AtomicU32 = AtomicU32::new(0);
    pub static LARGEST: AtomicU32 = AtomicU32::new(0);
    /// Whole-image reservations refused (M92 decoder) and how many succeeded after the renderer released textures.
    pub static REFUSED: AtomicU32 = AtomicU32::new(0);
    pub static RETRY_OK: AtomicU32 = AtomicU32::new(0);
    /// Microseconds spent in direct registrations (decode + tiling).
    pub static US: AtomicU32 = AtomicU32::new(0);
}

/// WiiFlash Mission 133 (M5): DefineBitsJPEG2/3 images given to the renderer as rows (`M133JpegRows`), so a texture
/// (whole, cropped or downscaled) is built without the RGB24 image and the RGBA image (switch m133-jpegrows-off.txt).
pub static WIIFLASH_M133_JPEG_ROWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// WiiFlash Mission 133 (M5): a 3-component (RGB24) DefineBitsJPEG2/3 image as a row source. The decoder keeps its
/// component planes; each row is upsampled and colour-converted on demand (the calls of `compute_rows`) and the alpha
/// is merged with the clamp of `finish_jpeg` / `merge_jpeg_alpha_in_place` (255 without alpha or when the alpha plane has
/// the wrong size), so the RGBA bytes equal `decode_define_bits_jpeg`'s. `None` (nothing else to do; the caller uses
/// the whole-image decode) when the data is not JPEG, not RGB24, or the planes' memory cannot be had (fallible probe:
/// the decoder itself allocates with plain Vec).
pub struct M133JpegRows {
    planes: M142Src,
    alpha: Option<M144Alpha>,
    line: Vec<u8>,
    y: usize,
}

/// WiiFlash Mission 144 (E3): the DefineBitsJPEG3 alpha channel of a row source. `Plane` = the whole inflated plane
/// (as before); `Stream` = inflated one row at a time while the rows are pulled (zlib state + one row instead of a w*h
/// plane: JFC's physical-Wii FATAL was this plane, 462,326 B, inflated infallibly at a texture rebuild). Same bytes:
/// a stream is used only after the bitmap's alpha data was checked once to inflate to exactly w*h bytes (the plane
/// path's condition; a different size keeps the plane path's "no alpha" result, invalid data its failure).
enum M144Alpha {
    Plane(Vec<u8>),
    Stream(Box<M144Inflate<M144ArcBuf>>, Vec<u8>),
}

/// WiiFlash Mission 144 (E3): the alpha bytes given to a row source: borrowed (plane only) or owned (may stream).
pub enum M144AlphaIn<'a> {
    Borrowed(&'a [u8]),
    Owned(std::sync::Arc<dyn AsRef<[u8]>>),
}
impl M144AlphaIn<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            M144AlphaIn::Borrowed(b) => b,
            M144AlphaIn::Owned(a) => (**a).as_ref(),
        }
    }
}

/// WiiFlash Mission 144 (E3): an owned byte buffer read in place (no copy, no extra buffer for the zlib decoder).
struct M144ArcBuf {
    data: std::sync::Arc<dyn AsRef<[u8]>>,
    pos: usize,
}
impl std::io::Read for M144ArcBuf {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let d = (*self.data).as_ref();
        let rest = d.get(self.pos..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        Ok(n)
    }
}
impl std::io::BufRead for M144ArcBuf {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        let d = (*self.data).as_ref();
        Ok(d.get(self.pos..).unwrap_or(&[]))
    }
    fn consume(&mut self, n: usize) {
        self.pos += n;
    }
}

/// WiiFlash Mission 144 (E3): streamed JPEG3 alpha on (m144-alphastream-off.txt = the whole plane, M143).
pub static WIIFLASH_M144_ALPHA_STREAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 144 (E3): set when a row source was refused for memory (the renderer then fails that rebuild and
/// tries again later, instead of falling through to paths that need more memory). Read-and-cleared by the renderer.
pub static WIIFLASH_M144_ROWS_MEM_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// WiiFlash Mission 144 (E3) counters.
/// WiiFlash Mission 144 (J2): a zlib reader (same output and Adler-32 check as `flate2::bufread::ZlibDecoder`) whose
/// 43 KiB inflate state is reserved fallibly: flate2 boxes it infallibly (PC fault injection e4i: FATAL 43,296 B in
/// `InflateState::new_boxed` while a JPEG3 alpha stream was set up, after a probe of the same size had succeeded).
pub struct M144Inflate<I: std::io::BufRead> {
    input: I,
    state: Vec<miniz_oxide::inflate::stream::InflateState>,
    done: bool,
}
impl<I: std::io::BufRead> M144Inflate<I> {
    /// None = the inflate state was refused for memory (counted).
    pub fn try_new(input: I) -> Option<Self> {
        let mut state = Vec::new();
        if state.try_reserve_exact(1).is_err() {
            m144_alpha_stats::INFLATE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        state.push(miniz_oxide::inflate::stream::InflateState::new(miniz_oxide::DataFormat::Zlib));
        Some(Self { input, state, done: false })
    }
}
impl<I: std::io::BufRead> std::io::Read for M144Inflate<I> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        use miniz_oxide::{MZError, MZFlush, MZStatus};
        use std::io::{Error, ErrorKind};
        if out.is_empty() || self.done {
            return Ok(0);
        }
        loop {
            let inp = self.input.fill_buf()?;
            let eof = inp.is_empty();
            let r = miniz_oxide::inflate::stream::inflate(&mut self.state[0], inp, out, if eof { MZFlush::Finish } else { MZFlush::None });
            self.input.consume(r.bytes_consumed);
            match r.status {
                Ok(MZStatus::StreamEnd) => {
                    self.done = true;
                    return Ok(r.bytes_written);
                }
                Ok(_) | Err(MZError::Buf) => {
                    if r.bytes_written > 0 {
                        return Ok(r.bytes_written);
                    }
                    if eof || r.bytes_consumed == 0 {
                        return Err(Error::new(ErrorKind::UnexpectedEof, "zlib stream truncated"));
                    }
                }
                Err(e) => return Err(Error::new(ErrorKind::InvalidData, format!("zlib error {e:?}"))),
            }
        }
    }
}

pub mod m144_alpha_stats {
    use std::sync::atomic::AtomicU32;
    /// Mission 144 (J2): zlib inflate states refused for memory (M144Inflate::try_new), all sites
    pub static INFLATE_REFUSED: AtomicU32 = AtomicU32::new(0);
    /// alpha channels streamed (one per row source)
    pub static STREAMS: AtomicU32 = AtomicU32::new(0);
    /// KiB of alpha planes not allocated thanks to streaming
    pub static AVOIDED_KIB: AtomicU32 = AtomicU32::new(0);
    /// one-time size checks (a bitmap's first streamed source)
    pub static CHECKS: AtomicU32 = AtomicU32::new(0);
    /// whole planes inflated (stream off, or a mismatch / non-stream source)
    pub static PLANES: AtomicU32 = AtomicU32::new(0);
    /// row sources refused for memory (plane, zlib state, stream row or the size check buffer)
    pub static REFUSED: AtomicU32 = AtomicU32::new(0);
    /// whole-image decodes whose zlib output (alpha plane or lossless pixels) was refused for memory (also in REFUSED)
    pub static DECODE_REFUSED: AtomicU32 = AtomicU32::new(0);
}

/// Alpha check states kept per bitmap (`new_owned_m144`'s `alpha_state`).
pub const M144_ALPHA_UNKNOWN: u8 = 0;
pub const M144_ALPHA_EXACT: u8 = 1;
pub const M144_ALPHA_MISMATCH: u8 = 2;
pub const M144_ALPHA_INVALID: u8 = 3;

fn m144_refused() {
    m144_alpha_stats::REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    WIIFLASH_M144_ROWS_MEM_REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The inflated length of zlib `data` (to its end, as `read_to_end`), without keeping the output; `Err(true)` = refused
/// for memory, `Err(false)` = invalid zlib data.
fn m144_inflated_len(data: &std::sync::Arc<dyn AsRef<[u8]>>) -> Result<usize, bool> {
    let mut buf: Vec<u8> = Vec::new();
    if buf.try_reserve_exact(4096).is_err() {
        return Err(true);
    }
    buf.resize(4096, 0);
    let Some(mut dec) = M144Inflate::try_new(M144ArcBuf { data: data.clone(), pos: 0 }) else { return Err(true) };
    let mut n = 0usize;
    loop {
        match dec.read(&mut buf) {
            Ok(0) => return Ok(n),
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(false),
        }
    }
}

/// The whole alpha plane, fallibly (`Err(true)` = refused for memory, `Err(false)` = invalid zlib data); the same
/// result as `decompress_zlib_sized` otherwise.
fn m144_alpha_plane(data: &[u8], expected: usize) -> Result<Vec<u8>, bool> {
    let mut out: Vec<u8> = Vec::new();
    if out.try_reserve_exact(expected).is_err() {
        return Err(true);
    }
    let Some(mut decoder) = M144Inflate::try_new(data) else { return Err(true) };
    // read_to_end may grow past `expected` (data longer than w*h): that is the plane path's mismatch case, kept
    decoder.read_to_end(&mut out).map_err(|_| false)?;
    m144_alpha_stats::PLANES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(out)
}

/// The alpha row for image row `y` (`w` bytes), or `Err` when the stream ended early / the data is damaged.
fn m144_alpha_row<'a>(a: &'a mut Option<M144Alpha>, y: usize, w: usize) -> Result<Option<&'a [u8]>, ()> {
    match a {
        None => Ok(None),
        Some(M144Alpha::Plane(p)) => Ok(Some(&p[y * w..y * w + w])),
        Some(M144Alpha::Stream(dec, row)) => {
            dec.read_exact(row).map_err(|_| ())?;
            Ok(Some(&row[..]))
        }
    }
}

impl M133JpegRows {
    pub fn new(jpeg_data: &[u8], alpha_data: Option<&[u8]>) -> Option<Self> {
        if !WIIFLASH_M133_JPEG_ROWS.load(std::sync::atomic::Ordering::Relaxed)
            || determine_jpeg_tag_format(jpeg_data) != JpegTagFormat::Jpeg
        {
            return None;
        }
        let jpeg_data = remove_invalid_jpeg_data(jpeg_data);
        let mut decoder = jpeg_decoder::Decoder::new(&jpeg_data[..]);
        decoder.read_info().ok()?;
        let m = decoder.info()?;
        validate_size(m.width, m.height).ok()?;
        if m.pixel_format != jpeg_decoder::PixelFormat::RGB24 {
            return None;
        }
        let (w, h) = (usize::from(m.width), usize::from(m.height));
        // The planes (at most 3 x w*h with block padding) and the alpha plane: probe them fallibly first.
        let probe = |n: usize, k: usize| -> bool {
            let mut v: Vec<Vec<u8>> = Vec::new();
            for _ in 0..k {
                let mut b = Vec::new();
                if b.try_reserve_exact(n).is_err() {
                    return false;
                }
                v.push(b);
            }
            true
        };
        let padded = ((w + 15) & !15) * ((h + 15) & !15);
        if !probe(padded, 3 + alpha_data.is_some() as usize) {
            m133_jpeg_rows_stats::REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        decoder.set_wiiflash_release_coefficients(true);
        let alpha = match alpha_data {
            // WiiFlash Mission 144 (E3): fallible (a refusal fails this source for memory; see WIIFLASH_M144_ROWS_MEM_REFUSED)
            Some(a) => match m144_alpha_plane(a, w * h) {
                Ok(a) if a.len() == w * h => Some(M144Alpha::Plane(a)),
                Ok(_) => {
                    tracing::error!("Size mismatch in DefineBitsJPEG3 alpha data");
                    None
                }
                Err(true) => {
                    m144_refused();
                    return None;
                }
                Err(false) => return None,
            },
            None => None,
        };
        let planes = decoder.wiiflash_decode_planes().ok()??;
        if planes.width() != w || planes.height() != h {
            return None;
        }
        m133_jpeg_rows_stats::SOURCES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(Self { planes: M142Src::Planes(planes), alpha, line: vec![0u8; w * 3], y: 0 })
    }

    /// WiiFlash Mission 142 (D3): like `new`, but a baseline image is decoded while its rows are pulled
    /// (`jpeg_decoder::WiiflashStream`: two MCU rows of samples instead of the component planes; rows below the last
    /// one pulled are never decoded). `owner` holds the JPEG bytes for the source's life. `no_stream` is shared by all
    /// sources of one bitmap: set when a stream met data it does not handle (the rows are then Err, see the trait), so
    /// that bitmap's later sources use `new` (the planes). Anything not streamable = `new` right away.
    pub fn new_owned(owner: std::sync::Arc<dyn AsRef<[u8]>>, alpha_data: Option<&[u8]>,
                     no_stream: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Option<Self> {
        Self::new_owned_m144(owner, alpha_data.map(|a| M144AlphaIn::Borrowed(a)), no_stream, None)
    }

    /// WiiFlash Mission 144 (E3): `new_owned` with the alpha bytes owned (`M144AlphaIn::Owned`) so the alpha channel can
    /// be inflated row by row; `alpha_state` (per bitmap, `M144_ALPHA_*`) remembers the one-time size check.
    pub fn new_owned_m144(owner: std::sync::Arc<dyn AsRef<[u8]>>, alpha_in: Option<M144AlphaIn<'_>>,
                          no_stream: std::sync::Arc<std::sync::atomic::AtomicBool>,
                          alpha_state: Option<&std::sync::atomic::AtomicU8>) -> Option<Self> {
        use std::sync::atomic::Ordering::Relaxed as R;
        let alpha_data: Option<&[u8]> = alpha_in.as_ref().map(|a| a.bytes());
        if !WIIFLASH_M142_JPEG_STREAM.load(R) || no_stream.load(R) || !WIIFLASH_M133_JPEG_ROWS.load(R) {
            return Self::new((*owner).as_ref(), alpha_data);
        }
        let bytes: std::sync::Arc<dyn AsRef<[u8]>> = match remove_invalid_jpeg_data((*owner).as_ref()) {
            Cow::Borrowed(_) => owner.clone(),
            Cow::Owned(v) => std::sync::Arc::new(v),
        };
        let stream = (|| {
            if determine_jpeg_tag_format((*bytes).as_ref()) != JpegTagFormat::Jpeg {
                return None;
            }
            let mut decoder = jpeg_decoder::Decoder::new(M142Reader { data: bytes.clone(), pos: 0 });
            decoder.read_info().ok()?;
            let m = decoder.info()?;
            validate_size(m.width, m.height).ok()?;
            if m.pixel_format != jpeg_decoder::PixelFormat::RGB24 {
                return None;
            }
            decoder.wiiflash_stream().ok()?
        })();
        let Some(stream) = stream else {
            m142_jpeg_stream_stats::DECLINED.fetch_add(1, R);
            return Self::new((*owner).as_ref(), alpha_data);
        };
        let (w, h) = (stream.width(), stream.height());
        // WiiFlash Mission 144 (E3): an owned alpha channel is streamed once its size is known to be exactly w*h
        let mut alpha = None;
        let mut done = false;
        if let (Some(M144AlphaIn::Owned(a)), Some(st)) = (&alpha_in, alpha_state)
            && WIIFLASH_M144_ALPHA_STREAM.load(R)
        {
            if st.load(R) == M144_ALPHA_UNKNOWN {
                m144_alpha_stats::CHECKS.fetch_add(1, R);
                match m144_inflated_len(a) {
                    Ok(n) => st.store(if n == w * h { M144_ALPHA_EXACT } else { M144_ALPHA_MISMATCH }, R),
                    Err(true) => {
                        m144_refused();
                        return None;
                    }
                    Err(false) => st.store(M144_ALPHA_INVALID, R),
                }
            }
            match st.load(R) {
                M144_ALPHA_EXACT => {
                    let mut row: Vec<u8> = Vec::new();
                    if row.try_reserve_exact(w).is_err() {
                        m144_refused();
                        return None;
                    }
                    row.resize(w, 0);
                    let Some(dec) = M144Inflate::try_new(M144ArcBuf { data: a.clone(), pos: 0 }) else {
                        m144_refused();
                        return None;
                    };
                    m144_alpha_stats::STREAMS.fetch_add(1, R);
                    m144_alpha_stats::AVOIDED_KIB.fetch_add(((w * h) >> 10) as u32, R);
                    alpha = Some(M144Alpha::Stream(Box::new(dec), row));
                    done = true;
                }
                M144_ALPHA_MISMATCH => {
                    tracing::error!("Size mismatch in DefineBitsJPEG3 alpha data");
                    done = true;
                }
                M144_ALPHA_INVALID => return None,
                _ => {}
            }
        }
        if !done {
            alpha = match alpha_data {
                Some(a) => match m144_alpha_plane(a, w * h) {
                    Ok(a) if a.len() == w * h => Some(M144Alpha::Plane(a)),
                    Ok(_) => {
                        tracing::error!("Size mismatch in DefineBitsJPEG3 alpha data");
                        None
                    }
                    Err(true) => {
                        m144_refused();
                        return None;
                    }
                    Err(false) => return None,
                },
                None => None,
            };
        }
        let mut line = Vec::new();
        if line.try_reserve_exact(w * 3).is_err() {
            m144_refused();
            return None;
        }
        line.resize(w * 3, 0);
        m142_jpeg_stream_stats::STREAMS.fetch_add(1, R);
        Some(Self { planes: M142Src::Stream(Box::new(stream), no_stream), alpha, line, y: 0 })
    }
}

/// WiiFlash Mission 142 (D3): streamed JPEG rebuilds on (m142-jpegstream-off.txt = the M133 planes for every rebuild).
pub static WIIFLASH_M142_JPEG_STREAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 142 (D3) counters: streamed sources; images the stream declined (not baseline / one scan);
/// streams stopped by data they do not handle (that bitmap then uses the planes).
pub mod m142_jpeg_stream_stats {
    use std::sync::atomic::AtomicU32;
    pub static STREAMS: AtomicU32 = AtomicU32::new(0);
    pub static DECLINED: AtomicU32 = AtomicU32::new(0);
    pub static STOPPED: AtomicU32 = AtomicU32::new(0);
}

/// WiiFlash Mission 142 (D3): the JPEG bytes a stream reads, owned (an `Arc` of the movie data or of a cleaned copy).
struct M142Reader {
    data: std::sync::Arc<dyn AsRef<[u8]>>,
    pos: usize,
}
impl std::io::Read for M142Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let d = (*self.data).as_ref();
        let rest = d.get(self.pos..).unwrap_or(&[]);
        // WiiFlash Mission 143 (B5): the Huffman bit reader asks for one byte at a time (read_u8): a plain store
        // instead of a memcpy call per compressed byte (as std's `Read for &[u8]`); same bytes
        if buf.len() == 1
            && let Some(&b) = rest.first()
        {
            buf[0] = b;
            self.pos += 1;
            return Ok(1);
        }
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        Ok(n)
    }
}

enum M142Src {
    Planes(jpeg_decoder::WiiflashPlanes),
    Stream(Box<jpeg_decoder::WiiflashStream<M142Reader>>, std::sync::Arc<std::sync::atomic::AtomicBool>),
}
impl M142Src {
    fn width(&self) -> usize {
        match self {
            M142Src::Planes(p) => p.width(),
            M142Src::Stream(s, _) => s.width(),
        }
    }
    fn height(&self) -> usize {
        match self {
            M142Src::Planes(p) => p.height(),
            M142Src::Stream(s, _) => s.height(),
        }
    }
    fn next_row(&mut self, line: &mut [u8]) -> bool {
        match self {
            M142Src::Planes(p) => p.next_row(line),
            M142Src::Stream(s, no) => match s.next_row(line) {
                Ok(b) => b,
                Err(_) => {
                    no.store(true, std::sync::atomic::Ordering::Relaxed);
                    m142_jpeg_stream_stats::STOPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    false
                }
            },
        }
    }
}

/// WiiFlash Mission 133 (M5) counters: row sources made, refused by the memory probe.
pub mod m133_jpeg_rows_stats {
    use std::sync::atomic::AtomicU32;
    pub static SOURCES: AtomicU32 = AtomicU32::new(0);
    pub static REFUSED: AtomicU32 = AtomicU32::new(0);
}

impl crate::bitmap::WiiflashRows for M133JpegRows {
    fn width(&self) -> u32 {
        self.planes.width() as u32
    }
    fn height(&self) -> u32 {
        self.planes.height() as u32
    }
    fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
        let w = self.planes.width();
        for o in out.chunks_exact_mut(w * 4) {
            if !self.planes.next_row(&mut self.line) {
                return Err(());
            }
            let a = m144_alpha_row(&mut self.alpha, self.y, w)?;
            for (x, (px, c)) in o.chunks_exact_mut(4).zip(self.line.chunks_exact(3)).enumerate() {
                match a {
                    Some(a) => {
                        let a = a[x];
                        px.copy_from_slice(&[c[0].min(a), c[1].min(a), c[2].min(a), a]);
                    }
                    None => px.copy_from_slice(&[c[0], c[1], c[2], 0xFF]),
                }
            }
            self.y += 1;
        }
        Ok(())
    }
    fn wiiflash_next_rows_tiled(&mut self, y0: u32, rows: u32, tiles: &mut [u8]) -> Option<Result<(), ()>> {
        if !crate::bitmap::WIIFLASH_M139_FUSED_TILE.load(std::sync::atomic::Ordering::Relaxed)
            || y0 % 4 != 0
            || !(1..=4).contains(&rows)
        {
            return None;
        }
        let w = self.planes.width();
        let bw = w.next_multiple_of(4) / 4;
        let by = y0 as usize / 4;
        if tiles.len() < (by + 1) * bw * 64 {
            return None;
        }
        for py in 0..rows as usize {
            if !self.planes.next_row(&mut self.line) {
                return Some(Err(()));
            }
            let a = match m144_alpha_row(&mut self.alpha, self.y, w) {
                Ok(a) => a,
                Err(()) => return Some(Err(())),
            };
            // WiiFlash Mission 145 (F3): the same texels as the M139 per-pixel loop (pixels = min(w, line pixels); AR
            // pairs at block + (py*4 + x%4)*2, GB pairs 32 bytes later), written one 4-pixel tile column at a time
            // through one tile-row slice, with a branchless u8 min (Broadway has no isel).
            let n = (self.line.len() / 3).min(w);
            let line = &self.line[..n * 3];
            let alpha = match a {
                Some(a) => Some(&a[..n]),
                None => None,
            };
            let dst = &mut tiles[by * bw * 64..(by + 1) * bw * 64];
            for (bx, blk) in dst.chunks_exact_mut(64).enumerate().take(n.div_ceil(4)) {
                let x0 = bx * 4;
                let cnt = (n - x0).min(4);
                let (ar, gb) = blk.split_at_mut(32);
                let (ar, gb) = (&mut ar[py * 8..py * 8 + 8], &mut gb[py * 8..py * 8 + 8]);
                let px = &line[x0 * 3..(x0 + cnt) * 3];
                match alpha {
                    Some(a) => {
                        let a = &a[x0..x0 + cnt];
                        for (k, (c, &al)) in px.chunks_exact(3).zip(a.iter()).enumerate().take(4) {
                            ar[k * 2] = al;
                            ar[k * 2 + 1] = m145_min_u8(c[0], al);
                            gb[k * 2] = m145_min_u8(c[1], al);
                            gb[k * 2 + 1] = m145_min_u8(c[2], al);
                        }
                    }
                    None => {
                        for (k, c) in px.chunks_exact(3).enumerate().take(4) {
                            ar[k * 2] = 0xFF;
                            ar[k * 2 + 1] = c[0];
                            gb[k * 2] = c[1];
                            gb[k * 2 + 1] = c[2];
                        }
                    }
                }
            }
            self.y += 1;
        }
        Some(Ok(()))
    }
}

/// WiiFlash Mission 145 (F3): `a.min(b)` without a compare-branch.
#[inline(always)]
pub fn m145_min_u8(a: u8, b: u8) -> u8 {
    let d = a as i32 - b as i32;
    (b as i32 + (d & (d >> 31))) as u8
}

/// WiiFlash Mission 95: DefineBitsLossless decoded a few rows at a time (see `crate::bitmap::WiiflashRows`). Produces
/// exactly the RGBA bytes of `m92_decode_lossless` / `m91_decode_lossless` for every image those decode without
/// falling back; anything else (zlib error, data shorter than a whole image, an unreadable palette, damage after the
/// last row) is reported with `Err(())` / `None` so the caller runs those decoders instead (same results, same errors).
/// Memory: the zlib state, one source row and the palette (at most 256 entries); no w*h buffer.
pub struct M95LosslessRows<R: std::io::BufRead> {
    dec: M144Inflate<R>,
    w: u32,
    h: u32,
    y: u32,
    /// 0 = ColorMap8, 1 = Rgb15, 2 = Rgb32
    kind: u8,
    has_alpha: bool,
    palette: Vec<Color>,
    row: Vec<u8>,
}

impl<R: std::io::BufRead> M95LosslessRows<R> {
    /// `None` when the image is empty, too large for the whole-image decoder's size check, or its palette cannot be
    /// read: the caller then uses the whole-image decoder.
    pub fn new(version: u8, format: swf::BitmapFormat, width: u16, height: u16, data: R) -> Option<Self> {
        if width == 0 || height == 0 || validate_size(width, height).is_err() {
            return None;
        }
        let has_alpha = version == 2;
        let (w, h) = (width as usize, height as usize);
        let mut dec = M144Inflate::try_new(data)?;
        let (kind, row_len, palette) = match format {
            swf::BitmapFormat::ColorMap8 { num_colors } => {
                let es = if has_alpha { 4 } else { 3 };
                let mut p = vec![0u8; (num_colors as usize + 1) * es];
                dec.read_exact(&mut p).ok()?;
                let pal = p
                    .chunks_exact(es)
                    .map(|c| Color { r: c[0], g: c[1], b: c[2], a: if has_alpha { c[3] } else { u8::MAX } })
                    .collect();
                (0u8, (w + 3) & !3, pal)
            }
            swf::BitmapFormat::Rgb15 => (1u8, ((w + 1) & !1) * 2, Vec::new()),
            swf::BitmapFormat::Rgb32 => (2u8, w * 4, Vec::new()),
        };
        Some(Self { dec, w: width as u32, h: height as u32, y: 0, kind, has_alpha, palette, row: vec![0u8; row_len] })
    }
}

impl<R: std::io::BufRead> crate::bitmap::WiiflashRows for M95LosslessRows<R> {
    fn width(&self) -> u32 {
        self.w
    }
    fn height(&self) -> u32 {
        self.h
    }
    fn next_rows(&mut self, out: &mut [u8]) -> Result<(), ()> {
        let w = self.w as usize;
        for o in out.chunks_exact_mut(w * 4) {
            if self.y >= self.h {
                return Err(());
            }
            self.dec.read_exact(&mut self.row).map_err(|_| ())?;
            match self.kind {
                0 => {
                    let missing = if self.has_alpha { Color::TRANSPARENT } else { Color::BLACK };
                    for (x, px) in o.chunks_exact_mut(4).enumerate() {
                        let c = self.palette.get(self.row[x] as usize).copied().unwrap_or(missing);
                        px.copy_from_slice(&[c.r, c.g, c.b, c.a]);
                    }
                }
                1 => {
                    let rgb5 = |c: u16, shift: u16| ((((c >> shift) & 0x1F) * 255 + 15) / 31) as u8;
                    for (x, px) in o.chunks_exact_mut(4).enumerate() {
                        let c = u16::from_be_bytes([self.row[x * 2], self.row[x * 2 + 1]]);
                        px.copy_from_slice(&[rgb5(c, 10), rgb5(c, 5), rgb5(c, 0), u8::MAX]);
                    }
                }
                _ => {
                    for (s, px) in self.row.chunks_exact(4).zip(o.chunks_exact_mut(4)) {
                        px.copy_from_slice(&[s[1], s[2], s[3], if self.has_alpha { s[0] } else { u8::MAX }]);
                    }
                }
            }
            self.y += 1;
        }
        if self.y == self.h {
            // The whole-image decoders inflate to the end of the stream: a damaged tail (checksum) is their error too.
            let mut sink = [0u8; 256];
            loop {
                match self.dec.read(&mut sink) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => return Err(()),
                }
            }
        }
        Ok(())
    }
}

/// WiiFlash Mission 92: the bytes of the M91 `decode_define_bits_lossless` with one heap buffer instead of up to
/// three. M91 inflated into an empty Vec (doubling reallocs 256K -> 512K -> 1M ... plus a shrink copy), then built the
/// RGBA output in a second w*h*4 Vec while the inflated data was still alive. Here the zlib stream is inflated straight
/// into a Vec reserved at max(w*h*4, expected inflated size), and palette (ColorMap8) or RGB15 pixels are expanded to
/// RGBA inside it from the last pixel to the first. That order is safe: pixel k is read before its 4 output bytes
/// [4k, 4k+4) are written, and every source byte still unread (pixels j < k) lies below 4k, because a source row is at
/// most w+3 bytes (8-bit, padded to 4) or 2(w+1) bytes (16-bit, padded to an even width) and the palette is copied out
/// and the index data moved to offset 0 first. Inflated data shorter than the M91 code reads (where M91 would index out
/// of bounds) re-runs the M91 code, so behaviour there is unchanged too.
pub fn m92_decode_lossless(swf_tag: &swf::DefineBitsLossless) -> Result<Bitmap<'static>, Error> {
    use std::sync::atomic::Ordering::Relaxed;
    let has_alpha = swf_tag.version == 2;
    let (w, h) = (swf_tag.width as usize, swf_tag.height as usize);
    let n4 = w * h * 4;
    let (src_len, pal_len) = match swf_tag.format {
        swf::BitmapFormat::Rgb32 => (n4, 0),
        swf::BitmapFormat::Rgb15 => {
            validate_size(swf_tag.width, swf_tag.height)?;
            (((w + 1) & !1) * 2 * h, 0)
        }
        swf::BitmapFormat::ColorMap8 { num_colors } => {
            if validate_size(swf_tag.width, swf_tag.height).is_err() {
                return m91_decode_lossless(swf_tag); // same result and error order as M91
            }
            let pal = (num_colors as usize + 1) * if has_alpha { 4 } else { 3 };
            (pal + ((w + 3) & !3) * h, pal)
        }
    };
    let mut buf: Vec<u8> = Vec::new();
    if buf.try_reserve_exact(n4.max(src_len)).is_err() {
        if WIIFLASH_M95_NO_M91_ON_REFUSAL.load(Relaxed) && M95_MUST.load(Relaxed) {
            // Mission 95, last attempt (the caller already released what it could): a must-succeed reservation of the
            // same size; a refusal here is the out-of-memory FATAL screen, as before M95, without the M91 peak.
            buf.reserve_exact(n4.max(src_len));
        } else if WIIFLASH_M95_NO_M91_ON_REFUSAL.load(Relaxed) {
            // Mission 95: the M91 decoder needs MORE memory (growing inflate buffer + a second w*h*4 buffer, the
            // second one infallible: the M94 Super Smash Flash FATAL). Report the refusal; the caller may free memory
            // and try again (see M95_MEMORY_REFUSED).
            m95_direct_stats::REFUSED.fetch_add(1, Relaxed);
            return Err(Error::Unimplemented(std::borrow::Cow::Borrowed(M95_MEMORY_REFUSED)));
        } else {
            m92_lossless_stats::FALLBACK.fetch_add(1, Relaxed);
            return m91_decode_lossless(swf_tag);
        }
    }
    let Some(mut decoder) = M144Inflate::try_new(&swf_tag.data[..]) else {
        return Err(Error::Unimplemented(std::borrow::Cow::Borrowed(M95_MEMORY_REFUSED)));
    };
    decoder.read_to_end(&mut buf).map_err(Error::InvalidZlibCompression)?;
    if buf.len() < src_len && !matches!(swf_tag.format, swf::BitmapFormat::Rgb32) {
        drop(buf);
        m92_lossless_stats::FALLBACK.fetch_add(1, Relaxed);
        return m91_decode_lossless(swf_tag);
    }
    match swf_tag.format {
        swf::BitmapFormat::Rgb32 => {
            // M91: the inflated bytes (any length) rotated per whole 4-byte chunk
            for rgba in buf.as_chunks_mut::<4>().0 {
                rgba.rotate_left(1);
                if !has_alpha {
                    rgba[3] = u8::MAX;
                }
            }
            buf.shrink_to_fit();
        }
        swf::BitmapFormat::Rgb15 => {
            let pw = (w + 1) & !1;
            if buf.len() < n4 {
                buf.resize(n4, 0);
            }
            let rgb5 = |c: u16, shift: u16| (((c >> shift) & 0x1F) * 255 + 15) / 31;
            for y in (0..h).rev() {
                for x in (0..w).rev() {
                    let i = (y * pw + x) * 2;
                    let c = u16::from_be_bytes([buf[i], buf[i + 1]]);
                    let o = (y * w + x) * 4;
                    buf[o..o + 4].copy_from_slice(&[rgb5(c, 10) as u8, rgb5(c, 5) as u8, rgb5(c, 0) as u8, u8::MAX]);
                }
            }
            buf.truncate(n4);
            buf.shrink_to_fit();
        }
        swf::BitmapFormat::ColorMap8 { num_colors } => {
            let mut palette = Vec::with_capacity(num_colors as usize + 1);
            let mut i = 0;
            for _ in 0..=num_colors {
                let a = if has_alpha { buf[i + 3] } else { u8::MAX };
                palette.push(Color { r: buf[i], g: buf[i + 1], b: buf[i + 2], a });
                i += if has_alpha { 4 } else { 3 };
            }
            let pw = (w + 3) & !3;
            buf.copy_within(pal_len..src_len, 0);
            if buf.len() < n4 {
                buf.resize(n4, 0);
            }
            let missing = if has_alpha { Color::TRANSPARENT } else { Color::BLACK };
            for y in (0..h).rev() {
                for x in (0..w).rev() {
                    let c = palette.get(buf[y * pw + x] as usize).copied().unwrap_or(missing);
                    let o = (y * w + x) * 4;
                    buf[o..o + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
                }
            }
            buf.truncate(n4);
            buf.shrink_to_fit();
        }
    }
    m92_lossless_stats::IN_PLACE.fetch_add(1, Relaxed);
    m92_lossless_stats::KIB.fetch_add((buf.len() / 1024) as u32, Relaxed);
    m92_lossless_stats::LARGEST.fetch_max(buf.len().min(u32::MAX as usize) as u32, Relaxed);
    Ok(Bitmap::new(swf_tag.width.into(), swf_tag.height.into(), BitmapFormat::Rgba, buf))
}

pub fn decode_define_bits_lossless(
    swf_tag: &swf::DefineBitsLossless,
) -> Result<Bitmap<'static>, Error> {
    if WIIFLASH_M92_LOSSLESS.load(std::sync::atomic::Ordering::Relaxed) {
        return m92_decode_lossless(swf_tag);
    }
    m91_decode_lossless(swf_tag)
}

/// The M91 (upstream Ruffle) lossless decoder, unchanged.
pub fn m91_decode_lossless(
    swf_tag: &swf::DefineBitsLossless,
) -> Result<Bitmap<'static>, Error> {
    // Decompress the image data (DEFLATE compression).
    let mut decoded_data = decompress_zlib(&swf_tag.data)?;

    let has_alpha = swf_tag.version == 2;

    // Swizzle/de-palettize the bitmap.
    let out_data = match swf_tag.format {
        swf::BitmapFormat::Rgb15 => {
            let padded_width = (swf_tag.width + 0b1) & !0b1;
            validate_size(swf_tag.width, swf_tag.height)?;
            let mut out_data =
                Vec::with_capacity(swf_tag.width as usize * swf_tag.height as usize * 4);
            let mut i = 0;
            for _ in 0..swf_tag.height {
                for _ in 0..swf_tag.width {
                    let compressed = u16::from_be_bytes([decoded_data[i], decoded_data[i + 1]]);
                    let rgb5_component = |shift: u16| {
                        let component = (compressed >> shift) & 0x1F;
                        ((component * 255 + 15) / 31) as u8
                    };
                    out_data.extend([
                        rgb5_component(10),
                        rgb5_component(5),
                        rgb5_component(0),
                        u8::MAX,
                    ]);
                    i += 2;
                }
                i += (padded_width - swf_tag.width) as usize * 2;
            }
            out_data
        }
        swf::BitmapFormat::Rgb32 => {
            for rgba in decoded_data.as_chunks_mut::<4>().0 {
                rgba.rotate_left(1);
                if !has_alpha {
                    rgba[3] = u8::MAX;
                }
            }
            decoded_data
        }
        swf::BitmapFormat::ColorMap8 { num_colors } => {
            let mut i = 0;
            let padded_width = (swf_tag.width + 0b11) & !0b11;

            let mut palette = Vec::with_capacity(num_colors as usize + 1);
            for _ in 0..=num_colors {
                let a = if has_alpha {
                    decoded_data[i + 3]
                } else {
                    u8::MAX
                };
                palette.push(Color {
                    r: decoded_data[i],
                    g: decoded_data[i + 1],
                    b: decoded_data[i + 2],
                    a,
                });
                i += if has_alpha { 4 } else { 3 };
            }

            validate_size(swf_tag.width, swf_tag.height)?;
            let mut out_data =
                Vec::with_capacity(swf_tag.width as usize * swf_tag.height as usize * 4);
            for _ in 0..swf_tag.height {
                for _ in 0..swf_tag.width {
                    let entry = decoded_data[i] as usize;
                    let color = palette.get(entry).copied().unwrap_or(if has_alpha {
                        Color::TRANSPARENT
                    } else {
                        Color::BLACK
                    });
                    out_data.extend([color.r, color.g, color.b, color.a]);
                    i += 1;
                }
                i += (padded_width - swf_tag.width) as usize;
            }
            out_data
        }
    };

    Ok(Bitmap::new(
        swf_tag.width.into(),
        swf_tag.height.into(),
        BitmapFormat::Rgba,
        out_data,
    ))
}


/// WiiFlash Mission 142 (E5): PNG images refused because the decoder's working buffer could not be reserved.
pub static WIIFLASH_M142_PNG_ADMIT_REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// WiiFlash Mission 142 (E5): the png crate (0.18.1) allocates its unfiltering buffer infallibly in `read_info`
/// (up to 128 KiB at once, growing towards ~2x that while it decodes; fault injection, Escape #7 with a 64 KiB largest
/// block: FATAL 131072 B in UnfilteringBuffer::new). Before any png decoder is made, one block of that working size
/// is reserved fallibly and released (the next requests of the same size reuse it: single-threaded decode). Refused
/// = Err(TooLarge) without touching the png crate: the caller's existing refused-bitmap path (deferred, retried after
/// the memory step) instead of the FATAL screen. Not a guarantee for every later allocation, a check of the largest.
/// Non-PNG data or a short header: Ok (the png crate reports its own error as before).
fn wiiflash_png_admit(data: &[u8]) -> Result<(), Error> {
    if data.len() < 33 || &data[12..16] != b"IHDR" {
        return Ok(());
    }
    let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]) as usize;
    let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]) as usize;
    let depth = (data[24] as usize).max(1);
    let ch = match data[25] {
        2 => 3,
        4 => 2,
        6 => 4,
        _ => 1,
    };
    // png 0.18.1 UnfilteringBuffer: raw row = filter byte + packed samples; capacity min(row * min(h, 128), 128 KiB),
    // shift-back limit max(4 rows, 128 KiB), growth 8 KiB; the stream never holds more than the whole raw image
    let row = w.saturating_mul(ch).saturating_mul(depth).div_ceil(8).saturating_add(1);
    let shift = row.saturating_mul(4).max(128 * 1024);
    let need = row.saturating_mul(h).min(shift.saturating_mul(2)).saturating_add(8 * 1024);
    let mut probe: Vec<u8> = Vec::new();
    // WiiFlash Mission 143 (F): plus, held at the same time, fdeflate's decoder tables (Decompressor::new: 4096 + 512
    // u32 = 18 KiB, allocated infallibly while the unfiltering buffer is live)
    let mut tables: Vec<u8> = Vec::new();
    if probe.try_reserve_exact(need).is_err() || tables.try_reserve_exact(18 * 1024).is_err() {
        WIIFLASH_M142_PNG_ADMIT_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(Error::TooLarge);
    }
    Ok(())
}

/// WiiFlash Mission 149 (B1): whether `decode_png` would give a transparent bitmap (Rgba: an alpha channel, or a palette
/// / grey tRNS chunk expanded by `normalize_to_color8`), read from the header only. None = not readable (the caller
/// decodes as before).
pub fn wiiflash_png_transparent(data: &[u8]) -> Option<bool> {
    use png::{ColorType, Transformations};
    wiiflash_png_admit(data).ok()?;
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(Transformations::normalize_to_color8());
    let reader = decoder.read_info().ok()?;
    Some(matches!(reader.output_color_type().0, ColorType::Rgba | ColorType::GrayscaleAlpha))
}

fn decode_png_dimensions(data: &[u8]) -> Result<(u32, u32), Error> {
    use png::Transformations;
    wiiflash_png_admit(data)?; // WiiFlash Mission 142 (E5)

    let mut decoder = png::Decoder::new(Cursor::new(data));
    // Normalize output to 8-bit grayscale or RGB.
    // Ideally we'd want to normalize to 8-bit RGB only, but seems like the `png` crate provides no such a feature.
    decoder.set_transformations(Transformations::normalize_to_color8());
    let reader = decoder.read_info()?;
    Ok((reader.info().width, reader.info().height))
}

/// Decodes the bitmap data in DefineBitsLossless tag into RGBA.
/// DefineBitsLossless is Zlib encoded pixel data (similar to PNG), possibly
/// palletized.
fn decode_png(data: &[u8]) -> Result<Bitmap<'static>, Error> {
    use png::{ColorType, Transformations};
    wiiflash_png_admit(data)?; // WiiFlash Mission 142 (E5)

    let mut decoder = png::Decoder::new(Cursor::new(data));
    // Normalize output to 8-bit grayscale or RGB.
    // Ideally we'd want to normalize to 8-bit RGB only, but seems like the `png` crate provides no such a feature.
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;

    // WiiFlash Mission 155.2 (H): a refused picture is the caller's "not decoded" case, as in wiiflash_png_admit
    let mut data = Vec::new();
    let size = reader.output_buffer_size().ok_or(Error::TooLarge)?;
    data.try_reserve_exact(size).map_err(|_| Error::TooLarge)?;
    data.resize(size, 0);
    let info = match reader.next_frame(&mut data) {
        Ok(info) => info,
        Err(e) => {
            if let DecodingError::Format(_) = e {
                // PNG is malformed, however we don't want to panic here
                // we just return an empty bitmap.
                tracing::warn!("Malformed PNG: {:?}", e);
                return Ok(Bitmap::new(
                    reader.info().width,
                    reader.info().height,
                    BitmapFormat::Rgba,
                    vec![],
                ));
            } else {
                return Err(Error::InvalidPng(e));
            }
        }
    };

    let (format, data) = match info.color_type {
        ColorType::Rgb => (BitmapFormat::Rgb, data),
        ColorType::Rgba => {
            // In contrast to DefineBitsLossless tags, PNGs embedded in a DefineBitsJPEG tag will not have
            // premultiplied alpha and need to be converted before sending to the renderer.
            premultiply_alpha_rgba(&mut data);
            (BitmapFormat::Rgba, data)
        }
        ColorType::Grayscale => {
            let mut out: Vec<u8> = Vec::new();
            out.try_reserve_exact(data.len() * 3).map_err(|_| Error::TooLarge)?;
            out.extend(data.into_iter().flat_map(|v| [v, v, v]));
            (BitmapFormat::Rgb, out)
        }
        ColorType::GrayscaleAlpha => {
            (
                BitmapFormat::Rgba,
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .flat_map(|pixel| {
                        // Pre-multiply alpha.
                        let a = pixel[1];
                        let v = (u16::from(pixel[0]) * u16::from(a) / 255) as u8;
                        [v, v, v, a]
                    })
                    .collect(),
            )
        }
        ColorType::Indexed => {
            // Shouldn't get here because of `normalize_to_color8` transformation above.
            unreachable!("Unexpected PNG ColorType::Indexed");
        }
    };

    Ok(Bitmap::new(info.width, info.height, format, data))
}

fn decode_gif_dimensions(data: &[u8]) -> Result<(u16, u16), Error> {
    let mut decode_options = gif::DecodeOptions::new();
    decode_options.set_color_output(gif::ColorOutput::RGBA);
    let reader = decode_options.read_info(data)?;
    Ok((reader.width(), reader.height()))
}

/// Decodes the bitmap data in DefineBitsLossless tag into RGBA.
/// DefineBitsLossless is Zlib encoded pixel data (similar to PNG), possibly
/// palletized.
fn decode_gif(data: &[u8]) -> Result<Bitmap<'static>, Error> {
    let mut decode_options = gif::DecodeOptions::new();
    decode_options.set_color_output(gif::ColorOutput::RGBA);
    let mut reader = decode_options.read_info(data)?;
    let frame = reader.read_next_frame()?.ok_or(Error::EmptyGif)?;
    // GIFs embedded in a DefineBitsJPEG tag will not have premultiplied alpha and need to be converted before sending to the renderer.
    let mut data = frame.buffer.to_vec();
    premultiply_alpha_rgba(&mut data);

    Ok(Bitmap::new(
        frame.width.into(),
        frame.height.into(),
        BitmapFormat::Rgba,
        data,
    ))
}

#[cfg(feature = "jpegxr")]
fn decode_jpegxr(data: &[u8]) -> Result<Bitmap<'static>, Error> {
    // TODO: Could this be unified with 'core/src/avm2/globals/flash/display3D/textures/atf_jpegxr'?

    let mut decoder =
        jpegxr::ImageDecode::with_reader(Cursor::new(data)).map_err(Error::InvalidJpegXr)?;

    let pixel_format = decoder.get_pixel_format().map_err(Error::InvalidJpegXr)?;

    let (jpeg_width, jpeg_height) = decoder.get_size().map_err(Error::InvalidJpegXr)?;
    let jpeg_width = jpeg_width as u32;
    let jpeg_height = jpeg_height as u32;

    let info = jpegxr::PixelInfo::from_format(pixel_format);
    let stride = jpeg_width as usize * info.bits_per_pixel() / 8;
    let size = stride * jpeg_height as usize;

    // We convert the result to a TIFF - this makes the jpegxr library handle
    // all of the weird JPEG-XR alpha formats for us. We can then use the normal
    // `image` crate to decode the TIFF to an rgba array.
    let mut bmp_buffer = vec![0; size];
    decoder
        .convert_to_tiff(&mut Cursor::new(&mut bmp_buffer))
        .map_err(Error::InvalidJpegXr)?;

    let image_reader =
        image::ImageReader::with_format(Cursor::new(bmp_buffer), image::ImageFormat::Tiff);

    let data = image_reader
        .decode()
        .map_err(Error::MalformedTiffFromJpegXr)?
        .to_rgba8()
        .into_vec();

    Ok(Bitmap::new(
        jpeg_width,
        jpeg_height,
        BitmapFormat::Rgba,
        data,
    ))
}

#[cfg(not(feature = "jpegxr"))]
fn decode_jpegxr(_: &[u8]) -> Result<Bitmap<'static>, Error> {
    Err(Error::Unimplemented("JPEG-XR decoding not compiled".into()))
}

#[cfg(feature = "jpegxr")]
fn decode_jpegxr_dimensions(data: &[u8]) -> Result<(u16, u16), Error> {
    let (jpeg_width, jpeg_height) = jpegxr::ImageDecode::with_reader(Cursor::new(data))
        .map_err(Error::InvalidJpegXr)?
        .get_size()
        .map_err(Error::InvalidJpegXr)?;

    Ok((jpeg_width as u16, jpeg_height as u16))
}

#[cfg(not(feature = "jpegxr"))]
fn decode_jpegxr_dimensions(_: &[u8]) -> Result<(u16, u16), Error> {
    Err(Error::Unimplemented("JPEG-XR decoding not compiled".into()))
}

/// Converts standard RBGA to premultiplied alpha.
fn premultiply_alpha_rgba(rgba: &mut [u8]) {
    rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|rgba| {
        let a = f32::from(rgba[3]) / 255.0;
        rgba[0] = (f32::from(rgba[0]) * a) as u8;
        rgba[1] = (f32::from(rgba[1]) * a) as u8;
        rgba[2] = (f32::from(rgba[2]) * a) as u8;
    })
}

/// Converts premultiplied RBGA to unmultipled RGBA.
pub fn unmultiply_alpha_rgba(rgba: &mut [u8]) {
    rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|rgba| {
        let a = rgba[3];
        if a > 0 {
            let a = f32::from(a) / 255.0;
            rgba[0] = (f32::from(rgba[0]) / a) as u8;
            rgba[1] = (f32::from(rgba[1]) / a) as u8;
            rgba[2] = (f32::from(rgba[2]) / a) as u8;
        }
    })
}

/// Decodes zlib-compressed data.
/// WiiFlash Mission 49: `decompress_zlib` with the output buffer sized for the expected length up front, so a plane
/// of the expected size is inflated without growth by doubling. Same bytes, same errors.
fn decompress_zlib_sized(data: &[u8], expected: usize) -> Result<Vec<u8>, Error> {
    // WiiFlash Mission 144 (E3): fallible (the whole-image JPEG3 path inflated the alpha plane infallibly: PC E4c, the
    // T-Rex's 853x542 jump frames with 462,326 B refused = the physical beta 1.43 fatal). The caller's decode fails;
    // the GX backend counts a rebuild failure and retries later (M99), as for every other refused decode.
    let mut out_data = Vec::new();
    if out_data.try_reserve_exact(expected).is_err() {
        m144_alpha_stats::REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        m144_alpha_stats::DECODE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(Error::Unimplemented("WiiFlash Mission 144: zlib output refused for memory".into()));
    }
    let Some(mut decoder) = M144Inflate::try_new(data) else {
        m144_alpha_stats::REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        m144_alpha_stats::DECODE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Err(Error::Unimplemented("WiiFlash Mission 144: zlib state refused for memory".into()));
    };
    decoder
        .read_to_end(&mut out_data)
        .map_err(Error::InvalidZlibCompression)?;
    out_data.shrink_to_fit();
    Ok(out_data)
}

fn decompress_zlib(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out_data = Vec::new();
    let Some(mut decoder) = M144Inflate::try_new(data) else {
        return Err(Error::Unimplemented("WiiFlash Mission 144: zlib state refused for memory".into()));
    };
    decoder
        .read_to_end(&mut out_data)
        .map_err(Error::InvalidZlibCompression)?;
    out_data.shrink_to_fit();
    Ok(out_data)
}
// WiiFlash Mission 142 (E3): the PNG row decoder's equality test is in the player crate (src/m142.rs; this crate's
// own test build needs dev-dependencies that are not in the offline set).

#[cfg(test)]
mod wiiflash_m145_tests {
    #[test]
    fn m145_min_u8_exact() {
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                assert_eq!(super::m145_min_u8(a, b), a.min(b));
            }
        }
    }
}
