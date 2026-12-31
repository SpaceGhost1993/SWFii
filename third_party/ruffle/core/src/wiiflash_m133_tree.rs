//! WiiFlash Mission 133 (diagnostics, PC harness only): a text dump of the display list, used to find which display
//! object draws a wrong picture. Never called by the Wii player (the linker drops it). Bounded: at most MAX_LINES lines.
use crate::display_object::{BoundsMode, DisplayObject, TDisplayObject, TDisplayObjectContainer};
use crate::player::Player;
use std::fmt::Write as _;

const MAX_LINES: usize = 4000;

pub fn dump(player: &mut Player) -> String {
    player.mutate_with_update_context(|context| {
        let mut out = String::new();
        let mut lines = 0usize;
        let stage: DisplayObject<'_> = context.stage.into();
        walk(stage, 0, &mut out, &mut lines);
        if lines >= MAX_LINES {
            out.push_str("... (truncated)\n");
        }
        out
    })
}

fn walk<'gc>(o: DisplayObject<'gc>, level: usize, out: &mut String, lines: &mut usize) {
    if *lines >= MAX_LINES {
        return;
    }
    *lines += 1;
    let b = o.world_bounds(BoundsMode::Engine);
    let m = o.local_to_global_matrix();
    let kind = if o.as_movie_clip().is_some() {
        "clip"
    } else if o.as_container().is_some() {
        "container"
    } else if o.as_edit_text().is_some() {
        "text"
    } else if o.as_bitmap().is_some() {
        "bitmap"
    } else {
        "other"
    };
    let _ = write!(
        out,
        "{:indent$}d{} id{} {} name={} vis={} a={:.2} clip={} bounds=({:.1},{:.1})-({:.1},{:.1}) tx={:.1} ty={:.1} sx={:.3} sy={:.3}",
        "",
        o.depth(),
        o.id(),
        kind,
        o.name().map(|n| n.to_string()).unwrap_or_default(),
        o.visible() as u8,
        o.alpha(),
        o.clip_depth(),
        b.x_min.to_pixels(),
        b.y_min.to_pixels(),
        b.x_max.to_pixels(),
        b.y_max.to_pixels(),
        m.tx.to_pixels(),
        m.ty.to_pixels(),
        m.a,
        m.d,
        indent = level * 2
    );
    if let Some(mc) = o.as_movie_clip() {
        let _ = write!(out, " frame {}/{}", mc.current_frame(), mc.header_frames());
    }
    if o.masker().is_some() {
        out.push_str(" masked-by-object");
    }
    if o.maskee().is_some() {
        out.push_str(" is-mask");
    }
    if let Some(r) = o.scroll_rect() {
        let _ = write!(out, " scrollRect=({:.1},{:.1})-({:.1},{:.1})", r.x_min.to_pixels(), r.y_min.to_pixels(), r.x_max.to_pixels(), r.y_max.to_pixels());
    }
    out.push('\n');
    if let Some(c) = o.as_container() {
        for child in c.iter_render_list() {
            walk(child, level + 1, out, lines);
        }
    }
}

/// Mission 152 (PC harness, DEBUG CHECKPOINT ONLY, never gameplay evidence): moves the first display object with this
/// name by (dx, dy) pixels in its parent. Used to stand at a bonus door that is long to reach. True = found.
pub fn debug_move_by(player: &mut Player, name: &str, dx: f64, dy: f64) -> bool {
    use swf::Twips;
    fn find<'gc>(o: DisplayObject<'gc>, name: &str) -> Option<DisplayObject<'gc>> {
        if o.name().is_some_and(|n| n.to_string() == name) {
            return Some(o);
        }
        let c = o.as_container()?;
        c.iter_render_list().find_map(|child| find(child, name))
    }
    player.mutate_with_update_context(|context| {
        let stage: DisplayObject<'_> = context.stage.into();
        let Some(o) = find(stage, name) else { return false };
        o.set_x(o.x() + Twips::from_pixels(dx));
        o.set_y(o.y() + Twips::from_pixels(dy));
        true
    })
}
