//! The real Wii device: thin FFI over c/wiigx.c (libogc GX). Wii target only.
use crate::device::{AlignedBuf, DisplayFrame, DrawParams, GxDevice, GxVertex, Verts};

unsafe extern "C" {
    fn wgx_init() -> i32;
    fn wgx_dims(w: *mut u32, h: *mut u32);
    fn wgx_flush(p: *const u8, len: u32);
    fn wgx_begin_frame(clear: *const u8);
    fn wgx_draw_indexed(p: *const DrawParams, verts: *const GxVertex, idx: *const u16, nidx: u32, nverts: u32);
    /// Mission 144 (F2): `nverts` positions (8 B) then one RGBA8 colour at nverts*8 (stride-0 colour array).
    fn wgx_draw_indexed_uni(p: *const DrawParams, verts: *const u8, idx: *const u16, nidx: u32, nverts: u32);
    fn wgx_draw_indexed_dl(p: *const DrawParams, verts: *const u8, uni: i32, list: *const u8, bytes: u32, nidx: u32, nverts: u32);
    fn wgx_dl_flush(p: *const u8, len: u32);
    fn wgx_draw_direct(p: *const DrawParams, verts: *const GxVertex, n: u32);
    fn wgx_end_frame();
    fn wgx_show_console(show: i32);
    fn wgx_console_shown() -> i32;
    fn wgx_info(out: *mut u32);
    fn wgx_set_logical_width(w: u32);
    fn wgx_widescreen() -> i32;
    fn wgx_set_frame(fb: u32, vi_x: u32, left: f32, width: f32) -> i32;
    fn wgx_set_aa(on: i32) -> i32;
    fn wgx_set_aa_preset(preset: i32) -> i32;
    fn wgx_aa_on() -> i32;
    fn wgx_aa_supported() -> i32;
    fn wgx_next_pass(clear: *const u8);
    // Mission 60: render to texture
    fn wgx_rtt_begin(x0: u32, y0: u32, w: u32, h: u32, clear: *const u8) -> i32;
    fn wgx_set_mask_alpha_fix(on: i32);
    fn wgx_rtt_end(dst: *mut u8, tex_w: u32, tex_h: u32, x0: u32, y0: u32, w: u32, h: u32);
    fn wgx_rtt_counts(out: *mut u32);
    // Mission 118: Stage3D on the GPU
    fn wgx_s3d_begin(m: *const f32, w: u32, h: u32);
    fn wgx_s3d_clear(rgba: *const u8, color: i32, depth_on: i32, depth: f32);
    fn wgx_s3d_draw(p: *const crate::s3dgx::P3d, v: *const crate::s3dgx::V3d, n: u32);
    fn wgx_s3d_end();
    // Mission 110: CPU/GPU overlap
    fn wgx_sync();
    fn wgx_m144_diff_backdrop(buf: *mut u8, cap: u32) -> i32;
    fn wgx_m144_diff_bytes() -> u32;
    fn wgx_m144_diff_stats(out: *mut u32);
    fn wgx_gpu_busy() -> i32;
}

pub struct OgcDevice {
    w: u32,
    h: u32,
    frame: Option<DisplayFrame>,
    /// Mission 144 (I1): EFB copy read by Difference draws (made at the first Difference, freed when unused)
    diff: Option<AlignedBuf>,
}

impl OgcDevice {
    /// Initialises VIDEO + GX. Must be called once, before any other GX use.
    pub fn init() -> Option<Self> {
        if unsafe { wgx_init() } != 0 {
            return None;
        }
        let (mut w, mut h) = (0, 0);
        unsafe { wgx_dims(&mut w, &mut h) };
        Some(Self { w, h, frame: None, diff: None })
    }
    /// Wrap the already-initialised device (host.c calls wgx_init() at startup).
    /// # Safety
    /// `wgx_init()` must have succeeded before.
    pub unsafe fn attach() -> Option<Self> {
        let (mut w, mut h) = (0, 0);
        unsafe { wgx_dims(&mut w, &mut h) };
        (w > 0 && h > 0).then_some(Self { w, h, frame: None, diff: None })
    }
    /// Opt-in: map `w` logical pixels onto the EFB width (854 for 16:9). Affects
    /// devices attached afterwards (dims) and the GX projection immediately.
    pub fn set_logical_width(&mut self, w: u32) {
        unsafe { wgx_set_logical_width(w) };
        let (mut lw, mut h) = (0, 0);
        unsafe { wgx_dims(&mut lw, &mut h) };
        self.w = lw;
        self.h = h;
    }
    /// Wii system setting is 16:9.
    /// Mission 25: false in video modes without 480 EFB and XFB lines.
    pub fn hardware_aa_supported() -> bool {
        unsafe { wgx_aa_supported() != 0 }
    }
    pub fn widescreen() -> bool {
        unsafe { wgx_widescreen() != 0 }
    }
    pub fn show_console(&mut self, show: bool) {
        unsafe { wgx_show_console(show as i32) }
    }
    pub fn console_shown(&self) -> bool {
        unsafe { wgx_console_shown() != 0 }
    }
    /// [fbWidth, efbHeight, xfbHeight, copy height, aa, fifo bytes]
    pub fn info(&self) -> [u32; 6] {
        let mut o = [0u32; 6];
        unsafe { wgx_info(o.as_mut_ptr()) };
        o
    }
}

impl GxDevice for OgcDevice {
    fn dims(&self) -> (u32, u32) {
        (self.w, self.h)
    }
    fn pixel_scale_x(&self)->f32 {if self.frame.is_some() {crate::device::ADAPTIVE_SCALE} else {self.info()[0] as f32/self.w as f32}}
    fn view_left(&self)->f32 {self.frame.map_or(0.0,|f|f.left)}
    fn display_frame(&self)->Option<DisplayFrame> {self.frame}
    fn set_display_frame(&mut self,frame:Option<DisplayFrame>)->bool {
        let f=frame.unwrap_or(DisplayFrame{fb:0,vi_x:0,left:0.0,width:0.0});
        let ok=unsafe {wgx_set_frame(f.fb,f.vi_x,f.left,f.width)}!=0;
        if ok {self.frame=frame;}
        ok
    }
    fn flush(&mut self, buf: &AlignedBuf) {
        unsafe { wgx_flush(buf.as_ptr(), buf.capacity() as u32) }
    }
    fn set_hardware_aa(&mut self,on:bool)->bool {unsafe {wgx_set_aa(on as i32)!=0}}
    fn set_aa_preset(&mut self,preset:u8)->bool {unsafe {wgx_set_aa_preset(preset as i32)!=0}}
    fn frame_passes(&self)->u32 {if unsafe {wgx_aa_on()}!=0 {2} else {1}}
    fn next_pass(&mut self,clear:[u8;4]) {unsafe {wgx_next_pass(clear.as_ptr())}}
    fn rtt_max(&self) -> (u32, u32) { (640, 528) }
    fn rtt_begin(&mut self, x0: u32, y0: u32, w: u32, h: u32, clear: [u8; 4]) -> bool {
        unsafe {
            wgx_set_mask_alpha_fix(crate::backend::m95_render_flags());
            wgx_rtt_begin(x0, y0, w, h, clear.as_ptr()) != 0
        }
    }
    fn rtt_end(&mut self, dst: &mut AlignedBuf, tex_w: u32, tex_h: u32, x0: u32, y0: u32, w: u32, h: u32) {
        assert!(dst.len() >= crate::texels::tiled_size(tex_w, tex_h), "M60 copy target too small");
        unsafe { wgx_rtt_end(dst.as_mut_slice().as_mut_ptr(), tex_w, tex_h, x0, y0, w, h) }
    }
    fn rtt_counts(&self) -> [u32; 2] { let mut o = [0u32; 2]; unsafe { wgx_rtt_counts(o.as_mut_ptr()) }; o }
    fn m144_diff_backdrop(&mut self) -> bool {
        let need = unsafe { wgx_m144_diff_bytes() } as usize;
        if self.diff.as_ref().is_none_or(|b| b.len() < need) {
            self.diff = None;
            let _memtag = crate::memtag::scope(crate::memtag::TEXTURE);
            self.diff = AlignedBuf::new(need);
        }
        match self.diff.as_mut() {
            Some(b) => unsafe { wgx_m144_diff_backdrop(b.as_mut_slice().as_mut_ptr(), b.len() as u32) != 0 },
            None => unsafe { wgx_m144_diff_backdrop(std::ptr::null_mut(), 0) != 0 },
        }
    }
    fn m144_diff_release(&mut self) -> usize {
        // the GPU may still read it: only between frames (the caller has synced)
        self.diff.take().map_or(0, |b| b.len())
    }
    fn m144_diff_counts(&self) -> [u32; 4] {
        let mut o = [0u32; 6];
        unsafe { wgx_m144_diff_stats(o.as_mut_ptr()) };
        [o[0], o[1], o[2], self.diff.as_ref().map_or(0, |b| b.len() as u32)]
    }
    fn begin_frame(&mut self, clear: [u8; 4]) {
        unsafe {
            wgx_set_mask_alpha_fix(crate::backend::m95_render_flags());
            wgx_begin_frame(clear.as_ptr())
        }
    }
    fn draw(&mut self, p: &DrawParams, v: Verts<'_>) {
        match v {
            Verts::Indexed { buf, count, idx, uni: None } => unsafe {
                wgx_draw_indexed(p, buf.as_ptr() as *const GxVertex, idx.as_ptr(), idx.len() as u32, count as u32)
            },
            // Mission 144 (F2): positions + one colour (stride-0 colour array)
            Verts::Indexed { buf, count, idx, uni: Some(_) } => unsafe {
                wgx_draw_indexed_uni(p, buf.as_ptr(), idx.as_ptr(), idx.len() as u32, count as u32)
            },
            Verts::Direct(d) => unsafe { wgx_draw_direct(p, d.as_ptr(), d.len() as u32) },
        }
    }
    fn draw_dl(&mut self, p: &DrawParams, v: Verts<'_>, list: &AlignedBuf, bytes: u32) {
        match v {
            Verts::Indexed { buf, count, idx, uni } => unsafe {
                wgx_draw_indexed_dl(p, buf.as_ptr(), uni.is_some() as i32, list.as_ptr(), bytes, idx.len() as u32, count as u32)
            },
            Verts::Direct(_) => self.draw(p, v),
        }
    }
    fn dl_supported(&self) -> bool {
        true
    }
    fn dl_flush(&mut self, list: &AlignedBuf, bytes: u32) {
        unsafe { wgx_dl_flush(list.as_ptr(), bytes) }
    }
    fn end_frame(&mut self) {
        unsafe { wgx_end_frame() }
    }
    fn gpu_busy(&self) -> bool {
        unsafe { wgx_gpu_busy() != 0 }
    }
    fn s3d_begin(&mut self, m: &[f32; 6], w: u32, h: u32) {
        unsafe { wgx_s3d_begin(m.as_ptr(), w, h) }
    }
    fn s3d_clear(&mut self, rgba: [u8; 4], color: bool, depth: Option<f32>) {
        unsafe { wgx_s3d_clear(rgba.as_ptr(), color as i32, depth.is_some() as i32, crate::s3dgx::zv(depth.unwrap_or(1.0))) }
    }
    fn s3d_draw(&mut self, p: &crate::s3dgx::P3d, v: &[crate::s3dgx::V3d]) {
        unsafe { wgx_s3d_draw(p, v.as_ptr(), v.len() as u32) }
    }
    fn s3d_end(&mut self) {
        unsafe { wgx_s3d_end() }
    }
    fn sync_gpu(&mut self) {
        unsafe { wgx_sync() }
    }
}
