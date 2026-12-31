use std::cell::OnceCell;

use crate::backend::audio::SoundHandle;
use crate::binary_data::BinaryData;
use crate::display_object::{
    Avm1Button, Avm2Button, BitmapClass, EditText, Graphic, MorphShape, MovieClip, Text, Video,
};
use crate::font::Font;
use gc_arena::barrier::unlock;
use gc_arena::lock::Lock;
use gc_arena::{Collect, Gc, Mutation};
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::{Bitmap as RenderBitmap, BitmapHandle, BitmapSize};
use ruffle_render::error::Error as RenderError;
use swf::DefineBitsLossless;

#[derive(Copy, Clone, Collect, Debug)]
#[collect(no_drop)]
pub enum Character<'gc> {
    EditText(EditText<'gc>),
    Graphic(Graphic<'gc>),
    MovieClip(MovieClip<'gc>),
    Bitmap(Gc<'gc, BitmapCharacter<'gc>>),
    Avm1Button(Avm1Button<'gc>),
    Avm2Button(Avm2Button<'gc>),
    Font(Font<'gc>),
    MorphShape(MorphShape<'gc>),
    Text(Text<'gc>),
    Sound(#[collect(require_static)] SoundHandle),
    Video(Video<'gc>),
    BinaryData(Gc<'gc, BinaryData>),
}

#[derive(Collect, Debug)]
#[collect(no_drop)]
pub struct BitmapCharacter<'gc> {
    #[collect(require_static)]
    compressed: CompressedBitmap,
    /// A lazily constructed GPU handle, used when performing fills with this bitmap
    #[collect(require_static)]
    handle: OnceCell<BitmapHandle>,
    /// The bitmap class set by `SymbolClass` - this is used when we instantaite
    /// a `Bitmap` displayobject.
    avm2_class: Lock<BitmapClass<'gc>>,
    /// WiiFlash Mission 146 (E4): content key (SHA-256 of the defining SWF's body + character id + key version) when
    /// the SWF was hashed: the renderer may keep this image's exact texture code beyond this load (see
    /// `RenderBackend::wiiflash_set_bitmap_content_key`).
    #[collect(require_static)]
    wiiflash_key: Option<[u8; 36]>,
}

impl<'gc> BitmapCharacter<'gc> {
    pub fn new(compressed: CompressedBitmap) -> Self {
        Self {
            compressed,
            handle: OnceCell::default(),
            avm2_class: Lock::new(BitmapClass::NoSubclass),
            wiiflash_key: None,
        }
    }

    /// Mission 146 (E4): `new` with a content key.
    pub fn wiiflash_keyed(compressed: CompressedBitmap, key: Option<[u8; 36]>) -> Self {
        Self { wiiflash_key: key, ..Self::new(compressed) }
    }

    pub fn compressed(&self) -> &CompressedBitmap {
        &self.compressed
    }

    pub fn avm2_class(&self) -> BitmapClass<'gc> {
        self.avm2_class.get()
    }

    pub fn set_avm2_class(this: Gc<'gc, Self>, bitmap_class: BitmapClass<'gc>, mc: &Mutation<'gc>) {
        unlock!(Gc::write(mc, this), Self, avm2_class).set(bitmap_class);
    }

    pub fn bitmap_handle(
        &self,
        backend: &mut dyn RenderBackend,
    ) -> Result<BitmapHandle, RenderError> {
        // FIXME - use `OnceCell::get_or_try_init` when stabilized.
        if let Some(handle) = self.handle.get() {
            return Ok(handle.clone());
        }
        // WiiFlash Mission 102: a texture refused for memory does not lose the bitmap: a deferred handle (no texture yet,
        // rebuilt from the same source at a later draw) takes its place when the bytes are zero-copy (exact source).
        let m102 = crate::wiiflash_profile::m102_deferred()
            && crate::wiiflash_profile::m94_bitmap_sources()
            && self.compressed.wiiflash_zero_copy();
        // WiiFlash Mission 103: with an exact source, no texture is made at registration at all: the deferred handle is
        // built by the renderer at the first draw that can be seen (a bitmap never drawn visibly never gets a texture).
        let lazy = if m102 && crate::wiiflash_profile::M103_LAZY_ON.load(std::sync::atomic::Ordering::Relaxed) {
            let s = self.compressed.size();
            backend.wiiflash_register_deferred(s.width.into(), s.height.into())
        } else {
            None
        };
        if lazy.is_some() {
            crate::wiiflash_profile::M103_LAZY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // WiiFlash Mission 95: a lossless bitmap goes straight from its rows into the texture when the backend can
        // (no whole RGBA image: the M94 Super Smash Flash FATAL needed 3.2 MB for it on top of the 3.2 MB texture).
        // Mission 118 (R4): a media marker is read from the card first (held for this registration only)
        let m118_real = match &self.compressed {
            CompressedBitmap::Lossless(l) if lazy.is_none() => l.data.wiiflash_real().ok(),
            _ => None,
        };
        let direct = if lazy.is_none() && ruffle_render::utils::WIIFLASH_M95_DIRECT.load(std::sync::atomic::Ordering::Relaxed)
            && let CompressedBitmap::Lossless(l) = &self.compressed
            && let Some(real) = m118_real.as_deref()
            && let Some(mut rows) = ruffle_render::utils::M95LosslessRows::new(l.version, l.format, l.width, l.height, real)
        {
            let _tag = crate::memtag::scope(crate::memtag::TEXTURE);
            let r = backend.wiiflash_register_rows_immutable(&mut rows); // Mission 137: character bitmap
            if r.is_none() {
                ruffle_render::utils::m95_direct_stats::FALLBACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            r
        } else {
            None
        };
        let m102_defer = |backend: &mut dyn RenderBackend, e: RenderError| -> Result<BitmapHandle, RenderError> {
            if m102 && e.to_string().contains("GX texture allocation failed") {
                let s = self.compressed.size();
                if let Some(h) = backend.wiiflash_register_deferred(s.width.into(), s.height.into()) {
                    crate::wiiflash_profile::M102_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Ok(h);
                }
            }
            Err(e)
        };
        let new_handle = if let Some(h) = lazy { h } else { match direct {
            Some(r) => {
                let h = match r {
                    Ok(h) => h,
                    Err(e) => m102_defer(backend, e)?,
                };
                ruffle_render::utils::m95_direct_stats::DIRECT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let s = self.compressed.size();
                crate::memtag::counters::add(&crate::memtag::counters::BITMAP_DECODES, 1);
                crate::memtag::counters::add(&crate::memtag::counters::BITMAP_DECODE_BYTES, s.width as usize * s.height as usize * 4);
                h
            }
            None => {
                // Mission 137 (A2): a whole decode still refused after the renderer released memory becomes a deferred
                // handle (built at a later draw from the exact source) instead of the must-succeed decode (FATAL).
                let decoded = if m102 && ruffle_render::utils::WIIFLASH_M137_DEFER_DECODE.load(std::sync::atomic::Ordering::Relaxed) {
                    match self.compressed.wiiflash_decode_soft(backend) {
                        Err(e) if ruffle_render::utils::m95_is_refusal(&e) => {
                            let s = self.compressed.size();
                            match backend.wiiflash_register_deferred(s.width.into(), s.height.into()) {
                                Some(h) => {
                                    ruffle_render::utils::m137_stats::DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    crate::wiiflash_profile::M102_DEFERRED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    return self.m137_finish(backend, h);
                                }
                                None => {
                                    ruffle_render::utils::m137_stats::MUST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    ruffle_render::utils::m95_must(|| self.compressed.wiiflash_decode_once())?
                                }
                            }
                        }
                        r => r?,
                    }
                } else {
                    self.compressed.wiiflash_decode_recovering(backend)?
                };
                crate::memtag::counters::add(&crate::memtag::counters::BITMAP_DECODES, 1);
                crate::memtag::counters::add(
                    &crate::memtag::counters::BITMAP_DECODE_BYTES,
                    decoded.width() as usize * decoded.height() as usize * 4,
                );
                let _tag = crate::memtag::scope(crate::memtag::TEXTURE);
                match backend.register_bitmap(decoded) {
                    Ok(h) => h,
                    Err(e) => m102_defer(backend, e)?,
                }
            }
        } };
        self.m137_finish(backend, new_handle)
    }

    /// Mission 137: the end of a registration (rebuild sources, handle kept), shared by the deferred path (A2).
    fn m137_finish(&self, backend: &mut dyn RenderBackend, new_handle: BitmapHandle) -> Result<BitmapHandle, RenderError> {
        // WiiFlash Mission 94: a texture made from bytes inside the movie data can be rebuilt from them (same decode),
        // so the backend may release it while it is idle. Owned (copied) bytes are not given: no second copy is made.
        if crate::wiiflash_profile::m94_bitmap_sources() && self.compressed.wiiflash_zero_copy() {
            let c = self.compressed.clone();
            // Mission 95: a refused rebuild decode fails that rebuild (the draw is skipped and tried again) instead of
            // the must-succeed last attempt.
            backend.wiiflash_set_bitmap_source(&new_handle, Box::new(move || c.wiiflash_decode_once().ok()));
            if let CompressedBitmap::Lossless(l) = &self.compressed {
                let l = l.clone();
                backend.wiiflash_set_bitmap_rows_source(&new_handle, Box::new(move || {
                    // Mission 118 (R4): a media marker is read from the card for this rebuild
                    let bytes = l.data.wiiflash_real_owned()?;
                    ruffle_render::utils::M95LosslessRows::new(l.version, l.format, l.width, l.height, std::io::Cursor::new(M95Bytes(bytes)))
                        .map(|r| Box::new(r) as Box<dyn ruffle_render::bitmap::WiiflashRows>)
                }));
            }
            // Mission 133 (M5): a JPEG's texture is built from rows too (no RGB24 + RGBA whole images: JFC's 2400x750
            // JPEG3 arena backgrounds needed ~14 MB at once for a texture downscaled to 1024 wide).
            if let CompressedBitmap::Jpeg { data, alpha, .. } = &self.compressed
                && ruffle_render::utils::WIIFLASH_M133_JPEG_ROWS.load(std::sync::atomic::Ordering::Relaxed)
            {
                let (data, alpha) = (data.clone(), alpha.clone());
                // Mission 142 (D3): shared by this bitmap's sources (see M133JpegRows::new_owned)
                let no_stream = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                // Mission 144 (E3): the alpha channel's one-time size check, shared by this bitmap's sources
                let alpha_state = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(ruffle_render::utils::M144_ALPHA_UNKNOWN));
                backend.wiiflash_set_bitmap_rows_source(&new_handle, Box::new(move || {
                    let _tag = crate::memtag::scope(crate::memtag::BITMAP_DECODE);
                    if ruffle_render::utils::WIIFLASH_M142_JPEG_STREAM.load(std::sync::atomic::Ordering::Relaxed)
                        && ruffle_render::utils::WIIFLASH_M144_ALPHA_STREAM.load(std::sync::atomic::Ordering::Relaxed)
                    {
                        // Mission 144 (E3): the alpha bytes are owned too (a cheap clone of the movie reference; a card
                        // copy is moved), so the alpha channel is inflated row by row with the JPEG rows
                        let owner: std::sync::Arc<dyn AsRef<[u8]>> = std::sync::Arc::new(M95Bytes(data.wiiflash_real_owned()?));
                        let a: Option<std::sync::Arc<dyn AsRef<[u8]>>> = match &alpha {
                            Some(a) => Some(std::sync::Arc::new(M95Bytes(a.wiiflash_real_owned()?))),
                            None => None,
                        };
                        return ruffle_render::utils::M133JpegRows::new_owned_m144(owner, a.map(ruffle_render::utils::M144AlphaIn::Owned),
                                                                                    no_stream.clone(), Some(&alpha_state))
                            .map(|r| Box::new(r) as Box<dyn ruffle_render::bitmap::WiiflashRows>);
                    }
                    let a = match &alpha {
                        Some(a) => Some(a.wiiflash_real().ok()?),
                        None => None,
                    };
                    if ruffle_render::utils::WIIFLASH_M142_JPEG_STREAM.load(std::sync::atomic::Ordering::Relaxed) {
                        // the bytes stay with the source (a cheap clone of the movie reference; a card copy is moved)
                        let owner: std::sync::Arc<dyn AsRef<[u8]>> = std::sync::Arc::new(M95Bytes(data.wiiflash_real_owned()?));
                        return ruffle_render::utils::M133JpegRows::new_owned(owner, a.as_deref(), no_stream.clone())
                            .map(|r| Box::new(r) as Box<dyn ruffle_render::bitmap::WiiflashRows>);
                    }
                    let d = data.wiiflash_real().ok()?;
                    ruffle_render::utils::M133JpegRows::new(&d, a.as_deref())
                        .map(|r| Box::new(r) as Box<dyn ruffle_render::bitmap::WiiflashRows>)
                }));
            }
        }
        // Mission 146 (E4): an immutable image with an exact rebuild source and a content key: the renderer may keep
        // its texture code past this load and restore it at the first build of the same image in a later load.
        if let Some(key) = self.wiiflash_key
            && crate::wiiflash_profile::m94_bitmap_sources()
            && self.compressed.wiiflash_zero_copy()
        {
            backend.wiiflash_set_bitmap_content_key(&new_handle, key);
        }
        // FIXME - do we ever want to release this handle, to avoid taking up GPU memory?
        self.handle.set(new_handle.clone()).unwrap();
        Ok(new_handle)
    }
}

/// Holds a bitmap from an SWF tag, plus the decoded width/height.
/// We avoid decompressing the image until it's actually needed - some pathological SWFS
/// like 'House' have thousands of highly-compressed (mostly empty) bitmaps, which can
/// take over 10GB of ram if we decompress them all during preloading.
#[derive(Clone, Debug)]
pub enum CompressedBitmap {
    Jpeg {
        data: AssetBytes,
        alpha: Option<AssetBytes>,
        width: u32,
        height: u32,
    },
    Lossless(LosslessBitmap),
    /// WiiFlash Mission 128 (J): the pixels live only in this (adopted) texture; read back on use.
    WiiflashGpu { handle: ruffle_render::bitmap::BitmapHandle, width: u32, height: u32 },
}

/// WiiFlash Mission 34 (from the Mission 33 prototype): the bytes of an embedded bitmap, either owned (as before) or a
/// reference into the uncompressed SWF data that the movie keeps for the whole session anyway. The referenced bytes
/// are the very bytes the copy used to be made from, so decoding is unchanged; only the duplicate is avoided.
/// Lifetime: `SwfSlice` holds an `Arc` of the SWF data, so the bytes live as long as this value, never shorter.
#[derive(Clone, Debug)]
pub enum AssetBytes {
    Owned(Vec<u8>),
    Body(crate::tag_utils::SwfSlice),
}

impl AssetBytes {
    /// References `data` in `body`'s movie data when it lies entirely inside it. Anything else (an empty slice, or
    /// bytes built elsewhere, such as JPEG data glued to JPEGTables) is copied, exactly as before.
    pub fn from_body(body: &crate::tag_utils::SwfSlice, data: &[u8]) -> Self {
        match body.exact_subslice(data) {
            Some(s) => AssetBytes::Body(s),
            None => AssetBytes::Owned(data.to_vec()),
        }
    }
}

impl AssetBytes {
    /// WiiFlash Mission 118 (R4): the real bytes: the payload itself, or (a media marker) the bytes read from the SD card.
    /// A failed read is reported as a corrupt payload.
    pub fn wiiflash_real(&self) -> Result<std::borrow::Cow<'_, [u8]>, RenderError> {
        swf::wiiflash_spill::resolve(self).map_err(|e| RenderError::InvalidZlibCompression(std::io::Error::other(e)))
    }
    /// The real bytes as `AssetBytes` (a marker becomes an owned copy; anything else is a cheap clone).
    pub fn wiiflash_real_owned(&self) -> Option<AssetBytes> {
        match swf::wiiflash_spill::resolve(self).ok()? {
            std::borrow::Cow::Owned(v) => Some(AssetBytes::Owned(v)),
            std::borrow::Cow::Borrowed(_) => Some(self.clone()),
        }
    }
}

impl std::ops::Deref for AssetBytes {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            AssetBytes::Owned(v) => v,
            AssetBytes::Body(s) => s.data(),
        }
    }
}

/// WiiFlash Mission 95: `AssetBytes` as `AsRef<[u8]>` (a `Cursor` over the movie bytes for row decoders).
pub struct M95Bytes(pub AssetBytes);
impl AsRef<[u8]> for M95Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// DefineBitsLossless without its lifetime: same fields, payload as `AssetBytes`.
#[derive(Clone, Debug)]
pub struct LosslessBitmap {
    pub version: u8,
    pub id: swf::CharacterId,
    pub format: swf::BitmapFormat,
    pub width: u16,
    pub height: u16,
    pub data: AssetBytes,
}

impl CompressedBitmap {
    /// WiiFlash Mission 94: every byte of this bitmap is a reference into the movie data (a clone copies nothing).
    pub fn wiiflash_zero_copy(&self) -> bool {
        match self {
            CompressedBitmap::Jpeg { data, alpha, .. } => {
                matches!(data, AssetBytes::Body(_)) && alpha.as_ref().is_none_or(|a| matches!(a, AssetBytes::Body(_)))
            }
            CompressedBitmap::Lossless(l) => matches!(l.data, AssetBytes::Body(_)),
            CompressedBitmap::WiiflashGpu { .. } => false,
        }
    }
    pub fn size(&self) -> BitmapSize {
        match self {
            CompressedBitmap::Jpeg { width, height, .. } => BitmapSize {
                width: *width,
                height: *height,
            },
            CompressedBitmap::Lossless(define_bits_lossless) => BitmapSize {
                width: define_bits_lossless.width.into(),
                height: define_bits_lossless.height.into(),
            },
            CompressedBitmap::WiiflashGpu { width, height, .. } => BitmapSize { width: *width, height: *height },
        }
    }
    /// WiiFlash Mission 95: `decode`; a refused whole-image reservation (lossless) is retried once with a
    /// must-succeed reservation (a refusal there is the out-of-memory FATAL, as before M95 via the M91 decoder).
    pub fn decode(&self) -> Result<RenderBitmap<'static>, RenderError> {
        match self.wiiflash_decode_once() {
            Err(e) if ruffle_render::utils::m95_is_refusal(&e) => ruffle_render::utils::m95_must(|| self.wiiflash_decode_once()),
            r => r,
        }
    }

    /// WiiFlash Mission 95: `decode` for a texture: a refused reservation first lets the renderer release idle
    /// reconstructible textures (at this point between draws), then tries again, then must succeed.
    pub fn wiiflash_decode_recovering(&self, backend: &mut dyn RenderBackend) -> Result<RenderBitmap<'static>, RenderError> {
        match self.wiiflash_decode_once() {
            Err(e) if ruffle_render::utils::m95_is_refusal(&e) => {
                let s = self.size();
                backend.wiiflash_reclaim(s.width as usize * s.height as usize * 4);
                match self.wiiflash_decode_once() {
                    Err(e) if ruffle_render::utils::m95_is_refusal(&e) => ruffle_render::utils::m95_must(|| self.wiiflash_decode_once()),
                    Ok(d) => {
                        ruffle_render::utils::m95_direct_stats::RETRY_OK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        Ok(d)
                    }
                    r => r,
                }
            }
            r => r,
        }
    }

    /// WiiFlash Mission 137 (A2): `wiiflash_decode_recovering` without the must-succeed last attempt: a reservation
    /// still refused after the renderer released what it could returns the refusal error.
    pub fn wiiflash_decode_soft(&self, backend: &mut dyn RenderBackend) -> Result<RenderBitmap<'static>, RenderError> {
        match self.wiiflash_decode_once() {
            Err(e) if ruffle_render::utils::m95_is_refusal(&e) => {
                let s = self.size();
                backend.wiiflash_reclaim(s.width as usize * s.height as usize * 4);
                let r = self.wiiflash_decode_once();
                if r.is_ok() {
                    ruffle_render::utils::m95_direct_stats::RETRY_OK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                r
            }
            r => r,
        }
    }

    /// One decode (M94 `decode`); with M95 a refused lossless reservation returns the refusal error.
    pub fn wiiflash_decode_once(&self) -> Result<RenderBitmap<'static>, RenderError> {
        let _tag = crate::memtag::scope(crate::memtag::BITMAP_DECODE);
        match self {
            CompressedBitmap::Jpeg {
                data,
                alpha,
                width: _,
                height: _,
            } => {
                // Mission 118 (R4): media markers are read from the card
                let alpha = match alpha {
                    Some(a) => Some(a.wiiflash_real()?),
                    None => None,
                };
                ruffle_render::utils::decode_define_bits_jpeg(&data.wiiflash_real()?, alpha.as_deref())
            }
            CompressedBitmap::Lossless(l) => ruffle_render::utils::decode_define_bits_lossless(&DefineBitsLossless {
                version: l.version,
                id: l.id,
                format: l.format,
                width: l.width,
                height: l.height,
                data: l.data.wiiflash_real()?,
            }),
            CompressedBitmap::WiiflashGpu { handle, width, height } => {
                // Mission 155.2 (H): refused = the decoder's "memory refused" (TooLarge), not the end of the program
                let mut v: Vec<u8> = Vec::new();
                let n = *width as usize * *height as usize * 4;
                v.try_reserve_exact(n).map_err(|_| RenderError::TooLarge)?;
                v.resize(n, 0);
                if !ruffle_render::backend::wiiflash_m128_readback(handle, *width, *height, &mut v) {
                    return Err(RenderError::Unimplemented("Mission 128: texture readback failed".into()));
                }
                Ok(RenderBitmap::new(*width, *height, ruffle_render::bitmap::BitmapFormat::Rgba, v))
            }
        }
    }
}
