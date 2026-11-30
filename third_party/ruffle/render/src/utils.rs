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

/// WiiFlash Mission 95: DefineBitsLossless decoded a few rows at a time (see `crate::bitmap::WiiflashRows`). Produces
/// exactly the RGBA bytes of `m92_decode_lossless` / `m91_decode_lossless` for every image those decode without
/// falling back; anything else (zlib error, data shorter than a whole image, an unreadable palette, damage after the
/// last row) is reported with `Err(())` / `None` so the caller runs those decoders instead (same results, same errors).
/// Memory: the zlib state, one source row and the palette (at most 256 entries); no w*h buffer.
pub struct M95LosslessRows<R: std::io::BufRead> {
    dec: flate2::bufread::ZlibDecoder<R>,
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
        let mut dec = flate2::bufread::ZlibDecoder::new(data);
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
    let mut decoder = flate2::bufread::ZlibDecoder::new(&swf_tag.data[..]);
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

fn decode_png_dimensions(data: &[u8]) -> Result<(u32, u32), Error> {
    use png::Transformations;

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

    let mut decoder = png::Decoder::new(Cursor::new(data));
    // Normalize output to 8-bit grayscale or RGB.
    // Ideally we'd want to normalize to 8-bit RGB only, but seems like the `png` crate provides no such a feature.
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;

    let mut data = vec![0; reader.output_buffer_size().ok_or(Error::TooLarge)?];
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
        ColorType::Grayscale => (
            BitmapFormat::Rgb,
            data.into_iter().flat_map(|v| [v, v, v]).collect(),
        ),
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
    let mut out_data = Vec::with_capacity(expected);
    let mut decoder = flate2::bufread::ZlibDecoder::new(data);
    decoder
        .read_to_end(&mut out_data)
        .map_err(Error::InvalidZlibCompression)?;
    out_data.shrink_to_fit();
    Ok(out_data)
}

fn decompress_zlib(data: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out_data = Vec::new();
    let mut decoder = flate2::bufread::ZlibDecoder::new(data);
    decoder
        .read_to_end(&mut out_data)
        .map_err(Error::InvalidZlibCompression)?;
    out_data.shrink_to_fit();
    Ok(out_data)
}
