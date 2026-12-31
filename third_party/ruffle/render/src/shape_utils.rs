use crate::matrix::Matrix;
use enum_map::Enum;
use ruffle_wstr::{FromWStr, WStr};
use smallvec::SmallVec;
use swf::{CharacterId, FillStyle, LineStyle, Rectangle, Shape, ShapeRecord, Twips};

/// Controls the accuracy of the approximated quadratic curve, when splitting up a cubic curve
const CUBIC_CURVE_TOLERANCE: f64 = 0.01;

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FillRule {
    EvenOdd,
    NonZero,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Enum, Hash)]
pub enum GradientType {
    Linear,
    Radial,
    Focal,
}

impl FromWStr for FillRule {
    type Err = ();

    fn from_wstr(s: &WStr) -> Result<Self, Self::Err> {
        if s == b"evenOdd" {
            Ok(FillRule::EvenOdd)
        } else if s == b"nonZero" {
            Ok(FillRule::NonZero)
        } else {
            Err(())
        }
    }
}

#[cfg(feature = "tessellator")]
impl From<FillRule> for lyon::path::FillRule {
    fn from(rule: FillRule) -> lyon::path::FillRule {
        match rule {
            FillRule::EvenOdd => lyon::path::FillRule::EvenOdd,
            FillRule::NonZero => lyon::path::FillRule::NonZero,
        }
    }
}

impl FillRule {
    pub fn from_flags(flags: swf::ShapeFlag) -> Self {
        if flags.contains(swf::ShapeFlag::NON_ZERO_WINDING_RULE) {
            Self::NonZero
        } else {
            Self::EvenOdd
        }
    }

    pub fn hit_test(self, winding_number: i32) -> bool {
        match self {
            Self::EvenOdd => winding_number & 0b1 != 0,
            Self::NonZero => winding_number != 0,
        }
    }
}

pub fn calculate_shape_bounds(shape_records: &[swf::ShapeRecord]) -> swf::Rectangle<Twips> {
    let mut bounds = swf::Rectangle {
        x_min: Twips::new(i32::MAX),
        y_min: Twips::new(i32::MAX),
        x_max: Twips::new(i32::MIN),
        y_max: Twips::new(i32::MIN),
    };
    let mut cursor = swf::Point::ZERO;
    for record in shape_records {
        match record {
            swf::ShapeRecord::StyleChange(style_change) => {
                if let Some(move_to) = &style_change.move_to {
                    cursor = *move_to;
                    bounds.x_min = bounds.x_min.min(cursor.x);
                    bounds.x_max = bounds.x_max.max(cursor.x);
                    bounds.y_min = bounds.y_min.min(cursor.y);
                    bounds.y_max = bounds.y_max.max(cursor.y);
                }
            }
            swf::ShapeRecord::StraightEdge { delta } => {
                cursor += *delta;
                bounds.x_min = bounds.x_min.min(cursor.x);
                bounds.x_max = bounds.x_max.max(cursor.x);
                bounds.y_min = bounds.y_min.min(cursor.y);
                bounds.y_max = bounds.y_max.max(cursor.y);
            }
            swf::ShapeRecord::CurvedEdge {
                control_delta,
                anchor_delta,
            } => {
                cursor += *control_delta;
                let control = cursor;
                cursor += *anchor_delta;
                let anchor = cursor;
                bounds = bounds.union(&quadratic_curve_bounds(
                    cursor,
                    Twips::ZERO,
                    control,
                    anchor,
                ));
            }
        }
    }
    if bounds.x_max < bounds.x_min || bounds.y_max < bounds.y_min {
        bounds = Default::default();
    }
    bounds
}

/// WiiFlash Mission 62: exact-size DrawCommand lists in shape conversion (true = on). Off = Ruffle's original
/// `collect()`, which grows each list by doubling (4, 8, ... 2048, 4096 commands).
pub static WIIFLASH_M62_EXACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Mission 62: collects a path's commands into one allocation of exactly the needed size (M62 on), or as Ruffle did.
/// `make` is called twice when on: once to count (no allocation), once to fill; both yield the same commands.
fn m62_commands<I: Iterator<Item = DrawCommand>>(make: impl Fn() -> I) -> Vec<DrawCommand> {
    if WIIFLASH_M62_EXACT.load(std::sync::atomic::Ordering::Relaxed) {
        let n = make().count();
        let mut v = Vec::with_capacity(n);
        v.extend(make());
        debug_assert_eq!(v.len(), v.capacity());
        v
    } else {
        make().collect()
    }
}

/// WiiFlash Mission 147 (A3, switch m147-shape-off.txt): the shape converter hands its path segments to the tessellator
/// as they are (moved: 12 bytes per point) instead of copying every fill path into one exact-size `Vec<DrawCommand>` (28
/// bytes per command, one contiguous block). Physical beta 1.46 FATAL (Fancy Pants World 2, level 2): that copy was
/// 596,428 B (21,301 commands of one fill path) on a heap whose largest free block was 288 KiB. Off = M62 exact lists.
pub static WIIFLASH_M147_SHAPE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// WiiFlash Mission 147 (A3): a path's drawing commands: a list (Drawing API, glyphs, tests, M147 off) or the converter's
/// segments, which yield exactly the commands `PathSegment::to_draw_commands` yields, in the same order.
#[derive(Clone, Debug)]
pub struct PathCommands {
    inner: PathCommandsInner,
    count: usize,
}

#[derive(Clone, Debug)]
enum PathCommandsInner {
    List(Vec<DrawCommand>),
    Segments(SegList),
}

impl PathCommands {
    fn from_segments(segments: SegList) -> Self {
        let count = segments.iter().map(PathSegment::command_count).sum();
        Self { inner: PathCommandsInner::Segments(segments), count }
    }

    /// Number of commands.
    #[inline]
    pub fn len(&self) -> usize {
        self.count
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The commands, in order (by value: every command is a few points).
    pub fn iter(&self) -> PathCommandsIter<'_> {
        match &self.inner {
            PathCommandsInner::List(v) => PathCommandsIter::List(v.iter()),
            PathCommandsInner::Segments(s) => PathCommandsIter::Segments(SegmentCommands { segs: s, s: 0, r: 0, p: 0 }),
        }
    }

    /// The commands as one slice, when they are stored as one list.
    pub fn as_slice(&self) -> Option<&[DrawCommand]> {
        match &self.inner {
            PathCommandsInner::List(v) => Some(v),
            PathCommandsInner::Segments(_) => None,
        }
    }

    /// True when the commands are the converter's segments (Mission 147).
    pub fn is_segmented(&self) -> bool {
        matches!(self.inner, PathCommandsInner::Segments(_))
    }

    /// Bytes of the largest single block holding these commands (diagnostics, tests).
    pub fn largest_block(&self) -> usize {
        match &self.inner {
            PathCommandsInner::List(v) => v.capacity() * std::mem::size_of::<DrawCommand>(),
            PathCommandsInner::Segments(s) => s
                .iter()
                .map(|g| g.points.largest_block())
                .max()
                .unwrap_or(0)
                .max(s.largest_block()),
        }
    }

    /// The commands as a list.
    pub fn to_vec(&self) -> Vec<DrawCommand> {
        self.iter().collect()
    }
}

impl From<Vec<DrawCommand>> for PathCommands {
    fn from(v: Vec<DrawCommand>) -> Self {
        let count = v.len();
        Self { inner: PathCommandsInner::List(v), count }
    }
}

#[cfg(test)]
impl PartialEq for PathCommands {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count && self.iter().eq(other.iter())
    }
}

/// WiiFlash Mission 147 (A3): iterator over a path's commands.
pub enum PathCommandsIter<'a> {
    List(std::slice::Iter<'a, DrawCommand>),
    Segments(SegmentCommands<'a>),
}

impl Iterator for PathCommandsIter<'_> {
    type Item = DrawCommand;
    #[inline]
    fn next(&mut self) -> Option<DrawCommand> {
        match self {
            PathCommandsIter::List(i) => i.next().cloned(),
            PathCommandsIter::Segments(i) => i.next(),
        }
    }
}

/// WiiFlash Mission 147 (A3): the commands of a list of segments (what `PathSegment::to_draw_commands` yields for each).
pub struct SegmentCommands<'a> {
    segs: &'a SegList,
    s: usize,
    /// run and point within the segment (Mission 153)
    r: usize,
    p: usize,
}

impl SegmentCommands<'_> {
    /// The next point of segment `seg`, in order (None = its end).
    #[inline]
    fn point(&mut self, seg: &PathSegment) -> Option<Point> {
        loop {
            let run = seg.points.run(self.r)?;
            if let Some(p) = run.get(self.p) {
                self.p += 1;
                return Some(*p);
            }
            self.r += 1;
            self.p = 0;
        }
    }
}

impl Iterator for SegmentCommands<'_> {
    type Item = DrawCommand;
    #[inline]
    fn next(&mut self) -> Option<DrawCommand> {
        loop {
            let seg = self.segs.get(self.s)?;
            if self.r == 0 && self.p == 0 {
                assert!(!seg.is_empty());
                let first = self.point(seg)?;
                return Some(DrawCommand::MoveTo(first.into()));
            }
            match self.point(seg) {
                Some(point @ Point { is_bezier_control: false, .. }) => return Some(DrawCommand::LineTo(point.into())),
                Some(control) => {
                    let end = self.point(seg).expect("Bezier without endpoint");
                    return Some(DrawCommand::QuadraticCurveTo { control: control.into(), anchor: end.into() });
                }
                None => {
                    self.s += 1;
                    self.r = 0;
                    self.p = 0;
                }
            }
        }
    }
}

impl IntoIterator for PathCommands {
    type Item = DrawCommand;
    type IntoIter = std::vec::IntoIter<DrawCommand>;
    fn into_iter(self) -> Self::IntoIter {
        match self.inner {
            PathCommandsInner::List(v) => v.into_iter(),
            PathCommandsInner::Segments(_) => self.to_vec().into_iter(),
        }
    }
}

/// `DrawPath` represents a solid fill or a stroke.
/// Fills are always closed paths, while strokes may be open or closed.
/// Closed paths will have the first point equal to the last point.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub enum DrawPath<'a> {
    Stroke {
        style: &'a LineStyle,
        is_closed: bool,
        commands: PathCommands,
    },
    Fill {
        style: &'a FillStyle,
        commands: PathCommands,
        winding_rule: FillRule,
    },
}

/// `DistilledShape` represents a ready-to-be-consumed collection of paths (both fills and strokes)
/// that has been converted down from another source (such as SWF's `swf::Shape` format).
#[derive(Clone, Debug)]
pub struct DistilledShape<'a> {
    pub paths: Vec<DrawPath<'a>>,
    pub shape_bounds: Rectangle<Twips>,
    pub edge_bounds: Rectangle<Twips>,
    pub id: CharacterId,
}

impl<'a> From<&'a swf::Shape> for DistilledShape<'a> {
    fn from(shape: &'a Shape) -> Self {
        Self {
            paths: ShapeConverter::from_shape(shape).into_commands(),
            shape_bounds: shape.shape_bounds,
            edge_bounds: shape.edge_bounds,
            id: shape.id,
        }
    }
}

/// WiiFlash Mission 147 (A3b): conversions refused for want of memory, the bytes asked for by the last refusal.
pub mod m147_convert {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};
    /// set by `wiiflash_try_from` for its own conversion (the player thread converts shapes one at a time)
    pub(crate) static FALLIBLE: AtomicBool = AtomicBool::new(false);
    pub(crate) static REFUSED_NOW: AtomicUsize = AtomicUsize::new(0);
    pub static REFUSED: AtomicU32 = AtomicU32::new(0);
    pub static LAST_BYTES: AtomicUsize = AtomicUsize::new(0);
    /// shapes converted straight from their tag (no parsed record list)
    pub static STREAMED: AtomicU32 = AtomicU32::new(0);
    pub fn line() -> String {
        use std::sync::atomic::Ordering::Relaxed;
        format!("shape conversions refused {} (last {} B), streamed from the tag {}", REFUSED.load(Relaxed), LAST_BYTES.load(Relaxed),
            STREAMED.load(Relaxed))
    }
}

/// WiiFlash Mission 147 (A3b): room for `n` more elements; in a fallible conversion a refusal is recorded (no growth,
/// the conversion stops and is discarded), otherwise the original infallible growth.
#[inline]
fn m147_room<T>(v: &mut Vec<T>, n: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if v.capacity() - v.len() >= n {
        return true;
    }
    if !m147_convert::FALLIBLE.load(Relaxed) {
        v.reserve(n);
        return true;
    }
    if m147_convert::REFUSED_NOW.load(Relaxed) != 0 {
        return false;
    }
    if v.try_reserve(n).is_ok() || v.try_reserve_exact(n).is_ok() {
        return true;
    }
    m147_convert::REFUSED_NOW.store(((v.len() + n) * std::mem::size_of::<T>()).max(1), Relaxed);
    false
}

impl<'a> DistilledShape<'a> {
    /// WiiFlash Mission 147 (A3b): the conversion with fallible growth: Err(bytes of the refused request) when the
    /// allocator refused (nothing partial is returned: the caller treats the shape as not built yet and retries it).
    /// With M147 off: the infallible conversion.
    pub fn wiiflash_try_from(shape: &'a swf::Shape) -> Result<Self, usize> {
        use std::sync::atomic::Ordering::Relaxed;
        if !WIIFLASH_M147_SHAPE.load(Relaxed) {
            return Ok(shape.into());
        }
        m147_convert::REFUSED_NOW.store(0, Relaxed);
        m147_convert::FALLIBLE.store(true, Relaxed);
        let paths = ShapeConverter::from_shape(shape).into_commands();
        m147_convert::FALLIBLE.store(false, Relaxed);
        let refused = m147_convert::REFUSED_NOW.swap(0, Relaxed);
        if refused != 0 {
            drop(paths);
            m147_convert::REFUSED.fetch_add(1, Relaxed);
            m147_convert::LAST_BYTES.store(refused, Relaxed);
            return Err(refused);
        }
        Ok(Self { paths, shape_bounds: shape.shape_bounds, edge_bounds: shape.edge_bounds, id: shape.id })
    }
}

/// WiiFlash Mission 147 (A3c): a DefineShape read from its tag without a record list: the header (styles of the first
/// layer) and the styles of each later layer (NEW_STYLES records, collected by a first pass; few shapes have any), and a
/// cursor that reads the records again for the conversion. The converted paths borrow the styles from here.
pub struct WiiflashShapeSource<'t> {
    pub head: swf::Shape,
    layers: Vec<swf::ShapeStyles>,
    cursor: swf::read::WiiflashShapeCursor<'t>,
}

impl<'t> WiiflashShapeSource<'t> {
    /// First pass: the later layers' styles. Err(bytes) when that list was refused (Err(1): malformed records).
    pub fn new(head: swf::Shape, cursor: swf::read::WiiflashShapeCursor<'t>) -> Result<Self, usize> {
        let mut layers: Vec<swf::ShapeStyles> = Vec::new();
        let mut refused = 0usize;
        let r = cursor.for_each(|rec| {
            if let ShapeRecord::StyleChange(c) = rec {
                if let Some(st) = c.new_styles {
                    if layers.len() == layers.capacity() && layers.try_reserve(1).is_err() {
                        refused = (layers.len() + 1) * std::mem::size_of::<swf::ShapeStyles>();
                        return false;
                    }
                    layers.push(st);
                }
            }
            true
        });
        if refused != 0 {
            return Err(refused);
        }
        if r.is_err() {
            return Err(1);
        }
        Ok(Self { head, layers, cursor })
    }
}

impl<'a> DistilledShape<'a> {
    /// WiiFlash Mission 147 (A3c): `wiiflash_try_from` on a shape read from its tag (the records are read a second
    /// time, one at a time, straight into the converter; the k-th NEW_STYLES record uses the k-th collected layer, which
    /// the same bytes produced). Same paths as converting the parsed shape.
    pub fn wiiflash_try_from_source(src: &'a WiiflashShapeSource<'_>) -> Result<Self, usize> {
        use std::sync::atomic::Ordering::Relaxed;
        m147_convert::REFUSED_NOW.store(0, Relaxed);
        m147_convert::FALLIBLE.store(true, Relaxed);
        let mut conv = ShapeConverter::from_shape(&src.head);
        let mut k = 0usize;
        let mut bad = false;
        let r = src.cursor.for_each(|rec| {
            if m147_convert::REFUSED_NOW.load(Relaxed) != 0 {
                return false;
            }
            let rec = match rec {
                ShapeRecord::StyleChange(c) => M147Rec::Style {
                    move_to: c.move_to,
                    new_styles: if c.new_styles.is_some() {
                        let l = src.layers.get(k);
                        k += 1;
                        if l.is_none() {
                            bad = true;
                            return false;
                        }
                        l
                    } else {
                        None
                    },
                    fill_style_0: c.fill_style_0,
                    fill_style_1: c.fill_style_1,
                    line_style: c.line_style,
                },
                ShapeRecord::StraightEdge { delta } => M147Rec::Straight(delta),
                ShapeRecord::CurvedEdge { control_delta, anchor_delta } => M147Rec::Curved(control_delta, anchor_delta),
            };
            conv.feed(rec)
        });
        let paths = conv.finish();
        m147_convert::FALLIBLE.store(false, Relaxed);
        let refused = m147_convert::REFUSED_NOW.swap(0, Relaxed);
        if refused != 0 {
            drop(paths);
            m147_convert::REFUSED.fetch_add(1, Relaxed);
            m147_convert::LAST_BYTES.store(refused, Relaxed);
            return Err(refused);
        }
        if bad || r.is_err() {
            return Err(1);
        }
        m147_convert::STREAMED.fetch_add(1, Relaxed);
        Ok(Self { paths, shape_bounds: src.head.shape_bounds, edge_bounds: src.head.edge_bounds, id: src.head.id })
    }

    /// WiiFlash Mission 147 (A3b): no paths (a shape whose conversion was refused: registered empty and incomplete).
    pub fn wiiflash_empty(id: swf::CharacterId, bounds: Rectangle<Twips>) -> Self {
        Self { paths: Vec::new(), shape_bounds: bounds.clone(), edge_bounds: bounds, id }
    }
}

/// `DrawCommands` trace the outline of a path.
/// Fills follow the even-odd fill rule, with opposite winding for holes.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(Eq, PartialEq))]
pub enum DrawCommand {
    MoveTo(swf::Point<Twips>),
    LineTo(swf::Point<Twips>),
    QuadraticCurveTo {
        control: swf::Point<Twips>,
        anchor: swf::Point<Twips>,
    },
    CubicCurveTo {
        control_a: swf::Point<Twips>,
        control_b: swf::Point<Twips>,
        anchor: swf::Point<Twips>,
    },
}

impl DrawCommand {
    pub fn end_point(&self) -> swf::Point<Twips> {
        match self {
            DrawCommand::MoveTo(point)
            | DrawCommand::LineTo(point)
            | DrawCommand::QuadraticCurveTo { anchor: point, .. }
            | DrawCommand::CubicCurveTo { anchor: point, .. } => *point,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Point {
    x: Twips,
    y: Twips,
    is_bezier_control: bool,
}

impl From<Point> for swf::Point<Twips> {
    fn from(point: Point) -> Self {
        Self::new(point.x, point.y)
    }
}

/// WiiFlash Mission 143 (F): finished path segments moved instead of copied (copy refused).
pub static WIIFLASH_M143_SEGMENT_MOVED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// WiiFlash Mission 153 (C3): the points of a segment in runs of at most RUN points (4 KiB). One outline of FPAW2 has 33,978
/// points: as one `Vec` every link of two pieces copied both into a new block of their joint size, the last one 407,736
/// bytes (physical FATAL of beta 1.52: that request was the largest the heap refused). Now linking moves the runs of the
/// second piece behind the first one's (small ones are copied into the last run), and no block is above 4 KiB except the
/// list of runs. Same points in the same order.
#[derive(Clone, Debug, Default)]
struct Points {
    first: Vec<Point>,
    /// further runs, in order (none is empty)
    more: Vec<Vec<Point>>,
}
const RUN: usize = 4096 / std::mem::size_of::<Point>();

/// Room for `n` more points (len + n <= RUN), growing by doubling up to one run.
fn run_room(v: &mut Vec<Point>, n: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if v.capacity() - v.len() >= n {
        return true;
    }
    let extra = (v.capacity() * 2).clamp(4, RUN).max(v.len() + n) - v.len();
    if !m147_convert::FALLIBLE.load(Relaxed) {
        v.reserve_exact(extra);
        return true;
    }
    if m147_convert::REFUSED_NOW.load(Relaxed) != 0 {
        return false;
    }
    if v.try_reserve_exact(extra).is_ok() || v.try_reserve_exact(n).is_ok() {
        return true;
    }
    m147_convert::REFUSED_NOW.store((v.len() + n) * std::mem::size_of::<Point>(), Relaxed);
    false
}

impl Points {
    #[inline]
    fn run(&self, i: usize) -> Option<&Vec<Point>> {
        if i == 0 { Some(&self.first) } else { self.more.get(i - 1) }
    }
    fn len(&self) -> usize {
        self.first.len() + self.more.iter().map(Vec::len).sum::<usize>()
    }
    /// one point at most
    fn is_short(&self) -> bool {
        self.first.len() <= 1 && self.more.is_empty()
    }
    fn iter(&self) -> impl '_ + Iterator<Item = &Point> {
        self.first.iter().chain(self.more.iter().flatten())
    }
    fn first(&self) -> Option<&Point> {
        self.first.first()
    }
    fn last(&self) -> Option<&Point> {
        self.more.last().unwrap_or(&self.first).last()
    }
    /// Empties the list; the first run keeps its room.
    fn clear(&mut self) {
        self.first.clear();
        self.more = Vec::new();
    }
    /// false = refused (recorded, see `m147_room`)
    #[inline]
    fn push(&mut self, p: Point) -> bool {
        let last = self.more.last_mut().unwrap_or(&mut self.first);
        if last.len() < RUN {
            if !run_room(last, 1) {
                return false;
            }
            last.push(p);
            return true;
        }
        let mut n = Vec::new();
        if !m147_room(&mut self.more, 1) || !run_room(&mut n, 1) {
            return false;
        }
        n.push(p);
        self.more.push(n);
        true
    }
    fn reverse(&mut self) {
        self.first.reverse();
        for r in self.more.iter_mut() {
            r.reverse();
        }
        if !self.more.is_empty() {
            self.more.reverse();
            // the old first run goes last: rotate it through the list
            for r in self.more.iter_mut().rev() {
                std::mem::swap(&mut self.first, r);
            }
        }
    }
    /// A whole run behind the last one: copied when it fits there, else moved.
    fn add_run(&mut self, r: Vec<Point>) -> bool {
        if r.is_empty() {
            return true;
        }
        let last = self.more.last_mut().unwrap_or(&mut self.first);
        if last.len() + r.len() <= RUN {
            if !run_room(last, r.len()) {
                return false;
            }
            last.extend_from_slice(&r);
            return true;
        }
        if !m147_room(&mut self.more, 1) {
            return false;
        }
        self.more.push(r);
        true
    }
    /// Appends `other` without its first point (the same point as our last). False = refused: the conversion is discarded.
    fn append_tail(&mut self, mut other: Points) -> bool {
        if !other.first.is_empty() {
            other.first.remove(0);
        }
        self.add_run(other.first) && other.more.into_iter().all(|r| self.add_run(r))
    }
    /// Bytes of the largest block.
    fn largest_block(&self) -> usize {
        let runs = self.more.iter().map(Vec::capacity).fold(self.first.capacity(), usize::max);
        (runs * std::mem::size_of::<Point>()).max(self.more.capacity() * std::mem::size_of::<Vec<Point>>())
    }
}

/// A continuous series of edges in a path.
/// Fill segments are directed, because the winding determines the fill-rule.
/// Stroke segments are undirected.
#[derive(Clone, Debug)]
struct PathSegment {
    points: Points,
}

impl PathSegment {
    fn new(start: swf::Point<Twips>) -> Self {
        let mut s = Self { points: Points::default() };
        s.reset(start);
        s
    }

    fn reset(&mut self, start: swf::Point<Twips>) {
        self.points.clear();
        self.points.push(Point {
            x: start.x,
            y: start.y,
            is_bezier_control: false,
        });
    }

    /// Flips the direction of the path segment.
    /// Flash fill paths are dual-sided, with fill style 1 indicating the positive side
    /// and fill style 0 indicating the negative. We have to flip fill style 0 paths
    /// in order to link them to fill style 1 paths.
    fn flip(&mut self) {
        self.points.reverse();
    }

    /// Adds an edge to the end of the path segment.
    fn add_point(&mut self, point: Point) {
        self.points.push(point);
    }

    fn is_empty(&self) -> bool {
        self.points.is_short()
    }

    /// WiiFlash Mission 147 (A3): number of commands `to_draw_commands` yields (MoveTo + one per edge).
    fn command_count(&self) -> usize {
        1 + self.points.iter().skip(1).filter(|p| !p.is_bezier_control).count()
    }

    fn start(&self) -> Option<swf::Point<Twips>> {
        Some((*self.points.first()?).into())
    }

    fn end(&self) -> Option<swf::Point<Twips>> {
        Some((*self.points.last()?).into())
    }

    fn is_closed(&self) -> bool {
        self.start() == self.end()
    }

    fn to_draw_commands(&self) -> impl '_ + Iterator<Item = DrawCommand> {
        assert!(!self.is_empty());
        let mut i = self.points.iter();
        let first = i.next().expect("Points should not be empty");
        std::iter::once(DrawCommand::MoveTo((*first).into())).chain(std::iter::from_fn(move || {
            match i.next() {
                Some(
                    point @ Point {
                        is_bezier_control: false,
                        ..
                    },
                ) => Some(DrawCommand::LineTo((*point).into())),
                Some(
                    point @ Point {
                        is_bezier_control: true,
                        ..
                    },
                ) => {
                    let end = i.next().expect("Bezier without endpoint");
                    Some(DrawCommand::QuadraticCurveTo {
                        control: (*point).into(),
                        anchor: (*end).into(),
                    })
                }
                None => None,
            }
        }))
    }
}

/// WiiFlash Mission 153 (C3): the segments of a path in chunks of SEG_CHUNK (3 KiB on the Wii). FPAW2's shape 1022 has some
/// thousand open segments at once: one list of them was a block of its own of up to 96 KiB, copied at each doubling.
/// Same elements at the same indices as a `Vec` (push, get, swap_remove).
#[derive(Clone, Debug, Default)]
struct SegList {
    /// every chunk but the last is full; none is empty
    chunks: Vec<SegChunk>,
}
const SEG_CHUNK: usize = 128;
#[derive(Clone, Debug, Default)]
struct SegChunk {
    /// First and last point of each segment: `find_link` looks at every open segment for each new one, and reads only this
    /// table (before: two loads through pointers per segment; the first M153 version made a level load 30 % slower).
    ends: Vec<[Twips; 4]>,
    segs: Vec<PathSegment>,
}
impl SegList {
    fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }
    #[inline]
    fn get(&self, i: usize) -> Option<&PathSegment> {
        self.chunks.get(i / SEG_CHUNK)?.segs.get(i % SEG_CHUNK)
    }
    fn iter(&self) -> impl '_ + Iterator<Item = &PathSegment> {
        self.chunks.iter().flat_map(|c| c.segs.iter())
    }
    fn into_iter(self) -> impl Iterator<Item = PathSegment> {
        self.chunks.into_iter().flat_map(|c| c.segs)
    }
    fn ends_of(s: &PathSegment) -> [Twips; 4] {
        // (a segment without a point: its room was refused and the conversion is discarded)
        match (s.start(), s.end()) {
            (Some(a), Some(b)) => [a.x, a.y, b.x, b.y],
            _ => [Twips::ZERO; 4],
        }
    }
    /// The first segment from index `from` on that ends at `start` (true) or begins at `end` (false; `start` is looked at
    /// first). None in `start` / `end`: not wanted.
    fn find_link(&self, from: usize, start: Option<swf::Point<Twips>>, end: Option<swf::Point<Twips>>) -> Option<(usize, bool)> {
        let mut skip = from % SEG_CHUNK;
        for (k, c) in self.chunks.iter().enumerate().skip(from / SEG_CHUNK) {
            for (j, e) in c.ends.iter().enumerate().skip(skip) {
                if let Some(p) = start && e[2] == p.x && e[3] == p.y {
                    return Some((k * SEG_CHUNK + j, true));
                }
                if let Some(p) = end && e[0] == p.x && e[1] == p.y {
                    return Some((k * SEG_CHUNK + j, false));
                }
            }
            skip = 0;
        }
        None
    }
    /// false = refused (recorded, see `m147_room`): the conversion is discarded
    fn push(&mut self, s: PathSegment) -> bool {
        if self.chunks.last().is_none_or(|l| l.segs.len() == SEG_CHUNK) {
            let mut n = SegChunk::default();
            if !m147_room(&mut self.chunks, 1) || !m147_room(&mut n.segs, 1) || !m147_room(&mut n.ends, 1) {
                return false;
            }
            self.chunks.push(n);
        }
        let Some(l) = self.chunks.last_mut() else { return false };
        if !m147_room(&mut l.segs, 1) || !m147_room(&mut l.ends, 1) {
            return false;
        }
        l.ends.push(Self::ends_of(&s));
        l.segs.push(s);
        true
    }
    /// `Vec::swap_remove`
    fn swap_remove(&mut self, i: usize) -> PathSegment {
        let n = self.chunks.len() - 1;
        let l = &mut self.chunks[n];
        let at_end = i == n * SEG_CHUNK + l.segs.len() - 1;
        let (last, e) = (l.segs.pop().expect("no chunk is empty"), l.ends.pop().expect("one entry per segment"));
        if l.segs.is_empty() {
            self.chunks.pop();
        }
        if at_end {
            return last;
        }
        let c = &mut self.chunks[i / SEG_CHUNK];
        c.ends[i % SEG_CHUNK] = e;
        std::mem::replace(&mut c.segs[i % SEG_CHUNK], last)
    }
    fn largest_block(&self) -> usize {
        (self.chunks.iter().map(|c| c.segs.capacity()).max().unwrap_or(0) * std::mem::size_of::<PathSegment>())
            .max(self.chunks.capacity() * std::mem::size_of::<SegChunk>())
    }
}

/// The internal path structure used by ShapeConverter.
///
/// Each path is uniquely identified by its fill/stroke style. But Flash gives
/// the path edges as an "edge soup" -- they can arrive in an arbitrary order.
/// We have to link the edges together for each path. This structure contains
/// a list of path segment, and each time a path segment is added, it will try
/// to merge it with an existing segment.
#[derive(Clone, Debug)]
struct PendingPath {
    /// The list of path segments for this fill/stroke.
    /// For fills, this should turn into a list of closed paths when the shape is complete.
    /// Strokes may or may not be closed.
    segments: SegList,
}

impl PendingPath {
    fn new() -> Self {
        Self { segments: SegList::default() }
    }

    /// Adds a path segment to the path, attempting to link it to existing segments.
    fn add_segment(&mut self, mut new_segment: PathSegment) {
        if !new_segment.is_empty() {
            // Try to link this segment onto existing segments with a matching endpoint.
            // Both the start and the end points of the new segment can be linked.
            let mut start_open = true;
            let mut end_open = true;
            let mut i = 0;
            while start_open || end_open {
                let start = if start_open { new_segment.start() } else { None };
                let end = if end_open { new_segment.end() } else { None };
                let Some((at, before)) = self.segments.find_link(i, start, end) else { break };
                i = at;
                let mut other = self.segments.swap_remove(i);
                // Mission 147 (A3b): refused = the conversion is discarded
                if before {
                    if !other.points.append_tail(new_segment.points) {
                        return;
                    }
                    new_segment = other;
                    start_open = false;
                } else {
                    if !new_segment.points.append_tail(other.points) {
                        return;
                    }
                    end_open = false;
                }
            }
            // The segment can't link to any further segments. Add it to list.
            self.segments.push(new_segment);
        }
    }

    fn push_path(&mut self, segment: PathSegment) {
        self.segments.push(segment);
    }

    fn to_draw_commands(&self) -> impl '_ + Iterator<Item = DrawCommand> {
        self.segments.iter().flat_map(PathSegment::to_draw_commands)
    }
}

#[derive(Clone, Debug)]
pub struct ActivePath {
    style_id: u32,
    segment: PathSegment,
}

impl ActivePath {
    fn new() -> Self {
        Self {
            style_id: 0,
            segment: PathSegment::new(swf::Point::ZERO),
        }
    }

    fn add_point(&mut self, point: Point) {
        self.segment.add_point(point)
    }

    /// WiiFlash Mission 143 (F): the finished segment for the pending path: an exact-size copy (the working segment
    /// keeps its capacity for the next one) when that copy can be reserved, else the segment itself (moved: the same
    /// points, no copy) and a new one-point working segment. Same points either way.
    fn wiiflash_take(&mut self, start: swf::Point<Twips>) -> PathSegment {
        let mut first = Vec::new();
        // (Mission 153: a segment of several runs is moved, never copied)
        if self.segment.points.more.is_empty() && first.try_reserve_exact(self.segment.points.first.len()).is_ok() {
            first.extend_from_slice(&self.segment.points.first);
            self.segment.reset(start);
            PathSegment { points: Points { first, more: Vec::new() } }
        } else {
            WIIFLASH_M143_SEGMENT_MOVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::mem::replace(&mut self.segment, PathSegment::new(start))
        }
    }

    fn flush_fill(&mut self, start: swf::Point<Twips>, pending: &mut [PendingPath], flip: bool) {
        // (Mission 153: the list is missing when its room was refused; the conversion is discarded)
        if self.style_id > 0 && self.style_id as usize <= pending.len() && !self.segment.is_empty() {
            if flip {
                self.segment.flip();
            }
            let seg = self.wiiflash_take(start);
            pending[self.style_id as usize - 1].add_segment(seg);
            return;
        }
        self.segment.reset(start);
    }

    fn flush_stroke(&mut self, start: swf::Point<Twips>, pending: &mut [PendingPath]) {
        if self.style_id > 0 && self.style_id as usize <= pending.len() && !self.segment.is_empty() {
            let seg = self.wiiflash_take(start);
            pending[self.style_id as usize - 1].push_path(seg);
            return;
        }
        self.segment.reset(start);
    }
}

pub struct ShapeConverter<'a> {
    // SWF shape commands.
    iter: std::slice::Iter<'a, swf::ShapeRecord>,

    // Pen position.
    cursor: swf::Point<Twips>,

    // Fill styles and line styles.
    // These change from StyleChangeRecords, and a flush occurs when these change.
    fill_styles: &'a [swf::FillStyle],
    line_styles: &'a [swf::LineStyle],

    fill_style0: ActivePath,
    fill_style1: ActivePath,
    line_style: ActivePath,
    winding_rule: FillRule,

    // Paths. These get flushed for each new layer.
    fills: Vec<PendingPath>,
    strokes: Vec<PendingPath>,

    // Output.
    commands: Vec<DrawPath<'a>>,

    // WiiFlash Mission 147 (A3c): style counts of the current layer (locals of Ruffle's `into_commands`)
    num_fill_styles: u32,
    num_line_styles: u32,
}

/// WiiFlash Mission 147 (A3c): one shape record as the converter uses it, from a parsed record list or from the tag.
enum M147Rec<'a> {
    Style {
        move_to: Option<swf::Point<Twips>>,
        new_styles: Option<&'a swf::ShapeStyles>,
        fill_style_0: Option<u32>,
        fill_style_1: Option<u32>,
        line_style: Option<u32>,
    },
    Straight(swf::PointDelta<Twips>),
    Curved(swf::PointDelta<Twips>, swf::PointDelta<Twips>),
}

/// WiiFlash Mission 138: ShapeConverter's path list sized from the shape (switch m138-pathfit-off.txt = 512 always).
pub static WIIFLASH_M138_PATH_FIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// WiiFlash Mission 153 (C1): an empty list with room for `n`; refused = no room yet and the refusal recorded (`m147_room`).
fn room_list<T>(n: usize) -> Vec<T> {
    let mut v = Vec::new();
    m147_room(&mut v, n);
    v
}
fn pending_list(n: usize) -> Vec<PendingPath> {
    let mut v = Vec::new();
    if m147_room(&mut v, n) {
        v.resize_with(n, PendingPath::new);
    }
    v
}

impl<'a> ShapeConverter<'a> {
    const DEFAULT_CAPACITY: usize = 512;

    fn from_shape(shape: &'a swf::Shape) -> Self {
        ShapeConverter {
            iter: shape.shape.iter(),

            cursor: swf::Point::ZERO,

            fill_styles: &shape.styles.fill_styles,
            line_styles: &shape.styles.line_styles,

            fill_style0: ActivePath::new(),
            fill_style1: ActivePath::new(),
            line_style: ActivePath::new(),

            fills: pending_list(shape.styles.fill_styles.len()),
            strokes: pending_list(shape.styles.line_styles.len()),

            // WiiFlash Mission 138 (A, B): sized from the shape (one path per fill/stroke style flush, more grow as
            // before) instead of a fixed 512 paths (20 KiB) for every shape conversion. Same paths.
            commands: room_list(if WIIFLASH_M138_PATH_FIT.load(std::sync::atomic::Ordering::Relaxed) {
                (shape.styles.fill_styles.len() + shape.styles.line_styles.len()).clamp(4, Self::DEFAULT_CAPACITY)
            } else {
                Self::DEFAULT_CAPACITY
            }),

            winding_rule: if shape.flags.contains(swf::ShapeFlag::NON_ZERO_WINDING_RULE) {
                FillRule::NonZero
            } else {
                FillRule::EvenOdd
            },

            // As u32 is okay because SWF has a max of 65536 fills (TODO: should be u16?)
            num_fill_styles: shape.styles.fill_styles.len() as u32,
            num_line_styles: shape.styles.line_styles.len() as u32,
        }
    }

    fn into_commands(mut self) -> Vec<DrawPath<'a>> {
        while let Some(record) = self.iter.next() {
            // WiiFlash Mission 147 (A3b): a refused fallible conversion stops here (its result is discarded)
            if m147_convert::REFUSED_NOW.load(std::sync::atomic::Ordering::Relaxed) != 0 {
                break;
            }
            let rec = match record {
                ShapeRecord::StyleChange(c) => M147Rec::Style {
                    move_to: c.move_to,
                    new_styles: c.new_styles.as_ref(),
                    fill_style_0: c.fill_style_0,
                    fill_style_1: c.fill_style_1,
                    line_style: c.line_style,
                },
                ShapeRecord::StraightEdge { delta } => M147Rec::Straight(*delta),
                ShapeRecord::CurvedEdge { control_delta, anchor_delta } => M147Rec::Curved(*control_delta, *anchor_delta),
            };
            if !self.feed(rec) {
                break;
            }
        }
        self.finish()
    }

    /// WiiFlash Mission 147 (A3c): the end of the records: open paths flushed, the paths returned.
    fn finish(mut self) -> Vec<DrawPath<'a>> {
        // Flush any open paths.
        self.flush_layer();
        self.commands
    }

    /// WiiFlash Mission 147 (A3c): one record (the loop body of Ruffle's `into_commands`, unchanged). False = stop (a
    /// refused fallible conversion).
    fn feed(&mut self, record: M147Rec<'a>) -> bool {
        match record {
            M147Rec::Style { move_to, new_styles, fill_style_0, fill_style_1, line_style } => {
                if let Some(move_to) = &move_to {
                    self.cursor = *move_to;
                    // We've lifted the pen, so we're starting a new path.
                    // Flush the previous path.
                    self.flush_paths();
                }

                if let Some(styles) = new_styles {
                    // A new style list is also used to indicate a new drawing layer.
                    self.flush_layer();
                    self.fill_styles = &styles.fill_styles;
                    self.line_styles = &styles.line_styles;
                    let (nf, nl) = (self.fill_styles.len(), self.line_styles.len());
                    let (gf, gl) = (nf.saturating_sub(self.fills.len()), nl.saturating_sub(self.strokes.len()));
                    if !m147_room(&mut self.fills, gf) || !m147_room(&mut self.strokes, gl)
                    {
                        return false;
                    }
                    self.fills.resize_with(nf, PendingPath::new);
                    self.strokes.resize_with(nl, PendingPath::new);
                    self.num_fill_styles = self.fill_styles.len() as u32;
                    self.num_line_styles = self.line_styles.len() as u32;
                }

                if let Some(new_style_id) = fill_style_1 {
                    self.fill_style1
                        .flush_fill(self.cursor, &mut self.fills, false);
                    // Validate in case we index an invalid fill style.
                    // <= because fill ID 0 (no fill) is implicit, so the array is actually 1-based
                    self.fill_style1.style_id = if new_style_id <= self.num_fill_styles {
                        new_style_id
                    } else {
                        0
                    };
                }

                if let Some(new_style_id) = fill_style_0 {
                    self.fill_style0
                        .flush_fill(self.cursor, &mut self.fills, true);
                    self.fill_style0.style_id = if new_style_id <= self.num_fill_styles {
                        new_style_id
                    } else {
                        0
                    }
                }

                if let Some(new_style_id) = line_style {
                    self.line_style.flush_stroke(self.cursor, &mut self.strokes);
                    self.line_style.style_id = if new_style_id <= self.num_line_styles {
                        new_style_id
                    } else {
                        0
                    }
                }
            }
            M147Rec::Straight(delta) => {
                self.cursor += delta;
                self.visit_point(false);
            }
            M147Rec::Curved(control_delta, anchor_delta) => {
                self.cursor += control_delta;
                self.visit_point(true);

                self.cursor += anchor_delta;
                self.visit_point(false);
            }
        }
        true
    }

    /// Adds a point to the current path for the active fills/strokes.
    fn visit_point(&mut self, is_bezier_control: bool) {
        let point = Point {
            x: self.cursor.x,
            y: self.cursor.y,
            is_bezier_control,
        };
        if self.fill_style1.style_id > 0 {
            self.fill_style1.add_point(point);
        }
        if self.fill_style0.style_id > 0 {
            self.fill_style0.add_point(point);
        }
        if self.line_style.style_id > 0 {
            self.line_style.add_point(point);
        }
    }

    /// When the pen jumps to a new position, we reset the active path.
    fn flush_paths(&mut self) {
        // Move the current paths to the active list.
        self.fill_style1
            .flush_fill(self.cursor, &mut self.fills, false);
        self.fill_style0
            .flush_fill(self.cursor, &mut self.fills, true);
        self.line_style.flush_stroke(self.cursor, &mut self.strokes);
    }

    /// When a new layer starts, all paths are flushed and turned into drawing commands.
    fn flush_layer(&mut self) {
        self.flush_paths();

        // Draw fills, and then strokes.
        // Paths are drawn in order of style id, not based on the order of the draw commands.
        for (i, path) in self.fills.iter_mut().enumerate() {
            // These invariants are checked above (any invalid/empty fill ID should not have been added).
            debug_assert!(i < self.fill_styles.len());
            if path.segments.is_empty() {
                continue;
            }
            let style = unsafe { self.fill_styles.get_unchecked(i) };
            // WiiFlash Mission 147 (A3): the segments themselves (moved, no copy) instead of one exact-size command list
            let commands = if WIIFLASH_M147_SHAPE.load(std::sync::atomic::Ordering::Relaxed) {
                PathCommands::from_segments(std::mem::take(&mut path.segments))
            } else {
                let p: &PendingPath = path;
                m62_commands(move || p.to_draw_commands()).into()
            };
            if m147_room(&mut self.commands, 1) {
                self.commands.push(DrawPath::Fill {
                    style,
                    commands,
                    winding_rule: self.winding_rule,
                });
            }
            path.segments = SegList::default();
        }

        // Strokes are drawn last because they always appear on top of fills in the same layer.
        // Because path segments can either be open or closed, we convert each stroke segment into
        // a separate draw command.
        for (i, path) in self.strokes.iter_mut().enumerate() {
            debug_assert!(i < self.line_styles.len());
            let style = unsafe { self.line_styles.get_unchecked(i) };
            if WIIFLASH_M147_SHAPE.load(std::sync::atomic::Ordering::Relaxed) {
                // WiiFlash Mission 147 (A3): each stroke segment moved into its own path (no command copy)
                for segment in std::mem::take(&mut path.segments).into_iter() {
                    if segment.is_empty() {
                        continue;
                    }
                    let is_closed = segment.is_closed();
                    let mut one = SegList::default();
                    if !one.push(segment) || !m147_room(&mut self.commands, 1) {
                        break;
                    }
                    self.commands.push(DrawPath::Stroke {
                        style,
                        is_closed,
                        commands: PathCommands::from_segments(one),
                    });
                }
                continue;
            }
            for segment in path.segments.iter() {
                if segment.is_empty() {
                    continue;
                }
                self.commands.push(DrawPath::Stroke {
                    style,
                    is_closed: segment.is_closed(),
                    commands: m62_commands(move || segment.to_draw_commands()).into(),
                });
            }
            path.segments = SegList::default();
        }
    }
}

/* SHAPEFLAG HITTEST (point-in-contour)
 *
 * To determine whether a point is inside a shape, we shoot a ray on the +x axis and calculate a winding number based
 * on the edges that intersect with the ray.
 *
 * For each edge:
 *  if the edge cross the ray downward (+y), we add 1 to the winding number.
 *  if the edge cross the ray upward (-y), we add -1 to the winding number.
 *
 * We must also handle intersection with edge endpoints consistently to avoid double counting:
 *  the initial point of an edge is considered for upwards rays.
 *  the final point of an edge is considered for downward rays.
 *
 * For SWF shapes, edges with fillstyle1 use clockwise winding, and edges with fillstyle0 use CCW winding (flip them).
 * We ignore any edges with fills on both sides (interior edges).
 *
 * The final winding number determines whether the point is inside the shape or not, according to the shape's fill rule.
 *
 * For strokes, we calculate the distance to the line segment or curve and compare it to the stroke width.
 * Note that Flash renders with a minimum stroke width of 1px (20 twips) that we must account for.
 * TODO: We currently don't consider non-round endcaps or joins, or stroke scaling flags.
 */

/// Test whether the given point in object space is contained within the contour of the given shape.
/// local_matrix is used to calculate the proper stroke widths.
pub fn shape_hit_test(
    shape: &swf::Shape,
    test_point: swf::Point<Twips>,
    local_matrix: &Matrix,
) -> bool {
    let mut cursor = swf::Point::ZERO;
    let fill_rule = FillRule::from_flags(shape.flags);
    let mut winding = 0;

    let mut has_fill_style0 = false;
    let mut has_fill_style1 = false;

    let min_width = stroke_minimum_width(local_matrix);
    let mut stroke_width = None;
    let mut line_styles = &shape.styles.line_styles;

    for record in &shape.shape {
        match record {
            swf::ShapeRecord::StyleChange(style_change) => {
                // New styles indicates a new layer;
                // Check if the point is within the current layer, then reset winding.
                if let Some(new_styles) = &style_change.new_styles {
                    if fill_rule.hit_test(winding) {
                        return true;
                    }
                    line_styles = &new_styles.line_styles;
                    winding = 0;
                }

                if let Some(move_to) = &style_change.move_to {
                    cursor = *move_to;
                }

                if let Some(i) = style_change.fill_style_0 {
                    has_fill_style0 = i > 0;
                }
                if let Some(i) = style_change.fill_style_1 {
                    has_fill_style1 = i > 0;
                }
                if let Some(i) = style_change.line_style {
                    stroke_width = if i > 0 {
                        // Flash renders strokes with a 1px minimum width.
                        if let Some(line_style) = line_styles.get(i as usize - 1) {
                            let width = line_style.width().get() as f64;
                            let scaled_width = 0.5 * width.max(min_width);
                            Some((scaled_width, scaled_width * scaled_width))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                }
            }
            swf::ShapeRecord::StraightEdge { delta } => {
                let end = cursor + *delta;

                // If this edge has a fill style on only one-side, check for a crossing.
                if has_fill_style1 {
                    if !has_fill_style0 {
                        winding += winding_number_line(test_point, cursor, end);
                    }
                } else if has_fill_style0 {
                    winding += winding_number_line(test_point, end, cursor);
                }

                if let Some(width) = stroke_width
                    && hit_test_stroke(test_point, cursor, end, width)
                {
                    return true;
                }

                cursor = end;
            }
            swf::ShapeRecord::CurvedEdge {
                control_delta,
                anchor_delta,
            } => {
                let control = cursor + *control_delta;
                let anchor = control + *anchor_delta;

                // If this edge has a fill style on only one-side, check for a crossing.
                if has_fill_style1 {
                    if !has_fill_style0 {
                        winding += winding_number_curve(test_point, cursor, control, anchor);
                    }
                } else if has_fill_style0 {
                    winding += winding_number_curve(test_point, anchor, control, cursor);
                }

                if let Some(width) = stroke_width
                    && hit_test_stroke_curve(test_point, cursor, control, anchor, width)
                {
                    return true;
                }

                cursor = anchor;
            }
        }
    }
    fill_rule.hit_test(winding)
}

/// Test whether the given point is contained within the paths specified by the draw commands.
pub fn draw_command_fill_hit_test(
    commands: &[DrawCommand],
    fill_rule: FillRule,
    test_point: swf::Point<Twips>,
) -> bool {
    let mut cursor = swf::Point::ZERO;
    let mut fill_start = swf::Point::ZERO;
    let mut winding = 0;

    // Draw command only contains a single fill, so don't have to worry about fill styles.
    for command in commands {
        match command {
            DrawCommand::MoveTo(move_to) => {
                cursor = *move_to;
                fill_start = *move_to;
            }
            DrawCommand::LineTo(line_to) => {
                winding += winding_number_line(test_point, cursor, *line_to);
                cursor = *line_to;
            }
            DrawCommand::QuadraticCurveTo { control, anchor } => {
                winding += winding_number_curve(test_point, cursor, *control, *anchor);
                cursor = *anchor;
            }
            DrawCommand::CubicCurveTo {
                control_a,
                control_b,
                anchor,
            } => {
                lyon_geom::CubicBezierSegment {
                    from: lyon_geom::Point::new(cursor.x.to_pixels(), cursor.y.to_pixels()),
                    ctrl1: lyon_geom::Point::new(control_a.x.to_pixels(), control_a.y.to_pixels()),
                    ctrl2: lyon_geom::Point::new(control_b.x.to_pixels(), control_b.y.to_pixels()),
                    to: lyon_geom::Point::new(anchor.x.to_pixels(), anchor.y.to_pixels()),
                }
                .for_each_quadratic_bezier(
                    CUBIC_CURVE_TOLERANCE,
                    &mut |quadratic_curve| {
                        winding += winding_number_curve(
                            test_point,
                            swf::Point::from_pixels(quadratic_curve.from.x, quadratic_curve.from.y),
                            swf::Point::from_pixels(quadratic_curve.ctrl.x, quadratic_curve.ctrl.y),
                            swf::Point::from_pixels(quadratic_curve.to.x, quadratic_curve.to.y),
                        );
                    },
                );
                cursor = *anchor;
            }
        }
    }
    if cursor != fill_start {
        // Close fill.
        winding += winding_number_line(test_point, cursor, fill_start);
    }

    fill_rule.hit_test(winding)
}

/// Test whether the given point is contained within the strokes specified by the draw commands.
/// local_matrix is used to calculate the minimum stroke width.
pub fn draw_command_stroke_hit_test(
    commands: &[DrawCommand],
    stroke_width: Twips,
    test_point: swf::Point<Twips>,
    local_matrix: &Matrix,
) -> bool {
    let stroke_min_width = stroke_minimum_width(local_matrix);
    let stroke_width = 0.5 * f64::max(stroke_width.get().into(), stroke_min_width);
    let stroke_widths = (stroke_width, stroke_width * stroke_width);
    let mut cursor = swf::Point::ZERO;
    for command in commands {
        match command {
            DrawCommand::MoveTo(move_to) => {
                cursor = *move_to;
            }
            DrawCommand::LineTo(line_to) => {
                if hit_test_stroke(test_point, cursor, *line_to, stroke_widths) {
                    return true;
                }
                cursor = *line_to;
            }
            DrawCommand::QuadraticCurveTo { control, anchor } => {
                if hit_test_stroke_curve(test_point, cursor, *control, *anchor, stroke_widths) {
                    return true;
                }
                cursor = *anchor;
            }
            DrawCommand::CubicCurveTo {
                control_a,
                control_b,
                anchor,
            } => {
                let mut hit = false;
                lyon_geom::CubicBezierSegment {
                    from: lyon_geom::Point::new(cursor.x.to_pixels(), cursor.y.to_pixels()),
                    ctrl1: lyon_geom::Point::new(control_a.x.to_pixels(), control_a.y.to_pixels()),
                    ctrl2: lyon_geom::Point::new(control_b.x.to_pixels(), control_b.y.to_pixels()),
                    to: lyon_geom::Point::new(anchor.x.to_pixels(), anchor.y.to_pixels()),
                }
                .for_each_quadratic_bezier(
                    CUBIC_CURVE_TOLERANCE,
                    &mut |quadratic_curve| {
                        if !hit
                            && hit_test_stroke_curve(
                                test_point,
                                swf::Point::from_pixels(
                                    quadratic_curve.from.x,
                                    quadratic_curve.from.y,
                                ),
                                swf::Point::from_pixels(
                                    quadratic_curve.ctrl.x,
                                    quadratic_curve.ctrl.y,
                                ),
                                swf::Point::from_pixels(quadratic_curve.to.x, quadratic_curve.to.y),
                                stroke_widths,
                            )
                        {
                            hit = true;
                        }
                    },
                );
                cursor = *anchor;

                if hit {
                    return true;
                }
            }
        }
    }

    false
}

/// Given a matrix, calculates the scale for stroke widths.
/// TODO: Verify the actual behavior; I think it's more like the average between scaleX and scaleY.
/// Does not yet support vertical/horizontal stroke scaling flags.
/// This might be better to add as a method to Matrix.
fn stroke_minimum_width(matrix: &Matrix) -> f64 {
    let sx = (matrix.a * matrix.a + matrix.b * matrix.b).sqrt();
    let sy = (matrix.c * matrix.c + matrix.d * matrix.d).sqrt();
    let scale: f64 = sx.max(sy).into();
    20.0 * scale
}

/// Returns whether the given point is inside the stroked line segment.
/// `width_sq` should be the squared width of the stroke.
fn hit_test_stroke(
    test_point: swf::Point<Twips>,
    begin: swf::Point<Twips>,
    end: swf::Point<Twips>,
    (stroke_width, stroke_width_sq): (f64, f64),
) -> bool {
    let px = test_point.x.get() as f64;
    let py = test_point.y.get() as f64;
    let x0 = begin.x.get() as f64;
    let y0 = begin.y.get() as f64;
    let x1 = end.x.get() as f64;
    let y1 = end.y.get() as f64;

    // Early exit: out of bounds
    let x_min = x0.min(x1);
    let x_max = x0.max(x1);
    if px < x_min - stroke_width || px > x_max + stroke_width {
        return false;
    }
    let y_min = y0.min(y1);
    let y_max = y0.max(y1);
    if py < y_min - stroke_width || py > y_max + stroke_width {
        return false;
    }

    // AB is the segment from `begin` to `end` and P is `test_point`.
    //  P
    //   .
    //    .
    //     A----->B
    // If AP dot AB is <= 0.0, then PA is pointing away from AB, so A is the closest point.
    let abx = x1 - x0;
    let aby = y1 - y0;
    let apx = px - x0;
    let apy = py - y0;
    let dot_a = abx * apx + aby * apy;
    let dist = if dot_a <= 0.0 {
        apx * apx + apy * apy
    } else {
        // If BP dot AB is >= 0.0, then BP is pointing away from BA, so B is the closest point.
        let bpx = px - x1;
        let bpy = py - y1;
        let dot_b = abx * bpx + aby * bpy;
        if dot_b >= 0.0 {
            bpx * bpx + bpy * bpy
        } else {
            // Otherwise, the closest point will be within the interval of the segment.
            // Project the point onto the segment.
            let len = abx * abx + aby * aby;
            let ex = apx - dot_a * abx / len;
            let ey = apy - dot_a * aby / len;
            ex * ex + ey * ey
        }
    };

    dist <= stroke_width_sq
}

/// Returns whether the given point is inside the stroked bezier curve.
/// `width_sq` should be the squared width of the stroke.
fn hit_test_stroke_curve(
    test_point: swf::Point<Twips>,
    begin: swf::Point<Twips>,
    control: swf::Point<Twips>,
    anchor: swf::Point<Twips>,
    (stroke_width, stroke_width_sq): (f64, f64),
) -> bool {
    let px = test_point.x.get() as f64;
    let py = test_point.y.get() as f64;
    let x0 = begin.x.get() as f64;
    let y0 = begin.y.get() as f64;
    let x1 = control.x.get() as f64;
    let y1 = control.y.get() as f64;
    let x2 = anchor.x.get() as f64;
    let y2 = anchor.y.get() as f64;

    // Early exit: out of bounds
    // TODO: Since this involves an expensive cubic, probably wortwhile to calculate the tight bounds for the curve:
    // https://www.iquilezles.org/www/articles/bezierbbox/bezierbbox.htm
    let x_min = x0.min(x1).min(x2);
    let x_max = x0.max(x1).max(x2);
    if px < x_min - stroke_width || px > x_max + stroke_width {
        return false;
    }

    let y_min = y0.min(y1).min(y2);
    let y_max = y0.max(y1).max(y2);
    if py < y_min - stroke_width || py > y_max + stroke_width {
        return false;
    }

    // The closest point on the curve will be normal to the curve.
    // The tangent of a quadratic bezier:
    // C'(t) = -2 * (1-t) * P0 + 2 * (1-t) * P1 + 2*t*P2
    // Dot product to determine when we are perpendicular to the tangent.
    // (point - C(t)) . C'(t) = 0
    // The result is a cubic polynomial that we can solve for.
    // After solving this polynomial, we choose the t with [0, 1.0] that gives us the minimum distance
    // (also considering the endcaps).
    // via http://blog.gludion.com/2009/08/distance-to-quadratic-bezier-curve.html

    let ax = x1 - x0;
    let ay = y1 - y0;
    let bx = x2 - x1 - ax;
    let by = y2 - y1 - ay;
    let mx = x0 - px;
    let my = y0 - py;

    let a = bx * bx + by * by;
    let b = 3.0 * (ax * bx + ay * by);
    let c = 2.0 * (ax * ax + ay * ay) + (mx * bx + my * by);
    let d = mx * ax + my * ay;

    let distance_to_curve = |t| -> f64 {
        // Sample bezier at the given t and return distance to the point.
        let comp_t = 1.0 - t;
        let cx = comp_t * comp_t * x0 + 2.0 * comp_t * t * x1 + t * t * x2;
        let cy = comp_t * comp_t * y0 + 2.0 * comp_t * t * y1 + t * t * y2;
        let dx = cx - px;
        let dy = cy - py;
        dx * dx + dy * dy
    };

    // Test end-caps
    let mut dist = distance_to_curve(0.0);
    dist = dist.min(distance_to_curve(1.0));

    // Test roots.
    for t in solve_cubic(a, b, c, d) {
        if t >= 0.0 && t <= 1.0 {
            dist = dist.min(distance_to_curve(t));
        }
    }

    dist <= stroke_width_sq
}

/// Calculates the winding number for a line segment relative to the given point.
fn winding_number_line(
    test_point: swf::Point<Twips>,
    begin: swf::Point<Twips>,
    end: swf::Point<Twips>,
) -> i32 {
    let d0 = test_point - begin;
    let d1 = end - begin;

    // Adjust winding number if we are on the left side of the segment.
    // A downward segment (+y) increments the winding number (including the initial endpoint).
    // An upward segment (-y) decrements the winding number (including the final endpoint).
    // Perp-dot indicates which side of the segment the point is on.
    if ((begin.y)..(end.y)).contains(&test_point.y)
        && (d1.dx.get() as i64) * (d0.dy.get() as i64)
            >= (d1.dy.get() as i64) * (d0.dx.get() as i64)
    {
        return 1;
    }
    if ((end.y)..(begin.y)).contains(&test_point.y)
        && (d1.dx.get() as i64) * (d0.dy.get() as i64)
            <= (d1.dy.get() as i64) * (d0.dx.get() as i64)
    {
        return -1;
    }

    0
}

/// Calculates the winding number for a bezier curve around the given point.
fn winding_number_curve(
    test_point: swf::Point<Twips>,
    begin: swf::Point<Twips>,
    control: swf::Point<Twips>,
    anchor: swf::Point<Twips>,
) -> i32 {
    // Intersect a ray on the +x axis with the quadratic bezier.
    //
    // Translate so the test point and ray is at the origin.
    // The ray-curve intersection is solving the quadratic:
    // y_0*(1-t)^2 + y_1*2*t*(1-t) + y_2*t^2 = 0

    // However, there are two issues:
    // 1) Solving the quadratic needs to be numerically robust, particularly near the endpoints 0.0 and 1.0, and as the curve is tangent to the ray.
    //    We use the "Citardauq" method for improved numerical stability.
    // 2) The convention for including/excluding endpoints needs to act similarly to lines, with the initial and final point included if the parabola is opening "upward",
    //    This is complicated by the fact that the curve could be tangent to the ray at the endpoint.
    //    We solve this by splitting the curve into y-monotonic subcurves. This is helpful because
    //    a) each subcurve will have 1 intersection with the ray
    //    b) if the subcurve surrounds the ray, we know it has an intersection without having to check if t is in [0, 1]
    //    c) we know the winding of the segment upward/downward based on which root it contains

    let d0 = begin - test_point;
    let d1 = control - test_point;
    let d2 = anchor - test_point;

    // Early exit: all control points out of bounds.
    if (d0.dy < Twips::ZERO && d1.dy < Twips::ZERO && d2.dy < Twips::ZERO)
        || (d0.dy > Twips::ZERO && d1.dy > Twips::ZERO && d2.dy > Twips::ZERO)
        || (d0.dx <= Twips::ZERO && d1.dx <= Twips::ZERO && d2.dx <= Twips::ZERO)
    {
        return 0;
    }

    let x0 = d0.dx.get() as f64;
    let y0 = d0.dy.get() as f64;
    let x1 = d1.dx.get() as f64;
    let y1 = d1.dy.get() as f64;
    let x2 = d2.dx.get() as f64;
    let y2 = d2.dy.get() as f64;

    let a = y0 - 2.0 * y1 + y2;
    let b = 2.0 * (y1 - y0);
    let c = y0;

    let (t0, t1) = solve_quadratic(a, b, c);
    let is_t0_valid = t0.is_finite();
    let is_t1_valid = t1.is_finite();
    if !is_t0_valid && !is_t1_valid {
        return 0;
    }

    // Split the curve into two y-monotonic segments.
    let mut winding = 0;
    let ax = x0 - 2.0 * x1 + x2;
    let bx = 2.0 * (x1 - x0);
    let t_extrema = -0.5 * b / a;
    let is_monotonic = t_extrema <= 0.0 || t_extrema >= 1.0;
    if a >= 0.0 {
        // Downward opening parabola.
        let y_min = if is_monotonic {
            y0.min(y2)
        } else {
            a * t_extrema * t_extrema + b * t_extrema + c
        };

        // First subcurve is moving upward, include extrema point.
        if is_t0_valid && (y_min..y0).contains(&0.0) {
            // If curve point is to the right of the ray origin (x > 0), the ray will hit it.
            // We don't have to check 0 <= t <= 1 check because we've already guaranteed that the subcurve
            // straddles the ray.
            let x = x0 + bx * t0 + ax * t0 * t0;
            if x > 0.0 {
                winding += 1;
            }
        }

        // Second subcurve is moving downward, include extrema point.
        if is_t1_valid && (y_min..y2).contains(&0.0) {
            let x = x0 + bx * t1 + ax * t1 * t1;
            if x > 0.0 {
                winding -= 1;
            }
        }
    } else {
        // Upward opening parabola.
        let y_max = if is_monotonic {
            y0.max(y2)
        } else {
            a * t_extrema * t_extrema + b * t_extrema + c
        };

        // First subcurve is moving downward, include initial point.
        if is_t1_valid && (y0..y_max).contains(&0.0) {
            let x = x0 + bx * t1 + ax * t1 * t1;
            if x > 0.0 {
                winding -= 1;
            }
        }

        // Second subcurve is moving upward, include final point.
        if is_t0_valid && (y2..y_max).contains(&0.0) {
            let x = x0 + bx * t0 + ax * t0 * t0;
            if x > 0.0 {
                winding += 1;
            }
        }
    }

    winding
}

const COEFFICIENT_EPSILON: f64 = 0.0000001;

/// Returns the roots of the quadratic ax^2 + bx + c = 0.
/// The roots may not be unique. NAN is returned for invalid roots. The first root will be where
/// the curve is sloping upward, the second root will be where the curve is slopping downward.
/// Uses the "Citardauq" formula for numerical stability.
/// See https://math.stackexchange.com/questions/866331
fn solve_quadratic(a: f64, b: f64, c: f64) -> (f64, f64) {
    if a.abs() <= COEFFICIENT_EPSILON {
        // Nearly linear, solve as linear equation.
        if b >= 0.0 {
            return (f64::NAN, -c / b);
        } else {
            return (-c / b, f64::NAN);
        }
    }
    let mut disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return (f64::NAN, f64::NAN);
    }
    disc = disc.sqrt();
    // Order the roots so that the first root is where the curve slopes upward,
    // and the second root is where the root slopes downward.
    if b >= 0.0 {
        let root0 = (-b - disc) / (2.0 * a);
        let root1 = (-b + disc) / (2.0 * a);
        (root0, root1)
    } else {
        let root0 = (-b + disc) / (2.0 * a);
        let root1 = (-b - disc) / (2.0 * a);
        (root1, root0)
    }
}

/// Returns the roots of a cubic polynomial, ax^3 + bx^2 + cx + d = 0
/// from http://www.cplusplus.com/forum/beginner/234717/
/// The roots are not necessarily unique.
/// TODO: This probably isn't numerically robust
#[expect(clippy::many_single_char_names)]
fn solve_cubic(a: f64, b: f64, c: f64, d: f64) -> SmallVec<[f64; 3]> {
    let mut roots = SmallVec::new();

    if a.abs() <= COEFFICIENT_EPSILON {
        // Fall back to quadratic formula.
        let (t0, t1) = solve_quadratic(b, c, d);
        #[expect(clippy::tuple_array_conversions)]
        roots.extend_from_slice(&[t0, t1]);
        return roots;
    }

    // Reduce to a "depressed cubic", x^3 + px + q = 0
    // https://en.wikipedia.org/wiki/Cubic_equation#Cardano's_formula
    let p = (b * b - 3.0 * a * c) / (9.0 * a * a);
    let q = (9.0 * a * b * c - 27.0 * a * a * d - 2.0 * b * b * b) / (54.0 * a * a * a);
    let offset = b / (3.0 * a);
    let disc = p * p * p - q * q;

    // The discriminant determines the number of real roots.
    if disc > 0.0 {
        let theta = f64::acos(q / (p * f64::sqrt(p)));
        let r = 2.0 * f64::sqrt(p);
        let t0 = r * f64::cos(theta / 3.0) - offset;
        let t1 = r * f64::cos((theta + 2.0 * std::f64::consts::PI) / 3.0) - offset;
        let t2 = r * f64::cos((theta + 4.0 * std::f64::consts::PI) / 3.0) - offset;
        roots.extend([t0, t1, t2]);
    } else {
        let gamma1 = f64::cbrt(q + f64::sqrt(-disc));
        let gamma2 = f64::cbrt(q - f64::sqrt(-disc));

        let t0 = gamma1 + gamma2 - offset;
        let t1 = -0.5 * (gamma1 + gamma2) - offset;
        roots.push(t0);
        if disc == 0.0 {
            roots.push(t1);
        }
    }

    roots
}

/// Converts an SWF glyph into an SWF shape, for ease of use by rendering backends.
pub fn swf_glyph_to_shape(glyph: swf::Glyph) -> swf::Shape {
    // Per SWF19 p.164, the FontBoundsTable can contain empty bounds for every glyph (reserved).
    // SWF19 says this is true through SWFv7, but it seems like it might be generally true?
    // In any case, we have to be sure to calculate the shape bounds ourselves to make a proper
    // SVG.
    let bounds = glyph
        .bounds
        .filter(|b| b.x_min != b.x_max || b.y_min != b.y_max)
        .unwrap_or_else(|| calculate_shape_bounds(&glyph.shape_records));
    swf::Shape {
        version: 2,
        id: 0,
        shape_bounds: bounds,
        edge_bounds: bounds,
        flags: swf::ShapeFlag::HAS_SCALING_STROKES | swf::ShapeFlag::NON_ZERO_WINDING_RULE,
        styles: swf::ShapeStyles {
            fill_styles: vec![swf::FillStyle::Color(swf::Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            })],
            line_styles: vec![],
        },
        shape: glyph.shape_records,
    }
}

/// Scale mode used by strokes in a shape.
///
/// Determines how the line thickness is affected by the shape's transform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineScaleMode {
    None = 0,
    Horizontal,
    Vertical,
    Both,
}

/// Helper type for calculating line widths for a transformed shape.
pub struct LineScales<'a> {
    matrix: &'a Matrix,
    scales: Option<[f32; 4]>,
}

impl<'a> LineScales<'a> {
    /// Create a new line scaler for the given matrix.
    #[inline]
    pub fn new(matrix: &'a Matrix) -> Self {
        Self {
            matrix,
            scales: None,
        }
    }

    /// Returns the final width of a line after transformation.
    #[inline]
    pub fn transform_width(&mut self, width: f32, scale_mode: LineScaleMode) -> f32 {
        // Lazily calculate the scale to avoid doing so for shapes that have no strokes.
        let scales = self.scales.get_or_insert_with(|| {
            let line_scale_x = f32::abs(self.matrix.a + self.matrix.c);
            let line_scale_y = f32::abs(self.matrix.b + self.matrix.d);
            let line_scale =
                ((line_scale_x * line_scale_x + line_scale_y * line_scale_y) / 2.0).sqrt();
            [1.0, line_scale_x, line_scale_y, line_scale]
        });
        let scaled_width = width * scales[scale_mode as usize];
        // Flash draws all strokes with a minimum width of 1 pixel.
        // This usually occurs in "hairline" strokes (exported with width of 1 twip).
        scaled_width.max(1.0)
    }
}

pub fn quadratic_curve_bounds(
    start: swf::Point<Twips>,
    stroke_width: Twips,
    control: swf::Point<Twips>,
    anchor: swf::Point<Twips>,
) -> Rectangle<Twips> {
    // extremes
    let from_x = start.x.to_pixels();
    let from_y = start.y.to_pixels();
    let anchor_x = anchor.x.to_pixels();
    let anchor_y = anchor.y.to_pixels();
    let control_x = control.x.to_pixels();
    let control_y = control.y.to_pixels();

    let mut min_x = from_x.min(anchor_x);
    let mut min_y = from_y.min(anchor_y);
    let mut max_x = from_x.max(anchor_x);
    let mut max_y = from_y.max(anchor_y);

    if control_x < min_x || control_x > max_x {
        let t_x = ((from_x - control_x) / (from_x - (control_x * 2.0) + anchor_x)).clamp(0.0, 1.0);
        let s_x = 1.0 - t_x;
        let q_x = s_x * s_x * from_x + (s_x * 2.0) * t_x * control_x + t_x * t_x * anchor_x;

        min_x = min_x.min(q_x);
        max_x = max_x.max(q_x);
    }

    if control_y < min_y || control_y > max_y {
        let t_y = ((from_y - control_y) / (from_y - (control_y * 2.0) + anchor_y)).clamp(0.0, 1.0);
        let s_y = 1.0 - t_y;
        let q_y = s_y * s_y * from_y + (s_y * 2.0) * t_y * control_y + t_y * t_y * anchor_y;

        min_y = min_y.min(q_y);
        max_y = max_y.max(q_y);
    }

    let radius = stroke_width / 2;
    Rectangle::default()
        .encompass(swf::Point::new(
            Twips::from_pixels(min_x) - radius,
            Twips::from_pixels(min_y) - radius,
        ))
        .encompass(swf::Point::new(
            Twips::from_pixels(max_x) + radius,
            Twips::from_pixels(max_y) + radius,
        ))
}

pub fn cubic_curve_bounds(
    start: swf::Point<Twips>,
    stroke_width: Twips,
    control_a: swf::Point<Twips>,
    control_b: swf::Point<Twips>,
    anchor: swf::Point<Twips>,
) -> Rectangle<Twips> {
    // [NA] Should we just move most of our math in this file to lyon_geom?
    let bounds = lyon_geom::CubicBezierSegment {
        from: lyon_geom::Point::new(start.x.to_pixels(), start.y.to_pixels()),
        ctrl1: lyon_geom::Point::new(control_a.x.to_pixels(), control_a.y.to_pixels()),
        ctrl2: lyon_geom::Point::new(control_b.x.to_pixels(), control_b.y.to_pixels()),
        to: lyon_geom::Point::new(anchor.x.to_pixels(), anchor.y.to_pixels()),
    }
    .bounding_box();

    let radius = stroke_width / 2;
    Rectangle {
        x_min: Twips::from_pixels(bounds.min.x) - radius,
        x_max: Twips::from_pixels(bounds.max.x) + radius,
        y_min: Twips::from_pixels(bounds.min.y) - radius,
        y_max: Twips::from_pixels(bounds.max.y) + radius,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_list_matches_a_vec() {
        let seg = |i: i32| PathSegment::new(swf::Point::new(Twips::new(i), Twips::new(0)));
        let key = |s: &PathSegment| s.start().map(|p| p.x.get());
        let (mut a, mut b) = (SegList::default(), Vec::new());
        let mut x = 7u32;
        for i in 0..4000 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            if b.len() < 5 || (x >> 16) % 100 < if i < 2500 { 70 } else { 20 } {
                let mut s = seg(i);
                s.add_point(Point { x: Twips::new((x >> 9) as i32 % 4000), y: Twips::new(0), is_bezier_control: false });
                assert!(a.push(s.clone()));
                b.push(s);
            } else {
                let k = (x >> 8) as usize % b.len();
                assert_eq!(key(&a.swap_remove(k)), key(&b.swap_remove(k)));
            }
            assert_eq!((a.iter().count(), a.is_empty()), (b.len(), b.is_empty()));
            // the link search = the scan of 1.52 over the whole list
            let (p, from) = (swf::Point::new(Twips::new((x >> 12) as i32 % 4000), Twips::new(0)), (x >> 5) as usize % (b.len() + 1));
            let scan = |st: bool, en: bool| (from..b.len()).find_map(|i| {
                if st && b[i].end() == Some(p) { Some((i, true)) } else if en && b[i].start() == Some(p) { Some((i, false)) } else { None }
            });
            assert_eq!(a.find_link(from, Some(p), None), scan(true, false));
            assert_eq!(a.find_link(from, None, Some(p)), scan(false, true));
            assert_eq!(a.find_link(from, Some(p), Some(p)), scan(true, true));
        }
        assert!(a.iter().map(key).eq(b.iter().map(key)));
        assert!((0..b.len()).all(|i| a.get(i).map(key) == b.get(i).map(key)) && a.get(b.len()).is_none() && a.chunks.iter().all(|c| c.ends.len() == c.segs.len()));
        assert!(a.into_iter().map(|s| key(&s)).eq(b.iter().map(key)));
    }

    /// Mission 153 (C3): the run list holds what one Vec holds, through pushes, flips and links in both directions.
    #[test]
    fn point_runs_match_a_vec() {
        let pt = |i: i32| Point { x: Twips::new(i), y: Twips::new(-i), is_bezier_control: i % 3 == 1 };
        let key = |p: &Point| (p.x.get(), p.y.get(), p.is_bezier_control);
        let mut a = Points::default();
        let mut b: Vec<Point> = Vec::new();
        let mut next = 0;
        for round in 0..60usize {
            let n = [1, 2, 700, 3, 341, 342, 5, 1100][round % 8];
            let mut x = Points::default();
            let mut y = Vec::new();
            for _ in 0..n {
                next += 1;
                assert!(x.push(pt(next)));
                y.push(pt(next));
            }
            if round % 3 == 0 {
                x.reverse();
                y.reverse();
            }
            if round % 2 == 0 {
                assert!(a.append_tail(x));
                b.extend_from_slice(&y[1..]);
            } else {
                assert!(x.append_tail(std::mem::take(&mut a)));
                if !b.is_empty() {
                    y.extend_from_slice(&b[1..]);
                }
                a = x;
                b = y;
            }
            assert_eq!(a.len(), b.len());
            assert!(a.iter().map(key).eq(b.iter().map(key)));
            assert_eq!((a.first().map(key), a.last().map(key)), (b.first().map(key), b.last().map(key)));
            assert!(a.largest_block() <= 4096);
        }
        assert!(b.len() > 8000);
    }
    use swf::PointDelta;

    const FILL_STYLES: [FillStyle; 1] = [FillStyle::Color(swf::Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    })];

    const LINE_STYLES: [LineStyle; 0] = [];

    /// Convenience method to quickly make a shape,
    fn build_shape(records: Vec<ShapeRecord>) -> swf::Shape {
        let bounds = calculate_shape_bounds(&records);
        swf::Shape {
            version: 2,
            id: 1,
            shape_bounds: bounds,
            edge_bounds: bounds,
            flags: swf::ShapeFlag::HAS_SCALING_STROKES,
            styles: swf::ShapeStyles {
                fill_styles: FILL_STYLES.to_vec(),
                line_styles: LINE_STYLES.to_vec(),
            },
            shape: records,
        }
    }

    /// A simple solid square.
    #[test]
    fn basic_shape() {
        let shape = build_shape(vec![
            ShapeRecord::StyleChange(Box::new(swf::StyleChangeData {
                move_to: Some(swf::Point::from_pixels(100.0, 100.0)),
                fill_style_0: None,
                fill_style_1: Some(1),
                line_style: None,
                new_styles: None,
            })),
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(100.0, 0.0),
            },
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(0.0, 100.0),
            },
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(-100.0, 0.0),
            },
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(0.0, -100.0),
            },
        ]);
        let commands = ShapeConverter::from_shape(&shape).into_commands();
        let expected = vec![DrawPath::Fill {
            style: &FILL_STYLES[0],
            commands: vec![
                DrawCommand::MoveTo(swf::Point::from_pixels(100.0, 100.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(200.0, 100.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(200.0, 200.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(100.0, 200.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(100.0, 100.0)),
            ]
            .into(),
            winding_rule: FillRule::EvenOdd,
        }];
        assert_eq!(commands, expected);
    }

    /// A solid square with one edge flipped (fillstyle0 instead of fillstyle1).
    #[test]
    fn flipped_edges() {
        let shape = build_shape(vec![
            ShapeRecord::StyleChange(Box::new(swf::StyleChangeData {
                move_to: Some(swf::Point::from_pixels(100.0, 100.0)),
                fill_style_0: None,
                fill_style_1: Some(1),
                line_style: None,
                new_styles: None,
            })),
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(100.0, 0.0),
            },
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(0.0, 100.0),
            },
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(-100.0, 0.0),
            },
            ShapeRecord::StyleChange(Box::new(swf::StyleChangeData {
                move_to: Some(swf::Point::from_pixels(100.0, 100.0)),
                fill_style_0: Some(1),
                fill_style_1: Some(0),
                line_style: None,
                new_styles: None,
            })),
            ShapeRecord::StraightEdge {
                delta: PointDelta::from_pixels(0.0, 100.0),
            },
        ]);
        let commands = ShapeConverter::from_shape(&shape).into_commands();
        let expected = vec![DrawPath::Fill {
            style: &FILL_STYLES[0],
            commands: vec![
                DrawCommand::MoveTo(swf::Point::from_pixels(100.0, 100.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(200.0, 100.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(200.0, 200.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(100.0, 200.0)),
                DrawCommand::LineTo(swf::Point::from_pixels(100.0, 100.0)),
            ]
            .into(),
            winding_rule: FillRule::EvenOdd,
        }];
        assert_eq!(commands, expected);
    }

    #[test]
    fn test_winding_number_line() {
        fn test(
            test_point: swf::Point<Twips>,
            begin: swf::Point<Twips>,
            end: swf::Point<Twips>,
            expected: i32,
        ) {
            let result = winding_number_line(test_point, begin, end);

            assert_eq!(
                expected, result,
                "result (winding number line) should match"
            );
        }

        // Test data taken from a real-world case:
        // https://github.com/ruffle-rs/ruffle/issues/11077
        // Overflow bugs can make this test case fail.
        test(
            swf::Point::new(Twips::new(0), Twips::new(-665)),
            swf::Point::new(Twips::new(44868), Twips::new(-41726)),
            swf::Point::new(Twips::new(44868), Twips::new(8275)),
            1,
        );
    }

    #[test]
    fn test_winding_number_curve() {
        fn test(
            test_point: swf::Point<Twips>,
            begin: swf::Point<Twips>,
            control: swf::Point<Twips>,
            anchor: swf::Point<Twips>,
            expected: i32,
        ) {
            let result = winding_number_curve(test_point, begin, control, anchor);

            assert_eq!(
                expected, result,
                "result (winding number curve) should match"
            );
        }

        test(
            swf::Point::new(Twips::new(10), Twips::new(10)),
            swf::Point::new(Twips::new(20), Twips::new(10)),
            swf::Point::new(Twips::new(30), Twips::new(10)),
            swf::Point::new(Twips::new(30), Twips::new(20)),
            -1,
        );
    }
}
