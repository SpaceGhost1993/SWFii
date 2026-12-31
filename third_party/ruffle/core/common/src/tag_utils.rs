use crate::sandbox::SandboxType;

use gc_arena::{Collect, Gc, GcWeak, Mutation};
use std::fmt::{Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::sync::Arc;
use swf::{Fixed8, HeaderExt, Rectangle, Twips};
use url::Url;

pub type SwfStream<'a> = swf::read::Reader<'a>;

/// A shared pointer to a `SwfMovieData`.
#[derive(Clone, Collect, Copy, Debug)]
#[collect(no_drop)]
pub struct SwfMovie<'gc>(Gc<'gc, SwfMovieData>);

impl<'gc> SwfMovie<'gc> {
    pub fn new(mc: &Mutation<'gc>, data: SwfMovieData) -> Self {
        SwfMovie(Gc::new(mc, data))
    }

    pub fn downgrade(self) -> SwfMovieWeak<'gc> {
        SwfMovieWeak(Gc::downgrade(self.0))
    }

    /// WiiFlash Mission 120 (A2): the uncompressed SWF data for as long as the movie lives (M149: the core of a
    /// segmented body; see `wiiflash_block_data`).
    pub fn wiiflash_data(self) -> &'gc [u8] {
        Gc::as_ref(self.0).data()
    }

    /// WiiFlash Mission 149 (A): block `block` of the movie data (SwfMovieData::wiiflash_block) for as long as the movie
    /// lives.
    pub fn wiiflash_block_data(self, block: u32) -> &'gc [u8] {
        Gc::as_ref(self.0).wiiflash_block(block)
    }

    pub fn as_ptr(self) -> *const SwfMovieData {
        Gc::as_ptr(self.0)
    }

    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        std::ptr::eq(this.as_ptr(), other.as_ptr())
    }
}

impl<'gc> Deref for SwfMovie<'gc> {
    type Target = SwfMovieData;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for SwfMovie<'_> {
    fn eq(&self, other: &Self) -> bool {
        Gc::ptr_eq(self.0, other.0)
    }
}

impl Eq for SwfMovie<'_> {}

impl Hash for SwfMovie<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Gc::as_ptr(self.0).hash(state);
    }
}

/// Like `SwfMovie`, but is a weak reference.
#[derive(Clone, Collect, Copy, Debug)]
#[collect(no_drop)]
pub struct SwfMovieWeak<'gc>(GcWeak<'gc, SwfMovieData>);

impl<'gc> SwfMovieWeak<'gc> {
    pub fn upgrade(&self, mc: &Mutation<'gc>) -> Option<SwfMovie<'gc>> {
        self.0.upgrade(mc).map(SwfMovie)
    }
}

/// An open, fully parsed SWF movie ready to play back, either in a Player or a
/// MovieClip.
#[derive(Clone, Collect)]
#[collect(require_static)]
pub struct SwfMovieData {
    /// The SWF header parsed from the data stream.
    header: HeaderExt,

    /// Uncompressed SWF data.
    data: Arc<Vec<u8>>,

    /// The URL the SWF was downloaded from.
    url: String,

    /// The URL that triggered the SWF load.
    loader_url: Option<String>,

    /// Any parameters provided when loading this movie (also known as 'flashvars'),
    /// as a list of key-value pairs.
    parameters: Vec<(String, String)>,

    /// The suggest encoding for this SWF.
    encoding: &'static swf::Encoding,

    /// The compressed length of the entire datastream
    compressed_len: usize,

    /// Whether this SwfMovieData actually represents a loaded movie or fills in for
    /// something else, like an loaded image, filler movie, or error state.
    is_movie: bool,

    /// Whether this movie should be interpreted as AVM1, regardless of what the
    /// header declares.
    force_avm1: bool,

    /// Whether this movie was loaded using `Loader.loadBytes`.
    ///
    /// If this is `true`, the `url` field is likely meaningless, as the movie
    /// was loaded from bytes, not a URL. If this is `true`, an HTTP status
    /// event will not be fired on the `loaderInfo` of this movie.
    is_from_bytes: bool,

    /// WiiFlash Mission 146 (E4): SHA-256 of the decompressed body when the frontend hashed it (M119 media cache of a
    /// loaded SWF). Identifies every byte of this movie, so (SHA, character id) names one exact image.
    wiiflash_sha: Option<[u8; 32]>,

    /// WiiFlash Mission 149 (A): the out-of-line segments of a segmented body (`data` is then the core tag stream with
    /// marker tags; see swf::wiiflash_seg). None = one contiguous body, as before.
    wiiflash_segs: Option<Arc<swf::wiiflash_seg::Segments>>,

    /// Security sandbox type enforced for this movie.
    ///
    /// It absolutely cannot be changed after constructing
    /// the object in order to ensure proper sandboxing.
    sandbox_type: SandboxType,
}

impl SwfMovieData {
    /// Construct an empty movie.
    pub fn empty(swf_version: u8, loader_url: Option<String>) -> Self {
        let url = "file:///".to_string();
        let header = HeaderExt::default_with_swf_version(swf_version);

        // TODO What sandbox type should we use here?
        let sandbox_type = SandboxType::infer(url.as_str(), &header);
        Self {
            header,
            data: Arc::new(Vec::new()),
            url,
            loader_url,
            parameters: Vec::new(),
            encoding: swf::UTF_8,
            compressed_len: 0,
            is_movie: false,
            force_avm1: false,
            wiiflash_sha: None,
            wiiflash_segs: None,
            is_from_bytes: false,
            sandbox_type,
        }
    }

    /// Construct an empty movie with a fake `compressed_len`.
    /// This is used by `Loader` when firing an initial `progress` event:
    /// `LoaderInfo.bytesTotal` is set to the actual value, but no data is available,
    /// and `LoaderInfo.parameters` is empty.
    pub fn fake_with_compressed_len(
        swf_version: u8,
        loader_url: Option<String>,
        compressed_len: usize,
    ) -> Self {
        let url = "file:///".to_string();
        let header = HeaderExt::default_with_swf_version(swf_version);

        // TODO What sandbox type should we use here?
        let sandbox_type = SandboxType::infer(url.as_str(), &header);
        Self {
            header,
            compressed_len,
            data: Arc::new(Vec::new()),
            url,
            loader_url,
            parameters: Vec::new(),
            encoding: swf::UTF_8,
            is_movie: false,
            force_avm1: false,
            wiiflash_sha: None,
            wiiflash_segs: None,
            is_from_bytes: false,
            sandbox_type,
        }
    }

    /// Like `fake_with_compressed_len`, but uses actual data.
    /// This is used when loading a Bitmap to expose the underlying content
    pub fn fake_with_compressed_data(
        swf_version: u8,
        loader_url: Option<String>,
        compressed_data: Vec<u8>,
    ) -> Self {
        let url = "file:///".to_string();
        let header = HeaderExt::default_with_swf_version(swf_version);

        // TODO What sandbox type should we use here?
        let sandbox_type = SandboxType::infer(url.as_str(), &header);
        Self {
            header,
            compressed_len: compressed_data.len(),
            data: Arc::new(compressed_data),
            url,
            loader_url,
            parameters: Vec::new(),
            encoding: swf::UTF_8,
            is_movie: false,
            force_avm1: false,
            wiiflash_sha: None,
            wiiflash_segs: None,
            is_from_bytes: false,
            sandbox_type,
        }
    }

    /// Constructs the error state movie stub in which some attributes have certain
    /// error values to signal that no valid file could be loaded.
    ///
    /// This happens if no file could be loaded or if the loaded content is no valid
    /// supported content.
    pub fn error_movie(movie_url: String) -> Self {
        let header = HeaderExt::default_error_header();

        // TODO What sandbox type should we use here?
        let sandbox_type = SandboxType::infer(movie_url.as_str(), &header);
        Self {
            header,
            data: Arc::new(Vec::new()),
            url: movie_url,
            loader_url: None,
            parameters: Vec::new(),
            encoding: swf::UTF_8,
            compressed_len: 0,
            is_movie: false,
            force_avm1: false,
            wiiflash_sha: None,
            wiiflash_segs: None,
            is_from_bytes: false,
            sandbox_type,
        }
    }

    /// Construct a movie based on the contents of the SWF datastream. If the
    /// SWF was loaded specifically from the AVM2 method `Loader.loadBytes`,
    /// this method accepts extra information as a `LoadBytesInfo`.
    pub fn from_data(
        swf_data: &[u8],
        url: String,
        loader_url: Option<String>,
        load_bytes_info: Option<LoadBytesInfo>,
    ) -> Result<Self, swf::error::Error> {
        let compressed_len = swf_data.len();
        // WiiFlash Mission 149 (A4): segmented while decompressing (contiguous when off or small)
        let (swf_buf, segs) = swf::read::wiiflash_decompress_swf_segmented(swf_data)?;
        let mut m = Self::from_swf_buf(swf_buf, compressed_len, url, loader_url, load_bytes_info);
        m.wiiflash_segs = segs.map(Arc::new);
        Ok(m)
    }

    /// WiiFlash Mission 34: like `from_data`, but decompresses straight from `reader` (for example a file on the SD
    /// card), so the compressed file never has to be in memory as a whole. `compressed_len` is the size `from_data`
    /// would take from its slice (the file's length). Same decompressor, same parser: the same bytes give the same
    /// movie.
    pub fn from_reader<R: std::io::Read>(
        reader: R,
        compressed_len: usize,
        url: String,
        loader_url: Option<String>,
    ) -> Result<Self, swf::error::Error> {
        // WiiFlash Mission 149 (A4): segmented while decompressing (contiguous when off or small)
        let (swf_buf, segs) = swf::read::wiiflash_decompress_swf_segmented(reader)?;
        let mut m = Self::from_swf_buf(swf_buf, compressed_len, url, loader_url, None);
        m.wiiflash_segs = segs.map(Arc::new);
        Ok(m)
    }

    fn from_swf_buf(
        swf_buf: swf::SwfBuf,
        compressed_len: usize,
        url: String,
        loader_url: Option<String>,
        load_bytes_info: Option<LoadBytesInfo>,
    ) -> Self {
        let encoding = swf::SwfStr::encoding_for_version(swf_buf.header.version());

        // The loader SWF has full control over the tags of a SWF loaded using
        // `Loader.loadBytes`, so if we were to use the sandbox type declared in
        // that SWF's header, the SWF could break sandboxing. Instead, always
        // use the sandbox type of the loader SWF, to ensure that it can't load
        // a child SWF with different sandboxing.
        let sandbox_type = load_bytes_info
            .map(|i| i.loader_sandbox_type)
            .unwrap_or_else(|| SandboxType::infer(url.as_str(), &swf_buf.header));

        let mut movie = Self {
            header: swf_buf.header,
            data: Arc::new(swf_buf.data),
            url,
            loader_url,
            parameters: Vec::new(),
            encoding,
            compressed_len,
            is_movie: true,
            force_avm1: false,
            wiiflash_sha: None,
            wiiflash_segs: None,
            is_from_bytes: load_bytes_info.is_some(),
            sandbox_type,
        };
        movie.append_parameters_from_url();
        movie
    }

    /// Construct a movie based on a loaded image (JPEG, GIF or PNG).
    pub fn from_loaded_image(
        url: String,
        is_from_bytes: bool,
        length: usize,
        width: u32,
        height: u32,
    ) -> Self {
        let stage_size = Rectangle::ZERO
            .with_width(Twips::from_pixels_i32(width as i32))
            .with_height(Twips::from_pixels_i32(height as i32));
        let header = HeaderExt::default_with_uncompressed_len(length as i32, stage_size);
        let sandbox_type = SandboxType::infer(url.as_str(), &header);
        let mut movie = Self {
            header,
            data: Arc::new(Vec::new()),
            url,
            loader_url: None,
            parameters: Vec::new(),
            encoding: swf::UTF_8,
            compressed_len: length,
            is_movie: false,
            force_avm1: false,
            is_from_bytes,
            wiiflash_sha: None,
            wiiflash_segs: None,
            sandbox_type,
        };
        movie.append_parameters_from_url();
        movie
    }

    fn append_parameters_from_url(&mut self) {
        match Url::parse(&self.url) {
            Ok(url) => {
                for (key, value) in url.query_pairs() {
                    self.parameters.push((key.into_owned(), value.into_owned()));
                }
            }
            Err(e) => {
                tracing::error!(
                    "Failed to parse loader URL when extracting query parameters: {}",
                    e
                );
            }
        }
    }

    pub fn header(&self) -> &HeaderExt {
        &self.header
    }

    /// Get the version of the SWF.
    pub fn version(&self) -> u8 {
        self.header.version()
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// WiiFlash Mission 118 (R4): the body for the frontend's media-on-SD rewrite, only while nothing else references it
    /// (right after loading, before the player exists). None once the body is shared, and (M149) for a segmented body
    /// (use `wiiflash_seg_body_mut`).
    pub fn wiiflash_body_mut(&mut self) -> Option<&mut Vec<u8>> {
        if self.wiiflash_segs.is_some() {
            return None;
        }
        Arc::get_mut(&mut self.data)
    }

    /// WiiFlash Mission 149 (A): core + segments of a segmented body while nothing else references them.
    pub fn wiiflash_seg_body_mut(&mut self) -> Option<(&mut Vec<u8>, &mut swf::wiiflash_seg::Segments)> {
        let segs = Arc::get_mut(self.wiiflash_segs.as_mut()?)?;
        Some((Arc::get_mut(&mut self.data)?, segs))
    }

    /// WiiFlash Mission 149 (A): the segments of a segmented body.
    #[inline]
    pub fn wiiflash_segs(&self) -> Option<&Arc<swf::wiiflash_seg::Segments>> {
        self.wiiflash_segs.as_ref()
    }

    /// WiiFlash Mission 149 (A): the size of the original (contiguous) body: `data().len()` for an unsegmented one.
    pub fn wiiflash_logical_len(&self) -> usize {
        self.wiiflash_segs.as_ref().map(|g| g.logical_len()).unwrap_or(self.data.len())
    }

    /// WiiFlash Mission 149 (A): (block, offset) of `bytes` inside this movie's data: block u32::MAX = the core (or the
    /// contiguous body), else a segment index. None when `bytes` lies elsewhere.
    pub fn wiiflash_locate(&self, bytes: &[u8]) -> Option<(u32, u32)> {
        let (a, b) = (bytes.as_ptr() as usize, self.data.as_ptr() as usize);
        if a >= b && a + bytes.len() <= b + self.data.len() && a - b < u32::MAX as usize {
            return Some((u32::MAX, (a - b) as u32));
        }
        let segs = self.wiiflash_segs.as_ref()?;
        let (seg, off) = segs.find(bytes.as_ptr(), bytes.len())?;
        let idx = (0..segs.len() as u32).find(|&i| segs.get(i).is_some_and(|g| Arc::ptr_eq(g, seg)))?;
        Some((idx, off as u32))
    }

    /// WiiFlash Mission 149 (A): the bytes of block `block` (see `wiiflash_locate`).
    #[inline]
    pub fn wiiflash_block(&self, block: u32) -> &[u8] {
        if block == u32::MAX {
            return &self.data;
        }
        self.wiiflash_segs.as_ref().and_then(|g| g.get(block)).map(|s| &s[..]).unwrap_or(&[])
    }

    /// WiiFlash Mission 146 (E4): see the field.
    pub fn wiiflash_sha(&self) -> Option<[u8; 32]> {
        self.wiiflash_sha
    }

    pub fn wiiflash_set_sha(&mut self, sha: Option<[u8; 32]>) {
        self.wiiflash_sha = sha;
    }

    /// Returns the suggested string encoding for the given SWF version.
    /// For SWF version 6 and higher, this is always UTF-8.
    /// For SWF version 5 and lower, this is locale-dependent,
    /// and we default to WINDOWS-1252.
    pub fn encoding(&self) -> &'static swf::Encoding {
        self.encoding
    }

    /// The width of the movie in twips.
    pub fn width(&self) -> Twips {
        self.header.stage_size().width()
    }

    /// The height of the movie in twips.
    pub fn height(&self) -> Twips {
        self.header.stage_size().height()
    }

    /// Get the URL this SWF was fetched from.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn set_url(&mut self, url: String) {
        self.url = url;
    }

    pub fn set_force_avm1(&mut self) {
        self.force_avm1 = true;
    }

    pub fn is_from_bytes(&self) -> bool {
        self.is_from_bytes
    }

    /// Get the URL that triggered the fetch of this SWF.
    pub fn loader_url(&self) -> Option<&str> {
        self.loader_url.as_deref()
    }

    pub fn parameters(&self) -> &[(String, String)] {
        &self.parameters
    }

    pub fn append_parameters(&mut self, params: impl IntoIterator<Item = (String, String)>) {
        self.parameters.extend(params);
    }

    pub fn compressed_len(&self) -> usize {
        self.compressed_len
    }

    pub fn uncompressed_len(&self) -> i32 {
        self.header.uncompressed_len()
    }

    /// Whether the SWF's FileAttributes tag declares the SWF to be AVM2.
    pub fn is_declared_action_script_3(&self) -> bool {
        self.header.is_action_script_3()
    }

    /// Whether this `SwfMovieData` should be interpreted as AVM2.
    ///
    /// This usually is the same as `is_declared_action_script_3`, but will
    /// return false if this is an AVM2 movie loaded by AVM1 (which we mark by
    /// setting `force_avm1` to true).
    pub fn is_action_script_3(&self) -> bool {
        self.header.is_action_script_3() && !self.force_avm1
    }

    pub fn stage_size(&self) -> &Rectangle<Twips> {
        self.header.stage_size()
    }

    pub fn num_frames(&self) -> u16 {
        self.header.num_frames()
    }

    pub fn frame_rate(&self) -> Fixed8 {
        self.header.frame_rate()
    }

    pub fn is_movie(&self) -> bool {
        self.is_movie
    }

    pub fn sandbox_type(&self) -> SandboxType {
        self.sandbox_type
    }
}

impl Debug for SwfMovieData {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwfMovieData")
            .field("header", &self.header)
            .field("data", &self.data.len())
            .field("url", &self.url)
            .field("loader_url", &self.loader_url)
            .field("parameters", &self.parameters)
            .field("encoding", &self.encoding)
            .field("compressed_len", &self.compressed_len)
            .field("is_movie", &self.is_movie)
            .field("sandbox_type", &self.sandbox_type)
            .finish()
    }
}

/// A shared-ownership reference to some portion of an SWF datastream.
#[derive(Debug, Clone, Collect)]
#[collect(no_drop)]
pub struct SwfSlice {
    /// The block holding this slice: the movie's body (core), or (M149) the segment holding the payload.
    entire_data: Arc<Vec<u8>>,
    /// WiiFlash Mission 149 (A): the movie's segments (pointer -> segment when a slice is made from a resolved payload;
    /// readers made from this slice resolve markers with them).
    #[collect(require_static)]
    wiiflash_segs: Option<Arc<swf::wiiflash_seg::Segments>>,
    swf_version: u8,

    pub start: usize,
    pub end: usize,
}

impl<'gc> From<SwfMovie<'gc>> for SwfSlice {
    fn from(movie: SwfMovie<'gc>) -> Self {
        let end = movie.data().len();

        Self {
            entire_data: movie.data.clone(),
            wiiflash_segs: movie.wiiflash_segs.clone(),
            swf_version: movie.version(),
            start: 0,
            end,
        }
    }
}

impl AsRef<[u8]> for SwfSlice {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.data()
    }
}

impl SwfSlice {
    /// Creates an empty SwfSlice.
    #[inline]
    pub fn empty(movie: SwfMovie<'_>) -> Self {
        Self {
            entire_data: movie.data.clone(),
            wiiflash_segs: movie.wiiflash_segs.clone(),
            swf_version: movie.version(),
            start: 0,
            end: 0,
        }
    }

    /// Creates an empty SwfSlice of the same movie.
    #[inline]
    pub fn copy_empty(&self) -> Self {
        Self {
            entire_data: self.entire_data.clone(),
            wiiflash_segs: self.wiiflash_segs.clone(),
            swf_version: self.swf_version,
            start: 0,
            end: 0,
        }
    }

    /// Construct a new SwfSlice from a regular slice.
    ///
    /// This function panics if the given slice is not a subslice of the current
    /// slice.
    pub fn to_subslice(&self, slice: &[u8]) -> Self {
        let self_pval = self.entire_data.as_ptr() as usize;
        let slice_pval = slice.as_ptr() as usize;

        if (self_pval + self.start) <= slice_pval && slice_pval < (self_pval + self.end) {
            Self {
                entire_data: self.entire_data.clone(),
                wiiflash_segs: self.wiiflash_segs.clone(),
                swf_version: self.swf_version,
                start: slice_pval - self_pval,
                end: (slice_pval - self_pval) + slice.len(),
            }
        } else {
            self.wiiflash_in_segment(slice).unwrap_or_else(|| self.copy_empty())
        }
    }

    /// Construct a new SwfSlice from a movie subslice.
    ///
    /// This function allows subslices outside the current slice to be formed,
    /// as long as they are valid subslices of the movie itself.
    pub fn to_unbounded_subslice(&self, slice: &[u8]) -> Self {
        let self_pval = self.entire_data.as_ptr() as usize;
        let self_len = self.entire_data.len();
        let slice_pval = slice.as_ptr() as usize;

        if self_pval <= slice_pval && slice_pval < (self_pval + self_len) {
            Self {
                entire_data: self.entire_data.clone(),
                wiiflash_segs: self.wiiflash_segs.clone(),
                swf_version: self.swf_version,
                start: slice_pval - self_pval,
                end: (slice_pval - self_pval) + slice.len(),
            }
        } else {
            self.wiiflash_in_segment(slice).unwrap_or_else(|| self.copy_empty())
        }
    }

    /// WiiFlash Mission 34: the slice of this movie's data covering exactly `slice`, or `None` when `slice` is empty or
    /// does not lie entirely inside the movie's data. Lets an embedded asset reference the retained SWF data instead
    /// of copying it. Unlike `to_unbounded_subslice`, the end is checked too, so `data()` can never panic.
    pub fn exact_subslice(&self, slice: &[u8]) -> Option<Self> {
        let base = self.entire_data.as_ptr() as usize;
        let len = self.entire_data.len();
        let p = slice.as_ptr() as usize;
        if slice.is_empty() {
            return None;
        }
        if p < base || p - base >= len || slice.len() > len - (p - base) {
            return self.wiiflash_in_segment(slice);
        }
        Some(Self {
            entire_data: self.entire_data.clone(),
            wiiflash_segs: self.wiiflash_segs.clone(),
            swf_version: self.swf_version,
            start: p - base,
            end: p - base + slice.len(),
        })
    }

    /// WiiFlash Mission 149 (A): the slice covering exactly `slice` when it lies wholly inside one of the movie's
    /// segments (a payload decode_tags resolved from a marker). None otherwise.
    fn wiiflash_in_segment(&self, slice: &[u8]) -> Option<Self> {
        let segs = self.wiiflash_segs.as_ref()?;
        let (seg, off) = segs.find(slice.as_ptr(), slice.len())?;
        Some(Self {
            entire_data: seg.clone(),
            wiiflash_segs: self.wiiflash_segs.clone(),
            swf_version: self.swf_version,
            start: off,
            end: off + slice.len(),
        })
    }

    /// WiiFlash Mission 149 (A): the movie's segments (None for a contiguous body).
    #[inline]
    pub fn wiiflash_segs(&self) -> Option<&swf::wiiflash_seg::Segments> {
        self.wiiflash_segs.as_deref()
    }

    /// Construct a new SwfSlice from a SwfStream.
    ///
    /// This is intended to allow constructing references to the contents of a
    /// given SWF tag.
    ///
    /// If the reader references a slice outside the bounds of the current
    /// slice, or the given reader refers to a different underlying movie, this
    /// function returns an empty slice.
    pub fn resize_to_reader(&self, reader: &SwfStream<'_>) -> Self {
        self.to_subslice(reader.get_ref())
    }

    /// Convert the SwfSlice into a standard data slice.
    // WiiFlash Mission 112: inline across crates (an outlined call per Push record on the Wii, 0.7% of samples).
    #[inline]
    pub fn data(&self) -> &[u8] {
        &self.entire_data[self.start..self.end]
    }

    /// Access the entire data of the movie backing this SwfSlice.
    // WiiFlash Mission 112: inline across crates (an outlined call per Push record on the Wii, 0.7% of samples).
    #[inline]
    pub fn entire_data(&self) -> &[u8] {
        &self.entire_data
    }

    /// WiiFlash Mission 143 (A2): the shared movie body itself (identity key of the predecoded-action cache: a `Weak`
    /// to it keeps the allocation from being reused while a cache slot names it).
    #[inline]
    pub fn wiiflash_m143_body(&self) -> &Arc<Vec<u8>> {
        &self.entire_data
    }

    /// Checks if this slice is empty
    pub fn is_empty(&self) -> bool {
        self.end == self.start
    }

    /// Construct a reader for this slice.
    ///
    /// The `from` parameter is the offset to start reading the slice from.
    pub fn read_from(&self, from: u64) -> swf::read::Reader<'_> {
        swf::read::Reader::new(&self.data()[from as usize..], self.swf_version).wiiflash_with_segs(self.wiiflash_segs.as_deref())
    }

    /// Get the length of the SwfSlice.
    // WiiFlash Mission 112: inline across crates (an outlined call per Push record on the Wii, 0.7% of samples).
    #[inline]
    pub fn len(&self) -> usize {
        self.end - self.start
    }
}

/// Extra information provided when a SWF is loaded using `Loader.loadBytes`
/// (as opposed to when it is loaded from a URL).
#[derive(Clone, Copy)]
pub struct LoadBytesInfo {
    pub loader_sandbox_type: SandboxType,
}
