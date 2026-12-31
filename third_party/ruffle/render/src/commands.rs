use crate::backend::ShapeHandle;
use crate::bitmap::{BitmapHandle, PixelRegion, PixelSnapping};
use crate::matrix::Matrix;
use crate::pixel_bender::PixelBenderShaderHandle;
use crate::transform::Transform;
use swf::{BlendMode, Color};

pub trait CommandHandler {
    fn render_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    );
    fn render_stage3d(&mut self, bitmap: BitmapHandle, transform: Transform);
    fn render_shape(&mut self, shape: ShapeHandle, transform: Transform);
    fn render_alpha_mask(&mut self, maskee_commands: CommandList, mask_commands: CommandList);
    fn draw_rect(&mut self, color: Color, matrix: Matrix);
    fn draw_line(&mut self, color: Color, matrix: Matrix);
    fn draw_line_rect(&mut self, color: Color, matrix: Matrix);
    fn push_mask(&mut self);
    fn activate_mask(&mut self);
    fn deactivate_mask(&mut self);
    fn pop_mask(&mut self);

    fn blend(&mut self, commands: CommandList, blend_mode: RenderBlendMode);
}

/// Holds either a normal BlendMode, or the shader for BlendMode.SHADER.
///
/// We cannot store the `PixelBenderShaderHandle` directly in `ExtendedBlendMode`,
/// since we need to remember the shader even if the blend mode is changed
/// to something else (so that the shader will still be used if we switch back)
#[derive(Debug, Clone)]
pub enum RenderBlendMode {
    Builtin(BlendMode),
    Shader(PixelBenderShaderHandle),
}

/// WiiFlash Mission 138: command-vector reuse between frames (see `CommandList::wiiflash_reused`).
pub static WIIFLASH_M138_CMD_REUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Frames whose list reused a kept vector.
pub static WIIFLASH_M138_CMD_REUSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Most commands a kept vector may hold room for (bounded: larger ones are freed as before).
pub const WIIFLASH_M138_CMD_KEEP_MAX: usize = 4096;
thread_local! {
    static WIIFLASH_M138_CMD_SLOT: std::cell::RefCell<Vec<Command>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// WiiFlash Mission 149 (H): decaying high-water mark of the commands per frame (each frame: max(len, hw - hw/32)).
static WIIFLASH_M149_CMD_HW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// WiiFlash Mission 149 (H): retention by recent use above the fixed 4,096-command cap. Default OFF: in the PC census
/// (Bloons TD5 300 frames, the heaviest list, 960 KiB) no frame's list exceeded the cap through `execute` (kept 0,
/// given up 0), so no benefit was measured, and it would hold more memory than the M138 cap. Switch kept
/// (m149-cmdkeep-on.txt).
pub static WIIFLASH_M149_CMD_KEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// WiiFlash Mission 149 (H): [frames whose list exceeded the M138 cap and was kept, kept vectors given up (spike over)]
pub static WIIFLASH_M149_CMD_STATS: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];

/// Keeps the larger of `v` (emptied) and the vector already kept, at most WIIFLASH_M138_CMD_KEEP_MAX commands.
/// WiiFlash Mission 149 (H): a vector above that cap is kept too while frames keep needing it (capacity within 2x the
/// decaying high-water mark of recent frames' command counts, `len` = this frame's): a game drawing 20,000 commands
/// every frame no longer rebuilds its list by doubling every frame (about 1 MiB of block churn per frame); after a
/// one-off spike the mark decays (1/32 per frame) and the large vector is given up.
fn wiiflash_m138_recycle(mut v: Vec<Command>, len: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    let keep149 = WIIFLASH_M149_CMD_KEEP.load(Relaxed);
    let hw = if keep149 {
        let old = WIIFLASH_M149_CMD_HW.load(Relaxed);
        let hw = len.max(old - old / 32);
        WIIFLASH_M149_CMD_HW.store(hw, Relaxed);
        hw
    } else {
        0
    };
    let over = v.capacity() > WIIFLASH_M138_CMD_KEEP_MAX;
    if !WIIFLASH_M138_CMD_REUSE.load(Relaxed)
        || v.capacity() == 0
        || (over && (!keep149 || v.capacity() > 2 * hw.max(WIIFLASH_M138_CMD_KEEP_MAX)))
    {
        if over && keep149 {
            WIIFLASH_M149_CMD_STATS[1].fetch_add(1, Relaxed);
        }
        return;
    }
    if over {
        WIIFLASH_M149_CMD_STATS[0].fetch_add(1, Relaxed);
    }
    v.clear();
    WIIFLASH_M138_CMD_SLOT.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if v.capacity() > s.capacity() {
                *s = v;
            }
        }
    });
}

/// WiiFlash Mission 138: frees the kept command vector (session end, memory recovery). Returns the bytes freed.
pub fn wiiflash_m138_release_commands() -> usize {
    WIIFLASH_M138_CMD_SLOT.with(|s| {
        s.try_borrow_mut()
            .map(|mut s| {
                let n = s.capacity() * std::mem::size_of::<Command>();
                *s = Vec::new();
                n
            })
            .unwrap_or(0)
    })
}

/// WiiFlash Mission 155.2: parts made for lists whose block could not grow.
pub static WIIFLASH_M1552_CMD_PARTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[derive(Debug, Default, Clone)]
pub struct CommandList {
    pub commands: Vec<Command>,
    /// WiiFlash Mission 155.2 (H): the commands after those in `commands`, in parts of 16, when its block could not grow
    /// at all (before: SWFii ended there). Empty otherwise.
    pub wiiflash_more: Vec<Vec<Command>>,

    /// The number of mask regions in the process of being drawn.
    /// This is used to discard drawing commands of nested maskers, which Flash does not support.
    maskers_in_progress: u32,
}

impl CommandList {
    /// WiiFlash Mission 153 (C1): room for one more command. A refused doubling is followed by a small exact growth, so a
    /// long list no longer needs a second block of twice its size. No command is ever left out.
    #[inline]
    fn wiiflash_room(&mut self) -> &mut Vec<Command> {
        if !self.wiiflash_more.is_empty() || self.commands.len() == self.commands.capacity() && self.commands.try_reserve(1).is_err()
            && self.commands.try_reserve_exact(16).is_err()
        {
            return self.wiiflash_part(16);
        }
        &mut self.commands
    }

    /// WiiFlash Mission 155.2: the last part, or a new one of `n` commands.
    #[cold]
    fn wiiflash_part(&mut self, n: usize) -> &mut Vec<Command> {
        if self.wiiflash_more.last().is_none_or(|p| p.len() == p.capacity()) {
            let mut p = Vec::new();
            if p.try_reserve_exact(n).is_ok() && self.wiiflash_more.try_reserve(1).is_ok() {
                self.wiiflash_more.push(p);
                WIIFLASH_M1552_CMD_PARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.wiiflash_more.last_mut().unwrap_or(&mut self.commands)
    }

    /// WiiFlash Mission 155.2: a finished command at the end of the list.
    pub fn wiiflash_push(&mut self, c: Command) {
        self.wiiflash_room().push(c);
    }
    /// WiiFlash Mission 155.2: every command in order.
    pub fn wiiflash_iter(&self) -> impl Iterator<Item = &Command> {
        self.commands.iter().chain(self.wiiflash_more.iter().flatten())
    }

    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    pub fn execute(self, handler: &mut impl CommandHandler) {
        // WiiFlash Mission 138: drained (capacity kept) and handed back for the next frame's list (see wiiflash_reused)
        let mut v = self.commands;
        let wiiflash_len = v.len(); // WiiFlash Mission 149 (H): this frame's command count
        for command in v.drain(..).chain(self.wiiflash_more.into_iter().flatten()) {
            match command {
                Command::RenderBitmap {
                    bitmap,
                    transform,
                    smoothing,
                    pixel_snapping,
                    region,
                } => handler.render_bitmap(bitmap, transform, smoothing, pixel_snapping, region),
                Command::RenderShape { shape, transform } => handler.render_shape(shape, transform),
                Command::RenderStage3D { bitmap, transform } => {
                    handler.render_stage3d(bitmap, transform)
                }
                Command::DrawRect { color, matrix } => handler.draw_rect(color, matrix),
                Command::DrawLine { color, matrix } => handler.draw_line(color, matrix),
                Command::DrawLineRect { color, matrix } => handler.draw_line_rect(color, matrix),
                Command::PushMask => handler.push_mask(),
                Command::ActivateMask => handler.activate_mask(),
                Command::DeactivateMask => handler.deactivate_mask(),
                Command::PopMask => handler.pop_mask(),
                Command::Blend(commands, blend_mode) => handler.blend(commands, blend_mode),
                Command::RenderAlphaMask {
                    maskee_commands,
                    mask_commands,
                } => handler.render_alpha_mask(maskee_commands, mask_commands),
            }
        }
        wiiflash_m138_recycle(v, wiiflash_len);
    }

    /// WiiFlash Mission 138 (A, B): the frame's list in the vector of an earlier executed list (cleared, its capacity
    /// kept) instead of a new one that grows by doubling while the frame is built (about ten reallocations of up to
    /// tens of KiB per frame: allocation churn of mid-size blocks, and an infallible growth that ended the program when
    /// the heap refused it). Same commands in the same order. Switch m138-cmdreuse-off.txt.
    pub fn wiiflash_reused() -> Self {
        let commands = if WIIFLASH_M138_CMD_REUSE.load(std::sync::atomic::Ordering::Relaxed) {
            WIIFLASH_M138_CMD_SLOT.with(|s| s.try_borrow_mut().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default())
        } else {
            Vec::new()
        };
        if commands.capacity() != 0 {
            WIIFLASH_M138_CMD_REUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Self { commands, ..Default::default() }
    }

    /// WiiFlash Mission 96: `execute` without consuming the list, for a renderer that replays one frame's list twice
    /// (the Wii's two-pass anti-aliasing). Each command reaches the handler exactly as `execute` passes it: handles are
    /// reference-count clones (no allocation), transforms and colours are copied; only a nested list (blend modes,
    /// alpha masks) is cloned, because the handler takes it by value. Before M96 the whole list was deep-copied for the
    /// first pass every frame (one Vec of every command plus every nested list).
    pub fn execute_ref(&self, handler: &mut impl CommandHandler) {
        for command in self.wiiflash_iter() {
            match command {
                Command::RenderBitmap {
                    bitmap,
                    transform,
                    smoothing,
                    pixel_snapping,
                    region,
                } => handler.render_bitmap(bitmap.clone(), transform.clone(), *smoothing, *pixel_snapping, *region),
                Command::RenderShape { shape, transform } => handler.render_shape(shape.clone(), transform.clone()),
                Command::RenderStage3D { bitmap, transform } => {
                    handler.render_stage3d(bitmap.clone(), transform.clone())
                }
                Command::DrawRect { color, matrix } => handler.draw_rect(color.clone(), *matrix),
                Command::DrawLine { color, matrix } => handler.draw_line(color.clone(), *matrix),
                Command::DrawLineRect { color, matrix } => handler.draw_line_rect(color.clone(), *matrix),
                Command::PushMask => handler.push_mask(),
                Command::ActivateMask => handler.activate_mask(),
                Command::DeactivateMask => handler.deactivate_mask(),
                Command::PopMask => handler.pop_mask(),
                Command::Blend(commands, blend_mode) => handler.blend(commands.clone(), blend_mode.clone()),
                Command::RenderAlphaMask {
                    maskee_commands,
                    mask_commands,
                } => handler.render_alpha_mask(maskee_commands.clone(), mask_commands.clone()),
            }
        }
    }

    pub fn drawing_mask(&self) -> bool {
        self.maskers_in_progress > 0
    }
}

impl CommandHandler for CommandList {
    #[inline]
    fn render_bitmap(
        &mut self,
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    ) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::RenderBitmap {
                bitmap,
                transform,
                smoothing,
                pixel_snapping,
                region,
            });
        }
    }

    #[inline]
    fn render_stage3d(&mut self, bitmap: BitmapHandle, transform: Transform) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::RenderStage3D { bitmap, transform });
        }
    }

    #[inline]
    fn render_shape(&mut self, shape: ShapeHandle, transform: Transform) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::RenderShape { shape, transform });
        }
    }

    fn render_alpha_mask(&mut self, maskee_commands: CommandList, mask_commands: CommandList) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::RenderAlphaMask {
                maskee_commands,
                mask_commands,
            });
        }
    }

    #[inline]
    fn draw_rect(&mut self, color: Color, matrix: Matrix) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::DrawRect { color, matrix });
        }
    }

    #[inline]
    fn draw_line(&mut self, color: Color, matrix: Matrix) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::DrawLine { color, matrix });
        }
    }

    #[inline]
    fn draw_line_rect(&mut self, color: Color, matrix: Matrix) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::DrawLineRect { color, matrix });
        }
    }

    #[inline]
    fn push_mask(&mut self) {
        if self.maskers_in_progress == 0 {
            self.wiiflash_room().push(Command::PushMask);
        }
        self.maskers_in_progress += 1;
    }

    #[inline]
    fn activate_mask(&mut self) {
        self.maskers_in_progress -= 1;
        if self.maskers_in_progress == 0 {
            self.wiiflash_room().push(Command::ActivateMask);
        }
    }

    #[inline]
    fn deactivate_mask(&mut self) {
        if self.maskers_in_progress == 0 {
            self.wiiflash_room().push(Command::DeactivateMask);
        }
        self.maskers_in_progress += 1;
    }

    #[inline]
    fn pop_mask(&mut self) {
        self.maskers_in_progress -= 1;
        if self.maskers_in_progress == 0 {
            self.wiiflash_room().push(Command::PopMask);
        }
    }

    #[inline]
    fn blend(&mut self, commands: CommandList, blend_mode: RenderBlendMode) {
        if self.maskers_in_progress <= 1 {
            self.wiiflash_room().push(Command::Blend(commands, blend_mode));
        }
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    RenderBitmap {
        bitmap: BitmapHandle,
        transform: Transform,
        smoothing: bool,
        pixel_snapping: PixelSnapping,
        region: PixelRegion,
    },
    RenderStage3D {
        bitmap: BitmapHandle,
        transform: Transform,
    },
    RenderShape {
        shape: ShapeHandle,
        transform: Transform,
    },
    RenderAlphaMask {
        maskee_commands: CommandList,
        mask_commands: CommandList,
    },
    DrawRect {
        color: Color,
        matrix: Matrix,
    },
    DrawLine {
        color: Color,
        matrix: Matrix,
    },
    DrawLineRect {
        color: Color,
        matrix: Matrix,
    },
    PushMask,
    ActivateMask,
    DeactivateMask,
    PopMask,
    Blend(CommandList, RenderBlendMode),
}

#[cfg(test)]
mod wiiflash_tests {
    use super::*;
    #[test]
    fn m1552_command_parts_keep_the_order() {
        let mut l = CommandList::new();
        let add = |l: &mut CommandList, i: u32| Command::DrawRect { color: Color::from_rgba(i), matrix: Matrix::IDENTITY }.clone_into_list(l);
        for i in 0..5 {
            add(&mut l, i);
        }
        l.wiiflash_part(3); // as if the block could not grow
        for i in 5..100 {
            add(&mut l, i);
        }
        assert!(l.wiiflash_more.len() > 1);
        let mut copy = CommandList::new();
        l.execute_ref(&mut copy);
        let ids = |l: &CommandList| -> Vec<u32> {
            l.wiiflash_iter().map(|c| match c { Command::DrawRect { color, .. } => color.to_rgba(), _ => panic!() }).collect()
        };
        assert_eq!(ids(&l), (0..100).collect::<Vec<_>>());
        let mut copy2 = CommandList::new();
        l.execute(&mut copy2);
        assert_eq!(ids(&copy), ids(&copy2));
        assert_eq!(copy2.wiiflash_iter().count(), 100);
    }
    impl Command {
        fn clone_into_list(self, l: &mut CommandList) {
            l.wiiflash_push(self);
        }
    }
}
