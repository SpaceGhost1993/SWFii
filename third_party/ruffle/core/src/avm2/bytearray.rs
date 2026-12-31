use crate::avm2::Activation;
use crate::avm2::Error;
use crate::avm2::error::{Error2006Type, make_error_1000, make_error_2006, make_error_2030};
use crate::context::UpdateContext;
use flate2::Compression;
use flate2::read::*;
use gc_arena::Collect;
use ruffle_macros::Avm2Enum;
use std::cell::Cell;
use std::cmp;
use std::io::prelude::*;
use std::io::{self, SeekFrom};

#[derive(Clone, Collect, Debug, Copy, PartialEq, Eq)]
#[collect(no_drop)]
pub enum Endian {
    Big,
    Little,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Avm2Enum)]
pub enum CompressionAlgorithm {
    #[avm2_variant("zlib")]
    Zlib,
    #[avm2_variant("deflate")]
    Deflate,
    #[avm2_variant("lzma")]
    Lzma,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteArrayError {
    EndOfFile,
    IndexOutOfBounds,
    /// WiiFlash Mission 138 (B): the ByteArray could not grow (memory refused): Flash's "Error #1000: The system is
    /// out of memory." (catchable by the game) instead of ending the program.
    OutOfMemory,
}

impl ByteArrayError {
    #[inline(never)]
    pub fn to_avm<'gc>(self, activation: &mut Activation<'_, 'gc>) -> Error<'gc> {
        match self {
            ByteArrayError::EndOfFile => make_error_2030(activation),
            ByteArrayError::IndexOutOfBounds => {
                make_error_2006(activation, Error2006Type::RangeError)
            }
            ByteArrayError::OutOfMemory => make_error_1000(activation),
        }
    }
}

#[derive(Clone, Collect, Debug, Copy, PartialEq, Eq)]
#[collect(no_drop)]
pub enum ObjectEncoding {
    Amf0 = 0,
    Amf3 = 3,
}

/// WiiFlash Mission 149 (E4): ByteArray.compress results built fallibly and moved in (m149-off = Ruffle's path).
pub static WIIFLASH_M149_ZLIB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// WiiFlash Mission 149 (E4): compress calls refused for memory (ByteArray unchanged, MemoryError thrown).
pub static WIIFLASH_M149_ZLIB_REFUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// WiiFlash Mission 149 (E4): the compress path of `ByteArray.compress` on `bytes` (tests/fixtures; no context
/// needed). Returns the compressed bytes (Ok) or Err(original bytes, unchanged) when memory was refused.
pub fn wiiflash_m149_compress(bytes: Vec<u8>, deflate: bool) -> Result<Vec<u8>, Vec<u8>> {
    let mut st = ByteArrayStorage { bytes, position: Cell::new(0), endian: Endian::Big, object_encoding: ObjectEncoding::Amf3 };
    let alg = if deflate { CompressionAlgorithm::Deflate } else { CompressionAlgorithm::Zlib };
    match st.wiiflash_compress(alg) {
        Ok(v) => {
            st.wiiflash_set_bytes(v);
            Ok(st.bytes)
        }
        Err(()) => Err(st.bytes),
    }
}

#[derive(Clone, Debug)]
pub struct ByteArrayStorage {
    /// Underlying ByteArray
    bytes: Vec<u8>,

    /// The current position to read/write from
    position: Cell<usize>,

    /// This represents what endian to use while reading/writing data.
    endian: Endian,

    /// The encoding used when serializing/deserializing using readObject/writeObject
    object_encoding: ObjectEncoding,
}

impl ByteArrayStorage {
    /// Create a new ByteArrayStorage
    pub fn new(context: &mut UpdateContext<'_>) -> ByteArrayStorage {
        ByteArrayStorage {
            bytes: Vec::new(),
            position: Cell::new(0),
            endian: Endian::Big,
            object_encoding: context.avm2.default_bytearray_encoding,
        }
    }

    /// Create a new ByteArrayStorage using an already existing vector
    pub fn from_vec(context: &mut UpdateContext<'_>, bytes: Vec<u8>) -> ByteArrayStorage {
        ByteArrayStorage {
            bytes,
            position: Cell::new(0),
            endian: Endian::Big,
            object_encoding: context.avm2.default_bytearray_encoding,
        }
    }

    /// Write bytes at the next position in the ByteArray, growing if needed.
    #[inline]
    pub fn write_bytes(&mut self, buf: &[u8]) -> Result<(), ByteArrayError> {
        self.write_at(buf, self.position.get())?;
        self.position.set(self.position.get() + buf.len());
        Ok(())
    }

    #[inline]
    pub fn write_bytes_within(&mut self, start: usize, amnt: usize) -> Result<(), ByteArrayError> {
        self.write_at_within(start, amnt, self.position.get())?;
        self.position.set(self.position.get() + amnt);
        Ok(())
    }

    /// Reads any amount of bytes from the current position in the ByteArray
    #[inline]
    pub fn read_bytes(&self, amnt: usize) -> Result<&[u8], ByteArrayError> {
        let bytes = self.read_at(amnt, self.position.get())?;
        self.position.set(self.position.get() + amnt);
        Ok(bytes)
    }

    /// Same as `read_bytes`, but:
    /// - cuts the result at the first null byte to recreate a bug in FP
    /// - strips off an optional UTF8 BOM at the beginning
    pub fn read_utf_bytes(&self, amnt: usize) -> Result<&[u8], ByteArrayError> {
        let mut bytes = self.read_bytes(amnt)?;
        if let Some(without_bom) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            bytes = without_bom;
        }
        if let Some(null) = bytes.iter().position(|b| *b == b'\0') {
            bytes = &bytes[..null];
        }
        Ok(bytes)
    }

    /// Reads any amount of bytes at any offset in the ByteArray
    #[inline]
    pub fn read_at(&self, amnt: usize, offset: usize) -> Result<&[u8], ByteArrayError> {
        self.bytes
            .get(offset..)
            .and_then(|bytes| bytes.get(..amnt))
            .ok_or(ByteArrayError::EndOfFile)
    }

    /// Write bytes at any offset in the ByteArray
    /// Will automatically grow the ByteArray to fit the new buffer
    pub fn write_at(&mut self, buf: &[u8], offset: usize) -> Result<(), ByteArrayError> {
        if offset.saturating_add(buf.len()) > u32::MAX as usize {
            return Err(ByteArrayError::IndexOutOfBounds);
        }

        // We know this is safe as we've already checked it's u32::MAX or lower
        let new_len = offset + buf.len();
        if self.len() < new_len {
            self.try_set_length(new_len)?;
        }
        self.bytes
            .get_mut(offset..new_len)
            .expect("ByteArray write out of bounds")
            .copy_from_slice(buf);
        Ok(())
    }

    /// Write bytes at any offset in the ByteArray
    /// Will return an error if the new buffer does not fit the ByteArray
    pub fn write_at_nongrowing(&mut self, buf: &[u8], offset: usize) -> Result<(), ByteArrayError> {
        self.bytes
            .get_mut(offset..)
            .and_then(|bytes| bytes.get_mut(..buf.len()))
            .ok_or(ByteArrayError::IndexOutOfBounds)?
            .copy_from_slice(buf);
        Ok(())
    }

    /// Write bytes at any offset in the ByteArray from within the current ByteArray using a memmove.
    /// Will automatically grow the ByteArray to fit the new buffer
    pub fn write_at_within(
        &mut self,
        start: usize,
        amnt: usize,
        offset: usize,
    ) -> Result<(), ByteArrayError> {
        // First verify that reading from `start` to `amnt` is valid
        let end = start
            .checked_add(amnt)
            .filter(|result| *result <= self.len())
            .ok_or(ByteArrayError::EndOfFile)?;

        // Second we resize our underlying buffer to ensure that writing `amnt` from `offset` is valid.
        if offset.saturating_add(amnt) > u32::MAX as usize {
            return Err(ByteArrayError::IndexOutOfBounds);
        }

        // We know this is safe as we've already checked it's u32::MAX or lower
        let new_len = offset + amnt;
        if self.len() < new_len {
            self.try_set_length(new_len)?;
        }

        self.bytes.copy_within(start..end, offset);
        Ok(())
    }

    /// Compress the ByteArray into a temporary buffer.
    pub fn compress(&mut self, algorithm: CompressionAlgorithm) -> Vec<u8> {
        let mut buffer = Vec::new();
        let error: Option<Box<dyn std::error::Error>> = match algorithm {
            CompressionAlgorithm::Zlib => {
                // Note: some content is sensitive to compression type
                // (as it's visible in the header)
                let mut encoder = ZlibEncoder::new(&*self.bytes, Compression::best());
                encoder.read_to_end(&mut buffer).err().map(|e| e.into())
            }
            CompressionAlgorithm::Deflate => {
                let mut encoder = DeflateEncoder::new(&*self.bytes, Compression::best());
                encoder.read_to_end(&mut buffer).err().map(|e| e.into())
            }
            #[cfg(feature = "lzma")]
            CompressionAlgorithm::Lzma => lzma_rs::lzma_compress(&mut &*self.bytes, &mut buffer)
                .err()
                .map(|e| e.into()),
            #[cfg(not(feature = "lzma"))]
            CompressionAlgorithm::Lzma => Some("Ruffle was not compiled with LZMA support".into()),
        };
        if let Some(error) = error {
            // On error, just return an empty buffer.
            tracing::warn!("ByteArray.compress: {}", error);
            buffer.clear();
        }
        buffer
    }

    /// WiiFlash Mission 149 (E4): `compress` whose memory is fallible: the zlib/deflate output is reserved at its bound
    /// first (one exact block; before: grown by doubling, up to 2x), and running out of memory is Err (the caller keeps
    /// the ByteArray unchanged and throws MemoryError) instead of an empty result that cleared the ByteArray (silent
    /// loss of the game's data). Other errors and LZMA: as `compress`.
    pub fn wiiflash_compress(&mut self, algorithm: CompressionAlgorithm) -> Result<Vec<u8>, ()> {
        let n = self.bytes.len();
        let mut buffer = Vec::new();
        if !matches!(algorithm, CompressionAlgorithm::Lzma) {
            // zlib's compressBound + the zlib header/trailer
            let on = crate::wiiflash_m1552::ON.load(std::sync::atomic::Ordering::Relaxed);
            let bound = n + (n >> 12) + (n >> 14) + (n >> 25) + 13 + 6 + if on { 5 * (n / 65535 + 1) } else { 0 };
            if buffer.try_reserve_exact(bound).is_err() {
                WIIFLASH_M149_ZLIB_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Err(());
            }
        }
        // Mission 155.2 (H1): the compressor's tables are infallible blocks (33 to 90 KiB). When they cannot be had, the
        // data is written as stored deflate blocks: valid zlib/deflate data of the same bytes, only not smaller, so a
        // game's save is kept. Otherwise the same stream as before, without flate2's 32 KiB copy of the input.
        if crate::wiiflash_m1552::ON.load(std::sync::atomic::Ordering::Relaxed) && !matches!(algorithm, CompressionAlgorithm::Lzma) {
            let zlib = matches!(algorithm, CompressionAlgorithm::Zlib);
            if !crate::wiiflash_m1552::blocks_ok(&crate::wiiflash_m1552::DEFLATE_BLOCKS) {
                crate::wiiflash_m1552::STORED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                crate::wiiflash_m1552::stored(&self.bytes, zlib, &mut buffer);
                return Ok(buffer);
            }
            let r = if zlib {
                flate2::bufread::ZlibEncoder::new(&*self.bytes, Compression::best()).read_to_end(&mut buffer)
            } else {
                flate2::bufread::DeflateEncoder::new(&*self.bytes, Compression::best()).read_to_end(&mut buffer)
            };
            return r.map(|_| buffer).map_err(|_| {
                WIIFLASH_M149_ZLIB_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let r = match algorithm {
            CompressionAlgorithm::Zlib => ZlibEncoder::new(&*self.bytes, Compression::best()).read_to_end(&mut buffer),
            CompressionAlgorithm::Deflate => DeflateEncoder::new(&*self.bytes, Compression::best()).read_to_end(&mut buffer),
            CompressionAlgorithm::Lzma => return Ok(self.compress(algorithm)),
        };
        match r {
            Ok(_) => Ok(buffer),
            Err(e) if e.kind() == std::io::ErrorKind::OutOfMemory => {
                WIIFLASH_M149_ZLIB_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Err(())
            }
            Err(e) => {
                tracing::warn!("ByteArray.compress: {}", e);
                Ok(Vec::new())
            }
        }
    }

    /// WiiFlash Mission 149 (E4): replaces the bytes with `v` (moved, no copy; the old block is freed). Position and
    /// the other fields are left to the caller, as after `clear` + `write_bytes`.
    pub fn wiiflash_set_bytes(&mut self, v: Vec<u8>) {
        self.bytes = v;
        self.position.set(0);
    }

    /// Decompress the ByteArray into a temporary buffer.
    pub fn decompress(&mut self, algorithm: CompressionAlgorithm) -> Option<Vec<u8>> {
       let mut buffer = Vec::new();
        if crate::wiiflash_m1552::ON.load(std::sync::atomic::Ordering::Relaxed) && !matches!(algorithm, CompressionAlgorithm::Lzma) {
            // Mission 155.2 (H1): no 32 KiB copy of the input; the decoder's window is asked for fallibly first
            if !crate::wiiflash_m1552::blocks_ok(&crate::wiiflash_m1552::INFLATE_BLOCKS) {
                WIIFLASH_M149_ZLIB_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
            let r = if matches!(algorithm, CompressionAlgorithm::Zlib) {
                flate2::bufread::ZlibDecoder::new(&*self.bytes).read_to_end(&mut buffer)
            } else {
                flate2::bufread::DeflateDecoder::new(&*self.bytes).read_to_end(&mut buffer)
            };
            return match r {
                Ok(_) => Some(buffer),
                Err(e) => {
                    tracing::warn!("ByteArray.decompress: {}", e);
                    None
                }
            };
        }
        let error: Option<Box<dyn std::error::Error>> = match algorithm {
            CompressionAlgorithm::Zlib => {
                let mut decoder = ZlibDecoder::new(&*self.bytes);
                decoder.read_to_end(&mut buffer).err().map(|e| e.into())
            }
            CompressionAlgorithm::Deflate => {
                let mut decoder = DeflateDecoder::new(&*self.bytes);
                decoder.read_to_end(&mut buffer).err().map(|e| e.into())
            }
            #[cfg(feature = "lzma")]
            CompressionAlgorithm::Lzma => lzma_rs::lzma_decompress(&mut &*self.bytes, &mut buffer)
                .err()
                .map(|e| e.into()),
            #[cfg(not(feature = "lzma"))]
            CompressionAlgorithm::Lzma => Some("Ruffle was not compiled with LZMA support".into()),
        };
        if let Some(error) = error {
            tracing::warn!("ByteArray.decompress: {}", error);
            None
        } else {
            Some(buffer)
        }
    }

    pub fn read_utf(&self) -> Result<&[u8], ByteArrayError> {
        let len = self.read_unsigned_short()?;
        let val = self.read_utf_bytes(len.into())?;
        Ok(val)
    }

    pub fn write_boolean(&mut self, val: bool) -> Result<(), ByteArrayError> {
        self.write_bytes(&[val as u8; 1])
    }

    pub fn read_boolean(&self) -> Result<bool, ByteArrayError> {
        Ok(self.read_bytes(1)? != [0])
    }

    // Writes a UTF String into the buffer, with its length as a prefix
    pub fn write_utf(&mut self, utf_string: &str) -> Result<(), ByteArrayError> {
        if let Ok(str_size) = u16::try_from(utf_string.len()) {
            self.write_unsigned_short(str_size)?;
            self.write_bytes(utf_string.as_bytes())
        } else {
            Err(ByteArrayError::IndexOutOfBounds)
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.position.set(0)
    }

    #[inline]
    pub fn shrink_to_fit(&mut self) {
        self.bytes.shrink_to_fit()
    }

    /// WiiFlash Mission 138 (B): `set_length` whose growth is fallible (OutOfMemory = nothing changed). Amortised
    /// growth first (as `resize`), then the exact size; a shrink never allocates.
    pub fn try_set_length(&mut self, new_len: usize) -> Result<(), ByteArrayError> {
        if new_len > self.bytes.len() && crate::wiiflash_m138::OPTIONAL_ON.load(std::sync::atomic::Ordering::Relaxed) {
            let more = new_len - self.bytes.len();
            if self.bytes.try_reserve(more).is_err() && self.bytes.try_reserve_exact(more).is_err() {
                crate::wiiflash_m138::BYTEARRAY_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Err(ByteArrayError::OutOfMemory);
            }
        }
        self.set_length(new_len);
        Ok(())
    }

    #[inline]
    pub fn set_length(&mut self, new_len: usize) {
        self.bytes.resize(new_len, 0);
        self.position.set(self.position().min(new_len));
    }

    pub fn get(&self, pos: usize) -> Option<u8> {
        self.bytes.get(pos).copied()
    }

    pub fn set(&mut self, item: usize, value: u8) {
        if self.len() < (item + 1) {
            self.bytes.resize(item + 1, 0)
        }

        *self.bytes.get_mut(item).unwrap() = value;
    }

    /// Swap all data stored in this bytearray with the passed `Vec<u8>`. This
    /// method sets the bytearray's `position` to 0.
    pub fn swap_storage_with(&mut self, new_data: &mut Vec<u8>) {
        self.position.set(0);
        std::mem::swap(&mut self.bytes, new_data);
    }

    /// Write a single byte at any offset in the bytearray, panicking if out of bounds.
    pub fn set_nongrowing(&mut self, item: usize, value: u8) {
        self.bytes[item] = value;
    }

    pub fn delete(&mut self, item: usize) {
        if let Some(i) = self.bytes.get_mut(item) {
            *i = 0;
        }
    }

    #[inline]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[inline]
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    #[inline]
    pub fn position(&self) -> usize {
        self.position.get()
    }

    #[inline]
    pub fn set_position(&self, pos: usize) {
        self.position.set(pos);
    }

    #[inline]
    pub fn endian(&self) -> Endian {
        self.endian
    }

    #[inline]
    pub fn set_endian(&mut self, new_endian: Endian) {
        self.endian = new_endian;
    }

    #[inline]
    pub fn object_encoding(&self) -> ObjectEncoding {
        self.object_encoding
    }

    #[inline]
    pub fn set_object_encoding(&mut self, new_object_encoding: ObjectEncoding) {
        self.object_encoding = new_object_encoding;
    }

    #[inline]
    pub fn bytes_available(&self) -> usize {
        self.len().saturating_sub(self.position.get())
    }
}

impl Write for ByteArrayStorage {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_bytes(buf)
            .map_err(|_| io::Error::other("Failed to write to ByteArrayStorage"))?;

        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for ByteArrayStorage {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let bytes = self
            .read_bytes(cmp::min(buf.len(), self.bytes_available()))
            .map_err(|_| io::Error::other("Failed to read from ByteArrayStorage"))?;
        buf[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    }
}

impl Seek for ByteArrayStorage {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let (base_pos, offset) = match style {
            SeekFrom::Start(n) => {
                self.position.set(n as usize);
                return Ok(n);
            }
            SeekFrom::End(n) => (self.len(), n),
            SeekFrom::Current(n) => (self.position.get(), n),
        };

        let new_pos = if offset >= 0 {
            base_pos.checked_add(offset as usize)
        } else {
            base_pos.checked_sub((offset.wrapping_neg()) as usize)
        };

        match new_pos {
            Some(n) => {
                self.position.set(n);
                Ok(n as u64)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative or overflowing position",
            )),
        }
    }
}

macro_rules! impl_write{
    ($($method_name:ident $data_type:ty ), *)
    =>
    {
        impl ByteArrayStorage {
            $( pub fn $method_name (&mut self, val: $data_type) -> Result<(), ByteArrayError> {
                let val_bytes = match self.endian {
                    Endian::Big => val.to_be_bytes(),
                    Endian::Little => val.to_le_bytes(),
                };
                self.write_bytes(&val_bytes)
             } )*
        }
    }
}

macro_rules! impl_read{
    ($($method_name:ident $at_method_name:ident $size:expr; $data_type:ty ), *)
    =>
    {
        impl ByteArrayStorage {
            $( pub fn $method_name (&self) -> Result<$data_type, ByteArrayError> {
                Ok(match self.endian {
                    Endian::Big => <$data_type>::from_be_bytes(self.read_bytes($size)?.try_into().unwrap()),
                    Endian::Little => <$data_type>::from_le_bytes(self.read_bytes($size)?.try_into().unwrap())
                })
             } )*

             $( pub fn $at_method_name (&self, offset: usize) -> Result<$data_type, ByteArrayError> {
                Ok(match self.endian {
                    Endian::Big => <$data_type>::from_be_bytes(self.read_at($size, offset)?.try_into().unwrap()),
                    Endian::Little => <$data_type>::from_le_bytes(self.read_at($size, offset)?.try_into().unwrap())
                })
             } )*
        }
    }
}

impl_write!(write_float f32, write_double f64, write_int i32, write_unsigned_int u32, write_short i16, write_unsigned_short u16);
impl_read!(read_float read_float_at 4; f32, read_double read_double_at 8; f64, read_int read_int_at 4; i32, read_unsigned_int read_unsigned_int_at 4; u32, read_short read_short_at 2; i16, read_unsigned_short read_unsigned_short_at 2; u16, read_byte read_byte_at 1; i8, read_unsigned_byte read_unsigned_byte_at 1; u8);
