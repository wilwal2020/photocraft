//! Layer › Make Flat Colors (user request, 2026-12-09): Nano Banana 3 draws the page's flat
//! colours without its lines, and each colour becomes a group with a masked Color Fill layer under
//! the line art, the way the user lays out their own files.

use std::sync::Arc;

use photocraft_algo::flats::{Fit, Flat, Mix};
use photocraft_color::convert::{linear_to_srgb, srgb_to_linear};
use photocraft_color::{BlendMode, Color, ColorMode, SampleType};
use photocraft_doc::{Document, Fill, Layer, LayerContent, LayerMask, Locks};
use photocraft_geom::Rect;
use photocraft_ml::MlError;
use photocraft_ml::gemini::flats::Flats;
use photocraft_raster::{Interrupt, Surface};
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::timings::{Step, Times};
use crate::{EngineError, Result, Session, allocation};

pub const MAKE_FLAT_COLORS: &str = "layer.makeFlatColors";
pub const MERGE_FLAT_COLORS: &str = "layer.mergeFlatColors";

const LABEL: &str = "Make Flat Colors";
/// The group the flats go in. A visible one from an earlier run is hidden by the next.
const GROUP: &str = "Flat Colors";
/// Largest area, in pixels.
const MAX_PIXELS: u64 = 64 << 20;
/// Rows composited at a time.
const BAND: i32 = 512;
/// Colours this close (ΔE) are one thing: natural ones lie closer together (pale skin, a cream cape).
const ALIKE_DISTINCT: f32 = 8.0;
const ALIKE_NATURAL: f32 = 5.0;
/// Touching colours this close (ΔE) are shades of one thing if they have one hue, when they are
/// asked to be distinct (a jacket's folds in blues 18 apart).
const KIN_DISTINCT: f32 = 20.0;
/// With Distinct colours, every flat's colour at least this far (ΔE) from every other's (user
/// request, 2026-12-11: each colour unique). Enough to tell apart; at 20 a third of the colours on a
/// crowded page were no longer the model's (2026-12-13).
const UNIQUE_DISTINCT: f32 = 12.0;
/// How far (pixels) a flat reaches under the flats above it, unless asked otherwise (user request,
/// 2026-12-10: only near itself). Kept on the group, for Merge Flat Colors.
const REACH: usize = 50;
const REACH_ROLE: &str = "flatColors:reach:";

/// The reach a Flat Colors group was made with.
fn reach_of(group: &Layer) -> usize {
    photocraft_doc::lighting::role_of(group.xmp.as_deref()).and_then(|r| r.strip_prefix(REACH_ROLE)).and_then(|n| n.parse().ok()).unwrap_or(REACH)
}

type Ask = dyn Fn(Vec<f32>, (u32, u32), bool, &str, &Interrupt) -> std::result::Result<Flats, MlError> + Send;
/// The second look (`review`): the page, the first answer, natural, the user's notes.
type Look = dyn Fn(Vec<f32>, (u32, u32), &Flats, bool, &str, &Interrupt) -> std::result::Result<Flats, MlError> + Send;

fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: MAKE_FLAT_COLORS.into(), msg: msg.into() }
}

/// Where the flats go among the document's top layers (`at`), and the line art's layer when it is
/// an opaque page, which is set to Multiply over them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Place {
    at: usize,
    page: Option<usize>,
}

fn earlier(l: &Layer) -> bool {
    l.is_group() && l.visible && l.name.starts_with(GROUP)
}

/// Only the top layers `keep` says yes to.
fn only(doc: &Document, keep: impl Fn(usize) -> bool) -> Document {
    let mut d = doc.clone();
    for (i, l) in d.layers.iter_mut().enumerate() {
        l.visible &= keep(i);
    }
    d
}

/// The topmost opaque layer decides: blank paper, or finished colours with line art above, stay
/// beneath the flats; anything else is the page itself. Without one the line art is on
/// transparency and the flats go to the bottom.
fn place(doc: &Document) -> Place {
    let canvas = doc.bounds();
    let shown = |i: usize, l: &Layer| l.visible && !earlier(l) && !l.clipped && doc.layers.get(i).is_some();
    for (i, l) in doc.layers.iter().enumerate().rev() {
        if !shown(i, l) || matches!(l.content, LayerContent::Adjustment(_)) {
            continue;
        }
        let mut next = i + 1;
        while doc.layers.get(next).is_some_and(|l| l.clipped) {
            next += 1;
        }
        let alone = only(doc, |k| (i..next).contains(&k));
        let (mut n, mut open, mut coloured) = (0usize, 0usize, 0usize);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        let step = (canvas.height() / 48).max(1) as usize;
        for y in (canvas.y0..canvas.y1).step_by(step) {
            for px in &photocraft_compose::render(&alone, Rect::new(canvas.x0, y, canvas.x1, y + 1)).px {
                n += 1;
                open += usize::from(px[3] < 0.99);
                let c = [px[0], px[1], px[2]];
                let (a, b) = (c.iter().copied().fold(f32::MAX, f32::min), c.iter().copied().fold(f32::MIN, f32::max));
                coloured += usize::from(b - a > 0.12);
                for k in 0..3 {
                    (lo[k], hi[k]) = (lo[k].min(c[k]), hi[k].max(c[k]));
                }
            }
        }
        if open * 100 > n {
            continue;
        }
        let blank = (0..3).all(|k| hi[k] - lo[k] < 0.02);
        let lines_above = doc.layers.iter().enumerate().skip(next).any(|(k, l)| shown(k, l) && !matches!(l.content, LayerContent::Adjustment(_)));
        if (blank && lines_above) || (coloured * 50 > n && lines_above) {
            // Above an earlier run's flats too, so the new ones aren't beneath them.
            while doc.layers.get(next).is_some_and(|l| l.is_group() && l.name.starts_with(GROUP)) {
                next += 1;
            }
            return Place { at: next, page: None };
        }
        return Place { at: i, page: Some(i) };
    }
    let old = doc.layers.iter().take_while(|l| l.is_group() && l.name.starts_with(GROUP)).count();
    Place { at: old, page: None }
}

/// The line art over white, interleaved sRGB.
fn picture(doc: &Document, place: Place, area: Rect, ctx: &crate::jobs::JobCtx) -> Result<Vec<f32>> {
    let seen = only(doc, |i| place.page.is_none_or(|p| i >= p) && !doc.layers.get(i).is_some_and(earlier));
    let linear = doc.depth == SampleType::F32;
    let mut rgb = allocation::capacity(3 * area.width() as usize * area.height() as usize, "the flat colors")?;
    for y in (area.y0..area.y1).step_by(BAND as usize) {
        ctx.check()?;
        for px in &photocraft_compose::render(&seen, Rect::new(area.x0, y, area.x1, (y + BAND).min(area.y1))).px {
            let a = px[3].clamp(0.0, 1.0);
            rgb.extend([0, 1, 2].map(|c| {
                let v = if linear { linear_to_srgb(px[c].max(0.0)) } else { px[c] };
                v.clamp(0.0, 1.0) * a + 1.0 - a
            }));
        }
    }
    Ok(rgb)
}

/// A flat as the user makes them: a group with a masked Color Fill.
fn mask(flat: &Flat, area: Rect, selection: Option<&Surface>, depth: SampleType) -> Result<LayerMask> {
    let [x, y, w, h] = flat.rect.map(|v| v as i32);
    let rect = Rect::new(area.x0 + x, area.y0 + y, area.x0 + x + w, area.y0 + y + h);
    let mut v: Vec<f32> = flat.mask.iter().map(|v| f32::from(*v) / 255.0).collect();
    if let Some(sel) = selection {
        let mut chosen = Vec::new();
        sel.read_region_into(rect, &mut chosen);
        for (v, s) in v.iter_mut().zip(chosen.chunks_exact(sel.channels().max(1))) {
            *v *= s.first().copied().unwrap_or(0.0).clamp(0.0, 1.0);
        }
    }
    let mut mask = LayerMask::hide_all();
    mask.surface = mask.surface.try_convert(mask.surface.format().with_sample(depth))?;
    mask.surface.write_region(rect, &v);
    Ok(mask)
}

/// Name of the layer with every flat's colour on it (`keepLayer`, user request, 2026-12-11: keep
/// the one layer with all the colours, before they turn into groups).
const ONE_LAYER: &str = "All Flat Colors";

/// The picture the model drew (`drawn`, as it came, before any separating; user request,
/// 2026-12-11: "the direct generated result"), scaled onto the page: a pixel layer `area` large,
/// cut to the selection like the masks.
fn one_layer(drawn: &Flats, area: Rect, selection: Option<&Surface>, doc: &Document, ctx: &crate::jobs::JobCtx) -> Result<Layer> {
    let (w, h) = (area.width() as usize, area.height() as usize);
    let (pw, ph) = drawn.size;
    if pw == 0 || ph == 0 || drawn.rgb.len() != 3 * pw * ph {
        return Err(bad("Make Flat Colors failed: the model's picture doesn't match its size"));
    }
    let mut px = allocation::capacity(4 * w * h, "the flat colors layer")?;
    // Bilinear, at each page pixel's centre on the picture.
    let at = |x: usize, y: usize| -> [f32; 3] {
        let fx = (x as f64 * drawn.scale + drawn.dx).clamp(0.0, (pw - 1) as f64);
        let fy = (y as f64 * drawn.scale + drawn.dy).clamp(0.0, (ph - 1) as f64);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(pw - 1), (y0 + 1).min(ph - 1));
        let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
        let c = |x: usize, y: usize, k: usize| drawn.rgb.get(3 * (y * pw + x) + k).copied().unwrap_or(1.0);
        [0, 1, 2].map(|k| {
            let top = c(x0, y0, k) * (1.0 - tx) + c(x1, y0, k) * tx;
            let bottom = c(x0, y1, k) * (1.0 - tx) + c(x1, y1, k) * tx;
            (top * (1.0 - ty) + bottom * ty).clamp(0.0, 1.0)
        })
    };
    for y in 0..h {
        if y % 256 == 0 {
            ctx.check()?;
        }
        for x in 0..w {
            let [r, g, b] = at(x, y);
            px.extend([r, g, b, 1.0]);
        }
    }
    if let Some(sel) = selection {
        let mut chosen = Vec::new();
        sel.read_region_into(area, &mut chosen);
        for (o, s) in px.as_chunks_mut::<4>().0.iter_mut().zip(chosen.chunks_exact(sel.channels().max(1))) {
            o[3] *= s.first().copied().unwrap_or(0.0).clamp(0.0, 1.0);
        }
    }
    if doc.depth == SampleType::F32 {
        for o in px.as_chunks_mut::<4>().0 {
            for v in &mut o[..3] {
                *v = srgb_to_linear(*v);
            }
        }
    }
    let format = doc.pixel_format();
    let mut layer = Layer::raster(ONE_LAYER, format);
    if let LayerContent::Raster(surface) = &mut layer.content {
        if format.channels() != 4 {
            return Err(bad("Make Flat Colors works on RGB images"));
        }
        surface.write_region(area, &px);
    }
    Ok(layer)
}

fn make_flat_colors(s: &mut Session, p: &Value) -> Result<Value> {
    photocraft_ml::gemini::availability().map_err(|e| bad(e.to_string()))?;
    make_reviewed(
        s,
        p,
        Box::new(photocraft_ml::gemini::flats::flats),
        Box::new(photocraft_ml::gemini::flats::review),
    )
}

#[cfg(test)]
fn make_with(s: &mut Session, p: &Value, ask: Box<Ask>) -> Result<Value> {
    make_reviewed(s, p, ask, Box::new(|_, _, _, _, _, _| Err(MlError::Unsupported)))
}

/// Make Flat Colors with `ask` for the picture and `look` for the second look at it (`review`;
/// user request, 2026-12-11: less cleanup).
fn make_reviewed(s: &mut Session, p: &Value, ask: Box<Ask>, look: Box<Look>) -> Result<Value> {
    enabled(s).map_err(bad)?;
    let natural = match p.get("colors").and_then(Value::as_str).unwrap_or("distinct") {
        "distinct" => false,
        "natural" => true,
        other => return Err(bad(format!("`colors` is distinct or natural, not {other}"))),
    };
    let extra = p.get("prompt").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let review = match p.get("review") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("`review` is true or false"))?,
    };
    let keep_layer = match p.get("keepLayer") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("`keepLayer` is true or false"))?,
    };
    let reach = match p.get("reach") {
        None | Some(Value::Null) => REACH,
        Some(v) => v.as_f64().filter(|v| *v >= 0.0 && v.is_finite()).map(|v| v.round().min(100_000.0) as usize).ok_or_else(|| bad("`reach` is a number of pixels, 0 or more"))?,
    };
    let doc = Arc::clone(&s.active().ok_or(EngineError::NoDocument)?.doc);
    let area = doc.selection.as_ref().map_or(doc.bounds(), |sel| sel.content_bounds().intersect(&doc.bounds()));
    if area.is_empty() {
        return Err(bad("the selection is outside the canvas"));
    }
    if u64::from(area.width()) * u64::from(area.height()) > MAX_PIXELS {
        return Err(bad("the picture is too large (at most 67 megapixels): select a part of it"));
    }
    let of = (area.width(), area.height());
    let ask_step = |what| Step::request(what, photocraft_ml::gemini::Version::V3.name(), of, &extra);
    let mut steps = vec![Step::local("flats.look", "", of), ask_step("flats")];
    steps.extend(review.then(|| ask_step("flats.review")));
    steps.push(Step::local("flats.fit", "", of));
    let plan = Times::of(s).plan(steps);
    crate::jobs::run(
        s,
        LABEL,
        true,
        move |ctx| {
            ctx.plan(plan);
            ctx.begin("flats.look", LABEL);
            let place = place(&doc);
            let rgb = picture(&doc, place, area, ctx)?;
            let (w, h) = (area.width(), area.height());
            let ink: Vec<u8> =
                rgb.as_chunks::<3>().0.iter().map(|c| ((1.0 - (0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2])).clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            if ink.iter().all(|v| *v < 32) {
                return Err(bad("there is no line art to color: show its layer first"));
            }
            let failed = |e| match e {
                MlError::Cancelled => EngineError::Cancelled,
                e => bad(format!("Make Flat Colors failed: {e}")),
            };
            let page = if review { Some(rgb.clone()) } else { None };
            let mut drawn = ctx.timed("flats", "Nano Banana 3 is coloring the page…", |ctl| ask(rgb, (w, h), natural, &extra, ctl)).map_err(failed)?;
            // A second look corrects the first picture; should it fail, the first one (already
            // paid for) is used.
            if let Some(page) = page {
                match ctx.timed("flats.review", "Nano Banana 3 is checking its colors…", |ctl| look(page, (w, h), &drawn, natural, &extra, ctl)) {
                    Ok(better) => drawn = better,
                    Err(MlError::Cancelled) => return Err(EngineError::Cancelled),
                    // Logged where it was asked (`[ml] flat colours, second look`).
                    Err(_) => {}
                }
            }
            ctx.begin("flats.fit", "Fitting the colors to the lines…");
            let fit = Fit { scale: drawn.scale, dx: drawn.dx, dy: drawn.dy };
            let (alike, kin) = if natural { (ALIKE_NATURAL, 0.0) } else { (ALIKE_DISTINCT, KIN_DISTINCT) };
            let mut flats = photocraft_algo::flats::separate(&drawn.rgb, drawn.size, fit, &ink, (w as usize, h as usize), alike, kin, Some(reach), &|| ctx.cancelled())
                .ok_or(EngineError::Cancelled)?;
            if !natural {
                photocraft_algo::flats::unique_colours(&mut flats, UNIQUE_DISTINCT);
            }
            if flats.is_empty() {
                return Err(bad("Make Flat Colors failed: there were no solid shapes in the model's picture"));
            }
            let mut made = Vec::with_capacity(flats.len());
            for flat in &flats {
                ctx.check()?;
                made.push((flat.rgb, mask(flat, area, doc.selection.as_ref(), doc.depth)?));
            }
            let one = if keep_layer {
                let mut l = one_layer(&drawn, area, doc.selection.as_ref(), &doc, ctx)?;
                // Hidden: the groups show the colours; it is there to compare and pick from.
                l.visible = false;
                Some(l)
            } else {
                None
            };
            Ok((place, made, one))
        },
        move |s, (place, made, one)| {
            let count = made.len();
            let id = s.edit(LABEL, |doc, active| {
                for l in doc.layers.iter_mut().filter(|l| earlier(l)) {
                    l.visible = false;
                }
                if let Some(page) = place.page {
                    let background = doc.background().is_some() && page == 0;
                    let name = doc.next_layer_name("Layer");
                    if let Some(l) = doc.layers.get_mut(page) {
                        if background {
                            l.name = name;
                            l.locks = Locks::default();
                        }
                        if matches!(l.blend, BlendMode::Normal | BlendMode::PassThrough) {
                            l.blend = BlendMode::Multiply;
                        }
                    }
                }
                let name = if doc.layers.iter().any(|l| l.name == GROUP) { doc.next_layer_name(GROUP) } else { GROUP.into() };
                let mut outer = Layer::group(name, Vec::new());
                outer.xmp = Some(photocraft_doc::lighting::role_xmp(&format!("{REACH_ROLE}{reach}")).into());
                let (id, at) = (outer.id, place.at.min(doc.layers.len()));
                if let (Some(one), Some(children)) = (one, outer.children_mut()) {
                    children.push(one);
                }
                doc.layers.insert(at, outer);
                for (c, mask) in made {
                    let fill = Fill::Solid(Color::rgb(c[0], c[1], c[2])).in_mode(doc.mode);
                    let mut l = Layer::new(doc.next_layer_name("Color Fill"), LayerContent::Fill(fill));
                    l.mask = Some(mask);
                    let mut group = Layer::group(doc.next_layer_name("Group"), vec![l]);
                    if let LayerContent::Group(g) = &mut group.content {
                        g.expanded = false;
                    }
                    if let Some(children) = doc.layers.get_mut(at).and_then(Layer::children_mut) {
                        children.push(group);
                    }
                }
                *active = Some(id);
                Ok(id)
            })?;
            // The device makes the shell count what Google billed.
            Ok(json!({"layer": id.0, "colors": count, "device": photocraft_ml::Device::Google.name()}))
        },
    )
}

fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.doc.mode == ColorMode::Rgb { Ok(()) } else { Err("Make Flat Colors works on RGB images: use Image › Mode › RGB Color first".into()) }
}

/// The masked Color Fill a selected layer stands for: itself, or the one in a flat's group.
fn fill_of(l: &Layer) -> Option<photocraft_doc::LayerId> {
    let is_flat = |l: &Layer| matches!(l.content, LayerContent::Fill(Fill::Solid(_))) && l.mask.is_some();
    if is_flat(l) {
        return Some(l.id);
    }
    let mine: Vec<&Layer> = l.children()?.iter().filter(|c| !c.clipped).collect();
    match mine[..] {
        [one] if is_flat(one) => Some(one.id),
        _ => None,
    }
}

/// Layer `id` as a flat: (the flat, its Color Fill). A Color Fill alone in a flat's group stands
/// for the group (user request, 2026-12-10: Ctrl+Shift-clicking the fill layers on the canvas
/// selects them, not their groups).
fn flat_of(doc: &photocraft_doc::Document, id: photocraft_doc::LayerId) -> Option<(photocraft_doc::LayerId, photocraft_doc::LayerId)> {
    let fill = fill_of(doc.layer(id)?)?;
    let mut path = doc.path_of(id)?;
    if fill == id && path.len() > 1 {
        path.pop();
        if let Some(g) = doc.layer_at(&path).filter(|g| fill_of(g) == Some(fill)) {
            return Some((g.id, fill));
        }
    }
    Some((id, fill))
}

/// The selected flats, bottom first: (the flat, its Color Fill), each once.
fn selected_flats(s: &Session) -> Vec<(photocraft_doc::LayerId, photocraft_doc::LayerId)> {
    let Some(d) = s.active() else { return Vec::new() };
    let mut v: Vec<_> = Vec::new();
    for f in d.selected_layers().into_iter().filter_map(|id| flat_of(&d.doc, id)) {
        if !v.contains(&f) {
            v.push(f);
        }
    }
    v
}

/// `f` with the canvas index and value of every pixel of `mask` inside `canvas` that may be drawn
/// on: where no tile is, a mask that hides is blank, and a blank pixel neither shows a flat nor
/// mixes with one, so only its tiles are read (2026-12-18: reading every flat over the whole page
/// was half of a merge's second).
fn for_drawn(mask: &Surface, canvas: Rect, v: &mut Vec<f32>, mut f: impl FnMut(usize, f32)) {
    let blank = mask.default_pixel().first().is_none_or(|d| *d <= 0.0);
    let area = if blank { mask.tile_bounds().intersect(&canvas) } else { canvas };
    if area.is_empty() {
        return;
    }
    mask.read_region_into(area, v);
    let (ch, aw, w) = (mask.channels().max(1), area.width() as usize, canvas.width() as usize);
    let (dx, dy) = ((area.x0 - canvas.x0) as usize, (area.y0 - canvas.y0) as usize);
    for (i, px) in v.chunks_exact(ch).enumerate().take(aw * area.height() as usize) {
        f((dy + i / aw) * w + dx + i % aw, px.first().copied().unwrap_or(0.0));
    }
}

fn enabled_merge(s: &Session) -> std::result::Result<(), String> {
    if selected_flats(s).len() >= 2 { Ok(()) } else { Err("select two or more flat colors (their groups or Color Fill layers)".into()) }
}

/// Layer › Merge Flat Colors (user request, 2026-12-09): the selected flats are one thing. The
/// bottom one keeps its colour and name and takes all their areas; the others go. With a
/// selection on the canvas (user request, 2026-12-11), only their parts inside it join the flat
/// the selection takes least of (the one it leaves out, else the bottom one); the rest of each
/// stays as it was, and only a flat left with nothing goes.
fn merge_flat_colors(s: &mut Session, p: &Value) -> Result<Value> {
    let bad = |m: &str| EngineError::BadParams { cmd: MERGE_FLAT_COLORS.into(), msg: m.into() };
    let flats: Vec<_> = match p.get("layers").and_then(Value::as_array) {
        Some(ids) => {
            let d = s.active().ok_or(EngineError::NoDocument)?;
            let mut v: Vec<_> = ids
                .iter()
                .filter_map(Value::as_u64)
                .map(photocraft_doc::LayerId)
                .filter_map(|id| flat_of(&d.doc, id))
                .collect();
            v.dedup();
            // Bottom first, as the selection is.
            let order: Vec<_> = d.doc.walk().into_iter().map(|(_, _, l)| l.id).collect();
            v.sort_by_key(|(id, _)| order.iter().position(|o| o == id));
            v
        }
        None => selected_flats(s),
    };
    if flats.len() < 2 {
        return Err(bad("select two or more flat colors (their groups or Color Fill layers)"));
    }
    let keep = flats[0].0;
    let (mut merged_away, mut into) = (0, keep);
    s.edit("Merge Flat Colors", |doc, active| {
        // The flats of the group they are in, bottom first.
        let parent = |id| doc.path_of(id).map(|mut p| {
            p.pop();
            p
        });
        let home = parent(keep);
        if home.is_none() || flats.iter().any(|(id, _)| parent(*id) != home) {
            return Err(bad("the flat colors to merge must be in one group"));
        }
        let (mut siblings, mut group): (&[Layer], Option<&Layer>) = (&doc.layers, None);
        for i in home.unwrap_or_default() {
            group = siblings.get(i);
            siblings = group.and_then(Layer::children).ok_or(EngineError::NoLayer(keep))?;
        }
        let reach = group.map_or(REACH, reach_of);
        let stack: Vec<(photocraft_doc::LayerId, photocraft_doc::LayerId)> = siblings.iter().filter_map(|l| Some((l.id, fill_of(l)?))).collect();
        let merged = |id: photocraft_doc::LayerId| flats.iter().any(|(m, _)| *m == id);
        let canvas = doc.bounds();
        let (w, h) = (canvas.width() as usize, canvas.height() as usize);
        // Where they merge: everywhere, or the selected part of the canvas.
        let mut v = Vec::new();
        let chosen: Option<Vec<bool>> = doc.selection.as_ref().map(|sel| {
            sel.read_region_into(canvas, &mut v);
            v.chunks_exact(sel.channels().max(1)).take(w * h).map(|p| p.first().copied().unwrap_or(0.0) >= 0.5).collect()
        });
        // With a selection, the selected parts take the colour of the flat the selection takes
        // least of (user report, 2026-12-11: a part of a collar selected, to be the colour of
        // scissors above it, didn't change): the one left out of it, else the bottom one.
        let keep = match &chosen {
            None => keep,
            Some(c) => {
                let mut best = (f64::INFINITY, keep);
                for (id, fill) in &flats {
                    let Some(m) = doc.layer(*fill).and_then(|l| l.mask.as_ref()) else { continue };
                    let (mut all, mut inside) = (0u64, 0u64);
                    for_drawn(&m.surface, canvas, &mut v, |k, px| {
                        if px >= 0.5 {
                            all += 1;
                            inside += u64::from(c.get(k).copied().unwrap_or(false));
                        }
                    });
                    let share = if all == 0 { 1.0 } else { inside as f64 / all as f64 };
                    if share < best.0 {
                        best = (share, *id);
                    }
                }
                best.1
            }
        };
        // What is seen where: the topmost flat covering a pixel at least half. The merged ones
        // are one, at the bottom one's place (in the selection only, with one).
        let kept: Vec<_> = stack.iter().filter(|(id, _)| *id == keep || !merged(*id) || chosen.is_some()).copied().collect();
        let rank = |id| kept.iter().position(|(k, _)| *k == id).and_then(|r| u16::try_from(r).ok());
        let mut seen = vec![u16::MAX; w * h];
        let mut mixes = vec![Mix::WHOLE; w * h];
        // Bottom first: (its rank, the bottom one's, whether it joins it, its mask).
        let layers: Vec<(u16, u16, bool, &Surface)> = stack
            .iter()
            .filter_map(|(id, fill)| {
                let joins = merged(*id) && *id != keep;
                let own = rank(if joins && chosen.is_none() { keep } else { *id })?;
                Some((own, rank(keep)?, joins, &doc.layer(*fill)?.mask.as_ref()?.surface))
            })
            .collect();
        // Bands of rows at once, each through every flat bottom first (2026-12-18: a second on the
        // user's page, one flat after another over the whole of it).
        {
            use rayon::prelude::*;
            const ROWS: usize = 32;
            let band_px = ROWS * w.max(1);
            seen.par_chunks_mut(band_px).zip(mixes.par_chunks_mut(band_px)).enumerate().for_each(|(b, (seen, mixes))| {
                let y0 = canvas.y0 + (b * ROWS) as i32;
                let band = Rect::new(canvas.x0, y0, canvas.x1, y0 + (seen.len() / w.max(1)) as i32);
                let mut v = Vec::new();
                for &(own, bottom, joins, surface) in &layers {
                    for_drawn(surface, band, &mut v, |k, px| {
                        let (Some(s), Some(mix)) = (seen.get_mut(k), mixes.get_mut(k)) else { return };
                        let picked = || chosen.as_ref().is_some_and(|c| c.get(b * band_px + k).copied().unwrap_or(false));
                        let own = if joins && picked() { bottom } else { own };
                        let cover = (px.clamp(0.0, 1.0) * 255.0).round() as u8;
                        // Its edge lets the one below it show, or it shows a little over that one's.
                        if px >= 0.5 {
                            *mix = if *s == own { Mix::WHOLE } else { Mix { other: *s, share: cover } };
                            *s = own;
                        } else if cover > u8::MAX - mix.share && *s != own {
                            *mix = Mix { other: own, share: u8::MAX - cover };
                        }
                    });
                }
            });
        }
        // Built again as Make Flat Colors builds them: each reaches under the flats above it but
        // stops short of any lower one, so a flat between the merged ones doesn't cover the areas
        // that moved down.
        let built = photocraft_algo::flats::stacked(&seen, &mixes, kept.len(), w, h, Some(reach), &|| false).ok_or(EngineError::Cancelled)?;
        // A merged flat left with nothing to show goes (all of them, without a selection).
        let mut left = vec![false; kept.len()];
        for s in &seen {
            if let Some(l) = left.get_mut(usize::from(*s)) {
                *l = true;
            }
        }
        let mut gone = 0;
        for (id, _) in flats.iter().filter(|(id, _)| *id != keep) {
            if !rank(*id).is_some_and(|r| left[usize::from(r)]) {
                doc.remove(*id);
                gone += 1;
            }
        }
        merged_away = gone;
        let made: Vec<Option<LayerMask>> = {
            use rayon::prelude::*;
            let doc = &*doc;
            kept.par_iter()
                .zip(built.into_par_iter())
                .map(|((id, _), (rect, cover))| {
                    if doc.layer(*id).is_none() {
                        return Ok(None);
                    }
                    if rect[2] == 0 {
                        let mut m = LayerMask::hide_all();
                        m.surface = m.surface.try_convert(m.surface.format().with_sample(doc.depth))?;
                        return Ok(Some(m));
                    }
                    mask(&Flat { rgb: [0.0; 3], rect, mask: cover }, canvas, None, doc.depth).map(Some)
                })
                .collect::<Result<_>>()?
        };
        for ((_, fill), m) in kept.iter().zip(made) {
            if let (Some(m), Some(l)) = (m, doc.layer_mut(*fill)) {
                l.mask = Some(m);
            }
        }
        *active = Some(keep);
        into = keep;
        Ok(())
    })?;
    Ok(json!({"layer": into.0, "merged": flats.len(), "removed": merged_away}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
    CommandSpec {
        id: MERGE_FLAT_COLORS,
        label: "Merge Flat Colors",
        menu: &["Layer"],
        shortcut: None,
        params: r##"{"layers":[id]?} → {layer, merged, removed} — the selected flat colors (groups with one masked Color Fill, or the fills) become one: the bottom one keeps its color and takes all their areas (with a selection on the canvas, only their parts inside it, and they take the color of the flat the selection takes least of; a flat left with nothing is removed); the group's masks are made again from what is seen, with the reach it was made with"##,
        enabled: enabled_merge,
        run: merge_flat_colors,
        journal: true,
    },
    CommandSpec {
        id: MAKE_FLAT_COLORS,
        label: "Make Flat Colors…",
        menu: &["Layer"],
        shortcut: None,
        params: r##"{"colors":"distinct|natural"="distinct","prompt":text?,"reach":0..1000=50,"keepLayer":bool=false,"review":bool=false} → {layer, colors, device} — the visible line art's flat colors from Google's Nano Banana 3 (online, paid: one 2K image), each a group with a masked Color Fill layer under the line art, reaching under the flats above it that touch it, up to `reach` px from its own area; `keepLayer` also keeps the model's own picture (before any separating) as a hidden pixel layer at the bottom of the group; `review` has the model look again at its picture with the drawing and correct it (a second paid image); only the selection, when there is one"##,
        enabled,
        run: make_flat_colors,
        journal: true,
    },
    ]
}

#[cfg(test)]
mod tests;
