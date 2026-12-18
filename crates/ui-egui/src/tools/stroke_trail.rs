//! The translucent footprint trail the retouching tools (Dodge, Blur, Clone Stamp, …) and Quick
//! Selection show while dragging: the union of the brush's round footprint along the drag.
//!
//! It is a coverage mask in document space, stamped segment by segment as the pointer moves and
//! drawn as one texture over the document. The Spot Healing Brush's trail is instead the coverage
//! of the brush's own dabs ([`Trail::feed_dabs`]): hardness, pressure and shape dynamics show as
//! they heal (#2364). The Remove Tool's is where those dabs reach at all ([`Trail::feed_reach`]),
//! which is what it removes. It used to be an egui polyline as wide as the brush:
//! egui tessellates a polyline whose width is much larger than its steps (any zoomed-in drag)
//! into hard pie wedges fanning out across the canvas (#189), and translucent overlaps doubled up.

use egui::{Color32, ColorImage, Pos2, TextureHandle, TextureOptions, pos2};
use photocraft_paint::{BrushSettings, StrokePoint, StrokeRenderer};

/// Longest side of the mask, in mask pixels (big documents are stamped at a reduced scale).
const MAX_SIDE: u32 = 8192;
/// Most mask pixels (16 MB of coverage, a 64 MB texture). Documents up to this size get a mask
/// pixel per document pixel: at 1024 pixels a side a 2400 × 3000 page drew the Remove tool's
/// stroke from 3 × 3 document-pixel blocks, blurry and imprecise (user report).
const MAX_PIXELS: u64 = 16 << 20;

/// A drag's footprint mask.
pub struct Trail {
    /// Document size the mask covers.
    doc: [u32; 2],
    /// Document pixels per mask pixel.
    k: f32,
    w: usize,
    h: usize,
    /// Coverage 0..=255 per mask pixel.
    cov: Vec<u8>,
    /// Drag points stamped so far.
    fed: usize,
    /// Mask pixels changed since the last upload (x0, y0, x1, y1), if any.
    dirty: Option<[usize; 4]>,
    /// Every mask pixel stamped so far (x0, y0, x1, y1), if any.
    covered: Option<[usize; 4]>,
    /// The selection's coverage per mask pixel: the trail shows only inside it, as the tool
    /// changes only what is selected ([`Self::set_clip`]).
    clip: Option<Vec<u8>>,
    tex: Option<TextureHandle>,
    /// The stroke's dabs, when the trail shows their coverage ([`Self::feed_dabs`]).
    dabs: Option<Dabs>,
    /// Coverage earlier strokes in the same mask left (the Remove Tool's waiting strokes); empty
    /// when there are none. A dab stroke's restamp keeps the larger of the two.
    base: Vec<u8>,
    /// [`Self::pooled`]: the texture comes from the last pooled trail of this size and goes back
    /// when this one is dropped; the context it goes back to, once drawn.
    pooled: bool,
    pool_ctx: Option<egui::Context>,
}

/// A pooled trail's texture between drags: its mask size and the mask pixels it still shows.
type PoolEntry = (TextureHandle, [usize; 2], Option<[usize; 4]>);

fn pool_id() -> egui::Id {
    egui::Id::unique("photocraft-stroke-trail-pool")
}

impl Drop for Trail {
    fn drop(&mut self) {
        if let (true, Some(ctx), Some(tex)) = (self.pooled, self.pool_ctx.take(), self.tex.take()) {
            let shown = match (self.covered, self.dirty) {
                (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
                (a, b) => a.or(b),
            };
            ctx.data_mut(|d| d.insert_temp::<Option<PoolEntry>>(pool_id(), Some((tex, [self.w, self.h], shown))));
        }
    }
}

/// The brush stroke behind a [`Trail::feed_dabs`] trail.
struct Dabs {
    renderer: StrokeRenderer,
    /// Coverage above this counts in full and the rest not at all ([`Trail::feed_reach`]: any;
    /// [`Trail::feed_hole`]: half); `None`: coverage as it is.
    threshold: Option<f32>,
    /// Document pixels the last "finish now" tail (a lone first dab, smoothing catch-up) covered.
    tail: photocraft_geom::Rect,
}

impl Trail {
    pub fn new(doc: [u32; 2]) -> Self {
        let mut k = doc[0].max(doc[1]).div_ceil(MAX_SIDE).max(1);
        while u64::from(doc[0].div_ceil(k).max(1)) * u64::from(doc[1].div_ceil(k).max(1)) > MAX_PIXELS {
            k = k.saturating_add(1);
        }
        let (w, h) = (doc[0].div_ceil(k).max(1) as usize, doc[1].div_ceil(k).max(1) as usize);
        Self {
            doc,
            k: k as f32,
            w,
            h,
            cov: vec![0; w * h],
            fed: 0,
            dirty: None,
            covered: None,
            clip: None,
            tex: None,
            dabs: None,
            base: Vec::new(),
            pooled: false,
            pool_ctx: None,
        }
    }

    /// Take the texture of the last pooled trail of this size, clearing only what that one showed,
    /// and give it back when dropped: one drag after another then don't each upload a blank
    /// page-sized texture at the press (75 ms on a 3000 × 4000 page). For the one trail a drag
    /// keeps (`PhotocraftApp::trail`).
    pub fn pooled(mut self) -> Self {
        self.pooled = true;
        self
    }

    /// Coverage at a mask pixel (tests).
    pub fn coverage(&self, x: usize, y: usize) -> u8 {
        if x < self.w && y < self.h { self.cov.get(y * self.w + x).copied().unwrap_or(0) } else { 0 }
    }

    /// Document pixels per mask pixel.
    pub fn scale(&self) -> f32 {
        self.k
    }

    /// Stamp the drag points not seen yet: round footprints of `diameter` document pixels joined
    /// into a capsule per segment (coverage is the max, so overlaps don't add up).
    pub fn feed(&mut self, points: &[[f64; 3]], diameter: f32) {
        if self.fed >= points.len() {
            return;
        }
        let k = f64::from(self.k);
        let r = (f64::from(diameter.max(1.0)) / 2.0) / k;
        let mask = |p: &[f64; 3]| [p[0] / k, p[1] / k];
        for i in self.fed..points.len() {
            let Some(b) = points.get(i).map(mask) else { break };
            let a = i.checked_sub(1).and_then(|j| points.get(j)).map_or(b, mask);
            self.capsule(a, b, r);
        }
        self.fed = points.len();
    }

    /// Show the coverage the brush's own dabs leave along the drag, as the stroke commit renders
    /// it (`photocraft_paint::retouch::stroke_coverage`): soft edges for a soft brush, the size and
    /// shape each dab takes from pen pressure and dynamics. `brush` is asked for once, on the first
    /// call. What finishing the stroke now would add (the press's lone first dab) shows too.
    pub fn feed_dabs(&mut self, points: &[[f64; 3]], brush: impl FnOnce() -> BrushSettings) {
        self.feed_dabs_with(points, brush, None);
    }

    /// Show where the brush's own dabs reach at all, in full: the Remove Tool removes every pixel a
    /// dab covers, however faintly (`retouch_cmds::remove`'s hole), so a soft tip's whole reach is
    /// tinted, not just its nominal radius or its opaque core.
    pub fn feed_reach(&mut self, points: &[[f64; 3]], brush: impl FnOnce() -> BrushSettings) {
        self.feed_dabs_with(points, brush, Some(0.0));
    }

    /// [`Self::feed_reach`] for a whole new drag into the same mask (the Remove Tool's waiting
    /// strokes, #6555): the earlier strokes' tint stays under it.
    pub fn feed_stroke_reach(&mut self, points: &[[f64; 3]], brush: impl FnOnce() -> BrushSettings) {
        self.base.clone_from(&self.cov);
        self.dabs = None;
        self.fed = 0;
        self.feed_reach(points, brush);
    }

    /// Show the pixels the brush's dabs cover at least half, in full and nothing else: the Remove
    /// Tool's hole (`retouch_cmds::remove`), which is exactly its hard round brush's footprint
    /// (user request: "only brush where the preview is").
    pub fn feed_hole(&mut self, points: &[[f64; 3]], brush: impl FnOnce() -> BrushSettings) {
        self.feed_dabs_with(points, brush, Some(0.5 - 1e-4));
    }

    /// [`Self::feed_hole`] for a whole new drag into the same mask (the Remove Tool's waiting
    /// strokes): the earlier strokes' tint stays under it.
    pub fn feed_stroke_hole(&mut self, points: &[[f64; 3]], brush: impl FnOnce() -> BrushSettings) {
        self.base.clone_from(&self.cov);
        self.dabs = None;
        self.fed = 0;
        self.feed_hole(points, brush);
    }

    fn feed_dabs_with(&mut self, points: &[[f64; 3]], brush: impl FnOnce() -> BrushSettings, threshold: Option<f32>) {
        if self.dabs.is_some() && self.fed >= points.len() {
            return;
        }
        let mut dabs =
            self.dabs.take().unwrap_or_else(|| Dabs { renderer: StrokeRenderer::new(&brush(), None, 1.0), threshold, tail: photocraft_geom::Rect::EMPTY });
        let new: Vec<StrokePoint> = points
            .get(self.fed..)
            .unwrap_or(&[])
            .iter()
            .filter(|p| p.iter().all(|v| v.is_finite()) && p[0].abs() < 1e7 && p[1].abs() < 1e7)
            .map(|p| StrokePoint::new(p[0], p[1], p[2] as f32))
            .collect();
        self.fed = points.len();
        dabs.renderer.push(&new);
        let mut changed = dabs.renderer.take_dirty_rect().union(&dabs.tail);
        let tail = dabs.renderer.tail_preview().map(|mut t| (t.take_dirty_rect(), t));
        dabs.tail = tail.as_ref().map_or(photocraft_geom::Rect::EMPTY, |(r, _)| *r);
        changed = changed.union(&dabs.tail);
        let tail = tail.map(|(_, t)| t);
        let renderer = &dabs.renderer;
        let threshold = dabs.threshold;
        let full = move |c: f32| match threshold {
            Some(t) if c > t => 1.0,
            Some(_) => 0.0,
            None => c,
        };
        let reach = threshold.is_some();
        let touches = |r| renderer.touches(r) || tail.as_ref().is_some_and(|t| t.touches(r));
        self.restamp(changed, reach, touches, |x, y| full(renderer.coverage_at(x, y).max(tail.as_ref().map_or(0.0, |t| t.coverage_at(x, y)))));
        self.dabs = Some(dabs);
    }

    /// Recompute the mask pixels over the document rectangle `r` from `cov` (document pixel →
    /// coverage 0..=1), sampled at each mask pixel's centre. With `block`, a mask pixel takes the
    /// largest coverage of all the document pixels it stands for instead: on a big document (one
    /// mask pixel per k x k) a thin Remove stroke can fall between the centres, and every pixel it
    /// touches is removed. `touches` says whether `cov` can be above 0 anywhere in a document
    /// rectangle, so blocks the stroke never reached aren't scanned pixel by pixel.
    fn restamp(&mut self, r: photocraft_geom::Rect, block: bool, touches: impl Fn(photocraft_geom::Rect) -> bool, cov: impl Fn(i32, i32) -> f32) {
        if r.is_empty() {
            return;
        }
        let k = f64::from(self.k);
        let x0 = (f64::from(r.x0) / k).floor().max(0.0) as usize;
        let y0 = (f64::from(r.y0) / k).floor().max(0.0) as usize;
        let x1 = (f64::from(r.x1) / k).ceil().clamp(0.0, self.w as f64) as usize;
        let y1 = (f64::from(r.y1) / k).ceil().clamp(0.0, self.h as f64) as usize;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // Document pixels of mask pixel `i` along a side `n` long: its centre, or its whole span
        // clipped to the document (at least one pixel).
        let span = |i: usize, n: u32| -> (i32, i32) {
            if block {
                let lo = (i as f64 * k) as i64;
                let hi = (((i + 1) as f64 * k) as i64).min(i64::from(n)).max(lo + 1);
                (i32::try_from(lo).unwrap_or(i32::MAX), i32::try_from(hi).unwrap_or(i32::MAX))
            } else {
                let c = ((i as f64 + 0.5) * k).floor() as i32;
                (c, c.saturating_add(1))
            }
        };
        for y in y0..y1 {
            let (dy0, dy1) = span(y, self.doc[1]);
            for x in x0..x1 {
                let (dx0, dx1) = span(x, self.doc[0]);
                let i = y * self.w + x;
                let base = self.base.get(i).copied().unwrap_or(0);
                let mut c = 0.0f32;
                let skip = base == u8::MAX || !touches(photocraft_geom::Rect::new(dx0, dy0, dx1, dy1));
                'block: for dy in if skip { 0..0 } else { dy0..dy1 } {
                    for dx in dx0..dx1 {
                        let v = cov(dx, dy);
                        if v > c {
                            c = v;
                            if c >= 1.0 {
                                break 'block;
                            }
                        }
                    }
                }
                let c = if c.is_finite() { (c.clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 };
                let c = c.max(base);
                if let Some(v) = self.cov.get_mut(i) {
                    *v = c;
                }
            }
        }
        self.mark([x0, y0, x1, y1]);
    }

    fn capsule(&mut self, a: [f64; 2], b: [f64; 2], r: f64) {
        if !(a.iter().chain(&b).all(|v| v.is_finite()) && r.is_finite()) {
            return;
        }
        let x0 = (a[0].min(b[0]) - r - 1.0).floor().max(0.0);
        let y0 = (a[1].min(b[1]) - r - 1.0).floor().max(0.0);
        let x1 = (a[0].max(b[0]) + r + 1.0).ceil().min(self.w as f64);
        let y1 = (a[1].max(b[1]) + r + 1.0).ceil().min(self.h as f64);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (x0, y0, x1, y1) = (x0 as usize, y0 as usize, x1 as usize, y1 as usize);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f64 + 0.5 - a[0], y as f64 + 0.5 - a[1]);
                let t = if len2 > 0.0 { ((px * dx + py * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (px - t * dx).hypot(py - t * dy);
                // One mask pixel of anti-aliasing at the edge.
                let c = ((r + 0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8;
                if let Some(v) = self.cov.get_mut(y * self.w + x)
                    && c > *v
                {
                    *v = c;
                }
            }
        }
        self.mark([x0, y0, x1, y1]);
    }

    /// Mask pixels `r` changed: upload them, and they are part of the stroke.
    fn mark(&mut self, r: [usize; 4]) {
        let [x0, y0, x1, y1] = r;
        for b in [&mut self.dirty, &mut self.covered] {
            let d = b.get_or_insert(r);
            *d = [d[0].min(x0), d[1].min(y0), d[2].max(x1), d[3].max(y1)];
        }
    }

    /// Show the trail only where `sel` (the document's selection, one channel) selects: the
    /// Remove tool and the retouching tools change nothing outside it (a user report: the trail
    /// looked like it painted outside the selection).
    pub fn set_clip(&mut self, sel: &photocraft_raster::Surface) {
        let k = f64::from(self.k);
        let width = i32::try_from(self.doc[0]).unwrap_or(i32::MAX);
        let ch = sel.channels().max(1);
        let mut clip = vec![0u8; self.w.saturating_mul(self.h)];
        let mut row = Vec::new();
        for y in 0..self.h {
            let dy = ((y as f64 + 0.5) * k).floor() as i32;
            sel.read_region_into(photocraft_geom::Rect::new(0, dy, width, dy.saturating_add(1)), &mut row);
            for x in 0..self.w {
                let dx = ((x as f64 + 0.5) * k).floor() as usize;
                let c = row.get(dx.saturating_mul(ch)).copied().unwrap_or(0.0);
                if let Some(v) = clip.get_mut(y * self.w + x) {
                    *v = if c.is_finite() { (c.clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 };
                }
            }
        }
        self.clip = Some(clip);
        self.dirty = Some([0, 0, self.w, self.h]);
    }

    /// Fill what the stroke encloses, as the Remove tool removes it too (`closeLoops`,
    /// `photocraft_algo::remove::close_loops`): shown on release, so circling an object shows
    /// the whole object going.
    pub fn fill_enclosed(&mut self) {
        let Some([x0, y0, x1, y1]) = self.covered else { return };
        // One mask pixel of margin, so the outside is connected around the stroke.
        let (x0, y0, x1, y1) = (x0.saturating_sub(1), y0.saturating_sub(1), (x1 + 1).min(self.w), (y1 + 1).min(self.h));
        let (bw, bh) = (x1 - x0, y1 - y0);
        let at = |x: usize, y: usize| (y0 + y) * self.w + x0 + x;
        let mask: Vec<bool> = (0..bw * bh).map(|i| self.cov.get(at(i % bw, i / bw)).is_some_and(|c| *c > 0)).collect();
        let filled = photocraft_algo::remove::close_loops(bw, bh, &mask);
        let mut changed = false;
        for (i, (&was, &now)) in mask.iter().zip(&filled).enumerate() {
            if now
                && !was
                && let Some(v) = self.cov.get_mut(at(i % bw, i / bw))
            {
                *v = 255;
                changed = true;
            }
        }
        if changed {
            self.mark([x0, y0, x1, y1]);
        }
    }

    fn image(&self, r: [usize; 4], color: Color32) -> ColorImage {
        let [x0, y0, x1, y1] = r;
        let mut px = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for y in y0..y1 {
            for x in x0..x1 {
                let mut c = self.coverage(x, y);
                if let Some(clip) = &self.clip {
                    c = ((u16::from(c) * u16::from(clip.get(y * self.w + x).copied().unwrap_or(0))) / 255) as u8;
                }
                px.push(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), ((u16::from(c) * u16::from(color.a())) / 255) as u8));
            }
        }
        ColorImage::new([x1 - x0, y1 - y0], px)
    }

    /// Upload what changed and draw the trail over the document (`doc_rect` = the document's
    /// screen rectangle, `flip` = mirrored view), tinted `color` where fully covered.
    /// Draw the trail over the document, whose corners are `quad` on screen (clockwise from its
    /// top-left, as `ViewXform::doc_quad` gives them): a turned or flipped view turns the trail
    /// with it. (Drawn into the turned document's upright bounds, a Remove trail showed nowhere
    /// near the stroke in a rotated view: user report.)
    pub fn draw(&mut self, painter: &egui::Painter, quad: [Pos2; 4], color: Color32) {
        let opts = TextureOptions::LINEAR;
        let dirty = self.dirty.take();
        if self.tex.is_none() && self.pooled {
            let ctx = painter.ctx().clone();
            if let Some((mut tex, size, shown)) = ctx.data_mut(|d| d.remove_temp::<Option<PoolEntry>>(pool_id())).flatten()
                && size == [self.w, self.h]
            {
                if let Some([x0, y0, x1, y1]) = shown.filter(|r| r[2] > r[0] && r[3] > r[1]) {
                    let clear = ColorImage::new([x1 - x0, y1 - y0], vec![Color32::TRANSPARENT; (x1 - x0) * (y1 - y0)]);
                    tex.set_partial([x0, y0], clear, opts);
                }
                self.tex = Some(tex);
            }
            self.pool_ctx = Some(ctx);
        }
        if self.tex.is_none() {
            // Blank, then what is stamped so far: colouring every pixel of a page-sized mask
            // would make the press wait.
            let blank = ColorImage::new([self.w, self.h], vec![Color32::TRANSPARENT; self.w.saturating_mul(self.h)]);
            self.tex = Some(painter.ctx().load_texture("stroke-trail", blank, opts));
        }
        if let Some(r) = dirty {
            let img = self.image(r, color);
            if let Some(t) = self.tex.as_mut() {
                t.set_partial([r[0], r[1]], img, opts);
            }
        }
        let Some(t) = &self.tex else { return };
        // The mask's last column/row may reach past the document (sizes rounded up).
        let (u, v) = (self.doc[0] as f32 / (self.w as f32 * self.k), self.doc[1] as f32 / (self.h as f32 * self.k));
        if !quad.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return;
        }
        let uv = [pos2(0.0, 0.0), pos2(u, 0.0), pos2(u, v), pos2(0.0, v)];
        let mut mesh = egui::Mesh::with_texture(t.id());
        for (pos, uv) in quad.into_iter().zip(uv) {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trail_is_the_union_of_round_footprints_along_the_drag() {
        let mut t = Trail::new([200, 100]);
        // Many tiny steps with a wide brush (what zoomed-in drags send).
        let pts: Vec<[f64; 3]> = (0..200).map(|i| [40.0 + f64::from(i) * 0.5, 50.0 + (f64::from(i) * 0.3).sin(), 1.0]).collect();
        t.feed(&pts[..100], 40.0);
        t.feed(&pts, 40.0);
        assert_eq!(t.coverage(90, 50), 255, "on the path");
        assert_eq!(t.coverage(90, 50 + 15), 255, "inside the footprint");
        assert_eq!(t.coverage(90, 50 + 25), 0, "outside the footprint: no wedges reaching out");
        assert_eq!(t.coverage(5, 50), 0, "nothing behind the start");
        assert_eq!(t.coverage(170, 50), 0, "nothing past the end");
        // Every covered pixel lies within the brush radius of the path.
        for y in 0..100 {
            for x in 0..200 {
                if t.coverage(x, y) > 0 {
                    let d = pts.iter().map(|p| (x as f64 + 0.5 - p[0]).hypot(y as f64 + 0.5 - p[1])).fold(f64::MAX, f64::min);
                    assert!(d <= 21.5, "({x}, {y}) is {d} px from the path");
                }
            }
        }
    }

    #[test]
    fn each_stroke_fed_whole_is_stamped_in_full() {
        let mut t = Trail::new([300, 300]);
        let strokes: [&[[f64; 3]]; 3] = [
            &[[50.0, 50.0, 1.0], [120.0, 50.0, 1.0], [200.0, 50.0, 1.0]],
            &[[50.0, 120.0, 1.0], [120.0, 120.0, 1.0]],
            &[[50.0, 200.0, 1.0], [80.0, 200.0, 1.0], [120.0, 200.0, 1.0], [160.0, 200.0, 1.0], [200.0, 200.0, 1.0], [260.0, 200.0, 1.0]],
        ];
        let brush = BrushSettings { size: 10.0, ..Default::default() };
        for s in strokes {
            t.feed_stroke_reach(s, || brush.clone());
        }
        for (x, y) in [(50, 50), (85, 50), (199, 50), (50, 120), (85, 120), (119, 120), (50, 200), (65, 200), (100, 200), (259, 200)] {
            assert_eq!(t.coverage(x, y), 255, "({x}, {y}) lies on a stroke");
        }
        assert_eq!(t.coverage(50, 85), 0, "no capsule joins one stroke's end to the next one's start");
        assert_eq!(t.coverage(150, 160), 0);
    }

    /// The Remove Tool removes every pixel a dab touches: its trail is the dabs' whole reach in
    /// full, a soft tip's well past the nominal radius, and never less than the coverage itself.
    #[test]
    fn a_reach_trail_tints_all_a_soft_tip_touches() {
        let pts = [[50.0, 50.0, 1.0], [150.0, 50.0, 1.0]];
        let brush = BrushSettings { size: 20.0, hardness: 0.0, ..Default::default() };
        let mut reach = Trail::new([200, 100]);
        reach.feed_reach(&pts, || brush.clone());
        let mut soft = Trail::new([200, 100]);
        soft.feed_dabs(&pts, || brush.clone());
        let r = photocraft_paint::tip_reach(10.0, 0.0);
        assert!(r > 15.0, "a soft tip reaches past its 10 px radius: {r}");
        assert_eq!(reach.coverage(100, 50 + 14), 255, "4 px past the radius, still removed");
        assert!(soft.coverage(100, 50 + 14) < 128, "where the soft coverage is faint");
        assert_eq!(reach.coverage(100, 50 + r.ceil() as usize + 2), 0, "nothing past the reach");
        // Where the soft trail shows anything the reach is tinted in full (it also takes coverage
        // too faint to show as a soft trail's 8 bits).
        for y in 0..100 {
            for x in 0..200 {
                assert!(soft.coverage(x, y) == 0 || reach.coverage(x, y) == 255, "({x}, {y})");
                assert!(matches!(reach.coverage(x, y), 0 | 255), "({x}, {y}): all or nothing");
            }
        }
    }

    /// A waiting Remove stroke keeps its tint where a later one crosses it (each restamps only the
    /// area it changed, over what was there).
    #[test]
    fn a_later_reach_stroke_keeps_the_earlier_ones_tint() {
        let mut t = Trail::new([200, 200]);
        let brush = BrushSettings { size: 20.0, ..Default::default() };
        t.feed_stroke_reach(&[[20.0, 100.0, 1.0], [180.0, 100.0, 1.0]], || brush.clone());
        t.feed_stroke_reach(&[[100.0, 20.0, 1.0], [100.0, 180.0, 1.0]], || brush.clone());
        for (x, y) in [(40, 100), (95, 100), (100, 100), (105, 100), (160, 100), (100, 40), (100, 160)] {
            assert_eq!(t.coverage(x, y), 255, "({x}, {y}) lies on a stroke");
        }
        assert_eq!(t.coverage(40, 40), 0);
    }

    /// On a big document one mask pixel stands for k x k document pixels. A thin Remove stroke
    /// that falls between the mask pixels' centres still removes what it touches, so it still
    /// shows.
    #[test]
    fn a_thin_reach_stroke_on_a_big_document_still_shows() {
        // A 2 px brush reaches document rows 10-14, a 4 px one rows 9-16; the mask holds
        // several document pixels per mask pixel on these sizes (`scale`).
        for (doc, size) in [([6000, 4000], 2.0), ([12000, 8000], 4.0)] {
            let brush = BrushSettings { size, hardness: 1.0, ..Default::default() };
            let pts = [[300.0, 12.5, 1.0], [3000.0, 12.5, 1.0]];
            let mut t = Trail::new(doc);
            t.feed_reach(&pts, || brush.clone());
            let k = t.scale();
            assert!(k > 1.0, "{doc:?} is reduced");
            let (x, rows) = ((1500.0 / k) as usize, (9.0 / k) as usize..=(16.0 / k) as usize);
            let below = (16.0 / k) as usize + 2;
            assert!(rows.clone().any(|y| t.coverage(x, y) == 255), "{size} px on {doc:?}: the stroke shows");
            assert_eq!(t.coverage(x, below), 0, "{size} px on {doc:?}: nothing below it");
            let mut s = Trail::new(doc);
            s.feed_stroke_reach(&pts, || brush.clone());
            assert!(rows.clone().any(|y| s.coverage(x, y) == 255), "{size} px on {doc:?}: a waiting stroke too");
        }
    }

    /// A later stroke restamps its whole dirty rectangle, earlier strokes' tint included, also
    /// off its own path.
    #[test]
    fn a_crossing_reach_stroke_keeps_the_earlier_tint_inside_its_rect() {
        let mut t = Trail::new([200, 200]);
        let brush = BrushSettings { size: 20.0, ..Default::default() };
        t.feed_stroke_reach(&[[20.0, 100.0, 1.0], [180.0, 100.0, 1.0]], || brush.clone());
        t.feed_stroke_reach(&[[20.0, 20.0, 1.0], [180.0, 180.0, 1.0]], || brush.clone());
        assert_eq!(t.coverage(150, 100), 255, "the first stroke, off the second, inside its rect");
        assert_eq!(t.coverage(50, 100), 255);
        assert_eq!(t.coverage(150, 150), 255, "the second stroke");
        assert_eq!(t.coverage(150, 40), 0);
    }

    #[test]
    fn hostile_points_and_huge_documents_are_safe() {
        let mut t = Trail::new([300_000, 2]);
        assert!(t.scale() > 1.0 && t.w <= MAX_SIDE as usize);
        // A page stays at full resolution; a huge one is reduced to the pixel budget.
        assert_eq!(Trail::new([2374, 3000]).scale(), 1.0);
        let big = Trail::new([8000, 6000]);
        assert!(big.scale() >= 2.0 && (big.w * big.h) as u64 <= MAX_PIXELS);
        t.feed(&[[f64::NAN, 1.0, 1.0], [f64::INFINITY, -1e300, 1.0], [-5.0, -5.0, 1.0], [1e12, 1.0, 1.0]], 1e9);
        t.feed(&[], 10.0);
        let mut e = Trail::new([0, 0]);
        e.feed(&[[0.0, 0.0, 1.0]], 0.0);
        assert!(e.coverage(0, 0) > 0 && e.coverage(5, 5) == 0);
        e.fill_enclosed();
        e.set_clip(&photocraft_raster::Surface::new(photocraft_color::PixelFormat::GRAY8));
    }

    /// A user report: with a selection the Remove trail showed outside it, where nothing changes.
    #[test]
    fn the_trail_shows_only_inside_the_selection() {
        let mut t = Trail::new([100, 100]);
        let mut sel = photocraft_raster::Surface::new(photocraft_color::PixelFormat::GRAY8);
        sel.fill_rect(photocraft_geom::Rect::new(0, 0, 50, 100), &[1.0]);
        t.set_clip(&sel);
        t.feed(&[[20.0, 50.0, 1.0], [80.0, 50.0, 1.0]], 10.0);
        let img = t.image([0, 0, 100, 100], Color32::from_rgba_unmultiplied(255, 0, 0, 200));
        assert!(img.pixels[50 * 100 + 30].a() > 150, "inside the selection the trail shows");
        assert_eq!(img.pixels[50 * 100 + 70].a(), 0, "outside it, nothing");
        assert!(t.coverage(70, 50) > 0, "the coverage itself is kept");
    }

    /// A user report: circling an object removes its inside too, so the released trail fills it.
    #[test]
    fn a_closed_loop_fills_its_inside_and_an_open_stroke_does_not() {
        let ring: Vec<[f64; 3]> = (0..=64)
            .map(|i| {
                let a = f64::from(i) / 64.0 * std::f64::consts::TAU;
                [50.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin(), 1.0]
            })
            .collect();
        let mut t = Trail::new([100, 100]);
        t.feed(&ring, 6.0);
        assert_eq!(t.coverage(50, 50), 0);
        t.fill_enclosed();
        assert_eq!(t.coverage(50, 50), 255, "the inside is filled");
        assert_eq!(t.coverage(5, 5), 0, "the outside isn't");
        let mut open = Trail::new([100, 100]);
        open.feed(&ring[..40], 6.0);
        open.fill_enclosed();
        assert_eq!(open.coverage(50, 50), 0, "an open arc encloses nothing");
        // A second, shorter stroke is stamped whole.
        open.feed_stroke_reach(&[[10.0, 90.0, 1.0], [12.0, 90.0, 1.0]], || BrushSettings { size: 4.0, hardness: 1.0, ..Default::default() });
        assert!(open.coverage(10, 90) > 0);
    }

    /// A pooled trail takes the last one's texture and clears only what that one showed: no
    /// page-sized upload at each press (user report: the Smart Fill brush felt slower than the
    /// Brush). A trail of another size, or one not pooled, gets its own.
    #[test]
    fn a_pooled_trail_reuses_the_last_ones_texture_and_clears_only_its_stroke() {
        let ctx = egui::Context::default();
        let input = || egui::RawInput { max_texture_side: Some(8192), ..Default::default() };
        let quad = [pos2(0.0, 0.0), pos2(100.0, 0.0), pos2(100.0, 100.0), pos2(0.0, 100.0)];
        let mut first_id = None;
        let mut out = ctx.run_ui(input(), |ui| {
            let mut t = Trail::new([3000, 4000]).pooled();
            t.feed(&[[100.0, 100.0, 1.0], [300.0, 120.0, 1.0]], 40.0);
            t.draw(ui.painter(), quad, Color32::RED);
            first_id = t.tex.as_ref().map(TextureHandle::id);
        });
        assert!(
            out.textures_delta.set.values().flat_map(|ds| ds.iter()).any(|d| d.pos.is_none() && d.image.size() == [3000, 4000]),
            "the first one uploads its blank page"
        );
        out.textures_delta.clear();
        let mut second_id = None;
        let mut out = ctx.run_ui(input(), |ui| {
            let mut t = Trail::new([3000, 4000]).pooled();
            t.feed(&[[2000.0, 3000.0, 1.0]], 40.0);
            t.draw(ui.painter(), quad, Color32::RED);
            second_id = t.tex.as_ref().map(TextureHandle::id);
        });
        assert!(first_id.is_some());
        assert_eq!(second_id, first_id, "the same texture");
        assert!(out.textures_delta.set.values().flat_map(|ds| ds.iter()).all(|d| d.pos.is_some()), "only partial uploads");
        let cleared: Vec<[usize; 2]> = out.textures_delta.set.values().flat_map(|ds| ds.iter()).map(|d| d.image.size()).collect();
        assert!(cleared.iter().all(|[w, h]| w * h < 300 * 100), "the first stroke's rect and the new stamp: {cleared:?}");
        out.textures_delta.clear();
        // Another size is a fresh texture.
        let mut out = ctx.run_ui(input(), |ui| {
            let mut t = Trail::new([500, 500]).pooled();
            t.draw(ui.painter(), quad, Color32::RED);
        });
        assert!(out.textures_delta.set.values().flat_map(|ds| ds.iter()).any(|d| d.pos.is_none() && d.image.size() == [500, 500]));
        out.textures_delta.clear();
    }
}
