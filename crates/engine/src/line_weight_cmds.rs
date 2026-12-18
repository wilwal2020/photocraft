//! Line Weight layers (Layer › New Fill Layer › Line Weight): a Solid Color fill whose mask is
//! the weight `photocraft-algo`'s `line_weight` adds to a line art layer: heavier where lines
//! meet, at the corners of shapes and on curves, with points, line ends, hatching, tone and
//! solid black left alone. The mask is made again whenever the line art or the settings change
//! ([`refresh`], run by every edit), over the part of the page that changed. Unlinking keeps the
//! fill and its mask as an ordinary layer to paint on; the detection view shows what was taken
//! for lines, hatching, tone and so on, as a layer of its own.

use photocraft_algo::line_weight::{self as lw, LineWeightOptions, Side};
use photocraft_color::Color;
use photocraft_doc::{Document, Fill, Layer, LayerContent, LayerId, LayerMask, LineWeight, PixelFormat, WeightSide};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, layer_param};
use crate::layer_place::{Place, insert_new};
use crate::{EngineError, Result, Session};

pub const NEW_ID: &str = "layer.new.lineWeight";
pub const SET_ID: &str = "layer.lineWeight.set";
pub const UNLINK_ID: &str = "layer.lineWeight.unlink";
pub const DETECTION_ID: &str = "layer.lineWeight.detection";
pub const OUTLINE_ID: &str = "layer.lineWeight.outlineFromSelection";

/// The outer outline's weight when one is first given an area, px.
const FIRST_OUTLINE: f32 = 3.0;

/// The most pixels the weight is worked out over at once: past this the mask is left as it was.
pub(crate) const MAX_PIXELS: u64 = 64 << 20;
/// A change is redone over its rect grown by this much (px)...
const REDO_MARGIN: i32 = 96;
/// ...and read with this much more around that, so lines cut at the window's edge don't look
/// like line ends.
const READ_MARGIN: i32 = 160;
/// A change over more than this share of the page is redone whole.
const WHOLE_SHARE: f64 = 0.4;

pub(crate) fn area(r: Rect) -> u64 {
    u64::from(r.width()) * u64::from(r.height())
}

pub(crate) fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

fn side(s: WeightSide) -> Side {
    match s {
        WeightSide::Both => Side::Both,
        WeightSide::Outward => Side::Outward,
        WeightSide::Inward => Side::Inward,
    }
}

/// The algorithm's options for a layer's settings.
pub fn options(s: &LineWeight) -> LineWeightOptions {
    LineWeightOptions {
        strength: s.strength,
        max_add: s.max_add,
        joins: s.joins,
        join_reach: s.join_reach,
        sharp_angle: s.sharp_angle,
        curves: s.curves,
        smoothing: s.smoothing,
        straight: s.straight,
        curve_side: side(s.curve_side),
        grow: side(s.grow),
        end_keep: s.end_keep,
        skip_hatching: s.skip_hatching,
        hatching_sensitivity: s.hatching_sensitivity,
        skip_cross_hatching: s.skip_cross_hatching,
        skip_tone: s.skip_tone,
        skip_solid: s.skip_solid,
        solid_width: s.solid_width,
        min_width: s.min_width,
        outline: s.outline,
        outline_inward: s.outline_inward,
        outline_reach: s.outline_reach,
        outline_taper: s.outline_taper,
        outline_light: s.outline_light,
        outline_shade: s.outline_shade,
        outline_vary: s.outline_vary,
        outline_vary_length: s.outline_vary_length,
        point_taper: s.point_taper,
    }
}

/// Each setting's range; a value outside it is refused.
fn check(s: &LineWeight, cmd: &str) -> Result<()> {
    let ranges = [
        ("strength", s.strength, 0.0, 4.0),
        ("maxAdd", s.max_add, 0.0, 64.0),
        ("joins", s.joins, 0.0, 1.0),
        ("joinReach", s.join_reach, 1.0, 500.0),
        ("smoothing", s.smoothing, 0.0, 1.0),
        ("sharpAngle", s.sharp_angle, 0.0, 180.0),
        ("curves", s.curves, 0.0, 1.0),
        ("straight", s.straight, 0.0, 1.0),
        ("endKeep", s.end_keep, 0.0, 500.0),
        ("hatchingSensitivity", s.hatching_sensitivity, 0.0, 1.0),
        ("solidWidth", s.solid_width, 2.0, 200.0),
        ("minWidth", s.min_width, 0.0, 50.0),
        ("outline", s.outline, 0.0, 64.0),
        ("outlineInward", s.outline_inward, 0.0, 1.0),
        ("outlineReach", s.outline_reach, 1.0, 500.0),
        ("outlineTaper", s.outline_taper, 0.0, 500.0),
        ("outlineLight", s.outline_light, -360.0, 360.0),
        ("outlineShade", s.outline_shade, 0.0, 1.0),
        ("outlineVary", s.outline_vary, 0.0, 1.0),
        ("outlineVaryLength", s.outline_vary_length, 4.0, 2000.0),
        ("pointTaper", s.point_taper, 0.0, 500.0),
    ];
    for (key, v, lo, hi) in ranges {
        if !v.is_finite() || v < lo || v > hi {
            return Err(bad(cmd, format!("`{key}` must be a number from {lo} to {hi}")));
        }
    }
    Ok(())
}

/// `base` with the settings named in `p` laid over it (camelCase keys, as the file keeps them).
fn merged(base: &LineWeight, p: &Value, cmd: &str) -> Result<LineWeight> {
    let mut v = serde_json::to_value(base).map_err(|e| EngineError::Other(e.to_string()))?;
    let (Some(obj), Some(p)) = (v.as_object_mut(), p.as_object()) else { return Ok(base.clone()) };
    for (k, val) in p {
        if matches!(k.as_str(), "layer" | "coalesce" | "color" | "source") {
            continue;
        }
        if !obj.contains_key(k) {
            return Err(bad(cmd, format!("unknown setting `{k}`")));
        }
        obj.insert(k.clone(), val.clone());
    }
    let mut s: LineWeight = serde_json::from_value(v).map_err(|e| bad(cmd, e.to_string()))?;
    s.source = base.source;
    check(&s, cmd)?;
    Ok(s)
}

/// The alpha channel holding what `s`'s outer outline goes round, when it has one.
fn outline_area<'a>(doc: &'a Document, s: &LineWeight) -> Option<&'a photocraft_doc::AlphaChannel> {
    let name = s.outline_area.as_deref().filter(|_| s.outline_enabled && s.outline > 0.0)?;
    doc.channels.iter().find(|c| c.name == name)
}

/// Where `s`'s outline area changed from `before` to `after`.
fn outline_change(before: &Document, after: &Document, s: &LineWeight, page: Rect) -> Rect {
    match (outline_area(before, s), outline_area(after, s)) {
        (None, None) => Rect::EMPTY,
        (Some(a), Some(b)) => a.surface.changed_rect(&b.surface).unwrap_or(page),
        _ => page,
    }
}

/// The line art's ink over `r` as Line Weight sees it: [`raw_ink`] less what the Line Thinning
/// layers on it take away.
fn ink(doc: &Document, src: &Layer, r: Rect) -> Option<Vec<u8>> {
    let mut v = raw_ink(doc, src, r)?;
    crate::line_thin_cmds::thin_ink(doc, src.id, r, &mut v);
    Some(v)
}

/// The line art's ink over `r`, 0..=255 a pixel: a fill layer's coverage, or a pixel layer's
/// darkness where it is opaque (black lines on white paper or on transparency alike). The layer
/// is read alone, shown, at full opacity, without its effects.
pub(crate) fn raw_ink(doc: &Document, src: &Layer, r: Rect) -> Option<Vec<u8>> {
    let l = plain(src);
    let coverage_only = matches!(l.content, LayerContent::Fill(_));
    let buf = photocraft_compose::render_layer_in(doc, &l, r);
    if buf.rect != r {
        return None;
    }
    let px = buf.into_px();
    Some(
        px.iter()
            .map(|p| {
                let a = p[3].clamp(0.0, 1.0);
                let dark = if coverage_only { 1.0 } else { 1.0 - (0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]).clamp(0.0, 1.0) };
                (a * dark * 255.0 + 0.5) as u8
            })
            .collect(),
    )
}

/// `src` as it is read: alone, shown, at full opacity, without its effects.
fn plain(src: &Layer) -> Layer {
    let mut l = src.clone();
    l.visible = true;
    l.opacity = 1.0;
    l.fill_opacity = 1.0;
    l.clipped = false;
    l.blend = photocraft_color::BlendMode::Normal;
    l.effects.enabled = false;
    l.line_weight = None;
    l.line_thin = None;
    l
}

/// The layers clipped to `base` (the run of clipped layers directly above it), bottom first.
pub(crate) fn clipped_to(doc: &Document, base: LayerId) -> Vec<&Layer> {
    let Some(path) = doc.path_of(base) else { return Vec::new() };
    let Some((&idx, parent)) = path.split_last() else { return Vec::new() };
    let list = if parent.is_empty() { Some(&doc.layers[..]) } else { doc.layer_at(parent).and_then(Layer::children) };
    list.map(|l| l.iter().skip(idx + 1).take_while(|l| l.clipped).collect()).unwrap_or_default()
}

/// Lighter than this (and opaque) is paper on the line art, not a line to take a colour from.
const PAPER_LUMA: f32 = 0.92;

/// Each pixel's nearest seed (an index into the `w`×`h` grid; `u32::MAX` for none), by two
/// passes that carry each neighbour's nearest seed on (as a distance transform does).
fn nearest_seeds(seed: &[bool], w: usize, h: usize) -> Vec<u32> {
    let mut near: Vec<u32> = seed.iter().enumerate().map(|(i, &s)| if s { u32::try_from(i).unwrap_or(u32::MAX) } else { u32::MAX }).collect();
    let d2 = |i: usize, s: u32| -> u64 {
        if s == u32::MAX || w == 0 {
            return u64::MAX;
        }
        let s = s as usize;
        let (dx, dy) = ((i % w).abs_diff(s % w) as u64, (i / w).abs_diff(s / w) as u64);
        dx * dx + dy * dy
    };
    let mut pass = |order: &mut dyn Iterator<Item = usize>, around: [(isize, isize); 4]| {
        for i in order {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            let mut best = near[i];
            let mut bd = d2(i, best);
            for (dx, dy) in around {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                    continue;
                }
                let cand = near[ny as usize * w + nx as usize];
                let d = d2(i, cand);
                if d < bd {
                    bd = d;
                    best = cand;
                }
            }
            near[i] = best;
        }
    };
    let n = w * h;
    pass(&mut (0..n), [(-1, 0), (-1, -1), (0, -1), (1, -1)]);
    pass(&mut (0..n).rev(), [(1, 0), (1, 1), (0, 1), (-1, 1)]);
    near
}

/// Rows one band of [`nearest_lines`] works out.
const SEED_BAND: usize = 256;

/// [`nearest_seeds`] in bands worked out at the same time, each with [`READ_MARGIN`] rows more on
/// either side (further from a line than that, no weight is added that a stroke's own update
/// would colour otherwise).
fn nearest_lines(seed: &[bool], w: usize, h: usize) -> Vec<u32> {
    use rayon::prelude::*;
    let margin = READ_MARGIN as usize;
    if w == 0 || h <= SEED_BAND + margin {
        return nearest_seeds(seed, w, h);
    }
    let mut near = vec![u32::MAX; w * h];
    near.par_chunks_mut(w * SEED_BAND).enumerate().for_each(|(i, out)| {
        let top = (i * SEED_BAND).saturating_sub(margin);
        let bottom = ((i + 1) * SEED_BAND + margin).min(h);
        let part = nearest_seeds(&seed[top * w..bottom * w], w, bottom - top);
        let first = (i * SEED_BAND - top) * w;
        for (o, s) in out.iter_mut().zip(&part[first..]) {
            *o = if *s == u32::MAX { u32::MAX } else { s.saturating_add(u32::try_from(top * w).unwrap_or(u32::MAX)) };
        }
    });
    near
}

/// The colour of `src`'s nearest line at each pixel of `inner`, read over `read` (which holds
/// it): opaque, black where there is no line near.
fn line_colors(doc: &Document, src: &Layer, inner: Rect, read: Rect) -> Option<Surface> {
    use rayon::prelude::*;
    if !read.contains_rect(&inner) || area(read) > MAX_PIXELS {
        return None;
    }
    let own = photocraft_compose::render_layer_in(doc, &plain(src), read);
    if own.rect != read {
        return None;
    }
    let (w, h) = (read.width() as usize, read.height() as usize);
    let seed: Vec<bool> = own.px.par_iter().map(|p| p[3] >= 0.5 && !(p[3] > 0.99 && 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2] > PAPER_LUMA)).collect();
    let near = nearest_lines(&seed, w, h);
    let (x0, y0, iw) = ((inner.x0 - read.x0) as usize, (inner.y0 - read.y0) as usize, inner.width() as usize);
    let mut px = vec![[0.0, 0.0, 0.0, 1.0]; area(inner) as usize];
    px.par_chunks_mut(iw.max(1)).enumerate().for_each(|(y, row)| {
        let at = (y0 + y) * w + x0;
        for (o, s) in row.iter_mut().zip(near.get(at..at + iw).unwrap_or(&[])) {
            if let Some(p) = own.px.get(*s as usize) {
                *o = [p[0], p[1], p[2], 1.0];
            }
        }
    });
    Some(crate::cmd::file_cmds::buffer_surface(&photocraft_compose::Buffer { rect: inner, px }, doc.pixel_format()))
}

/// The [`line_colors`] of the whole page for the line art last asked for. They don't depend on
/// the layers clipped to it, so hiding, fading or painting on one (user report: each lagged)
/// needn't find every line's colour again.
struct PageColors {
    /// The line art they are of, as it was.
    src: Layer,
    page: Rect,
    colors: Surface,
}

fn page_colors(doc: &Document, src: &Layer) -> Option<Surface> {
    static LAST: std::sync::Mutex<Option<PageColors>> = std::sync::Mutex::new(None);
    let page = doc.bounds();
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(c) = last.as_ref()
        && c.src.id == src.id
        && c.page == page
        && c.colors.format() == doc.pixel_format()
        && changed(&c.src, src, page).is_none()
    {
        return Some(c.colors.clone());
    }
    *last = None;
    let colors = line_colors(doc, src, page, page)?;
    *last = Some(PageColors { src: plain(src), page, colors: colors.clone() });
    Some(colors)
}

/// The weight's colours over `inner` (`doc`'s pixel format, row-major), for a layer that takes
/// the line art's (user request): each pixel the colour of the line art's nearest line (read
/// over `read`, which holds `inner`; with `same_lines`, when the line art itself didn't change,
/// or over the whole page from [`page_colors`]), with the layers clipped to the line art (but Line Thinning) laid over
/// it as they are over the line art, so paint clipped to the lines colours the weight beside
/// them too. Transparent where `weight` (the mask over `inner`) is 0.
fn line_art_colors(doc: &Document, src: &Layer, weight: &[f32], inner: Rect, read: Rect, same_lines: bool) -> Option<Vec<f32>> {
    use rayon::prelude::*;
    let colors = (same_lines || inner == doc.bounds()).then(|| page_colors(doc, src)).flatten();
    let colors = match colors {
        Some(c) => c,
        None => line_colors(doc, src, inner, read)?,
    };
    let fmt = doc.pixel_format();
    let mut lines = Layer::new("line art", LayerContent::Raster(colors));
    lines.visible = true;
    let mut children = vec![lines];
    children.extend(clipped_to(doc, src.id).into_iter().filter(|l| !l.is_line_work()).cloned());
    let group = Layer::group("clip group", children);
    // Bands side by side: the rest is per pixel, or reaches as far as the renderer reads.
    let (w, n) = (inner.width() as usize, fmt.channels());
    let mut data = vec![0f32; area(inner) as usize * n];
    let ok = data.par_chunks_mut((w * n * SEED_BAND).max(1)).zip(weight.par_chunks((w * SEED_BAND).max(1))).enumerate().map(|(i, (out, weight))| {
        // Only as wide as there is weight.
        let y0 = inner.y0 + (i * SEED_BAND) as i32;
        let band = Rect::new(inner.x0, y0, inner.x1, (y0 + SEED_BAND as i32).min(inner.y1));
        let (mut a, mut b, mut top, mut bottom) = (w, 0, usize::MAX, 0);
        for (y, row) in weight.chunks_exact(w.max(1)).enumerate() {
            if let Some(first) = row.iter().position(|m| *m > 0.0) {
                a = a.min(first);
                b = b.max(row.iter().rposition(|m| *m > 0.0).map_or(0, |x| x + 1));
                (top, bottom) = (top.min(y), y + 1);
            }
        }
        if a >= b {
            return true;
        }
        let part = Rect::new(band.x0 + a as i32, band.y0 + top as i32, band.x0 + b as i32, band.y0 + bottom as i32);
        let shown = photocraft_compose::render_layer_in(doc, &group, part);
        if shown.rect != part {
            return false;
        }
        for (y, row) in shown.px.chunks_exact(b - a).enumerate() {
            let at = (top + y) * w + a;
            for (x, p) in row.iter().enumerate() {
                if weight.get(at + x).is_some_and(|m| *m > 0.0)
                    && let Some(o) = out.get_mut((at + x) * n..(at + x + 1) * n)
                {
                    photocraft_raster::from_rgba_into(&fmt, [p[0], p[1], p[2], 1.0], o);
                }
            }
        }
        true
    });
    ok.reduce(|| true, |a, b| a && b).then_some(data)
}

/// Where the layers clipped to `source` (but the line work ones, which colour nothing) changed
/// what they show from `before` to `doc`: what the step from one to the other would redraw if
/// they lay over a page filled with colour, not the line art's own pixels, as the weight goes
/// beyond those. The whole page when that can't be told.
pub(crate) fn clip_change(before: &Document, doc: &Document, source: LayerId, page: Rect) -> Rect {
    let over_a_fill = |d: &Document| {
        let mut base = Layer::new("", LayerContent::Fill(Fill::Solid(Color::BLACK.in_mode(doc.mode))));
        base.id = source;
        let above = clipped_to(d, source).into_iter().filter(|l| !l.is_line_work()).map(|l| {
            let mut l = l.clone();
            l.clipped = false;
            l
        });
        let layers = std::iter::once(base).chain(above).collect();
        Document { layers, ..d.clone() }
    };
    crate::cmd::layer_multi_cmds::step_damage(&over_a_fill(before), &over_a_fill(doc)).map_or(page, |r| r.intersect(&page))
}

/// Whether `l` is a Line Weight layer that takes its line art's colours (and holds them).
fn takes_colors(l: &Layer) -> bool {
    l.line_weight.as_deref().is_some_and(|s| s.color_from_line_art) && matches!(l.content, LayerContent::Raster(_))
}

/// The weight over `inner`, worked out from the line art over `read` (which holds it), as much
/// of it as `amount` (the layer's second mask) lets each line gain; `None` when the area is too
/// large or the line art can't be read.
fn weight(doc: &Document, src: &Layer, s: &LineWeight, amount: Option<&LayerMask>, inner: Rect, read: Rect) -> Option<Vec<f32>> {
    if area(read) > MAX_PIXELS || inner.is_empty() || !read.contains_rect(&inner) {
        return None;
    }
    let alpha = ink(doc, src, read)?;
    let (w, h) = (read.width() as usize, read.height() as usize);
    let amount = amount.filter(|m| m.enabled).map(|m| {
        let mut v = Vec::new();
        m.values_into(read, &mut v);
        v
    });
    // The outer outline goes round the flats kept in an alpha channel.
    let inside = outline_area(doc, s).map(|c| {
        let mut v = Vec::new();
        c.surface.read_region_into(read, &mut v);
        v
    });
    let add = lw::line_weight_in(&alpha, w, h, &options(s), amount.as_deref(), inside.as_deref())?;
    let mut out = Vec::with_capacity(inner.width() as usize * inner.height() as usize);
    for y in inner.y0..inner.y1 {
        let row = (y - read.y0) as usize * w;
        for x in inner.x0..inner.x1 {
            out.push(f32::from(add.get(row + (x - read.x0) as usize).copied().unwrap_or(0)) / 255.0);
        }
    }
    Some(out)
}

/// What of the line art changed between `before` and `after`: `None` nothing, else the rect
/// (the whole page when it can't tell).
pub(crate) fn changed(before: &Layer, after: &Layer, page: Rect) -> Option<Rect> {
    let surfaces = |a: &Surface, b: &Surface| a.changed_rect(b).unwrap_or(page);
    let masks = |a: Option<&LayerMask>, b: Option<&LayerMask>| mask_change(a, b, page);
    let content = match (&before.content, &after.content) {
        (LayerContent::Raster(a), LayerContent::Raster(b)) => surfaces(a, b),
        (a, b) if a == b => Rect::EMPTY,
        _ => page,
    };
    let vector = if before.vector_mask == after.vector_mask { Rect::EMPTY } else { page };
    let r = content.union(&masks(before.mask.as_ref(), after.mask.as_ref())).union(&masks(before.second_mask.as_ref(), after.second_mask.as_ref())).union(&vector);
    let r = r.intersect(&page);
    (!r.is_empty()).then_some(r)
}

/// Where mask `a` became `b`: nothing, the rect its pixels changed in, or the whole page.
pub(crate) fn mask_change(a: Option<&LayerMask>, b: Option<&LayerMask>, page: Rect) -> Rect {
    match (a, b) {
        (None, None) => Rect::EMPTY,
        (Some(a), Some(b)) if a.enabled == b.enabled && a.density == b.density && a.feather == b.feather => a.surface.changed_rect(&b.surface).unwrap_or(page),
        _ => page,
    }
}

fn any_line_work(layers: &[Layer], depth: usize) -> bool {
    depth <= 256 && layers.iter().any(|l| l.is_line_work() || l.children().is_some_and(|c| any_line_work(c, depth + 1)))
}

/// Makes each Line Thinning and then each Line Weight layer's mask again where its line art or
/// its settings changed in the edit from `before` to `doc` (Line Weight works from the thinned
/// line art, so it follows the thinning too). Never fails: a mask it can't make stays as it was.
/// Returns where the masks changed (the edit's own damage doesn't cover it: a brush stroke's is
/// its dabs).
pub(crate) fn refresh(before: &Document, doc: &mut Document) -> Rect {
    if !any_line_work(&doc.layers, 0) {
        return Rect::EMPTY;
    }
    let thinned = jobs(before, doc, true).into_iter().fold(Rect::EMPTY, |out, (id, r, only)| out.union(&regenerate(doc, id, r, only)));
    jobs(before, doc, false).into_iter().fold(thinned, |out, (id, r, only)| out.union(&regenerate(doc, id, r, only)))
}

/// Line work over this many pixels in all waits for [`Later`] (less is made in a few milliseconds).
const LATER_PIXELS: u64 = 512 * 512;

/// Line work made again on a thread after the edit it follows (user's log, 2026-12-13: hiding a
/// layer clipped to weighted line art stopped the app for 0.6 to 1 s while the weight's colours
/// were worked out for the whole page): the edit shows at once, the weight a moment later.
/// [`Session::settle_line_work`] waits for it before anything else is done to the document; the
/// further steps of one drag ([`Session::line_work_follows`]) don't wait, and are worked out
/// together when the thread is done with the step before them.
pub(crate) struct Later {
    /// The document the thread works from.
    snap: std::sync::Arc<Document>,
    /// The document changed again since.
    again: bool,
    job: std::thread::JoinHandle<Vec<Worked>>,
}

/// The line work the edit from `before` to `snap` calls for. As in [`refresh`], the weight works
/// from the thinned lines.
fn work(before: &Document, mut snap: std::sync::Arc<Document>) -> Vec<Worked> {
    let mut done = Vec::new();
    for thin in [true, false] {
        for (id, r, colors_only) in jobs(before, &snap, thin) {
            if let Some(w) = work_out(&snap, id, r, colors_only) {
                apply(std::sync::Arc::make_mut(&mut snap), &w);
                done.push(w);
            }
        }
    }
    done
}

/// Whether the line work the edit from `before` to `doc` calls for is worth a [`Later`]. Not for a
/// layer without its mask yet: the command making it may go on to read it.
pub(crate) fn can_wait(before: &Document, doc: &Document) -> bool {
    if cfg!(target_arch = "wasm32") || !any_line_work(&doc.layers, 0) {
        return false;
    }
    let mut all = jobs(before, doc, true);
    all.extend(jobs(before, doc, false));
    let pixels = all.iter().fold(0u64, |n, (_, r, _)| n.saturating_add(area(*r)));
    pixels >= LATER_PIXELS && all.iter().all(|(id, _, _)| doc.layer(*id).is_some_and(|l| l.mask.is_some()))
}

impl Session {
    /// Line work over a large area is made on a thread after the edit ([`Session::poll_line_work`]
    /// puts it in): for the app, which shows the edit meanwhile.
    pub fn set_line_work_later(&mut self, on: bool) {
        self.line_work_later = on;
    }

    /// Whether an edit with this `coalesce` key is a further step of the drag whose line work is
    /// on its way: one history step with it, so no history state is left with half of an edit.
    pub(crate) fn line_work_follows(&self, key: Option<&str>) -> bool {
        let (Some(l), Some(st), Some(key)) = (&self.line_work, self.active(), key) else { return false };
        self.line_work_later && l.snap.id == st.doc.id && st.coalesce.as_deref() == Some(key) && st.history.can_undo()
    }

    /// Starts the line work for the edit of the active document from `before`, or leaves it for
    /// when the one under way is done.
    pub(crate) fn start_line_work(&mut self, before: std::sync::Arc<Document>) {
        if let Some(l) = &mut self.line_work {
            l.again = true;
            return;
        }
        let Some(snap) = self.active().map(|st| st.doc.clone()) else { return };
        let (from, doc) = (before.clone(), snap.clone());
        match std::thread::Builder::new().name("line weight (after an edit)".into()).spawn(move || work(&from, doc)) {
            Ok(job) => self.line_work = Some(Later { snap, again: false, job }),
            Err(_) => {
                let done = work(&before, snap.clone());
                self.put_line_work(snap.id, &done);
            }
        }
    }

    /// Whether line work is still on its way.
    pub fn line_work_pending(&self) -> bool {
        self.line_work.is_some()
    }

    /// Puts finished line work in its document, and starts it again for what changed meanwhile.
    /// Returns whether there was any.
    pub fn poll_line_work(&mut self) -> bool {
        let Some(l) = self.line_work.take_if(|l| l.job.is_finished()) else { return false };
        let active = self.active().is_some_and(|st| st.doc.id == l.snap.id);
        let again = l.again;
        let snap = self.finish_line_work(l);
        if again && active {
            self.start_line_work(snap);
        } else if again {
            self.line_work_since(&snap);
        }
        true
    }

    /// Waits for line work on its way and puts it in its document: before anything reads or
    /// changes the document, so no later step, file or history state has half of an edit.
    pub fn settle_line_work(&mut self) {
        if let Some(l) = self.line_work.take() {
            let again = l.again;
            let snap = self.finish_line_work(l);
            if again {
                self.line_work_since(&snap);
            }
        }
    }

    /// Waits for `l` and puts its work in. Returns the document it worked from.
    fn finish_line_work(&mut self, l: Later) -> std::sync::Arc<Document> {
        // A panic on the thread leaves the masks as they were (logged by the panic hook).
        let done = l.job.join().unwrap_or_default();
        self.put_line_work(l.snap.id, &done);
        l.snap
    }

    /// The line work for what changed since `snap`, here and now.
    fn line_work_since(&mut self, snap: &Document) {
        let Some(doc) = self.docs.iter().find(|st| st.doc.id == snap.id).map(|st| st.doc.clone()) else { return };
        let done = work(snap, doc);
        self.put_line_work(snap.id, &done);
    }

    /// Writes worked-out line work: part of the edit before it, so no history state of its own.
    fn put_line_work(&mut self, doc: photocraft_doc::DocId, done: &[Worked]) {
        let Some(st) = self.docs.iter_mut().find(|st| st.doc.id == doc) else { return };
        if done.is_empty() {
            return;
        }
        let before = st.doc.clone();
        let d = std::sync::Arc::make_mut(&mut st.doc);
        let changed = done.iter().fold(Rect::EMPTY, |r, w| r.union(&apply(d, w)));
        crate::session::drop_unmasked_fill_caches(&before, &mut d.layers, 0);
        if changed.is_empty() {
            return;
        }
        let clean = !st.is_dirty();
        st.bump_revision(clean);
        st.last_damage = Some(changed);
        st.derived_damage = Rect::EMPTY;
    }
}

/// The Line Thinning (`thin`) or Line Weight layers to make again, where, and whether only their
/// colours (the line art's, see [`line_art_colors`]) are to be made again.
fn jobs(before: &Document, doc: &Document, thin: bool) -> Vec<(LayerId, Rect, bool)> {
    let page = doc.bounds();
    let mut jobs: Vec<(LayerId, Rect, bool)> = Vec::new();
    for (_, _, l) in doc.walk() {
        let (Some(source), true) = (l.line_source(), if thin { l.line_thin.is_some() } else { l.line_weight.is_some() }) else { continue };
        let Some(src) = doc.layer(source) else { continue };
        if src.id == l.id {
            continue;
        }
        let own_before = before.layer(l.id);
        let same = own_before.is_some_and(|b| if thin { b.line_thin == l.line_thin } else { b.line_weight == l.line_weight });
        let area = if !same || l.mask.is_none() {
            Some(page)
        } else {
            let art = match before.layer(source) {
                None => Some(page),
                Some(b) => changed(b, src, page),
            };
            // The second mask says how much each line gains (or loses); the outline area, where
            // the outer outline goes; the thinning, what Line Weight works from.
            let mut amount = own_before.map_or(page, |b| mask_change(b.second_mask.as_ref(), l.second_mask.as_ref(), page));
            if let Some(s) = l.line_weight.as_deref().filter(|_| !thin) {
                amount = amount.union(&outline_change(before, doc, s, page)).union(&crate::line_thin_cmds::thin_change(before, doc, source, page));
            }
            let amount = amount.intersect(&page);
            match art {
                Some(r) => Some(r.union(&amount)),
                None => (!amount.is_empty()).then_some(amount),
            }
        };
        // Paint on the layers clipped to the line art colours the weight beside the lines.
        let colors = if takes_colors(l) { clip_change(before, doc, source, page) } else { Rect::EMPTY };
        match area {
            Some(r) => jobs.push((l.id, r.union(&colors), false)),
            None if !colors.is_empty() => jobs.push((l.id, colors, true)),
            None => {}
        }
    }
    jobs
}

/// Makes `id`'s mask (or with `colors_only` only its colours) again over `changed` (and around
/// it); returns where it changed.
fn regenerate(doc: &mut Document, id: LayerId, changed: Rect, colors_only: bool) -> Rect {
    match work_out(doc, id, changed, colors_only) {
        Some(w) => apply(doc, &w),
        None => Rect::EMPTY,
    }
}

/// A Line Weight (or Line Thinning) layer's mask worked out over an area, to write with [`apply`],
/// and for a layer that takes the line art's colours, its colours there.
pub(crate) struct Worked {
    id: LayerId,
    inner: Rect,
    /// `None`: the mask is kept.
    values: Option<Vec<f32>>,
    colors: Option<Vec<f32>>,
}

/// `id`'s mask over `changed` (and around it), worked out from `doc` without changing it; with
/// `colors_only` the mask is kept and only the colours are worked out.
fn work_out(doc: &Document, id: LayerId, changed: Rect, colors_only: bool) -> Option<Worked> {
    let page = doc.bounds();
    let l = doc.layer(id)?;
    let src = doc.layer(l.line_source()?)?;
    if let (true, true, Some(m)) = (colors_only, takes_colors(l), &l.mask) {
        // The weight stays: its colours change where the layers over the lines did, and only
        // where there is weight to colour.
        let inner = changed.intersect(&page).intersect(&m.surface.content_bounds());
        if inner.is_empty() {
            return None;
        }
        let values = m.surface.read_region(inner);
        let colors = line_art_colors(doc, src, &values, inner, inner.inflate(READ_MARGIN).intersect(&page), true)?;
        return Some(Worked { id, inner, values: None, colors: Some(colors) });
    }
    let mut inner = changed.inflate(REDO_MARGIN).intersect(&page);
    let whole = l.mask.is_none() || area(inner) as f64 > area(page) as f64 * WHOLE_SHARE;
    if whole {
        inner = page;
    }
    let read = inner.inflate(READ_MARGIN).intersect(&page);
    let values = match (l.line_thin.as_deref(), l.line_weight.as_deref()) {
        (Some(s), _) => crate::line_thin_cmds::removal(doc, src, s, l.second_mask.as_ref(), inner, read)?,
        (None, Some(s)) => weight(doc, src, s, l.second_mask.as_ref(), inner, read)?,
        (None, None) => return None,
    };
    let colors = if takes_colors(l) { line_art_colors(doc, src, &values, inner, read, false) } else { None };
    Some(Worked { id, inner, values: Some(values), colors })
}

/// Writes worked-out weight into its layer's mask: only the pixels that differ, so the rest of
/// the mask (and what the canvas shows of it) stays as it was. Returns where it changed.
fn apply(doc: &mut Document, w: &Worked) -> Rect {
    let colored = apply_colors(doc, w);
    apply_mask(doc, w).union(&colored)
}

/// Writes worked-out colours into a layer that takes the line art's (only the pixels that
/// differ). Returns where they changed.
fn apply_colors(doc: &mut Document, w: &Worked) -> Rect {
    let Some(colors) = &w.colors else { return Rect::EMPTY };
    let Some(l) = doc.layer_mut(w.id) else { return Rect::EMPTY };
    let LayerContent::Raster(surf) = &mut l.content else { return Rect::EMPTY };
    let n = surf.format().channels();
    let old = surf.read_region(w.inner);
    let Some(d) = differ(&old, colors, w.inner, n) else { return Rect::EMPTY };
    let width = w.inner.width() as usize;
    let mut part = Vec::with_capacity(area(d) as usize * n);
    for y in d.y0..d.y1 {
        let row = (y - w.inner.y0) as usize * width;
        part.extend_from_slice(colors.get((row + (d.x0 - w.inner.x0) as usize) * n..(row + (d.x1 - w.inner.x0) as usize) * n).unwrap_or(&[]));
    }
    if part.len() == area(d) as usize * n {
        surf.write_region(d, &part);
        surf.prune();
    }
    d
}

/// Writes a worked-out mask (see [`apply`]).
fn apply_mask(doc: &mut Document, w: &Worked) -> Rect {
    let Some(values) = &w.values else { return Rect::EMPTY };
    let Some(l) = doc.layer_mut(w.id) else { return Rect::EMPTY };
    let fresh = l.mask.is_none();
    let mask = l.mask.get_or_insert_with(LayerMask::hide_all);
    // A new mask (or one of another kind) is replaced; else only what differs is written, the
    // whole page's weight too.
    let r = if fresh || mask.surface.format() != PixelFormat::GRAY8 {
        mask.surface = Surface::with_default(PixelFormat::GRAY8, &[0.0]);
        mask.surface.write_region(w.inner, values);
        w.inner
    } else {
        let old = mask.surface.read_region(w.inner);
        let Some(d) = differ(&old, values, w.inner, 1) else { return Rect::EMPTY };
        let width = w.inner.width() as usize;
        let mut part = Vec::with_capacity(d.width() as usize * d.height() as usize);
        for y in d.y0..d.y1 {
            let row = (y - w.inner.y0) as usize * width;
            part.extend_from_slice(&values[row + (d.x0 - w.inner.x0) as usize..row + (d.x1 - w.inner.x0) as usize]);
        }
        mask.surface.write_region(d, &part);
        d
    };
    mask.surface.prune();
    // The mask changed: Photoshop's rendered pixels no longer match it.
    l.fill_cache = None;
    r
}

/// The bounds of the pixels of `r` where `a` and `b` (row-major over `r`, `n` channels a pixel)
/// differ by more than rounding to 8 bits does; `None` when none do.
fn differ(a: &[f32], b: &[f32], r: Rect, n: usize) -> Option<Rect> {
    let w = r.width() as usize;
    let n = n.max(1);
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, (p, q)) in a.chunks_exact(n).zip(b.chunks_exact(n)).enumerate() {
        if p.iter().zip(q).any(|(p, q)| (p - q).abs() > 0.5 / 255.0) {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x0 != usize::MAX).then(|| Rect::new(r.x0 + x0 as i32, r.y0 + y0 as i32, r.x0 + x1 as i32, r.y0 + y1 as i32))
}

/// The Line Weight and Line Thinning layers that follow a stroke while it is drawn (user request:
/// the second mask should update while a stroke is active, not only once it ends). Each step
/// works out their masks over what was painted since the last on a thread, from a snapshot of the
/// live document (the thinning first, and the weight from the line art it leaves), and writes
/// them in when done, so the brush never waits for it. The commit still makes them again from the
/// finished stroke ([`refresh`]).
pub struct LiveWeight {
    /// The layers the stroke feeds, the Line Thinning ones first, each with whether only its
    /// colours follow the stroke (one on a layer clipped to the line art it takes colours from).
    layers: Vec<(LayerId, bool)>,
    /// Painted since the running job's snapshot.
    pending: Rect,
    job: Option<std::thread::JoinHandle<Vec<Worked>>>,
    /// Everything the live weight changed so far.
    shown: Rect,
}

impl LiveWeight {
    /// For a stroke on `layer` (`second`: on its second mask) in `doc`: `None` when no Line
    /// Weight or Line Thinning layer follows it. A stroke on such a layer's own pixels or mask
    /// gets none: what it paints is what shows.
    pub(crate) fn new(doc: &Document, layer: Option<LayerId>, second: bool) -> Option<Self> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        let layer = layer?;
        let mut layers: Vec<(bool, LayerId, bool)> = doc
            .walk()
            .into_iter()
            .filter_map(|(_, _, l)| {
                let source = l.line_source()?;
                let follows = if l.id == layer { second } else { source == layer };
                // Paint clipped to the line art colours the weight that takes its colours.
                let colors = !follows && !second && takes_colors(l) && clipped_to(doc, source).iter().any(|c| c.id == layer);
                (follows || colors).then_some((l.line_thin.is_none(), l.id, colors))
            })
            .collect();
        // Line Weight follows the thinning the same job makes.
        layers.sort_by_key(|(weight, _, _)| *weight);
        let layers: Vec<(LayerId, bool)> = layers.into_iter().map(|(_, id, colors)| (id, colors)).collect();
        (!layers.is_empty()).then_some(Self { layers, pending: Rect::EMPTY, job: None, shown: Rect::EMPTY })
    }

    /// The stroke changed `r`.
    pub(crate) fn note(&mut self, r: Rect) {
        self.pending = self.pending.union(&r);
    }

    /// Writes a finished job's weight into `doc` and starts the next over what was painted since.
    /// Returns where `doc` changed.
    pub(crate) fn step(&mut self, doc: &mut std::sync::Arc<Document>) -> Rect {
        let mut out = Rect::EMPTY;
        if let Some(job) = self.job.take_if(|j| j.is_finished())
            && let Ok(done) = job.join()
            && !done.is_empty()
        {
            let d = std::sync::Arc::make_mut(doc);
            for w in &done {
                out = out.union(&apply(d, w));
            }
        }
        if self.job.is_none() && !self.pending.is_empty() {
            let (snap, layers) = (doc.clone(), self.layers.clone());
            let r = std::mem::replace(&mut self.pending, Rect::EMPTY);
            let spawned = std::thread::Builder::new()
                .name("line weight (live)".into())
                .spawn(move || {
                    // Each layer works from the ones before it: Line Weight from the thinning.
                    let mut snap = snap;
                    let mut done = Vec::new();
                    for (id, colors_only) in layers {
                        if let Some(w) = work_out(&snap, id, r, colors_only) {
                            apply(std::sync::Arc::make_mut(&mut snap), &w);
                            done.push(w);
                        }
                    }
                    done
                });
            match spawned {
                Ok(job) => self.job = Some(job),
                // No thread: the commit makes the weight.
                Err(_) => self.layers.clear(),
            }
        }
        self.shown = self.shown.union(&out);
        out
    }

    /// Weight is still being worked out, or waits for the next job.
    pub fn busy(&self) -> bool {
        self.job.is_some() || (!self.pending.is_empty() && !self.layers.is_empty())
    }

    /// Everything the live weight changed in the document so far.
    pub fn shown(&self) -> Rect {
        self.shown
    }
}

fn line_weight_of<'a>(doc: &'a Document, id: LayerId, cmd: &str) -> Result<&'a LineWeight> {
    doc.layer(id).ok_or(EngineError::NoLayer(id))?.line_weight.as_deref().ok_or_else(|| bad(cmd, "not a Line Weight layer"))
}

/// The line art's colour: a fill's own, else black.
fn ink_color(src: &Layer, doc: &Document) -> Color {
    match &src.content {
        LayerContent::Fill(Fill::Solid(c)) => *c,
        _ => Color::BLACK.in_mode(doc.mode),
    }
}

fn new_line_weight(s: &mut Session, p: &Value) -> Result<Value> {
    let source = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let src = d.doc.layer(source).ok_or(EngineError::NoLayer(source))?;
    if src.children().is_some() {
        return Err(bad(NEW_ID, "the line art must be a layer, not a group"));
    }
    if src.is_line_work() {
        return Err(bad(NEW_ID, "the line art can't be a Line Weight or Line Thinning layer"));
    }
    let mut settings = merged(&LineWeight { source, ..LineWeight::default() }, p, NEW_ID)?;
    let color = match p.get("color") {
        None | Some(Value::Null) => None,
        Some(v) => Some(crate::solid_fill_cmds::color_param(v, ink_color(src, &d.doc), d.doc.mode)?),
    };
    // A new layer takes the line art's colours (user request), unless given a colour of its own.
    settings.color_from_line_art = match p.get("colorFromLineArt") {
        Some(Value::Bool(b)) => *b,
        _ => color.is_none(),
    };
    let content = content_for(&settings, color.unwrap_or_else(|| ink_color(src, &d.doc)), d.doc.pixel_format());
    let id = s.edit("New Line Weight Layer", |doc, active| {
        let mut l = Layer::new("Line Weight", content);
        l.mask = Some(LayerMask::hide_all());
        l.line_weight = Some(Box::new(settings));
        let id = insert_new(doc, Some(source), l, Place::Below);
        *active = Some(id);
        Ok(id)
    })?;
    Ok(json!({ "layer": id.0 }))
}

/// A Line Weight layer's content: pixels for the line art's colours (made with its mask), else a
/// Solid Color fill of `color`.
fn content_for(s: &LineWeight, color: Color, format: PixelFormat) -> LayerContent {
    if s.color_from_line_art { LayerContent::Raster(Surface::new(format)) } else { LayerContent::Fill(Fill::Solid(color)) }
}

fn set_line_weight(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let now = line_weight_of(&d.doc, id, SET_ID)?;
    let mut next = merged(now, p, SET_ID)?;
    if let Some(v) = p.get("source").filter(|v| !v.is_null()) {
        let src = crate::commands::explicit_layer(s, &json!({ "layer": v }))?.ok_or_else(|| bad(SET_ID, "`source` must name a layer"))?;
        let l = d.doc.layer(src).ok_or(EngineError::NoLayer(src))?;
        if src == id || l.children().is_some() || l.is_line_work() {
            return Err(bad(SET_ID, "`source` must be a line art layer other than this one"));
        }
        next.source = src;
    }
    if &next != now {
        let recolor = next.color_from_line_art != now.color_from_line_art;
        s.edit("Line Weight", |doc, _| {
            // Turned on, the layer holds the line art's colours as pixels (made with its mask);
            // off, it is a fill of the line art's colour again.
            let content = recolor.then(|| {
                let color = doc.layer(next.source).map_or_else(|| Color::BLACK.in_mode(doc.mode), |src| ink_color(src, doc));
                content_for(&next, color, doc.pixel_format())
            });
            let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
            if let Some(content) = content {
                l.content = content;
                l.fill_cache = None;
            }
            l.line_weight = Some(Box::new(next.clone()));
            Ok(())
        })?;
    }
    Ok(json!({ "lineWeight": serde_json::to_value(&next).map_err(|e| EngineError::Other(e.to_string()))? }))
}

/// Keeps the selection (the flats) in an alpha channel as the area the layer's outer outline goes
/// round, and turns the outline on if it was off.
fn outline_from_selection(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let mut next = line_weight_of(&d.doc, id, OUTLINE_ID)?.clone();
    let Some(sel) = d.doc.selection.as_ref() else {
        return Err(bad(OUTLINE_ID, "select the flats (what the outline goes round) first"));
    };
    let area = d.doc.bounds();
    let values: Vec<f32> = photocraft_algo::selection::mask_from_surface(Some(sel), area).into_iter().map(|v| v.clamp(0.0, 1.0)).collect();
    // The layer's own channel again, else a new one.
    let name = next
        .outline_area
        .clone()
        .filter(|n| d.doc.channels.iter().any(|c| &c.name == n))
        .unwrap_or_else(|| crate::channel_cmds::next_alpha_name(&d.doc, "Line Weight Outline"));
    next.outline_area = Some(name.clone());
    if next.outline <= 0.0 {
        next.outline = FIRST_OUTLINE;
    }
    s.edit("Line Weight Outline", |doc, _| {
        let mut surf = Surface::new(crate::channel_cmds::channel_format(doc));
        surf.write_region(area, &values);
        surf.prune();
        match doc.channels.iter_mut().find(|c| c.name == name) {
            Some(c) => c.surface = surf,
            None => doc.channels.push(photocraft_doc::AlphaChannel::new(name.clone(), surf)),
        }
        doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?.line_weight = Some(Box::new(next.clone()));
        Ok(())
    })?;
    Ok(json!({ "channel": name, "lineWeight": serde_json::to_value(&next).map_err(|e| EngineError::Other(e.to_string()))? }))
}

fn unlink(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    line_weight_of(&d.doc, id, UNLINK_ID)?;
    s.edit("Unlink Line Weight", |doc, _| {
        doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?.line_weight = None;
        Ok(())
    })?;
    Ok(json!({ "layer": id.0 }))
}

fn detection(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let settings = line_weight_of(&d.doc, id, DETECTION_ID)?.clone();
    let src = d.doc.layer(settings.source).ok_or_else(|| bad(DETECTION_ID, "the line art layer is gone"))?;
    let page = d.doc.bounds();
    if area(page) > MAX_PIXELS {
        return Err(bad(DETECTION_ID, "the page is too large"));
    }
    let alpha = ink(&d.doc, src, page).ok_or_else(|| bad(DETECTION_ID, "the line art can't be read"))?;
    let (w, h) = (page.width() as usize, page.height() as usize);
    let classes = lw::line_weight_classes(&alpha, w, h, &options(&settings)).ok_or_else(|| bad(DETECTION_ID, "nothing to show"))?;
    let format = d.doc.pixel_format();
    let n = format.channels();
    let mut data = vec![0f32; w * h * n];
    for (px, out) in classes.iter().zip(data.chunks_exact_mut(n)) {
        let rgba = px.map(|v| f32::from(v) / 255.0);
        photocraft_raster::from_rgba_into(&format, rgba, out);
    }
    let layer = s.edit("Line Weight Detection", |doc, active| {
        let mut l = Layer::raster("Line Weight detection", format);
        crate::pixels_mut(&mut l)?.write_region(page, &data);
        if let Some(surf) = l.surface_mut() {
            surf.prune();
        }
        let new = insert_new(doc, Some(id), l, Place::Above);
        *active = Some(new);
        Ok(new)
    })?;
    Ok(json!({ "layer": layer.0 }))
}

pub(crate) fn has_line_art(s: &Session) -> std::result::Result<(), String> {
    let l = crate::active_layer_of(s)?;
    if l.children().is_some() {
        return Err("select the line art layer".into());
    }
    if l.is_line_work() {
        return Err("select the line art layer, not a Line Weight or Line Thinning layer".into());
    }
    Ok(())
}

fn is_line_weight(s: &Session) -> std::result::Result<(), String> {
    if crate::active_layer_of(s)?.line_weight.is_some() { Ok(()) } else { Err("select a Line Weight layer".into()) }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: NEW_ID,
            label: "Line Weight…",
            menu: &["Layer", "New Fill Layer"],
            shortcut: None,
            params: const_format_params::NEW,
            enabled: has_line_art,
            run: new_line_weight,
            journal: true,
        },
        CommandSpec {
            id: SET_ID,
            label: "Line Weight Settings",
            menu: &[],
            shortcut: None,
            params: const_format_params::SET,
            enabled: is_line_weight,
            run: set_line_weight,
            journal: true,
        },
        CommandSpec {
            id: UNLINK_ID,
            label: "Unlink Line Weight",
            menu: &[],
            shortcut: None,
            params: r#"{"layer":id?=active (a Line Weight layer)} → {"layer":id} (keeps the fill and its mask as an ordinary layer to paint on)"#,
            enabled: is_line_weight,
            run: unlink,
            journal: true,
        },
        CommandSpec {
            id: OUTLINE_ID,
            label: "Line Weight Outline from Selection",
            menu: &[],
            shortcut: None,
            params: r#"{"layer":id?=active (a Line Weight layer)} → {"channel":"name","lineWeight":{…}} (the selection, the flats, kept in an alpha channel as what the outer outline goes round; turns the outline on at 3 px if it was off)"#,
            enabled: is_line_weight,
            run: outline_from_selection,
            journal: true,
        },
        CommandSpec {
            id: DETECTION_ID,
            label: "Show Line Weight Detection",
            menu: &[],
            shortcut: None,
            params: r#"{"layer":id?=active (a Line Weight layer)} → {"layer":id} (a new layer above it: lines green, hatching blue, cross-hatching cyan, tone yellow, solid grey, too thin purple; joins red, filled corners orange, kept points magenta)"#,
            enabled: is_line_weight,
            run: detection,
            journal: true,
        },
    ]
}

/// The params docs (`concat!` takes literals only, so the settings list is written out in both).
mod const_format_params {
    pub const NEW: &str = concat!(
        r##"{"layer":id?=active (the line art: a pixel layer, or a fill layer whose mask holds it),"color":"#rrggbb"? (= the line art's fill colour, else black),"##,
        r#""strength":0..4=1,"maxAdd":0..64=3 (px, never more than ¾ of a line's width),"joins":0..1=0.8,"joinReach":1..500=24 (px),"sharpAngle":0..180=60 (° corners sharper keep their points),"curves":0..1=0.5 (round bends only),"smoothing":0..1=0.5,"straight":0..1=0.1,"curveSide":"both|outward|inward"="inward","grow":"both|outward|inward"="both","endKeep":0..500=10 (px),"skipHatching":bool=true,"hatchingSensitivity":0..1=0.5,"skipCrossHatching":bool=true,"skipTone":bool=true,"skipSolid":bool=true,"solidWidth":2..200=18 (px),"minWidth":0..50=0 (px),"outline":0..64=0 (px on the outer outline's outer side, round outlineArea),"outlineInward":0..1=0.5 (how much lines leaving it start with),"outlineReach":1..500=30 (px they fade over),"outlineArea":"alpha channel name"|null (the flats; see layer.lineWeight.outlineFromSelection),"outlineEnabled":bool=true,"outlineTaper":0..500=12 (px into ends and points),"outlineLight":-360..360=120 (° the light comes from),"outlineShade":0..1=0 (heavier away from the light),"outlineVary":0..1=0 (swells along it),"outlineVaryLength":4..2000=80 (px),"pointTaper":0..500=0 (px weight fades over before a sharp point),"colorFromLineArt":bool=true unless "color" is given (the weight takes the line art's colours: each added pixel the nearest line's, with the layers clipped to the line art over it)"#,
        r#"} → {"layer":id} (a layer under the line art whose mask is the added weight, made again when the line art, the layers clipped to it or the settings change: pixels of the line art's colours, or with colorFromLineArt false a Solid Color fill)"#
    );
    pub const SET: &str = concat!(
        r#"{"layer":id?=active (a Line Weight layer),"source":id? (another line art layer),"#,
        r#""strength":0..4=1,"maxAdd":0..64=3 (px, never more than ¾ of a line's width),"joins":0..1=0.8,"joinReach":1..500=24 (px),"sharpAngle":0..180=60 (° corners sharper keep their points),"curves":0..1=0.5 (round bends only),"smoothing":0..1=0.5,"straight":0..1=0.1,"curveSide":"both|outward|inward"="inward","grow":"both|outward|inward"="both","endKeep":0..500=10 (px),"skipHatching":bool=true,"hatchingSensitivity":0..1=0.5,"skipCrossHatching":bool=true,"skipTone":bool=true,"skipSolid":bool=true,"solidWidth":2..200=18 (px),"minWidth":0..50=0 (px),"outline":0..64=0 (px on the outer outline's outer side, round outlineArea),"outlineInward":0..1=0.5 (how much lines leaving it start with),"outlineReach":1..500=30 (px they fade over),"outlineArea":"alpha channel name"|null (the flats; see layer.lineWeight.outlineFromSelection),"outlineEnabled":bool=true,"outlineTaper":0..500=12 (px into ends and points),"outlineLight":-360..360=120 (° the light comes from),"outlineShade":0..1=0 (heavier away from the light),"outlineVary":0..1=0 (swells along it),"outlineVaryLength":4..2000=80 (px),"pointTaper":0..500=0 (px weight fades over before a sharp point),"colorFromLineArt":bool (on: pixels of the line art's colours; off: a fill of its colour)"#,
        r#" (only those given change; pass "coalesce" to make a slider drag one step)} → {"lineWeight":{…all settings}}"#
    );
}

#[cfg(test)]
mod tests;
