//! Filter › Liquify…: a full-window dialog like Photoshop's (tool strip on the left, properties on
//! the right, preview in the middle, OK / Cancel).
//!
//! The preview is a CPU proxy: the layer box-downsampled once to at most 1600 px
//! (`ProxyImage`), re-rendered through the displacement field only where a dab changed it
//! (bilinear field and source), and uploaded with a partial texture update. A dab plus its
//! update costs well under a millisecond on a 24 MP layer (see `bench_liquify`). Strokes are
//! recorded exactly as the engine replays them (`stroke_begin` + `stroke_segment` per point), so
//! OK runs `filter.liquify` with the same strokes and gets the same field.

use egui::{Align2, Color32, FontId, Pos2, Rect as ERect, Sense, Stroke, TextureHandle, pos2, vec2};
use photocraft_algo::liquify::{LiquifyField, LiquifyStroke, LiquifyTool, MAX_LIVE_MS, ProxyImage, auto_cell};
use photocraft_doc::{DocId, Document, LayerId};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::canvas::ToolEvent;
use crate::theme::Tokens;
use crate::widgets;

/// Longest side of the preview proxy (px).
const PROXY_SIDE: usize = 1600;
const MAX_VIEW_PREVIEW_PIXELS: usize = 8 * 1024 * 1024;
/// The largest Liquify brush diameter (px).
const MAX_SIZE: f32 = 15000.0;
/// Time a frame may spend rendering new tiles of the zoomed-in preview ([`DetailTile`]) beyond
/// the first; the rest wait for the next frames, with the proxy in their place meanwhile.
const DETAIL_BUDGET_MS: f64 = 6.0;
const LEFT_W: f32 = 48.0;
const RIGHT_W: f32 = 292.0;
const REDO_STACK_LIMIT: usize = 100;

/// Native component sampling keeps the other components and opacity at the destination. Work
/// stays bounded by the dirty proxy/viewport rectangle; a dab never scans the full source.
#[allow(clippy::too_many_arguments)]
fn render_components(
    source: &Surface,
    source_bounds: Rect,
    field: &LiquifyField,
    scale: f64,
    target: &Value,
    bounds: Rect,
    dirty: Rect,
    out: &mut [[u8; 4]],
) -> bool {
    let Ok(Some(colors)) = photocraft_engine::color_channels::explicit(&json!({"target":target}), source.format().mode.color_channels()) else { return false };
    let width = bounds.width() as usize;
    if source_bounds.is_empty() || bounds.is_empty() || !scale.is_finite() || scale <= 0.0 || width.checked_mul(bounds.height() as usize) != Some(out.len()) {
        return false;
    }
    let fmt = source.format();
    let mut native = vec![0.0; fmt.channels()];
    let dirty = dirty.intersect(&bounds);
    for y in dirty.y0..dirty.y1 {
        for x in dirty.x0..dirty.x1 {
            let px = f64::from(field.bounds.x0) + (f64::from(x.saturating_sub(source_bounds.x0)) + 0.5) * scale;
            let py = f64::from(field.bounds.y0) + (f64::from(y.saturating_sub(source_bounds.y0)) + 0.5) * scale;
            let displacement = field.sample(px, py);
            let sx = (f64::from(x) + displacement[0] / scale).clamp(f64::from(source_bounds.x0), f64::from(source_bounds.x1 - 1));
            let sy = (f64::from(y) + displacement[1] / scale).clamp(f64::from(source_bounds.y0), f64::from(source_bounds.y1 - 1));
            let (x0, y0) = (sx.floor() as i32, sy.floor() as i32);
            let (fx, fy) = ((sx - f64::from(x0)) as f32, (sy - f64::from(y0)) as f32);
            let taps = [
                (x0, y0, (1.0 - fx) * (1.0 - fy)),
                (x0.saturating_add(1).min(source_bounds.x1 - 1), y0, fx * (1.0 - fy)),
                (x0, y0.saturating_add(1).min(source_bounds.y1 - 1), (1.0 - fx) * fy),
                (x0.saturating_add(1).min(source_bounds.x1 - 1), y0.saturating_add(1).min(source_bounds.y1 - 1), fx * fy),
            ];
            let alpha_index = fmt.mode.color_channels();
            let alpha = |tx, ty| if fmt.alpha { source.sample_channel(tx, ty, alpha_index) } else { 1.0 };
            let warped_alpha: f32 = taps.iter().map(|(tx, ty, w)| alpha(*tx, *ty) * w).sum();
            for (channel, value) in native.iter_mut().enumerate() {
                *value = if colors.contains(channel) {
                    if warped_alpha > 0.0 {
                        taps.iter().map(|(tx, ty, w)| source.sample_channel(*tx, *ty, channel) * alpha(*tx, *ty) * w).sum::<f32>() / warped_alpha
                    } else {
                        0.0
                    }
                } else {
                    source.sample_channel(x, y, channel)
                };
            }
            let rgba = photocraft_raster::to_rgba(&fmt, &native);
            let a = rgba[3].clamp(0.0, 1.0);
            let encoded = [rgba[0] * a, rgba[1] * a, rgba[2] * a, a].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            let index = (y - bounds.y0) as usize * width + (x - bounds.x0) as usize;
            if let Some(pixel) = out.get_mut(index) {
                *pixel = encoded;
            }
        }
    }
    true
}

/// Options shown in the properties panel (and settable over the control channel).
#[derive(Clone, Debug)]
pub struct LiquifyOpts {
    pub tool: LiquifyTool,
    pub size: f32,
    pub density: f32,
    pub pressure: f32,
    pub rate: f32,
    pub show_mesh: bool,
    /// 0 small, 1 medium, 2 large.
    pub mesh_size: usize,
    pub show_mask: bool,
    pub show_backdrop: bool,
    /// Show Backdrop › Use: the layer shown as the backdrop (its id), `None` for All Layers.
    pub backdrop_layer: Option<u64>,
    pub backdrop_mode: BackdropMode,
    pub backdrop_opacity: f32,
    pub reconstruct_amount: f32,
}

/// Show Backdrop › Mode, as Photoshop draws them (#7609): In Front lays the backdrop over the
/// image at the Opacity, Behind lays the image over the backdrop at the Opacity, and Blend fades
/// the image to 100 − Opacity under the backdrop at the Opacity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackdropMode {
    #[default]
    InFront,
    Behind,
    Blend,
}

impl BackdropMode {
    const ALL: [(BackdropMode, &str); 3] = [(BackdropMode::InFront, "inFront"), (BackdropMode::Behind, "behind"), (BackdropMode::Blend, "blend")];

    fn key(self) -> &'static str {
        Self::ALL.iter().find(|(m, _)| *m == self).map_or("inFront", |(_, k)| k)
    }
}

impl Default for LiquifyOpts {
    fn default() -> Self {
        LiquifyOpts {
            tool: LiquifyTool::ForwardWarp,
            size: 100.0,
            density: 50.0,
            pressure: 100.0,
            rate: 80.0,
            show_mesh: false,
            mesh_size: 1,
            show_mask: true,
            show_backdrop: false,
            backdrop_layer: None,
            backdrop_mode: BackdropMode::InFront,
            backdrop_opacity: 50.0,
            reconstruct_amount: 100.0,
        }
    }
}

/// The `prefs.dialogs` key under which the brush settings are remembered between uses and
/// launches (#418).
const REMEMBERED: &str = "filter.liquify";

impl LiquifyOpts {
    /// Applies the settings named in `v` (the control channel's and the remembered keys),
    /// clamped to their ranges; the others are left as they are. A bad `tool` is an error, after
    /// everything else has been applied.
    pub fn apply(&mut self, v: &Value) -> Result<(), String> {
        let num = |k: &str| v.get(k).and_then(Value::as_f64).filter(|n| n.is_finite()).map(|n| n as f32);
        let flag = |k: &str| v.get(k).and_then(Value::as_bool);
        if let Some(n) = num("size") {
            self.size = n.clamp(1.0, MAX_SIZE);
        }
        for (k, slot) in
            [("density", &mut self.density), ("pressure", &mut self.pressure), ("rate", &mut self.rate), ("backdropOpacity", &mut self.backdrop_opacity)]
        {
            if let Some(n) = num(k) {
                *slot = n.clamp(0.0, 100.0);
            }
        }
        for (k, slot) in [("showMesh", &mut self.show_mesh), ("showMask", &mut self.show_mask), ("showBackdrop", &mut self.show_backdrop)] {
            if let Some(b) = flag(k) {
                *slot = b;
            }
        }
        // `"all"` (or anything but a layer id) is All Layers.
        if let Some(u) = v.get("backdropUse") {
            self.backdrop_layer = u.as_u64();
        }
        if let Some(m) = v.get("backdropMode").and_then(Value::as_str).and_then(|m| BackdropMode::ALL.iter().find(|(_, k)| *k == m)) {
            self.backdrop_mode = m.0;
        }
        if let Some(m) = v.get("meshSize").and_then(Value::as_str) {
            self.mesh_size = match m {
                "small" => 0,
                "large" => 2,
                _ => 1,
            };
        }
        if let Some(t) = v.get("tool") {
            let tool: LiquifyTool = serde_json::from_value(t.clone()).map_err(|e| format!("bad tool: {e}"))?;
            // Strokes can twirl counterclockwise, but no tool does: hold Alt with Twirl Clockwise.
            if tool == LiquifyTool::TwirlCcw {
                return Err(format!("{t} is not a Liquify tool: choose twirlCw and hold Alt (Option) to twirl counterclockwise"));
            }
            if !LiquifyTool::ALL.contains(&tool) {
                return Err(format!("{t} is not a Liquify tool"));
            }
            self.tool = tool;
        }
        Ok(())
    }

    /// The settings as [`LiquifyOpts::apply`] reads them.
    pub fn to_json(&self) -> Value {
        let mesh = ["small", "medium", "large"].get(self.mesh_size).copied().unwrap_or("medium");
        json!({
            "tool": self.tool,
            "size": self.size,
            "density": self.density,
            "pressure": self.pressure,
            "rate": self.rate,
            "showMesh": self.show_mesh,
            "meshSize": mesh,
            "showMask": self.show_mask,
            "showBackdrop": self.show_backdrop,
            "backdropUse": self.backdrop_layer.map_or(json!("all"), |id| json!(id)),
            "backdropMode": self.backdrop_mode.key(),
            "backdropOpacity": self.backdrop_opacity,
        })
    }
}

pub struct LiquifyDialog {
    /// Document this dialog belongs to (#5115).
    pub document: DocId,
    pub layer: LayerId,
    layer_name: String,
    canvas: Rect,
    cell: f64,
    pub field: LiquifyField,
    pub strokes: Vec<LiquifyStroke>,
    redo: Vec<LiquifyStroke>,
    /// The stroke being drawn and its last point.
    cur: Option<(LiquifyStroke, [f64; 3])>,
    /// The lasso polygon being drawn (document px) and whether it thaws (Alt held at pointer-down).
    lasso: Option<(bool, Vec<[f64; 2]>)>,
    proxy: ProxyImage,
    source: Surface,
    target: Value,
    native_proxy: Option<Surface>,
    out: Vec<[u8; 4]>,
    tex: Option<TextureHandle>,
    /// Proxy pixels to re-render and upload (x0, y0, x1, y1).
    dirty: Option<[usize; 4]>,
    /// Document-pixel preview used above 100% zoom: the part of the image in view, drawn from
    /// tiles of `tile_side` document pixels a side ([`DetailTile`]), keyed by their column and row
    /// from the canvas's corner.
    view_bounds: Option<Rect>,
    tile_side: i32,
    tiles: std::collections::HashMap<(i32, i32), DetailTile>,
    view_source_scratch: Vec<[f32; 4]>,
    /// The backdrop and the Use it shows (see [`LiquifyOpts::backdrop_layer`]).
    backdrop: Option<(Option<u64>, TextureHandle)>,
    mask_tex: Option<TextureHandle>,
    mask_dirty: bool,
    pub opts: LiquifyOpts,
    /// Screen px per document px (0 = fit on next frame) and the view centre (document px).
    zoom: f32,
    center: [f64; 2],
    hover: Option<[f64; 2]>,
    /// Alt+right-drag (or Control+Alt-drag) resizing the brush: screen anchor, starting size, starting density.
    brush_resize: Option<(Pos2, f32, f32)>,
    /// A brush size key being held ([`size_keys`]).
    size_key: Option<SizeKey>,
    last_dab: f64,
    /// Last dab + proxy update time (ms), shown in the footer.
    pub dab_ms: f64,
    /// CPU time spent refreshing the zoomed-in source-resolution preview.
    pub preview_ms: f64,
    /// The smart filter being edited: OK updates it instead of adding a new Liquify filter.
    smart_filter: Option<usize>,
    /// Preview (P): off, the image is drawn unwarped while strokes still change the field, as
    /// Photoshop's Preview checkbox does (#7905). Every opening starts with it on.
    pub preview: bool,
    /// The undisplaced field drawn while Preview is off. It is as large as `field`, so it exists
    /// only while Preview is off: made when Preview is turned off, freed when it's turned back on.
    identity: Option<LiquifyField>,
    /// The document's selection when the dialog opened, which OK applies Liquify through: the
    /// preview mixes the same way (#9541). `None` without one.
    selection: Option<PreviewSelection>,
}

/// A tile of the preview above 100 % zoom: the layer at its own resolution through the field.
/// Panning renders only the tiles it brings into view, a few a frame, rather than the whole view
/// again every frame, which made panning a zoomed-in Liquify lag (user report).
struct DetailTile {
    /// Its document pixels (within the canvas).
    bounds: Rect,
    /// Premultiplied RGBA8, row-major over `bounds`.
    out: Vec<[u8; 4]>,
    tex: Option<TextureHandle>,
    /// Pixels to render again (document px, within `bounds`).
    dirty: Option<Rect>,
    /// Rendering it was refused (`render_full_resolution`'s source limit): the proxy shows there.
    failed: bool,
}

/// A brush size key being held: which way it steps, and when it went down and last stepped
/// (seconds, egui's clock), so it repeats on the brush keys' own clock (`brush_key_repeat`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct SizeKey {
    key: egui::Key,
    up: bool,
    pressed: f64,
    last: f64,
}

/// The selection a Liquify preview is shown through, as the engine applies it on OK
/// (`distort_cmds::mix_by_selection`): the result over the original by its coverage. On a smart
/// object with a filter mask it is that mask, which the engine shows every filter through.
struct PreviewSelection {
    mask: photocraft_doc::LayerMask,
    /// Coverage at each proxy pixel (row-major, the proxy's size).
    proxy: Vec<f32>,
    /// What shows where the mask hides the result, when that isn't the dialog's source: a filter
    /// mask shows the smart object's placed pixels, without any filter (`filter_mask::mix`). With
    /// its proxy, the same size as the dialog's.
    base: Option<(Surface, ProxyImage)>,
}

impl PreviewSelection {
    /// `sel` with its coverage sampled at `proxy`'s pixels. Kept even when every proxy pixel is
    /// selected: a gap narrower than a proxy pixel still shows in the source-resolution crop.
    fn new(mask: photocraft_doc::LayerMask, proxy: &ProxyImage, base: Option<Surface>) -> Self {
        let (bx, by, s) = (f64::from(proxy.bounds.x0), f64::from(proxy.bounds.y0), proxy.scale);
        let mut cov = Vec::with_capacity(proxy.w * proxy.h);
        for y in 0..proxy.h {
            let dy = (by + (y as f64 + 0.5) * s).floor() as i32;
            for x in 0..proxy.w {
                let dx = (bx + (x as f64 + 0.5) * s).floor() as i32;
                cov.push(mask.value(dx, dy).clamp(0.0, 1.0));
            }
        }
        let base = base.map(|b| {
            let p = ProxyImage::new(&b, proxy.bounds, PROXY_SIDE);
            (b, p)
        });
        PreviewSelection { mask, proxy: cov, base }
    }
}

/// `new` over `old` (premultiplied RGBA8) by coverage `c`.
fn mix(new: [u8; 4], old: [f32; 4], c: f32) -> [u8; 4] {
    std::array::from_fn(|k| (f32::from(new[k]) * c + old[k].clamp(0.0, 1.0) * 255.0 * (1.0 - c) + 0.5).clamp(0.0, 255.0) as u8)
}

fn union(a: Option<[usize; 4]>, b: [usize; 4]) -> Option<[usize; 4]> {
    if b[0] >= b[2] || b[1] >= b[3] {
        return a;
    }
    Some(match a {
        Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
        None => b,
    })
}

fn union_rect(a: Option<Rect>, b: Rect) -> Option<Rect> {
    if b.is_empty() {
        return a;
    }
    Some(match a {
        Some(a) => Rect::new(a.x0.min(b.x0), a.y0.min(b.y0), a.x1.max(b.x1), a.y1.max(b.y1)),
        None => b,
    })
}

/// The side of the zoomed-in preview's tiles for a view `longest` document pixels across: about
/// a third of it, so a pan brings in a few tiles at a time, from 64 to 512 px.
fn detail_tile_side(longest: f64) -> i32 {
    let third = if longest.is_finite() { (longest / 3.0).clamp(1.0, 4096.0) as u32 } else { 512 };
    third.max(64).next_power_of_two().min(512) as i32
}

/// Mixes `dirty` pixels (document px, within `bounds`) of a source-resolution preview `out` over
/// the original by the selection `sel`.
fn select_into(sel: Option<&PreviewSelection>, source: &Surface, bounds: Rect, dirty: Rect, out: &mut [[u8; 4]]) {
    let Some(sel) = sel else { return };
    let (w, dw) = (bounds.width() as usize, dirty.width() as usize);
    // One row of originals at a time.
    let mut old = vec![[0.0f32; 4]; dw];
    for y in dirty.y0..dirty.y1 {
        sel.base.as_ref().map_or(source, |(b, _)| b).read_rgba_into(Rect::new(dirty.x0, y, dirty.x1, y + 1), &mut old);
        for x in dirty.x0..dirty.x1 {
            let c = sel.mask.value(x, y).clamp(0.0, 1.0);
            if c >= 1.0 {
                continue;
            }
            let at = ((y - bounds.y0) as usize) * w + (x - bounds.x0) as usize;
            if let (Some(new), Some(o)) = (out.get_mut(at), old.get((x - dirty.x0) as usize)) {
                // Straight to premultiplied, as the preview's pixels are.
                let o = [o[0] * o[3], o[1] * o[3], o[2] * o[3], o[3]];
                *new = mix(*new, o, c);
            }
        }
    }
}

/// Uploads tile `key`'s `dirty` pixels: a partial update, or the whole tile as its first texture.
fn upload_tile(ctx: &egui::Context, tile: &mut DetailTile, key: (i32, i32), dirty: Rect) {
    let b = tile.bounds;
    let w = b.width() as usize;
    let color = |p: &[u8; 4]| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]);
    match &mut tile.tex {
        Some(tex) => {
            let (x0, y0) = ((dirty.x0 - b.x0) as usize, (dirty.y0 - b.y0) as usize);
            let (x1, y1) = ((dirty.x1 - b.x0) as usize, (dirty.y1 - b.y0) as usize);
            let mut px = Vec::with_capacity((x1 - x0) * (y1 - y0));
            for y in y0..y1 {
                if let Some(row) = tile.out.get(y * w + x0..y * w + x1) {
                    px.extend(row.iter().map(color));
                }
            }
            if px.len() == (x1 - x0) * (y1 - y0) {
                tex.set_partial([x0, y0], egui::ColorImage::new([x1 - x0, y1 - y0], px), egui::TextureOptions::NEAREST);
            }
        }
        None => {
            let image = egui::ColorImage::new([w, b.height() as usize], tile.out.iter().map(color).collect());
            tile.tex = Some(ctx.load_texture(format!("liquify-detail-{}-{}", key.0, key.1), image, egui::TextureOptions::NEAREST));
        }
    }
}

impl LiquifyDialog {
    pub fn describe(&self) -> Value {
        json!({
            "document": self.document.0,
            "layer": self.layer.0,
            "tool": self.opts.tool,
            "size": self.opts.size,
            "strokes": self.strokes.len() + usize::from(self.cur.is_some()),
            "redo": self.redo.len(),
            "meshSize": self.cell,
            "preview": self.preview,
            "maxDisplacement": self.field.max_displacement(),
            "proxy": [self.proxy.w, self.proxy.h],
            "dabMs": self.dab_ms,
            "fullResolutionPreview": self.view_bounds.is_some(),
            "previewMs": self.preview_ms,
            "smartFilter": self.smart_filter,
        })
    }

    fn template(&self, tool: LiquifyTool) -> LiquifyStroke {
        let o = &self.opts;
        LiquifyStroke {
            tool,
            size: f64::from(o.size),
            density: f64::from(o.density),
            pressure: f64::from(o.pressure),
            rate: f64::from(o.rate),
            points: Vec::new(),
            amount: None,
        }
    }

    /// The field changed in `doc_rect`: the proxy's pixels there are drawn again now, and the
    /// frame's upload takes everything changed since the last one. Only this change's pixels are
    /// rendered: rendering the frame's whole union again after every dab made a quick stroke's
    /// frames cost more with each pointer move.
    fn mark(&mut self, doc_rect: Rect, mask: bool) {
        if doc_rect.is_empty() {
            return;
        }
        let r = self.proxy.proxy_rect(doc_rect);
        if r[0] < r[2] && r[1] < r[3] {
            self.render_proxy(r);
        }
        self.dirty = union(self.dirty, r);
        self.dirty_tiles(doc_rect);
        self.mask_dirty |= mask;
    }

    /// The zoomed-in preview's tiles must render `r` (document px) again.
    fn dirty_tiles(&mut self, r: Rect) {
        for t in self.tiles.values_mut() {
            let hit = r.intersect(&t.bounds);
            if !hit.is_empty() {
                t.dirty = union_rect(t.dirty, hit);
            }
        }
    }

    /// Starts a stroke; `alt` draws with the selected tool's opposite (see [`alt_tool`]).
    fn begin(&mut self, p: [f64; 3], now: f64, alt: bool) {
        // A stroke still open has already changed the field; record it so undo can replay it (#8055).
        self.end();
        self.redo.clear();
        let tool = if alt { alt_tool(self.opts.tool) } else { self.opts.tool };
        let mut s = self.template(tool);
        s.points.push(p.to_vec());
        let t0 = crate::gpu_canvas::now_ms();
        let d = self.field.stroke_begin(&s, p);
        self.mark(d, matches!(s.tool, LiquifyTool::Freeze | LiquifyTool::Thaw));
        self.dab_ms = crate::gpu_canvas::now_ms() - t0;
        self.cur = Some((s, p));
        self.last_dab = now;
    }

    /// Continues the stroke to `p`. The point is recorded live, with the milliseconds since the
    /// previous one, so the brush follows the pointer exactly and the stationary tools work by
    /// real elapsed time ([`LiquifyField::stroke_segment_live`]); OK replays the same.
    fn extend(&mut self, p: [f64; 3], now: f64) {
        let Some((mut s, last)) = self.cur.take() else { return };
        let ms = if (now - self.last_dab).is_finite() { (now - self.last_dab).max(0.0) } else { 0.0 };
        let t0 = crate::gpu_canvas::now_ms();
        let d = self.field.stroke_segment_live(&s, last, p, ms);
        s.points.push(vec![p[0], p[1], p[2], ms]);
        self.mark(d, matches!(s.tool, LiquifyTool::Freeze | LiquifyTool::Thaw));
        self.dab_ms = crate::gpu_canvas::now_ms() - t0;
        self.cur = Some((s, p));
        self.last_dab = now;
    }

    fn end(&mut self) {
        if let Some((s, _)) = self.cur.take() {
            self.strokes.push(s);
        }
    }

    /// Closes the lasso polygon into the freeze mask, recorded like any stroke (so undo, replay
    /// and OK all treat it the same as Freeze/Thaw brush work).
    fn close_lasso(&mut self, subtract: bool, mut pts: Vec<[f64; 2]>) {
        if pts.len() < 3 {
            return;
        }
        if let (Some(&first), Some(&last)) = (pts.first(), pts.last())
            && ((first[0] - last[0]).abs() > 0.5 || (first[1] - last[1]).abs() > 0.5)
        {
            pts.push(first);
        }
        self.redo.clear();
        let mut s = self.template(LiquifyTool::LassoMask);
        s.amount = Some(if subtract { 0.0 } else { 1.0 });
        s.points = pts.into_iter().map(|p| p.to_vec()).collect();
        let d = self.field.apply_stroke(&s);
        self.strokes.push(s);
        self.mark(d, true);
    }

    /// Applies a whole-field operation (Reconstruct…, mask buttons) as a stroke.
    fn global(&mut self, tool: LiquifyTool, amount: Option<f64>) {
        self.end();
        self.redo.clear();
        let mut s = LiquifyStroke::new(tool, 1.0);
        s.amount = amount;
        let d = self.field.apply_stroke(&s);
        self.strokes.push(s);
        self.mark(d, true);
    }

    fn rebuild(&mut self) {
        self.field = LiquifyField::from_strokes(self.canvas, self.cell, &self.strokes);
        self.dirty = Some([0, 0, self.proxy.w, self.proxy.h]);
        // Undo rebuilds the whole field. The zoomed viewport is a separate buffer; leaving it
        // clean kept the pre-undo pixels on screen until the next zoom (#4100).
        self.dirty_tiles(self.canvas);
        self.mask_dirty = true;
        self.render_dirty();
    }

    fn undo(&mut self) {
        self.end();
        if let Some(stroke) = self.strokes.pop() {
            if self.redo.len() == REDO_STACK_LIMIT {
                self.redo.remove(0);
            }
            self.redo.push(stroke);
            self.rebuild();
        }
    }

    fn redo(&mut self) {
        self.end();
        if let Some(stroke) = self.redo.pop() {
            let d = self.field.apply_stroke(&stroke);
            self.strokes.push(stroke);
            self.mark(d, true);
        }
    }

    fn restore_all(&mut self) {
        self.cur = None;
        self.lasso = None;
        self.strokes.clear();
        self.redo.clear();
        self.rebuild();
    }

    /// Re-renders the dirty proxy pixels into `out` (the texture upload happens in `show`).
    fn render_dirty(&mut self) {
        if let Some(r) = self.dirty {
            self.render_proxy(r);
        }
    }

    /// Renders proxy pixels `r` through the field, then through the selection.
    fn render_proxy(&mut self, r: [usize; 4]) {
        let field = self.identity.as_ref().filter(|_| !self.preview).unwrap_or(&self.field);
        if let Some(source) = &self.native_proxy {
            let bounds = Rect::new(0, 0, self.proxy.w as i32, self.proxy.h as i32);
            let dirty = Rect::new(r[0] as i32, r[1] as i32, r[2] as i32, r[3] as i32);
            render_components(source, bounds, field, self.proxy.scale, &self.target, bounds, dirty, &mut self.out);
        } else {
            self.proxy.render(field, r, &mut self.out);
        }
        let Some(sel) = &self.selection else { return };
        let w = self.proxy.w;
        for y in r[1]..r[3].min(self.proxy.h) {
            for x in r[0]..r[2].min(w) {
                let i = y * w + x;
                let old = match &sel.base {
                    Some((_, p)) => p.px.get(i),
                    None => self.proxy.px.get(i),
                };
                if let (Some(c), Some(old), Some(new)) = (sel.proxy.get(i), old, self.out.get_mut(i))
                    && *c < 1.0
                {
                    *new = mix(*new, *old, *c);
                }
            }
        }
    }

    /// Turns Preview on or off: the whole preview is redrawn with, or without, the warp.
    pub fn set_preview(&mut self, on: bool) {
        if on == self.preview {
            return;
        }
        self.identity = (!on).then(|| LiquifyField::new(self.canvas, self.cell));
        self.preview = on;
        self.dirty = Some([0, 0, self.proxy.w, self.proxy.h]);
        self.render_dirty();
        self.dirty_tiles(self.canvas);
    }

    /// Builds or updates the visible source-resolution viewport. At ordinary zoom the whole-layer
    /// proxy remains cheaper; above 100%, the layer's own pixels fill the preview, in tiles
    /// ([`DetailTile`]): changed pixels of tiles in view render at once (a stroke shows on its
    /// frame), and tiles a pan brings into view render nearest the middle first, then the ring
    /// around the view ahead of the next pan, as long as [`DETAIL_BUDGET_MS`] lasts (at least one
    /// a frame). Re-rendering and re-uploading the whole view on every pan frame made panning a
    /// zoomed-in Liquify lag (user report).
    fn update_view_preview(&mut self, ctx: &egui::Context, area: ERect) {
        if self.zoom <= 1.0 {
            self.view_bounds = None;
            self.tiles.clear();
            return;
        }
        let half_w = f64::from(area.width() / self.zoom) * 0.5;
        let half_h = f64::from(area.height() / self.zoom) * 0.5;
        let clamp_x = |x: f64| x.max(f64::from(self.canvas.x0)).min(f64::from(self.canvas.x1)) as i32;
        let clamp_y = |y: f64| y.max(f64::from(self.canvas.y0)).min(f64::from(self.canvas.y1)) as i32;
        let bounds = Rect::new(
            clamp_x((self.center[0] - half_w).floor()),
            clamp_y((self.center[1] - half_h).floor()),
            clamp_x((self.center[0] + half_w).ceil()),
            clamp_y((self.center[1] + half_h).ceil()),
        );
        let pixels = (bounds.width() as usize).checked_mul(bounds.height() as usize);
        if bounds.is_empty() || pixels.is_none_or(|n| n > MAX_VIEW_PREVIEW_PIXELS) {
            self.view_bounds = None;
            self.tiles.clear();
            return;
        }
        self.view_bounds = Some(bounds);
        // From the view's size, not the part of it over the image, so a pan to the image's edge
        // keeps the tiles.
        let side = detail_tile_side(2.0 * half_w.max(half_h));
        if side != self.tile_side {
            self.tiles.clear();
            self.tile_side = side;
        }
        let started = crate::gpu_canvas::now_ms();
        let [i0, j0, i1, j1] = self.tile_range(bounds);
        let all = self.tile_range(self.canvas);
        let ring = [(i0 - 1).max(all[0]), (j0 - 1).max(all[1]), (i1 + 1).min(all[2]), (j1 + 1).min(all[3])];
        // Tiles past the ring are forgotten: the memory stays about the view's.
        self.tiles.retain(|&(i, j), _| i >= ring[0] && i < ring[2] && j >= ring[1] && j < ring[3]);
        let (ci, cj) = (f64::from(i0 + i1 - 1) / 2.0, f64::from(j0 + j1 - 1) / 2.0);
        let mut order: Vec<(bool, (i32, i32))> =
            (ring[1]..ring[3]).flat_map(|j| (ring[0]..ring[2]).map(move |i| ((i0..i1).contains(&i) && (j0..j1).contains(&j), (i, j)))).collect();
        let far = |(i, j): (i32, i32)| (f64::from(i) - ci).hypot(f64::from(j) - cj);
        order.sort_by(|a, b| b.0.cmp(&a.0).then(far(a.1).total_cmp(&far(b.1))));
        let (mut made, mut waiting, mut rendered) = (0usize, false, false);
        for (visible, key) in order {
            if !self.tiles.contains_key(&key) {
                if made > 0 && crate::gpu_canvas::now_ms() - started > DETAIL_BUDGET_MS {
                    waiting |= visible;
                    continue;
                }
                let b = self.tile_rect(key);
                let len = (b.width() as usize).saturating_mul(b.height() as usize);
                let mut out = Vec::new();
                if b.is_empty() || out.try_reserve_exact(len).is_err() {
                    continue;
                }
                out.resize(len, [0; 4]);
                self.tiles.insert(key, DetailTile { bounds: b, out, tex: None, dirty: Some(b), failed: false });
                made += 1;
            }
            rendered |= self.render_tile(ctx, key);
        }
        if waiting {
            ctx.request_repaint();
        }
        if rendered {
            self.preview_ms = crate::gpu_canvas::now_ms() - started;
        }
    }

    /// The tiles (columns `[0]..[2]`, rows `[1]..[3]`) that cover `r`.
    fn tile_range(&self, r: Rect) -> [i32; 4] {
        if r.is_empty() {
            return [0; 4];
        }
        let s = self.tile_side.max(1);
        let (ox, oy) = (self.canvas.x0, self.canvas.y0);
        [(r.x0 - ox).div_euclid(s), (r.y0 - oy).div_euclid(s), (r.x1 - 1 - ox).div_euclid(s) + 1, (r.y1 - 1 - oy).div_euclid(s) + 1]
    }

    /// Tile `(i, j)`'s document pixels.
    fn tile_rect(&self, (i, j): (i32, i32)) -> Rect {
        let s = self.tile_side.max(1);
        let (x, y) = (self.canvas.x0.saturating_add(i.saturating_mul(s)), self.canvas.y0.saturating_add(j.saturating_mul(s)));
        Rect::new(x, y, x.saturating_add(s), y.saturating_add(s)).intersect(&self.canvas)
    }

    /// Renders tile `key`'s changed pixels (all of them while it has no texture yet) and uploads
    /// them; whether there were any.
    fn render_tile(&mut self, ctx: &egui::Context, key: (i32, i32)) -> bool {
        let Some(mut tile) = self.tiles.remove(&key) else { return false };
        let dirty = tile.dirty.take().map(|r| if tile.tex.is_none() { tile.bounds } else { r.intersect(&tile.bounds) }).filter(|r| !r.is_empty());
        if let Some(dirty) = dirty {
            let field = self.identity.as_ref().filter(|_| !self.preview).unwrap_or(&self.field);
            let ok = if self.native_proxy.is_some() {
                render_components(&self.source, self.canvas, field, 1.0, &self.target, tile.bounds, dirty, &mut tile.out)
            } else {
                ProxyImage::render_full_resolution(&self.source, field, tile.bounds, dirty, &mut tile.out, &mut self.view_source_scratch)
            };
            tile.failed = !ok;
            if ok {
                select_into(self.selection.as_ref(), &self.source, tile.bounds, dirty, &mut tile.out);
                upload_tile(ctx, &mut tile, key, dirty);
            }
        }
        self.tiles.insert(key, tile);
        dirty.is_some()
    }

    /// Where document rect `r` lies in the proxy texture.
    fn proxy_uv(&self, r: Rect) -> ERect {
        let p = &self.proxy;
        let (pw, ph) = (p.w as f64 * p.scale, p.h as f64 * p.scale);
        if !(pw > 0.0 && ph > 0.0) {
            return ERect::NOTHING;
        }
        let u = |x: i32| ((f64::from(x) - f64::from(p.bounds.x0)) / pw) as f32;
        let v = |y: i32| ((f64::from(y) - f64::from(p.bounds.y0)) / ph) as f32;
        ERect::from_min_max(pos2(u(r.x0), v(r.y0)), pos2(u(r.x1), v(r.y1)))
    }

    fn upload(&mut self, ctx: &egui::Context) {
        let (w, h) = (self.proxy.w, self.proxy.h);
        if self.tex.is_none() {
            self.dirty = Some([0, 0, w, h]);
            self.render_dirty();
        }
        match (&mut self.tex, self.dirty.take()) {
            (None, _) => {
                let img = egui::ColorImage::new([w, h], self.out.iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect());
                self.tex = Some(ctx.load_texture("liquify-proxy", img, egui::TextureOptions::LINEAR));
            }
            (Some(tex), Some(r)) => {
                let (x0, y0, x1, y1) = (r[0].min(w), r[1].min(h), r[2].min(w), r[3].min(h));
                if x1 > x0 && y1 > y0 {
                    let mut px = Vec::with_capacity((x1 - x0) * (y1 - y0));
                    for y in y0..y1 {
                        px.extend(self.out[y * w + x0..y * w + x1].iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])));
                    }
                    tex.set_partial([x0, y0], egui::ColorImage::new([x1 - x0, y1 - y0], px), egui::TextureOptions::LINEAR);
                }
            }
            _ => {}
        }
        if self.mask_dirty || self.mask_tex.is_none() {
            self.mask_dirty = false;
            let f = &self.field;
            let img = egui::ColorImage::new(
                [f.w, f.h],
                f.freeze.iter().map(|v| Color32::from_rgba_unmultiplied(230, 40, 40, (v.clamp(0.0, 1.0) * 140.0) as u8)).collect(),
            );
            match &mut self.mask_tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.mask_tex = Some(ctx.load_texture("liquify-mask", img, egui::TextureOptions::LINEAR)),
            }
        }
    }
}

/// Opens the dialog on the active layer.
pub fn open(app: &mut PhotocraftApp, ctx: &egui::Context) -> Result<(), String> {
    let (layer, mut surf, _) = crate::distort_ui::active_filter_target(app)?;
    let doc = &app.session.active().ok_or("no document")?.doc;
    let canvas = doc.bounds();
    // A smart object's pixels are its filters mixed through its filter mask; OK adds the Liquify
    // above the filters themselves, so that is what it edits.
    if let Some(photocraft_doc::LayerContent::Smart(sm)) = doc.layer(layer).map(|l| &l.content)
        && sm.filter_mask.is_some()
        && let Ok(Some(filtered)) = photocraft_engine::smart_cmds::render_below_filter(doc, sm, sm.smart_filters.len())
    {
        surf = filtered;
    }
    open_on(app, ctx, layer, surf, Vec::new(), auto_cell(canvas), None)
}

/// Re-opens Liquify smart filter `index` of smart object `layer` with its recorded strokes and
/// mesh size, previewing on the pixels below it; OK updates that filter
/// (`layer.smartFilter.setParams`).
pub fn open_smart_filter(app: &mut PhotocraftApp, ctx: &egui::Context, layer: LayerId, index: usize) -> Result<(), String> {
    use photocraft_engine::distort_cmds::{LIQUIFY, liquify_params};
    let st = app.session.active().ok_or("no document")?;
    let Some(photocraft_doc::LayerContent::Smart(sm)) = st.doc.layer(layer).map(|l| &l.content) else {
        return Err("the layer is not a smart object".into());
    };
    let filter = sm.smart_filters.get(index).ok_or("no such smart filter")?;
    if filter.command != LIQUIFY {
        return Err("the smart filter is not a Liquify filter".into());
    }
    let (strokes, cell) = liquify_params(LIQUIFY, &filter.params, st.doc.bounds()).map_err(|e| e.to_string())?;
    let surf = photocraft_engine::smart_cmds::render_below_filter(&st.doc, sm, index)
        .map_err(|e| e.to_string())?
        .ok_or("the smart object's contents are unavailable (missing linked file?)")?;
    open_on(app, ctx, layer, surf, strokes, cell, Some(index))
}

fn open_on(
    app: &mut PhotocraftApp,
    ctx: &egui::Context,
    layer: LayerId,
    surf: Surface,
    strokes: Vec<LiquifyStroke>,
    cell: f64,
    smart_filter: Option<usize>,
) -> Result<(), String> {
    let st = app.session.active().ok_or("no document")?;
    let canvas = st.doc.bounds();
    let name = st.doc.layer(layer).map(|l| l.name.clone()).unwrap_or_default();
    let proxy = ProxyImage::new(&surf, canvas, PROXY_SIDE);
    let target = if smart_filter.is_some() { json!("pixels") } else { crate::distort_ui::colour_set_target(app) };
    let colors = photocraft_engine::color_channels::explicit(&json!({"target":target}), surf.format().mode.color_channels()).map_err(|e| e.to_string())?;
    let native_proxy = colors.map(|_| crate::gallery_ui::reduce(&surf, canvas, proxy.scale as u32));
    let out = vec![[0u8; 4]; proxy.w * proxy.h];
    // A smart object's filter mask shows every filter through it, a new Liquify too, whatever is
    // selected (`smart_cmds::add_smart_filter`), over the placed pixels without any filter.
    // Otherwise a new Liquify goes through the selection; a smart filter being edited has none.
    let selection = match st.doc.layer(layer).map(|l| &l.content) {
        Some(photocraft_doc::LayerContent::Smart(sm)) if sm.filter_mask.is_some() => sm.filter_mask.clone().map(|mask| {
            let placed = photocraft_engine::smart_cmds::render_below_filter(&st.doc, sm, 0).ok().flatten();
            PreviewSelection::new(mask, &proxy, placed)
        }),
        _ => st
            .doc
            .selection
            .clone()
            .filter(|_| smart_filter.is_none())
            .map(|sel| PreviewSelection::new(photocraft_doc::LayerMask { surface: sel, ..photocraft_doc::LayerMask::reveal_all() }, &proxy, None)),
    };
    let center = [f64::from(canvas.x0 + canvas.x1) / 2.0, f64::from(canvas.y0 + canvas.y1) / 2.0];
    let mut d = LiquifyDialog {
        document: st.doc.id,
        layer,
        layer_name: name,
        canvas,
        cell,
        field: LiquifyField::from_strokes(canvas, cell, &strokes),
        strokes,
        redo: Vec::new(),
        cur: None,
        lasso: None,
        proxy,
        source: surf,
        target,
        native_proxy,
        out,
        tex: None,
        dirty: None,
        view_bounds: None,
        tile_side: 0,
        tiles: std::collections::HashMap::new(),
        view_source_scratch: Vec::new(),
        backdrop: None,
        mask_tex: None,
        mask_dirty: true,
        opts: LiquifyOpts::default(),
        zoom: 0.0,
        center,
        hover: None,
        brush_resize: None,
        size_key: None,
        last_dab: 0.0,
        dab_ms: 0.0,
        preview_ms: 0.0,
        smart_filter,
        preview: true,
        identity: None,
        selection,
    };
    // A sensible starting brush (about a tenth of the image), then the settings last used, so
    // Liquify opens as it was left (#418). Saved values are clamped; a bad one is skipped.
    d.opts.size = ((canvas.width().max(canvas.height()) as f32) / 10.0).round().clamp(10.0, 1500.0);
    if let Some(saved) = app.session.prefs().dialogs.get(REMEMBERED) {
        // Older versions had a Twirl Counterclockwise tool; its saved choice is Twirl Clockwise now.
        let mut saved = saved.clone();
        if saved.get("tool").and_then(Value::as_str) == Some("twirlCcw") {
            saved["tool"] = json!("twirlCw");
        }
        let _ = d.opts.apply(&saved);
    }
    // Layer ids belong to one document: a remembered backdrop Use starts at All Layers.
    d.opts.backdrop_layer = None;
    d.upload(ctx);
    app.distort.liquify = Some(d);
    Ok(())
}

/// Keeps the brush settings for the next time Liquify opens, also after a restart.
fn remember(app: &mut PhotocraftApp, opts: &LiquifyOpts) {
    let v = opts.to_json();
    app.session.prefs.edit(|p| p.dialogs.insert(REMEMBERED.into(), v));
}

/// Cancel (button, Esc or the control channel): the document is untouched; the brush settings
/// are kept.
pub fn cancel(app: &mut PhotocraftApp) {
    if let Some(d) = app.distort.liquify.take() {
        remember(app, &d.opts);
    }
}

/// OK: runs `filter.liquify` with the recorded strokes (one history step). When the dialog edits
/// a smart filter, OK updates that filter instead (also when Restore All left no strokes). The
/// dialog closes either way. `app.run` shows a failed command's error in the status bar, and
/// `commit` returns it.
pub fn commit(app: &mut PhotocraftApp) -> Result<(), String> {
    let Some(mut d) = app.distort.liquify.take() else { return Ok(()) };
    remember(app, &d.opts);
    d.end();
    if let Some(index) = d.smart_filter {
        let params = json!({"strokes": d.strokes, "meshSize": d.cell});
        return app.run("layer.smartFilter.setParams", json!({"layer": d.layer.0, "index": index, "params": params})).map(|_| ());
    }
    if d.strokes.is_empty() {
        return Ok(());
    }
    let p = crate::distort_ui::with_filter_target(json!({"strokes": d.strokes, "meshSize": d.cell, "layer": d.layer.0}), &d.target);
    app.run("filter.liquify", p).map(|_| ())
}

/// Control channel: `filter.liquify {"ui": {...}}` while the dialog is open.
pub fn control(app: &mut PhotocraftApp, ui: &Value) -> Result<Value, String> {
    if ui.get("commit").and_then(Value::as_bool) == Some(true) {
        commit(app)?;
        return Ok(json!({"committed": true}));
    }
    if ui.get("cancel").and_then(Value::as_bool) == Some(true) {
        cancel(app);
        return Ok(json!({"cancelled": true}));
    }
    // A `backdropUse` that names no layer of the document is All Layers, as the Use list shows it.
    let missing = |id: u64| app.session.active().is_none_or(|st| st.doc.layer(LayerId(id)).is_none());
    let unknown_use = ui.get("backdropUse").and_then(Value::as_u64).is_some_and(missing);
    let d = app.distort.liquify.as_mut().ok_or(tl!("Liquify is not open"))?;
    // `apply` takes every setting it can before a bad one fails it, so normalize first.
    let applied = d.opts.apply(ui);
    if unknown_use {
        d.opts.backdrop_layer = None;
    }
    applied?;
    let num = |k: &str| ui.get(k).and_then(Value::as_f64).map(|v| v as f32);
    let flag = |k: &str| ui.get(k).and_then(Value::as_bool);
    if let Some(on) = flag("preview") {
        d.set_preview(on);
    }
    if flag("undo") == Some(true) {
        d.undo();
    }
    if flag("redo") == Some(true) {
        d.redo();
    }
    if flag("restoreAll") == Some(true) {
        d.restore_all();
    }
    if let Some(a) = num("reconstruct") {
        d.global(LiquifyTool::ReconstructAll, Some(f64::from(a)));
    }
    for (k, t) in [("maskAll", LiquifyTool::FreezeAll), ("maskNone", LiquifyTool::ThawAll), ("invertMask", LiquifyTool::InvertFreeze)] {
        if flag(k) == Some(true) {
            d.global(t, None);
        }
    }
    Ok(d.describe())
}

/// The Alt (Option) variant of a Liquify brush: Twirl Clockwise twirls counterclockwise (the
/// reference application has no separate counterclockwise tool) and Pucker and Bloat swap.
/// Other tools are unchanged.
fn alt_tool(t: LiquifyTool) -> LiquifyTool {
    match t {
        LiquifyTool::TwirlCw => LiquifyTool::TwirlCcw,
        LiquifyTool::TwirlCcw => LiquifyTool::TwirlCw,
        LiquifyTool::Pucker => LiquifyTool::Bloat,
        LiquifyTool::Bloat => LiquifyTool::Pucker,
        t => t,
    }
}

/// Where the brush outline is drawn: under the pointer, except during an Alt-drag of the brush
/// size (`resize`), when it stays at the drag's anchor and only grows or shrinks, as the brush
/// tools' Alt-drag does outside Liquify (#7884).
fn brush_circle_at(resize: Option<(Pos2, f32, f32)>, hover: Option<Pos2>) -> Option<Pos2> {
    resize.map(|(anchor, ..)| anchor).or(hover)
}

/// Alt+right-drag, and Control+Alt-drag, change the Liquify brush instead of painting (#4702).
fn brush_resize_gesture(mods: egui::Modifiers, secondary: bool) -> bool {
    if secondary { crate::brush_resize::is_right_gesture(mods) } else { crate::brush_resize::is_gesture(mods) }
}

/// The brush tools' resize drag (`brush_resize::resized`), on Liquify's brush: horizontal motion
/// sets the diameter (the circle's edge follows the pointer), vertical motion the density,
/// Liquify's edge falloff, at the rate the brushes' hardness takes and the same way round (down is
/// denser, as down is harder). Density had its own, nearly twice as quick rate, so the same
/// drag felt different in Liquify (user report).
fn resized_brush(start_size: f32, start_density: f32, dx: f32, dy: f32, zoom: f32) -> (f32, f32) {
    let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
    let start = (start_size, start_density / 100.0);
    let (size, density) = crate::brush_resize::resized_up_to(start, f64::from(dx / zoom), f64::from(dy / zoom), zoom, MAX_SIZE);
    (size, (density * 100.0).round())
}

/// Pointer in document coordinates (from the preview or the control channel). Alt at
/// pointer-down subtracts from the freeze mask (lasso), reverses a twirl and swaps Pucker/Bloat;
/// Shift adds to the mask, same as no modifier.
pub fn pointer(app: &mut PhotocraftApp, ev: ToolEvent, mods: egui::Modifiers) {
    pointer_at(app, ev, mods, crate::gpu_canvas::now_ms());
}

/// One frame's queued pointer events, at frame time `now` (ms). The frame's moves share the time
/// since the last point evenly, as they would arriving one per frame: the events are handled one
/// after another, so reading the clock for each gave the first move nearly the whole frame and
/// the rest only processing time, which changed the stationary tools' strength and where it
/// landed. After a stall the frame counts for at most [`MAX_LIVE_MS`] in all, as one point would.
fn dispatch_frame(app: &mut PhotocraftApp, events: Vec<ToolEvent>, mods: egui::Modifiers, now: f64) {
    let moves = events.iter().filter(|e| matches!(e, ToolEvent::Move { .. })).count();
    let mut start = now;
    if let Some(d) = app.distort.liquify.as_mut().filter(|d| d.cur.is_some()) {
        if now - d.last_dab > MAX_LIVE_MS {
            d.last_dab = now - MAX_LIVE_MS;
        }
        start = d.last_dab;
    }
    let mut k = 0usize;
    for ev in events {
        let t = if matches!(ev, ToolEvent::Move { .. }) && start.is_finite() && start < now {
            k += 1;
            start + (now - start) * k as f64 / moves as f64
        } else {
            now
        };
        pointer_at(app, ev, mods, t);
    }
}

/// [`pointer`] at time `now` (ms).
fn pointer_at(app: &mut PhotocraftApp, ev: ToolEvent, mods: egui::Modifiers, now: f64) {
    let Some(d) = app.distort.liquify.as_mut() else { return };
    match ev {
        ToolEvent::Down { x, y, pressure } => {
            if d.opts.tool == LiquifyTool::LassoMask {
                d.lasso = Some((mods.alt, vec![[x, y]]));
            } else {
                d.begin([x, y, f64::from(pressure)], now, mods.alt);
            }
        }
        ToolEvent::Move { x, y, pressure } => {
            d.hover = Some([x, y]);
            if let Some((_, pts)) = &mut d.lasso {
                if pts.last().is_none_or(|&l| l[0] != x || l[1] != y) {
                    pts.push([x, y]);
                }
            } else if d.cur.is_some() {
                d.extend([x, y, f64::from(pressure)], now);
            }
        }
        ToolEvent::Up { x, y } => {
            if let Some((subtract, pts)) = d.lasso.take() {
                d.close_lasso(subtract, pts);
                return;
            }
            if let Some((_, last)) = d.cur
                && (last[0] != x || last[1] != y)
            {
                d.extend([x, y, last[2]], now);
            }
            d.end();
        }
    }
}

/// Ctrl+Z / Ctrl+Shift+Z inside Liquify, including while a slider's text field is focused.
pub fn history_keys(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some(d) = app.distort.liquify.as_mut() else { return };
    let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    if ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::Z)) {
        d.redo();
    } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
        d.undo();
    }
}

/// The brush size keys as Edit › Keyboard Shortcuts binds them (`tools.decreaseBrushSize` and
/// `tools.increaseBrushSize`: `[` and `]` unless changed there, with their alternates), each with
/// whether it grows the brush. Liquify sizes its brush with the brush tools' keys (user report: a
/// rebound key did nothing here).
fn size_keys(app: &PhotocraftApp) -> Vec<(bool, egui::KeyboardShortcut)> {
    let prefs = app.session.prefs();
    let mut keys = Vec::new();
    for (id, up) in [("tools.decreaseBrushSize", false), ("tools.increaseBrushSize", true)] {
        let main = prefs.shortcut(id, photocraft_engine::commands::find(id).and_then(|c| c.shortcut));
        let all = main.map(str::to_string).into_iter().chain(prefs.alternates(id, main));
        keys.extend(all.filter_map(|k| crate::shortcuts::parse(&k)).map(|sc| (up, sc)));
    }
    keys
}

/// The next Liquify brush size from `size`: the brush tools' `[` / `]` steps
/// (`brush_key_cmds::size_step`), then on in 100 px steps to Liquify's larger maximum.
fn size_step(size: f32, up: bool) -> f32 {
    use photocraft_engine::brush_key_cmds::{MAX_SIZE as TABLE_MAX, size_step};
    if size >= TABLE_MAX && (up || size > TABLE_MAX) {
        let hundreds = size / 100.0;
        let next = if up { (hundreds.floor() + 1.0) * 100.0 } else { (hundreds.ceil() - 1.0) * 100.0 };
        return next.clamp(TABLE_MAX, MAX_SIZE);
    }
    size_step(size, up).min(MAX_SIZE)
}

/// The brush size keys ([`size_keys`]): a press steps the size, and holding the key steps it on
/// the brush keys' own clock (Size Key Repeat, `brush_key_repeat`), the system's repeats dropped,
/// as with the brush tools. They come before the tool letters, so a size key rebound to a letter
/// (S, W…) sizes the brush rather than picking that tool.
fn brush_size_keys(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let bound = size_keys(app);
    let repeat = app.ui.tool_options.brush_key_repeat.clone();
    let Some(d) = app.distort.liquify.as_mut() else { return };
    let presses: Vec<(bool, egui::Key, bool)> = ctx.input_mut(|i| {
        let mut hits = Vec::new();
        i.events.retain(|e| match e {
            egui::Event::Key { key, pressed: true, modifiers, repeat, .. } => {
                match bound.iter().find(|(_, sc)| crate::shortcuts::key_matches(sc, *key, *modifiers)) {
                    Some((up, _)) => {
                        hits.push((*up, *key, *repeat));
                        false
                    }
                    None => true,
                }
            }
            _ => true,
        });
        hits
    });
    let now = ctx.input(|i| i.time);
    for (up, key, system_repeat) in presses {
        if system_repeat && d.size_key.is_some_and(|h| h.key == key) {
            continue;
        }
        d.opts.size = size_step(d.opts.size, up);
        d.size_key = Some(SizeKey { key, up, pressed: now, last: now });
    }
    let Some(held) = d.size_key else { return };
    if !ctx.input(|i| i.key_down(held.key)) {
        d.size_key = None;
        return;
    }
    let mut due = repeat.due(held.pressed, held.last);
    if now + 1e-6 >= due {
        d.opts.size = size_step(d.opts.size, held.up);
        d.size_key = Some(SizeKey { last: now, ..held });
        due = repeat.due(held.pressed, now);
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64((due - now).clamp(0.0, 5.0)));
}

/// Liquify's tool letters, as the tool strip's tips name them.
const TOOL_KEYS: [(egui::Key, LiquifyTool); 10] = [
    (egui::Key::W, LiquifyTool::ForwardWarp),
    (egui::Key::R, LiquifyTool::Reconstruct),
    (egui::Key::E, LiquifyTool::Smooth),
    (egui::Key::C, LiquifyTool::TwirlCw),
    (egui::Key::S, LiquifyTool::Pucker),
    (egui::Key::B, LiquifyTool::Bloat),
    (egui::Key::O, LiquifyTool::PushLeft),
    (egui::Key::F, LiquifyTool::Freeze),
    (egui::Key::D, LiquifyTool::Thaw),
    (egui::Key::L, LiquifyTool::LassoMask),
];

pub fn keys(app: &mut PhotocraftApp, ctx: &egui::Context) {
    history_keys(app, ctx);
    brush_size_keys(app, ctx);
    // ⌘+ / ⌘− / ⌘0 / ⌘1 (or their overrides) zoom the preview, not the canvas behind it (#7210).
    let nav = if app.distort.liquify.is_some() { crate::shortcuts::nav_shortcut(app, ctx) } else { None };
    let Some(d) = app.distort.liquify.as_mut() else { return };
    if let Some(id) = nav {
        d.zoom = match id {
            "view.zoomIn" => crate::zoom_levels::step_in_range(d.zoom, 1, ZOOM_MIN, ZOOM_MAX),
            "view.zoomOut" => crate::zoom_levels::step_in_range(d.zoom, -1, ZOOM_MIN, ZOOM_MAX),
            // Fit on Screen: the preview fits and centres the image on its next frame.
            "view.fitOnScreen" => 0.0,
            _ => 1.0,
        };
    }
    // P toggles Preview, as in Photoshop (#7905).
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::P)) {
        let on = !d.preview;
        d.set_preview(on);
    }
    // Ctrl+H (Hide Extras) toggles the red freeze-mask overlay; the mask itself stays active.
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)) {
        d.opts.show_mask = !d.opts.show_mask;
    }
    // Ctrl+I inverts the freeze mask (the Invert All button); Ctrl+D clears it (None).
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::I)) {
        d.global(LiquifyTool::InvertFreeze, None);
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D)) {
        d.global(LiquifyTool::ThawAll, None);
    }
    for (k, t) in TOOL_KEYS {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k)) {
            d.opts.tool = t;
        }
    }
}

fn tool_icon(t: LiquifyTool) -> &'static str {
    match t {
        LiquifyTool::ForwardWarp => "pointer",
        LiquifyTool::Reconstruct => "brush-cleaning",
        LiquifyTool::Smooth => "droplet",
        LiquifyTool::TwirlCw => "rotate-cw",
        LiquifyTool::Pucker => "scan",
        LiquifyTool::Bloat => "maximize-2",
        LiquifyTool::PushLeft => "chevrons-left",
        LiquifyTool::Freeze => "lock",
        LiquifyTool::Thaw => "lock-open",
        LiquifyTool::LassoMask => "lasso",
        _ => "circle",
    }
}

/// Tool `t`'s letter, unless a brush size key took it (`taken`, [`brush_size_keys`]).
fn shortcut(t: LiquifyTool, taken: &[egui::Key]) -> Option<egui::Key> {
    TOOL_KEYS.iter().find(|(_, tool)| *tool == t).map(|(k, _)| *k).filter(|k| !taken.contains(k))
}

/// The backdrop for Show Backdrop › Use `of`: the document as it is (All Layers, the liquified
/// layer's own pixels included, as in Photoshop) or that one layer alone. A layer that is gone
/// shows All Layers.
fn load_backdrop(app: &PhotocraftApp, ctx: &egui::Context, of: Option<u64>, canvas: Rect) -> Option<TextureHandle> {
    let st = app.session.active()?;
    let buf = photocraft_compose::render(&backdrop_doc(&st.doc, of), canvas);
    let mut s = photocraft_raster::Surface::new(photocraft_color::PixelFormat::RGBA8);
    let flat: Vec<f32> = buf.px.iter().flat_map(|p| *p).collect();
    s.write_region(canvas, &flat);
    Some(ctx.load_texture("liquify-backdrop", crate::distort_ui::surface_image(&s, canvas, PROXY_SIDE), egui::TextureOptions::LINEAR))
}

/// The document [`load_backdrop`] renders for Use `of`.
fn backdrop_doc(doc: &Document, of: Option<u64>) -> std::borrow::Cow<'_, Document> {
    match of.map(LayerId).filter(|id| doc.layer(*id).is_some()) {
        Some(id) => {
            let mut d = doc.clone();
            crate::transform_tool::solo_layer(&mut d.layers, id);
            // A hidden layer, or one in a hidden group, shows too: Use lists every layer.
            reveal(&mut d.layers, id);
            std::borrow::Cow::Owned(d)
        }
        None => std::borrow::Cow::Borrowed(doc),
    }
}

/// Makes layer `id` and the groups holding it visible; whether it was found.
fn reveal(layers: &mut [photocraft_doc::Layer], id: LayerId) -> bool {
    layers.iter_mut().any(|l| {
        let found = l.id == id
            || match &mut l.content {
                photocraft_doc::LayerContent::Group(g) => reveal(&mut g.children, id),
                _ => false,
            };
        if found {
            l.visible = true;
        }
        found
    })
}

/// How the preview layers the image and the backdrop texture `T`: the image's tint, and the
/// backdrop drawn behind it or in front of it, with its tint.
#[derive(Debug, PartialEq)]
struct Layering<T> {
    image: Color32,
    behind: Option<(T, Color32)>,
    front: Option<(T, Color32)>,
}

/// The [`Layering`] for the backdrop `backdrop` (when shown) in `mode` at `opacity` (0..1):
/// Photoshop's modes, measured on its Liquify (#7609).
fn backdrop_layering<T: Copy>(backdrop: Option<T>, mode: BackdropMode, opacity: f32) -> Layering<T> {
    let alpha = |a: f32| Color32::from_white_alpha((a.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (image, behind, front) = match (backdrop, mode) {
        (None, _) => (Color32::WHITE, None, None),
        (Some(b), BackdropMode::InFront) => (Color32::WHITE, None, Some((b, alpha(opacity)))),
        (Some(b), BackdropMode::Behind) => (alpha(opacity), Some((b, Color32::WHITE)), None),
        (Some(b), BackdropMode::Blend) => (alpha(1.0 - opacity), None, Some((b, alpha(opacity)))),
    };
    Layering { image, behind, front }
}

/// Draws the dialog (a full-window layer over the app).
fn draw_tool_strip(ui: &mut egui::Ui, painter: &egui::Painter, t: &Tokens, d: &mut LiquifyDialog, body: ERect, taken: &[egui::Key]) -> ERect {
    // Left tool strip.
    let left = ERect::from_min_size(body.min, vec2(LEFT_W, body.height()));
    painter.rect_filled(left, 0.0, t.dock);
    painter.line_segment([left.right_top(), left.right_bottom()], Stroke::new(1.0, t.separator));
    let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(left.shrink2(vec2(6.0, 8.0))));
    strip.spacing_mut().item_spacing.y = 4.0;
    for tool in LiquifyTool::ALL {
        let tip = match tool {
            // The lasso works on the same freeze mask as Freeze/Thaw.
            LiquifyTool::LassoMask => tl!("Freeze Lasso: drag to freeze an area, Alt-drag to thaw it (L)").to_string(),
            _ => match shortcut(tool, taken) {
                Some(k) => format!("{} ({})", tl!(tool.label()), k.name()),
                None => tl!(tool.label()).to_string(),
            },
        };
        if crate::icons::button(&mut strip, tool_icon(tool), 34.0, d.opts.tool == tool, &tip).clicked() {
            d.opts.tool = tool;
        }
        if matches!(tool, LiquifyTool::Smooth | LiquifyTool::PushLeft | LiquifyTool::Thaw) {
            strip.add_space(6.0);
        }
    }
    left
}

/// The preview's wheel and trackpad input: zoom about the pointer, or pan.
fn apply_preview_wheel(
    ctx: &egui::Context,
    d: &mut LiquifyDialog,
    area: ERect,
    resp: &egui::Response,
    wheel_id: egui::Id,
    pinch_zooms: bool,
    animated_zoom: bool,
) {
    let wheel = crate::wheel_nav::read(ctx, true, pinch_zooms, animated_zoom, wheel_id, resp.hovered());
    if let Some(hp) = resp.hover_pos() {
        let zoom = match wheel {
            Some(crate::wheel_nav::Wheel::Zoom(f)) => {
                let z = d.zoom * f;
                // At a limit, drop the rest of an eased notch, or it would swallow the first notch back.
                if z != z.clamp(ZOOM_MIN, ZOOM_MAX) {
                    crate::wheel_nav::settle(ctx, wheel_id);
                }
                Some(z.clamp(ZOOM_MIN, ZOOM_MAX))
            }
            Some(crate::wheel_nav::Wheel::SnapZoom(n)) => {
                Some((0..n.unsigned_abs()).fold(d.zoom, |z, _| crate::zoom_levels::step_in_range(z, n.signum(), ZOOM_MIN, ZOOM_MAX)))
            }
            Some(crate::wheel_nav::Wheel::Pan(v)) => {
                d.center = [d.center[0] - f64::from(v.x / d.zoom), d.center[1] - f64::from(v.y / d.zoom)];
                None
            }
            None => None,
        };
        if let Some(z) = zoom {
            let before = to_doc(d, area, hp);
            d.zoom = z;
            let after = to_doc(d, area, hp);
            d.center = [d.center[0] + before[0] - after[0], d.center[1] + before[1] - after[1]];
        }
    }
}

pub fn show(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    // The backdrop is built when it's first shown and again when its Use changes.
    let wanted = app.distort.liquify.as_ref().filter(|d| d.opts.show_backdrop && d.backdrop.as_ref().is_none_or(|(of, _)| *of != d.opts.backdrop_layer));
    if let Some((of, canvas)) = wanted.map(|d| (d.opts.backdrop_layer, d.canvas)) {
        let tex = load_backdrop(app, ctx, of, canvas);
        if let Some(d) = app.distort.liquify.as_mut() {
            d.backdrop = tex.map(|t| (of, t));
        }
    }
    // Show Backdrop › Use: All Layers or one layer, bottom to top as Photoshop lists them.
    let backdrop_layers: Vec<(Option<u64>, String)> = std::iter::once((None, tl!("All Layers").to_string()))
        .chain(app.session.active().into_iter().flat_map(|st| st.doc.walk().into_iter().map(|(_, _, l)| (Some(l.id.0), l.name.clone())).collect::<Vec<_>>()))
        .collect();
    let mut action: Option<&str> = None;
    let mut events: Vec<ToolEvent> = Vec::new();
    let mut mods = egui::Modifiers::NONE;
    let pinch_zooms = app.session.prefs().enhanced_controls.zoom_with_trackpad_pinch;
    let animated_zoom = app.session.prefs().general.animated_zoom;
    // The brush resize drag's tip preview takes the brush tools' colour (Preferences ▸ Cursors).
    let resize_tint = crate::brush_resize::preview_tint(app);
    // The pen, as the canvas reads it for the brush tools (once a frame, whichever runs first).
    app.stylus.use_pressure = app.session.prefs().tools.use_tablet_pressure;
    let curve = app.session.prefs().tools.pressure_curve.clone();
    app.stylus.set_pressure_curve(&curve);
    app.stylus.update_for_frame(ctx.cumulative_frame_nr(), &ctx.input(|i| i.events.clone()));
    // Tool letters the brush size keys took (a plain letter bound to one).
    let taken: Vec<egui::Key> = size_keys(app).iter().filter(|(_, sc)| sc.modifiers.is_none()).map(|(_, sc)| sc.logical_key).collect();
    egui::Area::new(egui::Id::unique("liquify-dialog")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        let Some(d) = app.distort.liquify.as_mut() else { return };
        d.upload(ctx);
        let (full, _) = ui.allocate_exact_size(screen.size(), Sense::hover());
        let painter = ui.painter().clone();
        painter.rect_filled(full, 0.0, t.chrome);
        // Title strip.
        let title = ERect::from_min_size(full.min, vec2(full.width(), 30.0));
        painter.rect_filled(title, 0.0, t.dock);
        painter.line_segment([title.left_bottom(), title.right_bottom()], Stroke::new(1.0, t.separator));
        let pct = if d.zoom > 0.0 { d.zoom * 100.0 } else { 100.0 };
        painter.text(
            title.center(),
            Align2::CENTER_CENTER,
            format!("{} ({}, {:.0}%)", tl!("Liquify…").trim_end_matches('…'), d.layer_name, pct),
            FontId::proportional(13.0),
            t.text,
        );
        let body = ERect::from_min_max(pos2(full.left(), title.bottom()), full.max);
        let left = draw_tool_strip(ui, &painter, &t, d, body, &taken);
        // Right properties panel.
        let right = ERect::from_min_size(pos2(body.right() - RIGHT_W, body.top()), vec2(RIGHT_W, body.height()));
        painter.rect_filled(right, 0.0, t.dock);
        painter.line_segment([right.left_top(), right.left_bottom()], Stroke::new(1.0, t.separator));
        // The properties scroll above the Preview row and the buttons.
        let props_rect = ERect::from_min_max(right.min + vec2(14.0, 12.0), pos2(right.right() - 14.0, (right.bottom() - 84.0).max(right.top() + 12.0)));
        let mut props = ui.new_child(egui::UiBuilder::new().max_rect(props_rect));
        egui::ScrollArea::vertical().id_salt("liquify-props").show(&mut props, |ui| draw_properties(ui, d, &t, &backdrop_layers));
        // Preview, centred above OK and Cancel as in Photoshop (#7905).
        let label_w = ui.fonts_mut(|f| f.layout_no_wrap(tl!("Preview").to_owned(), egui::TextStyle::Body.resolve(ui.style()), t.text).size().x);
        let row_w = (label_w + 30.0).min(RIGHT_W - 28.0);
        let preview_row = ERect::from_center_size(pos2(right.center().x, right.bottom() - 64.0), vec2(row_w, 24.0));
        let mut pr = ui.new_child(egui::UiBuilder::new().max_rect(preview_row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let mut preview = d.preview;
        if widgets::checkbox(&mut pr, &mut preview, tl!("Preview")).changed() {
            d.set_preview(preview);
        }
        // Footer buttons.
        let foot = ERect::from_min_size(pos2(right.left() + 14.0, right.bottom() - 48.0), vec2(RIGHT_W - 28.0, 32.0));
        let mut fb = ui.new_child(egui::UiBuilder::new().max_rect(foot).layout(egui::Layout::right_to_left(egui::Align::Center)));
        if let Some(role) = widgets::dialog_buttons(
            &mut fb,
            &[
                widgets::DialogButton::new(widgets::ButtonRole::Default, tl!("OK"), 84.0),
                widgets::DialogButton::new(widgets::ButtonRole::Cancel, tl!("Cancel"), 84.0),
            ],
        ) {
            action = Some(if role == widgets::ButtonRole::Default { "ok" } else { "cancel" });
        }
        // Preview.
        let area = ERect::from_min_max(pos2(left.right(), body.top()), pos2(right.left(), body.bottom()));
        painter.rect_filled(area, 0.0, t.canvas);
        let (cw, ch) = (d.canvas.width() as f32, d.canvas.height() as f32);
        if d.zoom <= 0.0 {
            d.zoom = ((area.width() - 40.0) / cw).min((area.height() - 40.0) / ch).clamp(ZOOM_MIN, 4.0);
            d.center = [f64::from(d.canvas.x0) + f64::from(cw) / 2.0, f64::from(d.canvas.y0) + f64::from(ch) / 2.0];
        }
        let resp = ui.interact(area, egui::Id::unique("liquify-preview"), Sense::click_and_drag());
        // The wheel zooms about the pointer, ×1.1 a notch, and so does a trackpad pinch (unless
        // Preferences › Enhanced Controls › Zoom with Trackpad Pinch is off); a sideways scroll
        // pans (#7210). Read every frame, as `wheel_nav` asks, so its modifier state follows.
        let wheel_id = egui::Id::unique("liquify-preview-wheel");
        apply_preview_wheel(ctx, d, area, &resp, wheel_id, pinch_zooms, animated_zoom);
        d.update_view_preview(ctx, area);
        let img = ERect::from_min_max(
            to_screen(d, area, [f64::from(d.canvas.x0), f64::from(d.canvas.y0)]),
            to_screen(d, area, [f64::from(d.canvas.x1), f64::from(d.canvas.y1)]),
        );
        let clip = painter.with_clip_rect(area);
        // One textured rectangle: square by square, a zoomed-in preview was thousands of shapes
        // to tessellate every frame.
        widgets::checker_rounded(&clip, img.intersect(area), 8.0, 0.0);
        draw_preview_image(d, &clip, area, img);
        // The lasso polygon being drawn (danger colour freezes, accent thaws; the mask overlay paints the
        // applied area red like the Freeze brush).
        if let Some((subtract, pts)) = &d.lasso
            && pts.len() > 1
        {
            let color = if *subtract { t.accent } else { t.danger };
            let line: Vec<Pos2> = pts.iter().map(|p| to_screen(d, area, *p)).collect();
            clip.add(egui::Shape::line(line, Stroke::new(1.0, color)));
        }
        // Brush outline (the lasso has none): the OS cursor, as the brush tools' outline is
        // (`tool_cursor`), so it moves with the pointer at the mouse's own rate. Painted, it
        // trailed the pointer at the dialog's frame rate (user report). While Alt-dragging its
        // size it stays where the drag started and only its size changes (#7884), drawn as the
        // brush tools' resize draws it (`brush_resize::feedback`).
        // Space (or the middle button) is the Hand, as over the canvas: its open hand, a fist
        // while it drags, and no brush.
        let pan = ui.input(|i| i.key_down(egui::Key::Space) || i.pointer.middle_down()) && d.brush_resize.is_none() && d.cur.is_none() && d.lasso.is_none();
        if let Some(hp) = brush_circle_at(d.brush_resize, resp.hover_pos()) {
            if pan {
                ui.ctx().set_cursor_icon(crate::tool_cursor::hand(ui.ctx(), resp.dragged()));
            } else if d.opts.tool != LiquifyTool::LassoMask {
                let r = d.opts.size * 0.5 * d.zoom;
                if let Some((anchor, ..)) = d.brush_resize {
                    crate::brush_resize::liquify_tip_preview(&clip, anchor, r, d.opts.density / 100.0, resize_tint);
                    crate::brush_resize::feedback(
                        &clip,
                        anchor,
                        r,
                        "liquify-brush-resize-readout",
                        [tl!("Diameter:"), tl!("Density:")],
                        [format!("{} px", d.opts.size.round() as i64), format!("{}%", d.opts.density.round() as i64)],
                    );
                } else {
                    let icon = if r < 3.0 { crate::tool_cursor::crosshair(&clip, hp, 4.0, 0.0) } else { crate::tool_cursor::circle(&clip, hp, r, false) };
                    ui.ctx().set_cursor_icon(icon);
                }
            }
            d.hover = Some(to_doc(d, area, hp));
        }
        clip.rect_stroke(img, 0.0, Stroke::new(1.0, t.separator), egui::StrokeKind::Outside);
        // Mouse → strokes (Space or middle button pans). Alt+right-drag resizes the brush (#4702).
        let (secondary, mods_now) = ui.input(|i| (i.pointer.button_down(egui::PointerButton::Secondary), i.modifiers));
        // From the press, not once the drag is recognised a few points later: that first frame
        // would otherwise start a stroke.
        let resize = d.brush_resize.is_some() || (resp.is_pointer_button_down_on() && brush_resize_gesture(mods_now, secondary));
        if resize {
            // Anchored where the button went down, not where the drag was recognised a few
            // points later, so the outline doesn't jump when the gesture starts.
            if d.brush_resize.is_none()
                && let Some(p) = ui.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos())
            {
                d.brush_resize = Some((p, d.opts.size, d.opts.density));
            }
            if let (Some((anchor, size0, dens0)), Some(p)) = (d.brush_resize, resp.interact_pointer_pos()) {
                let delta = p - anchor;
                let (size, density) = resized_brush(size0, dens0, delta.x, delta.y, d.zoom);
                d.opts.size = size;
                d.opts.density = density;
            }
            if resp.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
                d.brush_resize = None;
            }
            ctx.request_repaint();
        } else if pan {
            // From the press on: the frame of the press, before egui calls it a drag, used to
            // start a stroke, so every Space-drag pan left a dab where it began.
            if resp.dragged() {
                let dl = resp.drag_delta();
                d.center = [d.center[0] - f64::from(dl.x / d.zoom), d.center[1] - f64::from(dl.y / d.zoom)];
            }
        } else if let Some(pp) = resp.interact_pointer_pos() {
            let q = to_doc(d, area, pp);
            // Pen pressure as the brush tools read it (`stylus`: Use Tablet Pressure and the
            // Pressure Curve in Preferences › Tools; 1 for a mouse). The dialog sent 1 for a pen too.
            let pr = app.stylus.pressure();
            mods = ui.input(|i| i.modifiers);
            if d.lasso.is_some() {
                // A lasso in progress: collect the polygon, no brush dabs.
                if resp.dragged() {
                    events.push(ToolEvent::Move { x: q[0], y: q[1], pressure: pr });
                    ctx.request_repaint();
                }
            } else if (resp.drag_started() || resp.is_pointer_button_down_on()) && d.cur.is_none() {
                // The stroke already began at the press; egui's later drag start must not restart it (#8055).
                events.push(ToolEvent::Down { x: q[0], y: q[1], pressure: pr });
            } else if resp.dragged() || resp.is_pointer_button_down_on() {
                let moved = d.cur.as_ref().is_some_and(|(_, l)| l[0] != q[0] || l[1] != q[1]);
                // Stationary tools keep working while the brush is held still: a point every
                // frame, each worth the time since the last, so the speed is the same at any
                // frame rate and never stalls while the brush creeps.
                let held = d.opts.tool.is_stationary();
                // Every pointer position the platform reported this frame, not just the last, so
                // a quick curved stroke keeps its curve instead of being cut into one straight
                // chord per frame, and a detour that returns to where it began is not dropped.
                let path: Vec<Pos2> =
                    ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::PointerMoved(p) = e { Some(*p) } else { None }).collect());
                let detour = path.len() > 1;
                // Each move takes the pen samples at its share of the frame, as the canvas's do.
                let n = path.len().max(1);
                for (k, p) in path.iter().take(path.len().saturating_sub(1)).enumerate() {
                    let m = to_doc(d, area, *p);
                    app.stylus.select(k, n);
                    events.push(ToolEvent::Move { x: m[0], y: m[1], pressure: app.stylus.pressure() });
                }
                if moved || held || detour {
                    app.stylus.select(n - 1, n);
                    events.push(ToolEvent::Move { x: q[0], y: q[1], pressure: app.stylus.pressure() });
                }
                app.stylus.clear_selection();
                ctx.request_repaint();
            }
        }
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let lasso_up = d.lasso.is_some() && !primary_down;
        if resp.drag_stopped() || lasso_up || (d.cur.is_some() && !primary_down) {
            let q = d.lasso.as_ref().and_then(|(_, pts)| pts.last().copied()).or_else(|| d.cur.as_ref().map(|(_, l)| [l[0], l[1]])).unwrap_or_default();
            events.push(ToolEvent::Up { x: q[0], y: q[1] });
        }
    });
    dispatch_frame(app, events, mods, crate::gpu_canvas::now_ms());
    match action {
        Some("ok") => {
            let _ = commit(app);
        }
        Some("cancel") => cancel(app),
        _ => {}
    }
}

/// The right panel's properties: brush, reconstruct, mask and view options.
fn draw_properties(ui: &mut egui::Ui, d: &mut LiquifyDialog, t: &Tokens, backdrop_layers: &[(Option<u64>, String)]) {
    ui.spacing_mut().item_spacing.y = 6.0;
    widgets::section_label(ui, tl!("Brush Tool Options"));
    widgets::slider_row(ui, tl!("Size"), &mut d.opts.size, 1.0..=3000.0, "", None);
    widgets::slider_row(ui, tl!("Density"), &mut d.opts.density, 0.0..=100.0, "", None);
    widgets::slider_row(ui, tl!("Pressure"), &mut d.opts.pressure, 0.0..=100.0, "", None);
    widgets::slider_row(ui, tl!("Rate"), &mut d.opts.rate, 0.0..=100.0, "", None);
    widgets::hairline(ui);
    widgets::section_label(ui, tl!("Brush Reconstruct Options"));
    widgets::slider_row(ui, tl!("Amount"), &mut d.opts.reconstruct_amount, 0.0..=100.0, "%", None);
    ui.horizontal(|ui| {
        if widgets::secondary_button(ui, tl!("Reconstruct"), 110.0).clicked() {
            let a = f64::from(d.opts.reconstruct_amount);
            d.global(LiquifyTool::ReconstructAll, Some(a));
        }
        if widgets::secondary_button(ui, tl!("Restore All"), 110.0).clicked() {
            d.restore_all();
        }
    });
    widgets::hairline(ui);
    widgets::section_label(ui, tl!("Mask Options"));
    ui.horizontal(|ui| {
        if widgets::secondary_button(ui, tl!("None"), 70.0).clicked() {
            d.global(LiquifyTool::ThawAll, None);
        }
        if widgets::secondary_button(ui, tl!("Mask All"), 80.0).clicked() {
            d.global(LiquifyTool::FreezeAll, None);
        }
        if widgets::secondary_button(ui, tl!("Invert All"), 80.0).clicked() {
            d.global(LiquifyTool::InvertFreeze, None);
        }
    });
    widgets::hairline(ui);
    widgets::section_label(ui, tl!("View Options"));
    widgets::checkbox(ui, &mut d.opts.show_mesh, tl!("Show Mesh"));
    ui.horizontal(|ui| {
        ui.label(tl!("Mesh Size"));
        widgets::dropdown(ui, "liquify-mesh-size", tl!("Mesh Size"), &mut d.opts.mesh_size, &[(0, tl!("Small")), (1, tl!("Medium")), (2, tl!("Large"))], 110.0);
    });
    widgets::checkbox(ui, &mut d.opts.show_mask, tl!("Show Mask"));
    widgets::checkbox(ui, &mut d.opts.show_backdrop, tl!("Show Backdrop"));
    if d.opts.show_backdrop {
        ui.horizontal(|ui| {
            ui.label(tl!("Use"));
            let names: Vec<(Option<u64>, &str)> = backdrop_layers.iter().map(|(id, n)| (*id, n.as_str())).collect();
            widgets::dropdown_literal(ui, "liquify-backdrop-use", tl!("Layer"), &mut d.opts.backdrop_layer, &names, 150.0);
        });
        ui.horizontal(|ui| {
            ui.label(tl!("Mode"));
            let modes = [(BackdropMode::InFront, tl!("In Front")), (BackdropMode::Behind, tl!("Behind")), (BackdropMode::Blend, tl!("Blend"))];
            widgets::dropdown(ui, "liquify-backdrop-mode", tl!("Mode"), &mut d.opts.backdrop_mode, &modes, 150.0);
        });
        widgets::slider_row(ui, tl!("Opacity"), &mut d.opts.backdrop_opacity, 0.0..=100.0, "", None);
    }
    widgets::hairline(ui);
    ui.label(
        egui::RichText::new(format!("{} stroke(s) · field {} px/node · dab {:.2} ms · preview {:.2} ms", d.strokes.len(), d.cell, d.dab_ms, d.preview_ms))
            .color(t.text_faint)
            .size(11.0),
    );
}

/// The preview's pixels at `img`: backdrop, the layer (source-resolution tiles above 100 %, else
/// the proxy), the mask overlay and the mesh.
fn draw_preview_image(d: &LiquifyDialog, clip: &egui::Painter, area: ERect, img: ERect) {
    let uv = ERect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let backdrop = d.backdrop.as_ref().filter(|_| d.opts.show_backdrop).map(|(_, t)| t.id());
    let Layering { image: image_tint, behind, front } = backdrop_layering(backdrop, d.opts.backdrop_mode, d.opts.backdrop_opacity / 100.0);
    if let Some((b, c)) = behind {
        clip.image(b, img, uv, c);
    }
    if d.zoom > 1.0
        && let Some(view) = d.view_bounds
    {
        // The layer's own pixels, tile by tile; the proxy stands in for a tile not rendered yet.
        let [i0, j0, i1, j1] = d.tile_range(view);
        for j in j0..j1 {
            for i in i0..i1 {
                let r = d.tile_rect((i, j));
                let at = ERect::from_min_max(to_screen(d, area, [f64::from(r.x0), f64::from(r.y0)]), to_screen(d, area, [f64::from(r.x1), f64::from(r.y1)]));
                match d.tiles.get(&(i, j)).filter(|t| !t.failed).and_then(|t| t.tex.as_ref()) {
                    Some(tex) => {
                        clip.image(tex.id(), at, uv, image_tint);
                    }
                    None => {
                        if let Some(tex) = &d.tex {
                            clip.image(tex.id(), at, d.proxy_uv(r), image_tint);
                        }
                    }
                }
            }
        }
    } else {
        // The proxy covers whole proxy pixels, a little past the canvas edge.
        let pr =
            ERect::from_min_max(img.min, img.min + vec2(d.proxy.w as f32 * d.proxy.scale as f32 * d.zoom, d.proxy.h as f32 * d.proxy.scale as f32 * d.zoom));
        if let Some(tex) = &d.tex {
            clip.image(tex.id(), pr, uv, image_tint);
        }
    }
    if let Some((b, c)) = front {
        clip.image(b, img, uv, c);
    }
    if d.opts.show_mask
        && let Some(m) = &d.mask_tex
    {
        let f = &d.field;
        let mr = ERect::from_min_size(
            img.min - vec2(0.5, 0.5) * d.zoom * f.cell as f32 + vec2(0.5, 0.5) * d.zoom,
            vec2(f.w as f32, f.h as f32) * f.cell as f32 * d.zoom,
        );
        clip.image(m.id(), mr, uv, Color32::WHITE);
    }
    if d.opts.show_mesh {
        draw_mesh(d, clip, area);
    }
}

/// The preview's zoom range (1 = the dialog's 100 %). Liquify keeps its own zoom, apart from the
/// canvas behind it.
const ZOOM_MIN: f32 = 0.01;
const ZOOM_MAX: f32 = 32.0;

fn to_screen(d: &LiquifyDialog, area: ERect, p: [f64; 2]) -> Pos2 {
    area.center() + vec2(((p[0] - d.center[0]) as f32) * d.zoom, ((p[1] - d.center[1]) as f32) * d.zoom)
}

fn to_doc(d: &LiquifyDialog, area: ERect, p: Pos2) -> [f64; 2] {
    let v = (p - area.center()) / d.zoom;
    [d.center[0] + f64::from(v.x), d.center[1] + f64::from(v.y)]
}

/// The deformed mesh: where the source grid lines land. Each output sample knows its source
/// position `p + d(p)`, so a source line `x = c` is the iso-line of that function, traced with
/// marching squares on a sample grid four times finer than the mesh (exact for any field, unlike
/// inverting the field point by point, which fails where it folds).
fn draw_mesh(d: &LiquifyDialog, painter: &egui::Painter, area: ERect) {
    let c = d.canvas;
    let cells = [64.0, 40.0, 24.0][d.opts.mesh_size.min(2)];
    let step = f64::from(c.width().max(c.height())) / cells;
    let h = step / 4.0;
    let nx = (f64::from(c.width()) / h).ceil() as usize + 1;
    let ny = (f64::from(c.height()) / h).ceil() as usize + 1;
    let (x0, y0) = (f64::from(c.x0), f64::from(c.y0));
    let mut src = Vec::with_capacity(nx * ny);
    for j in 0..ny {
        for i in 0..nx {
            let p = [x0 + i as f64 * h, y0 + j as f64 * h];
            let v = d.field.sample(p[0], p[1]);
            src.push([p[0] + v[0], p[1] + v[1]]);
        }
    }
    let stroke = Stroke::new(0.75, Color32::from_rgba_unmultiplied(90, 90, 90, 210));
    let pos = |i: usize, j: usize| [x0 + i as f64 * h, y0 + j as f64 * h];
    for axis in [0usize, 1] {
        let origin = if axis == 0 { x0 } else { y0 };
        for jj in 0..ny - 1 {
            for ii in 0..nx - 1 {
                let corners = [(ii, jj), (ii + 1, jj), (ii + 1, jj + 1), (ii, jj + 1)];
                let vals = corners.map(|(i, j)| src[j * nx + i][axis]);
                let (lo, hi) = (vals.iter().copied().fold(f64::MAX, f64::min), vals.iter().copied().fold(f64::MIN, f64::max));
                let mut k = ((lo - origin) / step).ceil() as i64;
                while origin + k as f64 * step <= hi {
                    let level = origin + k as f64 * step;
                    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(4);
                    for e in 0..4 {
                        let (a, b) = (vals[e] - level, vals[(e + 1) % 4] - level);
                        if (a <= 0.0) != (b <= 0.0) {
                            let t = a / (a - b);
                            let (pa, pb) = (pos(corners[e].0, corners[e].1), pos(corners[(e + 1) % 4].0, corners[(e + 1) % 4].1));
                            pts.push([pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]);
                        }
                    }
                    for seg in pts.as_chunks::<2>().0 {
                        painter.line_segment([to_screen(d, area, seg[0]), to_screen(d, area, seg[1])], stroke);
                    }
                    k += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
