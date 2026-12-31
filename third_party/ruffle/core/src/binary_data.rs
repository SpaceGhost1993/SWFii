use gc_arena::Collect;
use ruffle_common::tag_utils::{SwfMovie, SwfSlice};

#[derive(Collect, Debug)]
#[collect(require_static)]
pub struct BinaryData {
    data: SwfSlice,
    /// WiiFlash Mission 156 (E1): the original length when the movie holds this data compressed (swf::wiiflash_pack).
    packed: Option<u32>,
}

impl BinaryData {
    /// `payload`: the whole tag payload `tag` was read from.
    pub fn from_swf_tag<'gc>(movie: SwfMovie<'gc>, tag: &swf::DefineBinaryData, payload: &[u8]) -> Self {
        Self {
            data: SwfSlice::from(movie).to_subslice(tag.data),
            packed: swf::wiiflash_pack::packed_len(payload).map(|n| n as u32),
        }
    }

    pub fn len(&self) -> usize {
        self.packed.map_or_else(|| SwfSlice::as_ref(&self.data).len(), |n| n as usize)
    }
    /// The data as the SWF had it. None = no memory.
    pub fn try_to_vec(&self) -> Option<Vec<u8>> {
        let d = SwfSlice::as_ref(&self.data);
        match self.packed {
            Some(n) => swf::wiiflash_pack::unpack(d, n as usize, 0),
            None => {
                let mut v = Vec::new();
                v.try_reserve_exact(d.len()).ok()?;
                v.extend_from_slice(d);
                Some(v)
            }
        }
    }
}
